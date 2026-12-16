//! Running one conformance scenario in process or through the mock server.

use core::time::Duration;
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::Timestamp;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::conformance::checks::{check_error, check_outcome};
use crate::conformance::clock::{VirtualClock, parse_clock_start};
use crate::conformance::corpus::{
    Contract, api_key_of, base64_decode, load_vector, number_of, replace_placeholders, seconds,
    vector_key,
};
use crate::conformance::mock::MockServer;
use crate::conformance::normalise;
use crate::conformance::script::{MarkerTransport, ScriptState, ScriptedTransport};
use crate::conformance::state::{StepOutcome, StepSuccess};
use crate::seams::Seams;
use crate::transport::Transport;
use crate::{Client, Coordinates, Environment, Error, IdempotencyKey, Language, Region};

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

/// One scenario result.
#[derive(Clone)]
pub(crate) struct RunResult {
    pub status: String,
    pub pass: Vec<String>,
    pub reason: Option<String>,
    pub note: Option<String>,
    pub not_applicable: Option<HashMap<String, String>>,
}

impl RunResult {
    fn result(failures: &[String], pass: Pass, note: Option<String>) -> Self {
        if failures.is_empty() {
            Self {
                status: "passed".to_owned(),
                pass: vec![pass.name().to_owned()],
                reason: None,
                note,
                not_applicable: None,
            }
        } else {
            Self {
                status: "failed".to_owned(),
                pass: vec![pass.name().to_owned()],
                reason: Some(
                    failures
                        .iter()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
                note,
                not_applicable: None,
            }
        }
    }
}

/// A failure while preparing a call: the SDK's error, or a runner/harness error.
enum CallFailure {
    Sdk(Error),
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

    fn failures(&self) -> Vec<String> {
        let Some(values) = &self.values else {
            return Vec::new();
        };
        let asked = *lock(&self.asked);
        if asked > values.len() {
            vec![format!(
                "the SDK asked for {asked} keys, but the scenario lists {}",
                values.len()
            )]
        } else {
            Vec::new()
        }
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

/// A scenario's runtime seams and shared step outcomes.
struct Runtime {
    clock: Arc<VirtualClock>,
    seams: Seams,
    key_seam: Arc<KeySeam>,
    outcomes: Arc<Mutex<HashMap<String, StepOutcome>>>,
    deadlines: Arc<Mutex<HashMap<Instant, Duration>>>,
}

impl Runtime {
    fn new(scenario: &Value, body_limit: Duration) -> Self {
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
        let clock = Arc::new(VirtualClock::new(start, sleep_overrun));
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
        let now_clock = clock.clone();
        let mono_clock = clock.clone();
        let sleep_clock = clock.clone();
        let wait_clock = clock.clone();
        let key_seam_for_seams = key_seam.clone();
        let random_for_seams = random.clone();
        let deadlines: Arc<Mutex<HashMap<Instant, Duration>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let deadline_map = deadlines.clone();
        let seams = Seams {
            now: Arc::new(move || now_clock.now()),
            mono: Arc::new(move || mono_clock.mono()),
            sleep: Arc::new(move |duration| {
                let clock = sleep_clock.clone();
                Box::pin(async move { clock.sleep(duration).await })
            }),
            random: Arc::new(move || random_for_seams.draw()),
            key: Arc::new(move || key_seam_for_seams.next()),
            body_inactivity_limit: body_limit,
            deadline_remaining: Arc::new(move |instant| {
                if let Some(duration) = lock(&deadline_map).get(&instant).copied() {
                    duration
                } else {
                    instant.saturating_duration_since(Instant::now())
                }
            }),
            wait_until: Arc::new(move |end| {
                wait_clock.register_bound(end);
                let clock = wait_clock.clone();
                Box::pin(async move { clock.wait_cancel(end).await })
            }),
        };
        Self {
            clock,
            seams,
            key_seam,
            outcomes: Arc::new(Mutex::new(HashMap::new())),
            deadlines,
        }
    }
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

fn deadline_from(
    value: &Value,
    deadlines: &Arc<Mutex<HashMap<Instant, Duration>>>,
) -> Result<Instant, Error> {
    let duration = call_duration(value, "deadline")?;
    let instant = Instant::now()
        .checked_add(duration)
        .unwrap_or_else(Instant::now);
    lock(deadlines).insert(instant, duration);
    Ok(instant)
}

type ScriptHandle = Option<Arc<Mutex<ScriptState>>>;

mod support {
    use crate::{PartialFailure, Transport};
    include!("../../examples/support/my_http_client.rs");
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
        let scripted = ScriptedTransport::new(
            scenario,
            runtime.clock.clone(),
            base_path_of(&effective_base),
            api_key.clone(),
            runtime.outcomes.clone(),
            seams.body_inactivity_limit,
        );
        script_state = Some(scripted.state.clone());
        let transport: Arc<dyn Transport> = if http_kind == "marker-header" {
            Arc::new(MarkerTransport { inner: scripted })
        } else {
            Arc::new(scripted)
        };
        builder = builder.http_client(ArcTransport { inner: transport });
    } else if let Some(proxy_url) = proxy_url {
        let transport = crate::transport::ReqwestTransport::with_proxy(
            seams.body_inactivity_limit,
            Some(&proxy_url),
        )?;
        builder = builder.http_client(transport);
    } else if http_kind == "marker-header" {
        let transport = crate::transport::ReqwestTransport::new(seams.body_inactivity_limit)?;
        builder = builder.http_client(MarkerTransport { inner: transport });
    } else if http_kind == "default" {
        let transport = support::MyHttpClient::new(Arc::new(AtomicUsize::new(0)), true, None)
            .map_err(|error| Error::configuration(error.to_string()))?;
        builder = builder.http_client(transport);
    } else if http_kind == "readme-form" {
        let transport = support::MyHttpClient::new(Arc::new(AtomicUsize::new(0)), false, None)
            .map_err(|error| Error::configuration(error.to_string()))?;
        builder = builder.http_client(transport);
    }
    let client = builder.build()?;
    Ok((client, script_state))
}

/// A delegating transport so an `Arc<dyn Transport>` fits the generic builder method.
struct ArcTransport {
    inner: Arc<dyn Transport>,
}

impl core::fmt::Debug for ArcTransport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ArcTransport").finish_non_exhaustive()
    }
}

impl Transport for ArcTransport {
    fn send(
        &self,
        request: http::Request<bytes::Bytes>,
        timeout: Duration,
    ) -> core::pin::Pin<
        Box<
            dyn Future<
                    Output = Result<
                        http::Response<bytes::Bytes>,
                        Box<dyn std::error::Error + Send + Sync>,
                    >,
                > + Send
                + '_,
        >,
    > {
        self.inner.send(request, timeout)
    }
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

fn timestamp_from_seconds(value: f64) -> Timestamp {
    let seconds = value.trunc();
    let nanos = ((value - seconds) * 1_000_000_000.0).round();
    let seconds = seconds_to_i64(seconds);
    let nanos = nanos_to_i32(nanos);
    Timestamp::new(seconds, nanos).unwrap_or(Timestamp::UNIX_EPOCH)
}

fn seconds_to_i64(value: f64) -> i64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scenario timestamps are small integral numbers of seconds"
    )]
    {
        value as i64
    }
}

fn nanos_to_i32(value: f64) -> i32 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a fractional second's nanoseconds fit in i32"
    )]
    {
        value as i32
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
    deadlines: &Arc<Mutex<HashMap<Instant, Duration>>>,
) -> Result<StepSuccess, CallFailure> {
    let resolved = resolve_arg(&args, outcomes).map_err(CallFailure::Harness)?;
    let argument_map = resolved.as_object().cloned().unwrap_or_default();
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
                builder = builder.deadline(deadline_from(deadline, deadlines)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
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
                builder = builder.deadline(deadline_from(deadline, deadlines)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
            })
        }
        "op.getAccount" => {
            ensure_allowed(call, &argument_map, &[])?;
            let account = client.get_account().await?;
            Ok(StepSuccess {
                value: normalise::account(&account),
                meta: Some(normalise::meta(&account.meta)),
                forms: vec![format!("{account:?}")],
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
                builder = builder.deadline(deadline_from(deadline, deadlines)?);
            }
            let search = builder.await?;
            Ok(StepSuccess {
                value: normalise::search(&search),
                meta: search.meta.as_ref().map(normalise::meta),
                forms: vec![format!("{search:?}")],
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
            })
        }
        "helper.newIdempotencyKey" => {
            ensure_allowed(call, &argument_map, &[])?;
            let key = client.new_idempotency_key();
            Ok(StepSuccess {
                value: Value::String(key.as_str().to_owned()),
                meta: None,
                forms: vec![format!("{key}"), format!("{key:?}")],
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
            let body = vector
                .get("body")
                .and_then(|body| body.get("base64"))
                .and_then(Value::as_str)
                .map(base64_decode)
                .unwrap_or_default();
            let key = vector_key(&vector);
            let mut headers = http::HeaderMap::new();
            if let Some(pairs) = vector.get("headers").and_then(Value::as_array) {
                for pair in pairs {
                    let Some(header_name) = pair.get(0).and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(header_value) = pair.get(1).and_then(Value::as_str) else {
                        continue;
                    };
                    if let Ok(value) = http::HeaderValue::from_bytes(header_value.as_bytes())
                        && let Ok(name) =
                            http::header::HeaderName::from_bytes(header_name.as_bytes())
                    {
                        headers.append(name, value);
                    }
                }
            }
            let now = vector
                .get("now")
                .and_then(number_of)
                .map_or(Timestamp::UNIX_EPOCH, timestamp_from_seconds);
            let event = crate::webhook::verify_webhook_at(&body, &headers, &key, now)?;
            Ok(StepSuccess {
                value: normalise::event(&event),
                meta: None,
                forms: vec![format!("{event:?}")],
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
            })
        }
        "method.close" => Ok(StepSuccess {
            value: Value::Null,
            meta: None,
            forms: Vec::new(),
        }),
        other => Err(CallFailure::Harness(format!("unknown call {other}"))),
    }
}

/// Runs one scenario pass.
#[expect(
    clippy::too_many_lines,
    reason = "running a scenario sets up the pass, plays the steps and applies every expectation"
)]
pub(crate) async fn run_scenario(
    scenario_id: &str,
    case_name: Option<&str>,
    pass: Pass,
    server: Option<&MockServer>,
) -> RunResult {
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
    if pass == Pass::InProcess && wire_only {
        return RunResult {
            status: "passed".to_owned(),
            pass: Vec::new(),
            reason: None,
            note: None,
            not_applicable: Some(HashMap::from([(
                "in-process".to_owned(),
                "wire-only scenario".to_owned(),
            )])),
        };
    }
    if pass == Pass::Socket
        && scenario_id == "requests/secrets-redaction"
        && case_name == Some("injected")
    {
        return RunResult {
            status: "passed".to_owned(),
            pass: Vec::new(),
            reason: None,
            note: None,
            not_applicable: Some(HashMap::from([(
                "socket".to_owned(),
                "reqwest's default client follows redirects; the README's injected transport turns them off"
                    .to_owned(),
            )])),
        };
    }
    let scenario_file = crate::conformance::corpus::load_scenario(scenario_id, case_name);
    let scenario = scenario_file;
    let mut placeholders = crate::conformance::corpus::in_process_placeholders();
    let session_id;
    let mock_base;
    if pass == Pass::Socket {
        let Some(server) = server else {
            return RunResult {
                status: "failed".to_owned(),
                pass: vec![pass.name().to_owned()],
                reason: Some("the socket pass needs the mock server".to_owned()),
                note: None,
                not_applicable: None,
            };
        };
        let time_scale = if wire_only { 1.0 } else { 0.01 };
        let created = match server
            .create_session(scenario_id, case_name, time_scale)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                return RunResult {
                    status: "failed".to_owned(),
                    pass: vec![pass.name().to_owned()],
                    reason: Some(format!("could not open a mock session: {error}")),
                    note: None,
                    not_applicable: None,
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
    let body_limit = body_limit_of(&scenario);
    let runtime = Runtime::new(&scenario, body_limit);
    let secret_key = api_key_of(&scenario);
    let record_proxy = pass == Pass::Socket
        && scenario
            .get("expect")
            .and_then(|expect| expect.get("proxySawConnect"))
            .and_then(Value::as_str)
            == Some("record");
    if record_proxy && let Some(server) = server {
        drop(server.clear_connects().await);
    }
    let built = build_client(
        &scenario,
        &placeholders,
        &runtime,
        pass,
        mock_base.as_deref(),
    );
    let (client, script_state) = match built {
        Ok(built) => built,
        Err(error) => return construct_failure(&scenario, &error, &runtime, pass),
    };
    let expected = scenario.get("expect").cloned().unwrap_or(Value::Null);
    let mut failures = Vec::new();
    if let Some(construct) = expected.get("construct") {
        if let Some(want_error) = construct.get("error") {
            failures.push("c1: construction succeeded".to_owned());
            let _ = want_error;
        } else {
            let values = construction_value(&client);
            if let Some(want_value) = construct.get("value") {
                failures.extend(
                    normalise::missing(Some(&values), want_value, "value")
                        .into_iter()
                        .map(|problem| format!("c1: {problem}")),
                );
            }
            if construct.get("secretsAbsent").and_then(Value::as_bool) == Some(true) {
                let forms = [format!("{client:?}")];
                if forms.iter().any(|form| form.contains(&secret_key)) && !secret_key.is_empty() {
                    failures
                        .push("c1: secretsAbsent: the API key appears in the client".to_owned());
                }
            }
        }
    }
    if expected
        .get("construct")
        .is_some_and(|construct| construct.get("error").is_some())
    {
        return RunResult::result(&failures, pass, None);
    }
    let start_mono = runtime.clock.mono();
    let start_real = Instant::now();
    let played = play_steps(&scenario, &expected, &client, &runtime).await;
    failures.extend(played.failures);
    if let Some(script) = &script_state {
        let state = lock(script);
        failures.extend(state.failures.iter().cloned());
        failures.extend(
            state
                .unexpected
                .iter()
                .map(|request| format!("unexpected request {request}")),
        );
        let consumed = if state.lanes.is_empty() {
            state.pointer
        } else {
            state.lane_positions.iter().sum()
        };
        if state.exchanges.len() > consumed {
            failures.push(format!(
                "unconsumed exchanges: {}",
                state.exchanges.len() - consumed
            ));
        }
    }
    failures.extend(runtime.key_seam.failures());
    let elapsed = runtime.clock.mono().saturating_sub(start_mono);
    let expected_steps = expected
        .get("steps")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (step_id, want) in &expected_steps {
        let Some(step) = played.steps.get(step_id) else {
            failures.push(format!("{step_id}: step did not run"));
            continue;
        };
        let secrets = step_secrets(&scenario, step_id, &secret_key);
        failures.extend(check_outcome(
            step_id,
            &step.outcome,
            step.success.as_ref(),
            want,
            &secrets,
            Contract::get(),
        ));
    }
    if let Some(elapsed_want) = expected.get("elapsed") {
        let min = elapsed_want
            .get("min")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let max = elapsed_want
            .get("max")
            .and_then(Value::as_f64)
            .unwrap_or(f64::INFINITY);
        let seconds = elapsed.as_secs_f64();
        if seconds + 1e-6 < min || seconds > max + 1e-6 {
            failures.push(format!("elapsed {seconds} outside {min}..{max}"));
        }
    }
    if let Some(max_real) = expected
        .get("realTime")
        .and_then(|real| real.get("max"))
        .and_then(Value::as_f64)
    {
        let real = start_real.elapsed().as_secs_f64();
        if real > max_real {
            failures.push(format!("realTime {real} over {max_real}"));
        }
    }
    if let Some(distinct) = expected.get("distinctSteps").and_then(Value::as_array) {
        let mut seen: HashMap<String, String> = HashMap::new();
        for id in distinct.iter().filter_map(Value::as_str) {
            let Some(step) = played.steps.get(id) else {
                failures.push(format!("distinctSteps: step {id} returned no value"));
                continue;
            };
            match &step.outcome {
                StepOutcome::Value(value) => {
                    let text = value.to_string();
                    if let Some(earlier) = seen.get(&text) {
                        failures.push(format!(
                            "distinctSteps: steps {earlier} and {id} returned the same value"
                        ));
                    } else {
                        seen.insert(text, id.to_owned());
                    }
                }
                _ => failures.push(format!("distinctSteps: step {id} returned no value")),
            }
        }
    }
    if let Some(distinct) = expected
        .get("distinctIdempotencyKeys")
        .and_then(Value::as_array)
    {
        let ids: Vec<&str> = distinct.iter().filter_map(Value::as_str).collect();
        let mut keys: Vec<Option<String>> = Vec::new();
        if let Some(script) = &script_state {
            let state = lock(script);
            for id in &ids {
                keys.push(state.exchange_keys.get(*id).cloned().flatten());
            }
        }
        if !ids.is_empty() && keys.iter().all(Option::is_some) {
            let unique: std::collections::HashSet<String> =
                keys.iter().flatten().cloned().collect();
            if unique.len() != keys.len() {
                failures.push(format!(
                    "distinctIdempotencyKeys: Idempotency-Key values of {} must all differ",
                    ids.join(", ")
                ));
            }
        }
    }
    let mut note = None;
    if pass == Pass::Socket
        && let (Some(server), Some(session_id)) = (server, session_id.as_deref())
    {
        match server.verdict(session_id).await {
            Ok(verdict) => {
                if let Some(list) = verdict.get("failures").and_then(Value::as_array) {
                    for failure in list.iter().filter_map(Value::as_str) {
                        failures.push(strip_exchange_prefix(failure));
                    }
                }
                if let Some(unconsumed) = verdict.get("unconsumed").and_then(Value::as_array)
                    && !unconsumed.is_empty()
                {
                    failures.push(format!("unconsumed {}", Value::Array(unconsumed.clone())));
                }
                if let Some(unchecked) = verdict.get("unchecked").and_then(Value::as_array) {
                    let remaining: Vec<Value> = unchecked
                        .iter()
                        .filter(|item| {
                            let text = item.as_str().unwrap_or("");
                            !text.contains("the reset comes before it is read")
                                && !text.contains("(checked in process)")
                        })
                        .cloned()
                        .collect();
                    if !remaining.is_empty() {
                        failures.push(format!("unchecked {}", Value::Array(remaining)));
                    }
                }
                failures.extend(check_distinct_socket(&verdict, &expected));
            }
            Err(error) => failures.push(format!("could not read the mock verdict: {error}")),
        }
    }
    if record_proxy && let Some(server) = server {
        let connects = server.connects().await.unwrap_or_default();
        note = Some(format!(
            "HTTPS_PROXY {}",
            if connects.is_empty() {
                "was not used"
            } else {
                "was used"
            }
        ));
    }
    RunResult::result(&failures, pass, note)
}

fn strip_exchange_prefix(text: &str) -> String {
    let rest = text.strip_prefix("exchange ");
    if let Some(rest) = rest
        && let Some(index) = rest.find(": ")
    {
        return rest.get(index + 2..).unwrap_or(text).to_owned();
    }
    text.to_owned()
}

fn check_distinct_socket(verdict: &Value, expected: &Value) -> Vec<String> {
    let Some(ids) = expected
        .get("distinctIdempotencyKeys")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    if ids.is_empty() {
        return Vec::new();
    }
    let Some(requests) = verdict.get("requests").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for request in requests {
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method != "POST" {
            continue;
        }
        if let Some(headers) = request.get("headers").and_then(Value::as_array) {
            for pair in headers {
                if pair
                    .get(0)
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case("Idempotency-Key"))
                    && let Some(value) = pair.get(1).and_then(Value::as_str)
                {
                    keys.push(value.to_owned());
                }
            }
        }
    }
    if keys.len() == ids.len()
        && keys.iter().collect::<std::collections::HashSet<_>>().len() != keys.len()
    {
        return vec!["distinctIdempotencyKeys: Idempotency-Key values must all differ".to_owned()];
    }
    Vec::new()
}

fn construct_failure(scenario: &Value, error: &Error, runtime: &Runtime, pass: Pass) -> RunResult {
    let expected = scenario.get("expect").cloned().unwrap_or(Value::Null);
    let secret = api_key_of(scenario);
    let secrets = vec![secret];
    let mut failures = Vec::new();
    if let Some(want) = expected
        .get("construct")
        .and_then(|construct| construct.get("error"))
    {
        failures.extend(check_error(
            "c1",
            error,
            want,
            &HashMap::new(),
            &secrets,
            Contract::get(),
        ));
    } else {
        failures.push(format!("c1: unexpected construction error: {error}"));
    }
    let _ = runtime;
    RunResult::result(&failures, pass, None)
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

#[expect(
    clippy::too_many_lines,
    reason = "the defaults dump lists every contract default in one map"
)]
fn defaults_dump(client: &Client) -> Value {
    let config: &Config = &client.inner.config;
    let mut object = Map::new();
    let mut timeouts = Map::new();
    timeouts.insert(
        "synchronousPerformSearchPost".to_owned(),
        normalise::number(
            config
                .request_timeout
                .unwrap_or(crate::defaults::REQUEST_TIMEOUT_SYNC_POST)
                .as_secs_f64(),
        ),
    );
    timeouts.insert(
        "other".to_owned(),
        normalise::number(
            config
                .request_timeout
                .unwrap_or(crate::defaults::REQUEST_TIMEOUT_OTHER)
                .as_secs_f64(),
        ),
    );
    object.insert("requestTimeout".to_owned(), Value::Object(timeouts));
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

fn step_secrets(scenario: &Value, step_id: &str, api_key: &str) -> Vec<String> {
    let mut secrets = vec![api_key.to_owned()];
    let calls: Vec<&Value> = scenario
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .flat_map(|step| {
                    step.get("parallel")
                        .and_then(Value::as_array)
                        .map_or_else(|| vec![step], |calls| calls.iter().collect())
                })
                .collect()
        })
        .unwrap_or_default();
    for call in calls {
        if call.get("id").and_then(Value::as_str) != Some(step_id) {
            continue;
        }
        if let Some(name) = call
            .get("args")
            .and_then(|args| args.get("vector"))
            .and_then(Value::as_str)
        {
            secrets.push(vector_key(&load_vector(name)));
        }
    }
    secrets.retain(|secret| !secret.is_empty());
    secrets
}

#[expect(
    clippy::too_many_lines,
    reason = "playing the steps runs sequential and parallel calls, timing and cancellation"
)]
async fn play_steps(
    scenario: &Value,
    expected: &Value,
    client: &Client,
    runtime: &Runtime,
) -> Played {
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
            if target < runtime.clock.mono() {
                failures.push(format!(
                    "step {} at {at} is before the previous step ended",
                    step.get("id").and_then(Value::as_str).unwrap_or("")
                ));
                break;
            }
            runtime.clock.advance_to(target);
            tokio::task::yield_now().await;
        }
        let step_start = runtime.clock.mono();
        let mut durations = Vec::new();
        for call in &calls {
            let call_id = call.get("id").and_then(Value::as_str).unwrap_or("");
            if let Some(args) = call.get("args").and_then(Value::as_object) {
                for name in ["waitTimeout", "deadline"] {
                    if let Some(bound) = args.get(name)
                        && let Some(amount) = bound.get("seconds").and_then(Value::as_f64)
                    {
                        durations.push(Duration::from_secs_f64(amount.max(0.0)));
                    }
                }
            }
            let _ = call_id;
        }
        runtime.clock.watch_bounds(&durations);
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
            runtime.clock.register_event(target);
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
            let deadlines = runtime.deadlines.clone();
            let outcome = if let Some(target) = cancel_targets.get(&call_id).copied() {
                let call_future = call_one(&client_clone, call_name, args, &outcomes, &deadlines);
                let cancel_future = runtime.clock.wait_cancel(target);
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
                finish_call(call_one(&client_clone, call_name, args, &outcomes, &deadlines).await)
            };
            lock(&runtime.outcomes).insert(call_id.clone(), outcome.outcome.clone());
            steps.insert(call_id.clone(), outcome);
        }
    }
    let _ = expected;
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
        Err(CallFailure::Harness(message)) => StepSuccessFull {
            outcome: StepOutcome::Error(Arc::new(Error::configuration(message))),
            success: None,
        },
    }
}

/// Merges a pass result into an existing result.
pub(crate) fn merge(existing: Option<RunResult>, next: RunResult) -> RunResult {
    let Some(existing) = existing else {
        return next;
    };
    let mut pass = existing.pass.clone();
    for name in next.pass {
        if !pass.contains(&name) {
            pass.push(name);
        }
    }
    let mut not_applicable = existing.not_applicable.unwrap_or_default();
    if let Some(next_not_applicable) = next.not_applicable {
        for (pass_name, reason) in next_not_applicable {
            not_applicable.insert(pass_name, reason);
        }
    }
    let failed = existing.status == "failed" || next.status == "failed";
    RunResult {
        status: if failed {
            "failed".to_owned()
        } else {
            "passed".to_owned()
        },
        pass,
        reason: existing.reason.or(next.reason),
        note: next.note.or(existing.note),
        not_applicable: if not_applicable.is_empty() {
            None
        } else {
            Some(not_applicable)
        },
    }
}
