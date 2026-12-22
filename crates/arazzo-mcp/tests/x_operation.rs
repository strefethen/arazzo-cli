#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use arazzo_mcp::{protocol, state::ServerState};
use serde_json::{json, Value};
use tiny_http::{Header, Response, Server};

#[path = "support/eof_after_responses.rs"]
mod eof_support;
use eof_support::eof_after_responses;

const FEED_TARGET: &str = "/feed?limit=1";
const NEXT_TARGET: &str = "/signed/?sig=a%2Fb%3D&part=1&part=2";
const NEXT_MARKER: &str = "%3Cunresolved%3A%24response.body%23%2Fnext%3E";

#[derive(Clone, Debug, PartialEq)]
struct Received {
    line: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Received {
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
                        line: format!("{} {}", request.method(), request.url()),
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
        self.requests()
            .into_iter()
            .map(|request| request.line)
            .collect()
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
            "arazzo-mcp-x-operation-{}-{}",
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

    fn document(&self) -> String {
        self.0
            .join("flow.arazzo.json")
            .to_string_lossy()
            .into_owned()
    }

    fn call(&self, tool: &str, arguments: Value) -> Value {
        let state = ServerState::load(
            &[self.document()],
            Some(vec![self.0.to_string_lossy().into_owned()]),
        )
        .unwrap_or_else(|error| panic!("load workspace: {error}"));
        let messages = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "x-operation-test", "version": "1"}
            }}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": tool, "arguments": arguments
            }}),
        ];
        let input = messages
            .iter()
            .map(|message| format!("{message}\n"))
            .collect::<String>()
            .into_bytes();
        let (reader, mut output) = eof_after_responses(input);
        protocol::serve(reader, &mut output, &state)
            .unwrap_or_else(|error| panic!("serve MCP messages: {error}"));
        let response = String::from_utf8_lossy(&output)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|response| response["id"] == 2)
            .unwrap_or_else(|| panic!("{tool} must be answered"));
        assert_ne!(response["result"]["isError"], true, "{response}");
        response["result"]["content"][0]["text"]
            .as_str()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_else(|| panic!("one JSON tool result: {response}"))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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
                    "outputs": {"next": "$response.body#/next"}
                },
                {
                    "stepId": "followNext",
                    "x-operation": {"method": "GET", "url": "$steps.fetchFeed.outputs.next"},
                    "outputs": {"score": "$response.body#/score"}
                },
                {
                    "stepId": "submit",
                    "operationId": "submitScore",
                    "requestBody": {
                        "contentType": "application/json",
                        "payload": {"score": "$steps.followNext.outputs.score"}
                    }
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
                "requestBody": {"contentType": "application/json", "payload": {"stock": 3}}
            }]
        }]
    }))
}

#[test]
fn validate_spec_accepts_both_documents_and_warns_about_the_raw_only_one() {
    let (api, feed) = (Origin::start(), Origin::start());

    let workspace = mixed(&api, &feed);
    let report = workspace.call("validate_spec", json!({"file_path": workspace.document()}));
    assert_eq!(report["valid"], true, "{report}");
    assert_eq!(report["warnings"], json!([]), "{report}");

    let workspace = raw_only(&feed);
    let report = workspace.call("validate_spec", json!({"file_path": workspace.document()}));
    assert_eq!(report["valid"], true, "{report}");
    assert_eq!(report["sources"], 0, "{report}");
    let warnings = report["warnings"]
        .as_array()
        .unwrap_or_else(|| panic!("warnings must be listed: {report}"));
    assert_eq!(warnings.len(), 1, "{report}");
    assert_eq!(warnings[0]["kind"], "missingRequiredField");
    assert_eq!(warnings[0]["path"], "sourceDescriptions");
}

#[test]
fn describe_workflow_shows_the_method_and_authored_url_of_each_raw_step() {
    let (api, feed) = (Origin::start(), Origin::start());

    let detail = mixed(&api, &feed).call("describe_workflow", json!({"workflow_id": "publish"}));
    for (index, url) in [
        (0, format!("{}{FEED_TARGET}", feed.base)),
        (1, "$steps.fetchFeed.outputs.next".to_owned()),
    ] {
        assert_eq!(detail["steps"][index]["method"], "GET", "{detail}");
        assert_eq!(detail["steps"][index]["url"], url, "{detail}");
    }
    assert_eq!(detail["steps"][2]["operationId"], "submitScore");
    assert_eq!(detail["steps"][2]["url"], Value::Null);

    let detail = raw_only(&feed).call("describe_workflow", json!({"workflow_id": "update"}));
    assert_eq!(detail["steps"][0]["method"], "POST", "{detail}");
    assert_eq!(
        detail["steps"][0]["url"],
        format!("{}/items/{{itemId}}", feed.base)
    );
}

#[test]
fn run_workflow_follows_the_returned_url_and_feeds_the_documented_operation() {
    let (api, feed) = (Origin::start(), Origin::start());
    let result = mixed(&api, &feed).call("run_workflow", json!({"workflow_id": "publish"}));
    assert_eq!(
        result,
        json!({"kind": "success", "outputs": {"score": "21-14"}})
    );
    assert_eq!(
        feed.lines(),
        [format!("GET {FEED_TARGET}"), format!("GET {NEXT_TARGET}")]
    );
    let submitted = api.requests();
    assert_eq!(submitted.len(), 1, "{submitted:?}");
    assert_eq!(submitted[0].line, "POST /scores");
    assert_eq!(
        submitted[0].header("Content-Type"),
        Some("application/json")
    );
    assert_eq!(submitted[0].json(), json!({"score": "21-14"}));
}

#[test]
fn run_workflow_sends_the_raw_only_request_once() {
    let server = Origin::start();
    let result = raw_only(&server).call("run_workflow", json!({"workflow_id": "update"}));
    assert_eq!(result["kind"], "success", "{result}");

    let requests = server.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].line, "POST /items/blue%20shoe?notify=yes");
    assert_eq!(requests[0].header("X-Request-Source"), Some("arazzo"));
    assert_eq!(requests[0].header("Content-Type"), Some("application/json"));
    assert_eq!(requests[0].json(), json!({"stock": 3}));
}

#[test]
fn a_dry_run_of_the_mixed_document_sends_nothing() {
    let (api, feed) = (Origin::start(), Origin::start());
    let preview = mixed(&api, &feed).call(
        "run_workflow",
        json!({"workflow_id": "publish", "dry_run": true}),
    );
    assert_eq!(preview["kind"], "dryRun", "{preview}");
    let requests = &preview["requests"];
    assert_eq!(requests.as_array().map(Vec::len), Some(3), "{preview}");
    assert_eq!(
        requests[0]["url"],
        format!("{}{FEED_TARGET}", feed.base),
        "{preview}"
    );
    assert_eq!(requests[1]["url"], NEXT_MARKER, "{preview}");
    assert_eq!(requests[2]["url"], format!("{}/scores", api.base));
    assert_eq!(feed.requests(), []);
    assert_eq!(api.requests(), []);
}
