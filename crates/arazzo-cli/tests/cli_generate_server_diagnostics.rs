#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const SENTINEL: &str = "existing output that must survive\n";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arazzo-cli-generate-server-{label}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap_or_else(|err| panic!("creating temp dir: {err}"));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_openapi(dir: &Path, server: &str) {
    let document = format!(
        r#"{{"openapi":"3.0.3","info":{{"title":"Widgets","version":"1"}},"servers":[{server}],"paths":{{"/widgets":{{"get":{{"operationId":"listWidgets","responses":{{"200":{{"description":"ok"}}}}}},"post":{{"operationId":"createWidgets","responses":{{"200":{{"description":"ok"}}}}}}}}}}}}"#
    );
    fs::write(dir.join("openapi.json"), document)
        .unwrap_or_else(|err| panic!("writing OpenAPI: {err}"));
}

fn generate(dir: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
        .args(["generate", "--spec", "openapi.json"])
        .args(extra)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|err| panic!("running arazzo-cli: {err}"))
}

fn assert_refused(output: &Output, url: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(output.stdout.is_empty(), "stdout: {:?}", output.stdout);
    let expected = format!("server URL \"{url}\" is relative; generate requires an absolute URL (e.g. https://api.example.com/v1)");
    assert!(stderr.contains(&expected), "{stderr}");
}

#[test]
fn relative_servers_are_refused_without_touching_output() {
    for server in [
        r#"{"url":"./v1"}"#,
        r#"{"url":"{base}","variables":{"base":{"default":"./v1"}}}"#,
    ] {
        let temp = TempDir::new("refused");
        write_openapi(temp.path(), server);
        let output_path = temp.path().join("out.arazzo.yaml");

        assert_refused(&generate(temp.path(), &[]), "./v1");
        assert_refused(
            &generate(temp.path(), &["--output", "out.arazzo.yaml"]),
            "./v1",
        );
        assert!(!output_path.exists());

        fs::write(&output_path, SENTINEL).unwrap_or_else(|err| panic!("writing: {err}"));
        assert_refused(
            &generate(temp.path(), &["--output", "out.arazzo.yaml"]),
            "./v1",
        );
        assert_eq!(
            fs::read(&output_path).unwrap_or_else(|err| panic!("reading: {err}")),
            SENTINEL.as_bytes()
        );
    }
}

#[test]
fn absolute_server_still_generates() {
    let temp = TempDir::new("absolute");
    write_openapi(temp.path(), r#"{"url":"https://api.example.test/v1"}"#);

    let output = generate(temp.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("workflows:"), "{stdout}");
    assert!(!stderr.contains("is relative"), "{stderr}");
}

#[test]
fn json_is_rejected_before_the_server_is_read() {
    let temp = TempDir::new("json");
    write_openapi(temp.path(), r#"{"url":"./v1"}"#);

    let output = generate(temp.path(), &["--json"]);

    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("GENERATE_JSON_UNSUPPORTED"), "{stdout}");
    assert!(!stdout.contains("is relative"), "{stdout}");
}
