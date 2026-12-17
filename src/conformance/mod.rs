//! The conformance suite: scenarios, webhook vectors and the central checker run.

mod corpus;
mod mock;
mod normalise;
mod runner;
mod script;
mod state;
mod vectors;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Map, Value};

use crate::conformance::corpus::{
    conformance, contract_commit, contract_tag, manifest_scenarios, manifest_vectors, read_json,
};
use crate::conformance::mock::MockServer;
use crate::conformance::runner::{Pass, ScenarioObservation, observe_scenario};
use crate::conformance::vectors::observe_vector;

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

fn scenario_cases(entry: &Value) -> Vec<(String, Option<String>, Value)> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let cases = entry.get("cases").and_then(Value::as_array);
    match cases {
        Some(cases) if !cases.is_empty() => cases
            .iter()
            .filter(|case| includes_rust(case))
            .filter_map(|case| {
                let name = case.get("name").and_then(Value::as_str)?.to_owned();
                let key = format!("{id}#{name}");
                Some((key, Some(name), case.clone()))
            })
            .collect(),
        _ => vec![(id, None, Value::Null)],
    }
}

fn scenario_pass_tags(entry: &Value, case: &Value) -> (bool, bool) {
    let entry_wire_only = has_tag(entry, "wire-only");
    let entry_in_process_only = has_tag(entry, "in-process") || has_tag(entry, "local");
    let case_tags = if case.get("tags").is_some() {
        case
    } else {
        entry
    };
    (
        entry_wire_only || has_tag(case_tags, "wire-only"),
        entry_in_process_only || has_tag(case_tags, "in-process") || has_tag(case_tags, "local"),
    )
}

struct Identity {
    sdk_version: String,
    contract: String,
    contract_commit: String,
    runtime: String,
}

impl Identity {
    fn observation_document(&self, mode: &str, observations: Map<String, Value>) -> Value {
        let mut document = Map::new();
        document.insert(
            "format".to_owned(),
            Value::String("also-asked-observations/1".to_owned()),
        );
        document.insert("sdk".to_owned(), Value::String("rust".to_owned()));
        document.insert(
            "sdkVersion".to_owned(),
            Value::String(self.sdk_version.clone()),
        );
        document.insert("contract".to_owned(), Value::String(self.contract.clone()));
        document.insert(
            "contractCommit".to_owned(),
            Value::String(self.contract_commit.clone()),
        );
        document.insert("runtime".to_owned(), Value::String(self.runtime.clone()));
        document.insert("mode".to_owned(), Value::String(mode.to_owned()));
        document.insert("client".to_owned(), Value::String("default".to_owned()));
        document.insert("observations".to_owned(), Value::Object(observations));
        Value::Object(document)
    }

    fn results_document(&self, results: Map<String, Value>) -> Value {
        let mut document = Map::new();
        document.insert("sdk".to_owned(), Value::String("rust".to_owned()));
        document.insert(
            "sdkVersion".to_owned(),
            Value::String(self.sdk_version.clone()),
        );
        document.insert("contract".to_owned(), Value::String(self.contract.clone()));
        document.insert(
            "contractCommit".to_owned(),
            Value::String(self.contract_commit.clone()),
        );
        document.insert("runtime".to_owned(), Value::String(self.runtime.clone()));
        document.insert("results".to_owned(), Value::Object(results));
        Value::Object(document)
    }
}

fn write_json(path: &Path, document: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(document).map_err(|error| error.to_string())?;
    std::fs::write(path, format!("{text}\n"))
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// A running central checker in its JSON-lines `--serve` mode.
struct Checker {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Checker {
    fn start() -> Result<Self, String> {
        let script = conformance().join("tools/check_observations.py");
        let mut last_error = None;
        for program in ["python3", "python"] {
            match Command::new(program)
                .arg(&script)
                .arg("--serve")
                .arg("--language")
                .arg("rust")
                .env("PYTHONIOENCODING", "utf-8")
                .env("PYTHONUTF8", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
            {
                Ok(mut child) => {
                    let Some(input) = child.stdin.take() else {
                        return Err("the checker's standard input was not piped".to_owned());
                    };
                    let Some(output) = child.stdout.take() else {
                        return Err("the checker's standard output was not piped".to_owned());
                    };
                    return Ok(Self {
                        child,
                        input: Some(input),
                        output: BufReader::new(output),
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    last_error = Some(error);
                }
                Err(error) => return Err(format!("{program}: {error}")),
            }
        }
        Err(last_error.map_or_else(
            || "python3 or python is needed for the central checker".to_owned(),
            |error| format!("python3 or python is needed for the central checker: {error}"),
        ))
    }

    fn request(&mut self, request: &Value) -> Result<Value, String> {
        let line = serde_json::to_string(request).map_err(|error| error.to_string())?;
        let Some(input) = self.input.as_mut() else {
            return Err("the checker is closed".to_owned());
        };
        writeln!(input, "{line}").map_err(|error| error.to_string())?;
        input.flush().map_err(|error| error.to_string())?;
        let mut response = String::new();
        self.output
            .read_line(&mut response)
            .map_err(|error| error.to_string())?;
        if response.is_empty() {
            return Err("the checker exited before answering".to_owned());
        }
        let answer: Value = serde_json::from_str(response.trim_end())
            .map_err(|error| format!("the checker answered with invalid JSON: {error}"))?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(format!("the checker failed: {error}"));
        }
        Ok(answer)
    }

    fn document(&mut self, document: &Value) -> Result<Value, String> {
        self.request(&serde_json::json!({"op": "document", "document": document}))
    }

    fn vectors(&mut self) -> Result<Vec<String>, String> {
        let answer = self.request(&serde_json::json!({"op": "vectors"}))?;
        let Some(items) = answer.as_array() else {
            return Err(format!("unexpected checker vectors answer: {answer}"));
        };
        let mut problems = Vec::with_capacity(items.len());
        for item in items {
            let Some(problem) = item.as_str() else {
                return Err(format!("unexpected checker vector problem: {item}"));
            };
            problems.push(problem.to_owned());
        }
        Ok(problems)
    }
}

impl Drop for Checker {
    fn drop(&mut self) {
        if let Some(mut input) = self.input.take() {
            drop(writeln!(input, "{{\"op\":\"quit\"}}"));
            drop(input.flush());
        }
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

fn merge_result(existing: &mut Map<String, Value>, incoming: &Map<String, Value>) {
    let existing_status = existing
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let incoming_status = incoming
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let status = if existing_status == "failed" || incoming_status == "failed" {
        "failed".to_owned()
    } else if existing_status == incoming_status {
        existing_status.clone()
    } else {
        "failed".to_owned()
    };
    let existing_reason = existing.get("reason").cloned();
    let incoming_reason = incoming.get("reason").cloned();
    let mut reason = existing_reason.or(incoming_reason);
    if status == "failed"
        && reason.is_none()
        && existing_status != "failed"
        && incoming_status != "failed"
        && existing_status != incoming_status
    {
        reason = Some(Value::String(format!(
            "{existing_status} in one run, {incoming_status} in another"
        )));
    }
    let mut pass: Vec<String> = existing
        .get("pass")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(incoming_pass) = incoming.get("pass").and_then(Value::as_array) {
        for name in incoming_pass.iter().filter_map(Value::as_str) {
            if !pass.iter().any(|existing| existing == name) {
                pass.push(name.to_owned());
            }
        }
    }
    let mut not_applicable = existing
        .get("notApplicable")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(incoming_not_applicable) = incoming.get("notApplicable").and_then(Value::as_object)
    {
        for (name, reason) in incoming_not_applicable {
            not_applicable.insert(name.clone(), reason.clone());
        }
    }
    let note = incoming
        .get("note")
        .cloned()
        .or_else(|| existing.get("note").cloned());
    let trace = existing
        .get("trace")
        .cloned()
        .or_else(|| incoming.get("trace").cloned());
    existing.insert("status".to_owned(), Value::String(status));
    existing.insert(
        "pass".to_owned(),
        Value::Array(pass.into_iter().map(Value::String).collect()),
    );
    if let Some(reason) = reason {
        existing.insert("reason".to_owned(), reason);
    } else {
        existing.remove("reason");
    }
    if let Some(note) = note {
        existing.insert("note".to_owned(), note);
    } else {
        existing.remove("note");
    }
    if let Some(trace) = trace {
        existing.insert("trace".to_owned(), trace);
    } else {
        existing.remove("trace");
    }
    if not_applicable.is_empty() {
        existing.remove("notApplicable");
    } else {
        existing.insert("notApplicable".to_owned(), Value::Object(not_applicable));
    }
}

fn merge_results(target: &mut Map<String, Value>, checked: &Value) {
    let Some(results) = checked.get("results").and_then(Value::as_object) else {
        return;
    };
    for (key, incoming) in results {
        if let Some(existing_value) = target.get_mut(key) {
            if let (Some(existing), Some(incoming_object)) =
                (existing_value.as_object_mut(), incoming.as_object())
            {
                merge_result(existing, incoming_object);
            } else {
                *existing_value = incoming.clone();
            }
        } else {
            target.insert(key.clone(), incoming.clone());
        }
    }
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
    let mut in_process_observations: Map<String, Value> = Map::new();
    let mut socket_observations: Map<String, Value> = Map::new();
    let mut skipped_results: Vec<(String, String)> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for entry in manifest_scenarios() {
        if !includes_rust(&entry) {
            continue;
        }
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        for (key, case_name, case_value) in scenario_cases(&entry) {
            if let Some(reason) = skips.get(&key) {
                skipped_results.push((key, reason.clone()));
                continue;
            }
            let (wire_only, in_process_only) = scenario_pass_tags(&entry, &case_value);
            if run_in_process && !wire_only {
                let ScenarioObservation {
                    observation,
                    problems: harness_problems,
                } = observe_scenario(&id, case_name.as_deref(), Pass::InProcess, None).await;
                for problem in harness_problems {
                    problems.push(format!("{key}: {problem}"));
                }
                in_process_observations.insert(key.clone(), observation);
            }
            if run_socket && !in_process_only {
                let ScenarioObservation {
                    observation,
                    problems: harness_problems,
                } = observe_scenario(&id, case_name.as_deref(), Pass::Socket, server.as_ref())
                    .await;
                for problem in harness_problems {
                    problems.push(format!("{key}: {problem}"));
                }
                socket_observations.insert(key, observation);
            }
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
        in_process_observations.insert(format!("webhook-vector/{name}"), observe_vector(&vector));
    }
    let path = std::env::var("ALSOASKED_RESULTS").map_or_else(
        |_| corpus::root().join(".cache/results.json"),
        std::path::PathBuf::from,
    );
    if let Some(parent) = path.parent() {
        drop(std::fs::create_dir_all(parent));
    }
    let identity = Identity {
        sdk_version: env!("CARGO_PKG_VERSION").to_owned(),
        contract: contract_tag(),
        contract_commit: contract_commit(),
        runtime: "rust".to_owned(),
    };
    let mut results: Map<String, Value> = Map::new();
    for (key, reason) in skipped_results {
        let mut object = Map::new();
        object.insert("status".to_owned(), Value::String("skipped".to_owned()));
        object.insert("reason".to_owned(), Value::String(reason));
        results.insert(key, Value::Object(object));
    }
    let mut checker = Checker::start().unwrap_or_else(|error| panic!("{error}"));
    let in_process_document = identity.observation_document("in-process", in_process_observations);
    let in_process_observations_path = path.with_file_name("observations-in-process.json");
    write_json(&in_process_observations_path, &in_process_document)
        .unwrap_or_else(|error| panic!("{error}"));
    let in_process_results = checker
        .document(&in_process_document)
        .unwrap_or_else(|error| panic!("{error}"));
    merge_results(&mut results, &in_process_results);
    if run_socket {
        let socket_document = identity.observation_document("socket", socket_observations);
        let socket_observations_path = path.with_file_name("observations-socket.json");
        write_json(&socket_observations_path, &socket_document)
            .unwrap_or_else(|error| panic!("{error}"));
        let socket_results = checker
            .document(&socket_document)
            .unwrap_or_else(|error| panic!("{error}"));
        merge_results(&mut results, &socket_results);
    }
    let document = identity.results_document(results.clone());
    write_json(&path, &document).unwrap_or_else(|error| panic!("{error}"));
    for entry in manifest_scenarios() {
        if !includes_rust(&entry) {
            continue;
        }
        for (key, _, _) in scenario_cases(&entry) {
            if skips.contains_key(&key) {
                continue;
            }
            let Some(result) = results.get(&key) else {
                continue;
            };
            let status = result.get("status").and_then(Value::as_str).unwrap_or("");
            let negative = has_tag(&entry, "negative-control");
            if negative {
                if status == "failed" {
                    let control_key = entry
                        .get("negativeControlKey")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let reason = result.get("reason").and_then(Value::as_str).unwrap_or("");
                    if !names_key(reason, control_key) {
                        problems.push(format!(
                            "{key}: negative control failure doesn't name {control_key}: {reason}"
                        ));
                    }
                } else {
                    problems.push(format!("{key}: negative control was reported {status}"));
                }
            } else if status != "passed" {
                problems.push(format!(
                    "{key}: {}",
                    result
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("failed")
                ));
            }
        }
    }
    for vector_entry in manifest_vectors() {
        if !includes_rust(&vector_entry) {
            continue;
        }
        let Some(name) = vector_entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let key = format!("webhook-vector/{name}");
        if let Some(result) = results.get(&key)
            && result.get("status").and_then(Value::as_str) != Some("passed")
        {
            problems.push(format!(
                "{key}: {}",
                result
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("failed")
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn checker_vectors_match() {
    let mut checker = Checker::start().unwrap_or_else(|error| panic!("{error}"));
    let problems = checker.vectors().unwrap_or_else(|error| panic!("{error}"));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
