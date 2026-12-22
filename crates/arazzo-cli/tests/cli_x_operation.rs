#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tiny_http::{Header, Response, Server};

const FEED_TARGET: &str = "/feed?limit=1";
const NEXT_TARGET: &str = "/signed/?sig=a%2Fb%3D&part=1&part=2&token=s3cret";
const NEXT_REDACTED: &str = "/signed/?sig=a%2Fb%3D&part=1&part=2&token=[REDACTED]";
const NEXT_MARKER: &str = "%3Cunresolved%3A%24response.body%23%2Fnext%3E";

#[derive(Clone, Debug, PartialEq)]
struct Received {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Received {
    fn line(&self) -> String {
        format!("{} {}", self.method, self.target)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("request body {:?}: {error}", self.body))
    }
}

struct Origin {
    base: String,
    received: Arc<Mutex<Vec<Received>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Origin {
    fn start() -> Self {
        let server =
            Server::http("127.0.0.1:0").unwrap_or_else(|error| panic!("bind origin: {error}"));
        let base = format!("http://{}", server.server_addr());
        let next = format!("{base}{NEXT_TARGET}");
        let received = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&received);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(10)) else {
                    continue;
                };
                let mut body = String::new();
                request
                    .as_reader()
                    .read_to_string(&mut body)
                    .unwrap_or_else(|error| panic!("read request body: {error}"));
                recorded
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Received {
                        method: request.method().to_string(),
                        target: request.url().to_owned(),
                        headers: request
                            .headers()
                            .iter()
                            .map(|header| (header.field.to_string(), header.value.to_string()))
                            .collect(),
                        body,
                    });
                let answer = match request.url() {
                    FEED_TARGET => json!({"next": next}),
                    NEXT_TARGET => json!({"score": "21-14"}),
                    _ => json!({}),
                };
                let content_type = Header::from_bytes("Content-Type", "application/json")
                    .unwrap_or_else(|()| panic!("content type header"));
                let _ = request
                    .respond(Response::from_string(answer.to_string()).with_header(content_type));
            }
        });
        Self {
            base,
            received,
            stop,
            worker: Some(worker),
        }
    }

    fn requests(&self) -> Vec<Received> {
        self.received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn lines(&self) -> Vec<String> {
        self.requests().iter().map(Received::line).collect()
    }
}

impl Drop for Origin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let joined = worker.join();
            if !thread::panicking() {
                assert!(joined.is_ok(), "origin worker panicked");
            }
        }
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn new(document: &Value) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "arazzo-cli-x-operation-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap_or_else(|error| panic!("create workspace: {error}"));
        let workspace = Self(directory);
        workspace.write("flow.arazzo.json", document);
        workspace
    }

    fn write(&self, name: &str, document: &Value) {
        fs::write(self.0.join(name), document.to_string())
            .unwrap_or_else(|error| panic!("write {name}: {error}"));
    }

    fn read(&self, name: &str) -> Value {
        let text = fs::read_to_string(self.0.join(name))
            .unwrap_or_else(|error| panic!("read {name}: {error}"));
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("parse {name}: {error}"))
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
            .arg("--json")
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap_or_else(|error| panic!("run arazzo-cli {args:?}: {error}"))
    }

    fn succeed(&self, args: &[&str]) -> Value {
        let output = self.cli(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        stdout_json(&output)
    }

    fn fail(&self, args: &[&str], code: &str) -> Value {
        let output = self.cli(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        let body = stdout_json(&output);
        assert_eq!(body["kind"], "error", "{body}");
        assert_eq!(body["code"], code, "{body}");
        body
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("one JSON result required: {error}; {output:?}"))
}

fn mixed(api: &Origin, feed: &Origin) -> Workspace {
    let workspace = Workspace::new(&json!({
        "arazzo": "1.1.0",
        "info": {"title": "Raw and documented steps", "version": "1"},
        "sourceDescriptions": [{"name": "api", "url": "./api.openapi.json", "type": "openapi"}],
        "workflows": [{
            "workflowId": "publish",
            "steps": [
                {
                    "stepId": "fetchFeed",
                    "x-operation": {"method": "get", "url": format!("{}{FEED_TARGET}", feed.base)},
                    "successCriteria": [{"condition": "$statusCode == 200"}],
                    "outputs": {"next": "$response.body#/next"}
                },
                {
                    "stepId": "followNext",
                    "x-operation": {"method": "GET", "url": "$steps.fetchFeed.outputs.next"},
                    "successCriteria": [{"condition": "$statusCode == 200"}],
                    "outputs": {"score": "$response.body#/score"}
                },
                {
                    "stepId": "submit",
                    "operationId": "submitScore",
                    "requestBody": {
                        "contentType": "application/json",
                        "payload": {"score": "$steps.followNext.outputs.score"}
                    },
                    "successCriteria": [{"condition": "$statusCode == 200"}]
                }
            ],
            "outputs": {"score": "$steps.followNext.outputs.score"}
        }]
    }));
    workspace.write(
        "api.openapi.json",
        &json!({
            "openapi": "3.0.3",
            "info": {"title": "Scores", "version": "1"},
            "servers": [{"url": api.base}],
            "paths": {"/scores": {"post": {
                "operationId": "submitScore",
                "requestBody": {"content": {"application/json": {"schema": {"type": "object"}}}},
                "responses": {"200": {"description": "ok"}}
            }}}
        }),
    );
    workspace
}

fn raw_only(server: &Origin) -> Workspace {
    Workspace::new(&json!({
        "arazzo": "1.1.0",
        "info": {"title": "Raw step alone", "version": "1"},
        "workflows": [{
            "workflowId": "update",
            "steps": [{
                "stepId": "updateItem",
                "x-operation": {"method": "post", "url": format!("{}/items/{{itemId}}", server.base)},
                "parameters": [
                    {"name": "itemId", "in": "path", "value": "blue shoe"},
                    {"name": "notify", "in": "query", "value": "yes"},
                    {"name": "X-Request-Source", "in": "header", "value": "arazzo"}
                ],
                "requestBody": {"contentType": "application/json", "payload": {"stock": 3}},
                "successCriteria": [{"condition": "$statusCode == 200"}]
            }]
        }]
    }))
}

fn step<'a>(steps: &'a Value, step_id: &str) -> &'a Value {
    steps
        .as_array()
        .and_then(|steps| steps.iter().find(|step| step["stepId"] == step_id))
        .unwrap_or_else(|| panic!("no step {step_id}: {steps}"))
}

fn assert_only_the_source_diagnostic(diagnostics: &Value) {
    let found = diagnostics
        .as_array()
        .unwrap_or_else(|| panic!("diagnostics must be listed: {diagnostics}"));
    assert_eq!(found.len(), 1, "{diagnostics}");
    assert_eq!(found[0]["kind"], "missingRequiredField");
    assert_eq!(found[0]["path"], "sourceDescriptions");
}

#[test]
fn the_mixed_document_validates_with_no_diagnostic_even_under_strict() {
    let (api, feed) = (Origin::start(), Origin::start());
    let workspace = mixed(&api, &feed);
    for args in [
        &["validate", "flow.arazzo.json"][..],
        &["validate", "flow.arazzo.json", "--strict"],
    ] {
        let output = workspace.cli(args);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let body = stdout_json(&output);
        assert_eq!(body["valid"], true, "{body}");
        assert!(body.get("errors").is_none(), "{body}");
        assert!(body.get("warnings").is_none(), "{body}");
    }
}

#[test]
fn steps_lists_the_method_and_authored_url_of_each_raw_step() {
    let (api, feed) = (Origin::start(), Origin::start());
    let listed = mixed(&api, &feed).succeed(&["steps", "flow.arazzo.json", "publish"]);

    let fetch = step(&listed, "fetchFeed");
    assert_eq!(fetch["method"], "GET");
    assert_eq!(fetch["url"], format!("{}{FEED_TARGET}", feed.base));
    let follow = step(&listed, "followNext");
    assert_eq!(follow["method"], "GET");
    assert_eq!(follow["url"], "$steps.fetchFeed.outputs.next");
    let submit = step(&listed, "submit");
    assert_eq!(submit["operationId"], "submitScore");
    assert!(submit.get("url").is_none(), "{submit}");
}

#[test]
fn a_dry_run_of_the_mixed_document_previews_every_step_and_sends_nothing() {
    let (api, feed) = (Origin::start(), Origin::start());
    let preview = mixed(&api, &feed).succeed(&["run", "flow.arazzo.json", "publish", "--dry-run"]);

    assert_eq!(preview["kind"], "dryRun", "{preview}");
    let requests = &preview["requests"];
    assert_eq!(requests.as_array().map(Vec::len), Some(3), "{preview}");
    assert_eq!(
        step(requests, "fetchFeed")["url"],
        format!("{}{FEED_TARGET}", feed.base)
    );
    let follow = step(requests, "followNext");
    assert_eq!(follow["method"], "GET");
    assert_eq!(follow["url"], NEXT_MARKER);
    assert_eq!(
        follow["warnings"][0],
        "dry-run unresolved publish/followNext/x-operation.url: publish/fetchFeed.outputs.next \
         depends on $response.body#/next; transport was skipped"
    );
    assert_eq!(
        step(requests, "submit")["url"],
        format!("{}/scores", api.base)
    );
    assert_eq!(feed.requests(), []);
    assert_eq!(api.requests(), []);
}

#[test]
fn a_live_run_follows_the_returned_url_and_feeds_the_documented_operation() {
    let (api, feed) = (Origin::start(), Origin::start());
    let workspace = mixed(&api, &feed);
    let result = workspace.succeed(&[
        "run",
        "flow.arazzo.json",
        "publish",
        "--trace",
        "trace.json",
    ]);
    assert_eq!(result["outputs"], json!({"score": "21-14"}), "{result}");

    assert_eq!(
        feed.lines(),
        [format!("GET {FEED_TARGET}"), format!("GET {NEXT_TARGET}")]
    );
    for request in feed.requests() {
        assert_eq!(request.body, "");
        assert_eq!(request.header("Content-Type"), None);
    }
    let submitted = api.requests();
    assert_eq!(submitted.len(), 1, "{submitted:?}");
    assert_eq!(submitted[0].line(), "POST /scores");
    assert_eq!(
        submitted[0].header("Content-Type"),
        Some("application/json")
    );
    assert_eq!(submitted[0].json(), json!({"score": "21-14"}));

    let trace = workspace.read("trace.json");
    let steps = &trace["steps"];
    assert_eq!(steps.as_array().map(Vec::len), Some(3), "{trace}");
    for (step_id, url) in [("fetchFeed", FEED_TARGET), ("followNext", NEXT_REDACTED)] {
        let record = step(steps, step_id);
        assert_eq!(record["kind"], "http", "{record}");
        assert_eq!(record["request"]["method"], "GET", "{record}");
        assert_eq!(record["request"]["url"], format!("{}{url}", feed.base));
        assert!(record.get("operationPath").is_none(), "{record}");
    }
    assert_eq!(
        step(steps, "submit")["operationPath"],
        "submitScore",
        "{trace}"
    );
}

#[test]
fn a_header_flag_reaches_the_named_origins_and_not_the_followed_url() {
    let (api, feed) = (Origin::start(), Origin::start());
    let output = mixed(&api, &feed).cli(&[
        "run",
        "flow.arazzo.json",
        "publish",
        "--header",
        "Authorization: Bearer canary",
        "--expr-diagnostics",
        "error",
    ]);
    assert!(output.status.success(), "{output:?}");

    let fetched = feed.requests();
    assert_eq!(
        feed.lines(),
        [format!("GET {FEED_TARGET}"), format!("GET {NEXT_TARGET}")]
    );
    assert_eq!(fetched[0].header("Authorization"), Some("Bearer canary"));
    assert_eq!(fetched[1].header("Authorization"), None);
    assert_eq!(fetched[1].header("User-Agent"), Some("arazzo-cli/0.1"));
    let submitted = api.requests();
    assert_eq!(submitted.len(), 1, "{submitted:?}");
    assert_eq!(submitted[0].header("Authorization"), Some("Bearer canary"));

    let message = "default headers (\"Authorization\") not sent to \"127.0.0.1\": step \
                   \"followNext\" does not name that host in literal url text or an input of the \
                   top-level workflow; declare an in: header parameter on the step to send one";
    let result = stdout_json(&output);
    assert_eq!(
        result["transportWarnings"],
        json!([{
            "kind": "defaultHeadersWithheld",
            "hosts": ["127.0.0.1"],
            "message": message
        }]),
        "{result}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches(&format!("warning: {message}")).count(),
        1,
        "{stderr}"
    );
    assert!(!stderr.contains("canary"), "{stderr}");
}

#[test]
fn a_raw_only_document_validates_with_one_warning_that_strict_promotes() {
    let server = Origin::start();
    let workspace = raw_only(&server);

    let lenient = workspace.succeed(&["validate", "flow.arazzo.json"]);
    assert_eq!(lenient["valid"], true, "{lenient}");
    assert!(lenient.get("errors").is_none(), "{lenient}");
    assert_only_the_source_diagnostic(&lenient["warnings"]);

    let strict = workspace.fail(
        &["validate", "flow.arazzo.json", "--strict"],
        "VALIDATE_SPEC_VALIDATION",
    );
    assert_eq!(strict["valid"], false, "{strict}");
    assert!(strict.get("warnings").is_none(), "{strict}");
    assert_only_the_source_diagnostic(&strict["errors"]);
}

#[test]
fn steps_lists_the_method_and_authored_template_of_the_raw_only_step() {
    let server = Origin::start();
    let listed = raw_only(&server).succeed(&["steps", "flow.arazzo.json", "update"]);

    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed}");
    let update = step(&listed, "updateItem");
    assert_eq!(update["method"], "POST");
    assert_eq!(update["url"], format!("{}/items/{{itemId}}", server.base));
    assert_eq!(server.requests(), []);
}

#[test]
fn a_dry_run_of_the_raw_only_document_previews_its_request_and_sends_nothing() {
    let server = Origin::start();
    let preview = raw_only(&server).succeed(&["run", "flow.arazzo.json", "update", "--dry-run"]);

    assert_eq!(preview["kind"], "dryRun", "{preview}");
    let requests = &preview["requests"];
    assert_eq!(requests.as_array().map(Vec::len), Some(1), "{preview}");
    let update = step(requests, "updateItem");
    assert_eq!(update["method"], "POST");
    assert_eq!(
        update["url"],
        format!("{}/items/blue%20shoe?notify=yes", server.base)
    );
    assert_eq!(update["headers"]["X-Request-Source"], "arazzo");
    assert_eq!(update["body"], json!({"stock": 3}));
    assert_eq!(server.requests(), []);
}

#[test]
fn a_raw_only_document_sends_its_path_query_header_and_body() {
    let server = Origin::start();
    raw_only(&server).succeed(&["run", "flow.arazzo.json", "update"]);

    let requests = server.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].line(), "POST /items/blue%20shoe?notify=yes");
    assert_eq!(requests[0].header("X-Request-Source"), Some("arazzo"));
    assert_eq!(requests[0].header("Content-Type"), Some("application/json"));
    assert_eq!(requests[0].json(), json!({"stock": 3}));
}

#[test]
fn a_url_that_resolves_to_a_relative_reference_is_refused_and_nothing_is_sent() {
    let server = Origin::start();
    let workspace = Workspace::new(&json!({
        "arazzo": "1.1.0",
        "info": {"title": "Relative url", "version": "1"},
        "workflows": [{
            "workflowId": "follow",
            "inputs": {"type": "object", "properties": {"next": {"type": "string"}}},
            "steps": [
                {"stepId": "raw", "x-operation": {"method": "GET", "url": "$inputs.next"}},
                {"stepId": "after", "x-operation": {"method": "GET", "url": server.base}}
            ]
        }]
    }));
    let body = workspace.fail(
        &[
            "run",
            "flow.arazzo.json",
            "follow",
            "--input",
            "next=/relative",
        ],
        "RUNTIME_INVALID_X_OPERATION",
    );
    let message = body["error"]
        .as_str()
        .unwrap_or_else(|| panic!("error message must be present: {body}"));
    assert!(message.contains("step \"raw\""), "{message}");
    assert!(message.contains("$inputs.next"), "{message}");
    assert!(message.contains("http:// or https://"), "{message}");
    assert!(!message.contains("/relative"), "{message}");
    assert_eq!(server.requests(), []);
}
