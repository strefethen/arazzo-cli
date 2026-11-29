#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tiny_http::{Header, Response as TinyResponse, Server};

const CSV: &str = "id,name\n1,caf\u{e9}\n";
const LATIN: &[u8] = b"id,name\n1,caf\xE9\n";
const UNAVAILABLE: &str = "RUNTIME_VALUE_UNAVAILABLE";

struct Fixture {
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arazzo-response-charset-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("creating {}: {err}", dir.display()));

        let server = Server::http("127.0.0.1:0").unwrap_or_else(|err| panic!("binding: {err}"));
        let base_url = format!("http://{}", server.server_addr());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                let (data, media_type): (Vec<u8>, Option<&str>) = match request.url() {
                    "/csv" => (CSV.as_bytes().to_vec(), Some("application/octet-stream")),
                    "/untyped" => (CSV.as_bytes().to_vec(), None),
                    "/unparseable" => (CSV.as_bytes().to_vec(), Some("csv")),
                    "/latin" => (LATIN.to_vec(), Some("application/octet-stream")),
                    _ => (
                        "{\"name\":\"caf\u{e9}\"}".as_bytes().to_vec(),
                        Some("application/json"),
                    ),
                };
                let mut response = TinyResponse::from_data(data);
                if let Some(media_type) = media_type {
                    response = response.with_header(
                        Header::from_bytes("Content-Type", media_type)
                            .unwrap_or_else(|()| panic!("content type header")),
                    );
                }
                let _ = request.respond(response);
            }
        });

        let fixture = Self {
            dir,
            stop,
            worker: Some(worker),
        };
        let operation =
            |id: &str| json!({"get":{"operationId":id, "responses":{"200":{"description":"ok"}}}});
        fixture.write(
            "api.openapi.json",
            &json!({"openapi":"3.0.3", "info":{"title":"charset", "version":"1"},
                "servers":[{"url":base_url}],
                "paths":{"/csv":operation("csv"), "/untyped":operation("untyped"),
                    "/unparseable":operation("unparseable"), "/latin":operation("latin"),
                    "/json":operation("json")}}),
        );
        fixture.write("spec.arazzo.json", &spec());
        fixture
    }

    fn write(&self, name: &str, value: &Value) {
        let path = self.dir.join(name);
        fs::write(&path, value.to_string())
            .unwrap_or_else(|err| panic!("writing {}: {err}", path.display()));
    }

    fn trace(&self, name: &str) -> Value {
        let path = self.dir.join(name);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("{name}: {err}"))
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
            .args(args)
            .current_dir(&self.dir)
            .output()
            .unwrap_or_else(|err| panic!("running arazzo-cli {args:?}: {err}"))
    }

    fn run(&self, workflow: &str) -> Output {
        self.cli(&[
            "--json",
            "run",
            "spec.arazzo.json",
            workflow,
            "--trace",
            &format!("{workflow}.trace.json"),
        ])
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn spec() -> Value {
    let workflow = |id: &str, operation: &str, charset: Option<&str>| {
        let mut step = json!({"stepId":"fetch", "operationId":operation,
            "successCriteria":[{"condition":"$statusCode == 200"},
                {"context":"$response.body", "condition":"^id,name\\n", "type":"regex"}],
            "outputs":{"body":"$response.body"}});
        if let Some(charset) = charset {
            step["x-response-charset"] = json!(charset);
        }
        json!({"workflowId":id, "steps":[step], "outputs":{"body":"$steps.fetch.outputs.body"}})
    };
    json!({
        "arazzo":"1.1.0", "info":{"title":"response charset", "version":"1"},
        "sourceDescriptions":[{"name":"api", "url":"./api.openapi.json", "type":"openapi"}],
        "workflows":[
            workflow("octet", "csv", Some("utf-8")),
            workflow("untyped", "untyped", Some("UTF-8")),
            workflow("unparseable", "unparseable", Some("utf8")),
            workflow("latin", "latin", Some("iso-8859-1")),
            workflow("invalid", "latin", Some("utf-8")),
            workflow("undeclared", "csv", None),
            {"workflowId":"json", "steps":[{"stepId":"fetch", "operationId":"json",
                "x-response-charset":"iso-8859-1",
                "successCriteria":[{"condition":"$response.body#/name == 'caf\u{e9}'"}],
                "outputs":{"name":"$response.body#/name"}}],
                "outputs":{"name":"$steps.fetch.outputs.name"}}
        ]
    })
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not JSON: {err}; stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn succeeded(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    stdout_json(output)
}

fn failed(output: &Output) -> String {
    assert!(!output.status.success(), "the command must fail");
    let error = stdout_json(output);
    assert_eq!(error["kind"], "error", "{error}");
    assert_eq!(error["code"], UNAVAILABLE, "{error}");
    error["error"]
        .as_str()
        .unwrap_or_else(|| panic!("error text: {error}"))
        .to_owned()
}

#[test]
fn a_declared_charset_reads_a_bytes_response_as_text_and_replays_it() {
    let fixture = Fixture::new();
    for (workflow, media_type) in [
        ("octet", Some("application/octet-stream")),
        ("untyped", None),
        ("unparseable", None),
        ("latin", Some("application/octet-stream")),
    ] {
        let live = succeeded(&fixture.run(workflow));
        assert_eq!(live["outputs"], json!({"body":CSV}), "{workflow}");

        let trace_name = format!("{workflow}.trace.json");
        let trace = fixture.trace(&trace_name);
        let response = &trace["steps"][0]["response"];
        assert_eq!(response["body"], json!(CSV), "{workflow}: {response}");
        assert_eq!(response["mediaType"].as_str(), media_type, "{workflow}");
        assert!(response.get("bodyBlob").is_none(), "{workflow}: {response}");
        assert!(
            response.get("bodyError").is_none(),
            "{workflow}: {response}"
        );

        let replay = succeeded(&fixture.cli(&["--json", "replay", &trace_name]));
        assert_eq!(replay["outputs"], live["outputs"], "{workflow}: {replay}");
    }
}

#[test]
fn without_the_field_a_bytes_response_stays_unreadable_and_names_the_remedy() {
    let fixture = Fixture::new();
    let reason = failed(&fixture.run("undeclared"));
    assert!(
        reason.contains(
            "response body is bytes (application/octet-stream), which is not a readable value; set `x-response-charset` on the step to read it as text"
        ),
        "{reason}"
    );
}

#[test]
fn bytes_invalid_for_the_declared_charset_fail_closed_and_replay_the_same_reason() {
    let fixture = Fixture::new();
    let reason = failed(&fixture.run("invalid"));
    assert!(
        reason.contains("response body is not valid UTF-8 text"),
        "{reason}"
    );
    assert!(!reason.contains('\u{fffd}'), "{reason}");
    let trace = fixture.trace("invalid.trace.json");
    let response = &trace["steps"][0]["response"];
    assert!(response.get("body").is_none(), "{response}");
    assert_eq!(
        response["bodyError"],
        json!("response body is not valid UTF-8 text")
    );
    assert_eq!(response["bodyBlob"]["size"], json!(LATIN.len()));
    let replayed = failed(&fixture.cli(&["--json", "replay", "invalid.trace.json"]));
    assert!(
        replayed.contains("response body is not valid UTF-8 text"),
        "{replayed}"
    );
}

#[test]
fn a_declared_media_type_wins_over_the_field() {
    let fixture = Fixture::new();
    let live = succeeded(&fixture.run("json"));
    assert_eq!(live["outputs"], json!({"name":"caf\u{e9}"}));
}
