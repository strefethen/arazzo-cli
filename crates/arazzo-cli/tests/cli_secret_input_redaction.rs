#![forbid(unsafe_code)]

//! A secret passed as a workflow input never reaches a trace file, the
//! `--export-run` run export, or the `--verbose` `Inputs:` echo in clear
//! (ac-b4a51, ac-7a196). An input is secret when its
//! name matches the credential vocabulary regardless of `-`/`_`/space
//! separators, or when its top-level `inputs` schema property declares
//! `writeOnly: true` or `format: password`. Nested input schemas are not
//! consulted, and that non-goal is pinned below.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

const REDACTED: &str = "[REDACTED]";

/// Inputs passed as `--input name=value`; each value is unique so a leak of
/// any one is attributable.
const NAME_MATCHED: [(&str, &str); 10] = [
    ("apiKey", "CLEAR-camel"),
    ("api_key", "CLEAR-snake"),
    ("api-key", "CLEAR-kebab"),
    ("API_KEY", "CLEAR-upper"),
    ("x_api_key", "CLEAR-x-snake"),
    ("privateKey", "SYNTHETIC-input-private"),
    ("X-Auth-Key", "SYNTHETIC-input-xauth"),
    ("auth_key", "SYNTHETIC-input-auth"),
    ("subscriptionKey", "SYNTHETIC-input-subscription"),
    ("ocp_apim_subscription_key", "SYNTHETIC-input-ocp"),
];
const EXACT_NESTED: [(&str, &str); 5] = [
    ("private_key", "SYNTHETIC-nested-private"),
    ("x_auth_key", "SYNTHETIC-nested-xauth"),
    ("authKey", "SYNTHETIC-nested-auth"),
    ("subscription-key", "SYNTHETIC-nested-subscription"),
    ("Ocp-Apim-Subscription-Key", "SYNTHETIC-nested-ocp"),
];
const GENERIC_KEY: (&str, &str) = ("key", "visible-generic-key");
const SCHEMA_DECLARED: [(&str, &str); 2] =
    [("handle", "CLEAR-writeonly"), ("pin", "CLEAR-password")];
const PLAIN: (&str, &str) = ("plain", "visible-plain");
const NESTED_VALUE: &str = "visible-nested-writeonly";
/// A nested field whose key name is sensitive: redacted by name in both sinks.
const NESTED_SECRET: &str = "CLEAR-nested-password";

fn spec(source_url: &str) -> String {
    format!(
        r#"arazzo: 1.1.0
info:
  title: Secret input redaction
  version: 1.0.0
sourceDescriptions:
  - name: api
    url: {source_url}
    type: openapi
workflows:
  - workflowId: wf
    inputs:
      type: object
      properties:
        apiKey:
          type: string
        api_key:
          type: string
        api-key:
          type: string
        API_KEY:
          type: string
        x_api_key:
          type: string
        privateKey:
          type: string
        X-Auth-Key:
          type: string
        auth_key:
          type: string
        subscriptionKey:
          type: string
        ocp_apim_subscription_key:
          type: string
        key:
          type: string
        handle:
          type: string
          writeOnly: true
        pin:
          type: string
          format: password
        plain:
          type: string
        config:
          type: object
          properties:
            inner:
              type: string
              writeOnly: true
    steps:
      - stepId: list
        operationId: fixturePostItems
        parameters:
          - name: api_key
            in: query
            value: $inputs.api_key
          - name: page
            in: query
            value: 2
          - name: privateKey
            in: query
            value: $inputs.privateKey
          - name: key
            in: query
            value: $inputs.key
          - name: X-Auth-Key
            in: header
            value: $inputs.X-Auth-Key
          - name: key
            in: header
            value: $inputs.key
        requestBody:
          contentType: application/json
          payload: $inputs.config
"#
    )
}

struct Fixture {
    dir: PathBuf,
    spec_path: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arazzo-secret-input-redaction-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("creating {}: {err}", dir.display()));
        let source_url = common::fixture_url("https://api.example.com/v1");
        let spec_path = dir.join("spec.arazzo.yaml");
        fs::write(&spec_path, spec(&source_url))
            .unwrap_or_else(|err| panic!("writing {}: {err}", spec_path.display()));
        Self { dir, spec_path }
    }

    fn run(&self, extra: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arazzo-cli"));
        command
            .arg("run")
            .arg(&self.spec_path)
            .args(["wf", "--dry-run"])
            .args(extra)
            .current_dir(&self.dir);
        for (name, value) in NAME_MATCHED
            .iter()
            .chain(SCHEMA_DECLARED.iter())
            .chain(std::iter::once(&PLAIN))
            .chain(std::iter::once(&GENERIC_KEY))
        {
            command.arg("--input").arg(format!("{name}={value}"));
        }
        let mut nested = serde_json::Map::new();
        for (name, value) in EXACT_NESTED {
            nested.insert(name.to_string(), json!(value));
        }
        command.arg("--input-json").arg(format!(
            "config={}",
            json!({
                "inner": NESTED_VALUE,
                "password": NESTED_SECRET,
                "items": [nested],
                "key": GENERIC_KEY.1,
                "privateKey": {"whole": "SYNTHETIC-whole-subtree"}
            })
        ));
        command
            .output()
            .unwrap_or_else(|err| panic!("running arazzo-cli: {err}"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read_json(path: &Path) -> Value {
    let raw =
        fs::read_to_string(path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|err| panic!("parsing {}: {err}", path.display()))
}

fn secret_values() -> impl Iterator<Item = &'static str> {
    NAME_MATCHED
        .iter()
        .chain(SCHEMA_DECLARED.iter())
        .map(|(_, value)| *value)
        .chain(std::iter::once(NESTED_SECRET))
        .chain(EXACT_NESTED.iter().map(|(_, value)| *value))
        .chain(std::iter::once("SYNTHETIC-whole-subtree"))
}

fn assert_request_redacted(request: &Value) {
    let url = request["url"]
        .as_str()
        .unwrap_or_else(|| panic!("request URL missing: {request}"));
    assert!(
        url.ends_with(
            "/items?api_key=[REDACTED]&page=2&privateKey=[REDACTED]&key=visible-generic-key"
        ),
        "request path or query changed: {url}"
    );
    let headers = request["headers"]
        .as_object()
        .unwrap_or_else(|| panic!("request headers missing: {request}"));
    for (name, expected) in [("x-auth-key", REDACTED), GENERIC_KEY] {
        assert!(
            headers
                .iter()
                .any(|(key, value)| key.eq_ignore_ascii_case(name) && value == expected),
            "{headers:?}"
        );
    }
    assert_eq!(request["body"]["privateKey"], REDACTED);
    assert_eq!(request["body"]["key"], GENERIC_KEY.1);
    assert_eq!(request["body"]["inner"], NESTED_VALUE);
    for (name, _) in EXACT_NESTED {
        assert_eq!(request["body"]["items"][0][name], REDACTED, "{name}");
    }
}

#[test]
fn dry_run_json_redacts_exact_names_in_headers_queries_and_bodies() {
    let fixture = Fixture::new("json");
    let output = fixture.run(&["--json"]);
    assert_success(&output);
    let raw = String::from_utf8_lossy(&output.stdout);
    for secret in secret_values() {
        assert!(!raw.contains(secret), "{secret} leaked into JSON: {raw}");
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|err| panic!("parsing dry-run JSON: {err}"));
    assert_eq!(value["kind"], "dryRun");
    assert_request_redacted(&value["requests"][0]);
}

#[test]
fn dry_run_trace_redacts_name_matched_and_schema_declared_inputs() {
    let fixture = Fixture::new("trace");
    let trace_path = fixture.dir.join("trace.json");
    let output = fixture.run(&["--trace", trace_path.to_str().unwrap_or_default()]);
    assert_success(&output);

    let raw = fs::read_to_string(&trace_path)
        .unwrap_or_else(|err| panic!("reading {}: {err}", trace_path.display()));
    for secret in secret_values() {
        assert!(!raw.contains(secret), "{secret} leaked into trace: {raw}");
    }

    let trace = read_json(&trace_path);
    let inputs = &trace["inputs"];
    for (name, _) in NAME_MATCHED.iter().chain(SCHEMA_DECLARED.iter()) {
        assert_eq!(inputs[*name], json!(REDACTED), "input {name}: {inputs}");
    }
    assert_eq!(inputs[PLAIN.0], json!(PLAIN.1), "{inputs}");
    assert_eq!(inputs[GENERIC_KEY.0], json!(GENERIC_KEY.1), "{inputs}");
    // Non-goal pinned: a `writeOnly` sub-property of a nested object input is
    // not reachable from the typed model, so it is not redacted by schema.
    // A nested field is still redacted by key name.
    assert_eq!(inputs["config"]["inner"], NESTED_VALUE);
    assert_eq!(inputs["config"]["password"], REDACTED);
    assert_eq!(inputs["config"]["key"], GENERIC_KEY.1);
    assert_eq!(inputs["config"]["privateKey"], REDACTED);
    for (name, _) in EXACT_NESTED {
        assert_eq!(inputs["config"]["items"][0][name], REDACTED, "{name}");
    }
    assert_request_redacted(&trace["steps"][0]["request"]);
}

#[test]
fn encoded_query_names_reach_dry_run_json_and_trace_without_double_encoding() {
    let fixture = Fixture::new("encoded-query");
    let source_url = common::fixture_url("https://api.example.com/v1");
    let pairs = [
        ("private%5Fkey", "SYNTHETIC-query-private", true),
        ("x%2Dauth%2Dkey", "SYNTHETIC-query-xauth", true),
        ("auth%5Fkey", "SYNTHETIC-query-auth", true),
        ("subscription%2Dkey", "SYNTHETIC-query-subscription", true),
        (
            "ocp%2dapim%2dsubscription%2dkey",
            "SYNTHETIC-query-ocp",
            true,
        ),
        ("api%5Fkey", "SYNTHETIC-query-api", true),
        ("%74oken", "SYNTHETIC-query-token", true),
        ("access%5Ftoken", "SYNTHETIC-query-access", true),
        ("key", "visible-raw-key", false),
        ("%6Bey", "visible-encoded-key", false),
        ("private+key", "visible-plus", false),
        ("private%2Bkey", "visible-encoded-plus", false),
        ("private%255Fkey", "visible-double-private", false),
        ("%2574oken", "visible-double-token", false),
    ];
    let raw_query = pairs
        .iter()
        .map(|(name, value, _)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let expected_query = pairs
        .iter()
        .map(|(name, value, sensitive)| {
            format!("{name}={}", if *sensitive { REDACTED } else { value })
        })
        .collect::<Vec<_>>()
        .join("&");
    fs::write(&fixture.spec_path, format!(
        "arazzo: 1.1.0\ninfo:\n  title: Encoded query redaction\n  version: 1.0.0\nsourceDescriptions:\n  - name: api\n    url: {source_url}\n    type: openapi\nworkflows:\n  - workflowId: wf\n    steps:\n      - stepId: list\n        operationId: fixtureGetItems\n        parameters:\n          - name: filter\n            in: querystring\n            value: {raw_query}\n"
    )).unwrap_or_else(|err| panic!("writing encoded fixture: {err}"));
    let trace_path = fixture.dir.join("trace.json");
    let output = Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .args(["--json", "run"])
        .arg(&fixture.spec_path)
        .args(["wf", "--dry-run", "--trace"])
        .arg(&trace_path)
        .output()
        .unwrap_or_else(|err| panic!("running encoded fixture: {err}"));
    assert_success(&output);
    let dry_run: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|err| panic!("parsing encoded dry-run JSON: {err}"));
    let trace = read_json(&trace_path);
    for request in [&dry_run["requests"][0], &trace["steps"][0]["request"]] {
        let url = request["url"]
            .as_str()
            .unwrap_or_else(|| panic!("request URL missing: {request}"));
        assert!(
            url.ends_with(&format!("/items?{expected_query}")),
            "raw query name spelling or redaction changed: {url}"
        );
        for (_, canary, sensitive) in pairs {
            if sensitive {
                assert!(!url.contains(canary), "{canary} leaked: {url}");
            }
        }
    }
}

#[test]
fn verbose_inputs_echo_redacts_the_same_names_as_the_trace() {
    let fixture = Fixture::new("verbose");
    let trace_path = fixture.dir.join("trace.json");
    let output = fixture.run(&[
        "--verbose",
        "--trace",
        trace_path.to_str().unwrap_or_default(),
    ]);
    assert_success(&output);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for secret in secret_values() {
        assert!(
            !stdout.contains(secret) && !stderr.contains(secret),
            "{secret} leaked: stdout={stdout} stderr={stderr}"
        );
    }
    let line = stderr
        .lines()
        .find(|line| line.starts_with("Inputs: "))
        .unwrap_or_else(|| panic!("no Inputs: line in stderr={stderr}"));

    let trace = read_json(&trace_path);
    let inputs = trace["inputs"]
        .as_object()
        .unwrap_or_else(|| panic!("trace inputs not an object: {trace}"));
    for (name, value) in inputs {
        let redacted_in_trace = value == &json!(REDACTED);
        let redacted_in_echo = line.contains(&format!("{name:?}: String({REDACTED:?})"));
        assert_eq!(
            redacted_in_echo, redacted_in_trace,
            "input {name} disagrees between trace ({value}) and echo ({line})"
        );
    }
    assert!(
        line.contains(PLAIN.1),
        "plain input missing from echo: {line}"
    );
    assert!(
        line.contains(NESTED_VALUE),
        "nested input missing from echo: {line}"
    );
    assert!(line.contains(GENERIC_KEY.1), "{line}");
    for (name, _) in EXACT_NESTED {
        assert!(
            line.contains(&format!("{name:?}: String({REDACTED:?})")),
            "{name}: {line}"
        );
    }
    assert!(
        line.contains(&format!("\"password\": String({REDACTED:?})")),
        "nested password not redacted in echo: {line}"
    );
}

fn write_single_step_spec(fixture: &Fixture, input_properties: &str) {
    let source_url = common::fixture_url("https://api.example.com/v1");
    fs::write(
        &fixture.spec_path,
        format!(
            "arazzo: 1.1.0\ninfo:\n  title: Export input redaction\n  version: 1.0.0\nsourceDescriptions:\n  - name: api\n    url: {source_url}\n    type: openapi\nworkflows:\n  - workflowId: wf\n    inputs:\n      type: object\n      properties:\n{input_properties}    steps:\n      - stepId: list\n        operationId: fixtureGetItems\n"
        ),
    )
    .unwrap_or_else(|err| panic!("writing {}: {err}", fixture.spec_path.display()));
}

fn run_custom(fixture: &Fixture, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .arg("run")
        .arg(&fixture.spec_path)
        .args(["wf", "--dry-run"])
        .args(args)
        .current_dir(&fixture.dir)
        .output()
        .unwrap_or_else(|err| panic!("running arazzo-cli: {err}"))
}

#[test]
fn export_run_redacts_a_format_password_input_named_pin() {
    let fixture = Fixture::new("export-pin");
    write_single_step_spec(
        &fixture,
        "        pin:\n          type: string\n          format: password\n",
    );
    let output = run_custom(
        &fixture,
        &[
            "--input",
            "pin=4321",
            "--trace",
            "t.json",
            "--export-run",
            "e.json",
        ],
    );
    assert_success(&output);
    let export = read_json(&fixture.dir.join("e.json"));
    let trace = read_json(&fixture.dir.join("t.json"));
    assert_eq!(export["inputs"]["pin"], REDACTED, "{}", export["inputs"]);
    assert_eq!(trace["inputs"]["pin"], REDACTED, "{}", trace["inputs"]);
    assert!(!export["inputs"].to_string().contains("4321"));
    assert!(!trace["inputs"].to_string().contains("4321"));
}

#[test]
fn dry_run_export_redacts_the_same_inputs_as_the_trace() {
    let fixture = Fixture::new("export-parity");
    let trace_path = fixture.dir.join("trace.json");
    let export_path = fixture.dir.join("export.json");
    let output = fixture.run(&[
        "--trace",
        trace_path.to_str().unwrap_or_default(),
        "--export-run",
        export_path.to_str().unwrap_or_default(),
    ]);
    assert_success(&output);

    let raw = fs::read_to_string(&export_path)
        .unwrap_or_else(|err| panic!("reading {}: {err}", export_path.display()));
    for secret in secret_values() {
        assert!(!raw.contains(secret), "{secret} leaked into export: {raw}");
    }

    let export = read_json(&export_path);
    let trace = read_json(&trace_path);
    let exported = &export["inputs"];
    for (name, _) in NAME_MATCHED.iter().chain(SCHEMA_DECLARED.iter()) {
        assert_eq!(exported[*name], json!(REDACTED), "input {name}: {exported}");
    }
    let traced = trace["inputs"]
        .as_object()
        .unwrap_or_else(|| panic!("trace inputs not an object: {trace}"));
    for (name, value) in traced {
        assert_eq!(
            exported[name] == json!(REDACTED),
            value == &json!(REDACTED),
            "input {name} disagrees between trace ({value}) and export ({})",
            exported[name]
        );
    }
    assert_eq!(exported[PLAIN.0], PLAIN.1);
    assert_eq!(exported[GENERIC_KEY.0], GENERIC_KEY.1);
    assert_eq!(exported["config"]["inner"], NESTED_VALUE);
}

#[test]
fn export_run_redacts_schema_declared_input_files_with_and_without_type() {
    let fixture = Fixture::new("export-input-file");
    write_single_step_spec(
        &fixture,
        "        cert:\n          type: string\n          writeOnly: true\n        certBytes:\n          writeOnly: true\n        note:\n          type: string\n",
    );
    for (name, contents) in [
        ("cert.pem", "SYNTHETIC-PEM-TEXT"),
        ("cert.der", "SYNTHETIC-PEM-BYTES"),
        ("note.txt", "visible-file-note"),
    ] {
        fs::write(fixture.dir.join(name), contents)
            .unwrap_or_else(|err| panic!("writing {name}: {err}"));
    }
    let output = run_custom(
        &fixture,
        &[
            "--input-file",
            "cert=cert.pem",
            "--input-file",
            "certBytes=cert.der",
            "--input-file",
            "note=note.txt",
            "--trace",
            "t.json",
            "--export-run",
            "e.json",
        ],
    );
    assert_success(&output);
    let export = read_json(&fixture.dir.join("e.json"));
    let inputs = &export["inputs"];
    assert_eq!(inputs["cert"], REDACTED, "{inputs}");
    assert_eq!(
        inputs["certBytes"],
        json!({"kind": "bytes", "redacted": true}),
        "{inputs}"
    );
    assert_eq!(inputs["note"], "visible-file-note", "{inputs}");
    for file in ["e.json", "t.json"] {
        let path = fixture.dir.join(file);
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        for secret in ["SYNTHETIC-PEM-TEXT", "SYNTHETIC-PEM-BYTES"] {
            assert!(!raw.contains(secret), "{secret} leaked into {file}: {raw}");
        }
    }
}
