//! The in-process transport that answers from a scenario's scripted exchanges.

use core::fmt;
use core::pin::Pin;
use core::time::Duration;
use std::collections::HashMap;
use std::error::Error as StdError;
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use http::header::HeaderName;
use http::{HeaderMap, HeaderValue};
use jiff::Timestamp;

use serde_json::{Map, Value};

use crate::conformance::clock::VirtualClock;
use crate::conformance::corpus::{base64_decode, reply_body};
use crate::conformance::normalise;
use crate::time::{format_imf_fixdate, parse_rfc3339};
use crate::transport::{PartialFailure, Transport};

/// The mutable state shared by the scripted transport.
pub(crate) struct ScriptState {
    pub clock: Arc<VirtualClock>,
    pub exchanges: Vec<Value>,
    pub base_path: String,
    pub pointer: usize,
    pub lanes: Vec<Vec<usize>>,
    pub lane_positions: Vec<usize>,
    pub lane_by_key: HashMap<String, usize>,
    pub lane_started: Vec<Option<Duration>>,
    pub window_starts: Vec<Duration>,
    pub requests: Vec<Value>,
    pub start: Timestamp,
    pub server_offset: f64,
    pub body_inactivity_limit: Duration,
}

/// A locked wrapper helper.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The in-process transport.
pub(crate) struct ScriptedTransport {
    pub state: Arc<Mutex<ScriptState>>,
}

impl fmt::Debug for ScriptedTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptedTransport").finish_non_exhaustive()
    }
}

impl ScriptedTransport {
    /// Creates the transport from a scenario.
    pub(crate) fn new(
        scenario: &Value,
        clock: Arc<VirtualClock>,
        base_path: String,
        body_inactivity_limit: Duration,
    ) -> Self {
        let exchanges = scenario
            .get("exchanges")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut window_starts = Vec::with_capacity(exchanges.len());
        let mut window = Duration::ZERO;
        for exchange in &exchanges {
            if let Some(start) = exchange
                .get("request")
                .and_then(|request| request.get("window"))
                .and_then(Value::as_array)
                .and_then(|window| window.first())
                .and_then(Value::as_f64)
            {
                window = duration_from_seconds(start);
            }
            window_starts.push(window);
        }
        let mut lane_indices: Vec<i64> = exchanges
            .iter()
            .filter_map(|exchange| exchange.get("lane").and_then(Value::as_i64))
            .collect();
        lane_indices.sort_unstable();
        lane_indices.dedup();
        let lanes: Vec<Vec<usize>> = lane_indices
            .iter()
            .map(|lane| {
                exchanges
                    .iter()
                    .enumerate()
                    .filter(|(_, exchange)| {
                        exchange.get("lane").and_then(Value::as_i64) == Some(*lane)
                    })
                    .map(|(index, _)| index)
                    .collect()
            })
            .collect();
        let lane_started = vec![None; lanes.len()];
        let lane_positions = vec![0; lanes.len()];
        let start = scenario
            .get("clock")
            .and_then(|clock| clock.get("start"))
            .and_then(Value::as_str)
            .and_then(parse_rfc3339)
            .unwrap_or(Timestamp::UNIX_EPOCH);
        let server_offset = scenario
            .get("clock")
            .and_then(|clock| clock.get("serverOffset"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        Self {
            state: Arc::new(Mutex::new(ScriptState {
                clock,
                exchanges,
                base_path,
                pointer: 0,
                lanes,
                lane_positions,
                lane_by_key: HashMap::new(),
                lane_started,
                window_starts,
                requests: Vec::new(),
                start,
                server_offset,
                body_inactivity_limit,
            })),
        }
    }
}

fn duration_from_seconds(value: f64) -> Duration {
    if value.is_finite() && value > 0.0 {
        Duration::from_secs_f64(value)
    } else {
        Duration::ZERO
    }
}

fn choose_exchange(
    state: &mut ScriptState,
    method: &str,
    path: &str,
    key: Option<&str>,
) -> Option<usize> {
    if state.lanes.is_empty() {
        let index = state.pointer;
        if index >= state.exchanges.len() {
            return None;
        }
        state.pointer = index.saturating_add(1);
        return Some(index);
    }
    if let Some(key) = key {
        if let Some(lane) = state.lane_by_key.get(key).copied() {
            let position = state.lane_positions.get(lane).copied().unwrap_or(0);
            let exchange = state
                .lanes
                .get(lane)
                .and_then(|lane| lane.get(position))
                .copied();
            if exchange.is_some()
                && let Some(slot) = state.lane_positions.get_mut(lane)
            {
                *slot = position.saturating_add(1);
            }
            return exchange;
        }
        let taken: Vec<usize> = state.lane_by_key.values().copied().collect();
        for lane in 0..state.lanes.len() {
            let position = state.lane_positions.get(lane).copied().unwrap_or(0);
            let remaining = state
                .lanes
                .get(lane)
                .is_some_and(|lane| position < lane.len());
            if remaining && !taken.contains(&lane) {
                state.lane_by_key.insert(key.to_owned(), lane);
                let exchange = state
                    .lanes
                    .get(lane)
                    .and_then(|lane| lane.get(position))
                    .copied();
                if let Some(slot) = state.lane_positions.get_mut(lane) {
                    *slot = position.saturating_add(1);
                }
                return exchange;
            }
        }
        return None;
    }
    for lane in 0..state.lanes.len() {
        let position = state.lane_positions.get(lane).copied().unwrap_or(0);
        let Some(index) = state
            .lanes
            .get(lane)
            .and_then(|lane| lane.get(position))
            .copied()
        else {
            continue;
        };
        let expected = state
            .exchanges
            .get(index)
            .and_then(|exchange| exchange.get("request"));
        let method_matches = expected
            .and_then(|request| request.get("method"))
            .and_then(Value::as_str)
            == Some(method);
        let path_matches = expected
            .and_then(|request| request.get("path"))
            .and_then(Value::as_str)
            == Some(path);
        if method_matches && path_matches {
            if let Some(slot) = state.lane_positions.get_mut(lane) {
                *slot = position.saturating_add(1);
            }
            return Some(index);
        }
    }
    None
}

fn single_header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(name)
        .iter()
        .next()
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

fn percent_decode_form(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes.get(index).copied().unwrap_or(b'%');
        if byte == b'+' {
            out.push(b' ');
            index += 1;
            continue;
        }
        if byte == b'%'
            && let (Some(high), Some(low)) = (bytes.get(index + 1), bytes.get(index + 2))
        {
            let decode = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            };
            if let (Some(high), Some(low)) = (decode(*high), decode(*low)) {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_pairs(query: Option<&str>) -> Vec<Value> {
    let Some(query) = query else {
        return Vec::new();
    };
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Value::Array(vec![
                Value::String(percent_decode_form(key)),
                Value::String(percent_decode_form(value)),
            ])
        })
        .collect()
}

fn header_pairs(headers: &HeaderMap) -> Vec<Value> {
    headers
        .iter()
        .map(|(name, value)| {
            Value::Array(vec![
                Value::String(name.as_str().to_owned()),
                Value::String(String::from_utf8_lossy(value.as_bytes()).into_owned()),
            ])
        })
        .collect()
}

impl Transport for ScriptedTransport {
    #[expect(
        clippy::too_many_lines,
        reason = "the scripted transport checks, delays, faults and answers one exchange"
    )]
    fn send(
        &self,
        request: http::Request<Bytes>,
        timeout: Duration,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<http::Response<Bytes>, Box<dyn StdError + Send + Sync>>>
                + Send
                + '_,
        >,
    > {
        let shared = self.state.clone();
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let method = parts.method.as_str().to_owned();
            let headers = parts.headers;
            let full_path = parts.uri.path().to_owned();
            let query = parts.uri.query().map(str::to_owned);
            let relative_path = {
                let state = lock(&shared);
                let stripped = full_path
                    .strip_prefix(&state.base_path)
                    .unwrap_or(&full_path);
                if stripped.is_empty() {
                    "/".to_owned()
                } else {
                    stripped.to_owned()
                }
            };
            let key_header = single_header(&headers, "Idempotency-Key");
            let query_pairs = query_pairs(query.as_deref());
            let header_pairs = header_pairs(&headers);
            let body_json = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
            let body_present = !body.is_empty();
            let time_to_headers = normalise::number(timeout.as_secs_f64());
            let (exchange, clock, start, server_offset, window_start, body_limit) = {
                let mut state = lock(&shared);
                let now = state.clock.mono();
                let chosen =
                    choose_exchange(&mut state, &method, &relative_path, key_header.as_deref());
                let (exchange, window_start) = if let Some(index) = chosen {
                    let exchange = state.exchanges.get(index).cloned().unwrap_or(Value::Null);
                    if let Some(lane) = exchange.get("lane").and_then(Value::as_i64)
                        && let Some(ordinal) = lane_ordinal(&state, lane)
                        && let Some(slot) = state.lane_started.get_mut(ordinal)
                        && slot.is_none()
                    {
                        *slot = Some(now);
                    }
                    let window_start = state
                        .window_starts
                        .get(index)
                        .copied()
                        .unwrap_or(Duration::ZERO);
                    (exchange, window_start)
                } else {
                    (Value::Null, Duration::ZERO)
                };
                let unexpected = exchange.is_null();
                let exchange_id = if unexpected {
                    Value::Null
                } else {
                    exchange
                        .get("id")
                        .and_then(Value::as_str)
                        .map_or(Value::Null, |id| Value::String(id.to_owned()))
                };
                let lane_started_at = if unexpected {
                    Value::Null
                } else {
                    exchange
                        .get("lane")
                        .and_then(Value::as_i64)
                        .and_then(|lane| lane_ordinal(&state, lane))
                        .and_then(|ordinal| state.lane_started.get(ordinal).copied().flatten())
                        .map_or(Value::Null, |duration| {
                            normalise::number(duration.as_secs_f64())
                        })
                };
                let mut record = Map::new();
                record.insert("exchange".to_owned(), exchange_id);
                record.insert("method".to_owned(), Value::String(method));
                record.insert("path".to_owned(), Value::String(relative_path));
                record.insert("urlPath".to_owned(), Value::String(full_path));
                record.insert("query".to_owned(), Value::Array(query_pairs));
                record.insert("headers".to_owned(), Value::Array(header_pairs));
                record.insert("body".to_owned(), body_json);
                record.insert("bodyPresent".to_owned(), Value::Bool(body_present));
                record.insert("timeToHeaders".to_owned(), time_to_headers);
                record.insert("at".to_owned(), normalise::number(now.as_secs_f64()));
                record.insert("laneStartedAt".to_owned(), lane_started_at);
                state.requests.push(Value::Object(record));
                if unexpected {
                    let mut response =
                        http::Response::new(Bytes::from_static(b"{\"message\":\"unexpected\"}"));
                    *response.status_mut() = http::StatusCode::IM_A_TEAPOT;
                    if let Ok(value) = HeaderValue::from_str("application/json") {
                        response.headers_mut().insert("Content-Type", value);
                    }
                    return Ok(response);
                }
                let clock = state.clock.clone();
                let start = state.start;
                let server_offset = state.server_offset;
                let body_limit = state.body_inactivity_limit;
                (
                    exchange,
                    clock,
                    start,
                    server_offset,
                    window_start,
                    body_limit,
                )
            };
            let reply = exchange.get("reply").cloned().unwrap_or(Value::Null);
            let status = reply
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|value| u16::try_from(value).ok())
                .unwrap_or(200);
            let fault = reply.get("fault").and_then(Value::as_str);
            if fault == Some("timeout") {
                clock.delay(timeout).await;
                return Err(boxed_error(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "scripted timeout",
                )));
            }
            if matches!(fault, Some("reset-before-write" | "reset-after-write")) {
                return Err(boxed_error(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "scripted reset",
                )));
            }
            if let Some(delay) = reply.get("delayHeaders").and_then(Value::as_f64) {
                let delay = duration_from_seconds(delay);
                if !delay.is_zero() {
                    if delay >= timeout {
                        clock.delay(timeout).await;
                        return Err(boxed_error(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "scripted slow headers",
                        )));
                    }
                    clock.delay(delay).await;
                }
            }
            let mut headers = HeaderMap::new();
            let omitted = reply
                .get("omitHeaders")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect::<Vec<_>>();
            if let Some(pairs) = reply.get("headers").and_then(Value::as_array) {
                for pair in pairs {
                    let Some(name) = pair.get(0).and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(value) = pair.get(1).and_then(Value::as_str) else {
                        continue;
                    };
                    if let Ok(header_value) = HeaderValue::from_bytes(value.as_bytes())
                        && let Ok(header_name) = HeaderName::from_bytes(name.as_bytes())
                    {
                        headers.append(header_name, header_value);
                    }
                }
            }
            let has_date = headers
                .keys()
                .any(|name| name.as_str().eq_ignore_ascii_case("date"));
            if !has_date && !omitted.iter().any(|name| name == "date") {
                let offset = window_start.as_secs_f64() + server_offset;
                let seconds = start.as_second().saturating_add(seconds_to_i64(offset));
                if let Ok(value) = HeaderValue::from_str(&format_imf_fixdate(seconds)) {
                    headers.append("Date", value);
                }
            }
            let mut body = reply_body(&reply);
            if let Some(encoding) = reply.get("encoding") {
                if let Some(file) = encoding.get("file").and_then(Value::as_str) {
                    let path = crate::conformance::corpus::conformance()
                        .join("scenarios")
                        .join(file);
                    let data = std::fs::read(path).unwrap_or_default();
                    body = if file.to_ascii_lowercase().ends_with(".b64") {
                        base64_decode(&String::from_utf8_lossy(&data))
                    } else {
                        data
                    };
                }
                if let Some(content_encoding) =
                    encoding.get("contentEncoding").and_then(Value::as_str)
                    && let Ok(value) = HeaderValue::from_str(content_encoding)
                {
                    headers.insert("Content-Encoding", value);
                }
                if let Some(cut) = encoding.get("cut").and_then(Value::as_object) {
                    if let Some(keep) = cut.get("keep").and_then(Value::as_f64) {
                        let keep = keep.clamp(0.0, 1.0);
                        let length = keep_length(body.len(), keep);
                        body.truncate(length);
                    } else if let Some(drop_tail) = cut.get("dropTail").and_then(Value::as_u64) {
                        let drop_tail = usize::try_from(drop_tail).unwrap_or(0);
                        body.truncate(body.len().saturating_sub(drop_tail));
                    }
                }
            }
            if matches!(fault, Some("bad-encoding" | "short-encoded-body")) {
                return Err(boxed_error(PartialFailure {
                    status,
                    headers,
                    timed_out: false,
                    cause: Box::new(std::io::Error::other("scripted body that fails to decode")),
                }));
            }
            if status == 204 || status == 304 {
                body.clear();
            }
            if fault == Some("truncated-body") {
                let half = body.len() / 2;
                body.truncate(half);
                return Err(boxed_error(PartialFailure {
                    status,
                    headers,
                    timed_out: false,
                    cause: Box::new(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "scripted truncated body",
                    )),
                }));
            }
            if let Some(gap_seconds) = reply.get("bodyGap").and_then(Value::as_f64)
                && !body.is_empty()
            {
                let gap = duration_from_seconds(gap_seconds);
                if !gap.is_zero() {
                    let stop = if gap > body_limit { body_limit } else { gap };
                    let now = clock.mono();
                    let target = now.saturating_add(stop);
                    if let Some((event, is_cancel)) = clock.next_event_between(now, target) {
                        if is_cancel {
                            clock.delay(event.saturating_sub(now)).await;
                        } else {
                            clock.advance_to(event);
                        }
                        return Err(boxed_error(PartialFailure {
                            status,
                            headers,
                            timed_out: true,
                            cause: Box::new(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "scripted body cut at a bound",
                            )),
                        }));
                    }
                    clock.delay(stop).await;
                    if gap > body_limit {
                        return Err(boxed_error(PartialFailure {
                            status,
                            headers,
                            timed_out: true,
                            cause: Box::new(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "scripted body inactivity timeout",
                            )),
                        }));
                    }
                }
            }
            let mut response = http::Response::new(Bytes::from(body));
            *response.status_mut() =
                http::StatusCode::from_u16(status).unwrap_or(http::StatusCode::OK);
            *response.headers_mut() = headers;
            Ok(response)
        })
    }
}

fn boxed_error<E: StdError + Send + Sync + 'static>(error: E) -> Box<dyn StdError + Send + Sync> {
    Box::new(error)
}

fn keep_length(length: usize, keep: f64) -> usize {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "scenario bodies are small enough for exact f64 lengths"
    )]
    {
        (length as f64 * keep).floor() as usize
    }
}

fn lane_ordinal(state: &ScriptState, lane: i64) -> Option<usize> {
    let mut values: Vec<i64> = state
        .exchanges
        .iter()
        .filter_map(|exchange| exchange.get("lane").and_then(Value::as_i64))
        .collect();
    values.sort_unstable();
    values.dedup();
    values.iter().position(|value| *value == lane)
}

fn seconds_to_i64(value: f64) -> i64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "scenario clock offsets are small integral numbers of seconds"
    )]
    {
        value.trunc() as i64
    }
}

/// A transport that adds `X-Injected-Client: 1` to every request.
pub(crate) struct MarkerTransport<T: Transport> {
    pub inner: T,
}

impl<T: Transport> fmt::Debug for MarkerTransport<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkerTransport").finish_non_exhaustive()
    }
}

impl<T: Transport> Transport for MarkerTransport<T> {
    fn send(
        &self,
        mut request: http::Request<Bytes>,
        timeout: Duration,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<http::Response<Bytes>, Box<dyn StdError + Send + Sync>>>
                + Send
                + '_,
        >,
    > {
        if let Ok(value) = HeaderValue::from_str("1") {
            request.headers_mut().insert("X-Injected-Client", value);
        }
        self.inner.send(request, timeout)
    }
}
