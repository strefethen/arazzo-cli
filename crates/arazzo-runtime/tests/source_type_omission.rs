mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use arazzo_runtime::{EngineBuilder, ExecutionResult, RuntimeErrorKind};
use arazzo_spec::{ArazzoSpec, SourceDescription, Step, StepAction, StepTarget, Workflow};
use common::{
    fixture_openapi, logged_requests, new_request_log, record_request, start_server, success_200,
    MockHttpResponse, RequestLog, TestServer,
};
use serde_json::json;

fn recording_server() -> (TestServer, RequestLog) {
    let log = new_request_log();
    let sink = Arc::clone(&log);
    let server = start_server(move |method, url, headers, body| {
        record_request(&sink, &method, &url, &headers, &body);
        MockHttpResponse::json(200, "{}")
    });
    (server, log)
}

fn spec(source_url: &str, steps: Vec<Step>, outputs: &[(&str, &str)]) -> ArazzoSpec {
    ArazzoSpec {
        arazzo: "1.1.0".to_string(),
        source_descriptions: vec![SourceDescription {
            name: "api".to_string(),
            url: source_url.to_string(),
            type_: None,
            ..SourceDescription::default()
        }],
        workflows: vec![Workflow {
            workflow_id: "wf".to_string(),
            steps,
            outputs: outputs
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).into()))
                .collect(),
            ..Workflow::default()
        }],
        ..ArazzoSpec::default()
    }
}

async fn run(spec: ArazzoSpec, openapi: Vec<u8>) -> ExecutionResult {
    let engine = EngineBuilder::new(spec)
        .openapi_spec(openapi, None)
        .build()
        .unwrap_or_else(|error| panic!("building an untyped source: {error}"));
    engine.execute_collect("wf", BTreeMap::new()).await
}

fn step(target: StepTarget) -> Step {
    Step {
        step_id: "call".to_string(),
        target: Some(target),
        success_criteria: success_200(),
        ..Step::default()
    }
}

#[tokio::test]
async fn a_target_that_needs_the_source_kind_fails_before_any_request() {
    let targets = [
        StepTarget::OperationId("$sourceDescriptions.api.getA".to_string()),
        StepTarget::OperationId("getA".to_string()),
        StepTarget::OperationPath("{$sourceDescriptions.api.url}#/paths/~1a/get".to_string()),
    ];
    for target in targets {
        let (server, log) = recording_server();
        let openapi = fixture_openapi(&server.base_url, &server.base_url);
        let result = run(
            spec(&server.base_url, vec![step(target.clone())], &[]),
            openapi,
        )
        .await;

        let error = match result.outputs {
            Ok(outputs) => panic!("{target:?} resolved without a source type: {outputs:?}"),
            Err(error) => error,
        };
        assert_eq!(
            error.kind,
            RuntimeErrorKind::UnsupportedSourceDescriptionType,
            "{target:?}: {error}"
        );
        assert!(error.message.contains("unspecified"), "{error}");
        assert!(logged_requests(&log).is_empty(), "{target:?}");
    }
}

#[tokio::test]
async fn an_asyncapi_step_fails_before_any_io_when_the_source_type_is_omitted() {
    let receive = Step {
        step_id: "await".to_string(),
        target: Some(StepTarget::OperationId(
            "$sourceDescriptions.api.onOrder".to_string(),
        )),
        action: Some(StepAction::Receive),
        ..Step::default()
    };
    let send = Step {
        step_id: "publish".to_string(),
        target: Some(StepTarget::ChannelPath(
            "{$sourceDescriptions.api.url}#/channels/orders".to_string(),
        )),
        action: Some(StepAction::Send),
        ..Step::default()
    };
    for (target, refusal) in [
        (receive, "has an unspecified type"),
        (send, "send steps are not supported"),
    ] {
        let id = target.step_id.clone();
        let failure = match EngineBuilder::new(spec("asyncapi.yaml", vec![target], &[])).build() {
            Ok(engine) => engine
                .execute_collect("wf", BTreeMap::new())
                .await
                .outputs
                .err(),
            Err(error) => Some(error),
        };
        let error = failure.unwrap_or_else(|| panic!("{id} ran against an untyped source"));
        assert!(error.message.contains(refusal), "{id}: {error}");
    }
}

#[tokio::test]
async fn url_handling_that_does_not_need_the_source_kind_still_works() {
    let (server, log) = recording_server();
    let raw = step(StepTarget::XOperation(common::to_yaml(json!({
        "method": "get",
        "url": "{$sourceDescriptions.api.url}/raw"
    }))));
    let result = run(
        spec(
            &server.base_url,
            vec![raw],
            &[
                ("url", "$sourceDescriptions.api.url"),
                ("type", "$sourceDescriptions.api.type"),
            ],
        ),
        fixture_openapi(&server.base_url, &server.base_url),
    )
    .await;

    let warnings = format!("{:?}", result.workflow_output_warnings());
    assert!(warnings.contains("unspecified type"), "{warnings}");
    let outputs = result
        .outputs
        .unwrap_or_else(|error| panic!("raw step: {error}"));
    assert_eq!(outputs.get("url"), Some(&json!(server.base_url)));
    assert_eq!(outputs.get("type"), Some(&json!(null)));
    assert_eq!(
        logged_requests(&log)
            .into_iter()
            .map(|request| request.url)
            .collect::<Vec<_>>(),
        ["/raw"]
    );
}
