#![forbid(unsafe_code)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use arazzo_runtime::{
    redacted_dry_run_request, ClientConfig, DryRunRequest, Engine, EngineBuilder, EngineEvent,
    ExecutionResult, RuntimeError, RuntimeErrorKind, TransportWarning, TransportWarningKind,
};
use arazzo_spec::ArazzoSpec;
use common::{
    header_value, logged_requests, new_request_log, record_request, start_server,
    start_server_with_base, MockHttpResponse, RecordedRequest, RequestLog, TestServer,
};
use serde_json::{json, Value};

const MARKER: &str = "%3Cunresolved%3A%24response.body%23%2Fnext%3E";

struct Origin {
    server: TestServer,
    log: RequestLog,
}

impl Origin {
    fn answering(body: Value) -> Self {
        let log = new_request_log();
        let captured = Arc::clone(&log);
        let server = start_server(move |method, url, headers, request_body| {
            record_request(&captured, &method, &url, &headers, &request_body);
            MockHttpResponse::json(200, &body.to_string())
        });
        Self { server, log }
    }

    fn linking_to_itself() -> Self {
        let log = new_request_log();
        let captured = Arc::clone(&log);
        let server = start_server_with_base(move |base, method, url, headers, request_body| {
            record_request(&captured, &method, &url, &headers, &request_body);
            let next = format!("{base}/next");
            MockHttpResponse::json(200, &json!({"next": next}).to_string())
        });
        Self { server, log }
    }

    fn url(&self, rest: &str) -> String {
        format!("{}{rest}", self.server.base_url)
    }

    fn host(&self) -> &str {
        self.server.base_url.trim_start_matches("http://")
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        logged_requests(&self.log)
    }

    fn targets(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .map(|request| request.url)
            .collect()
    }
}

fn raw_step(id: &str, url: &str) -> Value {
    json!({"stepId": id, "x-operation": {"method": "GET", "url": url}})
}

fn with(mut step: Value, fields: Value) -> Value {
    let (Some(step_fields), Value::Object(added)) = (step.as_object_mut(), fields) else {
        panic!("a step and its added fields are objects");
    };
    step_fields.extend(added);
    step
}

fn workflow(steps: Value) -> Value {
    json!({"workflowId": "main", "steps": steps})
}

fn raw_only(workflow: Value) -> EngineBuilder {
    raw_only_workflows(json!([workflow]))
}

fn raw_only_workflows(workflows: Value) -> EngineBuilder {
    let spec: ArazzoSpec = serde_json::from_value(json!({
        "arazzo": "1.1.0",
        "info": {"title": "raw steps", "version": "1"},
        "workflows": workflows
    }))
    .unwrap_or_else(|error| panic!("spec: {error}"));
    assert!(spec.source_descriptions.is_empty());
    EngineBuilder::new(spec).trace(true)
}

fn build(builder: EngineBuilder) -> Engine {
    builder
        .build()
        .unwrap_or_else(|error| panic!("engine: {error}"))
}

fn inputs(values: Value) -> BTreeMap<String, Value> {
    serde_json::from_value(values).unwrap_or_else(|error| panic!("inputs: {error}"))
}

async fn run(builder: EngineBuilder, values: Value) -> ExecutionResult {
    build(builder).execute_collect("main", inputs(values)).await
}

fn outputs(result: &ExecutionResult) -> &BTreeMap<String, Value> {
    result
        .outputs
        .as_ref()
        .unwrap_or_else(|error| panic!("run failed: {error}"))
}

fn failure(result: &ExecutionResult) -> &RuntimeError {
    match &result.outputs {
        Ok(values) => panic!("run should fail, got {values:?}"),
        Err(error) => error,
    }
}

fn planned<'a>(requests: &[&'a DryRunRequest], step_id: &str) -> &'a DryRunRequest {
    requests
        .iter()
        .find(|request| request.step_id == step_id)
        .unwrap_or_else(|| panic!("{step_id} was not previewed: {requests:?}"))
}

fn traced_url(result: &ExecutionResult, step_id: &str) -> String {
    result
        .trace_steps()
        .iter()
        .find(|record| record.step_id == step_id)
        .and_then(|record| record.request.as_ref())
        .map(|request| request.url.clone())
        .unwrap_or_else(|| panic!("{step_id} has no traced request"))
}

#[tokio::test]
async fn every_url_form_reaches_the_server_as_written() {
    let none = json!([]);
    for (url, parameters, expected) in [
        (
            "{feed}/Feed/?b=2&a=1&a=%2F",
            none.clone(),
            "/Feed/?b=2&a=1&a=%2F",
        ),
        ("{feed}/Feed", none.clone(), "/Feed"),
        (
            "HTTP://{$inputs.host}/{$inputs.path}/",
            none.clone(),
            "/news/today/",
        ),
        ("$inputs.url", none.clone(), "/whole/?x=1"),
        (
            "{feed}/items/{id}/",
            json!([{"name": "id", "in": "path", "value": "a/b c?"}]),
            "/items/a%2Fb%20c%3F/",
        ),
        (
            "{feed}/items/{other}",
            json!([{"name": "id", "in": "path", "value": "unused"}]),
            "/items/%7Bother%7D",
        ),
        (
            "{feed}/search",
            json!([{"name": "q", "in": "query", "value": "a b"}]),
            "/search?q=a+b",
        ),
        (
            "{feed}/search?x=1",
            json!([{"name": "q", "in": "query", "value": "2"}]),
            "/search?x=1&q=2",
        ),
        ("{feed}/page#top", none.clone(), "/page"),
        (
            "{feed}/page#top",
            json!([{"name": "q", "in": "query", "value": "2"}]),
            "/page?q=2",
        ),
        (
            "{feed}/search",
            json!([{"name": "all", "in": "querystring", "value": "a=1&b=%2F"}]),
            "/search?a=1&b=%2F",
        ),
    ] {
        let feed = Origin::answering(json!({}));
        let url = url.replace("{feed}", &feed.server.base_url);
        let step = with(raw_step("raw", &url), json!({"parameters": parameters}));
        let result = run(
            raw_only(workflow(json!([step]))),
            json!({"host": feed.host(), "path": "news/today", "url": feed.url("/whole/?x=1")}),
        )
        .await;
        outputs(&result);
        assert_eq!(feed.targets(), vec![expected], "{url}");
    }
}

#[tokio::test]
async fn the_builder_keeps_its_own_refusals_for_a_raw_url() {
    for (path, parameter, detail) in [
        (
            "/items/{id}/x",
            json!({"name": "id", "in": "path", "value": ".."}),
            "path safety policy refuses this request",
        ),
        (
            "/search?x=1",
            json!({"name": "all", "in": "querystring", "value": "a=1"}),
            "already carries a query",
        ),
    ] {
        let feed = Origin::answering(json!({}));
        let step = with(
            raw_step("raw", &feed.url(path)),
            json!({"parameters": [parameter]}),
        );
        let result = run(raw_only(workflow(json!([step]))), json!({})).await;
        let error = failure(&result);
        assert_eq!(error.kind, RuntimeErrorKind::InvalidParameterValue);
        assert!(error.message.contains(detail), "{error}");
        assert!(feed.requests().is_empty());
    }
}

#[tokio::test]
async fn a_querystring_on_a_returned_signed_url_is_refused_without_its_values() {
    let feed = Origin::answering(json!({}));
    let api = Origin::answering(json!({"next": feed.url("/signed?sig=s3cret&expires=9731&bare")}));
    let produce = with(
        raw_step("produce", &api.url("/start")),
        json!({"outputs": {"next": "$response.body#/next"}}),
    );
    let follow = with(
        raw_step("follow", "$steps.produce.outputs.next"),
        json!({"parameters": [{"name": "all", "in": "querystring", "value": "a=1"}]}),
    );

    let result = run(raw_only(workflow(json!([produce, follow]))), json!({})).await;

    let error = failure(&result);
    assert_eq!(error.kind, RuntimeErrorKind::InvalidParameterValue);
    assert!(
        error
            .message
            .contains("already carries a query (parameters: \"sig\", \"expires\");"),
        "{error}"
    );
    for value in ["s3cret", "9731", "bare"] {
        assert!(!error.message.contains(value), "{error}");
    }
    assert_eq!(api.targets(), vec!["/start"]);
    assert!(feed.requests().is_empty());
}

#[tokio::test]
async fn method_headers_cookie_body_and_ambient_values_arrive() {
    let feed = Origin::answering(json!({}));
    let step = json!({
        "stepId": "raw",
        "x-operation": {"method": "post", "url": feed.url("/submit")},
        "parameters": [
            {"name": "X-Step", "in": "header", "value": "step"},
            {"name": "sid", "in": "cookie", "value": "$inputs.sid"}
        ],
        "requestBody": {"contentType": "application/json", "payload": {"title": "$inputs.title"}}
    });
    let mut document = workflow(json!([step]));
    document["parameters"] = json!([{"name": "X-Workflow", "in": "header", "value": "workflow"}]);
    let mut client = ClientConfig::default();
    client
        .default_headers
        .insert("X-Default".to_string(), "default".to_string());

    let result = run(
        raw_only(document).client_config(client),
        json!({"sid": "abc", "title": "News"}),
    )
    .await;

    outputs(&result);
    let requests = feed.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        (request.method.as_str(), request.url.as_str()),
        ("POST", "/submit")
    );
    for (name, value) in [
        ("X-Step", "step"),
        ("X-Workflow", "workflow"),
        ("X-Default", "default"),
        ("Cookie", "sid=abc"),
        ("Content-Type", "application/json"),
    ] {
        assert_eq!(
            header_value(&request.headers, name).as_deref(),
            Some(value),
            "{name}"
        );
    }
    assert_eq!(request.body, r#"{"title":"News"}"#);
}

#[tokio::test]
async fn a_returned_url_is_followed_unchanged_after_its_producer() {
    for parallel in [false, true] {
        let query = "/signed/?sig=a%2Fb%3D&k=1&k=2&d=$inputs.x&e={$inputs.x}";
        let feed = Origin::answering(json!({}));
        let api = Origin::answering(json!({"next": feed.url(query)}));
        let produce = with(
            raw_step("produce", &api.url("/start")),
            json!({"outputs": {"next": "$response.body#/next"}}),
        );
        let follow = raw_step("follow", "$steps.produce.outputs.next");
        let steps = if parallel {
            json!([follow, produce])
        } else {
            json!([produce, follow])
        };

        let result = run(
            raw_only(workflow(steps)).parallel(parallel),
            json!({"x": "evaluated"}),
        )
        .await;

        outputs(&result);
        assert!(result.sequential_fallbacks().is_empty());
        assert_eq!(api.targets(), vec!["/start"]);
        assert_eq!(feed.targets(), vec![query], "parallel {parallel}");
    }
}

#[tokio::test]
async fn an_interpolated_step_reference_orders_parallel_steps() {
    let feed = Origin::answering(json!({"id": "7"}));
    let follow = raw_step("follow", &feed.url("/items/{$steps.produce.outputs.id}/"));
    let produce = with(
        raw_step("produce", &feed.url("/start")),
        json!({"outputs": {"id": "$response.body#/id"}}),
    );
    let result = run(
        raw_only(workflow(json!([follow, produce]))).parallel(true),
        json!({}),
    )
    .await;
    outputs(&result);
    assert_eq!(feed.targets(), vec!["/start", "/items/7/"]);
}

async fn assert_refused_before_dispatch(target: Value, next: Value, detail: &str) {
    let feed = Origin::answering(json!({}));
    let api = Origin::answering(json!({}));
    let next = match next {
        Value::String(text) => Value::String(text.replace("{feed}", &feed.server.base_url)),
        other => other,
    };
    let raw = json!({"stepId": "raw", "x-operation": target});
    let never = raw_step("never", &feed.url("/never"));

    let result = run(
        raw_only(workflow(json!([raw.clone(), never.clone()]))),
        json!({"next": next.clone()}),
    )
    .await;
    let error = failure(&result);
    assert_eq!(error.kind, RuntimeErrorKind::InvalidXOperation, "{error}");
    assert_eq!(error.code(), "RUNTIME_INVALID_X_OPERATION");
    assert!(error.message.contains("\"raw\""), "{error}");
    assert!(error.message.contains(detail), "{error}");
    assert!(!error.message.contains("s3cret"), "{error}");
    assert!(feed.requests().is_empty());

    let routed = with(
        raw,
        json!({"onFailure": [{"name": "recover", "type": "goto", "stepId": "recover"}]}),
    );
    let recover = raw_step("recover", &api.url("/recover"));
    let result = run(
        raw_only(workflow(json!([routed, never, recover]))),
        json!({"next": next}),
    )
    .await;
    outputs(&result);
    assert!(feed.requests().is_empty());
    assert_eq!(api.targets(), vec!["/recover"]);
}

#[tokio::test]
async fn a_malformed_target_is_refused_before_dispatch() {
    let url = "http://user:s3cret@feed.test/x?api_key=s3cret&page=1";
    let shown = "x-operation.url \"http://[REDACTED]@feed.test/x?api_key=[REDACTED]&page=1\": ";
    for (target, defect) in [
        (json!({"url": url}), "x-operation.method is required"),
        (
            json!({"method": "GE T", "url": url}),
            "x-operation.method must be an HTTP method token",
        ),
        (
            json!({"method": "GET", "url": url, "body": 1}),
            "x-operation has unsupported field \"body\"; only method and url are allowed",
        ),
    ] {
        let message = format!("step \"raw\": {shown}{defect}; request not sent");
        assert_refused_before_dispatch(target, json!("unused"), &message).await;
    }
    for (target, defect) in [
        (
            Value::Null,
            "x-operation must be a mapping with exactly the fields method and url",
        ),
        (
            json!(format!("GET {url}")),
            "x-operation must be a mapping with exactly the fields method and url",
        ),
        (json!({"method": "GET"}), "x-operation.url is required"),
        (
            json!({"method": "GET", "url": [url]}),
            "x-operation.url must be a non-empty string",
        ),
    ] {
        let message = format!("step \"raw\": {defect}; request not sent");
        assert_refused_before_dispatch(target, json!("unused"), &message).await;
    }
}

#[tokio::test]
async fn a_resolved_url_that_cannot_be_requested_is_refused_before_dispatch() {
    let whole = "$inputs.next";
    let secret_query = "{$inputs.next}/feed?api_key=s3cret&page=1";
    let redacted_query = "\"{$inputs.next}/feed?api_key=[REDACTED]&page=1\"";
    let whole_shown = "\"$inputs.next\"";
    for (url, next, authored, detail) in [
        (whole, json!(7331), whole_shown, "resolved to number"),
        (whole, Value::Null, whole_shown, "resolved to null"),
        (
            whole,
            json!(["{feed}/s3cret"]),
            whole_shown,
            "resolved to array",
        ),
        (whole, json!("/s3cret"), whole_shown, "http:// or https://"),
        (
            whole,
            json!("//s3cret/x"),
            whole_shown,
            "http:// or https://",
        ),
        (
            whole,
            json!(" {feed}/s3cret"),
            whole_shown,
            "http:// or https://",
        ),
        (
            secret_query,
            json!("s3cret"),
            redacted_query,
            "http:// or https://",
        ),
        (
            secret_query,
            json!("ftp://s3cret"),
            redacted_query,
            "http:// or https://",
        ),
        (
            whole,
            json!("http://?s3cret"),
            whole_shown,
            "valid URL with a host",
        ),
        (
            whole,
            json!("http://s3cret:port/"),
            whole_shown,
            "valid URL with a host",
        ),
    ] {
        let target = json!({"method": "GET", "url": url});
        assert_refused_before_dispatch(target.clone(), next.clone(), authored).await;
        assert_refused_before_dispatch(target, next, detail).await;
    }
}

#[tokio::test]
async fn a_url_whose_expression_has_no_value_keeps_the_unresolved_error() {
    for dry_run in [false, true] {
        for rest in ["$inputs.absent", "{feed}/{$inputs.absent}"] {
            let feed = Origin::answering(json!({}));
            let url = rest.replace("{feed}", &feed.server.base_url);
            let result = run(
                raw_only(workflow(json!([raw_step("raw", &url)]))).dry_run(dry_run),
                json!({}),
            )
            .await;
            let error = failure(&result);
            assert_eq!(error.code(), "RUNTIME_UNRESOLVED_REQUEST_VALUE");
            assert!(error.message.contains("x-operation.url"), "{error}");
            assert!(feed.requests().is_empty());
        }
    }
}

#[tokio::test]
async fn an_action_on_a_raw_step_takes_the_message_engine_refusal() {
    for (action, kind) in [
        ("send", RuntimeErrorKind::UnsupportedAsyncApiTransport),
        ("receive", RuntimeErrorKind::MessageTransportConfig),
    ] {
        let feed = Origin::answering(json!({}));
        let step = with(
            raw_step("raw", &feed.url("/feed")),
            json!({"action": action}),
        );
        let result = run(raw_only(workflow(json!([step]))), json!({})).await;
        assert_eq!(failure(&result).kind, kind, "{action}");
        assert!(feed.requests().is_empty());
    }
}

fn producer(feed: &Origin) -> Value {
    with(
        raw_step("produce", &feed.url("/start")),
        json!({"outputs": {
            "next": "$response.body#/next",
            "body": "$response.body",
            "status": "$statusCode"
        }}),
    )
}

async fn preview(feed: &Origin, follower: Value) -> ExecutionResult {
    let result = run(
        raw_only(workflow(json!([producer(feed), follower]))).dry_run(true),
        json!({}),
    )
    .await;
    assert!(feed.requests().is_empty());
    result
}

#[tokio::test]
async fn dry_run_shows_a_direct_skipped_url_as_a_marker_with_its_warning_first() {
    let feed = Origin::answering(json!({}));
    let follower = with(
        raw_step("follow", "$steps.produce.outputs.next"),
        json!({"parameters": [
            {"name": "X-Next", "in": "header", "value": "$steps.produce.outputs.next"},
            {"name": "api_key", "in": "query", "value": "s3cret"}
        ]}),
    );
    let result = preview(&feed, follower).await;
    outputs(&result);

    let requests = result.dry_run_requests();
    let request = planned(&requests, "follow");
    assert_eq!(request.url, format!("{MARKER}?api_key=s3cret"));
    assert_eq!(
        request.warnings,
        ["x-operation.url", "parameters[0](header:X-Next)"].map(|location| format!(
            "dry-run unresolved main/follow/{location}: main/produce.outputs.next depends on \
             $response.body#/next; transport was skipped"
        ))
    );
    assert_eq!(
        redacted_dry_run_request(request.clone()).url,
        format!("{MARKER}?api_key=[REDACTED]")
    );
    assert_eq!(traced_url(&result, "follow"), "?api_key=s3cret");
}

#[tokio::test]
async fn dry_run_suspends_the_non_string_refusal_for_a_skipped_url() {
    for (output, source, sent) in [
        ("body", "%3Cunresolved%3A%24response.body%3E", "{}"),
        ("status", "%3Cunresolved%3A%24statusCode%3E", "200"),
    ] {
        let feed = Origin::answering(json!({}));
        let follower = raw_step("follow", &format!("$steps.produce.outputs.{output}"));
        let result = preview(&feed, follower).await;
        outputs(&result);
        assert_eq!(planned(&result.dry_run_requests(), "follow").url, source);
        assert_eq!(traced_url(&result, "follow"), sent);
    }
}

#[tokio::test]
async fn dry_run_shows_an_interpolated_skipped_url_as_text_without_a_warning() {
    let feed = Origin::answering(json!({}));
    let follower = with(
        raw_step(
            "follow",
            &feed.url("/items/{$steps.produce.outputs.next}/{id}#top"),
        ),
        json!({"parameters": [
            {"name": "id", "in": "path", "value": "a b"},
            {"name": "q", "in": "query", "value": "1"}
        ]}),
    );
    let result = preview(&feed, follower).await;
    outputs(&result);
    let requests = result.dry_run_requests();
    let request = planned(&requests, "follow");
    assert_eq!(request.url, feed.url("/items/null/a%20b?q=1"));
    assert_eq!(request.warnings, Vec::<String>::new());
    assert_eq!(traced_url(&result, "follow"), request.url);
}

#[tokio::test]
async fn dry_run_suspends_the_scheme_rule_for_an_interpolated_skipped_url() {
    let feed = Origin::answering(json!({}));
    let follower = raw_step("follow", "{$steps.produce.outputs.next}/items");
    let result = preview(&feed, follower).await;
    outputs(&result);
    assert_eq!(
        planned(&result.dry_run_requests(), "follow").url,
        "null/items"
    );
}

#[tokio::test]
async fn dry_run_shows_a_skipped_url_with_a_pointer_as_empty() {
    let feed = Origin::answering(json!({}));
    let pointer = "$steps.produce.outputs.body#/links/next";
    let follower = with(
        raw_step("follow", pointer),
        json!({"parameters": [{"name": "X-Next", "in": "header", "value": pointer}]}),
    );
    let result = preview(&feed, follower).await;
    outputs(&result);
    let requests = result.dry_run_requests();
    let request = planned(&requests, "follow");
    assert_eq!(request.url, "");
    assert_eq!(
        request.warnings,
        ["x-operation.url", "parameter \"X-Next\""].map(|site| format!(
            "{site}: {pointer}: JSON Pointer \"/links/next\" did not resolve in value \"body\""
        ))
    );
}

#[tokio::test]
async fn dry_run_keeps_the_admission_check_for_a_partly_skipped_url() {
    let feed = Origin::answering(json!({}));
    let follower = raw_step("follow", "{$steps.produce.outputs.next}/{$inputs.absent}");
    let result = preview(&feed, follower).await;
    assert_eq!(
        failure(&result).kind,
        RuntimeErrorKind::UnresolvedRequestValue
    );
}

#[tokio::test]
async fn dry_run_judges_every_url_that_does_not_read_a_skipped_response() {
    for (url, detail) in [
        ("/feed", "http:// or https://"),
        ("$inputs.number", "resolved to number"),
    ] {
        let result = run(
            raw_only(workflow(json!([raw_step("raw", url)]))).dry_run(true),
            json!({"number": 7}),
        )
        .await;
        let error = failure(&result);
        assert_eq!(error.kind, RuntimeErrorKind::InvalidXOperation, "{error}");
        assert!(error.message.contains(detail), "{error}");
        assert!(result.dry_run_requests().is_empty());
    }
}

#[tokio::test]
async fn dry_run_judges_a_url_relayed_through_another_steps_url_output() {
    let feed = Origin::answering(json!({}));
    let relay = with(
        raw_step("relay", "$steps.produce.outputs.next"),
        json!({"outputs": {"url": "$url"}}),
    );
    let follow = raw_step("follow", "$steps.relay.outputs.url");
    let result = run(
        raw_only(workflow(json!([producer(&feed), relay, follow]))).dry_run(true),
        json!({}),
    )
    .await;
    assert_eq!(failure(&result).kind, RuntimeErrorKind::InvalidXOperation);
    assert_eq!(result.dry_run_requests().len(), 2);
    assert!(feed.requests().is_empty());
}

fn documented(api: &Origin, steps: Value) -> EngineBuilder {
    let spec: ArazzoSpec = serde_json::from_value(json!({
        "arazzo": "1.1.0",
        "info": {"title": "mixed", "version": "1"},
        "sourceDescriptions": [
            {"name": "api", "url": "https://fixture.invalid/api.json", "type": "openapi"}
        ],
        "workflows": [workflow(steps)]
    }))
    .unwrap_or_else(|error| panic!("spec: {error}"));
    let openapi = json!({
        "openapi": "3.2.0",
        "$self": "https://fixture.invalid/api.json",
        "info": {"title": "api", "version": "1"},
        "servers": [{"url": api.server.base_url}],
        "paths": {"/submit": {"post": {
            "operationId": "submit",
            "responses": {"200": {"description": "ok"}}
        }}}
    });
    EngineBuilder::new(spec).openapi_spec(openapi.to_string().into_bytes(), None)
}

#[tokio::test]
async fn a_raw_step_feeds_a_documented_operation() {
    let feed = Origin::answering(json!({"title": "News"}));
    let api = Origin::answering(json!({}));
    let steps = json!([
        with(
            raw_step("raw", &feed.url("/feed")),
            json!({"outputs": {"title": "$response.body#/title"}}),
        ),
        {
            "stepId": "submit",
            "operationId": "submit",
            "requestBody": {
                "contentType": "application/json",
                "payload": {"title": "$steps.raw.outputs.title"}
            }
        }
    ]);
    let result = run(documented(&api, steps), json!({})).await;
    outputs(&result);
    assert_eq!(feed.targets(), vec!["/feed"]);
    let submitted = api.requests();
    assert_eq!(submitted.len(), 1);
    assert_eq!(
        (submitted[0].method.as_str(), submitted[0].url.as_str()),
        ("POST", "/submit")
    );
    assert_eq!(submitted[0].body, r#"{"title":"News"}"#);
}

#[tokio::test]
async fn a_recorded_raw_step_replays_and_a_different_url_does_not() {
    let feed = Origin::answering(json!({"title": "News"}));
    let document = |path: &str| {
        let mut document = workflow(json!([with(
            raw_step("raw", &feed.url(path)),
            json!({"outputs": {"title": "$response.body#/title"}}),
        )]));
        document["outputs"] = json!({"title": "$steps.raw.outputs.title"});
        document
    };
    let recorded = run(raw_only(document("/feed?x=1")), json!({})).await;
    assert_eq!(outputs(&recorded)["title"], "News");
    let steps = recorded
        .trace_steps()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].kind, "http");
    assert_eq!(steps[0].operation_path, "");
    assert_eq!(feed.requests().len(), 1);

    let replayed = run(
        raw_only(document("/feed?x=1")).replay_trace_steps(steps.clone()),
        json!({}),
    )
    .await;
    assert_eq!(outputs(&replayed)["title"], "News");

    let mismatched = run(
        raw_only(document("/other")).replay_trace_steps(steps),
        json!({}),
    )
    .await;
    assert_eq!(
        failure(&mismatched).kind,
        RuntimeErrorKind::ReplayRequestMismatch
    );
    assert_eq!(feed.requests().len(), 1);
}

fn credentials() -> ClientConfig {
    let mut client = ClientConfig::default();
    for (name, value) in [("Authorization", "Bearer s3cret"), ("X-Tenant", "acme")] {
        client
            .default_headers
            .insert(name.to_string(), value.to_string());
    }
    client
}

fn last_request(origin: &Origin) -> RecordedRequest {
    origin
        .requests()
        .pop()
        .unwrap_or_else(|| panic!("no request reached {}", origin.server.base_url))
}

fn assert_default_headers(request: &RecordedRequest, sent: bool, case: &str) {
    let authorization = header_value(&request.headers, "Authorization");
    let tenant = header_value(&request.headers, "X-Tenant");
    assert_eq!(
        authorization.as_deref() == Some("Bearer s3cret"),
        sent,
        "{case}: {request:?}"
    );
    assert_eq!(
        tenant.as_deref(),
        sent.then_some("acme"),
        "{case}: {request:?}"
    );
    assert_eq!(
        header_value(&request.headers, "User-Agent").as_deref(),
        Some("arazzo-cli/0.1"),
        "{case}"
    );
}

fn transport_warnings(result: &ExecutionResult) -> Vec<&TransportWarning> {
    result
        .events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::TransportWarning(warning) => Some(warning),
            _ => None,
        })
        .collect()
}

fn warning_kinds(result: &ExecutionResult) -> Vec<TransportWarningKind> {
    transport_warnings(result)
        .iter()
        .map(|warning| warning.kind)
        .collect()
}

#[tokio::test]
async fn default_headers_reach_only_the_origin_the_url_text_names() {
    for (url, target, sent) in [
        ("{feed}/plain", "/plain", true),
        ("{feed}/items/{$steps.produce.outputs.id}", "/items/7", true),
        (
            "{feed}/search?q={$steps.produce.outputs.id}",
            "/search?q=7",
            true,
        ),
        ("{feed}/items/{id}", "/items/7", true),
        ("$steps.produce.outputs.next", "/next", false),
        ("{$steps.produce.outputs.next}", "/next", false),
        (
            "http://127.0.0.1:{$steps.produce.outputs.port}/port",
            "/port",
            false,
        ),
        ("http://127.0.0.1:{port}/port", "/port", false),
        ("{api}{$steps.produce.outputs.authority}", "/moved", false),
    ] {
        let feed = Origin::answering(json!({}));
        let port = feed.host().trim_start_matches("127.0.0.1:");
        let api = Origin::answering(json!({
            "id": "7",
            "next": feed.url("/next"),
            "port": port,
            "authority": format!("@{}/moved", feed.host())
        }));
        let produce = with(
            raw_step("produce", &api.url("/start")),
            json!({"outputs": {
                "id": "$response.body#/id",
                "next": "$response.body#/next",
                "port": "$response.body#/port",
                "authority": "$response.body#/authority"
            }}),
        );
        let authored = url
            .replace("{feed}", &feed.server.base_url)
            .replace("{api}", &api.server.base_url);
        let follow = with(
            raw_step("follow", &authored),
            json!({"parameters": [
                {"name": "id", "in": "path", "value": "$steps.produce.outputs.id"},
                {"name": "port", "in": "path", "value": "$steps.produce.outputs.port"}
            ]}),
        );
        let result = run(
            raw_only(workflow(json!([produce, follow]))).client_config(credentials()),
            json!({}),
        )
        .await;

        outputs(&result);
        assert_eq!(api.targets(), vec!["/start"], "{url}");
        assert_default_headers(&last_request(&api), true, url);
        assert_eq!(feed.targets(), vec![target], "{url}");
        assert_default_headers(&last_request(&feed), sent, url);
        let expected = if sent {
            Vec::new()
        } else {
            vec![TransportWarningKind::DefaultHeadersWithheld]
        };
        assert_eq!(warning_kinds(&result), expected, "{url}");
    }
}

#[tokio::test]
async fn a_returned_url_on_its_own_origin_carries_only_the_headers_the_document_declares() {
    let api = Origin::linking_to_itself();
    let produce = with(
        raw_step("produce", &api.url("/start")),
        json!({"outputs": {"next": "$response.body#/next"}}),
    );
    let follow = with(
        raw_step("follow", "$steps.produce.outputs.next"),
        json!({"parameters": [
            {"name": "Authorization", "in": "header", "value": "Bearer step"},
            {"name": "sid", "in": "cookie", "value": "abc"}
        ]}),
    );
    let mut document = workflow(json!([produce, follow]));
    document["parameters"] = json!([{"name": "X-Workflow", "in": "header", "value": "workflow"}]);
    let mut client = credentials();
    client.default_headers.remove("User-Agent");
    client
        .default_headers
        .insert("user-agent".to_string(), "custom/1".to_string());

    let result = run(raw_only(document).client_config(client), json!({})).await;

    outputs(&result);
    let requests = api.requests();
    assert_eq!(api.targets(), vec!["/start", "/next"]);
    for (request, authorization, tenant, cookie) in [
        (&requests[0], "Bearer s3cret", Some("acme"), None),
        (&requests[1], "Bearer step", None, Some("sid=abc")),
    ] {
        for (name, value) in [
            ("Authorization", Some(authorization)),
            ("X-Tenant", tenant),
            ("Cookie", cookie),
            ("X-Workflow", Some("workflow")),
            ("User-Agent", Some("custom/1")),
        ] {
            assert_eq!(
                header_value(&request.headers, name).as_deref(),
                value,
                "{name}: {request:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_input_names_the_origin_only_in_the_workflow_the_caller_ran() {
    for nested in [false, true] {
        let feed = Origin::answering(json!({}));
        let steps = json!([
            raw_step("base", "{$inputs.base}/items"),
            raw_step("whole", "$inputs.url"),
            raw_step("literal", &feed.url("/literal"))
        ]);
        let document = if nested {
            json!([
                workflow(json!([{
                    "stepId": "call",
                    "workflowId": "child",
                    "parameters": [
                        {"name": "base", "value": "$inputs.base"},
                        {"name": "url", "value": "$inputs.url"}
                    ]
                }])),
                {"workflowId": "child", "steps": steps}
            ])
        } else {
            json!([workflow(steps)])
        };
        let result = run(
            raw_only_workflows(document).client_config(credentials()),
            json!({"base": feed.server.base_url, "url": feed.url("/whole")}),
        )
        .await;

        outputs(&result);
        assert_eq!(feed.targets(), vec!["/items", "/whole", "/literal"]);
        for (request, sent) in feed.requests().iter().zip([!nested, !nested, true]) {
            assert_default_headers(request, sent, &format!("nested {nested}"));
        }
    }
}

#[tokio::test]
async fn an_input_that_is_not_a_string_names_no_origin() {
    let feed = Origin::answering(json!({}));
    let port = feed.host().trim_start_matches("127.0.0.1:");
    let number: u16 = port.parse().unwrap_or_else(|error| panic!("port: {error}"));
    for (value, sent) in [(json!(port), true), (json!(number), false)] {
        let step = raw_step("raw", "http://127.0.0.1:{$inputs.port}/x");
        let result = run(
            raw_only(workflow(json!([step]))).client_config(credentials()),
            json!({"port": value.clone()}),
        )
        .await;
        outputs(&result);
        assert_default_headers(&last_request(&feed), sent, &value.to_string());
    }
}

#[tokio::test]
async fn withheld_headers_are_reported_once_per_host_without_values() {
    let feed = Origin::answering(json!({}));
    let next = feed
        .url("/signed?sig=s3cret")
        .replace("http://", "http://user:hidden@");
    let api = Origin::answering(json!({"next": next}));
    let steps = json!([
        with(
            raw_step("produce", &api.url("/start")),
            json!({"outputs": {"next": "$response.body#/next"}}),
        ),
        raw_step("follow", "$steps.produce.outputs.next"),
        raw_step("again", "$steps.produce.outputs.next")
    ]);

    let result = run(
        raw_only(workflow(steps.clone())).client_config(credentials()),
        json!({}),
    )
    .await;
    outputs(&result);
    assert_eq!(feed.requests().len(), 2);
    let warnings = transport_warnings(&result);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(
        warnings[0].kind,
        TransportWarningKind::DefaultHeadersWithheld
    );
    assert_eq!(warnings[0].hosts, vec!["127.0.0.1"]);
    assert_eq!(
        warnings[0].message,
        "default headers (\"Authorization\", \"X-Tenant\") not sent to \"127.0.0.1\": step \
         \"follow\" does not name that host in literal url text or an input of the top-level \
         workflow; declare an in: header parameter on the step to send one"
    );
    for record in result.trace_steps() {
        assert_eq!(record.warnings, Vec::<String>::new());
    }

    for (client, dry_run) in [(ClientConfig::default(), false), (credentials(), true)] {
        let result = run(
            raw_only(workflow(steps.clone()))
                .client_config(client)
                .dry_run(dry_run),
            json!({}),
        )
        .await;
        outputs(&result);
        assert_eq!(warning_kinds(&result), [], "dry run {dry_run}");
    }
}

#[tokio::test]
async fn a_default_header_the_step_sends_itself_is_not_reported() {
    let own = |names: &[&str]| {
        let parameters: Vec<Value> = names
            .iter()
            .map(|name| json!({"name": name, "in": "header", "value": "own"}))
            .collect();
        json!({ "parameters": parameters })
    };
    for (follow, names, step) in [
        (
            vec![
                ("both", own(&["authorization", "x-tenant"])),
                ("bare", own(&[])),
            ],
            "\"Authorization\", \"X-Tenant\"",
            "bare",
        ),
        (
            vec![("one", own(&["authorization"]))],
            "\"X-Tenant\"",
            "one",
        ),
    ] {
        let feed = Origin::answering(json!({}));
        let api = Origin::answering(json!({"next": feed.url("/next")}));
        let mut steps = vec![with(
            raw_step("produce", &api.url("/start")),
            json!({"outputs": {"next": "$response.body#/next"}}),
        )];
        steps.extend(
            follow
                .into_iter()
                .map(|(id, fields)| with(raw_step(id, "$steps.produce.outputs.next"), fields)),
        );

        let result = run(
            raw_only(workflow(json!(steps))).client_config(credentials()),
            json!({}),
        )
        .await;

        outputs(&result);
        assert_eq!(
            header_value(&feed.requests()[0].headers, "Authorization").as_deref(),
            Some("own"),
            "{step}"
        );
        let warnings = transport_warnings(&result);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].message,
            format!(
                "default headers ({names}) not sent to \"127.0.0.1\": step \"{step}\" does not \
                 name that host in literal url text or an input of the top-level workflow; \
                 declare an in: header parameter on the step to send one"
            )
        );
    }
}

#[tokio::test]
async fn the_cleartext_warning_ignores_default_headers_that_were_withheld() {
    use TransportWarningKind::{CleartextCredentials, DefaultHeadersWithheld};

    let api = Origin::answering(json!({"next": "http://192.0.2.1/x"}));
    let own = json!([{"name": "Authorization", "in": "header", "value": "Bearer step"}]);
    for (url, parameters, expected) in [
        (
            "$steps.produce.outputs.next",
            json!([]),
            vec![DefaultHeadersWithheld],
        ),
        (
            "$steps.produce.outputs.next",
            own,
            vec![CleartextCredentials, DefaultHeadersWithheld],
        ),
        ("http://192.0.2.1/x", json!([]), vec![CleartextCredentials]),
    ] {
        let produce = with(
            raw_step("produce", &api.url("/start")),
            json!({"outputs": {"next": "$response.body#/next"}}),
        );
        let follow = with(raw_step("follow", url), json!({"parameters": parameters}));
        let result = run(
            raw_only(workflow(json!([produce, follow]))).client_config(ClientConfig {
                timeout: Duration::from_millis(250),
                ..credentials()
            }),
            json!({}),
        )
        .await;
        failure(&result);
        assert_eq!(warning_kinds(&result), expected, "{url}");
    }
}

#[tokio::test]
async fn documented_operations_keep_default_headers_beside_a_raw_step_that_loses_them() {
    let feed = Origin::answering(json!({}));
    let api = Origin::answering(json!({"next": feed.url("/next")}));
    let by_id = json!({
        "stepId": "byId",
        "operationId": "submit",
        "outputs": {"next": "$response.body#/next"}
    });
    let by_path = json!({
        "stepId": "byPath",
        "operationPath": "{$sourceDescriptions.api.url}#/paths/~1submit/post"
    });
    let follow = raw_step("follow", "$steps.byId.outputs.next");

    let result = run(
        documented(&api, json!([by_id, follow, by_path])).client_config(credentials()),
        json!({}),
    )
    .await;

    outputs(&result);
    assert_eq!(api.targets(), vec!["/submit", "/submit"]);
    for request in api.requests() {
        assert_default_headers(&request, true, "documented");
    }
    assert_eq!(feed.targets(), vec!["/next"]);
    assert_default_headers(&last_request(&feed), false, "raw");
}
