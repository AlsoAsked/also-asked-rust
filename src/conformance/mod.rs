//! The conformance suite: scenarios, webhook vectors and the runner's own checks.

mod checks;
mod clock;
mod corpus;
mod extra;
mod mock;
mod normalise;
mod runner;
mod script;
mod state;
mod vectors;

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::conformance::corpus::{
    conformance, contract_commit, contract_tag, manifest_scenarios, manifest_vectors, read_json,
};
use crate::conformance::mock::MockServer;
use crate::conformance::runner::{Pass, RunResult, merge, run_scenario};
use crate::conformance::vectors::{check_vector, checker_vector_failure};

fn includes_rust(item: &Value) -> bool {
    match item.get("onlyFor").and_then(Value::as_array) {
        None => true,
        Some(languages) => languages
            .iter()
            .any(|language| language.as_str() == Some("rust")),
    }
}

fn has_tag(entry: &Value, tag: &str) -> bool {
    entry
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

#[expect(
    clippy::panic,
    reason = "the test helper reports a bad environment value"
)]
fn passes() -> (bool, bool) {
    let raw = std::env::var("ALSOASKED_PASSES").unwrap_or_else(|_| "in-process,socket".to_owned());
    let mut in_process = false;
    let mut socket = false;
    for token in raw.split(',') {
        match token.trim() {
            "in-process" => in_process = true,
            "socket" | "wire" => socket = true,
            "" => {}
            other => panic!("unknown ALSOASKED_PASSES token {other}"),
        }
    }
    (in_process, socket)
}

fn result_json(result: &RunResult) -> Value {
    let mut object = Map::new();
    object.insert("status".to_owned(), Value::String(result.status.clone()));
    object.insert(
        "pass".to_owned(),
        Value::Array(result.pass.iter().cloned().map(Value::String).collect()),
    );
    if let Some(reason) = &result.reason {
        object.insert("reason".to_owned(), Value::String(reason.clone()));
    }
    if let Some(note) = &result.note {
        object.insert("note".to_owned(), Value::String(note.clone()));
    }
    if let Some(not_applicable) = &result.not_applicable {
        let mut map = Map::new();
        for (pass, reason) in not_applicable {
            map.insert(pass.clone(), Value::String(reason.clone()));
        }
        object.insert("notApplicable".to_owned(), Value::Object(map));
    }
    Value::Object(object)
}

fn names_key(reason: &str, key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(index) = reason.get(start..).and_then(|rest| rest.find(key)) {
        let absolute = start + index;
        let after = absolute + key.len();
        let next = reason.get(after..).and_then(|rest| rest.chars().next());
        let boundary = next.is_none_or(|character| {
            !character.is_ascii_alphanumeric() && character != '(' && character != '_'
        });
        if boundary {
            return true;
        }
        start = after;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[expect(
    clippy::too_many_lines,
    reason = "the conformance test runs the whole manifest and writes the results file"
)]
async fn conformance_scenarios_and_vectors() {
    let (run_in_process, run_socket) = passes();
    let server = if run_socket {
        match MockServer::start().await {
            Ok(server) => Some(server),
            Err(error) => panic!("could not start the mock server: {error}"),
        }
    } else {
        None
    };
    let mut results: Map<String, Value> = Map::new();
    let mut problems: Vec<String> = Vec::new();
    let skipped = read_json(&corpus::root().join("conformance-skips.json")).unwrap_or_default();
    let skips: HashMap<String, String> = skipped
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some((
                        item.get("id")?.as_str()?.to_owned(),
                        item.get("reason")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    for entry in manifest_scenarios() {
        if !includes_rust(&entry) {
            continue;
        }
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let cases: Vec<(Option<String>, Value)> = entry
            .get("cases")
            .and_then(Value::as_array)
            .filter(|cases| !cases.is_empty())
            .map_or_else(
                || vec![(None, Value::Null)],
                |cases| {
                    cases
                        .iter()
                        .filter(|case| includes_rust(case))
                        .filter_map(|case| {
                            let name = case.get("name").and_then(Value::as_str)?.to_owned();
                            Some((Some(name), case.clone()))
                        })
                        .collect()
                },
            );
        let tags_entry = entry.clone();
        for (case_name, case_value) in cases {
            let key = match &case_name {
                None => id.clone(),
                Some(name) => format!("{id}#{name}"),
            };
            if let Some(reason) = skips.get(&key) {
                let mut object = Map::new();
                object.insert("status".to_owned(), Value::String("skipped".to_owned()));
                object.insert("reason".to_owned(), Value::String(reason.clone()));
                results.insert(key, Value::Object(object));
                continue;
            }
            let mut merged: Option<RunResult> = None;
            let wire_only = has_tag(&tags_entry, "wire-only");
            let in_process_only =
                has_tag(&tags_entry, "in-process") || has_tag(&tags_entry, "local");
            let case_tags = if case_value.get("tags").is_some() {
                case_value.clone()
            } else {
                tags_entry.clone()
            };
            let wire_only = wire_only || has_tag(&case_tags, "wire-only");
            let in_process_only = in_process_only
                || has_tag(&case_tags, "in-process")
                || has_tag(&case_tags, "local");
            if run_in_process && !wire_only {
                let result = run_scenario(&id, case_name.as_deref(), Pass::InProcess, None).await;
                merged = Some(merge(merged, result));
            }
            if run_socket && !in_process_only {
                let result =
                    run_scenario(&id, case_name.as_deref(), Pass::Socket, server.as_ref()).await;
                merged = Some(merge(merged, result));
            }
            let Some(result) = merged else {
                continue;
            };
            let negative = has_tag(&tags_entry, "negative-control");
            if negative {
                if result.status == "failed" {
                    let control_key = entry
                        .get("negativeControlKey")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let reason = result.reason.clone().unwrap_or_default();
                    if !names_key(&reason, control_key) {
                        problems.push(format!(
                            "{key}: negative control failure doesn't name {control_key}: {reason}"
                        ));
                    }
                } else {
                    problems.push(format!(
                        "{key}: negative control was reported {}",
                        result.status
                    ));
                }
            } else if result.status != "passed" {
                problems.push(format!(
                    "{key}: {}",
                    result.reason.clone().unwrap_or_else(|| "failed".to_owned())
                ));
            }
            results.insert(key, result_json(&result));
        }
    }
    for vector_entry in manifest_vectors() {
        if !includes_rust(&vector_entry) {
            continue;
        }
        let Some(name) = vector_entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let vector = corpus::load_vector(name);
        let failures = check_vector(&vector);
        let status = if failures.is_empty() {
            "passed".to_owned()
        } else {
            "failed".to_owned()
        };
        if !failures.is_empty() {
            problems.push(format!("webhook-vector/{name}: {}", failures.join("; ")));
        }
        let mut object = Map::new();
        object.insert("status".to_owned(), Value::String(status));
        object.insert(
            "pass".to_owned(),
            Value::Array(vec![Value::String("in-process".to_owned())]),
        );
        if !failures.is_empty() {
            object.insert(
                "reason".to_owned(),
                Value::String(
                    failures
                        .iter()
                        .take(8)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
            );
        }
        results.insert(format!("webhook-vector/{name}"), Value::Object(object));
    }
    let path = std::env::var("ALSOASKED_RESULTS").map_or_else(
        |_| corpus::root().join(".cache/results.json"),
        std::path::PathBuf::from,
    );
    if let Some(parent) = path.parent() {
        drop(std::fs::create_dir_all(parent));
    }
    let runtime = "rust".to_owned();
    let document = json!({
        "sdk": "rust",
        "sdkVersion": env!("CARGO_PKG_VERSION"),
        "contract": contract_tag(),
        "contractCommit": contract_commit(),
        "runtime": runtime,
        "results": Value::Object(results),
    });
    if let Ok(text) = serde_json::to_string_pretty(&document) {
        drop(std::fs::write(&path, format!("{text}\n")));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn checker_vectors_match() {
    let document = corpus::required_json(&conformance().join("scenarios/checker-vectors.json"));
    let vectors = document
        .get("vectors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut problems = Vec::new();
    for vector in vectors {
        let id = vector.get("id").and_then(Value::as_str).unwrap_or("");
        let must_fail = vector
            .get("mustFail")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let failure = checker_vector_failure(&vector);
        if must_fail && failure.is_none() {
            problems.push(format!(
                "{id}: the matcher accepted a vector that must fail"
            ));
        }
        if !must_fail && failure.is_some() {
            problems.push(format!(
                "{id}: the matcher failed a vector that must pass: {}",
                failure.unwrap_or_default()
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
