//! Running one conformance scenario in process or through the mock server.

use core::time::Duration;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::conformance::corpus::{
    api_key_of, base64_decode, load_vector, number_of, replace_placeholders, seconds, vector_key,
};
use crate::conformance::mock::MockServer;
use crate::conformance::normalise;
use crate::conformance::script::{MarkerTransport, ScriptState, ScriptedTransport};
use crate::conformance::state::{StepOutcome, StepSuccess};
use crate::conformance::vectors::timestamp_from_seconds;
use crate::seams::{Seams, VirtualTime};
use crate::time::parse_rfc3339;
use crate::transport::{ReqwestTransport, Transport};
use crate::{Client, Coordinates, Environment, Error, IdempotencyKey, Language, Region};
use jiff::Timestamp;

/// Which conformance pass to run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pass {
    InProcess,
    Socket,
}

impl Pass {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::InProcess => "in-process",
            Self::Socket => "socket",
        }
    }
}

/// One scenario pass's raw observation and the harness problems it hit.
pub(crate) struct ScenarioObservation {
    pub observation: Value,
    pub problems: Vec<String>,
}

/// A failure while preparing a call: the SDK's error, or a runner/harness error.
enum CallFailure {
    Sdk(Error),
    Binding(String),
    Harness(String),
}

impl From<Error> for CallFailure {
    fn from(error: Error) -> Self {
        Self::Sdk(error)
    }
}

/// The idempotency-key seam: the scenario's keys in order, or the real generator.
struct KeySeam {
    values: Option<Vec<String>>,
    asked: Arc<Mutex<usize>>,
}

impl KeySeam {
    fn new(values: Option<Vec<String>>) -> Self {
        Self {
            values,
            asked: Arc::new(Mutex::new(0)),
        }
    }

    fn next(&self) -> IdempotencyKey {
        let mut asked = lock(&self.asked);
        *asked = asked.saturating_add(1);
        let count = *asked;
        drop(asked);
        if let Some(values) = &self.values {
            if let Some(value) = values.get(count.saturating_sub(1)) {
                IdempotencyKey::from_validated(value.clone())
            } else {
                IdempotencyKey::from_validated(format!("overflow-key-{count:04}"))
            }
        } else {
            IdempotencyKey::generate()
        }
    }

    fn asked(&self) -> usize {
        *lock(&self.asked)
    }
}

/// The randomness seam for jitter.
struct RandomSeam {
    values: Vec<f64>,
    index: Arc<Mutex<usize>>,
}

impl RandomSeam {
    fn new(values: Option<Vec<f64>>) -> Self {
        let values = values
            .filter(|values| !values.is_empty())
            .unwrap_or_else(|| vec![0.0]);
        Self {
            values,
            index: Arc::new(Mutex::new(0)),
        }
    }

    fn draw(&self) -> f64 {
        let mut index = lock(&self.index);
        let position = (*index).min(self.values.len().saturating_sub(1));
        let value = self.values.get(position).copied().unwrap_or(0.0);
        *index = index.saturating_add(1);
        value
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn error_forms(error: &Error) -> Vec<String> {
    let mut forms = vec![
        format!("{error}"),
        format!("{error:?}"),
        normalise::error(error).to_string(),
    ];
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    let mut depth = 0;
    while let Some(cause) = source {
        forms.push(format!("{cause}"));
        forms.push(format!("{cause:?}"));
        source = cause.source();
        depth += 1;
        if depth > 8 {
            break;
        }
    }
    forms
}

fn serialised_fields(dump: &Value) -> Vec<Value> {
    dump.as_object()
        .map(|object| {
            object
                .iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, _)| Value::String(name.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Turns an SDK error into the raw outcome the central checker reads.
pub(crate) fn observe_error_outcome(error: &Error, expected_error: Option<&Value>) -> Value {
    let dump = normalise::error(error);
    let mut observation = Map::new();
    observation.insert("kind".to_owned(), Value::String("error".to_owned()));
    observation.insert("type".to_owned(), Value::String("Error".to_owned()));
    observation.insert("error".to_owned(), dump.clone());
    observation.insert(
        "cause".to_owned(),
        if std::error::Error::source(error).is_some() {
            Value::Bool(true)
        } else {
            Value::Null
        },
    );
    let wants_strings = expected_error
        .and_then(|error| error.get("secretsAbsent"))
        .and_then(Value::as_bool)
        == Some(true);
    if wants_strings {
        observation.insert(
            "strings".to_owned(),
            Value::Array(error_forms(error).into_iter().map(Value::String).collect()),
        );
    }
    let wants_serialised = expected_error.is_some_and(|error| {
        error.get("serialisedKeeps").is_some() || error.get("serialisedDrops").is_some()
    });
    if wants_serialised {
        observation.insert(
            "serialised".to_owned(),
            Value::Array(serialised_fields(&dump)),
        );
    }
    Value::Object(observation)
}

/// Turns a returned SDK value into the raw outcome the central checker reads.
pub(crate) fn value_outcome(
    value: Value,
    type_name: &str,
    meta: Option<Value>,
    forms: Vec<String>,
    expected: Option<&Value>,
) -> Value {
    let mut observation = Map::new();
    observation.insert("kind".to_owned(), Value::String("value".to_owned()));
    observation.insert("type".to_owned(), Value::String(type_name.to_owned()));
    let has_meta = matches!(
        type_name,
        "Search" | "SearchSummary" | "Account" | "SearchPage" | "ResponseMeta"
    );
    let strings = value.to_string();
    observation.insert("value".to_owned(), value);
    observation.insert("hasMeta".to_owned(), Value::Bool(has_meta));
    observation.insert("meta".to_owned(), meta.unwrap_or(Value::Null));
    let wants_strings = expected
        .and_then(|expected| expected.get("secretsAbsent"))
        .and_then(Value::as_bool)
        == Some(true);
    if wants_strings {
        let mut all = forms.clone();
        all.push(strings);
        observation.insert(
            "strings".to_owned(),
            Value::Array(all.into_iter().map(Value::String).collect()),
        );
    }
    if expected.is_some_and(|expected| expected.get("stringFormsOmit").is_some()) {
        observation.insert(
            "displayStrings".to_owned(),
            Value::Array(forms.into_iter().map(Value::String).collect()),
        );
    }
    Value::Object(observation)
}

/// A scenario's runtime seams and shared step outcomes.
struct Runtime {
    origin: tokio::time::Instant,
    seams: Seams,
    key_seam: Arc<KeySeam>,
    logger_called: Arc<AtomicBool>,
    outcomes: Arc<Mutex<HashMap<String, StepOutcome>>>,
}

impl Runtime {
    fn new(scenario: &Value, body_limit: Duration, paused: bool) -> Self {
        let clock_spec = scenario.get("clock");
        let start = parse_clock_start(clock_spec.and_then(|clock| clock.get("start")));
        let sleep_overrun = seconds(
            &json!({"seconds": clock_spec.and_then(|clock| clock.get("sleepOverrun")).and_then(Value::as_f64).unwrap_or(0.0)}),
        )
        .unwrap_or(0.0);
        let sleep_overrun = if sleep_overrun.is_finite() && sleep_overrun > 0.0 {
            Duration::from_secs_f64(sleep_overrun)
        } else {
            Duration::ZERO
        };
        let virtual_time = paused.then(|| VirtualTime::new(start, sleep_overrun));
        let origin = virtual_time
            .as_ref()
            .map_or_else(tokio::time::Instant::now, VirtualTime::origin);
        let key_values = scenario.get("keys").and_then(Value::as_array).map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        let key_seam = Arc::new(KeySeam::new(key_values));
        let random_values = scenario
            .get("random")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_f64)
                    .collect::<Vec<f64>>()
            });
        let random = Arc::new(RandomSeam::new(random_values));
        let key_seam_for_seams = key_seam.clone();
        let random_for_seams = random.clone();
        let seams = Seams {
            random: Arc::new(move || random_for_seams.draw()),
            key: Arc::new(move || key_seam_for_seams.next()),
            body_inactivity_limit: body_limit,
            virtual_time,
            log: None,
        };
        Self {
            origin,
            seams,
            key_seam,
            logger_called: Arc::new(AtomicBool::new(false)),
            outcomes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn elapsed(&self) -> Duration {
        tokio::time::Instant::now().saturating_duration_since(self.origin)
    }

    fn instant_at(&self, elapsed: Duration) -> tokio::time::Instant {
        let now = tokio::time::Instant::now();
        self.origin
            .checked_add(elapsed)
            .or_else(|| {
                self.origin
                    .checked_add(Duration::from_secs(100 * 365 * 24 * 60 * 60))
            })
            .unwrap_or(now)
    }
}

fn parse_clock_start(value: Option<&Value>) -> Timestamp {
    value
        .and_then(Value::as_str)
        .and_then(parse_rfc3339)
        .unwrap_or_else(|| parse_rfc3339("2026-12-01T12:00:00Z").unwrap_or(Timestamp::UNIX_EPOCH))
}

fn resolve_env_text(text: &str, placeholders: &HashMap<String, String>) -> String {
    let replaced = replace_placeholders(text, placeholders);
    match replaced.as_str() {
        "$sandboxKey" => crate::conformance::corpus::SANDBOX_KEY.to_owned(),
        "$liveKey" => crate::conformance::corpus::LIVE_KEY.to_owned(),
        _ => replaced,
    }
}

fn body_limit_of(scenario: &Value) -> Duration {
    let Some(value) = scenario
        .get("client")
        .and_then(|client| client.get("seams"))
        .and_then(|seams| seams.get("bodyInactivityLimit"))
    else {
        return crate::defaults::BODY_INACTIVITY_LIMIT;
    };
    seconds(value)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map_or(
            crate::defaults::BODY_INACTIVITY_LIMIT,
            Duration::from_secs_f64,
        )
}

fn base_path_of(base_url: &str) -> String {
    let Some(scheme) = base_url.find("://") else {
        return "/".to_owned();
    };
    let rest = base_url.get(scheme + 3..).unwrap_or("");
    let path = match rest.find('/') {
        Some(index) => rest.get(index..).unwrap_or(""),
        None => "",
    };
    let path = path.strip_suffix('/').unwrap_or(path);
    if path.is_empty() {
        "/".to_owned()
    } else {
        path.to_owned()
    }
}

fn client_duration(value: &Value, name: &str) -> Result<Duration, Error> {
    let Some(amount) = seconds(value) else {
        return Err(Error::configuration(format!(
            "{name} must be a number of seconds."
        )));
    };
    if !amount.is_finite() || amount < 0.0 {
        return Err(Error::configuration(format!(
            "{name} must be a finite number of seconds, zero or more."
        )));
    }
    Ok(Duration::from_secs_f64(amount))
}

fn call_duration(value: &Value, name: &str) -> Result<Duration, Error> {
    let Some(amount) = seconds(value) else {
        return Err(Error::invalid_argument(
            name,
            format!("{name} must be a number of seconds."),
        ));
    };
    if !amount.is_finite() || amount < 0.0 {
        return Err(Error::invalid_argument(
            name,
            format!("{name} must be a finite number of seconds, zero or more."),
        ));
    }
    Ok(Duration::from_secs_f64(amount))
}

fn deadline_from(value: &Value, seams: &Seams) -> Result<Instant, Error> {
    let duration = call_duration(value, "deadline")?;
    let now = Instant::now();
    let instant = now
        .checked_add(duration)
        .or_else(|| now.checked_add(Duration::from_secs(100 * 365 * 24 * 60 * 60)))
        .unwrap_or(now);
    if let Some(time) = &seams.virtual_time {
        time.register_deadline(instant, duration);
    }
    Ok(instant)
}

fn logger_is_throwing(scenario: &Value) -> bool {
    scenario
        .get("client")
        .and_then(|client| client.get("seams"))
        .and_then(|seams| seams.get("logger"))
        .and_then(Value::as_str)
        == Some("throwing")
}

#[expect(
    clippy::panic,
    reason = "the conformance throwing-logger scenario installs a logger that panics"
)]
fn throwing_logger(_message: &str) {
    panic!("the conformance throwing logger panicked");
}

#[cfg(feature = "tracing")]
struct ThrowingSubscriber;

#[cfg(feature = "tracing")]
impl tracing::Subscriber for ThrowingSubscriber {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "alsoasked"
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        panic!("the conformance throwing subscriber panicked");
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {
        panic!("the conformance throwing subscriber panicked");
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {
        panic!("the conformance throwing subscriber panicked");
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn event(&self, _: &tracing::Event<'_>) {
        panic!("the conformance throwing subscriber panicked");
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn enter(&self, _: &tracing::span::Id) {
        panic!("the conformance throwing subscriber panicked");
    }

    #[expect(
        clippy::panic,
        reason = "the conformance throwing-logger scenario installs a subscriber that panics"
    )]
    fn exit(&self, _: &tracing::span::Id) {
        panic!("the conformance throwing subscriber panicked");
    }
}

type ScriptHandle = Option<Arc<Mutex<ScriptState>>>;

fn build_reqwest_builder_result(
    kind: &str,
    proxy: Option<&str>,
) -> Result<reqwest::ClientBuilder, String> {
    let mut builder = reqwest::Client::builder();
    if kind == "marker-header" {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::HeaderName::from_static("x-injected-client"),
            reqwest::header::HeaderValue::from_static("1"),
        );
        builder = builder.default_headers(headers);
    }
    if let Some(proxy_url) = proxy {
        let proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|error| format!("Could not configure the proxy: {error}"))?;
        builder = builder.proxy(proxy);
    }
    Ok(builder)
}

/// Builds the client a scenario describes, with the pass's transport and seams.
#[expect(
    clippy::too_many_lines,
    reason = "building the client from a scenario applies every option and transport in one place"
)]
fn build_client(
    scenario: &Value,
    placeholders: &HashMap<String, String>,
    runtime: &Runtime,
    pass: Pass,
    mock_base: Option<&str>,
    wire_only: bool,
) -> Result<(Client, ScriptHandle), Error> {
    let default_spec = json!({"apiKey": "$sandboxKey"});
    let spec = scenario.get("client").unwrap_or(&default_spec);
    let mut options = spec
        .get("options")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let construct = spec
        .get("construct")
        .and_then(Value::as_str)
        .unwrap_or("new");
    let env_map: HashMap<String, String> = spec
        .get("env")
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(key, value)| {
                    value
                        .as_str()
                        .map(|text| (key.clone(), resolve_env_text(text, placeholders)))
                })
                .collect()
        })
        .unwrap_or_default();
    let api_key = api_key_of(&json!({"client": spec}));
    let api_key = if api_key.is_empty() && construct == "new" {
        String::new()
    } else {
        api_key
    };
    if pass == Pass::Socket
        && !options.contains_key("baseUrl")
        && !env_map.contains_key("ALSOASKED_BASE_URL")
        && let Some(base) = mock_base
    {
        options.insert("baseUrl".to_owned(), Value::String(base.to_owned()));
    }
    let mut seams = runtime.seams.clone();
    if let Some(limit) = scenario
        .get("client")
        .and_then(|client| client.get("seams"))
        .and_then(|seams| seams.get("bodyInactivityLimit"))
        && let Some(amount) = seconds(limit)
        && amount.is_finite()
        && amount >= 0.0
    {
        seams.body_inactivity_limit = Duration::from_secs_f64(amount);
    }
    if logger_is_throwing(scenario) {
        let called = Arc::clone(&runtime.logger_called);
        seams.log = Some(Arc::new(move |message| {
            called.store(true, Ordering::Relaxed);
            throwing_logger(message);
        }));
    }
    let resolved_base_option = options
        .get("baseUrl")
        .and_then(Value::as_str)
        .map(|url| replace_placeholders(url, placeholders));
    let (key_for_builder, base_for_script, env_base) = if construct == "fromEnv" {
        let Some(key) = env_map.get("ALSOASKED_API_KEY").cloned() else {
            return Err(Error::configuration("ALSOASKED_API_KEY is not set."));
        };
        let env_base = env_map
            .get("ALSOASKED_BASE_URL")
            .filter(|value| !value.is_empty())
            .cloned();
        let base = resolved_base_option.clone().or(env_base.clone());
        (key, base, env_base)
    } else {
        (
            api_key.clone(),
            resolved_base_option.clone(),
            None::<String>,
        )
    };
    let effective_base = base_for_script.clone().unwrap_or_else(|| {
        if key_for_builder.starts_with("aa-live-") {
            crate::defaults::LIVE_BASE_URL.to_owned()
        } else {
            crate::defaults::SANDBOX_BASE_URL.to_owned()
        }
    });
    let mut builder = Client::builder(&key_for_builder);
    if construct == "fromEnv" {
        let base = resolved_base_option.clone().or(env_base);
        if let Some(base) = base {
            builder = builder.base_url(&base);
        }
    } else if let Some(base) = &resolved_base_option {
        builder = builder.base_url(base);
    }
    if let Some(environment) = options.get("environment").and_then(Value::as_str) {
        builder = builder.environment(Environment::from(environment));
    }
    if let Some(timeout) = options.get("requestTimeout") {
        builder = builder.request_timeout(client_duration(timeout, "request_timeout")?);
    }
    if let Some(wait) = options.get("maxRetryWait") {
        builder = builder.max_retry_wait(client_duration(wait, "max_retry_wait")?);
    }
    if let Some(retries) = options.get("maxRetries") {
        let Some(value) = retries.as_i64() else {
            return Err(Error::configuration(
                "max_retries must be a non-negative integer.",
            ));
        };
        let Ok(value) = u32::try_from(value) else {
            return Err(Error::configuration(
                "max_retries must be a non-negative integer.",
            ));
        };
        builder = builder.max_retries(value);
    }
    if let Some(suffix) = options.get("userAgentSuffix").and_then(Value::as_str) {
        builder = builder.user_agent_suffix(suffix);
    }
    builder = builder.with_seams(seams.clone());
    let http_kind = options
        .get("httpClient")
        .and_then(Value::as_str)
        .unwrap_or("sdk");
    let mut script_state = None;
    let proxy_url = env_map
        .get("HTTPS_PROXY")
        .filter(|value| !value.is_empty())
        .cloned();
    if pass == Pass::InProcess {
        let Some(clock) = runtime.seams.virtual_time.clone() else {
            return Err(Error::configuration(
                "the in-process pass needs a virtual clock",
            ));
        };
        let scripted = ScriptedTransport::new(
            scenario,
            clock,
            base_path_of(&effective_base),
            seams.body_inactivity_limit,
        );
        script_state = Some(scripted.state.clone());
        let transport: Arc<dyn Transport> = if http_kind == "marker-header" {
            Arc::new(MarkerTransport { inner: scripted })
        } else {
            Arc::new(scripted)
        };
        builder = builder.with_transport(transport);
    } else if wire_only {
        if let Some(proxy_url) = proxy_url {
            let http_builder = build_reqwest_builder_result("sdk", Some(&proxy_url))
                .map_err(Error::configuration)?;
            builder = builder.http_client(http_builder);
        } else if http_kind != "sdk" {
            let http_builder =
                build_reqwest_builder_result(http_kind, None).map_err(Error::configuration)?;
            builder = builder.http_client(http_builder);
        }
    } else {
        let http_builder = build_reqwest_builder_result(http_kind, proxy_url.as_deref())
            .map_err(Error::configuration)?;
        let transport =
            ReqwestTransport::blocking_from_builder(http_builder, seams.body_inactivity_limit)?;
        builder = builder.with_transport(Arc::new(transport));
    }
    let client = builder.build()?;
    Ok((client, script_state))
}

struct StepSuccessFull {
    outcome: StepOutcome,
    success: Option<StepSuccess>,
}

/// Resolves arguments and `$ref` bindings.
fn resolve_arg(
    value: &Value,
    outcomes: &Arc<Mutex<HashMap<String, StepOutcome>>>,
) -> Result<Value, String> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| resolve_arg(item, outcomes))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(object) => {
            if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                let mut parts = reference.split('.');
                let step_id = parts.next().unwrap_or("");
                let kind = parts.next().unwrap_or("");
                let path: Vec<&str> = parts.collect();
                let resolved = lock(outcomes)
                    .get(step_id)
                    .and_then(|outcome| outcome.resolve(kind, &path));
                return resolved
                    .ok_or_else(|| format!("binding {reference} names a value no step produced"));
            }
            let mut out = Map::new();
            for (key, item) in object {
                out.insert(key.clone(), resolve_arg(item, outcomes)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn ensure_allowed(
    call: &str,
    args: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CallFailure> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CallFailure::Harness(format!(
                "unknown argument {key} for {call}"
            )));
        }
    }
    Ok(())
}

fn parse_terms(args: &Map<String, Value>) -> Result<Vec<String>, Error> {
    match args.get("terms") {
        None => Ok(Vec::new()),
        Some(Value::String(term)) => Ok(vec![term.clone()]),
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Ok(Vec::new());
            }
            let mut terms = Vec::with_capacity(items.len());
            for item in items {
                let Some(term) = item.as_str() else {
                    return Err(Error::invalid_argument(
                        "terms",
                        "terms must be a non-empty ordered sequence of strings.",
                    ));
                };
                terms.push(term.to_owned());
            }
            Ok(terms)
        }
        Some(_) => Err(Error::invalid_argument(
            "terms",
            "terms must be a non-empty ordered sequence of strings.",
        )),
    }
}

fn add_search_inputs<T>(mut builder: T, args: &Map<String, Value>) -> Result<T, CallFailure>
where
    T: SearchInputsBuilder,
{
    if let Some(language) = args.get("language").and_then(Value::as_str) {
        builder = builder.language(language);
    }
    if let Some(region) = args.get("region").and_then(Value::as_str) {
        builder = builder.region(region);
    }
    if let Some(depth) = args.get("depth") {
        let Some(value) = depth.as_i64() else {
            return Err(Error::invalid_argument("depth", "depth must be an integer.").into());
        };
        let Ok(value) = i32::try_from(value) else {
            return Err(Error::invalid_argument("depth", "depth must be an integer.").into());
        };
        builder = builder.depth(value);
    }
    if let Some(fresh) = args.get("fresh") {
        let Some(value) = fresh.as_bool() else {
            return Err(Error::invalid_argument("fresh", "fresh must be a boolean.").into());
        };
        builder = builder.fresh(value);
    }
    if let Some(notify) = args.get("notifyWebhooks") {
        let Some(value) = notify.as_bool() else {
            return Err(Error::invalid_argument(
                "notify_webhooks",
                "notify_webhooks must be a boolean.",
            )
            .into());
        };
        builder = builder.notify_webhooks(value);
    }
    if let Some(coordinates) = args.get("coordinates") {
        let latitude = coordinates
            .get("latitude")
            .and_then(number_of)
            .unwrap_or(f64::NAN);
        let longitude = coordinates
            .get("longitude")
            .and_then(number_of)
            .unwrap_or(f64::NAN);
        builder = builder.coordinates(Coordinates::new(latitude, longitude));
    }
    if let Some(key) = args.get("idempotencyKey") {
        let Some(text) = key.as_str() else {
            return Err(Error::invalid_argument(
                "idempotency_key",
                "idempotency_key must be a string.",
            )
            .into());
        };
        let parsed = text.parse::<IdempotencyKey>()?;
        builder = builder.idempotency_key(parsed);
    }
    Ok(builder)
}

trait SearchInputsBuilder: Sized {
    type Output;
    fn language(self, language: impl Into<Language>) -> Self;
    fn region(self, region: impl Into<Region>) -> Self;
    fn depth(self, depth: i32) -> Self;
    fn fresh(self, fresh: bool) -> Self;
    fn notify_webhooks(self, notify: bool) -> Self;
    fn coordinates(self, coordinates: Coordinates) -> Self;
    fn idempotency_key(self, key: IdempotencyKey) -> Self;
}

impl SearchInputsBuilder for crate::PerformSearchRequest {
    type Output = Self;
    fn language(self, language: impl Into<Language>) -> Self {
        Self::language(self, language)
    }
    fn region(self, region: impl Into<Region>) -> Self {
        Self::region(self, region)
    }
    fn depth(self, depth: i32) -> Self {
        Self::depth(self, depth)
    }
    fn fresh(self, fresh: bool) -> Self {
        Self::fresh(self, fresh)
    }
    fn notify_webhooks(self, notify: bool) -> Self {
        Self::notify_webhooks(self, notify)
    }
    fn coordinates(self, coordinates: Coordinates) -> Self {
        Self::coordinates(self, coordinates)
    }
    fn idempotency_key(self, key: IdempotencyKey) -> Self {
        Self::idempotency_key(self, key)
    }
}

impl SearchInputsBuilder for crate::StartSearchRequest {
    type Output = Self;
    fn language(self, language: impl Into<Language>) -> Self {
        Self::language(self, language)
    }
    fn region(self, region: impl Into<Region>) -> Self {
        Self::region(self, region)
    }
    fn depth(self, depth: i32) -> Self {
        Self::depth(self, depth)
    }
    fn fresh(self, fresh: bool) -> Self {
        Self::fresh(self, fresh)
    }
    fn notify_webhooks(self, notify: bool) -> Self {
        Self::notify_webhooks(self, notify)
    }
    fn coordinates(self, coordinates: Coordinates) -> Self {
        Self::coordinates(self, coordinates)
    }
    fn idempotency_key(self, key: IdempotencyKey) -> Self {
        Self::idempotency_key(self, key)
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one dispatch function calls every SDK operation the scenarios use"
)]
async fn call_one(
    client: &Client,
    call: &str,
    args: Value,
    outcomes: &Arc<Mutex<HashMap<String, StepOutcome>>>,
) -> Result<StepSuccess, CallFailure> {
    let resolved = resolve_arg(&args, outcomes).map_err(CallFailure::Binding)?;
    let mut argument_map = resolved.as_object().cloned().unwrap_or_default();
    let mut call_client = Client::clone(client);
    if matches!(
        call,
        "op.performSearch"
            | "op.startSearch"
            | "op.getAccount"
            | "op.listSearches"
            | "op.getSearch"
            | "op.deleteSearch"
            | "helper.waitForSearch"
            | "helper.iterateSearches"
    ) {
        if let Some(timeout) = argument_map.remove("requestTimeout") {
            call_client =
                call_client.with_request_timeout(call_duration(&timeout, "request_timeout")?);
        }
        if let Some(retries) = argument_map.remove("maxRetries") {
            let Some(value) = retries.as_i64() else {
                return Err(Error::invalid_argument(
                    "max_retries",
                    "max_retries must be a non-negative integer.",
                )
                .into());
            };
            let Ok(value) = u32::try_from(value) else {
                return Err(Error::invalid_argument(
                    "max_retries",
                    "max_retries must be a non-negative integer.",
                )
                .into());
            };
            call_client = call_client.with_max_retries(value);
        }
        if let Some(wait) = argument_map.remove("maxRetryWait") {
            call_client = call_client.with_max_retry_wait(call_duration(&wait, "max_retry_wait")?);
        }
    }
    let client = &call_client;
    match call {
        "op.performSearch" => {
            ensure_allowed(
                call,
                &argument_map,
                &[
                    "terms",
                    "language",
                    "region",
                    "depth",
                    "fresh",
                    "notifyWebhooks",
                    "coordinates",
                    "idempotencyKey",
                    "waitTimeout",
                    "deadline",
                ],
            )?;
            let terms = parse_terms(&argument_map)?;
            let builder = client.perform_search(terms);
            let builder = add_search_inputs(builder, &argument_map)?;
            let mut builder = if let Some(wait) = argument_map.get("waitTimeout") {
                builder.wait_timeout(call_duration(wait, "wait_timeout")?)
            } else {
                builder
            };
            if let Some(deadline) = argument_map.get("deadline") {
                builder = builder.deadline(deadline_from(deadline, &client.inner.seams)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
                type_name: "Search",
            })
        }
        "op.startSearch" => {
            ensure_allowed(
                call,
                &argument_map,
                &[
                    "terms",
                    "language",
                    "region",
                    "depth",
                    "fresh",
                    "notifyWebhooks",
                    "coordinates",
                    "idempotencyKey",
                    "deadline",
                ],
            )?;
            let terms = parse_terms(&argument_map)?;
            let builder = client.start_search(terms);
            let mut builder = add_search_inputs(builder, &argument_map)?;
            if let Some(deadline) = argument_map.get("deadline") {
                builder = builder.deadline(deadline_from(deadline, &client.inner.seams)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
                type_name: "Search",
            })
        }
        "op.getAccount" => {
            ensure_allowed(call, &argument_map, &[])?;
            let account = client.get_account().await?;
            Ok(StepSuccess {
                value: normalise::account(&account),
                meta: Some(normalise::meta(&account.meta)),
                forms: vec![format!("{account:?}")],
                type_name: "Account",
            })
        }
        "op.listSearches" => {
            ensure_allowed(call, &argument_map, &["page", "count"])?;
            let page = argument_map.get("page").and_then(Value::as_i64);
            let count = argument_map.get("count").and_then(Value::as_i64);
            let result = client.list_searches(page, count).await?;
            Ok(StepSuccess {
                value: normalise::page(&result),
                meta: Some(normalise::meta(&result.meta)),
                forms: vec![format!("{result:?}")],
                type_name: "SearchPage",
            })
        }
        "op.getSearch" => {
            ensure_allowed(call, &argument_map, &["searchId"])?;
            let search_id = argument_map
                .get("searchId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let search = client.get_search(search_id).await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
                type_name: "Search",
            })
        }
        "op.deleteSearch" => {
            ensure_allowed(call, &argument_map, &["searchId"])?;
            let search_id = argument_map
                .get("searchId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let meta = client.delete_search(search_id).await?;
            Ok(StepSuccess {
                value: normalise::meta(&meta),
                meta: Some(normalise::meta(&meta)),
                forms: vec![format!("{meta:?}")],
                type_name: "ResponseMeta",
            })
        }
        "helper.waitForSearch" => {
            ensure_allowed(
                call,
                &argument_map,
                &["searchId", "waitTimeout", "deadline"],
            )?;
            let search_id = argument_map
                .get("searchId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut builder = client.wait_for_search(search_id);
            if let Some(wait) = argument_map.get("waitTimeout") {
                builder = builder.wait_timeout(call_duration(wait, "wait_timeout")?);
            }
            if let Some(deadline) = argument_map.get("deadline") {
                builder = builder.deadline(deadline_from(deadline, &client.inner.seams)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
                type_name: "Search",
            })
        }
        "helper.iterateSearches" => {
            ensure_allowed(call, &argument_map, &["page", "count"])?;
            let page = argument_map.get("page").and_then(Value::as_i64);
            let count = argument_map.get("count").and_then(Value::as_i64);
            let mut pager = client.iterate_searches(page, count);
            let mut items = Vec::new();
            while let Some(item) = pager.try_next().await? {
                items.push(item);
            }
            Ok(StepSuccess {
                value: normalise::summaries(&items),
                meta: None,
                forms: vec![format!("{items:?}")],
                type_name: "Vec<SearchSummary>",
            })
        }
        "helper.newIdempotencyKey" => {
            ensure_allowed(call, &argument_map, &[])?;
            let key = client.new_idempotency_key();
            Ok(StepSuccess {
                value: Value::String(key.as_str().to_owned()),
                meta: None,
                forms: vec![format!("{key}"), format!("{key:?}")],
                type_name: "String",
            })
        }
        "helper.sampleWebhookBody" => {
            ensure_allowed(call, &argument_map, &[])?;
            let digest = Sha256::digest(crate::testing::SAMPLE_WEBHOOK_BODY.as_bytes());
            let mut object = Map::new();
            object.insert(
                "sha256".to_owned(),
                Value::String(crate::conformance::corpus::hex(&digest)),
            );
            Ok(StepSuccess {
                value: Value::Object(object),
                meta: None,
                forms: vec![crate::testing::SAMPLE_WEBHOOK_BODY.to_owned()],
                type_name: "Value",
            })
        }
        "helper.verifyWebhook" => {
            ensure_allowed(call, &argument_map, &["vector"])?;
            let Some(name) = argument_map.get("vector").and_then(Value::as_str) else {
                return Err(CallFailure::Harness(
                    "verifyWebhook needs a vector".to_owned(),
                ));
            };
            let vector = load_vector(name);
            let event = crate::conformance::vectors::verify_vector(&vector)?;
            Ok(StepSuccess {
                value: normalise::event(&event),
                meta: None,
                forms: vec![format!("{event:?}")],
                type_name: "WebhookEvent",
            })
        }
        "helper.signWebhookForTesting" => {
            ensure_allowed(call, &argument_map, &["vector"])?;
            let Some(name) = argument_map.get("vector").and_then(Value::as_str) else {
                return Err(CallFailure::Harness(
                    "signWebhookForTesting needs a vector".to_owned(),
                ));
            };
            let vector = load_vector(name);
            let body = vector
                .get("body")
                .and_then(|body| body.get("base64"))
                .and_then(Value::as_str)
                .map(base64_decode)
                .unwrap_or_default();
            let key = vector_key(&vector);
            let signed = vector
                .get("signedWith")
                .and_then(|signed| signed.get("signedTimestamp"))
                .and_then(|value| {
                    value
                        .as_f64()
                        .or_else(|| value.as_str().and_then(|text| text.parse::<f64>().ok()))
                });
            let timestamp = signed
                .or_else(|| vector.get("now").and_then(number_of))
                .unwrap_or(1_796_126_400.0);
            let headers = crate::testing::sign_webhook_for_testing(
                &body,
                &key,
                timestamp_from_seconds(timestamp),
            );
            let mut object = Map::new();
            for (name, value) in &headers {
                object.insert(
                    name.as_str().to_ascii_lowercase(),
                    Value::String(String::from_utf8_lossy(value.as_bytes()).into_owned()),
                );
            }
            Ok(StepSuccess {
                value: Value::Object(object),
                meta: None,
                forms: vec![format!("{headers:?}")],
                type_name: "HeaderMap",
            })
        }
        "method.close" => Ok(StepSuccess {
            value: Value::Null,
            meta: None,
            forms: Vec::new(),
            type_name: "()",
        }),
        other => Err(CallFailure::Harness(format!("unknown call {other}"))),
    }
}

fn observe_step_outcome(step: &StepSuccessFull, expected: Option<&Value>) -> Value {
    match &step.outcome {
        StepOutcome::Value(value) => match &step.success {
            Some(success) => value_outcome(
                success.value.clone(),
                success.type_name,
                success.meta.clone(),
                success.forms.clone(),
                expected,
            ),
            None => value_outcome(value.clone(), "Value", None, Vec::new(), expected),
        },
        StepOutcome::Error(error) => {
            observe_error_outcome(error, expected.and_then(|step| step.get("error")))
        }
        StepOutcome::Cancelled => json!({"kind": "cancelled", "type": "Cancelled"}),
        StepOutcome::Binding(message) => {
            json!({"kind": "binding-error", "type": "BindingError", "message": message})
        }
    }
}

fn empty_scenario_observation(pass: Pass) -> Map<String, Value> {
    let mut observation = Map::new();
    observation.insert("kind".to_owned(), Value::String("scenario".to_owned()));
    observation.insert("pass".to_owned(), Value::String(pass.name().to_owned()));
    if pass == Pass::InProcess {
        observation.insert("requests".to_owned(), Value::Array(Vec::new()));
    }
    observation
}

/// One scenario pass's play result before the socket server verdict is attached.
struct PlayedScenario {
    observation: Map<String, Value>,
    failures: Vec<String>,
    constructed_error: bool,
}

/// Runs the client construction and steps for one scenario on the current runtime.
async fn play_scenario(
    scenario: &Value,
    placeholders: &HashMap<String, String>,
    pass: Pass,
    mock_base: Option<&str>,
    wire_only: bool,
    paused: bool,
) -> PlayedScenario {
    let body_limit = body_limit_of(scenario);
    let runtime = Runtime::new(scenario, body_limit, paused);
    let expected = scenario.get("expect").cloned().unwrap_or(Value::Null);
    let built = build_client(scenario, placeholders, &runtime, pass, mock_base, wire_only);
    let (client, script_state) = match built {
        Ok(built) => built,
        Err(error) => {
            let expected_error = expected
                .get("construct")
                .and_then(|construct| construct.get("error"));
            let mut observation = empty_scenario_observation(pass);
            observation.insert(
                "construct".to_owned(),
                observe_error_outcome(&error, expected_error),
            );
            return PlayedScenario {
                observation,
                failures: Vec::new(),
                constructed_error: true,
            };
        }
    };
    let mut observation = empty_scenario_observation(pass);
    if let Some(construct) = expected.get("construct") {
        observation.insert(
            "construct".to_owned(),
            value_outcome(
                construction_value(&client),
                "Client",
                None,
                vec![format!("{client:?}")],
                Some(construct),
            ),
        );
        if construct.get("error").is_some() {
            return PlayedScenario {
                observation,
                failures: Vec::new(),
                constructed_error: true,
            };
        }
    }
    let start_elapsed = runtime.elapsed();
    let start_real = Instant::now();
    let played = play_steps(scenario, &client, &runtime).await;
    let Played {
        steps: played_steps,
        failures,
    } = played;
    let elapsed = runtime.elapsed().saturating_sub(start_elapsed);
    let real_time = start_real.elapsed();
    let expected_steps = expected.get("steps").and_then(Value::as_object);
    let mut steps = Map::new();
    for (step_id, step) in played_steps {
        let expected_step = expected_steps.and_then(|steps| steps.get(&step_id));
        steps.insert(step_id, observe_step_outcome(&step, expected_step));
    }
    observation.insert("steps".to_owned(), Value::Object(steps));
    observation.insert(
        "startedAt".to_owned(),
        normalise::number(start_elapsed.as_secs_f64()),
    );
    observation.insert(
        "elapsed".to_owned(),
        normalise::number(elapsed.as_secs_f64()),
    );
    observation.insert(
        "realTime".to_owned(),
        normalise::number(real_time.as_secs_f64()),
    );
    observation.insert("keysAsked".to_owned(), json!(runtime.key_seam.asked()));
    if expected.get("loggerCalled").is_some() {
        observation.insert(
            "loggerCalled".to_owned(),
            json!(runtime.logger_called.load(Ordering::Relaxed)),
        );
    }
    if let Some(script) = &script_state {
        let requests = lock(script).requests.clone();
        observation.insert("requests".to_owned(), Value::Array(requests));
    }
    PlayedScenario {
        observation,
        failures,
        constructed_error: false,
    }
}

/// Runs one scenario under a fresh current-thread Tokio runtime with paused time.
fn run_paused_play(
    scenario: Value,
    placeholders: HashMap<String, String>,
    pass: Pass,
    mock_base: Option<String>,
    wire_only: bool,
) -> PlayedScenario {
    let outcome = std::thread::spawn(move || {
        #[cfg(feature = "tracing")]
        let _logger = logger_is_throwing(&scenario)
            .then(|| tracing::subscriber::set_default(ThrowingSubscriber));
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                return PlayedScenario {
                    observation: empty_scenario_observation(pass),
                    failures: vec![format!("could not start the paused runtime: {error}")],
                    constructed_error: true,
                };
            }
        };
        runtime.block_on(play_scenario(
            &scenario,
            &placeholders,
            pass,
            mock_base.as_deref(),
            wire_only,
            true,
        ))
    })
    .join();
    match outcome {
        Ok(played) => played,
        Err(_) => PlayedScenario {
            observation: empty_scenario_observation(pass),
            failures: vec!["the paused scenario worker panicked".to_owned()],
            constructed_error: true,
        },
    }
}

/// Runs one scenario pass and returns its raw observation and harness problems.
#[expect(
    clippy::too_many_lines,
    reason = "observing a scenario sets up the pass, plays the steps and records the raw trace"
)]
pub(crate) async fn observe_scenario(
    scenario_id: &str,
    case_name: Option<&str>,
    pass: Pass,
    server: Option<&MockServer>,
) -> ScenarioObservation {
    let manifest = crate::conformance::corpus::required_json(
        &crate::conformance::corpus::conformance().join("scenarios/manifest.json"),
    );
    let entry = manifest
        .get("scenarios")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(scenario_id))
        })
        .cloned()
        .unwrap_or(Value::Null);
    let tags: Vec<String> = entry
        .get("tags")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let wire_only = tags.iter().any(|tag| tag == "wire-only");
    let scenario = crate::conformance::corpus::load_scenario(scenario_id, case_name);
    let mut placeholders = crate::conformance::corpus::in_process_placeholders();
    let session_id;
    let mock_base;
    if pass == Pass::Socket {
        let Some(server) = server else {
            return ScenarioObservation {
                observation: Value::Object(empty_scenario_observation(pass)),
                problems: vec!["the socket pass needs the mock server".to_owned()],
            };
        };
        let time_scale = if wire_only { 1.0 } else { 0.01 };
        let created = match server
            .create_session(scenario_id, case_name, time_scale)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                return ScenarioObservation {
                    observation: Value::Object(empty_scenario_observation(pass)),
                    problems: vec![format!("could not open a mock session: {error}")],
                };
            }
        };
        session_id = created.get("id").and_then(Value::as_str).map(str::to_owned);
        if let Some(values) = created.get("placeholders").and_then(Value::as_object) {
            for (key, value) in values {
                if let Some(text) = value.as_str() {
                    placeholders.insert(key.clone(), text.to_owned());
                }
            }
        }
        if let Ok(closed) = server.closed_port().await {
            placeholders.insert("$closedPortBaseUrl".to_owned(), closed);
        }
        mock_base = created
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| placeholders.get("$mockBaseUrl").cloned());
    } else {
        session_id = None;
        mock_base = None;
    }
    let record_proxy = pass == Pass::Socket
        && scenario
            .get("expect")
            .and_then(|expect| expect.get("proxySawConnect"))
            .and_then(Value::as_str)
            == Some("record");
    if record_proxy && let Some(server) = server {
        drop(server.clear_connects().await);
    }
    let played = if pass == Pass::InProcess {
        run_paused_play(scenario, placeholders, pass, None, false)
    } else if wire_only {
        play_scenario(
            &scenario,
            &placeholders,
            pass,
            mock_base.as_deref(),
            true,
            false,
        )
        .await
    } else {
        run_paused_play(scenario, placeholders, pass, mock_base, false)
    };
    let PlayedScenario {
        mut observation,
        mut failures,
        constructed_error,
    } = played;
    if !constructed_error {
        if pass == Pass::Socket
            && let Some(server) = server
            && let Some(session_id) = session_id.as_deref()
        {
            match server.verdict(session_id).await {
                Ok(verdict) => {
                    let mut server_observation = Map::new();
                    for name in ["failures", "unconsumed", "unchecked"] {
                        if let Some(value) = verdict.get(name).cloned() {
                            server_observation.insert(name.to_owned(), value);
                        }
                    }
                    observation.insert("server".to_owned(), Value::Object(server_observation));
                }
                Err(error) => failures.push(format!("could not read the mock verdict: {error}")),
            }
        }
        if record_proxy && let Some(server) = server {
            let connects = server.connects().await.unwrap_or_default();
            observation.insert(
                "proxySawConnect".to_owned(),
                Value::Bool(!connects.is_empty()),
            );
        }
    }
    ScenarioObservation {
        observation: Value::Object(observation),
        problems: failures,
    }
}

fn construction_value(client: &Client) -> Value {
    let mut object = Map::new();
    object.insert(
        "environment".to_owned(),
        client.environment().map_or(Value::Null, |environment| {
            Value::String(environment.as_str().to_owned())
        }),
    );
    object.insert(
        "baseUrl".to_owned(),
        Value::String(client.inner.config.base_url.clone()),
    );
    object.insert("defaults".to_owned(), defaults_dump(client));
    Value::Object(object)
}

fn seconds_number(duration: Duration) -> Value {
    normalise::number(duration.as_secs_f64())
}

fn defaults_dump(client: &Client) -> Value {
    let config: &Config = &client.inner.config;
    let mut object = Map::new();
    object.insert(
        "requestTimeout".to_owned(),
        normalise::number(
            config
                .request_timeout
                .unwrap_or(crate::defaults::REQUEST_TIMEOUT)
                .as_secs_f64(),
        ),
    );
    object.insert("maxRetries".to_owned(), Value::from(config.max_retries));
    object.insert(
        "maxRetryWait".to_owned(),
        seconds_number(config.max_retry_wait),
    );
    object.insert(
        "waitTimeout".to_owned(),
        seconds_number(crate::defaults::WAIT_TIMEOUT),
    );
    object.insert(
        "backoffBase".to_owned(),
        seconds_number(crate::defaults::BACKOFF_BASE),
    );
    object.insert(
        "backoffCap".to_owned(),
        seconds_number(crate::defaults::BACKOFF_CAP),
    );
    object.insert(
        "retryAfterJitter".to_owned(),
        Value::Array(vec![
            normalise::number(0.0),
            seconds_number(crate::defaults::RETRY_AFTER_JITTER),
        ]),
    );
    object.insert(
        "conflictMinimumWait".to_owned(),
        seconds_number(crate::defaults::CONFLICT_MINIMUM_WAIT),
    );
    object.insert(
        "conflictIntervalCap".to_owned(),
        seconds_number(crate::defaults::CONFLICT_INTERVAL_CAP),
    );
    object.insert(
        "startSearchConflictBudget".to_owned(),
        seconds_number(crate::defaults::START_SEARCH_CONFLICT_BUDGET),
    );
    object.insert(
        "bodyInactivityLimit".to_owned(),
        seconds_number(client.inner.seams.body_inactivity_limit),
    );
    object.insert(
        "serverSynchronousWait".to_owned(),
        seconds_number(crate::defaults::SERVER_SYNCHRONOUS_WAIT),
    );
    object.insert(
        "asyncFirstMargin".to_owned(),
        seconds_number(crate::defaults::ASYNC_FIRST_MARGIN),
    );
    object.insert(
        "pollGaps".to_owned(),
        Value::Array(
            crate::defaults::POLL_GAPS
                .iter()
                .map(|gap| seconds_number(*gap))
                .collect(),
        ),
    );
    object.insert(
        "pollInterval".to_owned(),
        seconds_number(crate::defaults::POLL_INTERVAL),
    );
    object.insert(
        "bodyExcerptLength".to_owned(),
        Value::from(crate::defaults::BODY_EXCERPT_LENGTH),
    );
    object.insert(
        "webhookMaxBodyBytes".to_owned(),
        Value::from(crate::defaults::WEBHOOK_MAX_BODY_BYTES),
    );
    object.insert(
        "webhookTolerance".to_owned(),
        seconds_number(crate::defaults::WEBHOOK_TOLERANCE),
    );
    object.insert(
        "idempotencyKeyRetention".to_owned(),
        seconds_number(crate::defaults::IDEMPOTENCY_KEY_RETENTION),
    );
    object.insert(
        "idempotencyKeyClaimTimeout".to_owned(),
        seconds_number(crate::defaults::IDEMPOTENCY_KEY_CLAIM_TIMEOUT),
    );
    object.insert(
        "iterateSearchesCount".to_owned(),
        Value::from(crate::defaults::ITERATE_SEARCHES_COUNT),
    );
    Value::Object(object)
}

struct Played {
    steps: HashMap<String, StepSuccessFull>,
    failures: Vec<String>,
}

async fn play_steps(scenario: &Value, client: &Client, runtime: &Runtime) -> Played {
    let mut steps = HashMap::new();
    let mut failures = Vec::new();
    let scenario_steps = scenario
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cancels: Vec<Value> = scenario_steps
        .iter()
        .filter(|step| step.get("cancel").is_some())
        .cloned()
        .collect();
    for step in &scenario_steps {
        if step.get("cancel").is_some() {
            continue;
        }
        let calls: Vec<Value> = step
            .get("parallel")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| vec![step.clone()]);
        if let Some(at) = step.get("at").and_then(number_of) {
            let target = Duration::from_secs_f64(at.max(0.0));
            if target < runtime.elapsed() {
                failures.push(format!(
                    "step {} at {at} is before the previous step ended",
                    step.get("id").and_then(Value::as_str).unwrap_or("")
                ));
                break;
            }
            let instant = runtime.instant_at(target);
            if instant > tokio::time::Instant::now() {
                tokio::time::sleep_until(instant).await;
            }
            tokio::task::yield_now().await;
        }
        let step_start = runtime.elapsed();
        let mut cancel_targets: HashMap<String, Duration> = HashMap::new();
        for cancel in &cancels {
            let target_id = cancel.get("cancel").and_then(Value::as_str).unwrap_or("");
            if !calls
                .iter()
                .any(|call| call.get("id").and_then(Value::as_str) == Some(target_id))
            {
                continue;
            }
            let Some(at) = cancel.get("at").and_then(number_of) else {
                continue;
            };
            let at = at.max(0.0);
            let target = Duration::from_secs_f64(at);
            if target < step_start {
                failures.push(format!(
                    "cancel {} at {at} is before its target {target_id} started",
                    cancel.get("id").and_then(Value::as_str).unwrap_or("")
                ));
                continue;
            }
            cancel_targets.insert(target_id.to_owned(), target);
        }
        for call in &calls {
            let call_id = call
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let call_name = call.get("call").and_then(Value::as_str).unwrap_or("");
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            let client_clone = client.clone();
            let outcomes = runtime.outcomes.clone();
            let outcome = if let Some(target) = cancel_targets.get(&call_id).copied() {
                let call_future = call_one(&client_clone, call_name, args, &outcomes);
                let cancel_future = tokio::time::sleep_until(runtime.instant_at(target));
                tokio::pin!(call_future);
                tokio::pin!(cancel_future);
                tokio::select! {
                    biased;
                    () = &mut cancel_future => StepSuccessFull {
                        outcome: StepOutcome::Cancelled,
                        success: None,
                    },
                    result = &mut call_future => finish_call(result),
                }
            } else {
                finish_call(call_one(&client_clone, call_name, args, &outcomes).await)
            };
            lock(&runtime.outcomes).insert(call_id.clone(), outcome.outcome.clone());
            steps.insert(call_id.clone(), outcome);
        }
    }
    Played { steps, failures }
}

fn finish_call(result: Result<StepSuccess, CallFailure>) -> StepSuccessFull {
    match result {
        Ok(success) => StepSuccessFull {
            outcome: StepOutcome::Value(success.value.clone()),
            success: Some(success),
        },
        Err(CallFailure::Sdk(error)) => StepSuccessFull {
            outcome: StepOutcome::Error(Arc::new(error)),
            success: None,
        },
        Err(CallFailure::Binding(message)) => StepSuccessFull {
            outcome: StepOutcome::Binding(message),
            success: None,
        },
        Err(CallFailure::Harness(message)) => StepSuccessFull {
            outcome: StepOutcome::Error(Arc::new(Error::configuration(message))),
            success: None,
        },
    }
}
