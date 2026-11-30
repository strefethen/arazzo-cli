#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

struct Fixture(PathBuf);

impl Fixture {
    fn new(spec: &Value, document: Option<&Value>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arazzo-validate-response-media-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("flow.json"), spec.to_string()).unwrap();
        if let Some(document) = document {
            fs::write(path.join("files.json"), document.to_string()).unwrap();
        }
        Self(path)
    }

    fn run(&self, flags: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
            .current_dir(&self.0)
            .args(["validate", "flow.json"])
            .args(flags)
            .output()
            .unwrap()
    }

    fn json(&self, flags: &[&str]) -> (bool, Value) {
        let mut args = vec!["--json"];
        args.extend_from_slice(flags);
        let output = self.run(&args);
        let body = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
            panic!(
                "{err}; stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.success(), body)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn spec_with(url: &str, step: Value) -> Value {
    json!({
        "arazzo": "1.1.0", "info": {"title": "Download", "version": "1"},
        "sourceDescriptions": [{"name": "files", "url": url, "type": "openapi"}],
        "workflows": [{"workflowId": "flow", "steps": [step]}]
    })
}

fn spec(step: Value) -> Value {
    spec_with("./files.json", step)
}

fn regex_step() -> Value {
    json!({
        "stepId": "download", "operationId": "getReport",
        "successCriteria": [{"context": "$response.body", "condition": "^id,", "type": "regex"}]
    })
}

fn document(responses: Value) -> Value {
    json!({
        "openapi": "3.1.0", "info": {"title": "Files", "version": "1"},
        "servers": [{"url": "https://files.invalid"}],
        "paths": {"/report": {"get": {"operationId": "getReport", "responses": responses}}},
        "components": {"responses": {
            "Bytes": {"description": "bytes", "content": {"application/octet-stream": {}}}
        }}
    })
}

fn octet_stream() -> Value {
    document(json!({"200": {"description": "ok", "content": {"application/octet-stream": {}}}}))
}

fn warnings(body: &Value) -> Vec<Value> {
    body.get("warnings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|warning| warning["kind"] == "nonTextualResponseBody")
        .collect()
}

fn assert_warns(fixture: &Fixture, media: &str) -> String {
    let (success, body) = fixture.json(&[]);
    assert!(success, "{body}");
    assert_eq!(body["valid"], true, "{body}");
    let found = warnings(&body);
    assert_eq!(found.len(), 1, "{body}");
    assert_eq!(found[0]["path"], "workflows[0].steps[0]");
    let message = found[0]["message"].as_str().unwrap().to_string();
    assert!(message.contains("step \"download\""), "{message}");
    assert!(message.contains(media), "{message}");
    assert!(message.contains("x-response-charset"), "{message}");
    message
}

fn assert_silent(fixture: &Fixture) {
    let (success, body) = fixture.json(&[]);
    assert!(success, "{body}");
    assert_eq!(body["valid"], true, "{body}");
    assert!(warnings(&body).is_empty(), "{body}");
    let (strict_success, strict_body) = fixture.json(&["--strict"]);
    assert!(strict_success, "{strict_body}");
}

#[test]
fn a_regex_over_an_octet_stream_body_warns_naming_step_media_and_remedy() {
    let fixture = Fixture::new(&spec(regex_step()), Some(&octet_stream()));
    let message = assert_warns(&fixture, "application/octet-stream");
    assert!(message.contains("GET /report"), "{message}");
    let human = fixture.run(&[]);
    assert!(human.status.success());
    assert!(String::from_utf8_lossy(&human.stderr)
        .contains(&format!("warning: workflows[0].steps[0]: {message}")));
}

#[test]
fn strict_promotes_the_warning_to_an_error() {
    let fixture = Fixture::new(&spec(regex_step()), Some(&octet_stream()));
    let (success, body) = fixture.json(&["--strict"]);
    assert!(!success, "{body}");
    assert_eq!(body["kind"], "error");
    assert_eq!(body["code"], "VALIDATE_SPEC_VALIDATION");
    assert_eq!(body["valid"], false);
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{body}");
    assert_eq!(errors[0]["kind"], "nonTextualResponseBody");
    assert_eq!(errors[0]["path"], "workflows[0].steps[0]");
}

#[test]
fn other_body_reads_that_need_text_warn() {
    let steps = [
        json!({"stepId": "download", "operationId": "getReport",
            "successCriteria": [{"condition": "$response.body#/id == 1"}]}),
        json!({"stepId": "download", "operationId": "getReport",
            "outputs": {"first": "$response.body#/rows/0"}}),
        json!({"stepId": "download", "operationId": "getReport",
            "successCriteria": [{"context": "$response.header.etag",
                "condition": "^{$response.body#/etag}$", "type": "regex"}]}),
        json!({"stepId": "download", "operationId": "getReport",
            "outputs": {"ids": {"context": "$response.body", "selector": "$.id", "type": "jsonpath"}}}),
        json!({"stepId": "download", "operationPath": "{$sourceDescriptions.files.url}#/paths/~1report/get",
            "successCriteria": [{"context": "$response.body", "condition": "^id,", "type": "regex"}]}),
        json!({"stepId": "download", "operationId": "getReport",
            "onFailure": [{"name": "stop", "type": "end",
                "criteria": [{"context": "$response.body", "condition": "error", "type": "regex"}]}]}),
    ];
    for step in steps {
        let fixture = Fixture::new(&spec(step.clone()), Some(&octet_stream()));
        let (_, body) = fixture.json(&[]);
        assert_eq!(warnings(&body).len(), 1, "{step} => {body}");
    }
}

fn plain_step() -> Value {
    json!({"stepId": "download", "operationId": "getReport"})
}

fn with_workflow_actions(mut document: Value, field: &str, actions: Value) -> Value {
    document["workflows"][0][field] = actions;
    document["components"] = json!({
        "successActions": {
            "inspect": {"name": "inspect", "type": "end",
                "criteria": [{"context": "$response.body", "condition": "ok", "type": "regex"}]},
            "quiet": {"name": "inspect", "type": "end"}
        },
        "failureActions": {
            "inspect": {"name": "inspect", "type": "end",
                "criteria": [{"context": "$response.body", "condition": "error", "type": "regex"}]},
            "quiet": {"name": "inspect", "type": "end"}
        }
    });
    document
}

fn workflow_action_forms(field: &str) -> [Value; 2] {
    [
        json!([{"name": "inspect", "type": "end",
            "criteria": [{"context": "$response.body", "condition": "x", "type": "regex"}]}]),
        json!([{"reference": format!("$components.{field}.inspect")}]),
    ]
}

#[test]
fn a_workflow_level_action_that_reads_the_body_warns_for_each_step_it_applies_to() {
    for field in ["successActions", "failureActions"] {
        for actions in workflow_action_forms(field) {
            let flow = with_workflow_actions(spec(plain_step()), field, actions);
            assert_warns(
                &Fixture::new(&flow, Some(&octet_stream())),
                "application/octet-stream",
            );
        }
    }
}

#[test]
fn no_warning_when_the_step_overrides_the_body_reading_workflow_action_by_name() {
    for (field, step_field) in [
        ("successActions", "onSuccess"),
        ("failureActions", "onFailure"),
    ] {
        for actions in workflow_action_forms(field) {
            for overriding in [
                json!([{"name": "inspect", "type": "end"}]),
                json!([{"reference": format!("$components.{field}.quiet")}]),
            ] {
                let mut step = plain_step();
                step[step_field] = overriding;
                let flow = with_workflow_actions(spec(step), field, actions.clone());
                assert_silent(&Fixture::new(&flow, Some(&octet_stream())));
            }
        }
    }
}

#[test]
fn a_simple_criterion_whose_context_is_the_body_warns() {
    let step = json!({"stepId": "download", "operationId": "getReport",
        "successCriteria": [{"context": "$response.body", "condition": "$statusCode == 200"}]});
    assert_warns(
        &Fixture::new(&spec(step), Some(&octet_stream())),
        "application/octet-stream",
    );
    let step = json!({"stepId": "download", "operationId": "getReport",
        "successCriteria": [{"context": "$response.header.etag", "condition": "$statusCode == 200"}]});
    assert_silent(&Fixture::new(&spec(step), Some(&octet_stream())));
}

#[test]
fn a_referenced_response_and_a_default_only_response_are_followed() {
    let referenced = document(json!({"200": {"$ref": "#/components/responses/Bytes"}}));
    assert_warns(
        &Fixture::new(&spec(regex_step()), Some(&referenced)),
        "application/octet-stream",
    );
    let default_only = document(json!({
        "default": {"description": "any", "content": {"application/pdf": {}}}
    }));
    assert_warns(
        &Fixture::new(&spec(regex_step()), Some(&default_only)),
        "application/pdf",
    );
}

#[test]
fn no_warning_when_the_step_sets_the_response_charset() {
    let mut step = regex_step();
    step["x-response-charset"] = json!("utf-8");
    assert_silent(&Fixture::new(&spec(step), Some(&octet_stream())));
}

#[test]
fn no_warning_when_the_body_is_only_mapped_whole_to_an_output() {
    let step = json!({"stepId": "download", "operationId": "getReport",
        "successCriteria": [{"condition": "$statusCode == 200"}],
        "outputs": {"file": "$response.body"}});
    assert_silent(&Fixture::new(&spec(step), Some(&octet_stream())));
}

#[test]
fn no_warning_when_any_declared_success_media_type_is_textual() {
    for responses in [
        json!({"200": {"description": "ok", "content": {
            "application/octet-stream": {}, "text/csv": {}
        }}}),
        json!({"200": {"description": "ok", "content": {"application/octet-stream": {}}},
            "201": {"description": "ok", "content": {"application/json": {}}}}),
        json!({"200": {"description": "ok", "content": {"application/octet-stream; charset=utf-8": {}}}}),
        json!({"200": {"description": "ok", "content": {"*/*": {}}}}),
        json!({"200": {"description": "ok", "content": {"application/*": {}}}}),
        json!({"200": {"description": "ok"}}),
        json!({"200": {"description": "ok", "content": {"application/octet-stream": {}}},
            "2XX": {"description": "ok"}}),
        json!({"200": {"$ref": "#/components/responses/Missing"}}),
        json!({"404": {"description": "missing", "content": {"application/octet-stream": {}}}}),
    ] {
        let fixture = Fixture::new(&spec(regex_step()), Some(&document(responses.clone())));
        let (_, body) = fixture.json(&[]);
        assert!(warnings(&body).is_empty(), "{responses} => {body}");
    }
}

#[test]
fn no_warning_when_the_operation_cannot_be_resolved() {
    let mut step = regex_step();
    step["operationId"] = json!("missingOperation");
    assert_silent(&Fixture::new(&spec(step), Some(&octet_stream())));
}

#[test]
fn no_warning_when_the_source_description_cannot_be_loaded() {
    assert_silent(&Fixture::new(&spec(regex_step()), None));
    assert_silent(&Fixture::new(
        &spec_with("https://files.invalid/openapi.json", regex_step()),
        None,
    ));
    let fixture = Fixture::new(&spec(regex_step()), None);
    fs::write(fixture.0.join("files.json"), "{not json").unwrap();
    assert_silent(&fixture);
}
