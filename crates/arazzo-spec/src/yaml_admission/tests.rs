use super::{parse_yaml_value, parse_yaml_value_within, yaml_byte_budget, yaml_node_budget};
use serde_yaml_ng::Value;

const ALIASED: &str = "a: &x [1, 2]\nb: *x\n";
const ALIASED_NODES: usize = 9;
const ALIASED_SCALAR: &str = "a: &x abc\nb: *x\n";
const ALIASED_SCALAR_TEXT_BYTES: usize = 8;

fn scalar_alias_bomb() -> String {
    format!(
        "x-p: &p \"{}\"\nx-b: [{}]\n",
        "A".repeat(65_536),
        vec!["*p"; 2000].join(",")
    )
}

fn assert_names_byte_budget(yaml: &str) {
    let Err(error) = parse_yaml_value(yaml.as_bytes()) else {
        panic!("text amplification must be rejected");
    };
    assert!(error.is_budget_exceeded());
    let message = error.to_string();
    let budget = yaml_byte_budget(yaml.len());
    assert!(
        message.contains("YAML byte budget exceeded")
            && message.contains(&format!("more than {budget} bytes"))
            && message.contains("3 bytes per input byte"),
        "{message}"
    );
}

#[test]
fn scalar_alias_amplification_is_rejected_naming_the_byte_budget() {
    let bomb = scalar_alias_bomb();
    assert!(bomb.len() < 80 * 1024, "bomb is {} bytes", bomb.len());
    assert_names_byte_budget(&bomb);
}

#[test]
fn aliased_mapping_keys_are_charged_to_the_byte_budget() {
    let yaml = format!(
        "k: &k \"{}\"\nm: [{}]\n",
        "x".repeat(4096),
        vec!["{*k : 1}"; 2000].join(", ")
    );
    assert_names_byte_budget(&yaml);
}

#[test]
fn aliased_long_tags_are_charged_to_the_byte_budget() {
    let yaml = format!(
        "t: &t !{} v\nu: [{}]\n",
        "a".repeat(4096),
        vec!["*t"; 2000].join(", ")
    );
    assert_names_byte_budget(&yaml);
}

#[test]
fn byte_counter_admits_up_to_the_budget_and_rejects_one_byte_over() {
    let parse = |byte_budget| parse_yaml_value_within(ALIASED_SCALAR.as_bytes(), 1024, byte_budget);
    let Ok(admitted) = parse(ALIASED_SCALAR_TEXT_BYTES) else {
        panic!("exactly the byte budget must parse");
    };
    assert_eq!(Ok(admitted), plain(ALIASED_SCALAR));
    let Err(over) = parse(ALIASED_SCALAR_TEXT_BYTES - 1) else {
        panic!("one byte over the budget must be rejected");
    };
    assert!(over.is_budget_exceeded());
    let message = over.to_string();
    assert!(
        message.contains("YAML byte budget exceeded")
            && message.contains(&format!(
                "more than {} bytes",
                ALIASED_SCALAR_TEXT_BYTES - 1
            )),
        "{message}"
    );
}

#[test]
fn byte_budget_is_three_bytes_per_input_byte_plus_allowance() {
    assert_eq!(yaml_byte_budget(0), 65_536);
    assert_eq!(yaml_byte_budget(100), 65_836);
    assert_eq!(yaml_byte_budget(usize::MAX), usize::MAX);
}

#[test]
fn modest_scalar_alias_reuse_is_admitted() {
    let small = format!(
        "s: &s \"{}\"\nr: [{}]\n",
        "b".repeat(1024),
        vec!["*s"; 30].join(", ")
    );
    let large = format!(
        "s: &s \"{}\"\nr: [{}]\npad: \"{}\"\n",
        "b".repeat(8 * 1024),
        ["*s"; 10].join(", "),
        "c".repeat(92_000)
    );
    assert!(large.len() >= 96 * 1024, "large is {} bytes", large.len());
    for yaml in [small, large] {
        let admitted = budgeted(&yaml);
        assert!(admitted.is_ok(), "{admitted:?}");
        assert_eq!(admitted, plain(&yaml));
    }
}

#[test]
fn unvalidated_spec_parse_rejects_the_scalar_alias_bomb() {
    let bomb = format!("arazzo: 1.1.0\n{}", scalar_alias_bomb());
    let Err(error) = crate::parse_unvalidated_bytes(bomb.as_bytes()) else {
        panic!("scalar alias bomb must be rejected");
    };
    assert!(
        error.to_string().contains("YAML byte budget exceeded"),
        "{error}"
    );
}

fn plain(yaml: &str) -> Result<Value, String> {
    serde_yaml_ng::from_str::<Value>(yaml).map_err(|error| error.to_string())
}

fn budgeted(yaml: &str) -> Result<Value, String> {
    parse_yaml_value(yaml.as_bytes()).map_err(|error| error.to_string())
}

fn node_bomb_block() -> String {
    let leaves = vec!["0"; 1500].join(", ");
    let level = |alias: &str| vec![alias; 40].join(", ");
    format!(
        "x-bomb:\n  a: &a [{leaves}]\n  b: &b [{}]\n  c: &c [{}]\n  d: [{}]\n",
        level("*a"),
        level("*b"),
        level("*c"),
    )
}

fn alias_bomb() -> String {
    format!("arazzo: 1.1.0\n{}", node_bomb_block())
}

fn metered_nodes(value: &Value) -> usize {
    1 + match value {
        Value::Sequence(items) => items.iter().map(metered_nodes).sum(),
        Value::Mapping(entries) => entries
            .iter()
            .map(|(key, value)| metered_nodes(key) + metered_nodes(value))
            .sum(),
        Value::Tagged(tagged) => metered_nodes(&tagged.value),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => 0,
    }
}

fn dense_flow_mappings() -> String {
    let keys: Vec<String> = ('a'..='z').chain('A'..='Z').map(String::from).collect();
    let mapping = format!("{{{}}}", keys.join(","));
    format!("[{}]", vec![mapping; 640].join(","))
}

fn comment_padded_alias_reuse() -> String {
    let comment = format!("# {}\n", "x".repeat(61)).repeat(256);
    format!(
        "{comment}a: &a [{}]\nb: [{}]\n",
        vec!["0"; 500].join(", "),
        vec!["*a"; 200].join(", ")
    )
}

#[test]
fn node_budget_is_the_ratio_per_byte_plus_allowance() {
    assert_eq!(yaml_node_budget(0), 1024);
    assert_eq!(yaml_node_budget(100), 100 * 2 + 1024);
    assert_eq!(yaml_node_budget(usize::MAX), usize::MAX);
}

#[test]
fn dense_unaliased_flow_mappings_fit_the_node_budget() {
    let dense = dense_flow_mappings();
    assert!(dense.len() >= 64 * 1024, "dense is {} bytes", dense.len());
    let Ok(expected) = plain(&dense) else {
        panic!("dense fixture must parse");
    };
    let nodes = metered_nodes(&expected);
    eprintln!(
        "dense fixture: {nodes} nodes from {} bytes = {:.3} nodes per byte",
        dense.len(),
        nodes as f64 / dense.len() as f64
    );
    assert!(nodes * 2 <= dense.len() * 2, "{nodes} nodes");
    assert_eq!(budgeted(&dense), Ok(expected));
}

#[test]
fn comment_padding_no_longer_buys_alias_expansion() {
    let yaml = comment_padded_alias_reuse();
    assert!(yaml.len() >= 16 * 1024, "fixture is {} bytes", yaml.len());
    let Ok(expanded) = plain(&yaml) else {
        panic!("padded fixture must parse without a budget");
    };
    assert!(metered_nodes(&expanded) <= 16 * yaml.len() + 1024);
    let Err(error) = parse_yaml_value(yaml.as_bytes()) else {
        panic!("padding must not buy alias expansion");
    };
    assert!(error.is_budget_exceeded());
    let message = error.to_string();
    assert!(
        message.contains("YAML node budget exceeded") && message.contains("2 nodes per input byte"),
        "{message}"
    );
}

#[test]
fn admission_rejection_precedes_the_typed_pass() {
    for (bomb, budget) in [
        (node_bomb_block(), "YAML node budget exceeded"),
        (scalar_alias_bomb(), "YAML byte budget exceeded"),
    ] {
        let yaml = format!("arazzo: 1.1.0\ninfo: 7\n{bomb}");
        let Err(error) = crate::parse_unvalidated_bytes(yaml.as_bytes()) else {
            panic!("bomb must be rejected");
        };
        let message = error.to_string();
        assert!(
            message.contains(budget) && !message.contains("invalid type"),
            "{message}"
        );
    }
}

#[test]
fn typed_parse_errors_keep_their_path_and_location() {
    let yaml = "arazzo: 1.1.0\ninfo: {title: t, version: '1'}\nsourceDescriptions: [{name: api, url: ./api.yaml, type: openapi}]\nworkflows: [{workflowId: wf, steps: 7}]\n";
    let Err(error) = crate::parse_unvalidated_bytes(yaml.as_bytes()) else {
        panic!("steps: 7 must fail the typed parse");
    };
    let message = error.to_string();
    assert!(
        message.contains("workflows[0].steps") && message.contains(" at line 4 column "),
        "{message}"
    );
}

#[test]
fn admitted_documents_match_the_plain_value_parse() {
    let yaml = "\
root: &r
  int: -3
  big: 18446744073709551615
  float: 1.5e3
  null: ~
  empty:
  bool: true
  quoted: '12'
  core: !!str 12
  custom: !thing {k: [1, 2]}
  list: [a, {b: c}]
copy: *r
? [complex, key]
: value
";
    assert_eq!(budgeted(yaml), plain(yaml));
    assert_eq!(budgeted(""), plain(""));
}

#[test]
fn rejections_other_than_the_budget_keep_the_plain_parse_text() {
    for yaml in [
        "a: 1\na: 2\n",
        "? [k]\n: 1\n? [k]\n: 2\n",
        "a: [",
        "--- 1\n--- 2\n",
        "n: 18446744073709551616\n",
        "a: *missing\n",
    ] {
        let expected = plain(yaml);
        assert!(expected.is_err(), "fixture must fail: {yaml}");
        assert_eq!(budgeted(yaml), expected, "{yaml}");
        let Err(error) = parse_yaml_value(yaml.as_bytes()) else {
            panic!("fixture must fail: {yaml}");
        };
        assert!(!error.is_budget_exceeded(), "{yaml}");
    }
}

#[test]
fn counter_admits_up_to_the_budget_and_rejects_one_node_over() {
    let parse = |budget| parse_yaml_value_within(ALIASED.as_bytes(), budget, usize::MAX);
    let Ok(under) = parse(ALIASED_NODES + 1) else {
        panic!("one under the budget must parse");
    };
    assert_eq!(Ok(under), plain(ALIASED));
    assert!(
        parse(ALIASED_NODES).is_ok(),
        "exactly the budget must parse"
    );
    let Err(over) = parse(ALIASED_NODES - 1) else {
        panic!("one node over the budget must be rejected");
    };
    assert!(over.is_budget_exceeded());
    let message = over.to_string();
    assert!(
        message.contains("YAML node budget exceeded")
            && message.contains(&format!("more than {} nodes", ALIASED_NODES - 1)),
        "{message}"
    );
}

#[test]
fn alias_bomb_is_rejected_naming_the_budget_and_amplification() {
    let bomb = alias_bomb();
    assert!(bomb.len() < 8 * 1024, "bomb is {} bytes", bomb.len());
    let Err(error) = parse_yaml_value(bomb.as_bytes()) else {
        panic!("alias bomb must be rejected");
    };
    assert!(error.is_budget_exceeded());
    let message = error.to_string();
    let budget = yaml_node_budget(bomb.len());
    assert!(
        message.contains(&format!(
            "more than {budget} nodes from {} input bytes",
            bomb.len()
        )) && message.contains("2 nodes per input byte"),
        "{message}"
    );
}

#[test]
fn unvalidated_spec_parse_rejects_the_alias_bomb() {
    let Err(error) = crate::parse_unvalidated_bytes(alias_bomb().as_bytes()) else {
        panic!("alias bomb must be rejected");
    };
    assert!(
        error.to_string().contains("YAML node budget exceeded"),
        "{error}"
    );
}

#[test]
fn dense_documents_without_aliases_fit_the_budget() {
    let flow = format!("[{}]", vec!["a"; 50_000].join(","));
    let Ok(Value::Sequence(items)) = budgeted(&flow) else {
        panic!("dense flow sequence must parse");
    };
    assert_eq!(items.len(), 50_000);
}
