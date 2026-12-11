mod common;

use arazzo_runtime::RuntimeErrorKind;
use arazzo_spec::{ActionType, OnAction, Step, StepTarget, Workflow};
use common::*;
use std::collections::BTreeMap;

#[tokio::test]
async fn selected_step_cycle_is_an_error() {
    let server = start_server(|_, _, _, _| MockHttpResponse::json(200, "{}"));
    let spec = make_spec(vec![Workflow {
        workflow_id: "loop".into(),
        steps: vec![Step {
            step_id: "again".into(),
            target: Some(StepTarget::OperationPath(
                "{$sourceDescriptions.test.url}#/paths/~1ping/get".into(),
            )),
            success_criteria: success_200(),
            on_success: vec![OnAction {
                name: "repeat".into(),
                type_: Some(ActionType::Goto),
                step_id: "again".into(),
                ..OnAction::default()
            }],
            ..Step::default()
        }],
        ..Workflow::default()
    }]);
    let engine = new_test_engine(&server.base_url, spec);
    for isolated in [false, true] {
        let result = engine
            .execute_step("loop", "again", BTreeMap::new(), isolated)
            .collect()
            .await;
        assert!(
            matches!(result.outputs, Err(err) if err.kind == RuntimeErrorKind::IterationLimitExceeded)
        );
    }
}
