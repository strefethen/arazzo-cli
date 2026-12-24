#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread;

use serde_json::{json, Value};
use tiny_http::{Response, Server};

const HOST_NAME: &str = "ARAZZO_T_ENV_BOUNDARY_SECRET";
const HOST_SENTINEL: &str = "host-sentinel-9d41c7-must-not-leak";
const ENV_MESSAGE: &str =
    "unsupported runtime-expression namespace '$env'; pass the value explicitly through '$inputs'";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arazzo-cli-env-expression-{label}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap_or_else(|err| panic!("creating temp dir: {err}"));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Seen {
    url: String,
    headers: String,
    body: String,
}

struct Target {
    server: Arc<Server>,
    base: String,
    hits: Arc<AtomicUsize>,
    seen: Receiver<Seen>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Target {
    fn start() -> Self {
        let server = Arc::new(
            Server::http("127.0.0.1:0").unwrap_or_else(|err| panic!("starting server: {err}")),
        );
        let address = server
            .server_addr()
            .to_ip()
            .unwrap_or_else(|| panic!("server has no IP address"));
        let hits = Arc::new(AtomicUsize::new(0));
        let (sender, seen) = channel();
        let worker_server = Arc::clone(&server);
        let worker_hits = Arc::clone(&hits);
        let worker = thread::spawn(move || {
            for mut request in worker_server.incoming_requests() {
                worker_hits.fetch_add(1, Ordering::SeqCst);
                let mut body = String::new();
                request
                    .as_reader()
                    .read_to_string(&mut body)
                    .unwrap_or_else(|err| panic!("reading request body: {err}"));
                let headers = request
                    .headers()
                    .iter()
                    .map(|header| format!("{}: {}\n", header.field, header.value))
                    .collect();
                let url = request.url().to_string();
                let _ = sender.send(Seen { url, headers, body });
                let _ = request.respond(Response::from_string("{}"));
            }
        });
        Self {
            server,
            base: format!("http://{address}"),
            hits,
            seen,
            worker: Some(worker),
        }
    }

    fn only_request(&self) -> Seen {
        assert_eq!(self.hits.load(Ordering::SeqCst), 1);
        self.seen
            .try_recv()
            .unwrap_or_else(|err| panic!("no recorded request: {err}"))
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn write_workflow(dir: &Path, base: &str, step: &str) {
    common::write_in(dir, base);
    let spec = format!(
        "arazzo: 1.1.0
info:
  title: env expression boundary
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s
{step}"
    );
    fs::write(dir.join("spec.arazzo.yaml"), spec)
        .unwrap_or_else(|err| panic!("writing workflow: {err}"));
}

fn braced_env_step() -> &'static str {
    "        operationId: fixtureGetGet
        parameters:
          - name: q
            in: query
            value: \"Bearer {$env.ARAZZO_T_ENV_BOUNDARY_SECRET}\"
"
}

fn required_env_step() -> &'static str {
    "        operationId: fixtureGetGet
        successCriteria:
          - context: $env.ARAZZO_T_ENV_BOUNDARY_SECRET
            condition: ok
            type: regex
"
}

const BRACED_PATH: &str = r#"workflow "wf" > step "s".parameters[0].value"#;
const REQUIRED_PATH: &str = r#"workflow "wf" > step "s".successCriteria[0].context"#;

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .args(args)
        .current_dir(dir)
        .env(HOST_NAME, HOST_SENTINEL)
        .output()
        .unwrap_or_else(|err| panic!("running arazzo-cli: {err}"))
}

fn assert_no_sentinel(output: &Output) {
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains(HOST_SENTINEL), "host value leaked: {text}");
    }
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not JSON ({err}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn assert_validate_rejects(step: &str, path: &str) {
    let target = Target::start();
    let temp = TempDir::new("validate");
    write_workflow(temp.path(), &target.base, step);

    let output = cli(temp.path(), &["validate", "spec.arazzo.yaml", "--json"]);

    assert!(!output.status.success());
    assert_no_sentinel(&output);
    let parsed = stdout_json(&output);
    assert_eq!(parsed["kind"], "error", "{parsed}");
    assert_eq!(parsed["valid"], false, "{parsed}");
    assert_eq!(
        parsed["errors"],
        json!([{
            "source": "validation",
            "kind": "invalidExpression",
            "path": path,
            "message": ENV_MESSAGE
        }]),
        "{parsed}"
    );
    assert_eq!(target.hits.load(Ordering::SeqCst), 0);
}

fn assert_run_rejects(step: &str, path: &str) {
    let target = Target::start();
    let temp = TempDir::new("run");
    write_workflow(temp.path(), &target.base, step);

    let output = cli(
        temp.path(),
        &[
            "run",
            "spec.arazzo.yaml",
            "wf",
            "--json",
            "--trace",
            "trace.json",
        ],
    );

    assert!(!output.status.success());
    assert_no_sentinel(&output);
    let parsed = stdout_json(&output);
    assert_eq!(parsed["kind"], "error", "{parsed}");
    assert_eq!(parsed["code"], "RUN_SPEC_VALIDATION", "{parsed}");
    let error = parsed["error"].as_str().unwrap_or_default();
    assert!(error.contains(&format!("{path}: {ENV_MESSAGE}")), "{error}");
    let mut fields: Vec<&str> = parsed
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    fields.sort_unstable();
    assert_eq!(fields, ["code", "error", "kind"], "{parsed}");
    assert_eq!(target.hits.load(Ordering::SeqCst), 0);
    assert!(!temp.path().join("trace.json").exists());
}

#[test]
fn validate_rejects_braced_env_expression() {
    assert_validate_rejects(braced_env_step(), BRACED_PATH);
    assert_validate_rejects(required_env_step(), REQUIRED_PATH);
}

#[test]
fn run_rejects_required_env_expression_before_http_or_trace() {
    assert_run_rejects(required_env_step(), REQUIRED_PATH);
    assert_run_rejects(braced_env_step(), BRACED_PATH);
}

#[test]
fn direct_env_text_in_value_source_is_literal() {
    let target = Target::start();
    let temp = TempDir::new("literal");
    write_workflow(
        temp.path(),
        &target.base,
        "        operationId: fixturePostItems
        parameters:
          - name: X-Literal
            in: header
            value: $env.ARAZZO_T_ENV_BOUNDARY_SECRET
        requestBody:
          contentType: text/plain
          payload: $env.ARAZZO_T_ENV_BOUNDARY_SECRET
",
    );

    let output = cli(temp.path(), &["run", "spec.arazzo.yaml", "wf", "--json"]);

    assert_no_sentinel(&output);
    assert!(output.status.success(), "{}", stdout_json(&output));
    let request = target.only_request();
    assert_eq!(request.body, format!("$env.{HOST_NAME}"));
    assert!(
        request
            .headers
            .contains(&format!("x-literal: $env.{HOST_NAME}\n")),
        "{}",
        request.headers
    );
    assert!(!request.headers.contains(HOST_SENTINEL));
    assert!(!request.url.contains(HOST_SENTINEL));
}

#[test]
fn explicit_inputs_are_the_supported_expression_boundary() {
    let target = Target::start();
    let temp = TempDir::new("inputs");
    write_workflow(
        temp.path(),
        &target.base,
        "        operationId: fixturePostItems
        requestBody:
          contentType: text/plain
          payload: $inputs.secret
",
    );

    let output = cli(
        temp.path(),
        &[
            "run",
            "spec.arazzo.yaml",
            "wf",
            "--json",
            "--input",
            "secret=explicit-caller-value",
        ],
    );

    assert_no_sentinel(&output);
    assert!(output.status.success(), "{}", stdout_json(&output));
    assert_eq!(target.only_request().body, "explicit-caller-value");
}

#[test]
fn dotenv_value_reaches_inputs_only_through_an_explicit_argument() {
    const DOTENV_NAME: &str = "ARAZZO_T_ENV_BOUNDARY_DOTENV";
    const DOTENV_VALUE: &str = "dotenv-value-51ab";
    let target = Target::start();
    let temp = TempDir::new("dotenv");
    write_workflow(
        temp.path(),
        &target.base,
        "        operationId: fixturePostItems
        requestBody:
          contentType: text/plain
          payload: $inputs.name
",
    );
    fs::write(
        temp.path().join(".env"),
        format!("{DOTENV_NAME}={DOTENV_VALUE}\n"),
    )
    .unwrap_or_else(|err| panic!("writing .env: {err}"));
    let argument = format!("name=${DOTENV_NAME}");

    let output = Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .args([
            "run",
            "spec.arazzo.yaml",
            "wf",
            "--json",
            "--input",
            &argument,
        ])
        .current_dir(temp.path())
        .env_remove(DOTENV_NAME)
        .output()
        .unwrap_or_else(|err| panic!("running arazzo-cli: {err}"));

    assert!(output.status.success(), "{}", stdout_json(&output));
    assert_eq!(target.only_request().body, DOTENV_VALUE);
}
