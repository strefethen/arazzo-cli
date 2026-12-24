use std::path::Path;

use arazzo_mcp::{
    handlers,
    state::{LoadedSpec, ServerState},
};
use arazzo_spec::{ArazzoSpec, SourceDescription, SourceType, Step, StepTarget, Workflow};
use serde_json::{json, Value};

fn text(result: &Value) -> &str {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("missing tool text: {result}"))
}

fn payload(result: &Value) -> Value {
    serde_json::from_str(text(result)).unwrap_or_else(|err| panic!("{err}: {result}"))
}

#[test]
fn describe_and_run_select_exact_loaded_file_labels() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let dir = dir.canonicalize().unwrap_or_else(|err| panic!("{err}"));
    let mut state = ServerState::load(&[], Some(vec![dir.to_string_lossy().into_owned()]))
        .unwrap_or_else(|err| panic!("{err}"));
    for (step, operation) in [("read", "listPets"), ("write", "createPet")] {
        state.specs.push(LoadedSpec {
            file_path: dir
                .join(format!("{step}.yaml"))
                .to_string_lossy()
                .into_owned(),
            spec: ArazzoSpec {
                source_descriptions: vec![SourceDescription {
                    name: "pets".into(),
                    url: "petstore.openapi.yaml".into(),
                    type_: Some(SourceType::OpenApi),
                    ..SourceDescription::default()
                }],
                workflows: vec![Workflow {
                    workflow_id: "pets".into(),
                    summary: step.into(),
                    steps: vec![Step {
                        step_id: step.into(),
                        target: Some(StepTarget::OperationId(operation.into())),
                        ..Step::default()
                    }],
                    ..Workflow::default()
                }],
                ..ArazzoSpec::default()
            },
        });
    }

    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|err| panic!("{err}"));
    let listed = handlers::list_workflows(&state).unwrap_or_else(|err| panic!("{err}"));
    let listed = payload(&listed);
    for (index, (step, method)) in [("read", "GET"), ("write", "POST")].into_iter().enumerate() {
        let file = &listed[index]["file"];
        let describe =
            handlers::describe_workflow(&state, &json!({"workflow_id": "pets", "file": file}))
                .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(describe["isError"], false, "{describe}");
        let detail = payload(&describe);
        assert_eq!(detail["file"], *file);
        assert_eq!(detail["summary"], step);

        let run = handlers::run_workflow(
            &state,
            &json!({"workflow_id": "pets", "file": file, "dry_run": true}),
            &runtime,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(run["isError"], false, "{run}");
        let dry_run = payload(&run);
        assert_eq!(dry_run["kind"], "dryRun");
        assert_eq!(dry_run["requests"][0]["stepId"], step);
        assert_eq!(dry_run["requests"][0]["method"], method);
    }

    for (selector, error) in [
        (json!({}), "ambiguous workflow id"),
        (json!({"file": "read.yaml"}), "workflow not found"),
        (
            json!({"file": format!("{}/./read.yaml", dir.display())}),
            "workflow not found",
        ),
        (
            json!({"file": dir.join("petstore.openapi.yaml")}),
            "workflow not found",
        ),
    ] {
        let mut args = selector;
        args["workflow_id"] = json!("pets");
        let describe =
            handlers::describe_workflow(&state, &args).unwrap_or_else(|err| panic!("{err}"));
        args["dry_run"] = json!(true);
        let run =
            handlers::run_workflow(&state, &args, &runtime).unwrap_or_else(|err| panic!("{err}"));
        for result in [&describe, &run] {
            assert_eq!(result["isError"], true);
            assert!(text(result).contains(error), "{result}");
        }
    }
}

#[test]
fn run_rejects_malformed_file_arguments_before_lookup() {
    let state = ServerState::empty();
    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|err| panic!("{err}"));
    for file in [json!(null), json!(1), json!("")] {
        let result = handlers::run_workflow(
            &state,
            &json!({"workflow_id": "pets", "file": file}),
            &runtime,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(result["isError"], true);
        assert_eq!(payload(&result)["code"], "MCP_INVALID_ARGUMENT");
    }
}
