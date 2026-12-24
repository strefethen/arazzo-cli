//! Integration tests for the MCP server.
//!
//! Uses `tiny_http` mock servers so tests run without external API calls.

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[path = "support/filesystem.rs"]
mod filesystem_support;
use filesystem_support::*;
#[path = "support/eof_after_responses.rs"]
mod eof_support;
use eof_support::eof_after_responses;

use arazzo_mcp::protocol;
use arazzo_mcp::state::ServerState;
use arazzo_spec::{
    ArazzoSpec, Info, ParamLocation, Parameter, RequestBody, SourceDescription, SourceType, Step,
    StepTarget, SuccessCriterion, Workflow,
};
use serde_json::{json, Value};
use tiny_http::{Header, Response as TinyResponse, Server, StatusCode};

// ---------------------------------------------------------------------------
// Test HTTP server (adapted from arazzo-runtime/tests/common/mod.rs)
// ---------------------------------------------------------------------------

struct TestServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn start_server<F>(handler: F) -> TestServer
where
    F: Fn(String, String) -> (u16, String) + Send + Sync + 'static,
{
    let server = Server::http("127.0.0.1:0").unwrap_or_else(|err| panic!("bind: {err}"));
    let base_url = format!("http://{}", server.server_addr());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handler = Arc::new(handler);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match server.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(request)) => {
                    let method = request.method().as_str().to_string();
                    let url = request.url().to_string();
                    let (status, body) = handler(method, url);
                    let response = TinyResponse::from_string(&body)
                        .with_status_code(StatusCode(status))
                        .with_header(
                            Header::from_bytes(b"Content-Type", b"application/json")
                                .unwrap_or_else(|_| panic!("header")),
                        );
                    let _ = request.respond(response);
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
    });

    TestServer {
        base_url,
        stop,
        handle: Some(handle),
    }
}

// ---------------------------------------------------------------------------
// MCP message helpers
// ---------------------------------------------------------------------------

fn frame(payload: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{}", payload.len(), payload).into_bytes()
}

fn frame_msg(msg: &Value) -> Vec<u8> {
    let s = serde_json::to_string(msg).unwrap_or_default();
    frame(&s)
}

fn build_messages(msgs: &[Value]) -> Vec<u8> {
    msgs.iter().flat_map(frame_msg).collect()
}

/// Parse newline-delimited JSON responses from output bytes.
fn parse_responses(data: &[u8]) -> Vec<Value> {
    let text = String::from_utf8_lossy(data);
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

/// Extract the text content from an MCP tool result.
fn extract_tool_text(response: &Value) -> Option<Value> {
    let text = response
        .get("result")?
        .get("content")?
        .get(0)?
        .get("text")?
        .as_str()?;
    serde_json::from_str(text).ok()
}

fn is_tool_error(response: &Value) -> bool {
    response
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Spec builders
// ---------------------------------------------------------------------------

/// Explicit local description: the test server is its declared endpoint, never
/// a source URL interpreted as a request base.
fn fixture_source_url(base_url: &str) -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "arazzo-mcp-source-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let source = json!({"openapi": "3.0.3", "info": {"title": "MCP fixture", "version": "1.0.0"},
    "servers": [{"url": base_url}], "paths": {
        "/data": {"get": {"responses": {"200": {"description": "OK"}}}},
        "/submit": {"post": {"responses": {"200": {"description": "OK"}}}},
        "/never": {"get": {"responses": {"200": {"description": "OK"}}}}
    }});
    fs::write(&path, source.to_string())
        .unwrap_or_else(|err| panic!("writing explicit MCP source: {err}"));
    let path = path.to_string_lossy().replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/'))
}

fn make_spec(base_url: &str) -> ArazzoSpec {
    ArazzoSpec {
        arazzo: "1.0.0".to_string(),
        info: Info {
            title: "Test Spec".to_string(),
            version: "1.0.0".to_string(),
            ..Info::default()
        },
        source_descriptions: vec![SourceDescription {
            name: "test".to_string(),
            url: fixture_source_url(base_url),
            type_: Some(SourceType::OpenApi),
            ..SourceDescription::default()
        }],
        workflows: vec![Workflow {
            workflow_id: "get-data".to_string(),
            summary: "Fetch test data".to_string(),
            steps: vec![Step {
                step_id: "fetch".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1data/get".to_string(),
                )),
                success_criteria: vec![SuccessCriterion {
                    condition: "$statusCode == 200".to_string(),
                    ..SuccessCriterion::default()
                }],
                outputs: {
                    let mut m = BTreeMap::new();
                    m.insert(
                        "value".to_string(),
                        "$response.body#/value".to_string().into(),
                    );
                    m
                },
                ..Step::default()
            }],
            outputs: {
                let mut m = BTreeMap::new();
                m.insert(
                    "value".to_string(),
                    "$steps.fetch.outputs.value".to_string().into(),
                );
                m
            },
            ..Workflow::default()
        }],
        ..ArazzoSpec::default()
    }
}

fn make_sensitive_spec(base_url: &str) -> ArazzoSpec {
    ArazzoSpec {
        arazzo: "1.0.0".to_string(),
        info: Info {
            title: "Sensitive Test Spec".to_string(),
            version: "1.0.0".to_string(),
            ..Info::default()
        },
        source_descriptions: vec![SourceDescription {
            name: "test".to_string(),
            url: fixture_source_url(base_url),
            type_: Some(SourceType::OpenApi),
            ..SourceDescription::default()
        }],
        workflows: vec![Workflow {
            workflow_id: "send-secret".to_string(),
            steps: vec![Step {
                step_id: "submit".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1submit/post".to_string(),
                )),
                parameters: vec![
                    Parameter {
                        name: "Authorization".to_string(),
                        in_: Some(ParamLocation::Header),
                        value: serde_yaml_ng::Value::String("Bearer top-secret-jwt".to_string())
                            .into(),
                        ..Parameter::default()
                    },
                    Parameter {
                        name: "Accept".to_string(),
                        in_: Some(ParamLocation::Header),
                        value: serde_yaml_ng::Value::String("application/json".to_string()).into(),
                        ..Parameter::default()
                    },
                    Parameter {
                        name: "token".to_string(),
                        in_: Some(ParamLocation::Query),
                        value: serde_yaml_ng::Value::String("query-secret-123".to_string()).into(),
                        ..Parameter::default()
                    },
                    Parameter {
                        name: "page".to_string(),
                        in_: Some(ParamLocation::Query),
                        value: serde_yaml_ng::Value::String("1".to_string()).into(),
                        ..Parameter::default()
                    },
                ],
                request_body: Some(RequestBody {
                    content_type: "application/json".to_string(),
                    payload: Some(
                        serde_yaml_ng::to_value(json!({
                            "clientSecret": "body-secret-123",
                            "safeName": "alice",
                            "nested": { "dbPassword": "hunter2" }
                        }))
                        .unwrap_or_else(|err| panic!("building YAML payload: {err}"))
                        .into(),
                    ),
                    ..RequestBody::default()
                }),
                success_criteria: vec![SuccessCriterion {
                    condition: "$statusCode == 200".to_string(),
                    ..SuccessCriterion::default()
                }],
                ..Step::default()
            }],
            ..Workflow::default()
        }],
        ..ArazzoSpec::default()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn test_full_flow() {
    let server = start_server(|_method, url| match url.as_str() {
        "/data" => (200, r#"{"value":"hello-world"}"#.to_string()),
        _ => (404, "{}".to_string()),
    });

    let spec = make_spec(&server.base_url);
    let state = rooted_state_from_spec("test.arazzo.yaml", spec);

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_workflows","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"describe_workflow","arguments":{"workflow_id":"get-data"}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data"}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);

    // 5 responses (notification gets no response)
    assert_eq!(
        responses.len(),
        5,
        "expected 5 responses, got {}",
        responses.len()
    );

    // 1: initialize
    assert!(responses[0]["result"]["serverInfo"]["name"]
        .as_str()
        .is_some_and(|s| s == "arazzo-mcp"));

    // 2: tools/list
    let tools = responses[1]["result"]["tools"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    assert_eq!(tools, 7);

    // 3: list_workflows
    let workflows = extract_tool_text(&responses[2]);
    assert!(workflows.is_some());
    let wf_list = workflows.as_ref().and_then(Value::as_array);
    assert!(wf_list.is_some_and(|a| a.len() == 1));
    assert_eq!(wf_list.unwrap_or(&vec![])[0]["id"], "get-data");

    // 4: describe_workflow
    let detail = extract_tool_text(&responses[3]);
    assert!(detail.is_some());
    assert_eq!(detail.as_ref().unwrap_or(&Value::Null)["stepCount"], 1);
    let detail = detail.unwrap_or(Value::Null);
    assert_eq!(
        detail["steps"][0]["url"],
        "{$sourceDescriptions.test.url}#/paths/~1data/get"
    );
    assert!(detail["steps"][0]["method"].is_null(), "{detail}");

    // 5: run_workflow
    assert!(!is_tool_error(&responses[4]));
    let run = extract_tool_text(&responses[4]).unwrap_or(Value::Null);
    assert_eq!(run["kind"], "success");
    assert_eq!(run["outputs"]["value"], "hello-world");
}

#[test]
fn test_validate_spec() {
    let temp_dir = std::env::temp_dir();
    let spec_path = temp_dir.join("arazzo_mcp_test_validate.arazzo.yaml");
    let spec_yaml = r#"arazzo: "1.0.0"
info:
  title: Temp Test
  version: "1.0.0"
sourceDescriptions:
  - name: test
    url: https://example.com
    type: openapi
workflows:
  - workflowId: noop
    steps:
      - stepId: placeholder
        operationId: noop
        successCriteria:
          - condition: "$statusCode == 200"
"#;
    std::fs::write(&spec_path, spec_yaml).unwrap_or_else(|e| panic!("write temp: {e}"));

    let path_str = spec_path.to_string_lossy().to_string();
    let state = rooted_file_state(&path_str);

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"validate_spec","arguments":{"file_path": path_str}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);

    let validate_result = extract_tool_text(&responses[1]);
    assert!(validate_result.is_some());
    let result = validate_result.unwrap_or(Value::Null);
    assert_eq!(result["valid"], true);
    assert_eq!(result["workflows"], 1);

    let _ = std::fs::remove_file(&spec_path);
}

fn call_validate_spec(file_path: &str) -> Value {
    let state = rooted_file_state(file_path);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"validate_spec","arguments":{"file_path": file_path}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    match extract_tool_text(&responses[1]) {
        Some(value) => value,
        None => panic!("validate_spec returned no tool text"),
    }
}

fn warning_messages(result: &Value) -> Vec<String> {
    let Some(items) = result["warnings"].as_array() else {
        panic!("expected warnings array in validate_spec result: {result}");
    };
    items
        .iter()
        .filter_map(|item| item["message"].as_str())
        .map(ToString::to_string)
        .collect()
}

#[test]
fn test_validate_spec_reports_warnings_on_success_envelope() {
    let dir = TempDir::new("warning-only");
    let source = fs::read_to_string(testdata_path("petstore.openapi.yaml"))
        .unwrap_or_else(|err| panic!("reading petstore fixture: {err}"));
    dir.write("petstore.openapi.yaml", &source);
    let spec = json!({"arazzo": "1.1.0", "info": {"title": "Warnings", "version": "1"}, "unknownField": true,
        "sourceDescriptions": [{"name": "api", "url": "petstore.openapi.yaml", "type": "openapi"}],
        "workflows": [{"workflowId": "probe", "steps": [{"stepId": "list-pets", "operationId": "listPets"}]}]});
    let path = dir.write("warnings.arazzo.yaml", &spec.to_string());
    let result = call_validate_spec(&path.to_string_lossy());

    assert_eq!(result["valid"], true, "result={result}");
    let messages = warning_messages(&result);
    assert_eq!(
        messages,
        vec![
            "unrecognized field \"unknownField\"; only `x-` prefixed extension fields are permitted here"
                .to_string(),
        ],
        "result={result}"
    );
    assert_eq!(result["warnings"][0]["source"], "validation");
    assert_eq!(result["warnings"][0].get("path"), Some(&Value::Null));
}

#[test]
fn test_validate_spec_reports_warnings_on_error_envelope() {
    let spec_path =
        std::env::temp_dir().join("arazzo_mcp_test_validate_warn_and_error.arazzo.yaml");
    let spec_yaml = r#"arazzo: "1.0.0"
info:
  version: "1.0.0"
sourceDescriptions:
  - name: test
    url: https://example.com
    type: openapi
workflows:
  - workflowId: mixed
    steps:
      - stepId: placeholder
        operationId: noop
        onSuccess:
          - name: finish
            type: end
            unknownField: true
"#;
    std::fs::write(&spec_path, spec_yaml).unwrap_or_else(|e| panic!("write temp: {e}"));

    let result = call_validate_spec(&spec_path.to_string_lossy());

    assert_eq!(result["valid"], false, "result={result}");
    let errors = match result["errors"].as_array() {
        Some(v) => v.clone(),
        None => panic!("expected errors array: {result}"),
    };
    assert!(
        errors
            .iter()
            .any(|item| item["message"].as_str().unwrap_or_default() == "info.title is required"),
        "result={result}"
    );
    assert_eq!(
        warning_messages(&result),
        vec![
            "unrecognized field \"unknownField\"; only `x-` prefixed extension fields are permitted here"
                .to_string(),
        ],
        "result={result}"
    );

    let _ = std::fs::remove_file(&spec_path);
}

#[test]
fn test_run_workflow_error() {
    let server = start_server(|_method, _url| (500, r#"{"error":"internal"}"#.to_string()));

    let spec = make_spec(&server.base_url);
    let state = rooted_state_from_spec("test.arazzo.yaml", spec);

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data"}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    assert!(is_tool_error(&responses[1]));
}

#[test]
fn test_run_workflow_preserves_nested_dependency_error_code() {
    let mut spec = make_spec("http://127.0.0.1:9");
    spec.workflows = vec![
        Workflow {
            workflow_id: "blocked".to_string(),
            depends_on: vec!["missing".to_string()],
            steps: vec![Step {
                step_id: "request".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1never/get".to_string(),
                )),
                ..Step::default()
            }],
            ..Workflow::default()
        },
        Workflow {
            workflow_id: "parent".to_string(),
            steps: vec![Step {
                step_id: "call".to_string(),
                target: Some(StepTarget::WorkflowId("blocked".to_string())),
                ..Step::default()
            }],
            ..Workflow::default()
        },
    ];
    let state = rooted_state_from_spec("dependency.arazzo.yaml", spec);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"parent"}}}),
    ]);
    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();
    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    assert!(is_tool_error(&responses[1]));
    let payload = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    let text = payload.to_string();
    assert!(
        text.contains("RUNTIME_WORKFLOW_DEPENDENCY_UNSATISFIED"),
        "nested dependency code must cross MCP boundary: {text}"
    );
}

#[test]
fn test_unknown_tool() {
    let state = ServerState::empty();

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"nonexistent_tool","arguments":{}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    assert!(is_tool_error(&responses[1]));
}

#[test]
fn test_unknown_method() {
    let state = ServerState::empty();

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"nonexistent/method","params":{}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    // JSON-RPC method not found error
    assert!(responses[1].get("error").is_some());
    assert_eq!(responses[1]["error"]["code"], -32601);
}

#[test]
fn malformed_preview_never_reaches_transport() {
    let hit = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&hit);
    let server = start_server(move |_, _| {
        observed.store(true, Ordering::SeqCst);
        (200, "{}".into())
    });
    let state = rooted_state_from_spec("test.arazzo.yaml", make_spec(&server.base_url));
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data","dry_run":"true"}}}),
    ]);
    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).unwrap_or_else(|e| panic!("{e}"));
    let replies = parse_responses(&output);
    assert!(!hit.load(Ordering::SeqCst));
    assert_eq!(replies.len(), 1);
    assert!(is_tool_error(&replies[0]));
    assert_eq!(
        extract_tool_text(&replies[0]).unwrap_or(Value::Null)["code"],
        "MCP_INVALID_ARGUMENT"
    );
}

#[test]
fn test_dry_run() {
    let server = start_server(|_method, _url| {
        panic!("dry-run should not make HTTP requests");
    });

    let spec = make_spec(&server.base_url);
    let state = rooted_state_from_spec("test.arazzo.yaml", spec);

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data","dry_run":true}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    assert!(!is_tool_error(&responses[1]));

    let dry_run = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    assert_eq!(dry_run["kind"], "dryRun");
    let requests = dry_run["requests"].as_array();
    assert!(requests.is_some_and(|r| !r.is_empty()));
}

#[test]
fn test_dry_run_redacts_userinfo_with_multiple_at_signs() {
    let spec = make_spec("https://user:prefix@MCP-LEAKED-SECRET@example.com");
    let source = source_file_path(&spec.source_descriptions[0].url).to_string();
    let state = rooted_state_from_spec("multiple-at.arazzo.yaml", spec);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data","dry_run":true}}}),
    ]);
    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state)
        .unwrap_or_else(|err| panic!("serving MCP: {err:?}"));
    let responses = parse_responses(&output);
    assert!(!is_tool_error(&responses[1]), "{responses:?}");
    let result = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    assert_eq!(
        result["requests"][0]["url"],
        "https://[REDACTED]@example.com/data"
    );
    assert!(!String::from_utf8_lossy(&output).contains("MCP-LEAKED-SECRET"));
    fs::remove_file(source).unwrap_or_else(|err| panic!("removing source: {err}"));
}

#[test]
fn test_dry_run_redacts_url_userinfo() {
    let spec = make_spec("http://user:MCP-USERINFO-PASSWORD@example.com");
    let source = source_file_path(&spec.source_descriptions[0].url).to_string();
    let state = rooted_state_from_spec("userinfo.arazzo.yaml", spec);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"get-data","dry_run":true}}}),
    ]);
    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state)
        .unwrap_or_else(|err| panic!("serving MCP: {err:?}"));
    let responses = parse_responses(&output);
    assert!(!is_tool_error(&responses[1]), "{responses:?}");
    let result = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    assert_eq!(result["kind"], "dryRun");
    assert_eq!(
        result["requests"][0]["url"],
        "http://[REDACTED]@example.com/data"
    );
    assert!(!String::from_utf8_lossy(&output).contains("MCP-USERINFO-PASSWORD"));
    fs::remove_file(source).unwrap_or_else(|err| panic!("removing source fixture: {err:?}"));
}

#[test]
fn test_dry_run_redacts_sensitive_request_parts() {
    let server = start_server(|_method, _url| {
        panic!("dry-run should not make HTTP requests");
    });

    let spec = make_sensitive_spec(&server.base_url);
    let state = rooted_state_from_spec("sensitive.arazzo.yaml", spec);

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"send-secret","dry_run":true}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(responses.len() >= 2);
    assert!(!is_tool_error(&responses[1]));

    let payload = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    let result_text = payload.to_string();
    assert!(
        !result_text.contains("top-secret-jwt")
            && !result_text.contains("query-secret-123")
            && !result_text.contains("body-secret-123")
            && !result_text.contains("hunter2"),
        "MCP dry-run response should not contain raw secrets, got: {result_text}"
    );

    let dry_run = payload;
    assert_eq!(dry_run["kind"], "dryRun");
    let requests = dry_run["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("expected dryRun requests array: {dry_run}"));
    assert!(!requests.is_empty());

    let request = &requests[0];
    let headers = request
        .get("headers")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("expected headers object: {request}"));
    assert_eq!(
        headers.get("Authorization").and_then(Value::as_str),
        Some("[REDACTED]")
    );
    assert_eq!(
        headers.get("Accept").and_then(Value::as_str),
        Some("application/json")
    );

    let url = request
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        url.contains("token=[REDACTED]") || url.contains("token=%5BREDACTED%5D"),
        "sensitive query value should be redacted: {url}"
    );
    assert!(
        url.contains("page=1"),
        "safe query value should survive: {url}"
    );

    let body = request
        .get("body")
        .unwrap_or_else(|| panic!("expected body object: {request}"));
    assert_eq!(
        body.pointer("/clientSecret"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        body.pointer("/nested/dbPassword"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        body.pointer("/safeName"),
        Some(&Value::String("alice".to_string()))
    );
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------

fn testdata_path(rel: &str) -> String {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let joined = if rel.is_empty() { dir } else { dir.join(rel) };
    fs::canonicalize(joined)
        .unwrap_or_else(|error| panic!("fixture: {error}"))
        .to_string_lossy()
        .to_string()
}

#[test]
fn test_run_workflow_relative_source_dry_run() {
    let state = match ServerState::load(
        &[testdata_path("petstore-relative.arazzo.yaml")],
        Some(vec![testdata_path("")]),
    ) {
        Ok(state) => state,
        Err(err) => panic!("loading server state: {err}"),
    };

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"list-pets","dry_run":true}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(
        responses.len() >= 2,
        "expected 2 responses, got {responses:?}"
    );
    assert!(!is_tool_error(&responses[1]));
    let run = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    assert_eq!(run["kind"], "dryRun", "unexpected result: {run}");
    assert_eq!(run["requests"][0]["method"], "GET");
    assert_eq!(
        run["requests"][0]["url"],
        "https://petstore.example.com/v1/pets"
    );
}

#[test]
fn test_run_workflow_relative_source_outside_allowed_dirs_denied() {
    // The spec sits inside the allowed dir, but its relative source url
    // resolves to a document outside it — authorize_document must refuse.
    let state = match ServerState::load(
        &[testdata_path("mcp-denied/spec.arazzo.yaml")],
        Some(vec![testdata_path("mcp-denied")]),
    ) {
        Ok(state) => state,
        Err(err) => panic!("loading server state: {err}"),
    };

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"list-pets-denied","dry_run":true}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(
        responses.len() >= 2,
        "expected 2 responses, got {responses:?}"
    );
    assert!(
        is_tool_error(&responses[1]),
        "run_workflow should be denied, got: {}",
        responses[1]
    );

    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.contains("File access denied by server policy"),
        "expected path denial, got: {text}"
    );
    assert!(
        text.contains("outside"),
        "expected the source name in the denial, got: {text}"
    );
}

/// `path` with its `.` and `..` segments removed, which is the form RFC 3986
/// §5.2.4 leaves a resolved reference in.
fn normalized(path: &Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[test]
fn test_relative_source_vetting_list_names_the_file_the_engine_reads() {
    // The gate's coverage property, stated directly: every source the engine
    // will open is offered to authorize_document first. The dry run above
    // proves this same file is the one the request base came from.
    let spec = match arazzo_validate::parse(testdata_path("petstore-relative.arazzo.yaml")) {
        Ok(spec) => spec,
        Err(err) => panic!("parsing spec: {err}"),
    };
    let dir = std::path::PathBuf::from(testdata_path("").trim_start_matches(r"\\?\"));

    let vetted = arazzo_runtime::relative_openapi_source_paths(&spec, &dir);

    assert_eq!(vetted.len(), 1, "one source is read from disk: {vetted:?}");
    assert_eq!(vetted[0].0, "petstore");
    // The vetted path is the resolved one: RFC 3986 §5.2.4 leaves no `.` or
    // `..` segments for the gate to reason about.
    assert_eq!(
        vetted[0].1,
        normalized(&dir).join("petstore.openapi.yaml"),
        "the gate is handed the file the engine opens"
    );
}

/// A directory built for one test and removed with it. The fixtures below are
/// written at run time rather than checked into `testdata/`, which the golden
/// baseline sweeps: a document that only exists to be refused belongs to its
/// test, not to the corpus.
struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_else(|err| panic!("system time must be after the Unix epoch: {err}"))
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("arazzo-mcp-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .unwrap_or_else(|err| panic!("creating {}: {err}", path.display()));
        Self { path }
    }

    fn write(&self, name: &str, contents: &str) -> std::path::PathBuf {
        let target = self.path.join(name);
        fs::write(&target, contents)
            .unwrap_or_else(|err| panic!("writing {}: {err}", target.display()));
        target
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn test_run_workflow_self_based_source_is_refused_not_read() {
    // The spec's absolute $self makes its relative source url resolve to an
    // https URI. A file of that name sits beside the spec inside the allowed
    // dir, so the pre-resolution behavior would have read it and succeeded.
    // The engine must refuse — and refuse at build, never by fetching.
    let dir = TempDir::new("self-base");
    dir.write(
        "spec.arazzo.yaml",
        concat!(
            "arazzo: 1.1.0\n",
            "$self: https://workflows.example.com/canonical/self-base.arazzo.yaml\n",
            "info:\n",
            "  title: Self-Based Source Reference\n",
            "  version: 1.0.0\n",
            "sourceDescriptions:\n",
            "  - name: petstore\n",
            "    url: ./petstore.openapi.yaml\n",
            "    type: openapi\n",
            "workflows:\n",
            "  - workflowId: list-pets-self-base\n",
            "    steps:\n",
            "      - stepId: list\n",
            "        operationId: listPets\n",
            "        successCriteria:\n",
            "          - condition: $statusCode == 200\n",
        ),
    );
    let sibling = fs::read_to_string(testdata_path("petstore.openapi.yaml"))
        .unwrap_or_else(|err| panic!("reading the petstore fixture: {err}"));
    dir.write("petstore.openapi.yaml", &sibling);
    let spec_path = dir
        .path
        .join("spec.arazzo.yaml")
        .to_string_lossy()
        .to_string();
    let allowed = dir.path.to_string_lossy().to_string();

    let state = match ServerState::load(&[spec_path], Some(vec![allowed])) {
        Ok(state) => state,
        Err(err) => panic!("loading server state: {err}"),
    };

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"list-pets-self-base","dry_run":true}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(
        responses.len() >= 2,
        "expected 2 responses, got {responses:?}"
    );
    assert!(
        is_tool_error(&responses[1]),
        "run_workflow should be refused, got: {}",
        responses[1]
    );

    let text = responses[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.contains("https://workflows.example.com/canonical/petstore.openapi.yaml"),
        "the refusal should name the resolved URI, got: {text}"
    );
    assert!(
        !text.contains("File access denied by server policy"),
        "the source never reaches the filesystem gate, so it is not a path denial: {text}"
    );
}

// ---------------------------------------------------------------------------
#[test]
fn test_generate_workflow_emits_document_file_name_not_absolute_path() {
    let file_path = testdata_path("petstore.openapi.yaml");
    let state = rooted_file_state(&file_path);
    assert!(
        Path::new(&file_path).is_absolute(),
        "fixture path must be absolute to exercise the MCP scenario"
    );

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"generate_workflow","arguments":{"file_path": file_path}}}),
    ]);

    let reader = Cursor::new(messages);
    let mut output = Vec::new();
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(
        responses.len() >= 2,
        "expected 2 responses, got {responses:?}"
    );
    let result = generation_tool_result(&responses[1]);
    let yaml = result["yaml"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a yaml string in result: {result}"));

    assert!(
        yaml.contains("url: petstore.openapi.yaml"),
        "expected the document's own file name as url, got:\n{yaml}"
    );
    assert!(
        !yaml.contains("https://petstore.example.com"),
        "the API base URL must not be baked into sourceDescriptions[].url:\n{yaml}"
    );
    assert!(
        !yaml.contains(&file_path),
        "the absolute directory file_path came from must not leak into the \
         generated document:\n{yaml}"
    );
}

#[cfg(unix)]
#[test]
fn test_generate_workflow_guards_colon_bearing_file_name() {
    let openapi_yaml = fs::read_to_string(testdata_path("petstore.openapi.yaml"))
        .unwrap_or_else(|err| panic!("reading petstore.openapi.yaml fixture: {err}"));
    let dir = std::env::temp_dir().join(format!(
        "arazzo-mcp-colon-filename-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("creating temp dir: {err}"));
    let spec_path = dir.join("api:v2.openapi.yaml");
    fs::write(&spec_path, &openapi_yaml).unwrap_or_else(|err| panic!("writing fixture: {err}"));
    let file_path = spec_path.to_string_lossy().to_string();

    let state = rooted_file_state(&file_path);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"generate_workflow","arguments":{"file_path": file_path}}}),
    ]);

    let (reader, mut output) = eof_after_responses(messages);
    protocol::serve(reader, &mut output, &state).ok();

    let responses = parse_responses(&output);
    assert!(
        responses.len() >= 2,
        "expected 2 responses, got {responses:?}"
    );
    let result = generation_tool_result(&responses[1]);
    let yaml = result["yaml"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a yaml string in result: {result}"));

    assert!(
        yaml.contains("url: ./api:v2.openapi.yaml"),
        "expected the ./-guarded document file name as url, got:\n{yaml}"
    );

    let generated_path = dir.join("generated.arazzo.yaml");
    fs::write(&generated_path, yaml).unwrap_or_else(|err| panic!("writing generated spec: {err}"));
    let run_state = match ServerState::load(
        &[generated_path.to_string_lossy().to_string()],
        Some(vec![dir.to_string_lossy().to_string()]),
    ) {
        Ok(state) => state,
        Err(err) => panic!("loading server state: {err}"),
    };
    let run_messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_workflow","arguments":{"workflow_id":"crud-pets","dry_run":true,"inputs":{"ApiKeyAuth":"secret"}}}}),
    ]);
    let (run_reader, mut run_output) = eof_after_responses(run_messages);
    protocol::serve(run_reader, &mut run_output, &run_state).ok();
    let run_responses = parse_responses(&run_output);
    assert!(
        run_responses.len() >= 2,
        "expected 2 responses, got {run_responses:?}"
    );
    assert!(!is_tool_error(&run_responses[1]));
    let run_result = extract_tool_text(&run_responses[1]).unwrap_or(Value::Null);
    let first_request_url = run_result["requests"][0]["url"]
        .as_str()
        .unwrap_or_else(|| panic!("expected requests[0].url in result: {run_result}"));
    assert!(
        first_request_url.starts_with("https://petstore.example.com"),
        "expected the document's real servers[0] base, got: {first_request_url}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn describe_workflow_reports_an_omitted_source_type_as_null() {
    let mut spec = make_spec("http://127.0.0.1:9");
    spec.source_descriptions[0].type_ = None;
    let state = rooted_state_from_spec("test.arazzo.yaml", spec);
    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"describe_workflow","arguments":{"workflow_id":"get-data"}}}),
    ]);

    let mut output = Vec::new();
    protocol::serve(Cursor::new(messages), &mut output, &state).ok();

    let responses = parse_responses(&output);
    let detail = extract_tool_text(&responses[1]).unwrap_or(Value::Null);
    assert_eq!(
        detail["sources"][0].get("type"),
        Some(&Value::Null),
        "{detail}"
    );
}

/// Runs the real `arazzo-mcp` binary from `dir`, feeding it `stdin` and
/// closing it so the server exits at end of input.
fn run_mcp_binary(dir: &Path, stdin: &[u8]) -> std::process::Output {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_arazzo-mcp"))
        .current_dir(dir)
        .env_remove("ARAZZO_MCP_T_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|err| panic!("spawning arazzo-mcp: {err}"));
    child
        .stdin
        .take()
        .unwrap_or_else(|| panic!("arazzo-mcp stdin was not piped"))
        .write_all(stdin)
        .unwrap_or_else(|err| panic!("writing arazzo-mcp stdin: {err}"));
    // A regressed `.env` loader spins forever; fail the test instead of
    // hanging the suite.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while child
        .try_wait()
        .unwrap_or_else(|err| panic!("polling arazzo-mcp: {err}"))
        .is_none()
    {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            panic!("arazzo-mcp did not exit");
        }
        thread::sleep(Duration::from_millis(20));
    }
    child
        .wait_with_output()
        .unwrap_or_else(|err| panic!("waiting for arazzo-mcp: {err}"))
}

#[test]
fn test_env_file_report_stays_off_the_stdout_framing() {
    static SEQUENCE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let base = std::env::temp_dir().join(format!(
        "arazzo-mcp-env-file-{}-{nanos}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let with_env = base.join("with-env");
    let without_env = base.join("without-env");
    for dir in [&with_env, &without_env] {
        fs::create_dir_all(dir).unwrap_or_else(|err| panic!("creating {}: {err}", dir.display()));
    }
    let sentinel = "sentinel-0b7d41c3-must-not-leak";
    fs::write(
        with_env.join(".env"),
        format!("ARAZZO_MCP_T_ENV={sentinel}\nNO_SEPARATOR\n"),
    )
    .unwrap_or_else(|err| panic!("writing .env: {err}"));

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
    ]);
    let output = run_mcp_binary(&with_env, &messages);
    let baseline = run_mcp_binary(&without_env, &messages);
    let _ = fs::remove_dir_all(&base);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("warning: .env:2: ignored line: no `=` separator\n"),
        "{stderr}"
    );
    assert!(
        stderr.contains("loaded .env: set 1, kept 0 already in the environment, ignored 1\n"),
        "{stderr}"
    );
    assert!(!stderr.contains(sentinel), "value leaked: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&baseline.stderr),
        format!(
            "{}{}",
            arazzo_mcp::OPERATOR_TRUST_NOTICE,
            file_policy_notice()
        ),
        "no .env must add only the fixed startup notices"
    );

    assert_eq!(
        output.stdout, baseline.stdout,
        "stdout framing changed by .env"
    );
    let responses = parse_responses(&output.stdout);
    assert_eq!(responses.len(), 1, "{responses:?}");
    assert!(responses[0]["result"]["serverInfo"]["name"]
        .as_str()
        .is_some_and(|name| name == "arazzo-mcp"));
}

#[test]
fn test_env_directory_does_not_hang_the_server() {
    static SEQUENCE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let base = std::env::temp_dir().join(format!(
        "arazzo-mcp-env-dir-{}-{nanos}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let with_env = base.join("with-env");
    let without_env = base.join("without-env");
    fs::create_dir_all(with_env.join(".env"))
        .unwrap_or_else(|err| panic!("creating .env directory: {err}"));
    fs::create_dir_all(&without_env)
        .unwrap_or_else(|err| panic!("creating {}: {err}", without_env.display()));

    let messages = build_messages(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}),
    ]);
    let output = run_mcp_binary(&with_env, &messages);
    let baseline = run_mcp_binary(&without_env, &messages);
    let _ = fs::remove_dir_all(&base);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    let policy = file_policy_notice();
    let startup: Vec<&str> = arazzo_mcp::OPERATOR_TRUST_NOTICE
        .lines()
        .chain([policy.trim_end()])
        .collect();
    if cfg!(windows) {
        assert_eq!(lines, startup, "{stderr}");
    } else {
        assert_eq!(lines.len(), 2 + startup.len(), "{stderr}");
        assert_eq!(lines[2..], startup[..], "{stderr}");
        assert!(
            lines[0].starts_with("warning: .env:1: stopped reading: "),
            "{stderr}"
        );
        assert_eq!(
            lines[1], "loaded .env: set 0, kept 0 already in the environment, ignored 0",
            "{stderr}"
        );
    }
    assert_eq!(
        output.stdout, baseline.stdout,
        "stdout framing changed by .env"
    );
    let responses = parse_responses(&output.stdout);
    assert_eq!(responses.len(), 1, "{responses:?}");
    assert!(responses[0]["result"]["serverInfo"]["name"]
        .as_str()
        .is_some_and(|name| name == "arazzo-mcp"));
}

#[test]
fn run_workflow_result_renders_each_bytes_output_as_its_descriptor() {
    use arazzo_runtime::{Blob, BytesDescriptor, ExecutionResult};

    let photo = Blob::new(b"PLANTED-MCP-PHOTO-BYTES".to_vec()).with_media_type("image/png");
    let key = Blob::new(b"PLANTED-MCP-KEY-BYTES".to_vec()).sensitive();
    let result = ExecutionResult {
        outputs: Ok(BTreeMap::from([("id".to_owned(), json!("p1"))])),
        output_blobs: BTreeMap::from([
            ("photo".to_owned(), photo.clone()),
            ("key".to_owned(), key),
        ]),
        events: Vec::new(),
    };
    let projected = arazzo_mcp::handlers::project_run_result(&result, false, 1 << 20);
    let response = json!({ "result": projected });
    assert!(!is_tool_error(&response), "{response}");
    let run = extract_tool_text(&response).unwrap_or(Value::Null);
    assert_eq!(
        run,
        json!({"kind":"success", "outputs":{
            "id":"p1",
            "photo":BytesDescriptor::of(
                b"PLANTED-MCP-PHOTO-BYTES",
                Some("image/png".to_owned()),
                None
            ).to_value(),
            "key":{"kind":"bytes", "redacted":true}
        }})
    );
    assert_eq!(run["outputs"]["photo"]["size"], 23);
    let text = response.to_string();
    assert!(!text.contains("PLANTED-MCP"), "{text}");
    assert!(!text.contains("UExBTlRFRC1NQ1"), "{text}");
}
