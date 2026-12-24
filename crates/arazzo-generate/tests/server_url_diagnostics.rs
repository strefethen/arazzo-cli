#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use arazzo_generate::crud::{generate_crud, GenerateOutput};
use serde_json::{json, Value};

const DOCUMENT_URL: &str = "../api/widgets.openapi.yaml";
const MISSING: &str =
    "no servers defined in the OpenAPI spec; add a `servers` entry with an absolute URL";
const EMPTY: &str = "server URL is empty; provide an absolute URL in the `servers` array";

fn generate(servers: Option<Value>) -> Result<GenerateOutput, String> {
    let operation =
        |id: &str| json!({"operationId": id, "responses": {"200": {"description": "Success"}}});
    let mut document = json!({
        "openapi": "3.0.3",
        "info": {"title": "Widgets", "version": "1"},
        "paths": {"/widgets": {
            "get": operation("listWidgets"),
            "post": operation("createWidgets")
        }}
    });
    if let Some(servers) = servers {
        document["servers"] = servers;
    }
    let openapi = serde_json::from_value(document).expect("self-contained OpenAPI 3.0 document");
    generate_crud(&openapi, "widgets.openapi.yaml", DOCUMENT_URL)
}

fn literal(url: &str) -> Option<Value> {
    Some(json!([{"url": url}]))
}

fn variable(default: &str) -> Option<Value> {
    Some(json!([{"url": "{base}", "variables": {"base": {"default": default}}}]))
}

fn error_for(servers: Option<Value>) -> String {
    match generate(servers) {
        Ok(_) => "generation succeeded".to_string(),
        Err(error) => error,
    }
}

fn slash_message(url: &str) -> String {
    format!(
        "server URL \"{url}\" is relative; use an absolute URL (e.g. https://api.example.com{url})"
    )
}

fn relative_message(url: &str) -> String {
    format!("server URL \"{url}\" is relative; generate requires an absolute URL (e.g. https://api.example.com/v1)")
}

fn assert_same_document(output: &GenerateOutput, control: &GenerateOutput) {
    assert_eq!(output.spec.source_descriptions[0].url, DOCUMENT_URL);
    assert_eq!(
        serde_json::to_value(&output.spec).expect("spec serializes"),
        serde_json::to_value(&control.spec).expect("spec serializes")
    );
    assert_eq!(output.resources, control.resources);
    assert_eq!(output.auth_type, control.auth_type);
}

#[test]
fn missing_and_authored_empty_servers_keep_their_messages() {
    assert_eq!(error_for(None), MISSING);
    assert_eq!(error_for(Some(json!([]))), MISSING);
    assert_eq!(error_for(literal("")), EMPTY);
}

#[test]
fn slash_prefixed_servers_keep_their_message() {
    for url in ["/", "/v1", "//api.example.test/v1"] {
        assert_eq!(error_for(literal(url)), slash_message(url), "{url}");
    }
    assert_eq!(error_for(variable("/v1")), slash_message("/v1"));
}

#[test]
fn every_other_relative_server_is_refused() {
    for url in [
        ".",
        "..",
        "./v1",
        "../v1",
        "v1",
        "api.example.test/v1",
        "?x=1",
        "#frag",
        "  ./v1  ",
        "   ",
    ] {
        assert_eq!(error_for(literal(url)), relative_message(url), "{url:?}");
    }
}

#[test]
fn relative_defaults_are_refused_after_substitution() {
    for default in ["./v1", ""] {
        assert_eq!(
            error_for(variable(default)),
            relative_message(default),
            "{default:?}"
        );
    }
}

#[test]
fn absolute_and_otherwise_unparsable_servers_generate_the_same_document() {
    let control = generate(literal("https://widgets.example.test")).expect("control generates");
    for url in ["https://", "https://[bad"] {
        let error = url::Url::parse(url).expect_err("parser rejects this URL");
        assert_ne!(error, url::ParseError::RelativeUrlWithoutBase, "{url}");
    }
    for url in [
        "https://api.example.test/v1/",
        "http://api.example.test",
        "mailto:ops@example.test",
        "urn:example:api",
        "https://",
        "https://[bad",
    ] {
        let output = generate(literal(url)).expect(url);
        assert_same_document(&output, &control);
        assert_eq!(output.warnings, control.warnings, "{url}");
    }
}

#[test]
fn absolute_default_keeps_the_substitution_warning() {
    let control = generate(literal("https://widgets.example.test")).expect("control generates");
    let output = generate(variable("https://api.example.test/v1/")).expect("default is absolute");
    assert_same_document(&output, &control);
    let mut expected = vec![
        "server variable \"base\" substituted with default \"https://api.example.test/v1/\""
            .to_string(),
    ];
    expected.extend(control.warnings.clone());
    assert_eq!(output.warnings, expected);
}

#[test]
fn only_the_first_server_is_considered() {
    let control = generate(literal("https://widgets.example.test")).expect("control generates");
    let output = generate(Some(
        json!([{"url": "https://api.example.test"}, {"url": "./v1"}]),
    ))
    .expect("first server is absolute");
    assert_same_document(&output, &control);
    assert_eq!(
        error_for(Some(
            json!([{"url": "./v1"}, {"url": "https://api.example.test"}])
        )),
        relative_message("./v1")
    );
}
