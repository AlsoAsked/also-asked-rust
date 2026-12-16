//! What each completed step produced, for bindings in later steps and requests.

use std::sync::Arc;

use serde_json::Value;

use crate::Error;

/// One step's outcome.
#[derive(Clone)]
pub(crate) enum StepOutcome {
    Value(Value),
    Error(Arc<Error>),
    Cancelled,
    Binding(String),
}

impl StepOutcome {
    /// Resolves a `$ref` binding such as `s1.error.idempotencyKey`.
    pub(crate) fn resolve(&self, kind: &str, path: &[&str]) -> Option<Value> {
        match (self, kind) {
            (Self::Value(value), "value") => pick_value(value, path),
            (Self::Error(error), "error") => pick_error(error, path),
            _ => None,
        }
    }
}

fn pick_value(value: &Value, path: &[&str]) -> Option<Value> {
    let mut current = value;
    for part in path {
        current = current.get(*part)?;
    }
    Some(current.clone())
}

fn pick_error(error: &Error, path: &[&str]) -> Option<Value> {
    let first = *path.first()?;
    match first {
        "idempotencyKey" if path.len() == 1 => error
            .idempotency_key()
            .map(|key| Value::String(key.as_str().to_owned())),
        "page" if path.len() == 1 => error.page().map(Value::from),
        "searchId" if path.len() == 1 => error.search_id().map(|id| Value::String(id.to_owned())),
        "requestId" if path.len() == 1 => error.request_id().map(|id| Value::String(id.to_owned())),
        "message" if path.len() == 1 => Some(Value::String(error.to_string())),
        _ => None,
    }
}

/// A successful step's normalised value, meta, string forms and runtime type name.
#[derive(Clone)]
pub(crate) struct StepSuccess {
    pub value: Value,
    pub meta: Option<Value>,
    pub forms: Vec<String>,
    pub type_name: &'static str,
}
