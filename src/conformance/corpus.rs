//! Loading the conformance corpus, the contract data and the synthetic values.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::{Map, Value};
use sha2::{Digest, Sha384};

/// The repository root.
pub(crate) fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The conformance submodule directory.
pub(crate) fn conformance() -> PathBuf {
    root().join("conformance")
}

/// Reads a JSON file, reporting its path on failure.
pub(crate) fn read_json(path: &std::path::Path) -> Result<Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

#[expect(
    clippy::panic,
    reason = "the conformance corpus loader only runs inside tests"
)]
pub(crate) fn required_json(path: &std::path::Path) -> Value {
    read_json(path).unwrap_or_else(|error| panic!("{error}"))
}

/// The contract's names and call forms for Rust, for filling message placeholders.
pub(crate) struct Contract {
    symbols: HashMap<String, String>,
    forms: HashMap<String, String>,
}

impl Contract {
    fn load() -> Self {
        let mut symbols = HashMap::new();
        let names = required_json(&conformance().join("contract/names.json"));
        if let Some(rows) = names.get("rows").and_then(Value::as_array) {
            for row in rows {
                let Some(id) = row.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(symbol) = row
                    .get("cells")
                    .and_then(|cells| cells.get("rust"))
                    .and_then(|cell| cell.get("symbol"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let last = symbol.rsplit('.').next().unwrap_or(symbol);
                symbols.insert(id.to_owned(), last.to_owned());
            }
        }
        let mut forms = HashMap::new();
        let errors = required_json(&conformance().join("contract/errors.json"));
        if let Some(object) = errors.get("callForms").and_then(Value::as_object) {
            for (name, languages) in object {
                if name.starts_with('$') {
                    continue;
                }
                if let Some(form) = languages.get("rust").and_then(Value::as_str) {
                    forms.insert(name.clone(), form.to_owned());
                }
            }
        }
        Self { symbols, forms }
    }

    /// The contract data.
    pub(crate) fn get() -> &'static Self {
        static CONTRACT: OnceLock<Contract> = OnceLock::new();
        CONTRACT.get_or_init(Self::load)
    }

    /// Fills a message template's placeholders.
    pub(crate) fn fill(&self, text: &str, values: &HashMap<String, String>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            out.push_str(rest.get(..open).unwrap_or(""));
            let after = rest.get(open + 1..).unwrap_or("");
            let Some(close) = after.find('}') else {
                out.push_str(rest);
                return out;
            };
            let name = after.get(..close).unwrap_or("");
            let valid = !name.is_empty()
                && name.chars().all(|character| {
                    character.is_ascii_alphanumeric() || character == '.' || character == '_'
                });
            let replacement = if !valid {
                None
            } else if let Some(value) = values.get(name) {
                Some(value.clone())
            } else if let Some(form_name) = name.strip_prefix("call.") {
                self.forms
                    .get(form_name)
                    .map(|form| self.fill(form, values))
            } else {
                self.symbols.get(name).cloned()
            };
            if let Some(value) = replacement {
                out.push_str(&value);
            } else {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
            rest = after.get(close + 1..).unwrap_or("");
        }
        out.push_str(rest);
        out
    }
}

/// Replaces the URL placeholders a scenario may use in a string.
pub(crate) fn replace_placeholders(text: &str, placeholders: &HashMap<String, String>) -> String {
    let mut out = text.to_owned();
    for (name, value) in placeholders {
        out = out.replace(name, value);
    }
    out
}

/// The in-process placeholder values.
pub(crate) fn in_process_placeholders() -> HashMap<String, String> {
    let mut map = HashMap::new();
    map.insert(
        "$mockBaseUrl".to_owned(),
        "http://127.0.0.1/s/inprocess/v1.1".to_owned(),
    );
    map.insert(
        "$mockSessionUrl".to_owned(),
        "http://127.0.0.1/s/inprocess".to_owned(),
    );
    map.insert(
        "$closedPortBaseUrl".to_owned(),
        "http://127.0.0.1:1/v1.1".to_owned(),
    );
    map.insert(
        "$redirectTargetUrl".to_owned(),
        "http://localhost/r/inprocess/v1.1/account".to_owned(),
    );
    map.insert("$mockProxyUrl".to_owned(), "http://127.0.0.1".to_owned());
    map
}

/// The synthetic sandbox key.
pub(crate) const SANDBOX_KEY: &str = "aa-sandbox-conformance0000000000000000000000000000";
/// The synthetic live key.
pub(crate) const LIVE_KEY: &str = "aa-live-conformance0000000000000000000000000000";

/// The API key a scenario's client sends.
pub(crate) fn api_key_of(scenario: &Value) -> String {
    let client = scenario.get("client");
    let value = client
        .and_then(|client| client.get("apiKey"))
        .or_else(|| {
            client
                .and_then(|client| client.get("env"))
                .and_then(|env| env.get("ALSOASKED_API_KEY"))
        })
        .and_then(Value::as_str);
    match value {
        Some("$sandboxKey") => SANDBOX_KEY.to_owned(),
        Some("$liveKey") => LIVE_KEY.to_owned(),
        Some(text) => text.to_owned(),
        None => String::new(),
    }
}

/// The synthetic webhook signing keys of the vectors.
pub(crate) fn synthetic_key(index: u32) -> String {
    let mut hasher = Sha384::new();
    hasher.update(format!(
        "also-asked-sdk-conformance synthetic webhook signing key {index}"
    ));
    hex(&hasher.finalize())
}

/// Lowercase hex of bytes.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            let digit = if nibble < 10 {
                b'0' + nibble
            } else {
                b'a' + (nibble - 10)
            };
            out.push(char::from(digit));
        }
    }
    out
}

/// The signing key of a webhook vector.
pub(crate) fn vector_key(vector: &Value) -> String {
    match vector.get("signingKey") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(object)) => match object.get("key").and_then(Value::as_str) {
            Some("synthetic-1") => synthetic_key(1),
            Some("synthetic-2") => synthetic_key(2),
            Some(other) => other.to_owned(),
            None => String::new(),
        },
        _ => String::new(),
    }
}

/// Decodes standard base64.
pub(crate) fn base64_decode(text: &str) -> Vec<u8> {
    fn value(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0_u32;
    for byte in text.bytes() {
        if byte == b'=' || byte.is_ascii_whitespace() {
            continue;
        }
        let Some(six) = value(byte) else {
            continue;
        };
        buffer = (buffer << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).unwrap_or(0));
        }
    }
    out
}

/// Merges one case over its scenario.
pub(crate) fn merge_case(scenario: &Value, case: &Value) -> Value {
    let mut merged = scenario.as_object().cloned().unwrap_or_default();
    if let Some(case_client) = case.get("client").and_then(Value::as_object) {
        let mut client = merged
            .get("client")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (key, value) in case_client {
            client.insert(key.clone(), value.clone());
        }
        merged.insert("client".to_owned(), Value::Object(client));
    }
    for key in ["exchanges", "expect", "onlyFor"] {
        if let Some(value) = case.get(key) {
            merged.insert(key.to_owned(), value.clone());
        }
    }
    Value::Object(merged)
}

/// Reads the scenario with an optional case applied.
pub(crate) fn load_scenario(id: &str, case_name: Option<&str>) -> Value {
    let manifest = required_json(&conformance().join("scenarios/manifest.json"));
    let entry = manifest
        .get("scenarios")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
        });
    let Some(file) = entry
        .and_then(|entry| entry.get("file"))
        .and_then(Value::as_str)
    else {
        return Value::Null;
    };
    let scenario = required_json(&conformance().join(file));
    match case_name {
        None => scenario,
        Some(name) => {
            let case = scenario
                .get("cases")
                .and_then(|cases| cases.get(name))
                .cloned()
                .unwrap_or(Value::Null);
            merge_case(&scenario, &case)
        }
    }
}

/// Reads a webhook vector by name.
pub(crate) fn load_vector(name: &str) -> Value {
    required_json(
        &conformance()
            .join("webhooks/vectors")
            .join(format!("{name}.json")),
    )
}

/// The `$number` tagged IEEE value, if this is one.
pub(crate) fn tagged_number(value: &Value) -> Option<f64> {
    let tag = value.get("$number").and_then(Value::as_str)?;
    match tag {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        _ => None,
    }
}

/// Reads a `{"seconds": n}` duration's seconds, including a `$number` tag.
pub(crate) fn seconds(value: &Value) -> Option<f64> {
    let amount = value.get("seconds")?;
    if let Some(number) = amount.as_f64() {
        return Some(number);
    }
    tagged_number(amount)
}

/// Reads a JSON number, including a `$number` tag.
pub(crate) fn number_of(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| tagged_number(value))
}

/// A scenario's generated search body.
pub(crate) fn generated_search(terms: usize, depth: usize) -> Vec<u8> {
    fn result(position: &[usize], depth: usize, level: usize) -> Value {
        let results: Vec<Value> = if level < depth {
            (1..=3)
                .map(|index| {
                    let mut child = position.to_vec();
                    child.push(index);
                    result(&child, depth, level + 1)
                })
                .collect()
        } else {
            Vec::new()
        };
        let joined = position
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("/");
        let dotted = position
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let mut object = Map::new();
        object.insert(
            "question".to_owned(),
            Value::String(format!("Generated question at {dotted}?")),
        );
        object.insert(
            "position".to_owned(),
            Value::Array(position.iter().map(|part| Value::from(*part)).collect()),
        );
        object.insert("answer_excerpt".to_owned(), Value::String("x".repeat(100)));
        object.insert(
            "answer_href".to_owned(),
            Value::String(format!("https://example.com/{joined}")),
        );
        object.insert(
            "answer_page_title".to_owned(),
            Value::String("Example".to_owned()),
        );
        object.insert("ai_overview".to_owned(), Value::Bool(false));
        object.insert("ai_overview_hrefs".to_owned(), Value::Array(Vec::new()));
        object.insert(
            "ai_overview_page_titles".to_owned(),
            Value::Array(Vec::new()),
        );
        object.insert("results".to_owned(), Value::Array(results));
        Value::Object(object)
    }
    let queries: Vec<Value> = (0..terms)
        .map(|index| {
            let mut object = Map::new();
            object.insert(
                "term".to_owned(),
                Value::String(format!("generated term {index}")),
            );
            object.insert("status".to_owned(), Value::String("success".to_owned()));
            object.insert("language_fallback".to_owned(), Value::Bool(false));
            object.insert("region_fallback".to_owned(), Value::Bool(false));
            object.insert(
                "results".to_owned(),
                Value::Array(vec![result(&[1], depth, 1)]),
            );
            Value::Object(object)
        })
        .collect();
    let mut body = Map::new();
    body.insert(
        "id".to_owned(),
        Value::String("9J1VrsN0ku2E6xW8M5Xh3zylpfZgIcba".to_owned()),
    );
    body.insert("language".to_owned(), Value::String("en".to_owned()));
    body.insert("region".to_owned(), Value::String("gb".to_owned()));
    body.insert("latitude".to_owned(), serde_json::json!(51.5072));
    body.insert("longitude".to_owned(), serde_json::json!(-0.1276));
    body.insert("status".to_owned(), Value::String("success".to_owned()));
    body.insert("deleted".to_owned(), Value::Bool(false));
    body.insert("depth".to_owned(), Value::from(depth));
    body.insert("cached".to_owned(), Value::Bool(false));
    body.insert(
        "created_at".to_owned(),
        Value::String("2023-01-01T00:00:00+00:00".to_owned()),
    );
    body.insert(
        "updated_at".to_owned(),
        Value::String("2023-01-01T00:00:00+00:00".to_owned()),
    );
    body.insert("cached_at".to_owned(), Value::Null);
    body.insert("queries".to_owned(), Value::Array(queries));
    serde_json::to_vec(&Value::Object(body)).unwrap_or_default()
}

/// The bytes of a scripted reply's body.
pub(crate) fn reply_body(reply: &Value) -> Vec<u8> {
    let Some(body) = reply.get("body") else {
        return Vec::new();
    };
    if body.is_null() {
        return Vec::new();
    }
    if let Some(json) = body.get("json") {
        return serde_json::to_vec(json).unwrap_or_default();
    }
    if let Some(text) = body.get("text").and_then(Value::as_str) {
        return text.as_bytes().to_vec();
    }
    if let Some(file) = body.get("file").and_then(Value::as_str) {
        let path = conformance().join("scenarios").join(file);
        let data = std::fs::read(path).unwrap_or_default();
        if file.to_ascii_lowercase().ends_with(".b64") {
            return base64_decode(&String::from_utf8_lossy(&data));
        }
        return data;
    }
    if let Some(generated) = body.get("generated") {
        if generated.get("kind").and_then(Value::as_str) == Some("search") {
            let terms = generated
                .get("terms")
                .and_then(Value::as_u64)
                .map_or(1, |value| usize::try_from(value).unwrap_or(1));
            let depth = generated
                .get("depth")
                .and_then(Value::as_u64)
                .map_or(2, |value| usize::try_from(value).unwrap_or(2));
            return generated_search(terms, depth);
        }
        let size = generated
            .get("bytes")
            .and_then(Value::as_u64)
            .map_or(0, |value| usize::try_from(value).unwrap_or(0));
        if generated.get("kind").and_then(Value::as_str) == Some("filler-html") {
            let text = format!(
                "<html><body>{}",
                "<p>Bad gateway.</p>".repeat(size / 19 + 1)
            );
            return text.as_bytes().get(..size).unwrap_or(&[]).to_vec();
        }
        return vec![b'x'; size];
    }
    Vec::new()
}

/// The manifest's scenario entries.
pub(crate) fn manifest_scenarios() -> Vec<Value> {
    required_json(&conformance().join("scenarios/manifest.json"))
        .get("scenarios")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The manifest's webhook vector entries.
pub(crate) fn manifest_vectors() -> Vec<Value> {
    required_json(&conformance().join("scenarios/manifest.json"))
        .get("vectors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn submodule_worktree() -> bool {
    let output = std::process::Command::new("git")
        .args([
            "-C",
            &conformance().to_string_lossy(),
            "rev-parse",
            "--show-toplevel",
        ])
        .output();
    let Some(output) = output.ok().filter(|output| output.status.success()) else {
        return false;
    };
    let top = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    match (
        std::fs::canonicalize(top),
        std::fs::canonicalize(conformance()),
    ) {
        (Ok(top), Ok(here)) => top == here,
        _ => false,
    }
}

/// The contract tag the submodule is at.
pub(crate) fn contract_tag() -> String {
    if !submodule_worktree() {
        return String::new();
    }
    let output = std::process::Command::new("git")
        .args([
            "-C",
            &conformance().to_string_lossy(),
            "describe",
            "--tags",
            "--exact-match",
        ])
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        return String::from_utf8_lossy(&output.stdout).trim().to_owned();
    }
    let head = std::process::Command::new("git")
        .args(["-C", &conformance().to_string_lossy(), "rev-parse", "HEAD"])
        .output();
    head.ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// The conformance submodule's commit.
pub(crate) fn contract_commit() -> String {
    if !submodule_worktree() {
        return String::new();
    }
    std::process::Command::new("git")
        .args(["-C", &conformance().to_string_lossy(), "rev-parse", "HEAD"])
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_default()
}
