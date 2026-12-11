use arazzo_mcp::{handlers, state::ServerState};
use serde_json::{json, Value};

#[test]
fn invalid_execution_options_fail_before_lookup() {
    let runtime = tokio::runtime::Runtime::new().unwrap_or_else(|e| panic!("{e}"));
    let state = ServerState::empty();
    for mut args in [
        json!({"dry_run": "true"}),
        json!({"dry_run": null}),
        json!({"dryRun": true}),
        json!({"parallel": 1}),
        json!({"inputs": ["canary"]}),
        json!({"canary": true}),
    ] {
        args["workflow_id"] = json!("missing");
        let result = handlers::start_workflow(&state, &args, &runtime)
            .err()
            .unwrap_or_else(|| panic!("invalid arguments started a workflow"));
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        let error: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(error["code"], "MCP_INVALID_ARGUMENT");
        assert!(!text.contains("canary"));
    }
}
