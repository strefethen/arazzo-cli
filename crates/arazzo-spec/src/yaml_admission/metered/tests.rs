use std::collections::BTreeMap;
use std::fmt::Debug;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_yaml_ng::Value;

use crate::{parse_yaml_typed, ArazzoSpec};

#[derive(Debug, PartialEq, Deserialize)]
struct Newtype(u32);

#[derive(Debug, PartialEq, Deserialize)]
struct Unit;

#[derive(Debug, PartialEq, Deserialize)]
struct Pair(u8, String);

#[derive(Debug, PartialEq, Deserialize)]
enum Tagged {
    Unit,
    Newtype(u32),
    Tuple(u32, u32),
    Struct { x: u32, y: u32 },
}

#[derive(Debug, PartialEq, Deserialize)]
enum Plain {
    Alpha,
    Beta,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum Untagged {
    Number(u32),
    Text(String),
    List(Vec<u32>),
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "kind")]
enum Internal {
    Circle { radius: f64 },
    Square { side: u32 },
}

#[derive(Debug, PartialEq, Deserialize)]
struct Flattened {
    name: String,
    #[serde(flatten)]
    rest: BTreeMap<String, Value>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Shapes {
    present: Option<u32>,
    absent: Option<u32>,
    null: Option<u32>,
    newtype: Newtype,
    unit: Unit,
    tuple: (u8, String),
    tuple_struct: Pair,
    tagged: Vec<Tagged>,
    plain: Plain,
    #[serde(with = "serde_yaml_ng::with::singleton_map")]
    singleton_newtype: Tagged,
    #[serde(with = "serde_yaml_ng::with::singleton_map")]
    singleton_struct: Tagged,
    untagged: Vec<Untagged>,
    internal: Vec<Internal>,
    flattened: Flattened,
    counts: BTreeMap<String, u32>,
    list: Vec<String>,
    wide: i128,
    unsigned_wide: u128,
    letter: char,
    ratio: f64,
    flag: bool,
    any: Value,
}

const SHAPES: &str = "\
present: 4
null: ~
newtype: 7
unit: ~
tuple: [1, one]
tuple_struct: [2, two]
tagged: [!Unit, !Newtype 1, !Tuple [0, 0], !Struct {x: 0, y: 0}]
plain: Beta
singleton_newtype: {Newtype: 1}
singleton_struct: {Struct: {x: 0, y: 0}}
untagged: [3, three, [1, 2]]
internal: [{kind: Circle, radius: 1.5}, {kind: Square, side: 2}]
flattened: {name: n, extra: [1, two], more: {k: v}}
counts: {a: 1, b: 2}
list: [x, 1.5, true, ~]
wide: -170141183460469231731687303715884105728
unsigned_wide: 340282366920938463463374607431768211455
letter: z
ratio: 2.5e3
flag: true
any: !custom {k: [1, 2]}
";

fn assert_same_value<T: DeserializeOwned + PartialEq + Debug>(yaml: &str) {
    let expected = match serde_yaml_ng::from_slice::<T>(yaml.as_bytes()) {
        Ok(expected) => expected,
        Err(error) => panic!("from_slice must accept the fixture: {error}"),
    };
    let actual = parse_yaml_typed::<T>(yaml.as_bytes()).map_err(|error| error.to_string());
    assert_eq!(actual, Ok(expected));
}

fn assert_same_error<T: DeserializeOwned + Debug>(yaml: &str) {
    let Err(expected) = serde_yaml_ng::from_slice::<T>(yaml.as_bytes()) else {
        panic!("from_slice must reject the fixture: {yaml}");
    };
    let Err(actual) = parse_yaml_typed::<T>(yaml.as_bytes()) else {
        panic!("the typed pass must reject the fixture: {yaml}");
    };
    assert!(!actual.is_budget_exceeded(), "{yaml}");
    assert_eq!(actual.to_string(), expected.to_string(), "{yaml}");
}

#[test]
fn adapter_matches_from_slice_for_every_serde_shape() {
    assert_same_value::<Shapes>(SHAPES);
}

#[derive(Debug, Deserialize)]
#[expect(dead_code)]
struct Small {
    name: String,
    count: u8,
    kind: Option<Tagged>,
}

#[test]
fn adapter_errors_match_from_slice_text() {
    for yaml in [
        "name: a\ncount: x\n",
        "name: a\n",
        "name: a\ncount: 1\nkind: Bogus\n",
        "name: a\nname: b\ncount: 1\n",
        "name: a\ncount: 1\nkind: {Newtype: 1}\n",
        "name: a\ncount: 1\nkind: {Struct: {x: 0, y: 0}}\n",
        "a: [",
        "",
        "name: a\ncount: 300\n",
    ] {
        assert_same_error::<Small>(yaml);
    }
    assert_same_error::<BTreeMap<String, u32>>("a: 1\n---\na: 2\n");
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    assert_same_error::<Value>(&deep);
    let plain_map = "name: a\ncount: 1\nkind: {Newtype: 1}\n";
    let Err(error) = parse_yaml_typed::<Small>(plain_map.as_bytes()) else {
        panic!("a plain single-key map is not an externally tagged variant");
    };
    assert!(
        error
            .to_string()
            .contains("expected a YAML tag starting with '!'"),
        "{error}"
    );
}

const REPRESENTATIVE: &str = r#"
arazzo: 1.1.0
$self: https://example.com/flows.arazzo.yaml
x-root: {owner: team}
info:
  title: Representative
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: ./api.openapi.yaml
    type: openapi
components:
  parameters:
    token:
      name: Authorization
      in: header
      value: Bearer abc
  successActions:
    finish:
      name: finish
      type: end
  failureActions:
    giveUp:
      name: giveUp
      type: end
workflows:
  - workflowId: first
    x-workflow: 1
    steps:
      - stepId: only
        operationId: listPets
    outputs:
      count: $steps.only.outputs.count
  - workflowId: main
    summary: Exercise every feature
    dependsOn: [first]
    x-workflow: [a, b]
    steps:
      - stepId: create
        operationId: createPet
        x-step: true
        unknownField: 1
        parameters:
          - name: limit
            in: query
            value: 10
          - name: id
            in: path
            value:
              context: $inputs.body
              selector: /id
              type: jsonpointer
          - reference: $components.parameters.token
        requestBody:
          contentType: application/json
          payload:
            name: rex
            tags: [a, b]
          replacements:
            - target: /name
              value: max
        successCriteria:
          - condition: $statusCode == 201
          - context: $response.body
            condition: $[?(@.id > 0)]
            type: jsonpath
          - context: $response.body
            condition: $.id
            type:
              type: jsonpath
              version: draft-goessner-dispatch-jsonpath-00
        onSuccess:
          - name: next
            type: goto
            stepId: fetch
        onFailure:
          - name: again
            type: retry
            retryAfter: 1.5
            retryLimit: 3
            criteria:
              - condition: $statusCode == 503
          - reference: $components.failureActions.giveUp
        outputs:
          id: $response.body#/id
          picked:
            context: $response.body
            selector: $.id
            type: jsonpath
      - stepId: fetch
        operationId: getPet
    outputs:
      id: $steps.create.outputs.id
"#;

#[test]
fn adapter_matches_from_slice_for_a_representative_arazzo_document() {
    assert_same_value::<ArazzoSpec>(REPRESENTATIVE);
}
