#![forbid(unsafe_code)]

use arazzo_spec::{
    authored_x_operation_url, classify_x_operation, has_http_scheme, MalformedXOperation, Step,
    StepTarget, XOperation, X_OPERATION_EXTENSION,
};
use serde_yaml_ng::Value;

const CONFLICT: &str =
    "step must not combine x-operation with operationId, operationPath, channelPath, or workflowId";
const EXACTLY_ONE: &str =
    "step must specify exactly one of operationId, operationPath, channelPath, or workflowId";

fn yaml_value(yaml: &str) -> Value {
    serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"))
}

fn yaml_step(yaml: &str) -> Step {
    serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"))
}

fn json_step(json: &str) -> Step {
    serde_json::from_str(json).unwrap_or_else(|err| panic!("{json}: {err}"))
}

fn yaml_error(yaml: &str) -> String {
    match serde_yaml_ng::from_str::<Step>(yaml) {
        Ok(step) => panic!("{yaml} should not decode: {step:?}"),
        Err(err) => err.to_string(),
    }
}

fn json_error(json: &str) -> String {
    match serde_json::from_str::<Step>(json) {
        Ok(step) => panic!("{json} should not decode: {step:?}"),
        Err(err) => err.to_string(),
    }
}

#[test]
fn a_well_formed_target_has_an_uppercase_method_and_the_authored_url() {
    for (authored, sent) in [
        ("get", "GET"),
        ("GET", "GET"),
        ("PoSt", "POST"),
        ("m-search", "M-SEARCH"),
    ] {
        for url in [
            "https://Example.test/Feed/?a=1&a=2#Top",
            "http://{$inputs.host}/items/{id}",
            "$steps.feed.outputs.next",
            " relative ",
        ] {
            let value = yaml_value(&format!("{{method: {authored}, url: '{url}'}}"));
            assert_eq!(
                classify_x_operation(&value),
                Ok(XOperation {
                    method: sent.to_owned(),
                    url,
                })
            );
        }
    }
}

#[test]
fn every_other_shape_is_a_defect_that_names_the_field() {
    use MalformedXOperation::*;
    for (yaml, defect, field) in [
        ("~", NotAMapping, "x-operation"),
        ("GET https://s3cret.test", NotAMapping, "x-operation"),
        ("7", NotAMapping, "x-operation"),
        ("true", NotAMapping, "x-operation"),
        ("[GET, 'https://s3cret.test']", NotAMapping, "x-operation"),
        ("{}", MissingField("method"), "x-operation.method"),
        (
            "{url: 'https://s3cret.test'}",
            MissingField("method"),
            "x-operation.method",
        ),
        ("{method: s3cret}", MissingField("url"), "x-operation.url"),
        (
            "{method: GET, url: 'https://s3cret.test', headers: s3cret}",
            UnsupportedField("headers".to_owned()),
            "\"headers\"",
        ),
        (
            "{Method: GET, url: 'https://s3cret.test'}",
            UnsupportedField("Method".to_owned()),
            "\"Method\"",
        ),
        (
            "{method: GET, url: 'https://s3cret.test', 7: s3cret}",
            NonStringFieldName,
            "x-operation",
        ),
        (
            "{method: 7, url: 'https://s3cret.test'}",
            NotANonEmptyString("method"),
            "x-operation.method",
        ),
        (
            "{method: '', url: 'https://s3cret.test'}",
            NotANonEmptyString("method"),
            "x-operation.method",
        ),
        (
            "{method: GET, url: [s3cret]}",
            NotANonEmptyString("url"),
            "x-operation.url",
        ),
        (
            "{method: GET, url: ~}",
            NotANonEmptyString("url"),
            "x-operation.url",
        ),
        (
            "{method: GET, url: ''}",
            NotANonEmptyString("url"),
            "x-operation.url",
        ),
        (
            "{method: 'GET s3cret', url: 'https://s3cret.test'}",
            MethodNotAToken,
            "x-operation.method",
        ),
        (
            "{method: 'GÉT', url: 'https://s3cret.test'}",
            MethodNotAToken,
            "x-operation.method",
        ),
    ] {
        let value = yaml_value(yaml);
        let text = defect.to_string();
        assert_eq!(classify_x_operation(&value), Err(defect), "{yaml}");
        assert!(text.contains(field), "{yaml}: {text}");
        assert!(!text.contains("s3cret"), "{yaml}: {text}");
    }
}

#[test]
fn the_authored_url_is_read_from_a_target_that_does_not_classify() {
    for yaml in [
        "{method: GET, url: ' https://a.test/x '}",
        "{url: ' https://a.test/x '}",
        "{method: 'GE T', url: ' https://a.test/x '}",
        "{method: 7, url: ' https://a.test/x ', extra: true}",
    ] {
        assert_eq!(
            authored_x_operation_url(&yaml_value(yaml)),
            Some(" https://a.test/x "),
            "{yaml}"
        );
    }
}

#[test]
fn a_target_without_a_non_empty_string_url_has_no_authored_url() {
    for yaml in [
        "~",
        "https://a.test",
        "7",
        "[url, 'https://a.test']",
        "{}",
        "{method: GET}",
        "{method: GET, Url: 'https://a.test'}",
        "{method: GET, url: ~}",
        "{method: GET, url: 7}",
        "{method: GET, url: ['https://a.test']}",
        "{method: GET, url: ''}",
    ] {
        assert_eq!(authored_x_operation_url(&yaml_value(yaml)), None, "{yaml}");
    }
}

#[test]
fn only_http_and_https_prefixes_are_request_schemes() {
    for url in [
        "http://a.test",
        "https://a.test",
        "HTTP://a.test",
        "hTTpS://a.test",
    ] {
        assert!(has_http_scheme(url), "{url}");
    }
    for url in [
        "",
        "/items",
        "items",
        "//a.test",
        "a.test",
        "ftp://a.test",
        "file:///etc/hosts",
        "http:/a.test",
        "https:a.test",
        " http://a.test",
        "httpé://a.test",
    ] {
        assert!(!has_http_scheme(url), "{url}");
    }
}

#[test]
fn the_extension_decodes_to_the_target_and_round_trips() {
    for json in [
        r#"{"method":"get","url":"https://a.test/x?b=1"}"#,
        "null",
        "7",
        r#"["GET"]"#,
        r#"{"method":"GET","url":null,"extra":true}"#,
    ] {
        let document = format!(
            r#"{{"stepId":"s","description":"","x-operation":{json},"x-other":1,"operationId":""}}"#
        );
        let expected = yaml_value(json);
        for step in [yaml_step(&document), json_step(&document)] {
            assert_eq!(
                step.target,
                Some(StepTarget::XOperation(expected.clone())),
                "{json}"
            );
            assert_eq!(
                step.extensions.keys().collect::<Vec<_>>(),
                ["x-other"],
                "{json}"
            );

            let yaml = serde_yaml_ng::to_string(&step)
                .unwrap_or_else(|err| panic!("{json} should serialize to YAML: {err}"));
            assert_eq!(
                yaml_value(&yaml).get(X_OPERATION_EXTENSION),
                Some(&expected)
            );
            assert_eq!(yaml_step(&yaml), step);

            let encoded = serde_json::to_string(&step)
                .unwrap_or_else(|err| panic!("{json} should serialize to JSON: {err}"));
            assert_eq!(
                yaml_value(&encoded).get(X_OPERATION_EXTENSION),
                Some(&expected)
            );
            assert_eq!(json_step(&encoded), step);
        }
    }
}

#[test]
fn only_the_exact_key_selects_the_target() {
    let step = yaml_step("stepId: s\nx-Operation: {method: GET, url: 'https://a.test'}\n");
    assert_eq!(step.target, None);
    assert!(step.extensions.contains_key("x-Operation"));
}

#[test]
fn a_standard_target_beside_the_extension_does_not_decode() {
    for field in ["operationId", "operationPath", "channelPath", "workflowId"] {
        for value in [r#"{"method":"GET","url":"https://a.test"}"#, "null"] {
            let document = format!(r#"{{"stepId":"s","{field}":"target","x-operation":{value}}}"#);
            assert!(yaml_error(&document).contains(CONFLICT), "{document}");
            assert!(json_error(&document).contains(CONFLICT), "{document}");
        }
    }
}

#[test]
fn two_standard_targets_keep_their_own_error() {
    let document = r#"{"stepId":"s","operationId":"a","workflowId":"b"}"#;
    for error in [yaml_error(document), json_error(document)] {
        assert!(error.contains(EXACTLY_ONE), "{error}");
        assert!(!error.contains(X_OPERATION_EXTENSION), "{error}");
    }
}
