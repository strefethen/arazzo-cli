#![forbid(unsafe_code)]

mod common;

use arazzo_runtime::{
    Engine, EngineEvent, ExecutionObserver, ExecutionResult, ObserverEvent, RuntimeErrorKind,
};
use arazzo_spec::{ActionType, OnAction, Step, StepTarget, Workflow};
use common::{
    fixture_engine_builder, make_spec_with_base, start_server, success_200, MockHttpResponse,
    TestServer,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const WORKFLOW_ID: &str = "wf";

#[derive(Default)]
struct EveryEvent {
    events: Mutex<Vec<ObserverEvent>>,
}

impl ExecutionObserver for EveryEvent {
    fn on_event(&self, event: &ObserverEvent) {
        self.events
            .lock()
            .unwrap_or_else(|err| panic!("observer lock: {err}"))
            .push(event.clone());
    }
}

fn server(status: u16) -> TestServer {
    start_server(move |_method, _url, _headers, _body| MockHttpResponse::json(status, "{}"))
}

fn step(step_id: &str) -> Step {
    Step {
        step_id: step_id.to_string(),
        target: Some(StepTarget::OperationPath(
            "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
        )),
        success_criteria: success_200(),
        ..Step::default()
    }
}

async fn run(base_url: &str, steps: Vec<Step>, parallel: bool) -> (ExecutionResult, Vec<String>) {
    let observer = Arc::new(EveryEvent::default());
    let spec = make_spec_with_base(
        base_url,
        vec![Workflow {
            workflow_id: WORKFLOW_ID.to_string(),
            steps,
            ..Workflow::default()
        }],
    );
    let engine: Engine = fixture_engine_builder(spec)
        .parallel(parallel)
        .observer(observer.clone())
        .build()
        .unwrap_or_else(|err| panic!("building engine: {err}"));
    let result = engine.execute_collect(WORKFLOW_ID, BTreeMap::new()).await;
    let seen = observer
        .events
        .lock()
        .unwrap_or_else(|err| panic!("observer lock: {err}"));
    let observed = terminal_errors(seen.iter());
    (result, observed)
}

fn terminal_errors<'a>(events: impl Iterator<Item = &'a ObserverEvent>) -> Vec<String> {
    events
        .filter_map(|event| match event {
            ObserverEvent::WorkflowCompleted {
                workflow_id, error, ..
            } => Some(format!("{workflow_id}:{error:?}")),
            _ => None,
        })
        .collect()
}

fn streamed(result: &ExecutionResult) -> Vec<String> {
    terminal_errors(result.events.iter().filter_map(|event| match event {
        EngineEvent::Observer(event) => Some(event),
        _ => None,
    }))
}

fn assert_one_failed_terminal(
    result: &ExecutionResult,
    observed: &[String],
    kind: RuntimeErrorKind,
) {
    let error = match &result.outputs {
        Ok(outputs) => panic!("expected {kind:?}, got outputs {outputs:?}"),
        Err(error) => error,
    };
    assert_eq!(error.kind, kind, "{error}");
    let expected = vec![format!("{WORKFLOW_ID}:{:?}", Some(&error.message))];
    assert_eq!(streamed(result), expected, "stream");
    assert_eq!(observed, expected, "observer");
}

#[tokio::test]
async fn iteration_limit_emits_one_failed_terminal_event() {
    let server = server(500);
    let mut looping = step("s");
    looping.on_failure = vec![OnAction {
        type_: Some(ActionType::Goto),
        step_id: "s".to_string(),
        ..OnAction::default()
    }];

    let (result, observed) = run(&server.base_url, vec![looping], false).await;

    assert_one_failed_terminal(&result, &observed, RuntimeErrorKind::IterationLimitExceeded);
}

#[tokio::test]
async fn parallel_level_planning_failure_emits_one_failed_terminal_event() {
    let server = server(200);
    let mut first = step("first");
    first.depends_on = vec!["second".to_string()];
    let mut second = step("second");
    second.depends_on = vec!["first".to_string()];

    let (result, observed) = run(&server.base_url, vec![first, second], true).await;

    assert_one_failed_terminal(&result, &observed, RuntimeErrorKind::DependencyCycle);
}

#[tokio::test]
async fn success_emits_one_terminal_event_without_an_error() {
    let server = server(200);
    for parallel in [false, true] {
        let (result, observed) = run(&server.base_url, vec![step("s")], parallel).await;

        assert!(result.outputs.is_ok(), "{:?}", result.outputs);
        let expected = vec![format!("{WORKFLOW_ID}:None")];
        assert_eq!(streamed(&result), expected, "parallel={parallel}");
        assert_eq!(observed, expected, "parallel={parallel}");
    }
}

#[tokio::test]
async fn criteria_failure_emits_one_failed_terminal_event() {
    let server = server(500);
    for parallel in [false, true] {
        let (result, observed) = run(&server.base_url, vec![step("s")], parallel).await;

        assert_one_failed_terminal(&result, &observed, RuntimeErrorKind::SuccessCriteriaFailed);
    }
}
