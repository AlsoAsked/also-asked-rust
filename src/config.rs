//! Validated client configuration: the API key, environment, base URL and options.

use core::time::Duration;
use std::sync::Arc;

use url::{Host, Url};

use crate::defaults::{LIVE_BASE_URL, MAX_RETRIES, MAX_RETRY_WAIT, SANDBOX_BASE_URL, VERSION};
use crate::{Environment, Error};

/// The client's optional logging callback.
pub(crate) type Logger = Arc<dyn Fn(&str) + Send + Sync>;

/// The validated, immutable configuration of a client.
#[derive(Clone)]
pub(crate) struct Config {
    pub api_key: String,
    pub environment: Option<Environment>,
    pub base_url: String,
    pub request_timeout: Option<Duration>,
    pub max_retries: u32,
    pub max_retry_wait: Duration,
    pub user_agent: String,
    pub logger: Option<Logger>,
}

/// The user-agent value: `also-asked-rust/<version> (<runtime>/<version>)`, plus any suffix.
fn user_agent(suffix: Option<&str>) -> String {
    // The contract's form has no space before the slash: "(<runtime>/<version>)".
    let mut value = format!("also-asked-rust/{VERSION} (rustc/{})", rustc_version());
    if let Some(suffix) = suffix {
        value.push(' ');
        value.push_str(suffix);
    }
    value
}

/// The compiler version in the `User-Agent`, or `unknown` when it isn't known.
fn rustc_version() -> String {
    env!("ALSOASKED_RUSTC_VERSION").to_owned()
}

/// Checks that an API key is non-empty visible ASCII, never including it in an error.
pub(crate) fn validate_api_key(api_key: &str) -> Result<(), Error> {
    if api_key.is_empty() {
        return Err(Error::configuration("The API key is empty."));
    }
    if api_key
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(Error::configuration(
            "The API key contains whitespace or control characters.",
        ));
    }
    if !api_key.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err(Error::configuration(
            "The API key contains characters outside printable ASCII.",
        ));
    }
    Ok(())
}

/// Validates a `user_agent_suffix`: printable ASCII only.
pub(crate) fn validate_user_agent_suffix(suffix: &str) -> Result<(), Error> {
    if suffix.chars().any(char::is_control) {
        return Err(Error::configuration(
            "user_agent_suffix must be text without control characters.",
        ));
    }
    if !suffix.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Err(Error::configuration(
            "user_agent_suffix must be printable ASCII.",
        ));
    }
    Ok(())
}

/// Infers the environment from the key prefix.
pub(crate) fn infer_environment(api_key: &str) -> Option<Environment> {
    if api_key.starts_with("aa-live-") {
        Some(Environment::LIVE)
    } else if api_key.starts_with("aa-sandbox-") {
        Some(Environment::SANDBOX)
    } else {
        None
    }
}

const UNRECOGNISED_PREFIX: &str = "The API key's prefix isn't recognised; pass base_url to use it.";

/// Resolves the environment from the key prefix and the `environment` assertion.
pub(crate) fn resolve_environment(
    api_key: &str,
    asserted: Option<Environment>,
    has_base_url: bool,
) -> Result<Option<Environment>, Error> {
    let inferred = infer_environment(api_key);
    let Some(asserted) = asserted else {
        return Ok(inferred);
    };
    if let Some(inferred) = &inferred
        && inferred != &asserted
    {
        return Err(Error::configuration(format!(
            "The API key is for {inferred}, not {asserted}."
        )));
    }
    if asserted.as_str() != "live" && asserted.as_str() != "sandbox" {
        return Err(Error::configuration(
            "environment must be 'live' or 'sandbox'.",
        ));
    }
    if inferred.is_none() && !has_base_url {
        return Err(Error::configuration(UNRECOGNISED_PREFIX));
    }
    Ok(Some(asserted))
}

/// Whether the parsed URL's host is loopback for plain `http`.
fn is_loopback(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    }
}

/// Validates an origin plus version path with the standard URL parser; the message never includes
/// userinfo.
pub(crate) fn validate_base_url(base_url: &str) -> Result<String, Error> {
    let mut url = Url::parse(base_url)
        .map_err(|_| Error::configuration("The base URL isn't a valid URL."))?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err(Error::configuration(
            "The base URL must be an https URL, except to a loopback host.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::configuration(
            "The base URL must not hold a user name or password; the API key goes in the api_key argument.",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(Error::configuration(
            "The base URL must not have a query or a fragment.",
        ));
    }
    let Some(host) = url.host() else {
        return Err(Error::configuration("The base URL has no host."));
    };
    if url.scheme() == "http" && !is_loopback(&host) {
        return Err(Error::configuration(
            "Plain http base URLs are allowed only to a loopback host.",
        ));
    }
    let trimmed = url
        .path()
        .strip_suffix('/')
        .unwrap_or(url.path())
        .to_owned();
    if trimmed.is_empty() {
        return Err(Error::configuration(format!(
            "The base URL has no path. Include the API version, for example {LIVE_BASE_URL}."
        )));
    }
    if trimmed.rsplit('/').next() == Some("v1") {
        return Err(Error::configuration(format!(
            "The base URL points at API v1, which this SDK doesn't support. Use /v1.1 instead, for example {LIVE_BASE_URL}."
        )));
    }
    url.set_path(&trimmed);
    Ok(url.to_string())
}

/// Builds a configuration, validating the key, options, environment and base URL.
pub(crate) struct ConfigOptions<'a> {
    pub api_key: &'a str,
    pub environment: Option<Environment>,
    pub base_url: Option<&'a str>,
    pub request_timeout: Option<Duration>,
    pub max_retries: Option<u32>,
    pub max_retry_wait: Option<Duration>,
    pub user_agent_suffix: Option<&'a str>,
    pub logger: Option<Logger>,
}

pub(crate) fn make_config(options: ConfigOptions<'_>) -> Result<Config, Error> {
    let ConfigOptions {
        api_key,
        environment,
        base_url,
        request_timeout,
        max_retries,
        max_retry_wait,
        user_agent_suffix,
        logger,
    } = options;
    validate_api_key(api_key)?;
    if request_timeout.is_some_and(|timeout| timeout.is_zero()) {
        return Err(Error::configuration("request_timeout must be above zero."));
    }
    if let Some(suffix) = user_agent_suffix {
        validate_user_agent_suffix(suffix)?;
    }
    let environment = resolve_environment(api_key, environment, base_url.is_some())?;
    let resolved_base = if let Some(url) = base_url {
        validate_base_url(url)?
    } else {
        let Some(environment) = environment.as_ref() else {
            return Err(Error::configuration(UNRECOGNISED_PREFIX));
        };
        if environment.as_str() == "live" {
            LIVE_BASE_URL.to_owned()
        } else {
            SANDBOX_BASE_URL.to_owned()
        }
    };
    Ok(Config {
        api_key: api_key.to_owned(),
        environment,
        base_url: resolved_base,
        request_timeout,
        max_retries: max_retries.unwrap_or(MAX_RETRIES),
        max_retry_wait: max_retry_wait.unwrap_or(MAX_RETRY_WAIT),
        user_agent: user_agent(user_agent_suffix),
        logger,
    })
}
