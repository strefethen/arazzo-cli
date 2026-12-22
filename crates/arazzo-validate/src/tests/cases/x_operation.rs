    const X_OPERATION_SOURCES: &str = r#"sourceDescriptions:
  - name: api
    url: https://example.com/openapi.yaml
    type: openapi
"#;

    const X_OPERATION_RAW_STEP: &str = r#"      - stepId: raw
        x-operation: {method: GET, url: 'https://feed.example.com/latest'}
"#;

    const X_OPERATION_STEP_PATH: &str = "workflow \"wf\" > step \"raw\"";

    fn x_operation_document(sources: &str, steps: &str) -> String {
        format!(
            r#"arazzo: "1.1.0"
info:
  title: Raw steps
  version: "1.0.0"
{sources}workflows:
  - workflowId: wf
    steps:
{steps}"#
        )
    }

    fn x_operation_diagnostics(yaml: &str) -> Vec<Diagnostic> {
        match parse_bytes_with_diagnostics(yaml.as_bytes()) {
            Ok((_, warnings)) => warnings,
            Err(Error::Validation(report)) => {
                report.errors.into_iter().chain(report.warnings).collect()
            }
            Err(error) => panic!("document must decode: {error}\n{yaml}"),
        }
    }

    fn x_operation_step_diagnostics(value: &str, fields: &str) -> Vec<Diagnostic> {
        x_operation_diagnostics(&x_operation_document(
            X_OPERATION_SOURCES,
            &format!("      - stepId: raw\n        x-operation: {value}\n{fields}"),
        ))
    }

    fn assert_single_x_operation_error(
        diagnostics: &[Diagnostic],
        kind: ValidationErrorKind,
        field: &str,
        message: &str,
    ) {
        assert_eq!(
            diagnostics,
            [Diagnostic {
                severity: Severity::Error,
                kind,
                path: format!("{X_OPERATION_STEP_PATH}.{field}"),
                message: format!("{X_OPERATION_STEP_PATH}.{message}"),
            }]
        );
    }

    #[test]
    fn a_document_mixing_raw_and_standard_steps_has_no_diagnostic() {
        let steps = r#"      - stepId: feed
        x-operation: {method: get, url: 'HTTPS://feed.example.com/latest?limit=1'}
        x-response-charset: utf-8
        successCriteria:
          - condition: $statusCode == 200
        outputs:
          title: $response.body#/title
          next: $response.body#/next
      - stepId: follow
        x-operation: {method: GET, url: $steps.feed.outputs.next}
      - stepId: item
        x-operation: {method: PURGE, url: 'https://{$inputs.host}/items/{id}'}
        parameters:
          - {name: id, in: path, value: 7}
          - {name: q, in: query, value: rust}
          - {name: X-Trace, in: header, value: on}
        requestBody:
          contentType: application/json
          payload: {title: $steps.feed.outputs.title}
      - stepId: whole-query
        x-operation: {method: GET, url: 'https://feed.example.com/search'}
        parameters:
          - {name: all, in: querystring, value: a=b}
      - stepId: submit
        operationId: submitTitle
        parameters:
          - {name: title, in: query, value: $steps.feed.outputs.title}
"#;
        assert_eq!(
            x_operation_diagnostics(&x_operation_document(X_OPERATION_SOURCES, steps)),
            []
        );
    }

    #[test]
    fn a_malformed_x_operation_is_an_invalid_step_target() {
        for (value, message) in [
            ("~", "x-operation must be a mapping with exactly the fields method and url"),
            ("GET", "x-operation must be a mapping with exactly the fields method and url"),
            ("{method: GET}", "x-operation.url is required"),
            ("{url: 'https://a.example.com'}", "x-operation.method is required"),
            (
                "{method: GET, url: 'https://a.example.com', headers: {}}",
                "x-operation has unsupported field \"headers\"; only method and url are allowed",
            ),
            (
                "{method: GET, url: 7}",
                "x-operation.url must be a non-empty string",
            ),
            (
                "{method: '', url: 'https://a.example.com'}",
                "x-operation.method must be a non-empty string",
            ),
            (
                "{method: 'GET IT', url: 'https://a.example.com'}",
                "x-operation.method must be an HTTP method token",
            ),
        ] {
            assert_single_x_operation_error(
                &x_operation_step_diagnostics(value, ""),
                ValidationErrorKind::InvalidStepTarget,
                "x-operation",
                message,
            );
        }
    }

    #[test]
    fn action_on_a_raw_step_is_an_error() {
        for action in ["send", "receive"] {
            assert_single_x_operation_error(
                &x_operation_step_diagnostics(
                    "{method: GET, url: 'https://feed.example.com'}",
                    &format!("        action: {action}\n"),
                ),
                ValidationErrorKind::InvalidAsyncStep,
                "action",
                "action is not applicable to x-operation targets",
            );
        }
    }

    #[test]
    fn a_literal_x_operation_url_needs_an_http_scheme() {
        for url in [
            "feed.example.com/latest",
            "/latest",
            "ftp://feed.example.com/latest",
            "https:/feed.example.com/latest",
            "//feed.example.com/$latest",
        ] {
            let diagnostics =
                x_operation_step_diagnostics(&format!("{{method: GET, url: '{url}'}}"), "");
            assert_single_x_operation_error(
                &diagnostics,
                ValidationErrorKind::InvalidStepTarget,
                "x-operation.url",
                "x-operation.url must begin with http:// or https://",
            );
            assert!(!diagnostics[0].message.contains(url), "{diagnostics:?}");
        }
    }

    #[test]
    fn a_non_literal_x_operation_url_raises_no_scheme_diagnostic() {
        for url in [
            "$inputs.feed",
            "{$inputs.base}/latest",
            "{host}/latest",
            "ftp://{host}/latest",
        ] {
            assert_eq!(
                x_operation_step_diagnostics(&format!("{{method: GET, url: '{url}'}}"), ""),
                [],
                "{url}"
            );
        }
    }

    #[test]
    fn broken_expression_syntax_in_an_x_operation_url_is_an_invalid_expression() {
        for url in [
            "https://feed.example.com/{$nope.id}",
            "https://feed.example.com/{$inputs.id",
            "{$inputs.}/latest",
        ] {
            let diagnostics =
                x_operation_step_diagnostics(&format!("{{method: GET, url: '{url}'}}"), "");
            assert_eq!(diagnostics.len(), 1, "{url}: {diagnostics:?}");
            assert_eq!(diagnostics[0].severity, Severity::Error);
            assert_eq!(diagnostics[0].kind, ValidationErrorKind::InvalidExpression);
            assert_eq!(
                diagnostics[0].path,
                format!("{X_OPERATION_STEP_PATH}.x-operation.url")
            );
        }
    }

    #[test]
    fn raw_step_parameters_follow_the_operation_rules() {
        for (parameters, field, message) in [
            (
                "[{name: q, value: rust}]",
                "parameters[0].in",
                ".in is required when the Step targets an operation",
            ),
            (
                "[{name: q, in: query, value: rust}, {name: all, in: querystring, value: a=b}]",
                "parameters",
                "cannot coexist with query parameters",
            ),
            (
                "[{name: a, in: querystring, value: a=b}, {name: b, in: querystring, value: c=d}]",
                "parameters",
                "more than one in: querystring parameter",
            ),
        ] {
            let diagnostics = x_operation_step_diagnostics(
                "{method: GET, url: 'https://feed.example.com'}",
                &format!("        parameters: {parameters}\n"),
            );
            assert_eq!(diagnostics.len(), 1, "{parameters}: {diagnostics:?}");
            assert_eq!(diagnostics[0].severity, Severity::Error);
            assert_eq!(
                diagnostics[0].kind,
                ValidationErrorKind::InvalidParameterLocation
            );
            assert_eq!(
                diagnostics[0].path,
                format!("{X_OPERATION_STEP_PATH}.{field}")
            );
            assert!(diagnostics[0].message.contains(message), "{diagnostics:?}");
        }
    }

    #[test]
    fn a_raw_only_document_without_sources_has_one_warning() {
        let calls_a_raw_workflow = format!(
            "{X_OPERATION_RAW_STEP}  - workflowId: parent\n    steps:\n      - stepId: nested\n        workflowId: wf\n"
        );
        for sources in ["", "sourceDescriptions: []\n"] {
            for steps in [X_OPERATION_RAW_STEP, &calls_a_raw_workflow] {
                assert_eq!(
                    x_operation_diagnostics(&x_operation_document(sources, steps)),
                    [Diagnostic {
                        severity: Severity::Warning,
                        kind: ValidationErrorKind::MissingRequiredField,
                        path: "sourceDescriptions".to_string(),
                        message: "sourceDescriptions is absent or empty; this document runs here \
                                  because every request step uses x-operation, but Arazzo \
                                  requires at least one entry and other tools, Redocly Respect \
                                  included, reject a document without one"
                            .to_string(),
                    }]
                );
            }
        }
    }

    #[test]
    fn any_other_document_without_sources_keeps_the_error() {
        let beside_raw = |target: &str| {
            format!("{X_OPERATION_RAW_STEP}      - stepId: standard\n        {target}\n")
        };
        for sources in ["", "sourceDescriptions: []\n"] {
            for steps in [
                "      - {stepId: only, operationId: fetch}\n".to_string(),
                "      - {stepId: only, workflowId: wf}\n".to_string(),
                beside_raw("operationId: fetch"),
                beside_raw("operationPath: '{$sourceDescriptions.api.url}#/paths/~1items/get'"),
                beside_raw(
                    "channelPath: '{$sourceDescriptions.api.url}#/channels/items'\n        action: send",
                ),
            ] {
                let diagnostics = x_operation_diagnostics(&x_operation_document(sources, &steps));
                let found: Vec<_> = diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.path == "sourceDescriptions")
                    .collect();
                assert_eq!(
                    found,
                    [&Diagnostic {
                        severity: Severity::Error,
                        kind: ValidationErrorKind::MissingRequiredField,
                        path: "sourceDescriptions".to_string(),
                        message: "sourceDescriptions is required and MUST have at least one entry"
                            .to_string(),
                    }],
                    "{steps}"
                );
            }
        }
    }
