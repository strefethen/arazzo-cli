#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn workflow_dir() -> Dir {
    let path = std::env::temp_dir().join(format!("arazzo-untyped-source-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap_or_else(|error| panic!("creating {path:?}: {error}"));
    let document = r#"arazzo: "1.1.0"
info: {title: Untyped sources, version: "1.0.0"}
sourceDescriptions:
  - {name: untyped, url: untyped.yaml}
  - {name: api, url: openapi.yaml, type: openapi}
  - {name: flows, url: flows.yaml, type: arazzo}
  - {name: events, url: events.yaml, type: asyncapi}
workflows:
  - workflowId: wf
    steps: [{stepId: request, operationId: $sourceDescriptions.api.fetch}]
"#;
    fs::write(path.join("untyped.arazzo.yaml"), document)
        .unwrap_or_else(|error| panic!("writing fixture: {error}"));
    Dir(path)
}

fn json_output(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("running arazzo-cli: {error}"));
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{args:?}: {error}"))
}

#[test]
fn show_and_catalog_report_an_omitted_source_type_as_null() {
    let dir = workflow_dir();
    let dir_arg = dir.0.to_string_lossy().into_owned();
    let expected = json!([null, "openapi", "arazzo", "asyncapi"]);

    let detail = json_output(&["show", "wf", "--dir", &dir_arg, "--json"]);
    let catalog = json_output(&["catalog", &dir_arg, "--json"]);

    for sources in [&detail["sources"], &catalog[0]["sources"]] {
        let types: Vec<Value> = sources
            .as_array()
            .unwrap_or_else(|| panic!("sources: {sources}"))
            .iter()
            .map(|source| {
                source
                    .get("type")
                    .unwrap_or_else(|| panic!("type key is missing: {source}"))
                    .clone()
            })
            .collect();
        assert_eq!(Value::Array(types), expected);
    }
}
