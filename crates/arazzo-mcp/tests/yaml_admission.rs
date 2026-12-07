#![allow(clippy::unwrap_used, reason = "Fixture setup and assertions")]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use arazzo_mcp::{handlers, state::ServerState};
use serde_json::{json, Value};

const ARAZZO: &str = "arazzo: 1.1.0\ninfo: {title: Bomb, version: '1'}\nsourceDescriptions:\n  - {name: api, url: ./api.yaml, type: openapi}\nworkflows:\n  - workflowId: wf\n    steps:\n      - {stepId: s, operationId: listItems}\n";
const OPENAPI: &str = "openapi: 3.0.3\ninfo: {title: Bomb, version: '1'}\nservers: [{url: https://example.com}]\npaths:\n  /items:\n    get:\n      operationId: listItems\n      responses: {'200': {description: OK}}\n";

fn alias_bomb(document: &str) -> String {
    let leaves = vec!["0"; 1500].join(", ");
    let level = |alias: &str| vec![alias; 40].join(", ");
    let bomb = format!(
        "{document}x-bomb:\n  a: &a [{leaves}]\n  b: &b [{}]\n  c: &c [{}]\n  d: [{}]\n",
        level("*a"),
        level("*b"),
        level("*c"),
    );
    assert!(bomb.len() < 8 * 1024, "bomb is {} bytes", bomb.len());
    bomb
}

fn scalar_alias_bomb(document: &str) -> String {
    format!(
        "{document}x-p: &p \"{}\"\nx-b: [{}]\n",
        "A".repeat(65_536),
        vec!["*p"; 2000].join(",")
    )
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arazzo-mcp-yaml-admission-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    fn write(&self, name: &str, contents: &str) -> String {
        assert!(
            contents.len() < 80 * 1024,
            "{name} is {} bytes",
            contents.len()
        );
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn state(&self) -> ServerState {
        ServerState::load(&[], Some(vec![self.0.to_str().unwrap().into()])).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

fn split_at_marker<'a>(document: &'a str, marker: &str) -> (&'a str, &'a str) {
    document
        .split_once(marker)
        .unwrap_or_else(|| panic!("fixture must contain {marker:?}"))
}

fn number_text() -> String {
    format!("1.{}", "0".repeat(65_534))
}

fn number_alias_arazzo(document: &str) -> String {
    let (head, workflows) = split_at_marker(document, "workflows:");
    let (workflow, steps) = split_at_marker(workflows, "    steps:");
    let bomb = format!(
        "{head}x-p: &p {}\nworkflows:{workflow}    dependsOn: [{}]\n    steps:{steps}",
        number_text(),
        vec!["*p"; 2000].join(", ")
    );
    assert!(bomb.len() < 80 * 1024, "bomb is {} bytes", bomb.len());
    bomb
}

fn number_alias_openapi(document: &str) -> String {
    let (head, servers) = split_at_marker(document, "servers:");
    let bomb = format!(
        "{head}x-p: &p {}\ntags: [{}]\nservers:{servers}",
        number_text(),
        vec!["{name: *p}"; 1000].join(", ")
    );
    assert!(bomb.len() < 80 * 1024, "bomb is {} bytes", bomb.len());
    bomb
}

fn assert_tools_refuse(arazzo: &str, openapi: &str, rule: &str) {
    let fixture = Fixture::new();
    let state = fixture.state();
    let arazzo = fixture.write("bomb.arazzo.yaml", arazzo);
    let openapi = fixture.write("api.yaml", openapi);

    let validated = handlers::validate_spec(&state, &json!({"file_path": arazzo})).unwrap();
    assert_eq!(validated["isError"], false, "{validated}");
    let report: Value = serde_json::from_str(text(&validated)).unwrap();
    assert_eq!(report["valid"], false, "{report}");
    assert_eq!(report["errors"][0]["source"], "parseYaml", "{report}");
    let message = report["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains(rule), "{message}");

    for tool in [handlers::describe_openapi, handlers::generate_workflow] {
        let result = tool(&state, &json!({"file_path": openapi})).unwrap();
        assert_eq!(result["isError"], true, "{result}");
        assert!(text(&result).contains(rule), "{result}");
    }
}

fn openapi_with_schema_chain(wrappers: usize) -> String {
    let mut schema = String::from(r#"{"type":"string"}"#);
    for _ in 0..wrappers {
        schema = format!(r#"{{"type":"array","items":{schema}}}"#);
    }
    format!(
        r#"{{"openapi":"3.0.3","info":{{"title":"Deep","version":"1"}},"paths":{{}},"components":{{"schemas":{{"Deep":{schema}}}}}}}"#
    )
}

#[test]
fn deeply_nested_openapi_is_an_ordinary_tool_result_naming_the_depth_limit() {
    let fixture = Fixture::new();
    let state = fixture.state();
    let openapi = fixture.write("deep.openapi.json", &openapi_with_schema_chain(45));
    for tool in [handlers::describe_openapi, handlers::generate_workflow] {
        let result = tool(&state, &json!({"file_path": openapi})).unwrap();
        assert_eq!(result["isError"], true, "{result}");
        assert!(
            text(&result).contains("document nesting depth 49 exceeds the limit of 48"),
            "{result}"
        );
    }
}

#[test]
fn alias_bombs_are_ordinary_tool_results_naming_the_node_budget() {
    assert_tools_refuse(
        &alias_bomb(ARAZZO),
        &alias_bomb(OPENAPI),
        "YAML node budget exceeded",
    );
}

#[test]
fn scalar_alias_bombs_are_ordinary_tool_results_naming_the_byte_budget() {
    assert_tools_refuse(
        &scalar_alias_bomb(ARAZZO),
        &scalar_alias_bomb(OPENAPI),
        "YAML byte budget exceeded",
    );
}

#[test]
fn number_alias_bombs_are_ordinary_tool_results_naming_the_byte_budget() {
    assert_tools_refuse(
        &number_alias_arazzo(ARAZZO),
        &number_alias_openapi(OPENAPI),
        "YAML byte budget exceeded",
    );
}
