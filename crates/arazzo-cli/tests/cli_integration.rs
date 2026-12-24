#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(delta) => delta.as_nanos(),
            Err(_) => 0,
        };
        let mut path = std::env::temp_dir();
        path.push(format!("{}-{}-{}", prefix, std::process::id(), nanos));
        if let Err(err) = fs::create_dir_all(&path) {
            panic!("creating temp dir {}: {err}", path.display());
        }
        common::write_in(&path, "https://example.com");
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

fn cli_bin() -> PathBuf {
    match std::env::var("CARGO_BIN_EXE_arazzo-cli") {
        Ok(bin) => PathBuf::from(bin),
        Err(_) => {
            let mut path = repo_root();
            path.push("target/debug/arazzo-cli");
            if path.exists() {
                path
            } else {
                panic!(
                    "CLI binary path not found at {}; CARGO_BIN_EXE_arazzo-cli missing",
                    path.display()
                );
            }
        }
    }
}

fn repo_root() -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../..");
    match fs::canonicalize(&path) {
        Ok(v) => v,
        Err(err) => panic!("canonicalizing repo root {}: {err}", path.display()),
    }
}

fn fixture_spec() -> PathBuf {
    let mut path = repo_root();
    path.push("examples/httpbin-get.arazzo.yaml");
    path
}

fn run(args: &[&str], current_dir: Option<&Path>) -> std::process::Output {
    let mut cmd = Command::new(cli_bin());
    cmd.args(args);
    if let Some(dir) = current_dir {
        cmd.current_dir(dir);
    }
    match cmd.output() {
        Ok(output) => output,
        Err(err) => panic!("running command {args:?}: {err}"),
    }
}

fn stdout_json(output: &std::process::Output) -> Value {
    match serde_json::from_slice::<Value>(&output.stdout) {
        Ok(value) => value,
        Err(err) => panic!(
            "parsing JSON stdout failed: {err}; stdout={}",
            String::from_utf8_lossy(&output.stdout)
        ),
    }
}

fn stdout_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn combined_text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn assert_run_json_kind(body: &Value, expected: &str) {
    let kind = body.get("kind").and_then(Value::as_str).unwrap_or_default();
    assert_eq!(kind, expected, "unexpected run JSON envelope: {body}");
}

fn run_json_requests(body: &Value) -> &Vec<Value> {
    assert_run_json_kind(body, "dryRun");
    match body.get("requests").and_then(Value::as_array) {
        Some(v) => v,
        None => panic!("expected dryRun.requests array, got: {body}"),
    }
}

fn run_json_warnings(body: &Value) -> Vec<String> {
    let Some(items) = body.get("warnings").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect()
}

fn assert_replay_json_kind(body: &Value, expected: &str) {
    let kind = body.get("kind").and_then(Value::as_str).unwrap_or_default();
    assert_eq!(kind, expected, "unexpected replay JSON envelope: {body}");
}

fn expression_warning_spec() -> &'static str {
    r#"
arazzo: 1.0.0
info:
  title: Expression Diagnostics
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationId: fixtureGetItems
        outputs:
          bad: $steps.missing.outputs.value
"#
}

fn asyncapi_source_spec() -> &'static str {
    r#"
arazzo: 1.1.0
info:
  title: AsyncAPI Source
  version: 1.0.0
sourceDescriptions:
  - name: events
    url: https://example.com/asyncapi.yaml
    type: asyncapi
workflows:
  - workflowId: inspect-source
    summary: Inspect source metadata
    steps:
      - stepId: inspect
        operationId: fixtureGetInspect
"#
}

fn asyncapi_channel_spec() -> &'static str {
    r#"
arazzo: 1.1.0
info:
  title: AsyncAPI Channel
  version: 1.0.0
sourceDescriptions:
  - name: events
    url: https://example.com/asyncapi.yaml
    type: asyncapi
workflows:
  - workflowId: inspect-async
    steps:
      - stepId: prepare
        operationId: fixtureGetPrepare
      - stepId: receive-event
        channelPath: '{$sourceDescriptions.events.url}#/channels/events'
        action: receive
        timeout: 5000
        correlationId: $inputs.eventId
        dependsOn:
          - prepare
  - workflowId: run-async
    steps:
      - stepId: receive-event
        channelPath: '{$sourceDescriptions.events.url}#/channels/events'
        action: receive
"#
}

fn read_json_file(path: &Path) -> Value {
    let raw = match fs::read_to_string(path) {
        Ok(value) => value,
        Err(err) => panic!("reading JSON file {}: {err}", path.display()),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(value) => value,
        Err(err) => panic!("parsing JSON file {}: {err}", path.display()),
    }
}

fn write_file(path: &Path, contents: &str) {
    if let Err(err) = fs::write(path, contents) {
        panic!("writing {}: {err}", path.display());
    }
}

// ── Hermetic httpbin-like server ────────────────────────────────────
//
// The run --step tests execute the CLI subprocess against a local
// tiny_http server instead of the live httpbin.org, so the suite passes
// with no outbound network access.

struct MockHttpbin {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for MockHttpbin {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Starts a local server emulating the httpbin endpoints the example specs
/// use: GET /get echoes origin/url, POST /post echoes the JSON body under
/// "json" the way httpbin.org does.
fn start_mock_httpbin() -> MockHttpbin {
    let server = match tiny_http::Server::http("127.0.0.1:0") {
        Ok(server) => server,
        Err(err) => panic!("binding mock httpbin server: {err}"),
    };
    let base_url = format!("http://{}", server.server_addr());
    let responses_base = base_url.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match server.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(mut request)) => {
                    let method = request.method().as_str().to_string();
                    let path = request.url().split('?').next().unwrap_or("").to_string();
                    let mut body = String::new();
                    let _ = request.as_reader().read_to_string(&mut body);

                    let payload = match (method.as_str(), path.as_str()) {
                        ("GET", "/get") => json!({
                            "origin": "127.0.0.1",
                            "url": format!("{responses_base}/get"),
                        }),
                        ("POST", "/post") | ("PUT", "/put") => {
                            let parsed =
                                serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
                            json!({
                                "origin": "127.0.0.1",
                                "url": format!("{responses_base}{path}"),
                                "json": parsed,
                            })
                        }
                        _ => json!({"error": format!("unhandled {method} {path}")}),
                    };
                    let status = if payload.get("error").is_some() {
                        404
                    } else {
                        200
                    };

                    let header = match tiny_http::Header::from_bytes(
                        &b"Content-Type"[..],
                        &b"application/json"[..],
                    ) {
                        Ok(header) => header,
                        Err(()) => panic!("building content-type header"),
                    };
                    let response = tiny_http::Response::from_string(payload.to_string())
                        .with_status_code(tiny_http::StatusCode(status))
                        .with_header(header);
                    let _ = request.respond(response);
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
    });

    MockHttpbin {
        base_url,
        stop,
        handle: Some(handle),
    }
}

/// Copies an example spec into `dir` with its live httpbin.org source URL
/// rewritten to the local mock server. The example file itself is unchanged.
fn hermetic_example_spec(example: &str, base_url: &str, dir: &Path) -> PathBuf {
    let mut source = repo_root();
    source.push("examples");
    source.push(example);
    let raw = match fs::read_to_string(&source) {
        Ok(value) => value,
        Err(err) => panic!("reading example {}: {err}", source.display()),
    };
    let description = repo_root().join("examples/descriptions/httpbin.openapi.yaml");
    let openapi = fs::read_to_string(&description)
        .unwrap_or_else(|err| panic!("reading explicit httpbin description: {err}"));
    write_file(
        &dir.join("httpbin.openapi.yaml"),
        &openapi.replace("https://httpbin.org", base_url),
    );
    let rewritten = raw
        .replace(
            "./descriptions/httpbin.openapi.yaml",
            "./httpbin.openapi.yaml",
        )
        .replace(
            "descriptions/httpbin.openapi.yaml",
            "./httpbin.openapi.yaml",
        );
    let dest = dir.join(example);
    write_file(&dest, &rewritten);
    dest
}

#[test]
fn validate_json_reports_valid_metadata() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert_eq!(
        body.get("title"),
        Some(&Value::String("HTTPBin Demo".to_string()))
    );
    assert_eq!(body.get("workflows"), Some(&Value::Number(3.into())));
}

fn warning_fixture_spec() -> PathBuf {
    common::warning_spec()
}

const OPERATION_PATH_WARNING: &str =
    "unrecognized field \"unknownField\"; only `x-` prefixed extension fields are permitted here";

fn validate_issue_messages(body: &Value, field: &str) -> Vec<String> {
    let Some(items) = body.get(field).and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.get("message").and_then(Value::as_str))
        .map(ToString::to_string)
        .collect()
}

#[test]
fn validate_warning_only_spec_stays_valid_and_exits_zero() {
    let spec = warning_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["validate", &spec_str].as_slice(), None);
    assert!(
        output.status.success(),
        "warning-only spec must exit 0; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = stdout_text(&output);
    assert!(
        stdout.contains("Valid Arazzo 1.0.1 spec"),
        "warning-only spec should still report valid; stdout={stdout}"
    );

    // The enclosing object is the root, so human output has no path prefix.
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        stderr.contains(&format!("warning: {OPERATION_PATH_WARNING}")),
        "missing unknown-field warning; stderr={stderr}"
    );
}

#[test]
fn validate_json_reports_warnings_without_failing() {
    let spec = warning_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert!(
        body.get("errors").is_none(),
        "warning-only spec must not report errors; body={body}"
    );

    let warnings = match body.get("warnings").and_then(Value::as_array) {
        Some(v) => v.clone(),
        None => panic!("expected warnings array in validate JSON; body={body}"),
    };
    assert_eq!(warnings.len(), 1, "body={body}");
    assert_eq!(
        validate_issue_messages(&body, "warnings"),
        vec![OPERATION_PATH_WARNING.to_string()]
    );

    let first = match warnings[0].as_object() {
        Some(v) => v,
        None => panic!("expected structured warning object, got: {}", warnings[0]),
    };
    assert_eq!(
        first.get("source"),
        Some(&Value::String("validation".to_string()))
    );
    assert_eq!(
        first.get("kind"),
        Some(&Value::String("unknownField".to_string()))
    );
    assert!(
        first.get("path").is_none(),
        "root diagnostic path must be omitted: {first:?}"
    );
}

#[test]
fn validate_strict_promotes_warnings_to_errors() {
    let spec = warning_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "--strict", "validate", &spec_str].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "--strict must fail on a warning-only spec; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    assert_eq!(
        validate_issue_messages(&body, "errors"),
        vec![OPERATION_PATH_WARNING.to_string()],
        "--strict must report the same findings as errors; body={body}"
    );
    assert!(
        body.get("warnings").is_none(),
        "promoted findings must not remain in warnings; body={body}"
    );
}

#[test]
fn validate_inline_action_value_warns_and_strict_rejects() {
    let temp = TempDir::new("arazzo-inline-action-value");
    let spec = temp.path().join("inline-action-value.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: "1.1.0"
info:
  title: Inline action value
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
        onSuccess:
          - name: inline
            type: end
            value: null
"#,
    );
    let spec_path = spec.to_string_lossy().to_string();
    let normal = run(["--json", "validate", &spec_path].as_slice(), None);
    assert!(
        normal.status.success(),
        "normal validation failed: {}",
        combined_text(&normal)
    );
    let normal_body = stdout_json(&normal);
    assert_eq!(validate_issue_messages(&normal_body, "warnings").len(), 1);
    assert!(validate_issue_messages(&normal_body, "warnings")[0].contains("\"value\""));

    let strict = run(
        ["--json", "--strict", "validate", &spec_path].as_slice(),
        None,
    );
    assert!(
        !strict.status.success(),
        "strict validation must reject value"
    );
    let strict_body = stdout_json(&strict);
    assert_eq!(validate_issue_messages(&strict_body, "errors").len(), 1);
    assert!(validate_issue_messages(&strict_body, "errors")[0].contains("\"value\""));
    assert!(strict_body.get("warnings").is_none());
}

/// The ac-46638 runtime executes only an explicit `version: xpath-10`; every
/// other schema-valid XPath declaration used to validate clean and then fail
/// at run time. `validate` now names that cliff ahead of execution as an
/// `unsupportedXpathVersion` warning, and `--strict` promotes it.
#[test]
fn validate_xpath_version_advisory_warns_and_strict_rejects() {
    let temp = TempDir::new("arazzo-xpath-version-advisory");
    let spec = temp.path().join("xpath-version-advisory.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: "1.1.0"
info:
  title: XPath version advisory
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
        successCriteria:
          - context: $response.body
            condition: //ok
            type: xpath
"#,
    );
    let spec_path = spec.to_string_lossy().to_string();

    let normal = run(["--json", "validate", &spec_path].as_slice(), None);
    assert!(
        normal.status.success(),
        "the advisory must not fail validation: {}",
        combined_text(&normal)
    );
    let normal_body = stdout_json(&normal);
    assert_eq!(normal_body.get("valid"), Some(&Value::Bool(true)));
    let messages = validate_issue_messages(&normal_body, "warnings");
    assert_eq!(messages.len(), 1, "body={normal_body}");
    for expected in [
        "\"xpath-31\"",
        "declare an Expression Type Object",
        "\"xpath-10\"",
    ] {
        assert!(
            messages[0].contains(expected),
            "missing {expected:?} in: {}",
            messages[0]
        );
    }
    let warning = match normal_body.get("warnings").and_then(Value::as_array) {
        Some(warnings) => warnings[0].clone(),
        None => panic!("expected warnings array in validate JSON; body={normal_body}"),
    };
    assert_eq!(
        warning.get("kind"),
        Some(&Value::String("unsupportedXpathVersion".to_string()))
    );
    assert_eq!(
        warning.get("path"),
        Some(&Value::String(
            "workflow \"wf\" > step \"s1\".successCriteria[0].type".to_string()
        ))
    );

    let strict = run(
        ["--json", "--strict", "validate", &spec_path].as_slice(),
        None,
    );
    assert!(
        !strict.status.success(),
        "--strict must reject the advisory: {}",
        combined_text(&strict)
    );
    let strict_body = stdout_json(&strict);
    assert_eq!(strict_body.get("valid"), Some(&Value::Bool(false)));
    assert_eq!(
        validate_issue_messages(&strict_body, "errors"),
        messages,
        "--strict must report the same finding as an error; body={strict_body}"
    );
    assert!(strict_body.get("warnings").is_none());
}

#[test]
fn validate_former_action_presence_markers_warn_and_strict_promotes() {
    let temp = TempDir::new("arazzo-action-presence-marker");
    let spec = temp.path().join("action-presence-marker.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: "1.1.0"
info:
  title: Action presence marker spellings
  version: "1.0.0"
__arazzo_cli_internal_reference_present: true
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
        onSuccess:
          - name: finish
            type: end
            __arazzo_cli_internal_value_present: true
"#,
    );
    let spec_path = spec.to_string_lossy().to_string();
    let normal = run(["--json", "validate", &spec_path].as_slice(), None);
    assert!(
        normal.status.success(),
        "normal validation failed: {}",
        combined_text(&normal)
    );
    let normal_body = stdout_json(&normal);
    let warnings = validate_issue_messages(&normal_body, "warnings");
    assert_eq!(warnings.len(), 2, "body={normal_body}");
    assert!(warnings
        .iter()
        .any(|message| message.contains("__arazzo_cli_internal_reference_present")));
    assert!(warnings
        .iter()
        .any(|message| message.contains("__arazzo_cli_internal_value_present")));

    let strict = run(
        ["--json", "--strict", "validate", &spec_path].as_slice(),
        None,
    );
    assert!(
        !strict.status.success(),
        "strict validation must reject unknown marker spellings"
    );
    let strict_body = stdout_json(&strict);
    let errors = validate_issue_messages(&strict_body, "errors");
    assert_eq!(errors.len(), 2, "body={strict_body}");
    assert!(errors
        .iter()
        .any(|message| message.contains("__arazzo_cli_internal_reference_present")));
    assert!(errors
        .iter()
        .any(|message| message.contains("__arazzo_cli_internal_value_present")));
    assert!(strict_body.get("warnings").is_none());
}

#[test]
fn null_reusable_action_reference_is_rejected_before_dry_run() {
    let temp = TempDir::new("arazzo-null-action-reference");
    let spec = temp.path().join("null-action-reference.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: "1.1.0"
info:
  title: Null action reference
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
        onSuccess:
          - reference: null
"#,
    );
    let spec_path = spec.to_string_lossy().to_string();
    let validate = run(["--json", "validate", &spec_path].as_slice(), None);
    assert!(
        !validate.status.success(),
        "null reference must fail validation"
    );
    assert!(combined_text(&validate)
        .contains("reference must be a non-empty runtime expression string"));

    let dry_run = run(
        ["--json", "run", &spec_path, "wf", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        !dry_run.status.success(),
        "dry-run must not accept null reference"
    );
    assert!(
        combined_text(&dry_run).contains("reference must be a non-empty runtime expression string")
    );
}

#[test]
fn validate_component_null_action_fields_warn_and_strict_promote() {
    let temp = TempDir::new("arazzo-component-null-action-fields");
    let spec = temp.path().join("component-null-action-fields.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: "1.1.0"
info:
  title: Component null action fields
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
components:
  successActions:
    nullReference: {name: success, type: end, reference: null}
    nullValue: {name: successValue, type: end, value: null}
  failureActions:
    nullReference: {name: failure, type: end, reference: null}
    nullValue: {name: failureValue, type: end, value: null}
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
"#,
    );
    let spec_path = spec.to_string_lossy().to_string();
    let normal = run(["--json", "validate", &spec_path].as_slice(), None);
    assert!(
        normal.status.success(),
        "component unknown fields should warn: {}",
        combined_text(&normal)
    );
    let normal_body = stdout_json(&normal);
    let warnings = validate_issue_messages(&normal_body, "warnings");
    assert_eq!(warnings.len(), 4, "body={normal_body}");
    assert_eq!(
        warnings
            .iter()
            .filter(|message| message.contains("\"reference\""))
            .count(),
        2,
        "body={normal_body}"
    );
    assert_eq!(
        warnings
            .iter()
            .filter(|message| message.contains("\"value\""))
            .count(),
        2,
        "body={normal_body}"
    );

    let strict = run(
        ["--json", "--strict", "validate", &spec_path].as_slice(),
        None,
    );
    assert!(
        !strict.status.success(),
        "strict must promote component warnings"
    );
    let strict_body = stdout_json(&strict);
    assert_eq!(validate_issue_messages(&strict_body, "errors").len(), 4);
    assert!(strict_body.get("warnings").is_none());
}

#[test]
fn validate_component_reference_shapes_warn_and_strict_promote() {
    let temp = TempDir::new("arazzo-component-reference-shapes");
    let shapes = [
        ("nullReference", "null"),
        ("emptyReference", "''"),
        ("stringReference", "$components.successActions.target"),
        ("numberReference", "42"),
        ("sequenceReference", "[bad, shape]"),
        ("mappingReference", "{bad: shape}"),
    ];
    for section in ["successActions", "failureActions"] {
        for (name, shape) in shapes {
            let spec = temp.path().join(format!("{section}-{name}.arazzo.yaml"));
            write_file(
                &spec,
                &format!(
                    r#"arazzo: "1.1.0"
info: {{title: Component reference shape, version: "1.0.0"}}
sourceDescriptions: [{{name: api, url: ./fixture.openapi.json, type: openapi}}]
components:
  {section}:
    {name}: {{name: action, type: end, reference: {shape}}}
workflows:
  - workflowId: wf
    steps: [{{stepId: s1, operationId: fixtureGetS1}}]
"#
                ),
            );
            let spec_path = spec.to_string_lossy().to_string();
            let normal = run(["--json", "validate", &spec_path].as_slice(), None);
            assert!(
                normal.status.success(),
                "{section}/{name}: {}",
                combined_text(&normal)
            );
            let normal_body = stdout_json(&normal);
            let warnings = validate_issue_messages(&normal_body, "warnings");
            assert_eq!(warnings.len(), 1, "{section}/{name}: body={normal_body}");
            assert!(warnings[0].contains("\"reference\""));

            let strict = run(
                ["--json", "--strict", "validate", &spec_path].as_slice(),
                None,
            );
            assert!(
                !strict.status.success(),
                "{section}/{name} must strict-promote"
            );
            let strict_body = stdout_json(&strict);
            let errors = validate_issue_messages(&strict_body, "errors");
            assert_eq!(errors.len(), 1, "{section}/{name}: body={strict_body}");
            assert!(errors[0].contains("\"reference\""));
            assert!(strict_body.get("warnings").is_none());
        }
    }
}

/// SHOULD-level identifier document (ac-0379b): a `workflowId`, `stepId`,
/// and `sourceDescriptions[].name` that each violate `^[A-Za-z0-9_\-]+$`.
/// Written to a temp file rather than `testdata/` — the golden spec
/// baseline sweeps that directory, and this ticket's writes scope does not
/// include it.
fn identifier_warning_spec(temp: &TempDir) -> PathBuf {
    let path = temp.path().join("identifier-warnings.arazzo.yaml");
    write_file(
        &path,
        r#"arazzo: "1.1.0"
info:
  title: Identifier warnings
  version: "1.0.0"
sourceDescriptions:
  - name: "bad source!"
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: "bad workflow!"
    steps:
      - stepId: "bad step!"
        operationId: fixtureGetTest
"#,
    );
    path
}

#[test]
fn validate_json_reports_should_level_identifier_warnings_without_failing() {
    let temp = TempDir::new("arazzo-identifier-warnings");
    let spec = identifier_warning_spec(&temp);
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(
        output.status.success(),
        "SHOULD-level-only violations must exit 0; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert!(
        body.get("errors").is_none(),
        "warning-only spec must not report errors; body={body}"
    );

    let warnings = match body.get("warnings").and_then(Value::as_array) {
        Some(v) => v.clone(),
        None => panic!("expected warnings array in validate JSON; body={body}"),
    };
    assert_eq!(warnings.len(), 3, "body={body}");
    assert!(
        warnings
            .iter()
            .all(|w| w.get("kind") == Some(&Value::String("invalidIdentifier".to_string()))),
        "expected every finding to carry kind invalidIdentifier; warnings={warnings:?}"
    );
}

#[test]
fn validate_strict_promotes_should_level_identifier_warnings_to_errors() {
    let temp = TempDir::new("arazzo-identifier-warnings-strict");
    let spec = identifier_warning_spec(&temp);
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "--strict", "validate", &spec_str].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "--strict must fail a SHOULD-level-only warning spec; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = match body.get("errors").and_then(Value::as_array) {
        Some(v) => v.clone(),
        None => panic!("expected errors array under --strict; body={body}"),
    };
    assert_eq!(errors.len(), 3, "body={body}");
    assert!(
        errors
            .iter()
            .all(|e| e.get("kind") == Some(&Value::String("invalidIdentifier".to_string()))),
        "errors={errors:?}"
    );
    assert!(
        body.get("warnings").is_none(),
        "promoted findings must not remain in warnings; body={body}"
    );
}

/// A workflow-level field that is neither modeled nor `x-*` prefixed
/// (ac-85c4a). Written to a temp file rather than `testdata/` — the golden
/// spec baseline sweeps that directory, and this ticket's writes scope does
/// not include it.
fn unknown_field_warning_spec(temp: &TempDir) -> PathBuf {
    let path = temp.path().join("unknown-field-warning.arazzo.yaml");
    write_file(
        &path,
        r#"arazzo: "1.1.0"
info:
  title: Unknown field warning
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf1
    sucessCriteriaTypo: not-an-x-extension
    steps:
      - stepId: s1
        operationId: fixtureGetTest
"#,
    );
    path
}

#[test]
fn validate_json_reports_unknown_field_warning_without_failing() {
    let temp = TempDir::new("arazzo-unknown-field-warning");
    let spec = unknown_field_warning_spec(&temp);
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(
        output.status.success(),
        "an unknown-field warning must exit 0 by default; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert!(
        body.get("errors").is_none(),
        "warning-only spec must not report errors; body={body}"
    );

    let warnings = match body.get("warnings").and_then(Value::as_array) {
        Some(v) => v.clone(),
        None => panic!("expected warnings array in validate JSON; body={body}"),
    };
    assert_eq!(warnings.len(), 1, "body={body}");
    assert_eq!(
        warnings[0].get("kind"),
        Some(&Value::String("unknownField".to_string())),
        "warnings={warnings:?}"
    );
    assert_eq!(
        warnings[0].get("path"),
        Some(&Value::String("workflow \"wf1\"".to_string()))
    );
}

#[test]
fn validate_strict_promotes_unknown_field_warning_to_error() {
    let temp = TempDir::new("arazzo-unknown-field-warning-strict");
    let spec = unknown_field_warning_spec(&temp);
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "--strict", "validate", &spec_str].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "--strict must fail an unknown-field warning; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = match body.get("errors").and_then(Value::as_array) {
        Some(v) => v.clone(),
        None => panic!("expected errors array under --strict; body={body}"),
    };
    assert_eq!(errors.len(), 1, "body={body}");
    assert_eq!(
        errors[0].get("kind"),
        Some(&Value::String("unknownField".to_string())),
        "errors={errors:?}"
    );
    assert!(
        body.get("warnings").is_none(),
        "promoted findings must not remain in warnings; body={body}"
    );
}

fn querystring_fixture_spec() -> PathBuf {
    let mut path = repo_root();
    path.push("testdata/querystring-parameter.arazzo.yaml");
    path
}

/// Before `querystring` was modeled this exact file failed to parse at all:
/// `unknown variant \`querystring\`, expected one of \`path\`, \`query\`,
/// \`header\`, \`cookie\``, with the whole document rejected over one parameter.
#[test]
fn validate_accepts_the_querystring_parameter_location() {
    let spec = querystring_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(
        output.status.success(),
        "a 1.1.0 document using in: querystring must validate; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert!(
        body.get("errors").is_none() && body.get("warnings").is_none(),
        "expected a clean validation; body={body}"
    );
}

/// The value is the whole query component and is written verbatim: `=` and `&`
/// stay as the author encoded them rather than being escaped a second time.
#[test]
fn dry_run_inserts_the_querystring_value_verbatim() {
    let spec = querystring_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "run", &spec_str, "search-verbatim", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "dry run failed; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let body = stdout_json(&output);
    let requests = match body.get("requests").and_then(Value::as_array) {
        Some(requests) => requests,
        None => panic!("expected a requests array; body={body}"),
    };
    assert_eq!(requests.len(), 1, "body={body}");
    assert_eq!(
        requests[0].get("url"),
        Some(&Value::String(
            "https://search.example.com/v1/index?q=red+shoes&limit=10".to_string()
        )),
        "body={body}"
    );
}

/// The same document one minor version behind. `querystring` does not exist in
/// Arazzo 1.0.x, so both commands refuse it — `run` included, which is the half
/// that matters: `run` loads through `arazzo_validate::parse`, which discards
/// warnings, so nothing short of an error can stop it executing.
///
/// The fixture lives in a temp dir rather than `testdata/`: the golden spec
/// baseline sweeps that directory, and a permanently-invalid document there
/// would move it.
#[test]
fn a_1_0_document_using_querystring_is_refused_by_validate_and_run() {
    let temp = TempDir::new("arazzo-querystring-1-0");
    let spec_path = temp.path().join("v101.arazzo.yaml");
    write_file(
        &spec_path,
        r#"
arazzo: 1.0.1
info:
  title: Querystring parameter location
  version: 1.0.0
sourceDescriptions:
  - name: search
    url: ./search.openapi.json
    type: openapi
workflows:
  - workflowId: search-verbatim
    steps:
      - stepId: query-index
        operationId: fixtureGetIndex
        parameters:
          - name: filter
            in: querystring
            value: q=red+shoes&limit=10
"#,
    );
    let spec_str = spec_path.to_string_lossy().to_string();

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(
        !output.status.success(),
        "a 1.0.x document using in: querystring must fail validation; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    assert!(
        body.get("warnings").is_none(),
        "the finding is an error, not a warning; body={body}"
    );
    let errors = validate_issue_messages(&body, "errors");
    assert_eq!(errors.len(), 1, "body={body}");
    assert!(
        errors[0].contains("1.1.0") && errors[0].contains("arazzo: 1.0.1"),
        "the error must name both versions: {}",
        errors[0]
    );
    assert!(
        errors[0].contains("declare arazzo: 1.1.0"),
        "the error must state the remedy: {}",
        errors[0]
    );

    // The point of the ticket: this dry run used to succeed and print
    // `GET https://search.example.com/v1/index?q=red+shoes&limit=10`.
    let output = run(
        ["--json", "run", &spec_str, "search-verbatim", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "run must refuse the document rather than execute it; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    let error = match body.get("error").and_then(Value::as_str) {
        Some(error) => error,
        None => panic!("expected an error string; body={body}"),
    };
    assert!(
        error.contains("1.1.0") && error.contains("arazzo: 1.0.1"),
        "run must report the same finding as validate: {error}"
    );
    assert!(
        body.get("requests").is_none(),
        "no request may be resolved from a refused document; body={body}"
    );
}

/// A non-string `querystring` value cannot become a query component. This dry
/// run used to succeed with the query silently dropped — a query-less
/// `GET https://search.example.com/v1/index`, exit 0 — which is exactly the
/// request-goes-wrong-unnoticed shape; now the step fails.
#[test]
fn run_fails_on_a_non_string_querystring_value() {
    let temp = TempDir::new("arazzo-querystring-non-string");
    let spec_path = temp.path().join("nonstring.arazzo.yaml");
    write_file(
        &spec_path,
        r#"
arazzo: 1.1.0
info:
  title: Non-string querystring value
  version: 1.0.0
sourceDescriptions:
  - name: search
    url: ./search.openapi.json
    type: openapi
workflows:
  - workflowId: wf1
    steps:
      - stepId: probe
        operationId: fixtureGetIndex
        parameters:
          - name: filter
            in: querystring
            value:
              q: red
"#,
    );
    let spec_str = spec_path.to_string_lossy().to_string();

    let output = run(
        ["--json", "run", &spec_str, "wf1", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "a non-string querystring value must fail the step, not drop the query; stdout={}",
        stdout_text(&output)
    );

    let body = stdout_json(&output);
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUNTIME_INVALID_PARAMETER_VALUE"),
        "body={body}"
    );
    let error = match body.get("error").and_then(Value::as_str) {
        Some(error) => error,
        None => panic!("expected an error string; body={body}"),
    };
    assert!(
        error.contains("filter") && error.contains("probe") && error.contains("object"),
        "the error must name the parameter, the step, and the type: {error}"
    );
}

#[test]
fn validate_reports_errors_and_warnings_together() {
    let temp = TempDir::new("arazzo-validate-mixed");
    let spec_path = temp.path().join("mixed.arazzo.yaml");
    // Missing info.title (error) plus one ordinary unknown-field warning.
    write_file(
        &spec_path,
        r#"
arazzo: 1.0.0
info:
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: mixed
    steps:
      - stepId: s1
        operationId: fixtureGetTest
        onSuccess:
          - name: finish
            type: end
            unknownField: true
"#,
    );
    let spec_str = spec_path.to_string_lossy().to_string();
    let mixed_warning =
        "unrecognized field \"unknownField\"; only `x-` prefixed extension fields are permitted here";

    let output = run(["--json", "validate", &spec_str].as_slice(), None);
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    assert!(
        validate_issue_messages(&body, "errors").contains(&"info.title is required".to_string()),
        "body={body}"
    );
    assert_eq!(
        validate_issue_messages(&body, "warnings"),
        vec![mixed_warning.to_string()],
        "a failing document must still carry its warnings; body={body}"
    );

    // --strict leaves nothing classified as a warning.
    let strict = run(
        ["--json", "--strict", "validate", &spec_str].as_slice(),
        None,
    );
    assert!(!strict.status.success());
    let strict_body = stdout_json(&strict);
    let strict_errors = validate_issue_messages(&strict_body, "errors");
    assert!(
        strict_errors.contains(&"info.title is required".to_string())
            && strict_errors.contains(&mixed_warning.to_string()),
        "strict must fold warnings into errors; body={strict_body}"
    );
    assert!(strict_body.get("warnings").is_none(), "body={strict_body}");
}

#[test]
fn validate_strict_human_output_fails_with_findings() {
    let spec = warning_fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--strict", "validate", &spec_str].as_slice(), None);
    assert!(!output.status.success());

    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        stderr.contains("validation failed:"),
        "strict human output should fail loudly; stderr={stderr}"
    );
    assert!(
        stderr.contains(OPERATION_PATH_WARNING),
        "strict human output should list the finding; stderr={stderr}"
    );
}

#[test]
fn validate_strict_stays_silent_on_clean_spec() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "--strict", "validate", &spec_str].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "--strict must not fail a spec with no findings; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
}

#[test]
fn validate_json_accepts_arazzo_1_1_asyncapi_source() {
    let temp = TempDir::new("arazzo-asyncapi-validate");
    let spec_path = temp.path().join("asyncapi.arazzo.yaml");
    write_file(&spec_path, asyncapi_source_spec());

    let output = run(
        ["--json", "validate", &spec_path.to_string_lossy()].as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert_eq!(
        body.get("version"),
        Some(&Value::String("1.1.0".to_string()))
    );
    assert_eq!(body.get("sources"), Some(&Value::Number(1.into())));
}

#[test]
fn validate_json_accepts_supported_async_step_metadata() {
    let temp = TempDir::new("arazzo-async-step-validate");
    let spec_path = temp.path().join("async-step.arazzo.yaml");
    write_file(
        &spec_path,
        &asyncapi_channel_spec().replace("https://example.com/asyncapi.yaml", "./events.json"),
    );
    // Validate now admits receive targets offline. Keep this metadata success
    // case backed by a real local source, including its correlation definition.
    write_file(
        &temp.path().join("events.json"),
        &json!({
            "asyncapi": "3.0.0",
            "info": {"title": "Events", "version": "1"},
            "servers": {"local": {"host": "broker.invalid:9092", "protocol": "kafka"}},
            "channels": {"events": {
                "address": "events",
                "messages": {"event": {
                    "contentType": "application/json",
                    "correlationId": {"location": "$message.payload#/eventId"}
                }}
            }}
        })
        .to_string(),
    );

    let output = run(
        ["--json", "validate", &spec_path.to_string_lossy()].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(true)));
    assert_eq!(
        body.get("version"),
        Some(&Value::String("1.1.0".to_string()))
    );
}

#[test]
fn validate_json_reports_specific_async_and_dependency_diagnostics() {
    let temp = TempDir::new("arazzo-async-step-invalid");
    let spec_path = temp.path().join("invalid-async-step.arazzo.yaml");
    write_file(
        &spec_path,
        r#"
arazzo: 1.1.0
info:
  title: Invalid AsyncAPI Channel
  version: 1.0.0
sourceDescriptions:
  - name: events
    url: https://example.com/asyncapi.yaml
    type: asyncapi
workflows:
  - workflowId: invalid-async
    steps:
      - stepId: publish-event
        channelPath: '{$sourceDescriptions.events.url}#/channels/events'
        action: send
        correlationId: event-1
        dependsOn:
          - $workflows.other.steps.done
"#,
    );

    let output = run(
        ["--json", "validate", &spec_path.to_string_lossy()].as_slice(),
        None,
    );
    assert!(!output.status.success());
    let body = stdout_json(&output);
    let kinds = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("validation output should contain errors: {body}"))
        .iter()
        .filter_map(|error| error.get("kind").and_then(Value::as_str))
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"invalidAsyncStep"), "diagnostics: {body}");
    assert!(
        kinds.contains(&"unsupportedDependencyScope"),
        "diagnostics: {body}"
    );
}

#[test]
fn catalog_json_reports_asyncapi_source_type() {
    let temp = TempDir::new("arazzo-asyncapi-catalog");
    let spec_path = temp.path().join("asyncapi.arazzo.yaml");
    write_file(&spec_path, asyncapi_source_spec());

    let output = run(
        ["--json", "catalog", &temp.path().to_string_lossy()].as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    assert_eq!(
        body.pointer("/0/sources/0/type"),
        Some(&Value::String("asyncapi".to_string()))
    );
}

#[test]
fn show_json_reports_asyncapi_source_type() {
    let temp = TempDir::new("arazzo-asyncapi-show");
    let spec_path = temp.path().join("asyncapi.arazzo.yaml");
    write_file(&spec_path, asyncapi_source_spec());

    let output = run(
        [
            "--json",
            "show",
            "inspect-source",
            "--dir",
            &temp.path().to_string_lossy(),
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    assert_eq!(
        body.pointer("/sources/0/type"),
        Some(&Value::String("asyncapi".to_string()))
    );
}

#[test]
fn list_json_does_not_add_source_descriptions() {
    let temp = TempDir::new("arazzo-asyncapi-list");
    let spec_path = temp.path().join("asyncapi.arazzo.yaml");
    write_file(&spec_path, asyncapi_source_spec());

    let output = run(
        ["--json", "list", &spec_path.to_string_lossy()].as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let workflow = body
        .get(0)
        .unwrap_or_else(|| panic!("list output should contain one workflow: {body}"));
    assert_eq!(
        workflow.get("id"),
        Some(&Value::String("inspect-source".to_string()))
    );
    assert!(workflow.get("sources").is_none());
    assert!(workflow.get("sourceDescriptions").is_none());
}

#[test]
fn list_json_contains_expected_workflows() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "list", &spec_str].as_slice(), None);
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = match body.as_array() {
        Some(v) => v,
        None => panic!("expected list output array, got: {body}"),
    };
    assert_eq!(rows.len(), 3);

    let mut ids = Vec::<String>::new();
    for row in rows {
        let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
        ids.push(id.to_string());
    }
    ids.sort();

    assert_eq!(
        ids,
        vec![
            "echo-headers".to_string(),
            "get-origin".to_string(),
            "status-check".to_string()
        ]
    );
}

#[test]
fn catalog_and_show_json_work_with_temp_directory() {
    let temp = TempDir::new("arazzo-catalog-test");
    let source = fixture_spec();
    let mut one = temp.path().to_path_buf();
    one.push("one.yaml");
    let mut two = temp.path().to_path_buf();
    two.push("two.yaml");

    if let Err(err) = fs::copy(&source, &one) {
        panic!("copying fixture to {}: {err}", one.display());
    }
    let second_content = match fs::read_to_string(&source) {
        Ok(v) => v,
        Err(err) => panic!("reading fixture {}: {err}", source.display()),
    };
    let second_content =
        second_content.replace("workflowId: status-check", "workflowId: status-check-two");
    if let Err(err) = fs::write(&two, second_content) {
        panic!("writing adjusted fixture {}: {err}", two.display());
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let catalog = run(["--json", "catalog", &dir_str].as_slice(), None);
    assert!(catalog.status.success());
    let catalog_body = stdout_json(&catalog);
    let rows = match catalog_body.as_array() {
        Some(v) => v,
        None => panic!("expected catalog array, got: {catalog_body}"),
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].get("file"),
        Some(&Value::String("one.yaml".to_string()))
    );
    assert_eq!(
        rows[1].get("file"),
        Some(&Value::String("two.yaml".to_string()))
    );

    let show = run(
        ["--json", "show", "status-check", "--dir", &dir_str].as_slice(),
        None,
    );
    assert!(show.status.success());
    let show_body = stdout_json(&show);
    assert_eq!(
        show_body.get("id"),
        Some(&Value::String("status-check".to_string()))
    );
    assert_eq!(show_body.get("step_count"), Some(&Value::Number(2.into())));
    let steps_arr = show_body.get("steps").and_then(|v| v.as_array());
    assert_eq!(steps_arr.map(|a| a.len()), Some(2));
}

#[test]
fn catalog_and_show_support_yml_extension() {
    let temp = TempDir::new("arazzo-catalog-yml");
    let source = fixture_spec();
    let mut yml_path = temp.path().to_path_buf();
    yml_path.push("only.yml");

    if let Err(err) = fs::copy(&source, &yml_path) {
        panic!("copying fixture to {}: {err}", yml_path.display());
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let catalog = run(["--json", "catalog", &dir_str].as_slice(), None);
    assert!(catalog.status.success());
    let catalog_body = stdout_json(&catalog);
    let rows = match catalog_body.as_array() {
        Some(v) => v,
        None => panic!("expected catalog array, got: {catalog_body}"),
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].get("file"),
        Some(&Value::String("only.yml".to_string()))
    );

    let show = run(
        ["--json", "show", "status-check", "--dir", &dir_str].as_slice(),
        None,
    );
    assert!(show.status.success());
}

#[test]
fn show_errors_on_duplicate_workflow_id() {
    let temp = TempDir::new("arazzo-show-dup-test");
    let source = fixture_spec();
    let mut one = temp.path().to_path_buf();
    one.push("a.yaml");
    let mut two = temp.path().to_path_buf();
    two.push("b.yaml");

    if let Err(err) = fs::copy(&source, &one) {
        panic!("copying fixture to {}: {err}", one.display());
    }
    if let Err(err) = fs::copy(&source, &two) {
        panic!("copying fixture to {}: {err}", two.display());
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let show = run(
        ["show", "status-check", "--dir", &dir_str].as_slice(),
        Some(temp.path()),
    );
    assert!(!show.status.success());
    let stderr = String::from_utf8_lossy(&show.stderr);
    assert!(stderr.contains("found in multiple files"));
}

#[test]
fn run_dry_run_json_returns_request_plan() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert_eq!(rows.len(), 2);

    let first = &rows[0];
    assert_eq!(
        first.get("stepId"),
        Some(&Value::String("check-status".to_string()))
    );
    assert_eq!(first.get("method"), Some(&Value::String("GET".to_string())));
    let first_url = first.get("url").and_then(Value::as_str).unwrap_or_default();
    assert!(first_url.contains("/status/429"));

    let second = &rows[1];
    assert_eq!(
        second.get("stepId"),
        Some(&Value::String("handle-error".to_string()))
    );
    assert_eq!(
        second.get("method"),
        Some(&Value::String("GET".to_string()))
    );
    let second_url = second
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(second_url.contains("/get"));
}

#[test]
fn run_expr_diagnostics_warn_includes_warnings_in_json() {
    let temp = TempDir::new("arazzo-expr-diag-warn");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("diag.yaml");
    write_file(&spec_path, expression_warning_spec());

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--expr-diagnostics",
            "warn",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1);

    let warnings = run_json_warnings(&body);
    assert!(!warnings.is_empty(), "expected warnings in warn mode");
    assert!(warnings[0].contains("step \"step-one\""));
    assert!(warnings[0].contains("output \"bad\""));
}

#[test]
fn run_expr_diagnostics_error_fails_with_code() {
    let temp = TempDir::new("arazzo-expr-diag-error");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("diag.yaml");
    write_file(&spec_path, expression_warning_spec());

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--expr-diagnostics",
            "error",
        ]
        .as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "error diagnostics mode should fail on expression warnings"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUNTIME_EXPRESSION_DIAGNOSTICS")
    );
    let warnings = run_json_warnings(&body);
    assert!(!warnings.is_empty(), "error mode should include warnings");
}

#[test]
fn run_rejects_invalid_input_format() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "bad",
        ]
        .as_slice(),
        None,
    );
    assert!(!output.status.success());

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("invalid input format"));
}

#[test]
fn validate_json_reports_invalid_spec_errors() {
    let temp = TempDir::new("arazzo-validate-invalid");
    let mut invalid = temp.path().to_path_buf();
    invalid.push("bad.yaml");
    let content = r#"
arazzo: 1.0.0
info:
  version: 1.0.0
sourceDescriptions:
  - name: s1
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps: []
"#;
    if let Err(err) = fs::write(&invalid, content) {
        panic!("writing invalid spec {}: {err}", invalid.display());
    }

    let invalid_str = invalid.to_string_lossy().to_string();
    let output = run(["--json", "validate", &invalid_str].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    assert!(!errors.is_empty());
    let first = errors[0].as_object().unwrap_or_else(|| {
        panic!(
            "expected structured validate error object, got: {}",
            errors[0]
        )
    });
    assert_eq!(
        first.get("source"),
        Some(&Value::String("validation".to_string()))
    );
    assert!(first.get("kind").and_then(Value::as_str).is_some());
    assert!(first.get("message").and_then(Value::as_str).is_some());
}

#[test]
fn validate_json_reports_parameter_context_path_and_kind() {
    let temp = TempDir::new("arazzo-validate-parameter-context");
    let spec_path = temp.path().join("missing-parameter-location.yaml");
    write_file(
        &spec_path,
        r#"
arazzo: "1.1.0"
info:
  title: Parameter context JSON
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: request
        operationId: invoke
        parameters:
          - name: missing-location
            value: value
"#,
    );

    let spec = spec_path.to_string_lossy().to_string();
    let output = run(["--json", "validate", &spec].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("validation output should contain errors: {body}"));
    let issue = errors
        .iter()
        .find(|error| {
            error.get("kind").and_then(Value::as_str) == Some("invalidParameterLocation")
                && error.get("path").and_then(Value::as_str)
                    == Some("workflow \"wf\" > step \"request\".parameters[0].in")
        })
        .unwrap_or_else(|| panic!("missing parameter context diagnostic: {errors:?}"));
    assert_eq!(
        issue.get("source").and_then(Value::as_str),
        Some("validation")
    );
}

#[test]
fn validate_json_reports_action_fixed_field_path_and_kind() {
    let temp = TempDir::new("arazzo-validate-action-fixed-field");
    let spec_path = temp.path().join("success-retry.yaml");
    write_file(
        &spec_path,
        r#"
arazzo: "1.1.0"
info:
  title: Action fixed-field JSON
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: request
        operationId: invoke
        onSuccess:
          - name: retry-is-failure-only
            type: retry
"#,
    );

    let spec = spec_path.to_string_lossy().to_string();
    let output = run(["--json", "validate", &spec].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("validation output should contain errors: {body}"));
    assert_eq!(errors.len(), 1, "unexpected action diagnostics: {body}");
    assert_eq!(
        errors[0],
        serde_json::json!({
            "source": "validation",
            "kind": "invalidRetryField",
            "path": "workflow \"wf\" > step \"request\".onSuccess[0].type",
            "message": "workflow \"wf\" > step \"request\".onSuccess[0].type must be end or goto for a success action"
        }),
        "action fixed-field JSON contract changed: {body}"
    );
}

#[test]
fn validate_json_reports_unknown_operation_path_source_reference() {
    let temp = TempDir::new("arazzo-validate-unknown-source");
    let mut invalid = temp.path().to_path_buf();
    invalid.push("unknown-source.yaml");
    let content = r#"
arazzo: 1.0.0
info:
  title: Unknown Source Validate
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationPath: "{$sourceDescriptions.missing.url}#/paths/~1items/get"
"#;
    write_file(&invalid, content);

    let invalid_str = invalid.to_string_lossy().to_string();
    let output = run(["--json", "validate", &invalid_str].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    assert!(!errors.is_empty());
    let issue = errors
        .iter()
        .find(|item| {
            item.get("kind").and_then(Value::as_str) == Some("invalidReference")
                && item
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .contains("operationPath")
        })
        .unwrap_or_else(|| panic!("expected invalidReference on operationPath, got: {errors:?}"));
    assert!(issue
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .contains("unknown sourceDescription"));
}

/// ac-4a71f: a step `outputs` key that violates the specification's MUST-level
/// `^[a-zA-Z0-9\.\-_]+$` regular expression reports kind `invalidIdentifier`
/// over `--json`. This fails if only the `ValidationErrorKind` variant is
/// added and the defining crate's exhaustive `name()` mapping is not updated.
#[test]
fn validate_json_reports_invalid_identifier_kind_for_bad_outputs_key() {
    let temp = TempDir::new("arazzo-validate-invalid-identifier");
    let mut invalid = temp.path().to_path_buf();
    invalid.push("bad-outputs-key.yaml");
    let content = r#"
arazzo: 1.1.0
info:
  title: Invalid Identifier
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf1
    steps:
      - stepId: s1
        operationId: fixtureGetTest
        outputs:
          "bad key!": $response.body
"#;
    write_file(&invalid, content);

    let invalid_str = invalid.to_string_lossy().to_string();
    let output = run(["--json", "validate", &invalid_str].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    let issue = errors
        .iter()
        .find(|item| item.get("kind").and_then(Value::as_str) == Some("invalidIdentifier"))
        .unwrap_or_else(|| panic!("expected an invalidIdentifier error, got: {errors:?}"));
    assert!(issue
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .contains("outputs"));
}

#[test]
fn validate_json_reports_invalid_selector_type_kind() {
    let temp = TempDir::new("arazzo-validate-invalid-selector-type");
    let mut invalid = temp.path().to_path_buf();
    invalid.push("bad-selector-type.yaml");
    let content = r#"
arazzo: 1.1.0
info:
  title: Invalid Selector Type
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf1
    steps:
      - stepId: s1
        operationId: fixtureGetTest
        outputs:
          result:
            context: $response.body
            selector: '$'
            type: bogus
"#;
    write_file(&invalid, content);

    let invalid_str = invalid.to_string_lossy().to_string();
    let output = run(["--json", "validate", &invalid_str].as_slice(), None);
    assert!(!output.status.success());

    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    let issue = errors
        .iter()
        .find(|item| item.get("kind").and_then(Value::as_str) == Some("invalidSelectorType"))
        .unwrap_or_else(|| panic!("expected an invalidSelectorType error, got: {errors:?}"));
    assert!(issue
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .contains("outputs.result.type"));

    for field in ["errors", "warnings"] {
        if let Some(items) = body.get(field).and_then(Value::as_array) {
            assert!(
                items
                    .iter()
                    .all(|item| item.get("kind").and_then(Value::as_str) != Some("unknown")),
                "{field} contains an unknown validation kind: {items:?}"
            );
        }
    }
}

#[test]
fn show_not_found_returns_non_zero_exit() {
    let temp = TempDir::new("arazzo-show-not-found");
    let source = fixture_spec();
    let mut file = temp.path().to_path_buf();
    file.push("spec.yaml");
    if let Err(err) = fs::copy(&source, &file) {
        panic!("copying fixture to {}: {err}", file.display());
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let output = run(
        ["show", "missing-workflow", "--dir", &dir_str].as_slice(),
        None,
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not found"));
}

#[test]
fn run_json_reports_error_for_missing_workflow() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "missing-workflow", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "JSON error output should exit with non-zero code"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert!(body.get("error").is_some());
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUNTIME_WORKFLOW_NOT_FOUND")
    );
}

#[test]
fn run_json_reports_error_code_for_missing_spec_file() {
    let output = run(
        [
            "--json",
            "run",
            "/definitely/missing/spec.yaml",
            "any-workflow",
            "--dry-run",
        ]
        .as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "JSON error output should exit with non-zero code"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUN_SPEC_READ_FILE")
    );
}

#[test]
fn run_json_reports_error_code_for_missing_openapi_file() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--openapi",
            "/definitely/missing/openapi.yaml",
        ]
        .as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "JSON error output should exit with non-zero code"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUN_OPENAPI_READ_FILE")
    );
}

#[test]
fn run_json_reports_validation_error_for_unknown_source_description_reference() {
    let temp = TempDir::new("arazzo-run-unknown-source");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("unknown-source.yaml");
    let spec = r#"
arazzo: 1.0.0
info:
  title: Unknown Source Test
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationPath: "{$sourceDescriptions.missing.url}#/paths/~1items/get"
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "wf", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "JSON error output should exit with non-zero code"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUN_SPEC_VALIDATION")
    );
    let error = body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(error.contains("unknown sourceDescription"));
}

#[test]
fn catalog_json_skips_invalid_yaml_files() {
    let temp = TempDir::new("arazzo-catalog-skip-invalid");
    let source = fixture_spec();
    let mut valid = temp.path().to_path_buf();
    valid.push("valid.yaml");
    if let Err(err) = fs::copy(&source, &valid) {
        panic!("copying fixture to {}: {err}", valid.display());
    }

    let mut invalid = temp.path().to_path_buf();
    invalid.push("invalid.yaml");
    if let Err(err) = fs::write(&invalid, "not: [valid") {
        panic!("writing invalid yaml {}: {err}", invalid.display());
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let output = run(["--json", "catalog", &dir_str].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    let rows = match body.as_array() {
        Some(v) => v,
        None => panic!("expected catalog array, got: {body}"),
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].get("file"),
        Some(&Value::String("valid.yaml".to_string()))
    );
}

#[test]
fn run_dry_run_expands_env_input_values() {
    std::env::set_var("ARAZZO_TEST_CODE", "204");
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=$ARAZZO_TEST_CODE",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert!(!rows.is_empty());
    let first = &rows[0];
    let url = first.get("url").and_then(Value::as_str).unwrap_or_default();
    assert!(url.contains("/status/204"));
}

#[test]
fn run_dry_run_input_json_preserves_integer_type() {
    let temp = TempDir::new("arazzo-input-json");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input-json",
            "code=429",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert!(!rows.is_empty());
    let url = rows[0]
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        url.ends_with("/status/429"),
        "unexpected request url: {url}"
    );

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/inputs/code"),
        Some(&Value::Number(429.into()))
    );
}

#[test]
fn run_trace_writes_file_and_preserves_json_stdout() {
    let temp = TempDir::new("arazzo-trace-success");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert_eq!(rows.len(), 2);

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.get("schemaVersion"),
        Some(&Value::String("trace.v2".to_string()))
    );
    assert_eq!(
        trace.pointer("/run/status"),
        Some(&Value::String("success".to_string()))
    );
    assert_eq!(
        trace.pointer("/run/workflowId"),
        Some(&Value::String("status-check".to_string()))
    );
    let trace_steps = trace
        .get("steps")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    assert!(!trace_steps.is_empty());
}

#[test]
fn run_trace_honors_execution_timeout_flag() {
    let temp = TempDir::new("arazzo-trace-timeout");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
            "--execution-timeout",
            "2s",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/run/timeoutMs"),
        Some(&Value::Number(2000.into()))
    );
}

#[test]
fn run_trace_writes_on_failure() {
    let temp = TempDir::new("arazzo-trace-failure");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "missing-workflow",
            "--dry-run",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "JSON error output should exit with non-zero code"
    );

    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert!(body.get("error").is_some());

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/run/status"),
        Some(&Value::String("failure".to_string()))
    );
    let run_error = trace
        .pointer("/run/error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(run_error.contains("missing-workflow"));
}

#[test]
fn run_trace_redacts_sensitive_headers_and_query_values() {
    let temp = TempDir::new("arazzo-trace-redact-headers");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("trace.yaml");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Trace Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationId: fixtureGetItems
        parameters:
          - name: token
            in: query
            value: $inputs.token
          - name: page
            in: query
            value: "1"
          - name: Authorization
            in: header
            value: $inputs.auth
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--input",
            "token=super-secret",
            "--input",
            "auth=Bearer top-secret",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);
    let auth = trace
        .pointer("/steps/0/request/headers/Authorization")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(auth, "[REDACTED]");

    let url = trace
        .pointer("/steps/0/request/url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(url.contains("token=%5BREDACTED%5D") || url.contains("token=[REDACTED]"));
    assert!(url.contains("page=1"));
}

#[test]
fn run_trace_redacts_sensitive_json_fields() {
    let temp = TempDir::new("arazzo-trace-redact-json");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("trace.yaml");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Trace JSON Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationId: fixturePostSubmit
        requestBody:
          contentType: application/json
          payload:
            username: alice
            password: $inputs.password
            nested:
              client_secret: abc123
              token: $inputs.token
              safe: ok
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--input",
            "password=p4ss",
            "--input",
            "token=tok123",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/inputs/password"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        trace.pointer("/inputs/token"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/password"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/nested/client_secret"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/nested/token"),
        Some(&Value::String("[REDACTED]".to_string()))
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/nested/safe"),
        Some(&Value::String("ok".to_string()))
    );
}

#[test]
fn run_trace_write_failure_returns_error() {
    let temp = TempDir::new("arazzo-trace-write-fail");
    let trace_dir = temp.path().to_string_lossy().to_string();

    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        [
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=200",
            "--trace",
            &trace_dir,
        ]
        .as_slice(),
        None,
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("writing trace"));
}

#[test]
fn replay_json_reexecutes_trace_successfully() {
    let temp = TempDir::new("arazzo-replay-success");
    let spec_path = hermetic_example_spec(
        "httpbin-get.arazzo.yaml",
        "https://httpbin.org",
        temp.path(),
    );
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let trace_output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(trace_output.status.success());

    let replay_output = run(["--json", "replay", &trace_str].as_slice(), None);
    assert!(replay_output.status.success());
    let body = stdout_json(&replay_output);
    assert_replay_json_kind(&body, "success");
    assert_eq!(
        body.get("requestsChecked"),
        Some(&Value::Number(2.into())),
        "expected replay to validate two HTTP requests"
    );
}

#[test]
fn replay_refuses_a_trace_v1_file_naming_both_versions() {
    let temp = TempDir::new("arazzo-replay-v1");
    let spec_path = hermetic_example_spec(
        "httpbin-get.arazzo.yaml",
        "https://httpbin.org",
        temp.path(),
    );
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");
    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let trace_output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(trace_output.status.success());
    let mut trace = read_json_file(&trace_path);
    trace["schemaVersion"] = Value::String("trace.v1".to_string());
    for step in trace["steps"].as_array_mut().into_iter().flatten() {
        if let Some(response) = step.get_mut("response").and_then(Value::as_object_mut) {
            response.remove("mediaType");
            response.insert("contentType".to_string(), Value::String("json".to_string()));
            response.insert("bodyPreview".to_string(), Value::String("{}".to_string()));
        }
    }
    if let Err(err) = fs::write(&trace_path, trace.to_string()) {
        panic!("writing v1 trace {}: {err}", trace_path.display());
    }

    let replay_output = run(["--json", "replay", &trace_str].as_slice(), None);
    assert!(!replay_output.status.success());
    let body = stdout_json(&replay_output);
    assert_replay_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("REPLAY_TRACE_LOAD")
    );
    let message = body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        message.contains("\"trace.v1\"") && message.contains("\"trace.v2\""),
        "{message}"
    );
}

#[test]
fn replay_json_reports_request_drift_error() {
    let temp = TempDir::new("arazzo-replay-drift");
    let spec_path = hermetic_example_spec(
        "httpbin-get.arazzo.yaml",
        "https://httpbin.org",
        temp.path(),
    );
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let trace_output = run(
        [
            "--json",
            "run",
            &spec_str,
            "status-check",
            "--dry-run",
            "--input",
            "code=429",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(trace_output.status.success());

    let spec_raw = match fs::read_to_string(&spec_path) {
        Ok(raw) => raw,
        Err(err) => panic!("reading {}: {err}", spec_path.display()),
    };
    let drifted = spec_raw.replace("~1status~1%7Bcode%7D/get", "~1status~1200/get");
    assert_ne!(
        spec_raw, drifted,
        "the authored canonical target must change"
    );
    if let Err(err) = fs::write(&spec_path, drifted) {
        panic!("writing drifted spec {}: {err}", spec_path.display());
    }

    let replay_output = run(["--json", "replay", &trace_str].as_slice(), None);
    assert!(!replay_output.status.success());
    let body = stdout_json(&replay_output);
    assert_replay_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUNTIME_REPLAY_REQUEST_MISMATCH")
    );
}

// ---------------------------------------------------------------------------
// --parallel flag tests
// ---------------------------------------------------------------------------

fn parallel_spec_content() -> &'static str {
    r#"
arazzo: 1.0.0
info:
  title: Parallel Test
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: independent
    steps:
      - stepId: a
        operationId: fixtureGetGet
        parameters:
          - name: label
            in: query
            value: "alpha"
        successCriteria:
          - condition: $statusCode == 200
      - stepId: b
        operationId: fixtureGetGet
        parameters:
          - name: label
            in: query
            value: "bravo"
        successCriteria:
          - condition: $statusCode == 200
  - workflowId: dependent
    steps:
      - stepId: first
        operationId: fixtureGetGet
        successCriteria:
          - condition: $statusCode == 200
        outputs:
          val: $response.body#/origin
      - stepId: second
        operationId: fixtureGetGet
        parameters:
          - name: echo
            in: query
            value: $steps.first.outputs.val
        successCriteria:
          - condition: $statusCode == 200
"#
}

#[test]
fn run_parallel_dry_run_json_returns_all_steps() {
    let temp = TempDir::new("arazzo-parallel-dry-run");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("parallel.yaml");
    write_file(&spec_path, parallel_spec_content());

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "independent",
            "--dry-run",
            "--parallel",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert_eq!(rows.len(), 2);

    let ids: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.get("stepId").and_then(Value::as_str))
        .collect();
    assert!(ids.contains(&"a"));
    assert!(ids.contains(&"b"));
}

#[test]
fn run_dry_run_operation_id_resolves_with_openapi_flag() {
    let temp = TempDir::new("arazzo-opid-openapi");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("opid.arazzo.yaml");
    let mut openapi_path = temp.path().to_path_buf();
    openapi_path.push("api.yaml");

    write_file(
        &spec_path,
        r#"
arazzo: 1.0.0
info:
  title: OperationId CLI Test
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./api.yaml
    type: openapi
workflows:
  - workflowId: opid
    steps:
      - stepId: list-widgets
        operationId: listWidgets
"#,
    );

    write_file(
        &openapi_path,
        r#"
openapi: 3.0.3
info:
  title: Test API
  version: 1.0.0
servers:
  - url: https://example.com
paths:
  /widgets:
    get:
      operationId: listWidgets
      responses:
        "200":
          description: ok
"#,
    );

    let spec_str = spec_path.to_string_lossy().to_string();
    let openapi_str = openapi_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "opid",
            "--dry-run",
            "--openapi",
            &openapi_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = run_json_requests(&body);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].get("stepId"),
        Some(&Value::String("list-widgets".to_string()))
    );
    assert_eq!(
        rows[0].get("method"),
        Some(&Value::String("GET".to_string()))
    );
    assert_eq!(
        rows[0].get("url"),
        Some(&Value::String("https://example.com/widgets".to_string()))
    );
}

#[test]
fn run_parallel_trace_records_parallel_flag() {
    let temp = TempDir::new("arazzo-parallel-trace");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("parallel.yaml");
    write_file(&spec_path, parallel_spec_content());
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "independent",
            "--dry-run",
            "--parallel",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/run/parallel"),
        Some(&Value::Bool(true)),
        "trace should record parallel: true"
    );
    assert_eq!(
        trace.pointer("/run/status"),
        Some(&Value::String("success".to_string()))
    );
}

#[test]
fn run_sequential_trace_records_parallel_false() {
    let temp = TempDir::new("arazzo-sequential-trace");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("parallel.yaml");
    write_file(&spec_path, parallel_spec_content());
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "dependent",
            "--dry-run",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);
    assert_eq!(
        trace.pointer("/run/parallel"),
        Some(&Value::Bool(false)),
        "trace should record parallel: false when flag is not set"
    );
}

// ---------------------------------------------------------------------------
// schema command tests
// ---------------------------------------------------------------------------

#[test]
fn version_flag_prints_crate_version() {
    let output = run(["--version"].as_slice(), None);
    assert!(output.status.success());
    let text = stdout_text(&output);
    assert!(
        text.contains(env!("CARGO_PKG_VERSION")),
        "--version output should contain the crate version: {text}"
    );
}

#[test]
fn root_help_surfaces_agent_workflow() {
    let output = run(["--help"].as_slice(), None);
    assert!(output.status.success());
    let help = stdout_text(&output);

    assert!(help.contains("For agents: use --json"));
    assert!(help.contains("For agents:"));
    assert!(help.contains("arazzo-cli schema <command>"));
    assert!(help.contains("arazzo-cli run <spec> <workflow-id> --dry-run --json"));
    assert!(help.contains("Diagnostics go to stderr"));
}

#[test]
fn bare_cli_surfaces_agent_guidance() {
    let output = run([].as_slice(), None);
    let help = combined_text(&output);

    assert!(help.contains("For agents:"));
    assert!(help.contains("arazzo-cli schema <command>"));
    assert!(help.contains("arazzo-cli run <spec> <workflow-id> --dry-run --json"));
}

#[test]
fn run_help_surfaces_agent_safe_execution_notes() {
    let output = run(["run", "--help"].as_slice(), None);
    assert!(output.status.success());
    let help = stdout_text(&output);

    assert!(help.contains("Execute a workflow from an Arazzo spec"));
    assert!(help.contains("Path to an Arazzo YAML or JSON spec file"));
    assert!(help.contains("String input as key=value"));
    assert!(help.contains("Build and print the request plan without sending HTTP requests"));
    assert!(help.contains("For agents:"));
    assert!(help.contains("Use --dry-run --json to preview requests without sending HTTP traffic"));
    assert!(help.contains("Use schema run to inspect the JSON output contract"));

    for command in ["run", "test"] {
        let output = run(&[command, "--help"], None);
        assert!(output.status.success());
        let help = stdout_text(&output);
        assert!(help.contains("--input-json <INPUT_JSON>"));
        assert!(help.contains("key=<json-value>"));
    }
}

#[test]
fn schema_lists_available_commands() {
    let output = run(["schema"].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    let names = match body.as_array() {
        Some(v) => v,
        None => panic!("expected schema array, got: {body}"),
    };
    let strs: Vec<&str> = names.iter().filter_map(Value::as_str).collect();
    assert!(strs.contains(&"validate"));
    assert!(strs.contains(&"list"));
    assert!(strs.contains(&"catalog"));
    assert!(strs.contains(&"show"));
    assert!(strs.contains(&"run"));
}

#[test]
fn schema_validate_returns_json_schema() {
    let output = run(["schema", "validate"].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert!(
        body.get("type").is_some() || body.get("$schema").is_some(),
        "expected JSON Schema document, got: {body}"
    );
}

#[test]
fn schema_run_returns_json_schema() {
    let output = run(["schema", "run"].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert!(
        body.get("type").is_some() || body.get("$schema").is_some() || body.get("anyOf").is_some(),
        "expected JSON Schema document, got: {body}"
    );
}

#[test]
fn schema_unknown_command_fails() {
    let output = run(["schema", "nonexistent"].as_slice(), None);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown command"));
}

// ---------------------------------------------------------------------------
// validate --json edge cases
// ---------------------------------------------------------------------------

#[test]
fn validate_json_reports_error_for_unparseable_yaml() {
    let temp = TempDir::new("arazzo-validate-bad-yaml");
    let mut bad = temp.path().to_path_buf();
    bad.push("broken.yaml");
    write_file(&bad, "not: [valid yaml {{{{");

    let bad_str = bad.to_string_lossy().to_string();
    let output = run(["--json", "validate", &bad_str].as_slice(), None);
    // validate exits non-zero and reports valid: false in JSON mode
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_eq!(body.get("valid"), Some(&Value::Bool(false)));
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
        .clone();
    assert!(!errors.is_empty());
    let first = errors[0].as_object().unwrap_or_else(|| {
        panic!(
            "expected structured validate error object, got: {}",
            errors[0]
        )
    });
    assert_eq!(
        first.get("source"),
        Some(&Value::String("parseYaml".to_string()))
    );
    assert!(first.get("kind").is_none() || first.get("kind") == Some(&Value::Null));
    assert!(first.get("message").and_then(Value::as_str).is_some());
}

// ---------------------------------------------------------------------------
// show --json input detail tests
// ---------------------------------------------------------------------------

#[test]
fn show_json_includes_input_details() {
    let temp = TempDir::new("arazzo-show-inputs");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("with-inputs.yaml");
    let spec = r#"
arazzo: 1.0.0
info:
  title: Input Detail Test
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: with-inputs
    inputs:
      type: object
      properties:
        name:
          type: string
        count:
          type: integer
      required:
        - name
    steps:
      - stepId: step-one
        operationId: fixtureGetItems
        successCriteria:
          - condition: $statusCode == 200
    outputs:
      result: $steps.step-one.outputs.val
"#;
    write_file(&spec_path, spec);

    let dir_str = temp.path().to_string_lossy().to_string();
    let output = run(
        ["--json", "show", "with-inputs", "--dir", &dir_str].as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);

    assert_eq!(
        body.get("id"),
        Some(&Value::String("with-inputs".to_string()))
    );

    let inputs = match body.get("inputs") {
        Some(v) => v,
        None => panic!("expected inputs key in show output: {body}"),
    };
    let name_input = match inputs.get("name") {
        Some(v) => v,
        None => panic!("expected 'name' in inputs: {inputs}"),
    };
    assert_eq!(name_input.get("required"), Some(&Value::Bool(true)));
    assert_eq!(
        name_input.get("type"),
        Some(&Value::String("string".to_string()))
    );

    let count_input = match inputs.get("count") {
        Some(v) => v,
        None => panic!("expected 'count' in inputs: {inputs}"),
    };
    assert_eq!(count_input.get("required"), Some(&Value::Bool(false)));

    let outputs = match body.get("outputs").and_then(Value::as_array) {
        Some(v) => v,
        None => panic!("expected outputs array in show output: {body}"),
    };
    assert!(outputs.contains(&Value::String("result".to_string())));
}

// ---------------------------------------------------------------------------
// list --json output shape tests
// ---------------------------------------------------------------------------

#[test]
fn list_json_workflow_entry_has_expected_fields() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["--json", "list", &spec_str].as_slice(), None);
    assert!(output.status.success());

    let body = stdout_json(&output);
    let rows = match body.as_array() {
        Some(v) => v,
        None => panic!("expected list output array, got: {body}"),
    };
    assert!(!rows.is_empty());

    let first = &rows[0];
    assert!(first.get("id").is_some(), "workflow entry should have 'id'");
    assert!(
        first.get("summary").is_some() || first.get("summary").is_none(),
        "summary may be present or absent"
    );
    assert!(
        first.get("inputs").is_some(),
        "workflow entry should have 'inputs' array"
    );
    assert!(
        first.get("outputs").is_some(),
        "workflow entry should have 'outputs' array"
    );
}

// ---------------------------------------------------------------------------
// catalog --json output shape tests
// ---------------------------------------------------------------------------

#[test]
fn catalog_json_entries_have_expected_fields() {
    let temp = TempDir::new("arazzo-catalog-fields");
    let source = fixture_spec();
    let mut dest = temp.path().to_path_buf();
    dest.push("spec.yaml");
    if let Err(err) = fs::copy(&source, &dest) {
        panic!("copying fixture: {err}");
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let output = run(["--json", "catalog", &dir_str].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    let rows = match body.as_array() {
        Some(v) => v,
        None => panic!("expected catalog array, got: {body}"),
    };
    assert_eq!(rows.len(), 1);

    let entry = &rows[0];
    assert!(
        entry.get("file").is_some(),
        "catalog entry should have 'file'"
    );
    assert!(
        entry.get("title").is_some(),
        "catalog entry should have 'title'"
    );
    assert!(
        entry.get("version").is_some(),
        "catalog entry should have 'version'"
    );
    assert!(
        entry.get("sources").and_then(Value::as_array).is_some(),
        "catalog entry should have 'sources' array"
    );
    assert!(
        entry.get("workflows").and_then(Value::as_array).is_some(),
        "catalog entry should have 'workflows' array"
    );
}

// ---------------------------------------------------------------------------
// steps --json tests
// ---------------------------------------------------------------------------

#[test]
fn steps_json_returns_step_array_with_expected_fields() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "steps", &spec_str, "get-origin"].as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    let steps = match body.as_array() {
        Some(v) => v,
        None => panic!("expected steps array, got: {body}"),
    };
    assert_eq!(steps.len(), 1);

    let step = &steps[0];
    assert_eq!(
        step.get("stepId"),
        Some(&Value::String("fetch-ip".to_string()))
    );
    assert!(
        step.get("method").is_none(),
        "static presentation cannot guess a method"
    );
    assert_eq!(
        step.get("url"),
        Some(&Value::String(
            "{$sourceDescriptions.httpbin.url}#/paths/~1get/get".to_string()
        ))
    );
    assert_eq!(step.get("position"), Some(&Value::Number(0.into())));
    for field in [
        "channelPath",
        "action",
        "timeout",
        "correlationId",
        "dependsOn",
    ] {
        assert!(
            step.get(field).is_none(),
            "existing HTTP step output should omit optional async field {field}"
        );
    }
}

#[test]
fn steps_and_show_json_expose_async_metadata_without_http_defaults() {
    let temp = TempDir::new("arazzo-async-step-output");
    let spec_path = temp.path().join("async-step.arazzo.yaml");
    write_file(&spec_path, asyncapi_channel_spec());
    let spec_path_str = spec_path.to_string_lossy().to_string();

    let steps_output = run(
        ["--json", "steps", &spec_path_str, "inspect-async"].as_slice(),
        None,
    );
    assert!(steps_output.status.success());
    let steps = stdout_json(&steps_output);
    let channel = &steps
        .as_array()
        .unwrap_or_else(|| panic!("steps output should be an array: {steps}"))[1];
    assert_eq!(
        channel.get("channelPath").and_then(Value::as_str),
        Some("{$sourceDescriptions.events.url}#/channels/events")
    );
    assert_eq!(
        channel.get("action").and_then(Value::as_str),
        Some("receive")
    );
    assert_eq!(channel.get("timeout").and_then(Value::as_u64), Some(5000));
    assert_eq!(
        channel.get("correlationId").and_then(Value::as_str),
        Some("$inputs.eventId")
    );
    assert_eq!(
        channel.get("dependsOn"),
        Some(&serde_json::json!(["prepare"]))
    );
    assert!(channel.get("method").is_none());
    assert!(channel.get("url").is_none());

    let show_output = run(
        [
            "--json",
            "show",
            "inspect-async",
            "--dir",
            &temp.path().to_string_lossy(),
        ]
        .as_slice(),
        None,
    );
    assert!(show_output.status.success());
    let show = stdout_json(&show_output);
    let show_channel = show
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.get(1))
        .unwrap_or_else(|| panic!("show output should include channel summary: {show}"));
    assert_eq!(show_channel.get("channelPath"), channel.get("channelPath"));
    assert_eq!(show_channel.get("action"), channel.get("action"));
    assert_eq!(show_channel.get("timeout"), channel.get("timeout"));
    assert_eq!(
        show_channel.get("correlationId"),
        channel.get("correlationId")
    );
    assert_eq!(show_channel.get("dependsOn"), channel.get("dependsOn"));
}

#[test]
fn run_json_channel_normal_and_dry_run_share_fail_closed_error() {
    let temp = TempDir::new("arazzo-async-step-run");
    let spec_path = temp.path().join("async-step.arazzo.yaml");
    write_file(&spec_path, asyncapi_channel_spec());
    let spec_path_str = spec_path.to_string_lossy().to_string();

    let normal = run(
        ["--json", "run", &spec_path_str, "run-async"].as_slice(),
        None,
    );
    let dry_run = run(
        ["--json", "run", &spec_path_str, "run-async", "--dry-run"].as_slice(),
        None,
    );
    assert!(!normal.status.success());
    assert!(!dry_run.status.success());

    let normal_body = stdout_json(&normal);
    let dry_run_body = stdout_json(&dry_run);
    for body in [&normal_body, &dry_run_body] {
        assert_run_json_kind(body, "error");
        assert_eq!(
            body.get("code").and_then(Value::as_str),
            Some("RUNTIME_UNSUPPORTED_ASYNCAPI_TRANSPORT")
        );
    }
    assert_eq!(normal_body.get("error"), dry_run_body.get("error"));
}

#[test]
fn steps_json_chained_workflow_returns_multiple_steps() {
    let mut spec = repo_root();
    spec.push("examples/httpbin-chained-posts.arazzo.yaml");
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "steps", &spec_str, "post-chain"].as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    let steps = match body.as_array() {
        Some(v) => v,
        None => panic!("expected steps array, got: {body}"),
    };
    assert_eq!(steps.len(), 3);

    let ids: Vec<&str> = steps
        .iter()
        .filter_map(|s| s.get("stepId").and_then(Value::as_str))
        .collect();
    assert_eq!(ids, vec!["post-initial", "post-enriched", "post-final"]);

    // The authored operation pointer remains visible; static presentation
    // cannot derive a method from the request body or pointer text.
    for step in steps {
        assert!(step.get("method").is_none(), "{step}");
        assert_eq!(
            step.get("url").and_then(Value::as_str),
            Some("{$sourceDescriptions.httpbin.url}#/paths/~1post/post")
        );
    }

    // Positions should be sequential
    let positions: Vec<u64> = steps
        .iter()
        .filter_map(|s| s.get("position").and_then(Value::as_u64))
        .collect();
    assert_eq!(positions, vec![0, 1, 2]);
}

#[test]
fn steps_json_missing_workflow_fails() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "steps", &spec_str, "nonexistent"].as_slice(),
        None,
    );
    assert!(!output.status.success());
}

#[test]
fn steps_human_output_includes_header() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(["steps", &spec_str, "get-origin"].as_slice(), None);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("get-origin"), "should mention workflow ID");
    assert!(stdout.contains("fetch-ip"), "should mention step ID");
}

#[test]
fn steps_schema_is_available() {
    let output = run(["schema", "steps"].as_slice(), None);
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert_eq!(
        body.get("title"),
        Some(&Value::String("StepsOutput".to_string()))
    );

    let schema = body.to_string();
    for field in [
        "channelPath",
        "action",
        "timeout",
        "correlationId",
        "dependsOn",
    ] {
        assert!(
            schema.contains(field),
            "steps schema should expose additive field {field}: {body}"
        );
    }

    let show_output = run(["schema", "show"].as_slice(), None);
    assert!(show_output.status.success());
    let show_schema = stdout_json(&show_output).to_string();
    for field in [
        "channelPath",
        "action",
        "timeout",
        "correlationId",
        "dependsOn",
    ] {
        assert!(
            show_schema.contains(field),
            "show schema should expose additive step field {field}: {show_schema}"
        );
    }
}

// ---------------------------------------------------------------------------
// show --json step detail tests
// ---------------------------------------------------------------------------

#[test]
fn show_json_includes_step_details() {
    let temp = TempDir::new("arazzo-show-steps");
    let source = fixture_spec();
    let mut dest = temp.path().to_path_buf();
    dest.push("spec.yaml");
    if let Err(err) = fs::copy(&source, &dest) {
        panic!("copying fixture: {err}");
    }

    let dir_str = temp.path().to_string_lossy().to_string();
    let output = run(
        ["--json", "show", "get-origin", "--dir", &dir_str].as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);

    // step_count should match steps array length
    let step_count = body.get("step_count").and_then(Value::as_u64).unwrap_or(0);
    let steps = match body.get("steps").and_then(Value::as_array) {
        Some(s) => s,
        None => panic!("show should include steps array"),
    };
    assert_eq!(step_count as usize, steps.len());

    // Verify step content
    let step = &steps[0];
    assert_eq!(
        step.get("stepId"),
        Some(&Value::String("fetch-ip".to_string()))
    );
    assert!(
        step.get("method").is_none(),
        "static presentation cannot guess a method"
    );
    assert_eq!(
        step.get("url"),
        Some(&Value::String(
            "{$sourceDescriptions.httpbin.url}#/paths/~1get/get".to_string()
        ))
    );
}

// ---------------------------------------------------------------------------
// run --step tests
// ---------------------------------------------------------------------------

#[test]
fn run_step_json_single_step_no_deps() {
    let server = start_mock_httpbin();
    let temp = TempDir::new("arazzo-run-step-single");
    let spec = hermetic_example_spec("httpbin-get.arazzo.yaml", &server.base_url, temp.path());
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            "--step",
            "fetch-ip",
            &spec_str,
            "get-origin",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "success");
    let outputs = match body.get("outputs") {
        Some(o) => o,
        None => panic!("should have outputs field"),
    };
    assert_eq!(
        outputs.get("origin"),
        Some(&Value::String("127.0.0.1".to_string())),
        "origin output should come from the mock server"
    );
    assert_eq!(
        outputs.get("url"),
        Some(&Value::String(format!("{}/get", server.base_url))),
        "url output should come from the mock server"
    );
}

#[test]
fn run_step_json_with_dependency_resolution() {
    let server = start_mock_httpbin();
    let temp = TempDir::new("arazzo-run-step-deps");
    let spec = hermetic_example_spec(
        "httpbin-chained-posts.arazzo.yaml",
        &server.base_url,
        temp.path(),
    );
    let spec_str = spec.to_string_lossy().to_string();

    // post-enriched depends on post-initial — should auto-resolve
    let output = run(
        [
            "--json",
            "run",
            "--step",
            "post-enriched",
            &spec_str,
            "post-chain",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "success");
    let outputs = match body.get("outputs") {
        Some(o) => o,
        None => panic!("should have outputs field"),
    };
    assert_eq!(
        outputs.get("enriched_action"),
        Some(&Value::String("enrich".to_string())),
        "enriched_action should echo the payload posted by post-enriched"
    );
}

#[test]
fn run_json_keeps_nested_map_order_and_sorts_top_level_outputs() {
    let server = start_mock_httpbin();
    let temp = TempDir::new("arazzo-run-map-order");
    write_file(
        &temp.path().join("httpbin.openapi.yaml"),
        &fs::read_to_string(repo_root().join("examples/descriptions/httpbin.openapi.yaml"))
            .unwrap_or_else(|err| panic!("reading httpbin description: {err}"))
            .replace("https://httpbin.org", &server.base_url),
    );
    let spec = temp.path().join("order.arazzo.yaml");
    write_file(
        &spec,
        r#"arazzo: 1.1.0
info: {title: map order, version: "1"}
sourceDescriptions:
  - {name: httpbin, url: ./httpbin.openapi.yaml, type: openapi}
workflows:
  - workflowId: order
    steps:
      - stepId: post
        operationPath: '{$sourceDescriptions.httpbin.url}#/paths/~1post/post'
        requestBody:
          contentType: application/json
          payload:
            zeta: 1
            alpha: {yy: 1, bb: 2}
        outputs:
          zz_echo: $response.body#/json
          aa_echo: $response.body#/json
    outputs:
      zz_out: $steps.post.outputs.zz_echo
      aa_out: $steps.post.outputs.aa_echo
"#,
    );
    let output = run(&["--json", "run", &spec.to_string_lossy(), "order"], None);
    assert!(output.status.success(), "{}", combined_text(&output));
    let text = stdout_text(&output);
    let position = |needle: &str, from: usize| match text[from..].find(needle) {
        Some(offset) => from + offset,
        None => panic!("{needle} missing from {text}"),
    };
    let aa = position("\"aa_out\"", 0);
    let zz = position("\"zz_out\"", aa);
    assert!(aa < zz, "top-level outputs stay sorted: {text}");
    for start in [aa, zz] {
        let zeta = position("\"zeta\"", start);
        let alpha = position("\"alpha\"", zeta);
        let yy = position("\"yy\"", alpha);
        position("\"bb\"", yy);
    }
}

#[test]
fn run_step_no_deps_succeeds_for_standalone_step() {
    let server = start_mock_httpbin();
    let temp = TempDir::new("arazzo-run-step-standalone");
    let spec = hermetic_example_spec("httpbin-get.arazzo.yaml", &server.base_url, temp.path());
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            "--step",
            "fetch-ip",
            "--no-deps",
            &spec_str,
            "get-origin",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "success");
}

#[test]
fn run_step_no_deps_fails_when_deps_exist() {
    let mut spec = repo_root();
    spec.push("examples/httpbin-chained-posts.arazzo.yaml");
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            "--step",
            "post-enriched",
            "--no-deps",
            &spec_str,
            "post-chain",
        ]
        .as_slice(),
        None,
    );
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    let code = body.get("code").and_then(Value::as_str).unwrap_or_default();
    assert_eq!(code, "STEP_MISSING_DEPENDENCY");
    let error = body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        error.contains("post-initial"),
        "error should mention the missing dep: {error}"
    );
}

#[test]
fn run_step_dry_run_returns_request() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            "--step",
            "fetch-ip",
            "--dry-run",
            &spec_str,
            "get-origin",
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "dryRun");
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].get("stepId"),
        Some(&Value::String("fetch-ip".to_string()))
    );
}

#[test]
fn run_dry_run_jsonpath_gjson_replacement_warns_and_preserves_body() {
    let temp = TempDir::new("arazzo-jsonpath-gjson-replacement");
    let spec_path = temp.path().join("gjson-replacement.arazzo.yaml");
    write_file(
        &spec_path,
        r#"arazzo: 1.1.0
info:
  title: GJSON replacement regression
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: update
        operationId: fixturePostItems
        requestBody:
          contentType: application/json
          payload:
            items:
              - sku: A
                q: 1
              - sku: A
                q: 2
          replacements:
            - target: '$.items.#(sku=="A").q'
              targetSelectorType: jsonpath
              value: 99
"#,
    );

    let spec = spec_path.to_string_lossy().to_string();
    let output = run(["--json", "run", &spec, "wf", "--dry-run"].as_slice(), None);
    assert!(
        output.status.success(),
        "dry-run should succeed with a replacement warning; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "expected one request: {body}");
    assert_eq!(
        requests[0].get("body"),
        Some(&json!({
            "items": [
                {"sku": "A", "q": 1},
                {"sku": "A", "q": 2}
            ]
        }))
    );

    let warnings = requests[0]
        .get("warnings")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected one request warning: {body}"));
    assert_eq!(
        warnings.len(),
        1,
        "request warnings should be singular: {body}"
    );
    let warning = warnings[0]
        .as_str()
        .unwrap_or_else(|| panic!("expected string warning: {body}"));
    // The GJSON form is not RFC 9535 syntax, so the shared query owner
    // rejects it at parse time and the body is left untouched.
    assert!(
        warning.contains("invalid JSONPath syntax"),
        "warning should report the RFC 9535 syntax rejection: {warning}"
    );
}

#[test]
fn run_dry_run_accepts_and_resolves_explicit_null_and_empty_values() {
    let temp = TempDir::new("arazzo-required-any-values");
    let spec_path = temp.path().join("required-any-values.arazzo.yaml");
    write_file(
        &spec_path,
        r#"arazzo: "1.1.0"
info: {title: Required Any Values, version: "1.0.0"}
sourceDescriptions:
  - {name: api, url: ./fixture.openapi.json, type: openapi}
workflows:
  - workflowId: wf
    steps:
      - stepId: request
        operationId: fixturePostItems
        parameters:
          - {name: X-Null, in: header, value: null}
          - {name: X-Empty, in: header, value: ""}
        requestBody:
          contentType: application/json
          payload: {nullValue: old, emptyValue: old}
          replacements:
            - {target: /nullValue, value: null}
            - {target: /emptyValue, value: ""}
"#,
    );

    let spec = spec_path.to_string_lossy().to_string();
    let output = run(["--json", "run", &spec, "wf", "--dry-run"].as_slice(), None);
    assert!(
        output.status.success(),
        "explicit Any values must validate and dry-run: {}",
        combined_text(&output)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "body={body}");
    let headers = requests[0]
        .get("headers")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("dry-run request must include headers: {body}"));
    assert_eq!(headers.get("X-Null"), Some(&Value::String(String::new())));
    assert_eq!(headers.get("X-Empty"), Some(&Value::String(String::new())));
    assert_eq!(
        requests[0].get("body"),
        Some(&json!({"nullValue": null, "emptyValue": ""}))
    );
}

#[test]
fn validate_reports_missing_parameter_and_replacement_value_paths() {
    let temp = TempDir::new("arazzo-missing-required-any-values");
    let spec_path = temp.path().join("missing-required-any-values.arazzo.json");
    write_file(
        &spec_path,
        r#"{
  "arazzo": "1.1.0",
  "info": {"title": "Missing required Any values", "version": "1.0.0"},
  "sourceDescriptions": [{"name": "api", "url": "./fixture.openapi.json", "type": "openapi"}],
  "workflows": [{
    "workflowId": "wf",
    "steps": [{
      "stepId": "request",
      "operationId": "fixturePostItems",
      "parameters": [{"name": "X-Required", "in": "header"}],
      "requestBody": {
        "contentType": "application/json",
        "payload": {},
        "replacements": [{"target": "/value"}]
      }
    }]
  }]
}"#,
    );

    let spec = spec_path.to_string_lossy().to_string();
    let output = run(["--json", "validate", &spec].as_slice(), None);
    assert!(
        !output.status.success(),
        "omitted required values must fail validation"
    );
    let body = stdout_json(&output);
    let errors = validate_issue_messages(&body, "errors");
    assert_eq!(errors.len(), 2, "body={body}");
    assert!(
        errors
            .iter()
            .any(|error| error.contains("workflow \"wf\" > step \"request\".parameters[0].value")),
        "body={body}"
    );
    assert!(
        errors.iter().any(|error| error
            .contains("workflow \"wf\" > step \"request\".requestBody.replacements[0].value")),
        "body={body}"
    );
}

#[test]
fn run_step_missing_step_id_fails() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        [
            "--json",
            "run",
            "--step",
            "nonexistent",
            &spec_str,
            "get-origin",
        ]
        .as_slice(),
        None,
    );
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
}

#[test]
fn run_no_deps_without_step_fails() {
    // --no-deps requires --step
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(
        ["--json", "run", "--no-deps", &spec_str, "get-origin"].as_slice(),
        None,
    );
    assert!(
        !output.status.success(),
        "--no-deps without --step should be rejected by clap"
    );
}

// ---------------------------------------------------------------------------
// Security redaction tests
// ---------------------------------------------------------------------------

#[test]
fn run_dry_run_json_redacts_sensitive_request_parts() {
    let temp = TempDir::new("arazzo-dry-run-json-redact");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("spec.yaml");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Dry-Run JSON Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationId: fixturePostItems
        parameters:
          - name: Authorization
            in: header
            value: "Bearer top-secret-jwt"
          - name: X-API-Key
            in: header
            value: "sk-1234567890"
          - name: Accept
            in: header
            value: "application/json"
          - name: token
            in: query
            value: "query-secret-123"
          - name: page
            in: query
            value: "1"
        requestBody:
          contentType: application/json
          payload:
            clientSecret: body-secret-123
            safeName: alice
            nested:
              dbPassword: hunter2
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "wf", "--dry-run"].as_slice(),
        None,
    );
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        !stdout.contains("top-secret-jwt")
            && !stdout.contains("sk-1234567890")
            && !stdout.contains("query-secret-123")
            && !stdout.contains("body-secret-123")
            && !stdout.contains("hunter2"),
        "dry-run JSON stdout should not contain raw secrets, got: {stdout}"
    );

    let body = stdout_json(&output);
    let reqs = run_json_requests(&body);
    assert!(!reqs.is_empty());

    let headers = reqs[0]
        .get("headers")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("expected headers object in dry-run JSON"));

    // Authorization and X-API-Key should be redacted
    let auth = headers
        .get("Authorization")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        auth, "[REDACTED]",
        "Authorization header should be redacted in --json --dry-run output"
    );

    let api_key = headers
        .get("X-API-Key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        api_key, "[REDACTED]",
        "X-API-Key header should be redacted in --json --dry-run output"
    );

    // Non-sensitive header should survive
    let accept = headers
        .get("Accept")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert_eq!(
        accept, "application/json",
        "Accept header should not be redacted"
    );

    let url = reqs[0]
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

    let req_body = reqs[0]
        .get("body")
        .unwrap_or_else(|| panic!("expected body in dry-run JSON"));
    assert_eq!(
        req_body.pointer("/clientSecret"),
        Some(&Value::String("[REDACTED]".to_string())),
        "clientSecret body field should be redacted"
    );
    assert_eq!(
        req_body.pointer("/nested/dbPassword"),
        Some(&Value::String("[REDACTED]".to_string())),
        "dbPassword body field should be redacted"
    );
    assert_eq!(
        req_body.pointer("/safeName"),
        Some(&Value::String("alice".to_string())),
        "safeName body field should survive"
    );
}

#[test]
fn run_dry_run_human_redacts_sensitive_request_parts() {
    let temp = TempDir::new("arazzo-dry-run-human-redact");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("spec.yaml");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Dry-Run Human Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: step-one
        operationId: fixturePostItems
        parameters:
          - name: Authorization
            in: header
            value: "Bearer top-secret-jwt"
          - name: Accept
            in: header
            value: "application/json"
          - name: token
            in: query
            value: "query-secret-123"
          - name: page
            in: query
            value: "1"
        requestBody:
          contentType: application/json
          payload:
            clientSecret: body-secret-123
            safeName: alice
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(["run", &spec_str, "wf", "--dry-run"].as_slice(), None);
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(
        !stdout.contains("top-secret-jwt")
            && !stdout.contains("query-secret-123")
            && !stdout.contains("body-secret-123"),
        "dry-run human stdout should not contain raw secrets, got: {stdout}"
    );
    assert!(
        stdout.contains("[REDACTED]"),
        "dry-run human stdout should show redaction marker, got: {stdout}"
    );
    assert!(
        stdout.contains("application/json")
            && stdout.contains("page=1")
            && stdout.contains("alice"),
        "dry-run human stdout should preserve non-sensitive values, got: {stdout}"
    );
}

#[test]
fn run_trace_redacts_compound_key_names() {
    let temp = TempDir::new("arazzo-trace-redact-compound");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("spec.yaml");
    let mut trace_path = temp.path().to_path_buf();
    trace_path.push("trace.json");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Compound Key Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    inputs:
      type: object
      properties:
        bearerToken:
          type: string
        dbPassword:
          type: string
        safeName:
          type: string
    steps:
      - stepId: step-one
        operationId: fixturePostItems
        requestBody:
          contentType: application/json
          payload:
            bearerToken: $inputs.bearerToken
            dbPassword: $inputs.dbPassword
            safeName: $inputs.safeName
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let trace_str = trace_path.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--input",
            "bearerToken=jwt-secret-abc",
            "--input",
            "dbPassword=hunter2",
            "--input",
            "safeName=alice",
            "--trace",
            &trace_str,
        ]
        .as_slice(),
        None,
    );
    assert!(output.status.success());

    let trace = read_json_file(&trace_path);

    // Compound key names should be redacted via stem matching
    assert_eq!(
        trace.pointer("/inputs/bearerToken"),
        Some(&Value::String("[REDACTED]".to_string())),
        "bearerToken input should be redacted (contains 'token' stem)"
    );
    assert_eq!(
        trace.pointer("/inputs/dbPassword"),
        Some(&Value::String("[REDACTED]".to_string())),
        "dbPassword input should be redacted (contains 'password' stem)"
    );
    // Non-sensitive input should survive
    assert_eq!(
        trace.pointer("/inputs/safeName"),
        Some(&Value::String("alice".to_string())),
        "safeName should not be redacted"
    );

    // Request body should also have compound keys redacted
    assert_eq!(
        trace.pointer("/steps/0/request/body/bearerToken"),
        Some(&Value::String("[REDACTED]".to_string())),
        "bearerToken in request body should be redacted"
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/dbPassword"),
        Some(&Value::String("[REDACTED]".to_string())),
        "dbPassword in request body should be redacted"
    );
    assert_eq!(
        trace.pointer("/steps/0/request/body/safeName"),
        Some(&Value::String("alice".to_string())),
        "safeName in request body should survive"
    );
}

#[test]
fn run_verbose_redacts_sensitive_inputs() {
    let temp = TempDir::new("arazzo-verbose-redact");
    let mut spec_path = temp.path().to_path_buf();
    spec_path.push("spec.yaml");

    let spec = r#"
arazzo: 1.0.0
info:
  title: Verbose Redaction
  version: 1.0.0
sourceDescriptions:
  - name: sample
    url: ./fixture.openapi.json
    type: openapi
workflows:
  - workflowId: wf
    inputs:
      type: object
      properties:
        apiSecret:
          type: string
        userName:
          type: string
    steps:
      - stepId: step-one
        operationId: fixtureGetItems
        successCriteria:
          - condition: $statusCode == 200
"#;
    write_file(&spec_path, spec);

    let spec_str = spec_path.to_string_lossy().to_string();
    let output = run(
        [
            "--verbose",
            "run",
            &spec_str,
            "wf",
            "--dry-run",
            "--input",
            "apiSecret=super-secret-key",
            "--input",
            "userName=alice",
        ]
        .as_slice(),
        None,
    );
    // Dry-run may succeed or fail — we only care about stderr content
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    // Verbose output should NOT contain the secret value
    assert!(
        !stderr.contains("super-secret-key"),
        "verbose stderr should not contain secret value, got: {stderr}"
    );
    // Verbose output SHOULD contain the redaction marker
    assert!(
        stderr.contains("[REDACTED]"),
        "verbose stderr should show [REDACTED] for sensitive inputs, got: {stderr}"
    );
    // Non-sensitive value should appear
    assert!(
        stderr.contains("alice"),
        "verbose stderr should show non-sensitive input value, got: {stderr}"
    );
}

// ── sourceDescriptions document loading (relative urls) ─────────────

#[test]
fn run_dry_run_relative_source_resolves_without_openapi_flag() {
    let spec = repo_root().join("testdata/petstore-relative.arazzo.yaml");
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "list-pets", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "expected success, got: {}",
        combined_text(&output)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "expected one dry-run request: {body}");
    assert_eq!(
        requests[0].get("method").and_then(Value::as_str),
        Some("GET")
    );
    // The request base derives from the loaded document's servers[0].url —
    // no --openapi flag involved.
    assert_eq!(
        requests[0].get("url").and_then(Value::as_str),
        Some("https://petstore.example.com/v1/pets")
    );
}

#[test]
fn run_dry_run_httpbin_example_url_unchanged() {
    let spec = fixture_spec();
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "get-origin", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "expected success, got: {}",
        combined_text(&output)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "expected one dry-run request: {body}");
    // Legacy absolute-url source: byte-identical to pre-change behavior —
    // the literal source url joined with the operation path.
    assert_eq!(
        requests[0].get("url").and_then(Value::as_str),
        Some("https://httpbin.org/get")
    );
}

#[test]
fn run_dry_run_unclaimed_openapi_flag_cannot_override_bound_source() {
    let spec = repo_root().join("testdata/petstore-relative.arazzo.yaml");
    let spec_str = spec.to_string_lossy().to_string();
    let override_spec = repo_root().join("testdata/petstore-override.openapi.yaml");
    let override_str = override_spec.to_string_lossy().to_string();
    let output = run(
        [
            "--json",
            "run",
            &spec_str,
            "list-pets",
            "--dry-run",
            "--openapi",
            &override_str,
        ]
        .as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "expected success, got: {}",
        combined_text(&output)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "expected one dry-run request: {body}");
    // Supplied bytes must bind to a declared source identity. This unrelated
    // document cannot replace the operation or its server in the bound source.
    assert_eq!(
        requests[0].get("url").and_then(Value::as_str),
        Some("https://petstore.example.com/v1/pets")
    );
    assert_eq!(
        requests[0].get("method").and_then(Value::as_str),
        Some("GET")
    );
    assert!(
        run_json_warnings(&body).is_empty(),
        "unclaimed definitions do not collide: {body}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("OpenAPI spec #1"),
        "unclaimed definition must not be indexed: {stderr}"
    );
}

#[test]
fn run_dry_run_openapi_32_relative_source_resolves_operation() {
    // Regression for GitHub issue #3's failing command shape:
    // `arazzo run <arazzo.yaml> <workflow>` where the operationId lives in a
    // relative OpenAPI 3.2 source document and no --openapi flag is passed.
    let spec = repo_root().join("testdata/bank-32.arazzo.yaml");
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        ["--json", "run", &spec_str, "get-all-banks", "--dry-run"].as_slice(),
        None,
    );
    assert!(
        output.status.success(),
        "expected success, got: {}",
        combined_text(&output)
    );

    let body = stdout_json(&output);
    let requests = run_json_requests(&body);
    assert_eq!(requests.len(), 1, "expected one dry-run request: {body}");
    assert_eq!(
        requests[0].get("method").and_then(Value::as_str),
        Some("GET")
    );
    assert_eq!(
        requests[0].get("url").and_then(Value::as_str),
        Some("https://localhost:5201/v1/banks")
    );
}

#[test]
fn run_reusable_action_reference_goto_executes_s1_then_s3_not_s2() {
    let temp = TempDir::new("arazzo-reusable-action-goto");
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let observed_paths = Arc::clone(&seen_paths);
    let server = start_route_server(move |path| {
        observed_paths
            .lock()
            .unwrap_or_else(|_| panic!("path observer lock"))
            .push(path.to_string());
        (200, Vec::new(), r#"{"ok":true}"#.to_string())
    });
    let spec = temp.path().join("reusable-goto.arazzo.yaml");
    let yaml = format!(
        r#"arazzo: "1.1.0"
info:
  title: Reusable Action Goto
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: {base_url}
    type: openapi
components:
  successActions:
    gotoS3:
      name: gotoS3
      type: goto
      stepId: s3
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetS1
        successCriteria:
          - condition: $statusCode == 200
        onSuccess:
          - reference: $components.successActions.gotoS3
      - stepId: s2
        operationId: fixtureGetS2
      - stepId: s3
        operationId: fixtureGetS3
"#,
        base_url = common::fixture_url(&server.base_url)
    );
    if let Err(err) = fs::write(&spec, yaml) {
        panic!("write reusable goto spec: {err}");
    }

    let spec_path = spec.to_string_lossy().to_string();
    let output = run(["run", &spec_path, "wf"].as_slice(), None);
    assert!(
        output.status.success(),
        "reference-form goto run failed: {}",
        combined_text(&output)
    );
    let paths = seen_paths
        .lock()
        .unwrap_or_else(|_| panic!("path observer lock"))
        .clone();
    assert_eq!(paths, vec!["/s1", "/s3"], "reference goto must skip s2");
}

// ── Transport trust: --insecure-host, redirect policy, warnings (ac-fd376) ──
//
// Hermetic: local tiny_http / rustls listeners on 127.0.0.1 only; the
// one intentionally unreachable host uses TEST-NET-1 (RFC 5737) with a
// sub-second HTTP timeout.

fn run_env(
    args: &[&str],
    current_dir: Option<&Path>,
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut cmd = Command::new(cli_bin());
    cmd.args(args);
    if let Some(dir) = current_dir {
        cmd.current_dir(dir);
    }
    for (key, value) in envs {
        cmd.env(key, value);
    }
    match cmd.output() {
        Ok(output) => output,
        Err(err) => panic!("running command {args:?}: {err}"),
    }
}

fn stderr_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn transport_spec(dir: &Path, name: &str, base_url: &str, extra_step: &str) -> PathBuf {
    let base_url = common::fixture_url(base_url);
    let spec = format!(
        r#"
arazzo: 1.0.0
info:
  title: Transport
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: {base_url}
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: $sourceDescriptions.api.fixtureGetOk
        successCriteria:
          - condition: $statusCode == 200
{extra_step}
"#
    );
    let path = dir.join(name);
    if let Err(err) = fs::write(&path, spec) {
        panic!("writing transport spec: {err}");
    }
    path
}

struct RouteServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for RouteServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Plain-http test server: the handler maps a path to (status, headers,
/// body).
fn start_route_server<F>(handler: F) -> RouteServer
where
    F: Fn(&str) -> (u16, Vec<(String, String)>, String) + Send + Sync + 'static,
{
    let server = match tiny_http::Server::http("127.0.0.1:0") {
        Ok(server) => server,
        Err(err) => panic!("binding route server: {err}"),
    };
    let base_url = format!("http://{}", server.server_addr());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            match server.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(request)) => {
                    let path = request.url().to_string();
                    let (status, headers, body) = handler(&path);
                    let mut response = tiny_http::Response::from_string(body)
                        .with_status_code(tiny_http::StatusCode(status));
                    for (name, value) in headers {
                        if let Ok(header) =
                            tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes())
                        {
                            response = response.with_header(header);
                        }
                    }
                    let _ = request.respond(response);
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
    });

    RouteServer {
        base_url,
        stop,
        handle: Some(handle),
    }
}

fn json_ok_route(path: &str) -> (u16, Vec<(String, String)>, String) {
    if path == "/ok" {
        (
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            r#"{"ok":true}"#.to_string(),
        )
    } else {
        (404, Vec::new(), String::new())
    }
}

fn dependency_test_spec(base_url: &str, workflows: &str) -> String {
    let base_url = common::fixture_url(base_url);
    format!(
        r#"arazzo: 1.1.0
info:
  title: Workflow dependency test
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: {base_url}
    type: openapi
workflows:
{workflows}"#
    )
}

fn dependency_test_workflow(id: &str, path: &str, depends_on: Option<&str>) -> String {
    let dependency = depends_on
        .map(|value| format!("    dependsOn:\n      - {value}\n"))
        .unwrap_or_default();
    format!(
        "  - workflowId: {id}\n{dependency}    steps:\n      - stepId: request\n        operationId: {path}\n        successCriteria:\n          - condition: $statusCode == 200\n"
    )
}

#[test]
fn test_json_dependency_order_filter_and_fail_closed_contract() {
    let server = start_route_server(json_ok_route);
    let temp = TempDir::new("arazzo-workflow-dependencies");
    let path = temp.path().join("dependencies.arazzo.yaml");
    let workflows = format!(
        "{}{}{}",
        dependency_test_workflow("final", "fixtureGetOk", Some("middle")),
        dependency_test_workflow("root", "fixtureGetOk", None),
        dependency_test_workflow("middle", "fixtureGetOk", Some("root")),
    );
    write_file(&path, &dependency_test_spec(&server.base_url, &workflows));

    let output = run(["--json", "test", &path.to_string_lossy()].as_slice(), None);
    assert!(output.status.success(), "{}", combined_text(&output));
    let body = stdout_json(&output);
    let tests = match body.pointer("/suites/0/tests").and_then(Value::as_array) {
        Some(tests) => tests,
        None => panic!("test JSON must include suites[0].tests: {body}"),
    };
    let ids: Vec<_> = tests
        .iter()
        .filter_map(|test| test.get("workflowId").and_then(Value::as_str))
        .collect();
    assert_eq!(ids, vec!["root", "middle", "final"]);

    let filtered = run(
        [
            "--json",
            "test",
            &path.to_string_lossy(),
            "--filter",
            "final",
        ]
        .as_slice(),
        None,
    );
    assert!(!filtered.status.success());
    let filtered_body = stdout_json(&filtered);
    assert_eq!(filtered_body["summary"]["suiteErrors"], 1);
    let filtered_error = match filtered_body["suites"][0]["error"].as_str() {
        Some(error) => error,
        None => panic!("filtered dependency suite must report an error: {filtered_body}"),
    };
    assert!(filtered_error.contains("filter excludes required workflow"));

    let unknown_path = temp.path().join("unknown.arazzo.yaml");
    let unknown_workflow = dependency_test_workflow("blocked", "fixtureGetOk", Some("missing"));
    write_file(
        &unknown_path,
        &dependency_test_spec(&server.base_url, &unknown_workflow),
    );
    let unknown = run(
        ["--json", "test", &unknown_path.to_string_lossy()].as_slice(),
        None,
    );
    assert!(!unknown.status.success());
    let unknown_body = stdout_json(&unknown);
    assert_eq!(unknown_body["summary"]["suiteErrors"], 1);
    let unknown_error = match unknown_body["suites"][0]["error"].as_str() {
        Some(error) => error,
        None => panic!("unknown dependency suite must report an error: {unknown_body}"),
    };
    assert!(unknown_error.contains("unknown local workflow"));
}

#[test]
fn test_json_failure_completion_and_fail_fast_order() {
    let requests = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let requests_ref = Arc::clone(&requests);
    let server = start_route_server(move |path| {
        requests_ref
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .push(path.to_string());
        match path {
            "/fail" => (500, Vec::new(), String::new()),
            "/ok" => json_ok_route(path),
            _ => (404, Vec::new(), String::new()),
        }
    });
    let temp = TempDir::new("arazzo-workflow-failures");
    let path = temp.path().join("failures.arazzo.yaml");
    let workflows = format!(
        "{}{}",
        dependency_test_workflow("failed", "fixtureGetFail", None),
        dependency_test_workflow("after-failure", "fixtureGetOk", Some("failed")),
    );
    write_file(&path, &dependency_test_spec(&server.base_url, &workflows));

    let output = run(["--json", "test", &path.to_string_lossy()].as_slice(), None);
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_eq!(body["summary"]["totalTests"], 2);
    assert_eq!(body["summary"]["passed"], 1);
    assert_eq!(body["summary"]["failed"], 1);
    assert_eq!(body["suites"][0]["tests"][1]["workflowId"], "after-failure");
    assert_eq!(
        requests
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .as_slice(),
        ["/fail", "/ok"]
    );

    requests
        .lock()
        .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
        .clear();
    let fail_fast = run(
        ["--json", "test", &path.to_string_lossy(), "--fail-fast"].as_slice(),
        None,
    );
    assert!(!fail_fast.status.success());
    let fail_fast_body = stdout_json(&fail_fast);
    assert_eq!(fail_fast_body["summary"]["totalTests"], 1);
    assert_eq!(
        fail_fast_body["suites"][0]["tests"][0]["workflowId"],
        "failed"
    );
    assert_eq!(
        requests
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .as_slice(),
        ["/fail"]
    );
}

#[test]
fn run_json_rejects_unmet_workflow_dependency_before_http() {
    let requests = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let requests_ref = Arc::clone(&requests);
    let server = start_route_server(move |path| {
        requests_ref
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .push(path.to_string());
        json_ok_route(path)
    });
    let temp = TempDir::new("arazzo-run-workflow-dependency");
    let path = temp.path().join("run-dependency.arazzo.yaml");
    let workflows = format!(
        "{}{}",
        dependency_test_workflow("root", "fixtureGetOk", None),
        dependency_test_workflow("blocked", "fixtureGetOk", Some("root")),
    );
    write_file(&path, &dependency_test_spec(&server.base_url, &workflows));

    let output = run(
        ["--json", "run", &path.to_string_lossy(), "blocked"].as_slice(),
        None,
    );
    assert!(!output.status.success(), "unmet dependency must fail");
    let body = stdout_json(&output);
    assert_run_json_kind(&body, "error");
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("RUNTIME_WORKFLOW_DEPENDENCY_UNSATISFIED")
    );
    assert!(
        requests
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .is_empty(),
        "dependency rejection must happen before HTTP"
    );
}

#[test]
fn test_json_without_workflow_dependencies_preserves_document_order() {
    let server = start_route_server(json_ok_route);
    let temp = TempDir::new("arazzo-test-document-order");
    let path = temp.path().join("document-order.arazzo.yaml");
    let workflows = format!(
        "{}{}{}",
        dependency_test_workflow("third", "fixtureGetOk", None),
        dependency_test_workflow("first", "fixtureGetOk", None),
        dependency_test_workflow("second", "fixtureGetOk", None),
    );
    write_file(&path, &dependency_test_spec(&server.base_url, &workflows));

    let output = run(["--json", "test", &path.to_string_lossy()].as_slice(), None);
    assert!(output.status.success(), "{}", combined_text(&output));
    let body = stdout_json(&output);
    let tests = match body.pointer("/suites/0/tests").and_then(Value::as_array) {
        Some(tests) => tests,
        None => panic!("test JSON must include suites[0].tests: {body}"),
    };
    let ids: Vec<_> = tests
        .iter()
        .filter_map(|test| test.get("workflowId").and_then(Value::as_str))
        .collect();
    assert_eq!(ids, vec!["third", "first", "second"]);
}

#[test]
fn filtered_workflow_dependency_failure_makes_zero_http_requests() {
    let requests = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let requests_ref = Arc::clone(&requests);
    let server = start_route_server(move |path| {
        requests_ref
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .push(path.to_string());
        json_ok_route(path)
    });
    let temp = TempDir::new("arazzo-filtered-dependency");
    let path = temp.path().join("filtered-dependency.arazzo.yaml");
    let workflows = format!(
        "{}{}",
        dependency_test_workflow("root", "fixtureGetOk", None),
        dependency_test_workflow("blocked", "fixtureGetOk", Some("root")),
    );
    write_file(&path, &dependency_test_spec(&server.base_url, &workflows));

    let output = run(
        [
            "--json",
            "test",
            &path.to_string_lossy(),
            "--filter",
            "blocked",
        ]
        .as_slice(),
        None,
    );
    assert!(!output.status.success());
    let body = stdout_json(&output);
    assert_eq!(body["summary"]["suiteErrors"], 1);
    assert!(
        body["suites"][0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("filter excludes required workflow")),
        "filtered dependency failure must be explicit: {body}"
    );
    assert!(
        requests
            .lock()
            .unwrap_or_else(|_| panic!("request recorder lock poisoned"))
            .is_empty(),
        "filtered dependency failure must happen before HTTP"
    );
}

/// Minimal HTTPS server over rustls 0.23 with a fresh self-signed cert
/// (mirrors the arazzo-runtime test helper; tiny_http's ssl feature
/// pins audit-flagged rustls 0.20/ring 0.16, so it is avoided).
fn start_cli_tls_server<F>(handler: F) -> RouteServer
where
    F: Fn(&str) -> (u16, Vec<(String, String)>, String) + Send + Sync + 'static,
{
    use std::io::{Read, Write};

    let certified = match rcgen::generate_simple_self_signed(vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ]) {
        Ok(v) => v,
        Err(err) => panic!("generating self-signed certificate: {err}"),
    };
    let cert_der = certified.cert.der().clone();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der()),
    );
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_config = match rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|builder| {
            builder
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
        }) {
        Ok(config) => Arc::new(config),
        Err(err) => panic!("building rustls server config: {err}"),
    };

    let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(err) => panic!("binding TLS server: {err}"),
    };
    if let Err(err) = listener.set_nonblocking(true) {
        panic!("configuring TLS listener: {err}");
    }
    let addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(err) => panic!("reading TLS listener addr: {err}"),
    };
    let base_url = format!("https://{addr}");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handler = Arc::new(handler);
    let handle = thread::spawn(move || {
        while !stop_flag.load(Ordering::Relaxed) {
            let (tcp, _) = match listener.accept() {
                Ok(conn) => conn,
                Err(ref err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(_) => break,
            };
            if tcp.set_nonblocking(false).is_err() {
                continue;
            }
            let conn = match rustls::ServerConnection::new(Arc::clone(&server_config)) {
                Ok(conn) => conn,
                Err(_) => continue,
            };
            let mut stream = rustls::StreamOwned::new(conn, tcp);

            let mut buf = Vec::new();
            let mut chunk = [0_u8; 4096];
            let head_end = loop {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                match stream.read(&mut chunk) {
                    Ok(0) => break usize::MAX,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(_) => break usize::MAX,
                }
            };
            if head_end == usize::MAX {
                continue;
            }
            let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
            let path = head
                .split("\r\n")
                .next()
                .and_then(|line| line.split(' ').nth(1))
                .unwrap_or("/")
                .to_string();

            let (status, headers, body) = handler(&path);
            let mut out = format!(
                "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (name, value) in &headers {
                out.push_str(&format!("{name}: {value}\r\n"));
            }
            out.push_str("\r\n");
            out.push_str(&body);
            if stream.write_all(out.as_bytes()).is_err() {
                continue;
            }
            stream.conn.send_close_notify();
            let _ = stream.flush();
        }
    });

    RouteServer {
        base_url,
        stop,
        handle: Some(handle),
    }
}

fn host_port_of(base_url: &str) -> String {
    base_url
        .split_once("://")
        .map(|(_, rest)| rest.trim_end_matches('/').to_string())
        .unwrap_or_else(|| base_url.to_string())
}

#[test]
fn transport_help_documents_flags_on_run_and_test_but_not_replay() {
    for command in ["run", "test"] {
        let output = run(&[command, "--help"], None);
        let text = stdout_text(&output);
        for flag in [
            "--insecure-host",
            "--insecure",
            "--allow-downgrade-redirects",
            "--max-redirects",
            "--no-transport-warnings",
            "ARAZZO_NO_TRANSPORT_WARNINGS",
        ] {
            assert!(
                text.contains(flag),
                "{command} --help should document {flag}: {text}"
            );
        }
    }
    let replay = stdout_text(&run(&["replay", "--help"], None));
    for flag in ["insecure", "redirect", "transport"] {
        assert!(
            !replay.to_lowercase().contains(flag),
            "replay --help must not mention {flag}: {replay}"
        );
    }
}

#[test]
fn transport_tls_default_fails_insecure_host_succeeds_second_host_verified() {
    let excepted = start_cli_tls_server(json_ok_route);
    let verified = start_cli_tls_server(json_ok_route);
    let entry = host_port_of(&excepted.base_url);
    let verified_entry = host_port_of(&verified.base_url);

    let dir = TempDir::new("transport-tls");
    let spec = transport_spec(dir.path(), "one.yaml", &excepted.base_url, "");
    let spec_str = spec.to_string_lossy().to_string();

    // Default: untrusted self-signed cert fails with an actionable error.
    let output = run(&["run", &spec_str, "wf"], None);
    assert!(!output.status.success(), "default run must fail");
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains("certificate") && err_text.contains(&format!("--insecure-host {entry}")),
        "error should be actionable: {err_text}"
    );

    // Same run with the scoped exception succeeds.
    let output = run(&["run", &spec_str, "wf", "--insecure-host", &entry], None);
    assert!(
        output.status.success(),
        "insecure-host run should succeed: {}",
        combined_text(&output)
    );

    // A second, unlisted host in the same run still enforces verification.
    let two_step = r#"      - stepId: s2
        operationPath: "{$sourceDescriptions.verified.url}#/paths/~1ok/get"
        successCriteria:
          - condition: $statusCode == 200
"#;
    let spec2 = transport_spec(dir.path(), "two.yaml", &excepted.base_url, two_step);
    let second_url = common::fixture_url(&verified.base_url);
    let document = fs::read_to_string(&spec2).unwrap_or_else(|err| panic!("read spec: {err}"));
    let document = document.replace(
        "workflows:",
        &format!("  - name: verified\n    url: {second_url}\n    type: openapi\nworkflows:"),
    );
    write_file(&spec2, &document);
    let spec2_str = spec2.to_string_lossy().to_string();
    let output = run(&["run", &spec2_str, "wf", "--insecure-host", &entry], None);
    assert!(!output.status.success(), "verified host must still fail");
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains(&format!("--insecure-host {verified_entry}")),
        "failure should name the verified host: {err_text}"
    );
}

#[test]
fn transport_downgrade_refused_by_default_followed_with_flag() {
    let target = start_route_server(|path| {
        if path == "/landed" {
            (
                200,
                vec![("Content-Type".to_string(), "application/json".to_string())],
                r#"{"ok":true}"#.to_string(),
            )
        } else {
            (404, Vec::new(), String::new())
        }
    });
    let downgrade_url = format!("{}/landed", target.base_url);
    let downgrade_for_server = downgrade_url.clone();
    let tls = start_cli_tls_server(move |path| {
        if path == "/ok" {
            (
                302,
                vec![("Location".to_string(), downgrade_for_server.clone())],
                String::new(),
            )
        } else {
            (404, Vec::new(), String::new())
        }
    });
    let entry = host_port_of(&tls.base_url);

    let dir = TempDir::new("transport-downgrade");
    let spec = transport_spec(dir.path(), "spec.yaml", &tls.base_url, "");
    let spec_str = spec.to_string_lossy().to_string();

    let output = run(&["run", &spec_str, "wf", "--insecure-host", &entry], None);
    assert!(!output.status.success(), "downgrade must be refused");
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains("downgrade")
            && err_text.contains(&format!("{}/ok", tls.base_url))
            && err_text.contains(&downgrade_url),
        "refusal should name both URLs: {err_text}"
    );

    let output = run(
        &[
            "run",
            &spec_str,
            "wf",
            "--insecure-host",
            &entry,
            "--allow-downgrade-redirects",
        ],
        None,
    );
    assert!(
        output.status.success(),
        "--allow-downgrade-redirects should follow: {}",
        combined_text(&output)
    );
}

#[test]
fn transport_max_redirects_flag_errors_naming_limit_and_hop() {
    let server = start_route_server(|path| {
        let n: usize = path
            .strip_prefix("/hop/")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (
            302,
            vec![("Location".to_string(), format!("/hop/{}", n + 1))],
            String::new(),
        )
    });

    let dir = TempDir::new("transport-limit");
    let spec = format!(
        r#"
arazzo: 1.0.0
info:
  title: Limit
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: {}
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: s1
        operationId: fixtureGetHop0
        successCriteria:
          - condition: $statusCode == 200
"#,
        common::fixture_url(&server.base_url)
    );
    let path = dir.path().join("limit.yaml");
    if let Err(err) = fs::write(&path, spec) {
        panic!("writing spec: {err}");
    }
    let output = run(
        &["run", &path.to_string_lossy(), "wf", "--max-redirects", "2"],
        None,
    );
    assert!(!output.status.success());
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains("redirect limit of 2") && err_text.contains("/hop/3"),
        "error should name limit and refused hop: {err_text}"
    );
}

#[test]
fn transport_redirect_chain_recorded_in_json_trace() {
    let server = start_route_server(|path| match path {
        "/ok" => (
            302,
            vec![("Location".to_string(), "/hop".to_string())],
            String::new(),
        ),
        "/hop" => (
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            r#"{"ok":true}"#.to_string(),
        ),
        _ => (404, Vec::new(), String::new()),
    });

    let dir = TempDir::new("transport-trace");
    let spec = transport_spec(dir.path(), "spec.yaml", &server.base_url, "");
    let trace_path = dir.path().join("trace.json");
    let output = run(
        &[
            "--json",
            "run",
            &spec.to_string_lossy(),
            "wf",
            "--trace",
            &trace_path.to_string_lossy(),
        ],
        None,
    );
    assert!(output.status.success(), "{}", combined_text(&output));

    let trace_raw = match fs::read_to_string(&trace_path) {
        Ok(raw) => raw,
        Err(err) => panic!("reading trace: {err}"),
    };
    let trace: Value = match serde_json::from_str(&trace_raw) {
        Ok(value) => value,
        Err(err) => panic!("parsing trace JSON: {err}"),
    };
    let redirects = trace
        .pointer("/steps/0/request/redirects")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("trace should record redirects: {trace}"));
    assert_eq!(redirects.len(), 1, "one hop recorded: {redirects:?}");
    assert_eq!(
        redirects[0].get("statusCode").and_then(Value::as_i64),
        Some(302)
    );
    let hop_to = redirects[0]
        .get("to")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(hop_to.ends_with("/hop"), "hop target recorded: {hop_to}");
}

#[test]
fn transport_warning_matrix_startup_unused_squelch_and_stdout_clean() {
    let server = start_route_server(json_ok_route);
    let entry = host_port_of(&server.base_url);
    let dir = TempDir::new("transport-warnings");
    let spec = transport_spec(dir.path(), "spec.yaml", &server.base_url, "");
    let spec_str = spec.to_string_lossy().to_string();

    // Startup line (scoped wording) + no unused note when targeted.
    let output = run(&["run", &spec_str, "wf", "--insecure-host", &entry], None);
    assert!(output.status.success(), "{}", combined_text(&output));
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains(&format!(
            "warning: TLS verification disabled for: {entry} (--insecure-host)"
        )),
        "startup line expected: {err_text}"
    );
    assert!(
        !err_text.contains("unused --insecure-host"),
        "targeted exception must not be reported unused: {err_text}"
    );

    // Unused note for a stale entry; louder blanket wording for --insecure.
    let output = run(
        &[
            "run",
            &spec_str,
            "wf",
            "--insecure-host",
            "stale.example:9443",
        ],
        None,
    );
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains(
            "warning: unused --insecure-host exception(s): stale.example:9443 (no request targeted them)"
        ),
        "unused note expected: {err_text}"
    );
    let output = run(&["run", &spec_str, "wf", "--insecure"], None);
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains("WARNING: TLS verification disabled for ALL hosts (--insecure)"),
        "blanket wording expected: {err_text}"
    );

    // No flags → no transport warning lines.
    let output = run(&["run", &spec_str, "wf"], None);
    let err_text = stderr_text(&output);
    assert!(
        !err_text.contains("TLS verification") && !err_text.contains("unused --insecure-host"),
        "no transport lines without flags: {err_text}"
    );

    // Squelch via flag and via env: stderr clean, --json entries persist.
    for env in [&[][..], &[("ARAZZO_NO_TRANSPORT_WARNINGS", "1")][..]] {
        let mut args = vec![
            "--json",
            "run",
            &spec_str,
            "wf",
            "--insecure-host",
            "stale.example:9443",
        ];
        if env.is_empty() {
            args.push("--no-transport-warnings");
        }
        let output = run_env(&args, None, env);
        let err_text = stderr_text(&output);
        assert!(
            !err_text.contains("TLS verification") && !err_text.contains("unused --insecure-host"),
            "squelched stderr must carry no transport lines: {err_text}"
        );
        let body = stdout_json(&output);
        let warnings = body
            .get("transportWarnings")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("squelched --json output keeps entries: {body}"));
        let kinds: Vec<&str> = warnings
            .iter()
            .filter_map(|w| w.get("kind").and_then(Value::as_str))
            .collect();
        assert!(
            kinds.contains(&"insecureHostsActive") && kinds.contains(&"unusedInsecureHosts"),
            "structured entries expected: {kinds:?}"
        );
    }

    // Unsquelched --json: stderr lines AND structured entries; stdout
    // JSON parses and carries no warning text outside the envelope.
    let output = run(
        &["--json", "run", &spec_str, "wf", "--insecure-host", &entry],
        None,
    );
    let err_text = stderr_text(&output);
    assert!(err_text.contains("TLS verification disabled"));
    let body = stdout_json(&output);
    assert!(
        body.get("transportWarnings").is_some(),
        "unsquelched --json keeps entries too: {body}"
    );

    // Human mode: stdout never carries warning text.
    let output = run(&["run", &spec_str, "wf", "--insecure-host", &entry], None);
    let out_text = stdout_text(&output);
    assert!(
        !out_text.to_lowercase().contains("warning"),
        "stdout must never carry warning text: {out_text}"
    );
}

#[test]
fn transport_cleartext_credentials_warning_once_and_loopback_exempt() {
    // Non-loopback cleartext with credentials: TEST-NET-1 target fails
    // fast under a short timeout; the warning fires before send.
    let dir = TempDir::new("transport-cleartext");
    let spec = transport_spec(dir.path(), "spec.yaml", "http://192.0.2.1", "");
    let spec_str = spec.to_string_lossy().to_string();
    let output = run(
        &[
            "run",
            &spec_str,
            "wf",
            "-H",
            "Authorization: Bearer secret",
            "-t",
            "300ms",
        ],
        None,
    );
    assert!(!output.status.success(), "TEST-NET request must fail");
    let err_text = stderr_text(&output);
    let occurrences = err_text
        .matches("credentials (Authorization/Cookie header) sent over cleartext http")
        .count();
    assert_eq!(occurrences, 1, "exactly one cleartext warning: {err_text}");
    assert!(
        err_text.contains("192.0.2.1"),
        "warning names the host: {err_text}"
    );

    // Loopback exempt: same credentialed request to 127.0.0.1 warns not.
    let server = start_route_server(json_ok_route);
    let spec = transport_spec(dir.path(), "loop.yaml", &server.base_url, "");
    let output = run(
        &[
            "run",
            &spec.to_string_lossy(),
            "wf",
            "-H",
            "Authorization: Bearer secret",
        ],
        None,
    );
    assert!(output.status.success(), "{}", combined_text(&output));
    assert!(
        !stderr_text(&output).contains("cleartext"),
        "loopback is exempt: {}",
        stderr_text(&output)
    );
}

#[test]
fn transport_replay_emits_no_transport_warnings() {
    let server = start_route_server(json_ok_route);
    let dir = TempDir::new("transport-replay");
    let spec = transport_spec(dir.path(), "spec.yaml", &server.base_url, "");
    let trace_path = dir.path().join("trace.json");

    let output = run(
        &[
            "run",
            &spec.to_string_lossy(),
            "wf",
            "--trace",
            &trace_path.to_string_lossy(),
        ],
        None,
    );
    assert!(output.status.success(), "{}", combined_text(&output));

    let output = run(&["replay", &trace_path.to_string_lossy()], None);
    assert!(output.status.success(), "{}", combined_text(&output));
    let err_text = stderr_text(&output);
    assert!(
        !err_text.contains("TLS verification")
            && !err_text.contains("cleartext")
            && !err_text.contains("unused --insecure-host"),
        "replay emits no transport warnings: {err_text}"
    );
}

#[test]
fn transport_test_command_warnings_and_json_entries() {
    let server = start_route_server(json_ok_route);
    let dir = TempDir::new("transport-test-cmd");
    transport_spec(dir.path(), "suite.arazzo.yaml", &server.base_url, "");

    let output = run(
        &[
            "--json",
            "test",
            &dir.path().to_string_lossy(),
            "--insecure-host",
            "stale.example:9443",
        ],
        None,
    );
    assert!(output.status.success(), "{}", combined_text(&output));
    let err_text = stderr_text(&output);
    assert!(
        err_text.contains("TLS verification disabled for: stale.example:9443"),
        "test startup line expected: {err_text}"
    );
    assert!(
        err_text.contains("unused --insecure-host exception(s): stale.example:9443"),
        "test unused note expected: {err_text}"
    );
    let body = stdout_json(&output);
    let kinds: Vec<&str> = body
        .get("transportWarnings")
        .and_then(Value::as_array)
        .map(|warnings| {
            warnings
                .iter()
                .filter_map(|w| w.get("kind").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        kinds.contains(&"insecureHostsActive") && kinds.contains(&"unusedInsecureHosts"),
        "test --json carries structured entries: {body}"
    );
}

// ── generate: document-pointing sourceDescriptions url (ac-91284) ────
const PETSTORE_DRY_RUN_URLS: &[(&str, &str)] = &[
    ("create-pets", "https://petstore.example.com/v1/pets"),
    ("list-pets", "https://petstore.example.com/v1/pets"),
    (
        "read-pets",
        "https://petstore.example.com/v1/pets/%3Cunresolved:$response.body%23%2FpetId%3E",
    ),
    (
        "update-pets",
        "https://petstore.example.com/v1/pets/%3Cunresolved:$response.body%23%2FpetId%3E",
    ),
    (
        "delete-pets",
        "https://petstore.example.com/v1/pets/%3Cunresolved:$response.body%23%2FpetId%3E",
    ),
];

fn assert_petstore_dry_run_urls(body: &Value) {
    let requests = run_json_requests(body);
    assert_eq!(
        requests.len(),
        PETSTORE_DRY_RUN_URLS.len(),
        "expected one dry-run request per CRUD step: {body}"
    );
    for (step_id, expected_url) in PETSTORE_DRY_RUN_URLS {
        let request = requests
            .iter()
            .find(|r| r.get("stepId").and_then(Value::as_str) == Some(*step_id))
            .unwrap_or_else(|| panic!("missing dry-run request for step {step_id}: {body}"));
        assert_eq!(
            request.get("url").and_then(Value::as_str),
            Some(*expected_url),
            "step {step_id} resolved to an unexpected URL: {body}"
        );
    }
}

fn petstore_openapi_yaml() -> String {
    let path = repo_root().join("testdata/petstore.openapi.yaml");
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()))
}

#[test]
fn generate_emits_document_pointing_url_not_base_url() {
    let temp = TempDir::new("arazzo-generate-doc-url");
    write_file(
        &temp.path().join("petstore.openapi.yaml"),
        &petstore_openapi_yaml(),
    );

    let output = run(
        ["generate", "--spec", "petstore.openapi.yaml"].as_slice(),
        Some(temp.path()),
    );
    assert!(output.status.success(), "{}", combined_text(&output));

    let yaml = stdout_text(&output);
    assert!(
        yaml.contains("url: petstore.openapi.yaml"),
        "expected a document-pointing url, got:\n{yaml}"
    );
    assert!(
        !yaml.contains("https://petstore.example.com"),
        "the API base URL must not be baked into sourceDescriptions[].url:\n{yaml}"
    );
}

#[test]
fn generate_stdout_dry_run_round_trip_preserves_request_urls() {
    // Same-directory case: `--spec` relative to the working directory, no
    // `--output`, so the document url defaults to the `--spec` argument as
    // typed and resolves against that same working directory.
    let temp = TempDir::new("arazzo-generate-stdout-roundtrip");
    write_file(
        &temp.path().join("petstore.openapi.yaml"),
        &petstore_openapi_yaml(),
    );

    let generate_output = run(
        ["generate", "--spec", "petstore.openapi.yaml"].as_slice(),
        Some(temp.path()),
    );
    assert!(
        generate_output.status.success(),
        "{}",
        combined_text(&generate_output)
    );
    let generated_yaml = stdout_text(&generate_output);
    let generated_path = temp.path().join("generated.arazzo.yaml");
    write_file(&generated_path, &generated_yaml);

    // Run from an unrelated working directory — resolution must depend only
    // on the generated file's own directory, never on the process cwd.
    let run_output = run(
        [
            "--json",
            "run",
            &generated_path.to_string_lossy(),
            "crud-pets",
            "--dry-run",
            "--input",
            "ApiKeyAuth=secret",
        ]
        .as_slice(),
        Some(&repo_root()),
    );
    assert!(
        run_output.status.success(),
        "{}",
        combined_text(&run_output)
    );
    assert_petstore_dry_run_urls(&stdout_json(&run_output));
}

#[test]
fn generate_dry_run_round_trip_with_colon_bearing_spec_filename() {
    // P1 regression (ac-91284 review): a spec file named with a `:` in its
    // first path segment (e.g. an OpenAPI-style versioned file name) would,
    // without the `./` guard, emit `url: api:v2.yaml` — which the runtime's
    // classifier (`is_relative_document_source`, `runtime_core/builder.rs`)
    // parses with the `url` crate as an *absolute* URI with scheme `api`,
    // not a relative-path reference (RFC 3986 §4.2). That silently flips the
    // source from "load this OpenAPI document" to "use this as a literal
    // base URL", and every request in the workflow would resolve to
    // `api:v2.yaml/...` instead of the document's own `servers[0]`. This
    // proves the fix through the real, compiled runtime rather than by
    // reimplementing its `Url::parse` check.
    let temp = TempDir::new("arazzo-generate-colon-filename");
    write_file(&temp.path().join("api:v2.yaml"), &petstore_openapi_yaml());

    let generate_output = run(
        ["generate", "--spec", "api:v2.yaml"].as_slice(),
        Some(temp.path()),
    );
    assert!(
        generate_output.status.success(),
        "{}",
        combined_text(&generate_output)
    );
    let generated_yaml = stdout_text(&generate_output);
    assert!(
        generated_yaml.contains("url: ./api:v2.yaml"),
        "expected the ./-guarded url, got:\n{generated_yaml}"
    );
    let generated_path = temp.path().join("generated.arazzo.yaml");
    write_file(&generated_path, &generated_yaml);

    let run_output = run(
        [
            "--json",
            "run",
            &generated_path.to_string_lossy(),
            "crud-pets",
            "--dry-run",
            "--input",
            "ApiKeyAuth=secret",
        ]
        .as_slice(),
        Some(&repo_root()),
    );
    assert!(
        run_output.status.success(),
        "{}",
        combined_text(&run_output)
    );
    // Round-trip parity AC: still the document's real https base, never
    // `api:v2.yaml/pets`.
    assert_petstore_dry_run_urls(&stdout_json(&run_output));
}

#[test]
fn generate_round_trips_a_spec_path_that_needs_percent_encoding() {
    let temp = TempDir::new("arazzo-generate-encoded-path");
    let spec_dir = temp.path().join("api specs");
    fs::create_dir_all(&spec_dir).unwrap_or_else(|err| panic!("creating spec dir: {err}"));
    write_file(
        &spec_dir.join("my api é #1 [50%].yaml"),
        &petstore_openapi_yaml(),
    );
    let generated_path = temp.path().join("generated.arazzo.yaml");

    let generate_output = run(
        [
            "generate",
            "--spec",
            "api specs/my api é #1 [50%].yaml",
            "--output",
            &generated_path.to_string_lossy(),
        ]
        .as_slice(),
        Some(temp.path()),
    );
    assert!(
        generate_output.status.success(),
        "{}",
        combined_text(&generate_output)
    );
    let generated_yaml = fs::read_to_string(&generated_path)
        .unwrap_or_else(|err| panic!("reading generated file: {err}"));
    assert!(
        generated_yaml.contains("url: api%20specs/my%20api%20%C3%A9%20%231%20%5B50%25%5D.yaml"),
        "{generated_yaml}"
    );

    let run_output = run(
        [
            "--json",
            "run",
            &generated_path.to_string_lossy(),
            "crud-pets",
            "--dry-run",
            "--input",
            "ApiKeyAuth=secret",
        ]
        .as_slice(),
        Some(&repo_root()),
    );
    assert!(
        run_output.status.success(),
        "{}",
        combined_text(&run_output)
    );
    assert_petstore_dry_run_urls(&stdout_json(&run_output));
}

#[test]
fn generate_output_into_different_directory_dry_run_round_trip() {
    // AC: "With --output <dir>/<file>.yaml pointing outside the working
    // directory, the emitted url resolves correctly relative to the
    // generated file's own location, verified by running that generated
    // file with --dry-run from a different working directory." `TempDir`
    // uses the system temp directory, which on macOS is itself a symlink
    // (`/tmp` -> `/private/tmp`) — this exercises that path for real rather
    // than only under a lexical, symlink-naive relative-path computation.
    let cwd_dir = TempDir::new("arazzo-generate-cwd");
    let out_dir = TempDir::new("arazzo-generate-out");
    write_file(
        &cwd_dir.path().join("petstore.openapi.yaml"),
        &petstore_openapi_yaml(),
    );

    let out_path = out_dir.path().join("generated.arazzo.yaml");
    let generate_output = run(
        [
            "generate",
            "--spec",
            "petstore.openapi.yaml",
            "--output",
            &out_path.to_string_lossy(),
        ]
        .as_slice(),
        Some(cwd_dir.path()),
    );
    assert!(
        generate_output.status.success(),
        "{}",
        combined_text(&generate_output)
    );

    let generated_yaml = fs::read_to_string(&out_path)
        .unwrap_or_else(|err| panic!("reading {}: {err}", out_path.display()));
    let url_line = generated_yaml
        .lines()
        .find(|line| line.trim_start().starts_with("url:"))
        .unwrap_or_else(|| panic!("no url: line in generated document:\n{generated_yaml}"));
    let emitted_url = url_line.trim_start().trim_start_matches("url:").trim();
    assert!(
        !Path::new(emitted_url).is_absolute(),
        "emitted url must never be an absolute filesystem path, got: {emitted_url}"
    );
    assert!(
        emitted_url.contains(".."),
        "expected a url rebased out of the output directory, got: {emitted_url}"
    );

    // Run from a third, unrelated working directory.
    let run_output = run(
        [
            "--json",
            "run",
            &out_path.to_string_lossy(),
            "crud-pets",
            "--dry-run",
            "--input",
            "ApiKeyAuth=secret",
        ]
        .as_slice(),
        Some(&repo_root()),
    );
    assert!(
        run_output.status.success(),
        "{}",
        combined_text(&run_output)
    );
    assert_petstore_dry_run_urls(&stdout_json(&run_output));
}

fn variable_server_openapi_yaml() -> &'static str {
    // servers[0].url carries a variable with a default, no path prefix
    // besides the substituted host. Round-trip parity must hold here too:
    // the runtime derives the request base from the *document's* servers[0]
    // (document-semantics loading, ac-40602) using the same variable
    // substitution `extract_server_url` performs at generation time
    // (`runtime_core/builder.rs::derive_servers_base`, "mirrors the typed
    // logic used by generate") — unchanged by this ticket and out of its
    // writes scope, so this proves the pairing end to end through the CLI
    // rather than re-asserting runtime internals directly.
    r#"
openapi: "3.0.3"
info:
  title: Variable Host API
  version: "1.0"
servers:
  - url: "https://{host}/v2"
    variables:
      host:
        default: api.example.com
paths:
  /items:
    get:
      operationId: listItems
      responses:
        "200":
          description: OK
    post:
      operationId: createItem
      responses:
        "201":
          description: Created
  /items/{itemId}:
    get:
      operationId: getItem
      responses:
        "200":
          description: OK
"#
}

#[test]
fn generate_dry_run_round_trip_with_server_variable_default() {
    let temp = TempDir::new("arazzo-generate-server-variable-roundtrip");
    write_file(
        &temp.path().join("variable-api.yaml"),
        variable_server_openapi_yaml(),
    );

    let generate_output = run(
        ["generate", "--spec", "variable-api.yaml"].as_slice(),
        Some(temp.path()),
    );
    assert!(
        generate_output.status.success(),
        "{}",
        combined_text(&generate_output)
    );
    let generated_yaml = stdout_text(&generate_output);
    assert!(
        generated_yaml.contains("url: variable-api.yaml"),
        "expected a document-pointing url, got:\n{generated_yaml}"
    );
    assert!(
        !generated_yaml.contains("api.example.com"),
        "the substituted server host must not be baked into sourceDescriptions[].url:\n{generated_yaml}"
    );
    let generated_path = temp.path().join("generated.arazzo.yaml");
    write_file(&generated_path, &generated_yaml);

    let run_output = run(
        [
            "--json",
            "run",
            &generated_path.to_string_lossy(),
            "crud-items",
            "--dry-run",
        ]
        .as_slice(),
        Some(&repo_root()),
    );
    assert!(
        run_output.status.success(),
        "{}",
        combined_text(&run_output)
    );
    let body = stdout_json(&run_output);
    let requests = run_json_requests(&body);
    let create = requests
        .iter()
        .find(|r| r.get("stepId").and_then(Value::as_str) == Some("create-items"))
        .unwrap_or_else(|| panic!("missing create-items dry-run request: {body}"));
    // The default is substituted the same way at run time as it was at
    // generation time — https://api.example.com/v2/items, never the
    // unsubstituted https://{host}/v2/items template.
    assert_eq!(
        create.get("url").and_then(Value::as_str),
        Some("https://api.example.com/v2/items")
    );
}

#[test]
fn replay_redacted_auth_examples_offline() {
    for (example, workflow, count) in [
        ("httpbin-auth.arazzo.yaml", "bearer-auth", 1),
        ("auth-flow.arazzo.yaml", "auth-then-fetch", 2),
    ] {
        let server = start_route_server(|_| {
            (
            200,
            vec![("Content-Type".into(), "application/json".into())],
            r#"{"authenticated":true,"token":"response-token-canary","headers":{"Authorization":"Bearer response-token-canary"}}"#.into(),
        )
        });
        let temp = TempDir::new("replay-redacted-auth");
        let spec = hermetic_example_spec(example, &server.base_url, temp.path());
        let trace = temp.path().join("trace.json");
        let recorded = run(
            &[
                "--json",
                "run",
                &spec.to_string_lossy(),
                workflow,
                "--input",
                "token=input-token-canary",
                "--input",
                "session=session-canary",
                "--trace",
                &trace.to_string_lossy(),
            ],
            None,
        );
        assert!(recorded.status.success(), "{}", stdout_text(&recorded));
        let persisted = fs::read_to_string(&trace).unwrap_or_else(|err| panic!("trace: {err}"));
        for secret in [
            "my-secret-api-token",
            "input-token-canary",
            "session-canary",
            "response-token-canary",
        ] {
            assert!(!persisted.contains(secret), "{secret}");
        }
        drop(server);
        let replayed = run(&["--json", "replay", &trace.to_string_lossy()], None);
        assert!(replayed.status.success(), "{}", stdout_text(&replayed));
        assert_eq!(stdout_json(&replayed)["requestsChecked"], json!(count));
    }
}
