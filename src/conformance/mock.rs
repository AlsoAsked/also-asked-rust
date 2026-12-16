//! Starting and talking to the conformance mock server for the socket pass.

use core::time::Duration;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

/// A running mock server (the one CI started, or one this test started).
pub(crate) struct MockServer {
    base: String,
    child: Option<Child>,
    temp_dir: PathBuf,
}

impl MockServer {
    /// Uses `ALSOASKED_MOCK_URL` when set, otherwise starts the server on a free loopback port.
    pub(crate) async fn start() -> Result<Self, String> {
        if let Ok(base) = std::env::var("ALSOASKED_MOCK_URL")
            && !base.is_empty()
        {
            return Ok(Self {
                base: base.trim_end_matches('/').to_owned(),
                child: None,
                temp_dir: PathBuf::new(),
            });
        }
        let temp_dir =
            std::env::temp_dir().join(format!("alsoasked-rust-mock-{}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
        let port_file = temp_dir.join("port");
        let log_file = temp_dir.join("server.log");
        let script = crate::conformance::corpus::conformance().join("mock/server.py");
        let log = std::fs::File::create(&log_file).map_err(|error| error.to_string())?;
        let error_log = log.try_clone().map_err(|error| error.to_string())?;
        let spawn = |program: &str| -> std::io::Result<Child> {
            Command::new(program)
                .arg(&script)
                .args(["--port", "0", "--port-file"])
                .arg(&port_file)
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(error_log.try_clone()?))
                .spawn()
        };
        let child = match spawn("python3") {
            Ok(child) => child,
            Err(first) => {
                spawn("python").map_err(|second| format!("python3: {first}; python: {second}"))?
            }
        };
        let mut server = Self {
            base: String::new(),
            child: Some(child),
            temp_dir,
        };
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(&port_file)
                && !text.trim().is_empty()
            {
                server.base = format!("http://127.0.0.1:{}", text.trim());
                return Ok(server);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let log = std::fs::read_to_string(log_file).unwrap_or_default();
        Err(format!("the mock server didn't start: {log}"))
    }

    fn client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|error| error.to_string())
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let client = Self::client()?;
        let mut builder = client
            .request(method, format!("{}{}", self.base, path))
            .header("Content-Type", "application/json");
        if let Some(body) = body {
            let bytes = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
            builder = builder.body(bytes);
        }
        let response = builder.send().await.map_err(|error| error.to_string())?;
        let text = response.text().await.map_err(|error| error.to_string())?;
        serde_json::from_str(&text).map_err(|error| error.to_string())
    }

    /// Opens one scenario session.
    pub(crate) async fn create_session(
        &self,
        scenario: &str,
        case_name: Option<&str>,
        time_scale: f64,
    ) -> Result<Value, String> {
        self.request(
            reqwest::Method::POST,
            "/_mock/sessions",
            Some(json!({"scenario": scenario, "case": case_name, "timeScale": time_scale})),
        )
        .await
    }

    /// Reads a session's verdict.
    pub(crate) async fn verdict(&self, id: &str) -> Result<Value, String> {
        self.request(reqwest::Method::GET, &format!("/_mock/sessions/{id}"), None)
            .await
    }

    /// A loopback base URL on a closed port.
    pub(crate) async fn closed_port(&self) -> Result<String, String> {
        let body = self
            .request(reqwest::Method::GET, "/_mock/closed-port", None)
            .await?;
        Ok(body
            .get("baseUrl")
            .or_else(|| body.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("http://127.0.0.1:1/v1.1")
            .to_owned())
    }

    /// The proxy CONNECT lines the server has seen.
    pub(crate) async fn connects(&self) -> Result<Vec<Value>, String> {
        let body = self
            .request(reqwest::Method::GET, "/_mock/connects", None)
            .await?;
        Ok(body
            .get("connects")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// Clears the proxy CONNECT lines.
    pub(crate) async fn clear_connects(&self) -> Result<(), String> {
        self.request(reqwest::Method::DELETE, "/_mock/connects", None)
            .await
            .map(|_| ())
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            drop(child.kill());
            drop(child.wait());
        }
        if !self.temp_dir.as_os_str().is_empty() {
            drop(std::fs::remove_dir_all(&self.temp_dir));
        }
    }
}
