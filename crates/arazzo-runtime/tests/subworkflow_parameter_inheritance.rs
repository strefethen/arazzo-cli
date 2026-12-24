//! Workflow Object `parameters` reaching `workflowId` Steps. Arazzo 1.1.0: "A
//! list of parameters that are applicable for all steps described under this
//! workflow. These parameters can be overridden at the step level".

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use arazzo_runtime::{DebugController, Engine, ExecutionResult, RuntimeErrorKind};
use arazzo_spec::{
    ActionType, OnAction, ParamLocation, Parameter, PropertyDef, SchemaObject, Step, StepTarget,
    Workflow,
};
use common::{
    fixture_engine_builder, make_spec_with_base, start_server, success_200, to_yaml,
    MockHttpResponse,
};
use serde_json::{json, Value};

fn parameter(name: &str, in_: Option<ParamLocation>, value: Value) -> Parameter {
    Parameter {
        name: name.to_owned(),
        in_,
        value: to_yaml(value).into(),
        ..Parameter::default()
    }
}

fn input(name: &str, value: Value) -> Parameter {
    parameter(name, None, value)
}

fn call(id: &str, workflow_id: &str, parameters: Vec<Parameter>) -> Step {
    Step {
        step_id: id.to_owned(),
        target: Some(StepTarget::WorkflowId(workflow_id.to_owned())),
        parameters,
        ..Step::default()
    }
}

fn http(id: &str, path: &str, parameters: Vec<Parameter>) -> Step {
    Step {
        step_id: id.to_owned(),
        target: Some(StepTarget::OperationPath(format!(
            "{{$sourceDescriptions.test.url}}#/paths/~1{path}/get"
        ))),
        parameters,
        success_criteria: success_200(),
        ..Step::default()
    }
}

fn echo_child(id: &str, names: &[&str]) -> Workflow {
    Workflow {
        workflow_id: id.to_owned(),
        steps: vec![http("noop", "ok", Vec::new())],
        outputs: names
            .iter()
            .map(|name| ((*name).to_owned(), format!("$inputs.{name}").into()))
            .collect(),
        ..Workflow::default()
    }
}

fn parent(parameters: Vec<Parameter>, steps: Vec<Step>, names: &[&str]) -> Workflow {
    Workflow {
        workflow_id: "parent".to_owned(),
        parameters,
        steps,
        outputs: names
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    format!("$steps.call.outputs.{name}").into(),
                )
            })
            .collect(),
        ..Workflow::default()
    }
}

fn engine(base: &str, workflows: Vec<Workflow>) -> Engine {
    fixture_engine_builder(make_spec_with_base(base, workflows))
        .trace(true)
        .build()
        .unwrap_or_else(|error| panic!("build fixture: {error}"))
}

fn ok_server() -> common::TestServer {
    start_server(|_, _, _, _| MockHttpResponse::json(200, "{}"))
}

fn outputs(result: &ExecutionResult) -> &BTreeMap<String, Value> {
    result
        .outputs
        .as_ref()
        .unwrap_or_else(|error| panic!("expected success: {error}"))
}

fn step_warnings(result: &ExecutionResult, step_id: &str) -> Vec<String> {
    result
        .trace_steps()
        .into_iter()
        .filter(|record| record.step_id == step_id)
        .flat_map(|record| record.warnings.clone())
        .collect()
}

fn expected(entries: &[(&str, Value)]) -> BTreeMap<String, Value> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

#[tokio::test]
async fn child_receives_inherited_values_exact_overrides_and_nonmatching_declarations() {
    let server = ok_server();
    let names = ["scalar", "object", "kept", "replaced", "Replaced", "own"];
    let engine = engine(
        &server.base_url,
        vec![
            parent(
                vec![
                    input("scalar", json!("$inputs.number")),
                    input("object", json!({"region": "us", "tags": [1, 2]})),
                    input("kept", json!("inherited")),
                    input("replaced", json!("inherited")),
                    input("Replaced", json!("other-case")),
                ],
                vec![call(
                    "call",
                    "child",
                    vec![input("replaced", json!("step")), input("own", json!(true))],
                )],
                &names,
            ),
            echo_child("child", &names),
        ],
    );
    let result = engine
        .execute_collect("parent", expected(&[("number", json!(42))]))
        .await;

    assert_eq!(
        outputs(&result),
        &expected(&[
            ("scalar", json!(42)),
            ("object", json!({"region": "us", "tags": [1, 2]})),
            ("kept", json!("inherited")),
            ("replaced", json!("step")),
            ("Replaced", json!("other-case")),
            ("own", json!(true)),
        ])
    );
}

#[tokio::test]
async fn last_effective_declaration_with_a_matching_name_wins_after_every_one_is_evaluated() {
    let server = ok_server();
    let names = ["across", "step_wins"];
    let engine = engine(
        &server.base_url,
        vec![
            parent(
                vec![
                    parameter(
                        "across",
                        Some(ParamLocation::Query),
                        json!("$inputs.absent"),
                    ),
                    parameter(
                        "across",
                        Some(ParamLocation::Header),
                        json!("$inputs.missing"),
                    ),
                    parameter("across", Some(ParamLocation::Cookie), json!("third")),
                    parameter(
                        "step_wins",
                        Some(ParamLocation::Query),
                        json!("$inputs.gone"),
                    ),
                ],
                vec![call(
                    "call",
                    "child",
                    vec![parameter(
                        "step_wins",
                        Some(ParamLocation::Header),
                        json!("step"),
                    )],
                )],
                &names,
            ),
            echo_child("child", &names),
        ],
    );
    let result = engine.execute_collect("parent", BTreeMap::new()).await;

    assert_eq!(
        outputs(&result),
        &expected(&[("across", json!("third")), ("step_wins", json!("step"))])
    );
    let warnings = step_warnings(&result, "call");
    for index in [0, 1, 3] {
        let prefix = format!("parameters[{index}].value: ");
        assert!(
            warnings.iter().any(|warning| warning.starts_with(&prefix)),
            "declaration {index} was not evaluated: {warnings:?}"
        );
    }
}

#[tokio::test]
async fn direct_model_duplicates_stay_defensive() {
    let server = ok_server();
    let names = ["inherited_twice", "overridden"];
    let engine = engine(
        &server.base_url,
        vec![
            parent(
                vec![
                    input("inherited_twice", json!("first")),
                    input("inherited_twice", json!("second")),
                    input("overridden", json!("$inputs.never_evaluated")),
                ],
                vec![call(
                    "call",
                    "child",
                    vec![
                        input("overridden", json!("a")),
                        input("overridden", json!("b")),
                    ],
                )],
                &names,
            ),
            echo_child("child", &names),
        ],
    );
    let result = engine.execute_collect("parent", BTreeMap::new()).await;

    assert_eq!(
        outputs(&result),
        &expected(&[
            ("inherited_twice", json!("second")),
            ("overridden", json!("b"))
        ])
    );
    assert!(step_warnings(&result, "call").is_empty());
}

#[tokio::test]
async fn inherited_value_satisfies_a_required_child_input_and_its_absence_still_fails() {
    let server = ok_server();
    let mut child = echo_child("child", &["needed"]);
    child.inputs = Some(SchemaObject {
        properties: BTreeMap::from([("needed".to_owned(), PropertyDef::default())]),
        required: vec!["needed".to_owned()],
        ..SchemaObject::default()
    });

    let strict = |parameters: Vec<Parameter>| {
        fixture_engine_builder(make_spec_with_base(
            &server.base_url,
            vec![
                parent(
                    parameters,
                    vec![call("call", "child", Vec::new())],
                    &["needed"],
                ),
                child.clone(),
            ],
        ))
        .strict_inputs(true)
        .build()
        .unwrap_or_else(|error| panic!("build strict fixture: {error}"))
    };

    let supplied = strict(vec![input("needed", json!("yes"))])
        .execute_collect("parent", BTreeMap::new())
        .await;
    assert_eq!(outputs(&supplied), &expected(&[("needed", json!("yes"))]));

    let missing = strict(Vec::new())
        .execute_collect("parent", BTreeMap::new())
        .await;
    let error = match missing.outputs {
        Ok(outputs) => panic!("expected a missing input failure, got {outputs:?}"),
        Err(error) => error,
    };
    assert_eq!(error.kind, RuntimeErrorKind::SubWorkflowFailed);
    assert!(error.message.contains("needed"), "{}", error.message);
}

#[tokio::test]
async fn each_nesting_level_passes_its_own_workflow_parameters() {
    let server = ok_server();
    let mut middle = parent(
        vec![input("relayed", json!("$inputs.outer"))],
        vec![call("call", "leaf", Vec::new())],
        &["relayed"],
    );
    middle.workflow_id = "middle".to_owned();
    let engine = engine(
        &server.base_url,
        vec![
            parent(
                vec![input("outer", json!("from-root"))],
                vec![call("call", "middle", Vec::new())],
                &["relayed"],
            ),
            middle,
            echo_child("leaf", &["relayed"]),
        ],
    );
    let result = engine.execute_collect("parent", BTreeMap::new()).await;

    assert_eq!(
        outputs(&result),
        &expected(&[("relayed", json!("from-root"))])
    );
}

fn recording_server(fail_first_flaky: bool) -> (common::TestServer, common::RequestLog) {
    let log = common::new_request_log();
    let sink = Arc::clone(&log);
    let flaky_seen = std::sync::atomic::AtomicBool::new(!fail_first_flaky);
    let server = start_server(move |method, url, headers, body| {
        let first_flaky =
            url.starts_with("/s5") && !flaky_seen.swap(true, std::sync::atomic::Ordering::SeqCst);
        common::record_request(&sink, &method, &url, &headers, &body);
        MockHttpResponse::json(if first_flaky { 500 } else { 200 }, "{}")
    });
    (server, log)
}

fn urls(log: &common::RequestLog) -> Vec<String> {
    common::logged_requests(log)
        .into_iter()
        .map(|request| request.url)
        .collect()
}

fn delivering_child() -> Workflow {
    let mut query = parameter("tenant", Some(ParamLocation::Query), Value::Null);
    query.value = to_yaml(json!("$inputs.tenant")).into();
    Workflow {
        workflow_id: "child".to_owned(),
        steps: vec![http("send", "ok", vec![query])],
        ..Workflow::default()
    }
}

fn inheriting_parent(steps: Vec<Step>) -> Workflow {
    Workflow {
        workflow_id: "parent".to_owned(),
        parameters: vec![input("tenant", json!("acme"))],
        steps,
        ..Workflow::default()
    }
}

#[tokio::test]
async fn sequential_single_step_and_debugged_execution_deliver_the_same_inputs() {
    for mode in ["sequential", "single-step", "debugger"] {
        let (server, log) = recording_server(false);
        let spec = make_spec_with_base(
            &server.base_url,
            vec![
                inheriting_parent(vec![call("call", "child", Vec::new())]),
                delivering_child(),
            ],
        );
        let builder = fixture_engine_builder(spec);
        let builder = if mode == "debugger" {
            builder.debug_controller(Arc::new(DebugController::new()))
        } else {
            builder
        };
        let engine = builder
            .build()
            .unwrap_or_else(|error| panic!("build {mode}: {error}"));
        let result = if mode == "single-step" {
            engine
                .execute_step("parent", "call", BTreeMap::new(), false)
                .collect()
                .await
        } else {
            engine.execute_collect("parent", BTreeMap::new()).await
        };

        outputs(&result);
        assert_eq!(urls(&log), ["/ok?tenant=acme"], "{mode}");
    }
}

#[tokio::test]
async fn a_retry_reference_to_a_workflow_step_delivers_inherited_inputs() {
    let (server, log) = recording_server(true);
    let mut flaky = http("flaky", "s5", Vec::new());
    flaky.on_failure = vec![OnAction {
        type_: Some(ActionType::Retry),
        step_id: "call".to_owned(),
        retry_limit: Some(1),
        ..OnAction::default()
    }];
    let mut workflow = inheriting_parent(vec![flaky, call("call", "child", Vec::new())]);
    workflow.parameters = vec![parameter(
        "tenant",
        Some(ParamLocation::Query),
        json!("acme"),
    )];
    let engine = engine(&server.base_url, vec![workflow, delivering_child()]);
    let result = engine.execute_collect("parent", BTreeMap::new()).await;

    outputs(&result);
    assert_eq!(
        urls(&log),
        [
            "/s5?tenant=acme",
            "/ok?tenant=acme",
            "/s5?tenant=acme",
            "/ok?tenant=acme"
        ]
    );
}

#[tokio::test]
async fn operation_steps_keep_their_effective_requests_in_every_scheduler() {
    let parameters = vec![
        parameter("shared", Some(ParamLocation::Query), json!("inherited")),
        parameter("replaced", Some(ParamLocation::Query), json!("inherited")),
        parameter("X-Tenant", Some(ParamLocation::Header), json!("acme")),
    ];
    let steps = vec![
        http(
            "one",
            "a",
            vec![parameter(
                "replaced",
                Some(ParamLocation::Query),
                json!("step"),
            )],
        ),
        http("two", "b", Vec::new()),
    ];
    for parallel in [false, true] {
        let (server, log) = recording_server(false);
        let spec = make_spec_with_base(
            &server.base_url,
            vec![Workflow {
                workflow_id: "parent".to_owned(),
                parameters: parameters.clone(),
                steps: steps.clone(),
                ..Workflow::default()
            }],
        );
        let engine = fixture_engine_builder(spec)
            .parallel(parallel)
            .build()
            .unwrap_or_else(|error| panic!("build parallel={parallel}: {error}"));
        outputs(&engine.execute_collect("parent", BTreeMap::new()).await);

        let mut requests = common::logged_requests(&log);
        requests.sort_by(|left, right| left.url.cmp(&right.url));
        assert_eq!(
            requests
                .iter()
                .map(|request| request.url.as_str())
                .collect::<Vec<_>>(),
            [
                "/a?shared=inherited&replaced=step",
                "/b?shared=inherited&replaced=inherited"
            ],
            "parallel={parallel}"
        );
        for request in &requests {
            assert_eq!(
                common::header_value(&request.headers, "X-Tenant").as_deref(),
                Some("acme"),
                "parallel={parallel}"
            );
        }
    }
}
