use arazzo_validate::{parse_bytes_with_diagnostics, Error};

const HEADER: &str = "\
arazzo: 1.1.0
info:
  title: YAML admission
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: https://api.example.com/openapi.yaml
    type: openapi
";

fn alias_bomb() -> String {
    let leaves = vec!["0"; 1500].join(", ");
    let level = |alias: &str| vec![alias; 40].join(", ");
    format!(
        "{HEADER}workflows:\n  - workflowId: wf\n    steps:\n      - stepId: s\n        operationId: op\n        x-bomb:\n          a: &a [{leaves}]\n          b: &b [{}]\n          c: &c [{}]\n          d: [{}]\n",
        level("*a"),
        level("*b"),
        level("*c"),
    )
}

#[test]
fn alias_bomb_is_a_yaml_parse_error_naming_the_node_budget() {
    let bomb = alias_bomb();
    assert!(bomb.len() < 8 * 1024, "bomb is {} bytes", bomb.len());
    match parse_bytes_with_diagnostics(bomb.as_bytes()) {
        Err(Error::ParseYaml(error)) => {
            let message = error.to_string();
            let budget = arazzo_spec::yaml_node_budget(bomb.len());
            assert!(
                message.contains("YAML node budget exceeded")
                    && message.contains(&format!("more than {budget} nodes")),
                "{message}"
            );
        }
        Err(other) => panic!("expected a YAML parse error, got: {other}"),
        Ok(_) => panic!("alias bomb must be rejected"),
    }
}

#[test]
fn scalar_alias_bomb_is_a_yaml_parse_error_naming_the_byte_budget() {
    let bomb = format!(
        "{HEADER}x-p: &p \"{}\"\nx-b: [{}]\n",
        "A".repeat(65_536),
        vec!["*p"; 2000].join(",")
    );
    match parse_bytes_with_diagnostics(bomb.as_bytes()) {
        Err(Error::ParseYaml(error)) => {
            let message = error.to_string();
            let budget = arazzo_spec::yaml_byte_budget(bomb.len());
            assert!(
                message.contains("YAML byte budget exceeded")
                    && message.contains(&format!("more than {budget} bytes")),
                "{message}"
            );
        }
        Err(other) => panic!("expected a YAML parse error, got: {other}"),
        Ok(_) => panic!("scalar alias bomb must be rejected"),
    }
}

#[test]
fn number_alias_bomb_is_a_yaml_parse_error_naming_the_byte_budget() {
    let bomb = format!(
        "{HEADER}x-p: &p 1.{}\nworkflows:\n  - workflowId: wf\n    dependsOn: [{}]\n    steps:\n      - stepId: s\n        operationId: op\n",
        "0".repeat(65_534),
        vec!["*p"; 2000].join(", ")
    );
    assert!(bomb.len() < 80 * 1024, "bomb is {} bytes", bomb.len());
    assert!(arazzo_spec::parse_yaml_value(bomb.as_bytes()).is_ok());
    match parse_bytes_with_diagnostics(bomb.as_bytes()) {
        Err(Error::ParseYaml(error)) => {
            let message = error.to_string();
            let budget = arazzo_spec::yaml_byte_budget(bomb.len());
            assert!(
                message.contains("YAML byte budget exceeded")
                    && message.contains(&format!("more than {budget} bytes")),
                "{message}"
            );
        }
        Err(other) => panic!("expected a YAML parse error, got: {other}"),
        Ok(_) => panic!("number alias bomb must be rejected"),
    }
}

#[test]
fn anchors_within_the_budget_validate_like_their_expansion() {
    let anchored = format!(
        "{HEADER}workflows:\n  - workflowId: wf\n    steps:\n      - stepId: a\n        operationId: op\n        parameters: &shared\n          - name: id\n            in: query\n            value: 1\n      - stepId: b\n        operationId: op\n        parameters: *shared\n"
    );
    let expanded = format!(
        "{HEADER}workflows:\n  - workflowId: wf\n    steps:\n      - stepId: a\n        operationId: op\n        parameters:\n          - name: id\n            in: query\n            value: 1\n      - stepId: b\n        operationId: op\n        parameters:\n          - name: id\n            in: query\n            value: 1\n"
    );
    let parse = |yaml: &str| match parse_bytes_with_diagnostics(yaml.as_bytes()) {
        Ok(parsed) => parsed,
        Err(error) => panic!("anchored document must validate: {error}"),
    };
    assert_eq!(parse(&anchored), parse(&expanded));
}
