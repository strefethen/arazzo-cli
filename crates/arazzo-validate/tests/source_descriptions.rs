#![forbid(unsafe_code)]

use arazzo_validate::{parse_bytes_with_diagnostics, Diagnostic, Error, ValidationErrorKind};

fn document(source: &str, step: &str) -> String {
    format!(
        "arazzo: \"1.1.0\"\ninfo: {{title: Sources, version: \"1.0.0\"}}\nsourceDescriptions: [{source}]\nworkflows:\n  - workflowId: wf\n    steps: [{{stepId: request, {step}}}]\n"
    )
}

fn diagnostics(source: &str, step: &str) -> Vec<Diagnostic> {
    match parse_bytes_with_diagnostics(document(source, step).as_bytes()) {
        Ok((_, diagnostics)) => diagnostics,
        Err(Error::Validation(report)) => {
            report.errors.into_iter().chain(report.warnings).collect()
        }
        Err(error) => panic!("{source}: {error}"),
    }
}

fn at_url(url: &str) -> Vec<(ValidationErrorKind, String)> {
    diagnostics(
        &format!("{{name: api, url: {url}, type: openapi}}"),
        "operationId: fetch",
    )
    .into_iter()
    .map(|diagnostic| (diagnostic.kind, diagnostic.path))
    .collect()
}

#[test]
fn absolute_and_relative_source_urls_are_accepted() {
    for url in [
        "\"https://example.com/openapi.yaml\"",
        "\"urn:example:api\"",
        "\"openapi.yaml\"",
        "\"../specs/openapi.yaml#/paths\"",
        "\"/srv/openapi.yaml\"",
        "\"specs/open%20api.yaml\"",
    ] {
        assert_eq!(at_url(url), [], "{url}");
    }
}

#[test]
fn invalid_uri_references_fail_at_the_source_url_path() {
    for url in [
        "\"specs/%zz.yaml\"",
        "\"specs/%2\"",
        "\"open api.yaml\"",
        "\" openapi.yaml\"",
        "\"specs\\\\openapi.yaml\"",
        "\"https://exa mple.com/openapi.yaml\"",
    ] {
        assert_eq!(
            at_url(url),
            [(
                ValidationErrorKind::InvalidReference,
                "sourceDescriptions[0].url".to_string()
            )],
            "{url}"
        );
    }
}

#[test]
fn an_empty_source_url_reports_only_the_required_field() {
    assert_eq!(
        at_url("\"\""),
        [(
            ValidationErrorKind::MissingRequiredField,
            "sourceDescriptions[0].url".to_string()
        )]
    );
}

#[test]
fn an_omitted_source_type_is_accepted_by_every_source_dependent_check() {
    let untyped = "{name: api, url: openapi.yaml}";
    for step in [
        "operationId: fetch",
        "operationId: $sourceDescriptions.api.fetch",
        "operationPath: '{$sourceDescriptions.api.url}#/paths/~1x/get'",
        "channelPath: '{$sourceDescriptions.api.url}#/channels/orders', action: send",
    ] {
        let found = diagnostics(untyped, step);
        assert!(
            found
                .iter()
                .all(|diagnostic| !diagnostic.message.contains("type")),
            "{step}: {found:?}"
        );
    }
}

#[test]
fn an_omitted_source_type_cannot_vouch_for_an_external_workflow() {
    let found = diagnostics(
        "{name: child, url: child.yaml}",
        "workflowId: $sourceDescriptions.child.flow",
    );

    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, ValidationErrorKind::UnsupportedWorkflowId);
    assert_eq!(
        found[0].path,
        r#"workflow "wf" > step "request".workflowId"#
    );
    assert!(found[0].message.contains("unspecified"), "{found:?}");
}

#[test]
fn an_omitted_source_type_still_counts_as_a_non_arazzo_source() {
    let found = diagnostics(
        "{name: one, url: one.yaml}, {name: two, url: two.yaml}",
        "operationId: fetch",
    );

    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, ValidationErrorKind::InvalidStepTarget);
    assert_eq!(
        found[0].path,
        r#"workflow "wf" > step "request".operationId"#
    );
}
