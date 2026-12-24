#![forbid(unsafe_code)]

//! URL assembly for the Arazzo 1.1.0 `in: querystring` parameter location.
//!
//! A `querystring` parameter supplies the *entire* query component as a single
//! already-encoded value. Every rule that follows from that — verbatim
//! insertion, a tolerated leading `?`, refusal of a target URL that already
//! carries a query, and refusal of a raw `#` — is pinned here, hermetically,
//! off the dry-run request plan.

use std::collections::BTreeMap;

use arazzo_runtime::{EngineBuilder, RuntimeErrorKind};
use arazzo_spec::{
    ArazzoSpec, Info, ParamLocation, Parameter, SourceDescription, SourceType, Step, StepTarget,
    Workflow,
};

const BASE: &str = "https://search.example.com/v1";
const SOURCES: &[(&str, &str)] = &[
    ("search", BASE),
    (
        "queried",
        "https://elsewhere.example.com/index?page=2&sort=asc",
    ),
    ("queriedEmpty", "https://elsewhere.example.com/index?page=2"),
    ("clean", "https://elsewhere.example.com"),
];

fn param(name: &str, location: ParamLocation, value: serde_yaml_ng::Value) -> Parameter {
    Parameter {
        name: name.to_string(),
        in_: Some(location),
        value: value.into(),
        ..Parameter::default()
    }
}

fn text(value: &str) -> serde_yaml_ng::Value {
    serde_yaml_ng::Value::String(value.to_string())
}

/// One step against `operation_path`, carrying `workflow_params` at the
/// workflow level and `step_params` at the step level.
fn spec_with(
    operation_path: &str,
    workflow_params: Vec<Parameter>,
    step_params: Vec<Parameter>,
) -> ArazzoSpec {
    ArazzoSpec {
        arazzo: "1.1.0".to_string(),
        info: Info {
            title: "querystring parameters".to_string(),
            version: "1.0.0".to_string(),
            ..Info::default()
        },
        source_descriptions: SOURCES
            .iter()
            .map(|(name, _)| SourceDescription {
                name: (*name).to_string(),
                url: format!("https://descriptions.example.test/{name}.yaml"),
                type_: Some(SourceType::OpenApi),
                ..SourceDescription::default()
            })
            .collect(),
        workflows: vec![Workflow {
            workflow_id: "wf".to_string(),
            parameters: workflow_params,
            steps: vec![Step {
                step_id: "probe".to_string(),
                target: Some(StepTarget::OperationPath(operation_path.to_string())),
                parameters: step_params,
                ..Step::default()
            }],
            ..Workflow::default()
        }],
        ..ArazzoSpec::default()
    }
}

struct Planned {
    url: String,
    warnings: Vec<String>,
}

fn plan(spec: ArazzoSpec) -> Result<Planned, (RuntimeErrorKind, String)> {
    plan_with_inputs(spec, BTreeMap::new())
}

fn plan_with_inputs(
    spec: ArazzoSpec,
    inputs: BTreeMap<String, serde_json::Value>,
) -> Result<Planned, (RuntimeErrorKind, String)> {
    let mut builder = EngineBuilder::new(spec).dry_run(true);
    for (name, base) in SOURCES {
        let document = serde_json::json!({
            "openapi": "3.0.3",
            "$self": format!("https://descriptions.example.test/{name}.yaml"),
            "info": {"title": "querystring fixture", "version": "1"},
            "servers": [{"url": base}],
            "paths": {
                "/index": {"get": {"responses": {"200": {"description": "OK"}}}},
                "/index/{id}": {
                    "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}],
                    "get": {"responses": {"200": {"description": "OK"}}}
                }
            }
        });
        builder = builder.openapi_spec(document.to_string().into_bytes(), None);
    }
    let engine = match builder.build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => panic!("building tokio runtime: {err}"),
    };
    let result = runtime.block_on(engine.execute_collect("wf", inputs));
    if let Err(err) = &result.outputs {
        return Err((err.kind, err.message.clone()));
    }
    let requests = result.dry_run_requests();
    assert_eq!(requests.len(), 1, "expected exactly one planned request");
    Ok(Planned {
        url: requests[0].url.clone(),
        warnings: requests[0].warnings.clone(),
    })
}

/// Plans a step whose only parameter is `in: querystring` with `value`.
fn plan_querystring(value: serde_yaml_ng::Value) -> Result<Planned, (RuntimeErrorKind, String)> {
    plan(spec_with(
        "{$sourceDescriptions.search.url}#/paths/~1index/get",
        Vec::new(),
        vec![param("filter", ParamLocation::Querystring, value)],
    ))
}

fn expect_plan(value: serde_yaml_ng::Value) -> Planned {
    match plan_querystring(value) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    }
}

/// The value becomes the query component as written: one `?`, no re-encoding of
/// the `=` and `&` that make it a query in the first place.
#[test]
fn querystring_value_becomes_the_query_component_verbatim() {
    let planned = expect_plan(text("q=red+shoes&limit=10"));

    assert_eq!(planned.url, format!("{BASE}/index?q=red+shoes&limit=10"));
    assert!(
        !planned.url.contains("%3D") && !planned.url.contains("%26"),
        "value was percent-encoded a second time: {}",
        planned.url
    );
    assert_eq!(
        planned.url.matches('?').count(),
        1,
        "expected exactly one '?': {}",
        planned.url
    );
    assert!(planned.warnings.is_empty(), "{:?}", planned.warnings);
}

/// Parameter Object: *"Runtime expressions can be embedded within the string
/// value using {} notation."* They resolve before the value becomes the query
/// component, and the resolved whole is still inserted verbatim.
#[test]
fn embedded_expressions_resolve_inside_the_querystring_value() {
    let planned = match plan_with_inputs(
        spec_with(
            "{$sourceDescriptions.search.url}#/paths/~1index/get",
            Vec::new(),
            vec![param(
                "filter",
                ParamLocation::Querystring,
                text("q={$inputs.q}&limit={$inputs.limit}"),
            )],
        ),
        BTreeMap::from([
            ("q".to_string(), serde_json::json!("red+shoes")),
            ("limit".to_string(), serde_json::json!(10)),
        ]),
    ) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    assert_eq!(planned.url, format!("{BASE}/index?q=red+shoes&limit=10"));
    assert!(planned.warnings.is_empty(), "{:?}", planned.warnings);
}

/// The author may write the value with or without the delimiter; both mean the
/// same query, and neither doubles the `?`.
#[test]
fn leading_question_mark_is_tolerated_and_not_doubled() {
    let with_mark = expect_plan(text("?q=red+shoes&limit=10"));
    let without_mark = expect_plan(text("q=red+shoes&limit=10"));

    assert_eq!(with_mark.url, without_mark.url);
    assert_eq!(with_mark.url, format!("{BASE}/index?q=red+shoes&limit=10"));
}

/// Percent-escapes the author already applied survive untouched; encoding them
/// again would turn `%20` into `%2520`.
#[test]
fn already_encoded_escapes_are_not_encoded_again() {
    let planned = expect_plan(text("q=red%20shoes&tag=a%26b"));

    assert_eq!(planned.url, format!("{BASE}/index?q=red%20shoes&tag=a%26b"));
    assert!(!planned.url.contains("%25"), "{}", planned.url);
}

/// A raw `#` would end the query and start a fragment, silently truncating the
/// request. Only the author can say whether they meant `%23`, so this fails
/// rather than guessing.
#[test]
fn raw_fragment_delimiter_is_refused() {
    let Err((kind, message)) = plan_querystring(text("q=red#shoes")) else {
        panic!("expected a raw '#' in a querystring value to fail");
    };

    assert_eq!(kind, RuntimeErrorKind::InvalidParameterValue);
    assert_eq!(kind.code(), "RUNTIME_INVALID_PARAMETER_VALUE");
    assert!(
        message.contains("filter") && message.contains("%23"),
        "message should name the parameter and the encoding: {message}"
    );
}

/// The escaped form is a perfectly ordinary query value and is left alone.
#[test]
fn encoded_fragment_delimiter_is_accepted() {
    let planned = expect_plan(text("q=red%23shoes"));

    assert_eq!(planned.url, format!("{BASE}/index?q=red%23shoes"));
}

/// `querystring` *is* the query component, so a target URL that already
/// carries one declares the query twice. Replacing or merging would send a
/// URL the author never wrote — the step fails and names both sides.
#[test]
fn querystring_with_a_pre_queried_target_fails_the_step() {
    let (kind, message) = match plan(spec_with(
        "{$sourceDescriptions.queried.url}#/paths/~1index/get",
        Vec::new(),
        vec![param(
            "filter",
            ParamLocation::Querystring,
            text("q=red&limit=10"),
        )],
    )) {
        Ok(planned) => panic!("expected the step to fail, got a plan for {}", planned.url),
        Err(err) => err,
    };

    assert_eq!(kind, RuntimeErrorKind::InvalidParameterValue);
    assert_eq!(kind.code(), "RUNTIME_INVALID_PARAMETER_VALUE");
    assert!(
        message.contains("filter") && message.contains("(parameters: \"page\", \"sort\")"),
        "expected the parameter and the target's query parameters to be named: {message}"
    );
    assert!(
        !message.contains("page=2") && !message.contains("sort=asc"),
        "expected no value from the target's query: {message}"
    );
}

/// An empty value is still a second declaration of the query component when
/// the target already carries one, so it fails the same way — silently
/// removing the author's query is exactly the surprise the error prevents.
#[test]
fn empty_querystring_value_with_a_pre_queried_target_fails_the_step() {
    let (kind, message) = match plan(spec_with(
        "{$sourceDescriptions.queriedEmpty.url}#/paths/~1index/get",
        Vec::new(),
        vec![param("filter", ParamLocation::Querystring, text(""))],
    )) {
        Ok(planned) => panic!("expected the step to fail, got a plan for {}", planned.url),
        Err(err) => err,
    };

    assert_eq!(kind, RuntimeErrorKind::InvalidParameterValue);
    assert!(
        message.contains("(parameters: \"page\")"),
        "expected the target's query parameter to be named: {message}"
    );
    assert!(
        !message.contains("page=2"),
        "expected no value from the target's query: {message}"
    );
}

/// An empty value against a clean target means no query at all, and must not
/// leave a bare `?` behind.
#[test]
fn empty_querystring_value_yields_no_query_component() {
    let planned = match plan(spec_with(
        "{$sourceDescriptions.clean.url}#/paths/~1index/get",
        Vec::new(),
        vec![param("filter", ParamLocation::Querystring, text(""))],
    )) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    assert_eq!(planned.url, "https://elsewhere.example.com/index");
}

/// A non-string is not a query component. Stringifying it would send
/// `{"a":1}` and call the parameter resolved; dropping it would send the
/// request with no query at all. Either way the wrong request goes out, so
/// every non-string, non-null type fails the step instead.
#[test]
fn non_string_value_fails_the_step() {
    let mapping = serde_yaml_ng::Value::Mapping({
        let mut mapping = serde_yaml_ng::Mapping::new();
        mapping.insert(text("q"), text("red"));
        mapping
    });
    let cases: [(serde_yaml_ng::Value, &str); 4] = [
        (mapping, "object"),
        (serde_yaml_ng::Value::Sequence(vec![text("q=red")]), "array"),
        (serde_yaml_ng::Value::Number(10.into()), "number"),
        (serde_yaml_ng::Value::Bool(true), "boolean"),
    ];

    for (value, type_name) in cases {
        let Err((kind, message)) = plan_querystring(value) else {
            panic!("expected a {type_name} querystring value to fail the step");
        };

        assert_eq!(kind, RuntimeErrorKind::InvalidParameterValue);
        assert_eq!(kind.code(), "RUNTIME_INVALID_PARAMETER_VALUE");
        assert!(
            message.contains("filter") && message.contains("probe") && message.contains(type_name),
            "message should name the parameter, the step, and the type: {message}"
        );
    }
}

/// Null is skipped in silence, exactly as an unset `in: query` parameter is.
#[test]
fn null_querystring_value_is_skipped_silently() {
    let planned = expect_plan(serde_yaml_ng::Value::Null);

    assert_eq!(planned.url, format!("{BASE}/index"));
    assert!(planned.warnings.is_empty(), "{:?}", planned.warnings);
}

/// parameter inheritance keys on `(name, in)`, so a workflow-level `query`
/// and a step-level `querystring` of the same name do not override one another
/// — both reach this step. `arazzo-validate` rejects that document; an
/// unvalidated spec reaching the engine still gets a defined URL, with the
/// dropped `query` parameter named.
#[test]
fn inherited_query_and_step_querystring_both_reach_the_step() {
    let planned = match plan(spec_with(
        "{$sourceDescriptions.search.url}#/paths/~1index/get",
        vec![param("q", ParamLocation::Query, text("inherited"))],
        vec![param(
            "q",
            ParamLocation::Querystring,
            text("q=step&limit=1"),
        )],
    )) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    assert_eq!(planned.url, format!("{BASE}/index?q=step&limit=1"));
    assert!(
        planned
            .warnings
            .iter()
            .any(|warning| warning.contains("dropped") && warning.contains("q")),
        "expected the dropped query parameter to be named: {:?}",
        planned.warnings
    );
}

/// A workflow-level `querystring` is inherited like any other parameter, and a
/// step-level one of the same name overrides it rather than fighting with it.
#[test]
fn step_level_querystring_overrides_the_inherited_one() {
    let planned = match plan(spec_with(
        "{$sourceDescriptions.search.url}#/paths/~1index/get",
        vec![param(
            "filter",
            ParamLocation::Querystring,
            text("q=inherited"),
        )],
        vec![param("filter", ParamLocation::Querystring, text("q=step"))],
    )) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    assert_eq!(planned.url, format!("{BASE}/index?q=step"));
}

/// Two `querystring` parameters with different names have different
/// parameter inheritance keys, so both reach this step. `arazzo-validate`
/// rejects that document; an unvalidated spec reaching the engine still gets a
/// defined URL — last one wins — with the discarded parameter named.
#[test]
fn two_querystring_parameters_keep_the_last_and_name_the_discarded_one() {
    let planned = match plan(spec_with(
        "{$sourceDescriptions.search.url}#/paths/~1index/get",
        vec![param("inherited", ParamLocation::Querystring, text("a=1"))],
        vec![param("filter", ParamLocation::Querystring, text("b=2"))],
    )) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    assert_eq!(planned.url, format!("{BASE}/index?b=2"));
    assert!(
        planned
            .warnings
            .iter()
            .any(|warning| { warning.contains("dropped") && warning.contains("\"inherited\"") }),
        "expected the discarded querystring parameter to be named: {:?}",
        planned.warnings
    );
}

/// The regression guard for every other location: adding `Querystring` to the
/// model must not have moved `path`, `query`, `header`, or `cookie`.
#[test]
fn other_parameter_locations_are_unchanged() {
    let planned = match plan(spec_with(
        "{$sourceDescriptions.search.url}#/paths/~1index~1%7Bid%7D/get",
        Vec::new(),
        vec![
            param("id", ParamLocation::Path, text("7")),
            param("q", ParamLocation::Query, text("red shoes")),
            param("X-Trace", ParamLocation::Header, text("abc")),
            param("session", ParamLocation::Cookie, text("xyz")),
        ],
    )) {
        Ok(planned) => planned,
        Err((kind, message)) => {
            panic!("expected a planned request, got {}: {message}", kind.code())
        }
    };

    // `query` still goes through form-urlencoding: the space becomes `+`.
    assert_eq!(planned.url, format!("{BASE}/index/7?q=red+shoes"));
}
