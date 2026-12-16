//! Validated client configuration: the API key, environment, base URL and options.

use core::time::Duration;
use std::sync::Arc;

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

/// Whether a raw URL host is loopback for plain `http`.
fn is_loopback(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") || host == "[::1]" {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 || parts.first().copied() != Some("127") {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && (*part == "0" || !part.starts_with('0'))
            && part.parse::<u16>().is_ok_and(|value| value <= 255)
    })
}

fn is_dot_segment(segment: &str) -> bool {
    let lowered = segment.to_ascii_lowercase();
    let replaced = lowered.replace("%2e", ".");
    replaced == "." || replaced == ".."
}

fn has_control_or_whitespace(value: &str) -> bool {
    value
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
}

/// Validates an origin plus version path, as written; the message never includes userinfo.
#[expect(
    clippy::too_many_lines,
    reason = "the base URL validation rules read best together in one place"
)]
pub(crate) fn validate_base_url(base_url: &str) -> Result<String, Error> {
    if base_url.is_empty() {
        return Err(Error::configuration(format!(
            "The base URL is empty. Include the API version, for example {LIVE_BASE_URL}."
        )));
    }
    if base_url.chars().next().is_some_and(char::is_whitespace)
        || base_url.chars().last().is_some_and(char::is_whitespace)
    {
        return Err(Error::configuration(
            "The base URL has leading or trailing whitespace, which the SDK never trims.",
        ));
    }
    if has_control_or_whitespace(base_url) {
        return Err(Error::configuration(
            "The base URL must not contain whitespace or control characters.",
        ));
    }
    if base_url.contains('\\') {
        return Err(Error::configuration(
            "The base URL must use forward slashes, not backslashes.",
        ));
    }
    if base_url.contains('?') || base_url.contains('#') {
        return Err(Error::configuration(
            "The base URL must not have a query or a fragment.",
        ));
    }
    let candidate = base_url.strip_suffix('/').unwrap_or(base_url);
    let Some((scheme, rest)) = candidate.split_once("://") else {
        return Err(Error::configuration("The base URL isn't a valid URL."));
    };
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return Err(Error::configuration(
            "The base URL must be an https URL, except to a loopback host.",
        ));
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::new()),
    };
    if authority.contains('@') {
        return Err(Error::configuration(
            "The base URL must not hold a user name or password; the API key goes in the api_key argument.",
        ));
    }
    let (host, port) = split_host_port(authority)?;
    if host.is_empty() {
        return Err(Error::configuration("The base URL has no host."));
    }
    if !host.is_ascii() {
        return Err(Error::configuration(
            "The base URL host must be ASCII; write an internationalised name in its xn-- form.",
        ));
    }
    if let Some(port) = port {
        if port.is_empty() {
            return Err(Error::configuration(
                "The base URL has an empty port. Write a port from 1 to 65535, or leave out the colon.",
            ));
        }
        if !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::configuration(
                "The base URL port must be from 1 to 65535.",
            ));
        }
        let Ok(number) = port.parse::<u32>() else {
            return Err(Error::configuration(
                "The base URL port must be from 1 to 65535.",
            ));
        };
        if !(1..=65_535).contains(&number) {
            return Err(Error::configuration(
                "The base URL port must be from 1 to 65535.",
            ));
        }
    }
    if path.is_empty() || path == "/" {
        return Err(Error::configuration(format!(
            "The base URL {candidate} has no path. Include the API version, for example {LIVE_BASE_URL}."
        )));
    }
    let segments: Vec<&str> = path.strip_prefix('/').unwrap_or(&path).split('/').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(Error::configuration(
            "The base URL has an empty path segment (//).",
        ));
    }
    if segments.iter().any(|segment| is_dot_segment(segment)) {
        return Err(Error::configuration(
            "The base URL path must not contain dot segments; the SDK never resolves them.",
        ));
    }
    if segments.last() == Some(&"v1") {
        return Err(Error::configuration(format!(
            "The base URL {candidate} points at API v1, which this SDK doesn't support. Use /v1.1 instead, for example {LIVE_BASE_URL}."
        )));
    }
    if scheme.eq_ignore_ascii_case("http") && !is_loopback(host) {
        return Err(Error::configuration(
            "Plain http base URLs are allowed only to a loopback host.",
        ));
    }
    Ok(candidate.to_owned())
}

/// Splits an authority into its host (brackets kept) and optional port text.
fn split_host_port(authority: &str) -> Result<(&str, Option<&str>), Error> {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err(Error::configuration("The base URL isn't a valid URL."));
        };
        let host = authority.get(..end + 2).unwrap_or(authority);
        let after = authority.get(end + 2..).unwrap_or("");
        if after.is_empty() {
            return Ok((host, None));
        }
        let Some(port) = after.strip_prefix(':') else {
            return Err(Error::configuration("The base URL isn't a valid URL."));
        };
        return Ok((host, Some(port)));
    }
    if let Some(index) = authority.rfind(':') {
        Ok((
            authority.get(..index).unwrap_or(""),
            Some(authority.get(index + 1..).unwrap_or("")),
        ))
    } else {
        Ok((authority, None))
    }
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
