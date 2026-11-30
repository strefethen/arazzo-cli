    const RESPONSE_CHARSET_YAML: &str = r#"arazzo: "1.1.0"
info:
  title: Response charset
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: https://example.com
    type: openapi
workflows:
  - workflowId: child
    steps:
      - stepId: only
        operationId: fetch
  - workflowId: wf
    steps:
      - stepId: utf8
        operationId: fetch
        x-response-charset: utf-8
      - stepId: latin
        operationId: fetch
        x-response-charset: ISO-8859-1
      - stepId: number
        operationId: fetch
        x-response-charset: 866
      - stepId: missing
        operationId: fetch
        x-response-charset: null
      - stepId: listed
        operationId: fetch
        x-response-charset: [utf-8]
      - stepId: mapped
        operationId: fetch
        x-response-charset: {name: utf-8}
      - stepId: klingon
        operationId: fetch
        x-response-charset: klingon
      - stepId: replacement
        operationId: fetch
        x-response-charset: iso-2022-kr
      - stepId: nested
        workflowId: child
        x-response-charset: utf-8
      - stepId: unrelated
        operationId: fetch
        x-response-charsets: klingon
"#;

    fn response_charset_diagnostics(report: &super::ValidationReport) -> Vec<(Severity, String)> {
        report
            .errors
            .iter()
            .chain(&report.warnings)
            .filter(|d| d.kind == ValidationErrorKind::InvalidResponseCharset)
            .map(|d| {
                assert!(d.message.starts_with(&format!("{} ", d.path)), "{d:?}");
                (d.severity, d.message.clone())
            })
            .collect()
    }

    #[test]
    fn response_charset_must_be_a_supported_string_label_on_an_http_step() {
        let Err(Error::Validation(report)) =
            parse_bytes_with_diagnostics(RESPONSE_CHARSET_YAML.as_bytes())
        else {
            panic!("invalid x-response-charset values must fail validation");
        };
        let field = |id: &str| format!("workflow \"wf\" > step \"{id}\".x-response-charset");
        let not_a_string = |id: &str, found: &str| {
            (
                Severity::Error,
                format!("{} must be a string naming a charset, not {found}", field(id)),
            )
        };
        let unsupported = |id: &str, label: &str| {
            (
                Severity::Error,
                format!("{} \"{label}\" is not a supported charset label", field(id)),
            )
        };
        assert_eq!(
            response_charset_diagnostics(&report),
            [
                not_a_string("number", "a number"),
                not_a_string("missing", "null"),
                not_a_string("listed", "a list"),
                not_a_string("mapped", "a mapping"),
                unsupported("klingon", "klingon"),
                unsupported("replacement", "iso-2022-kr"),
                (
                    Severity::Warning,
                    format!(
                        "{} has no effect on a workflowId step, which receives no HTTP response",
                        field("nested")
                    ),
                ),
            ]
        );
    }

    #[test]
    fn a_supported_response_charset_on_an_http_step_is_clean() {
        let yaml = r#"arazzo: "1.1.0"
info:
  title: Response charset
  version: "1.0.0"
sourceDescriptions:
  - name: api
    url: https://example.com
    type: openapi
workflows:
  - workflowId: wf
    steps:
      - stepId: utf8
        operationId: fetch
        x-response-charset: utf-8
      - stepId: latin
        operationId: fetch
        x-response-charset: " Latin1 "
"#;
        let (_, warnings) = parse_bytes_with_diagnostics(yaml.as_bytes())
            .unwrap_or_else(|err| panic!("a supported label must validate: {err}"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn response_charset_on_a_channel_path_step_warns() {
        let yaml = r#"arazzo: "1.1.0"
info:
  title: Response charset
  version: "1.0.0"
sourceDescriptions:
  - name: events
    url: https://example.com/asyncapi.yaml
    type: asyncapi
workflows:
  - workflowId: wf
    steps:
      - stepId: listen
        channelPath: "$sourceDescriptions.events#/channels/orders"
        action: receive
        x-response-charset: utf-8
"#;
        let diagnostics = match parse_bytes_with_diagnostics(yaml.as_bytes()) {
            Ok((_, warnings)) => warnings,
            Err(Error::Validation(report)) => {
                report.errors.into_iter().chain(report.warnings).collect()
            }
            Err(err) => panic!("unexpected failure: {err}"),
        };
        let found: Vec<(Severity, &str)> = diagnostics
            .iter()
            .filter(|d| d.kind == ValidationErrorKind::InvalidResponseCharset)
            .map(|d| (d.severity, d.message.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![(
                Severity::Warning,
                "workflow \"wf\" > step \"listen\".x-response-charset has no effect on a channelPath step, which receives no HTTP response"
            )]
        );
    }
