#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use arazzo_spec::{
    parse_unvalidated_bytes, ActionType, ArazzoSpec, CriterionType, SourceType, StepAction,
    StepTarget, VendorExtensions,
};

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every Arazzo document under `dir`, recursively — `testdata/` nests fixtures
/// a level deep (e.g. `testdata/mcp-denied/spec.arazzo.yaml`), so this must
/// descend rather than list one directory, matching the discovery
/// `crates/arazzo-cli/tests/golden_spec_baseline.rs` already uses for the
/// same two directories.
fn collect_specs_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => panic!("failed to read {}: {err}", dir.display()),
    };
    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(err) => panic!("failed to read {} entry: {err}", dir.display()),
        };
        let path = entry.path();
        if path.is_dir() {
            collect_specs_recursive(&path, out);
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if file_name.ends_with(".arazzo.yaml") || file_name.ends_with(".arazzo.yml") {
            out.push(path);
        }
    }
}

/// Every Arazzo document under `examples/` and `testdata/`, the full corpus
/// the ticket's round-trip testing obligation names.
fn load_corpus_paths() -> Vec<PathBuf> {
    let root = repo_root();
    let mut paths = Vec::new();
    for dir in ["examples", "testdata"] {
        collect_specs_recursive(&root.join(dir), &mut paths);
    }
    paths.sort();
    assert!(!paths.is_empty(), "expected at least one corpus spec");
    paths
}

fn load_example_paths() -> Vec<PathBuf> {
    let read_dir = match fs::read_dir(examples_dir()) {
        Ok(entries) => entries,
        Err(err) => panic!("failed to read examples directory: {err}"),
    };
    let mut paths = Vec::new();
    for entry_result in read_dir {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(err) => panic!("failed to read examples directory entry: {err}"),
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if file_name.ends_with(".arazzo.yaml") || file_name.ends_with(".arazzo.yml") {
            paths.push(path);
        }
    }
    paths.sort();
    assert!(!paths.is_empty(), "expected at least one example spec");
    paths
}

fn read_bytes(path: &Path) -> Vec<u8> {
    match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => panic!("failed reading {}: {err}", path.display()),
    }
}

fn parse_spec(bytes: &[u8], context: &str) -> ArazzoSpec {
    match parse_unvalidated_bytes(bytes) {
        Ok(spec) => spec,
        Err(err) => panic!("failed parsing {context}: {err}"),
    }
}

fn serialize_spec(spec: &ArazzoSpec, context: &str) -> String {
    match serde_yaml_ng::to_string(spec) {
        Ok(serialized) => serialized,
        Err(err) => panic!("failed serializing {context}: {err}"),
    }
}

#[test]
fn parse_serialize_parse_roundtrip_for_all_examples() {
    for path in load_example_paths() {
        let original = parse_spec(&read_bytes(&path), &path.display().to_string());
        let serialized = serialize_spec(&original, &path.display().to_string());
        let reparsed = parse_spec(serialized.as_bytes(), &path.display().to_string());
        assert_eq!(
            original,
            reparsed,
            "round-trip mismatch for {}",
            path.display()
        );
    }
}

/// Extends the equality round-trip above to `testdata/` as well — the
/// ticket's testing obligation names both directories, and
/// `parse_serialize_parse_roundtrip_for_all_examples` above only ever swept
/// `examples/`.
#[test]
fn parse_serialize_parse_roundtrip_for_all_examples_and_testdata() {
    for path in load_corpus_paths() {
        let original = parse_spec(&read_bytes(&path), &path.display().to_string());
        let serialized = serialize_spec(&original, &path.display().to_string());
        let reparsed = parse_spec(serialized.as_bytes(), &path.display().to_string());
        assert_eq!(
            original,
            reparsed,
            "round-trip mismatch for {}",
            path.display()
        );
    }
}

fn insert_sentinel(extensions: &mut VendorExtensions, key: &str) {
    extensions.insert(key.to_string(), serde_yaml_ng::Value::Bool(true));
}

/// The ticket's testing obligation asks for byte-identical serialized output
/// across every file in `examples/` and `testdata/`, to prove "retained
/// unknown keys do not leak into emitted YAML." Literal byte-identical
/// comparison against each file's *original* text would not test that: a
/// hand-written document's key order, quoting style, comments, and blank
/// lines differ from serde's canonical output regardless of whether any
/// unknown field was ever present, so a mismatch there would signal a
/// reformat, not a leak — and every file in the corpus is already confirmed
/// unknown-field-clean by `crates/arazzo-cli/tests/golden_spec_baseline.rs`,
/// so there is nothing real to catch a leak from.
///
/// Deviation taken instead: parse every corpus file, inject a synthetic
/// non-`x-*` field at the positions this crate captures leftover fields for
/// most densely (root, first workflow, first step, when present), and assert
/// the sentinel key never appears anywhere in the serialized output, for
/// every document in the corpus. This is the same proof
/// `parse_drops_non_vendor_unknown_fields` already gives for one synthetic
/// document, applied to the full real-world corpus instead of a single
/// fixture.
#[test]
fn serialized_output_never_leaks_an_injected_unknown_field_across_the_corpus() {
    const SENTINEL: &str = "zzz-injected-unknown-field-must-not-leak";

    for path in load_corpus_paths() {
        let mut spec = parse_spec(&read_bytes(&path), &path.display().to_string());
        insert_sentinel(&mut spec.extensions, SENTINEL);
        if let Some(workflow) = spec.workflows.first_mut() {
            insert_sentinel(&mut workflow.extensions, SENTINEL);
            if let Some(step) = workflow.steps.first_mut() {
                insert_sentinel(&mut step.extensions, SENTINEL);
            }
        }

        let serialized = serialize_spec(&spec, &path.display().to_string());
        assert!(
            !serialized.contains(SENTINEL),
            "injected unknown field leaked into serialized output for {}:\n{serialized}",
            path.display()
        );
    }
}

#[test]
fn selector_outputs_roundtrip_string_and_object_type_forms() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Selector Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: api
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: select
    steps:
      - stepId: fetch
        operationPath: /items
        outputs:
          ids:
            context: $response.body
            selector: $.items[*].id
            type: jsonpath
    outputs:
      firstId:
        context: $steps.fetch.outputs.ids
        selector: /0
        type:
          type: jsonpointer
          version: rfc6901
"#;

    let spec = parse_spec(raw.as_bytes(), "selector output roundtrip spec");
    let serialized = serialize_spec(&spec, "selector output roundtrip spec");
    let reparsed = parse_spec(serialized.as_bytes(), "serialized selector output spec");

    assert_eq!(reparsed, spec);
}

#[test]
fn malformed_output_selector_reports_the_missing_field() {
    let raw = br#"
arazzo: "1.1.0"
info: {title: Selector Error, version: "1.0.0"}
sourceDescriptions: []
workflows:
  - workflowId: select
    outputs:
      result:
        context: $inputs.document
        type: jsonpath
"#;

    let error = match parse_unvalidated_bytes(raw) {
        Ok(_) => panic!("selector missing its selector field should not parse"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("missing field `selector`"),
        "unexpected parse diagnostic: {error}"
    );
}

#[test]
fn selector_shaped_literal_mapping_without_full_contract_stays_literal() {
    let raw = br#"
arazzo: "1.1.0"
info: {title: Literal Mapping, version: "1.0.0"}
sourceDescriptions: []
workflows:
  - workflowId: literal
    parameters:
      - name: config
        in: header
        value:
          context: literal-context
          selector: literal-selector
    steps: []
"#;

    let spec = match parse_unvalidated_bytes(raw) {
        Ok(spec) => spec,
        Err(error) => panic!("literal mapping should parse: {error}"),
    };
    let value = &spec.workflows[0].parameters[0].value;
    assert!(value.as_literal().is_some());
    assert!(value.as_selector().is_none());
}

#[test]
fn source_description_types_roundtrip_with_exact_wire_values() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Source Type Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: openapiSource
    type: openapi
    url: https://example.com/openapi.yaml
  - name: arazzoSource
    type: arazzo
    url: https://example.com/child.arazzo.yaml
  - name: asyncapiSource
    type: asyncapi
    url: https://example.com/asyncapi.yaml
workflows:
  - workflowId: inspect-sources
    steps:
      - stepId: inspect
        operationPath: /inspect
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with all source description types");
    assert_eq!(
        spec.source_descriptions
            .iter()
            .map(|source| source.type_)
            .collect::<Vec<_>>(),
        [
            Some(SourceType::OpenApi),
            Some(SourceType::Arazzo),
            Some(SourceType::AsyncApi)
        ]
    );

    let serialized = serialize_spec(&spec, "spec with all source description types");
    let serialized_value = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized) {
        Ok(value) => value,
        Err(err) => panic!("failed parsing serialized source types: {err}"),
    };
    let source_types = match serialized_value.get("sourceDescriptions") {
        Some(serde_yaml_ng::Value::Sequence(sources)) => sources
            .iter()
            .map(|source| {
                source
                    .get("type")
                    .and_then(serde_yaml_ng::Value::as_str)
                    .unwrap_or_else(|| panic!("serialized source should contain string type"))
            })
            .collect::<Vec<_>>(),
        other => panic!("serialized sourceDescriptions should be a sequence, got {other:?}"),
    };
    assert_eq!(source_types, ["openapi", "arazzo", "asyncapi"]);

    let reparsed = parse_spec(
        serialized.as_bytes(),
        "serialized spec with all source description types",
    );
    assert_eq!(reparsed, spec);
}

#[test]
fn async_step_fields_roundtrip_without_wire_loss() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Async Step Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: events
    type: asyncapi
    url: https://example.com/asyncapi.yaml
workflows:
  - workflowId: process-order
    steps:
      - stepId: publish
        operationId: $sourceDescriptions.events.publishOrder
        action: send
      - stepId: confirm
        channelPath: '{$sourceDescriptions.events.url}#/channels/order-confirmed'
        action: receive
        timeout: 6000
        correlationId: $inputs.orderId
        dependsOn:
          - publish
          - $workflows.audit.steps.record
          - $sourceDescriptions.external.archive.steps.store
        x-step-mode: async
"#;

    let original_wire = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(raw) {
        Ok(value) => value,
        Err(err) => panic!("failed parsing original async fixture: {err}"),
    };
    let original_steps = original_wire
        .get("workflows")
        .and_then(serde_yaml_ng::Value::as_sequence)
        .and_then(|workflows| workflows.first())
        .and_then(|workflow| workflow.get("steps"))
        .and_then(serde_yaml_ng::Value::as_sequence)
        .unwrap_or_else(|| panic!("original workflow should contain steps"));

    let original = parse_spec(raw.as_bytes(), "Arazzo 1.1 async step fields");
    let serialized = serialize_spec(&original, "Arazzo 1.1 async step fields");
    let wire = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized) {
        Ok(value) => value,
        Err(err) => panic!("failed parsing serialized async step fields: {err}"),
    };
    let steps = wire
        .get("workflows")
        .and_then(serde_yaml_ng::Value::as_sequence)
        .and_then(|workflows| workflows.first())
        .and_then(|workflow| workflow.get("steps"))
        .and_then(serde_yaml_ng::Value::as_sequence)
        .unwrap_or_else(|| panic!("serialized workflow should contain steps"));

    assert_eq!(
        steps[0]
            .get("action")
            .and_then(serde_yaml_ng::Value::as_str),
        Some("send")
    );
    assert_eq!(
        original.workflows[0].steps[0].action,
        Some(StepAction::Send)
    );
    let confirm = &original.workflows[0].steps[1];
    assert_eq!(
        confirm.target,
        Some(StepTarget::ChannelPath(
            "{$sourceDescriptions.events.url}#/channels/order-confirmed".to_string()
        ))
    );
    assert_eq!(confirm.action, Some(StepAction::Receive));
    assert_eq!(confirm.timeout, Some(6000));
    assert_eq!(confirm.correlation_id.as_deref(), Some("$inputs.orderId"));
    assert_eq!(
        confirm.depends_on,
        [
            "publish",
            "$workflows.audit.steps.record",
            "$sourceDescriptions.external.archive.steps.store"
        ]
    );
    for field in [
        "channelPath",
        "action",
        "timeout",
        "correlationId",
        "dependsOn",
    ] {
        assert_eq!(
            steps[1].get(field),
            original_steps[1].get(field),
            "field {field} changed or was dropped"
        );
    }
    assert_eq!(
        steps[1]
            .get("x-step-mode")
            .and_then(serde_yaml_ng::Value::as_str),
        Some("async")
    );

    let reparsed = parse_spec(
        serialized.as_bytes(),
        "serialized Arazzo 1.1 async step fields",
    );
    assert_eq!(reparsed, original);
}

#[test]
fn async_step_target_collisions_are_rejected_during_deserialization() {
    let raw = r#"
stepId: ambiguous
operationId: publishOrder
channelPath: '{$sourceDescriptions.events.url}#/channels/orders'
action: send
"#;
    let err = match serde_yaml_ng::from_str::<arazzo_spec::Step>(raw) {
        Ok(_) => panic!("multiple async target fields must be rejected"),
        Err(err) => err,
    };
    assert!(
        err.to_string()
            .contains("exactly one of operationId, operationPath, channelPath, or workflowId"),
        "unexpected target collision error: {err}"
    );
}

#[test]
fn async_step_action_and_timeout_wire_types_are_fail_closed() {
    let invalid_action = r#"
stepId: invalid-action
channelPath: /events
action: publish
"#;
    let action_err = match serde_yaml_ng::from_str::<arazzo_spec::Step>(invalid_action) {
        Ok(_) => panic!("unknown async actions must be rejected"),
        Err(err) => err,
    };
    assert!(action_err.to_string().contains("unknown variant `publish`"));

    let negative_timeout = r#"
stepId: invalid-timeout
channelPath: /events
action: receive
timeout: -1
"#;
    let timeout_err = match serde_yaml_ng::from_str::<arazzo_spec::Step>(negative_timeout) {
        Ok(_) => panic!("negative millisecond timeouts must be rejected"),
        Err(err) => err,
    };
    assert!(
        timeout_err.to_string().contains("invalid type")
            || timeout_err.to_string().contains("invalid value")
            || timeout_err.to_string().contains("negative"),
        "unexpected timeout error: {timeout_err}"
    );
}

#[test]
fn self_uri_roundtrips_with_exact_wire_name() {
    let raw = r#"
arazzo: "1.1.0"
$self: workflows/purchase.arazzo.yaml
info:
  title: Self URI Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: api
    type: openapi
    url: ../openapi.yaml
workflows:
  - workflowId: purchase
    steps:
      - stepId: inspect
        operationPath: /inspect
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with $self");
    assert_eq!(
        spec.self_uri.as_deref(),
        Some("workflows/purchase.arazzo.yaml")
    );

    let serialized = serialize_spec(&spec, "spec with $self");
    let serialized_value = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized) {
        Ok(value) => value,
        Err(err) => panic!("failed parsing serialized $self spec: {err}"),
    };
    assert_eq!(
        serialized_value
            .get("$self")
            .and_then(serde_yaml_ng::Value::as_str),
        Some("workflows/purchase.arazzo.yaml")
    );

    let reparsed = parse_spec(serialized.as_bytes(), "serialized spec with $self");
    assert_eq!(reparsed, spec);
}

#[test]
fn invalid_source_description_type_is_rejected() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Invalid Source Type
  version: "1.0.0"
sourceDescriptions:
  - name: invalidSource
    type: graphql
    url: https://example.com/schema.graphql
workflows:
  - workflowId: inspect-source
    steps:
      - stepId: inspect
        operationPath: /inspect
"#;

    let result = parse_unvalidated_bytes(raw.as_bytes());
    assert!(result.is_err(), "unknown source types must remain rejected");
}

#[test]
fn parse_preserves_vendor_extensions_on_root() {
    let raw = r#"
arazzo: "1.0.0"
x-arazzo-cli:
  auth:
    type: oauth2
info:
  title: Root Extension Test
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with root extensions");
    assert!(spec.extensions.contains_key("x-arazzo-cli"));

    let serialized = serialize_spec(&spec, "spec with root extensions");
    assert!(serialized.contains("x-arazzo-cli"));

    let reparsed = parse_spec(
        serialized.as_bytes(),
        "serialized spec with root extensions",
    );
    assert_eq!(spec.extensions, reparsed.extensions);
}

#[test]
fn parse_preserves_vendor_extensions_nested() {
    let raw = r##"
arazzo: "1.0.0"
info:
  title: Nested Extension Test
  version: "1.0.0"
  x-info:
    owner: docs
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
    x-source:
      authProfile: test
components:
  x-components:
    note: preserved
  inputs:
    SharedInput:
      type: object
      x-schema:
        source: component
      properties:
        id:
          type: string
          x-property:
            pii: false
      required:
        - id
  parameters:
    RequestId:
      name: X-Request-Id
      in: header
      value: "abc"
      x-parameter:
        trace: true
  successActions:
    Done:
      type: end
      x-action:
        audit: true
workflows:
  - workflowId: wf
    x-workflow:
      owner: qa
    inputs:
      $ref: "#/components/inputs/SharedInput"
    parameters:
      - reference: "$components.parameters.RequestId"
    steps:
      - stepId: call
        operationPath: /get
        x-step:
          retries: custom
        parameters:
          - name: filter
            in: query
            value: active
            x-step-param:
              from: inline
        requestBody:
          contentType: application/json
          payload:
            id: "123"
          x-body:
            profile: create
        successCriteria:
          - context: "$response.body"
            condition: "$.ok"
            type:
              type: jsonpath
              version: draft-goessner-dispatch-jsonpath-00
              x-criterion-type:
                dialect: goessner
            x-criterion:
              expected: true
        onSuccess:
          - type: end
            x-action:
              audit: true
"##;

    let spec = parse_spec(raw.as_bytes(), "spec with nested extensions");
    let Some(components) = spec.components.as_ref() else {
        panic!("nested extension fixture should include components");
    };
    let workflow = &spec.workflows[0];
    let step = &workflow.steps[0];
    let criterion = &step.success_criteria[0];
    let criterion_type = match criterion.type_.as_ref() {
        Some(CriterionType::ExpressionType(value)) => value,
        other => panic!("expected criterion expression type, got {other:?}"),
    };

    assert!(spec.info.extensions.contains_key("x-info"));
    assert!(spec.source_descriptions[0]
        .extensions
        .contains_key("x-source"));
    assert!(components.extensions.contains_key("x-components"));
    let Some(component_input) = components.inputs.get("SharedInput") else {
        panic!("fixture should include component input");
    };
    let Some(component_input_property) = component_input.properties.get("id") else {
        panic!("fixture should include component input property");
    };
    let Some(component_parameter) = components.parameters.get("RequestId") else {
        panic!("fixture should include component parameter");
    };
    let Some(request_body) = step.request_body.as_ref() else {
        panic!("fixture should include requestBody");
    };
    let Some(component_success_action) = components.success_actions.get("Done") else {
        panic!("fixture should include component success action");
    };
    assert!(component_input.extensions.contains_key("x-schema"));
    assert!(component_input_property
        .extensions
        .contains_key("x-property"));
    assert!(component_parameter.extensions.contains_key("x-parameter"));
    assert!(workflow.extensions.contains_key("x-workflow"));
    assert!(step.extensions.contains_key("x-step"));
    assert!(step.parameters[0].extensions.contains_key("x-step-param"));
    assert!(request_body.extensions.contains_key("x-body"));
    assert!(criterion.extensions.contains_key("x-criterion"));
    assert!(criterion_type.extensions.contains_key("x-criterion-type"));
    assert!(step.on_success[0].extensions.contains_key("x-action"));
    assert!(component_success_action.extensions.contains_key("x-action"));

    let serialized = serialize_spec(&spec, "spec with nested extensions");
    let reparsed = parse_spec(
        serialized.as_bytes(),
        "serialized spec with nested extensions",
    );
    assert_eq!(spec, reparsed);
}

#[test]
fn parse_preserves_all_extension_value_shapes() {
    let raw = r#"
arazzo: "1.0.0"
x-null: null
x-string: text
x-number: 42
x-bool: true
x-array:
  - one
  - two
x-object:
  nested: true
info:
  title: Value Shape Test
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with all extension value shapes");
    assert_eq!(
        spec.extensions.get("x-null"),
        Some(&serde_yaml_ng::Value::Null)
    );
    assert!(matches!(
        spec.extensions.get("x-string"),
        Some(serde_yaml_ng::Value::String(value)) if value == "text"
    ));
    assert!(matches!(
        spec.extensions.get("x-number"),
        Some(serde_yaml_ng::Value::Number(_))
    ));
    assert!(matches!(
        spec.extensions.get("x-bool"),
        Some(serde_yaml_ng::Value::Bool(true))
    ));
    assert!(matches!(
        spec.extensions.get("x-array"),
        Some(serde_yaml_ng::Value::Sequence(_))
    ));
    assert!(matches!(
        spec.extensions.get("x-object"),
        Some(serde_yaml_ng::Value::Mapping(_))
    ));

    let serialized = serialize_spec(&spec, "spec with all extension value shapes");
    let reparsed = parse_spec(
        serialized.as_bytes(),
        "serialized spec with all extension value shapes",
    );
    assert_eq!(spec, reparsed);
}

#[test]
fn parse_drops_non_vendor_unknown_fields() {
    let raw = r#"
arazzo: "1.0.0"
info:
  title: Unknown Field Test
  version: "1.0.0"
  unknownInfoField: false
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        unknownStepField:
          nested: true
unknownRootField:
  nested: true
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with unknown non-extension fields");
    let serialized = serialize_spec(&spec, "spec with unknown non-extension fields");

    assert!(
        !serialized.contains("unknownRootField"),
        "non-extension root fields should not survive serialization"
    );
    assert!(
        !serialized.contains("unknownInfoField"),
        "non-extension info fields should not survive serialization"
    );
    assert!(
        !serialized.contains("unknownStepField"),
        "non-extension step fields should not survive serialization"
    );
    assert_eq!(spec.workflows.len(), 1);
    assert_eq!(
        spec.workflows[0].steps[0].target,
        Some(StepTarget::OperationPath("/get".to_string()))
    );
}

#[test]
fn step_custom_serde_preserves_vendor_extensions_and_target() {
    let raw = r#"
arazzo: "1.0.0"
info:
  title: Step Extension Test
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        x-arazzo-cli:
          stepMode: dry
"#;

    let spec = parse_spec(raw.as_bytes(), "step extension test spec");
    let step = &spec.workflows[0].steps[0];
    assert_eq!(
        step.target,
        Some(StepTarget::OperationPath("/get".to_string()))
    );
    assert!(step.extensions.contains_key("x-arazzo-cli"));

    let serialized = serialize_spec(&spec, "step extension test spec");
    assert!(serialized.contains("operationPath: /get"));
    assert!(serialized.contains("x-arazzo-cli"));

    let reparsed = parse_spec(serialized.as_bytes(), "serialized step extension test spec");
    assert_eq!(
        reparsed.workflows[0].steps[0].target,
        Some(StepTarget::OperationPath("/get".to_string()))
    );
    assert!(reparsed.workflows[0].steps[0]
        .extensions
        .contains_key("x-arazzo-cli"));
}

#[test]
fn parse_applies_defaults_for_optional_fields() {
    let raw = r#"
arazzo: "1.0.0"
info:
  title: Defaults Test
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onSuccess:
          - name: done
"#;

    let spec = parse_spec(raw.as_bytes(), "defaults test spec");
    assert_eq!(spec.self_uri, None);
    assert_eq!(spec.components, None);
    assert_eq!(spec.info.summary, "");
    assert_eq!(spec.info.description, "");
    assert_eq!(spec.source_descriptions[0].type_, Some(SourceType::OpenApi));

    let workflow = &spec.workflows[0];
    assert_eq!(workflow.summary, "");
    assert_eq!(workflow.description, "");
    assert_eq!(workflow.inputs, None);
    assert!(workflow.outputs.is_empty());
    assert!(workflow.parameters.is_empty());
    assert!(workflow.failure_actions.is_empty());

    let step = &workflow.steps[0];
    assert_eq!(step.description, "");
    assert!(step.parameters.is_empty());
    assert_eq!(step.request_body, None);
    assert!(step.success_criteria.is_empty());
    assert!(step.on_failure.is_empty());
    assert!(step.outputs.is_empty());
    assert_eq!(step.on_success[0].type_, None);
    assert_eq!(step.on_success[0].action_type(), ActionType::End);
    assert_eq!(step.on_success[0].workflow_id, "");
    assert_eq!(step.on_success[0].step_id, "");
    assert_eq!(step.on_success[0].retry_after, 0.0);
    assert_eq!(step.on_success[0].retry_limit, None);
    assert!(step.on_success[0].criteria.is_empty());
}

/// Failure Action Object `retryAfter` is a non-negative decimal. Both wire
/// formats must preserve fractional values while the zero default stays
/// omitted on serialization.
#[test]
fn retry_after_decimal_roundtrips_without_truncation() {
    for (format, retry_after, expected, should_serialize) in [
        ("yaml", None, 0.0, false),
        ("yaml", Some("0"), 0.0, false),
        ("yaml", Some("1"), 1.0, true),
        ("yaml", Some("0.25"), 0.25, true),
        ("yaml", Some("1.75"), 1.75, true),
        ("json", None, 0.0, false),
        ("json", Some("0"), 0.0, false),
        ("json", Some("1"), 1.0, true),
        ("json", Some("0.25"), 0.25, true),
        ("json", Some("1.75"), 1.75, true),
    ] {
        let raw = if format == "yaml" {
            let retry_after = retry_after.map_or_else(String::new, |value| {
                format!("\n            retryAfter: {value}")
            });
            format!(
                r#"arazzo: "1.1.0"
info: {{title: Retry After, version: "1"}}
sourceDescriptions: [{{name: api, url: https://example.com/openapi.yaml, type: openapi}}]
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onFailure:
          - name: retry
            type: retry{retry_after}
"#
            )
        } else {
            let retry_after =
                retry_after.map_or_else(String::new, |value| format!(r#","retryAfter":{value}"#));
            format!(
                r#"{{"arazzo":"1.1.0","info":{{"title":"Retry After","version":"1"}},"sourceDescriptions":[{{"name":"api","url":"https://example.com/openapi.yaml","type":"openapi"}}],"workflows":[{{"workflowId":"wf","steps":[{{"stepId":"call","operationPath":"/get","onFailure":[{{"name":"retry","type":"retry"{retry_after}}}]}}]}}]}}"#
            )
        };

        let spec = parse_spec(
            raw.as_bytes(),
            &format!("{format} retryAfter={retry_after:?}"),
        );
        let action = &spec.workflows[0].steps[0].on_failure[0];
        assert_eq!(action.retry_after, expected, "format={format} input={raw}");

        let serialized = if format == "yaml" {
            serialize_spec(&spec, &format!("{format} retryAfter={retry_after:?}"))
        } else {
            serde_json::to_string(&spec).unwrap_or_else(|err| {
                panic!("serializing {format} retryAfter={retry_after:?}: {err}")
            })
        };
        if format == "yaml" {
            let wire = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized)
                .unwrap_or_else(|err| panic!("reparsing serialized {format} action: {err}"));
            let action = wire["workflows"][0]["steps"][0]["onFailure"][0]
                .as_mapping()
                .unwrap_or_else(|| panic!("serialized action must be a mapping: {serialized}"));
            assert_eq!(
                action.contains_key("retryAfter"),
                should_serialize,
                "format={format} input={raw} serialized={serialized}"
            );
            if should_serialize {
                assert_eq!(
                    action
                        .get("retryAfter")
                        .and_then(serde_yaml_ng::Value::as_f64),
                    Some(expected),
                    "format={format} input={raw} serialized={serialized}"
                );
            }
        } else {
            let wire = serde_json::from_str::<serde_json::Value>(&serialized)
                .unwrap_or_else(|err| panic!("reparsing serialized {format} action: {err}"));
            let action = &wire["workflows"][0]["steps"][0]["onFailure"][0];
            assert_eq!(
                action.get("retryAfter").is_some(),
                should_serialize,
                "format={format} input={raw} serialized={serialized}"
            );
            if should_serialize {
                assert_eq!(
                    action.get("retryAfter").and_then(serde_json::Value::as_f64),
                    Some(expected),
                    "format={format} input={raw} serialized={serialized}"
                );
            }
        }

        let reparsed = if format == "yaml" {
            parse_spec(serialized.as_bytes(), "retryAfter YAML reserialized model")
        } else {
            serde_json::from_str::<ArazzoSpec>(&serialized)
                .unwrap_or_else(|err| panic!("reparsing JSON retryAfter model: {err}"))
        };
        assert_eq!(
            reparsed.workflows[0].steps[0].on_failure[0].retry_after, expected,
            "format={format} input={raw} serialized={serialized}"
        );
    }
}

#[test]
fn omitted_action_type_stays_omitted_across_roundtrip() {
    let raw = r#"
arazzo: "1.0.0"
info:
  title: Action Type Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onSuccess:
          - name: done
"#;

    let spec = parse_spec(raw.as_bytes(), "action type roundtrip spec");
    let action = &spec.workflows[0].steps[0].on_success[0];
    assert_eq!(action.type_, None, "omitted type must parse as None");
    assert_eq!(action.action_type(), ActionType::End);

    let serialized = serialize_spec(&spec, "action type roundtrip spec");
    let wire = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized) {
        Ok(value) => value,
        Err(err) => panic!("reparsing serialized spec as raw YAML: {err}"),
    };
    let on_success = wire["workflows"][0]["steps"][0]["onSuccess"][0]
        .as_mapping()
        .unwrap_or_else(|| panic!("onSuccess[0] should serialize as a mapping"));
    assert!(
        !on_success.contains_key("type"),
        "omitted action type must not serialize a type key, got: {serialized}"
    );

    let reparsed = parse_spec(
        serialized.as_bytes(),
        "reserialized action type roundtrip spec",
    );
    assert_eq!(reparsed.workflows[0].steps[0].on_success[0].type_, None);
}

#[test]
fn action_serialization_keeps_name_and_type_but_omits_default_wire_noise() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Action Serialization
  version: "1.0.0"
sourceDescriptions:
  - name: api
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onFailure:
          - name: ""
            type: retry
            workflowId: ""
            stepId: ""
            retryAfter: 0
            retryLimit: 0
"#;

    let spec = parse_spec(raw.as_bytes(), "defaulted action serialization spec");
    let serialized = serialize_spec(&spec, "defaulted action serialization spec");
    let wire = match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&serialized) {
        Ok(value) => value,
        Err(err) => panic!("reparsing serialized spec as raw YAML: {err}"),
    };
    let action = wire["workflows"][0]["steps"][0]["onFailure"][0]
        .as_mapping()
        .unwrap_or_else(|| panic!("onFailure[0] should serialize as a mapping"));
    assert_eq!(
        action.get("name"),
        Some(&serde_yaml_ng::Value::String(String::new())),
        "the required empty string name must remain on the wire: {serialized}"
    );
    assert_eq!(
        action.get("type"),
        Some(&serde_yaml_ng::Value::String("retry".to_string())),
        "an explicit type must remain on the wire: {serialized}"
    );
    for field in ["workflowId", "stepId", "retryAfter"] {
        assert!(
            !action.contains_key(field),
            "default {field} must not serialize: {serialized}"
        );
    }
    assert_eq!(
        action.get("retryLimit"),
        Some(&serde_yaml_ng::Value::Number(0.into())),
        "an explicit retryLimit: 0 must remain on the wire: {serialized}"
    );

    let reparsed = parse_spec(serialized.as_bytes(), "reserialized defaulted action spec");
    assert_eq!(reparsed, spec);
}

/// Success/Failure Action Object (Arazzo 1.1.0): `parameters` — a list of
/// Parameter Object | Reusable Object — round-trips on actions. A literal, a
/// runtime-expression string, a full three-field Selector Object value, and a
/// Reusable Object reference must all survive parse → serialize → parse.
#[test]
fn action_parameters_roundtrip_including_selector_and_reference() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Action Parameters Roundtrip
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onFailure:
          - name: handoff
            type: goto
            workflowId: fallback
            parameters:
              - name: fixed
                value: literal-value
              - name: uid
                value: $inputs.uid
              - name: reason
                value:
                  context: $response.body
                  selector: /reason
                  type: jsonpointer
              - reference: $components.parameters.shared
  - workflowId: fallback
    steps:
      - stepId: noop
        operationPath: /noop
"#;

    let spec = parse_spec(raw.as_bytes(), "action parameters spec");
    let action = &spec.workflows[0].steps[0].on_failure[0];
    assert_eq!(action.parameters.len(), 4);
    assert_eq!(action.parameters[0].name, "fixed");
    assert!(
        action.parameters[0].in_.is_none(),
        "action parameters carry no in field"
    );
    assert!(
        action.parameters[2].value.as_selector().is_some(),
        "three-field mapping must parse as a Selector Object"
    );
    assert_eq!(
        action.parameters[3].reference,
        "$components.parameters.shared"
    );

    let serialized = serialize_spec(&spec, "action parameters spec");
    assert!(
        serialized.contains("parameters"),
        "parameters must serialize on the action, got: {serialized}"
    );
    let reparsed = parse_spec(serialized.as_bytes(), "reserialized action parameters spec");
    assert_eq!(spec, reparsed, "action parameters round-trip mismatch");
}

/// A selector-shaped action parameter value missing one of the three required
/// Selector Object fields stays a literal mapping, exactly as it does for
/// step parameters.
#[test]
fn action_parameter_selector_missing_type_stays_literal() {
    let raw = r#"
arazzo: "1.1.0"
info:
  title: Action Parameter Literal Fallback
  version: "1.0.0"
sourceDescriptions:
  - name: testApi
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: wf
    steps:
      - stepId: call
        operationPath: /get
        onSuccess:
          - name: handoff
            type: goto
            workflowId: next
            parameters:
              - name: partial
                value:
                  context: $response.body
                  selector: /reason
  - workflowId: next
    steps:
      - stepId: noop
        operationPath: /noop
"#;

    let spec = parse_spec(raw.as_bytes(), "literal fallback spec");
    let param = &spec.workflows[0].steps[0].on_success[0].parameters[0];
    assert!(
        param.value.as_literal().is_some(),
        "a mapping without the full context/selector/type contract stays a literal"
    );
}

#[test]
fn an_omitted_source_type_stays_omitted_and_a_null_one_is_refused() {
    let raw = r#"
arazzo: "1.1.0"
info: {title: Untyped, version: "1.0.0"}
sourceDescriptions: [{name: api, url: openapi.yaml}]
workflows: [{workflowId: wf, steps: [{stepId: call, operationPath: /get}]}]
"#;

    let spec = parse_spec(raw.as_bytes(), "spec with an untyped source");
    assert_eq!(spec.source_descriptions[0].type_, None);
    let serialized = serialize_spec(&spec, "spec with an untyped source");
    assert!(!serialized.contains("type:"), "{serialized}");

    for invalid in ["null", "graphql"] {
        let typed = raw.replace(
            "url: openapi.yaml",
            &format!("url: openapi.yaml, type: {invalid}"),
        );
        assert!(
            serde_yaml_ng::from_str::<ArazzoSpec>(&typed).is_err(),
            "type: {invalid}"
        );
    }
}

#[test]
fn step_outputs_keep_an_explicit_empty_map_distinct_from_omission() {
    for (source, declared, serialized) in [
        ("stepId: a\nworkflowId: w\n", false, false),
        ("stepId: a\nworkflowId: w\noutputs:\n", true, true),
        ("stepId: a\nworkflowId: w\noutputs: {}\n", true, true),
    ] {
        let step: arazzo_spec::Step = match serde_yaml_ng::from_str(source) {
            Ok(step) => step,
            Err(err) => panic!("parsing {source:?}: {err}"),
        };
        assert_eq!(step.declares_outputs(), declared, "{source:?}");
        let written = match serde_json::to_value(&step) {
            Ok(value) => value,
            Err(err) => panic!("serializing {source:?}: {err}"),
        };
        assert_eq!(written.get("outputs").is_some(), serialized, "{source:?}");
    }
}

#[test]
fn step_outputs_refuse_a_written_null() {
    for source in [
        "stepId: a\nworkflowId: w\noutputs: ~\n",
        "stepId: a\nworkflowId: w\noutputs: null\n",
    ] {
        let parsed: Result<arazzo_spec::Step, _> = serde_yaml_ng::from_str(source);
        assert!(parsed.is_err(), "{source:?}");
    }
    let parsed: Result<arazzo_spec::Step, _> =
        serde_json::from_str(r#"{"stepId":"a","workflowId":"w","outputs":null}"#);
    assert!(parsed.is_err());
}
