#![forbid(unsafe_code)]

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use arazzo_runtime::BytesDescriptor;
use serde_json::{json, Value};
use tiny_http::{Header, Response as TinyResponse, Server, StatusCode};

type Reply = TinyResponse<Cursor<Vec<u8>>>;
type Handler = dyn Fn(&str, Vec<u8>) -> Reply + Send + Sync;

const CSV: &str = "id,name\n1,caf\u{e9}\n";
const SPACED_JSON: &str = "{ \"id\": 1 }";
const CHARSETS: [Option<&str>; 2] = [None, Some("utf-8")];
const UNAVAILABLE: &str = "RUNTIME_VALUE_UNAVAILABLE";

struct Row {
    content_type: Option<&'static str>,
    body: &'static [u8],
    latin: bool,
}

impl Row {
    fn label(&self) -> &'static str {
        self.content_type.unwrap_or("(no Content-Type)")
    }

    fn text(&self) -> String {
        if self.latin {
            self.body.iter().map(|&byte| char::from(byte)).collect()
        } else {
            String::from_utf8_lossy(self.body).into_owned()
        }
    }

    fn json(&self) -> Option<Value> {
        serde_json::from_slice(self.body).ok()
    }
}

const ROWS: [Row; 15] = [
    Row {
        content_type: Some("application/json"),
        body: SPACED_JSON.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("application/problem+json"),
        body: SPACED_JSON.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("text/plain"),
        body: CSV.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("text/csv"),
        body: CSV.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("text/plain; charset=iso-8859-1"),
        body: b"id,name\n1,caf\xE9\n",
        latin: true,
    },
    Row {
        content_type: Some("application/xml"),
        body: b"<id>1</id>",
        latin: false,
    },
    Row {
        content_type: Some("application/x-www-form-urlencoded"),
        body: b"id=1&name=caf%C3%A9",
        latin: false,
    },
    Row {
        content_type: Some("application/octet-stream"),
        body: CSV.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("application/octet-stream; charset=utf-8"),
        body: CSV.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("image/png"),
        body: b"\x89PNG\r\n\x1a\nid",
        latin: false,
    },
    Row {
        content_type: Some("application/pdf"),
        body: b"%PDF-1.7\nid\n%%EOF\n",
        latin: false,
    },
    Row {
        content_type: Some("application/zip"),
        body: b"PK\x03\x04id\xFF",
        latin: false,
    },
    Row {
        content_type: Some("application/x-ndjson"),
        body: b"{ \"id\": 1 }\n{ \"id\": 2 }\n",
        latin: false,
    },
    Row {
        content_type: None,
        body: CSV.as_bytes(),
        latin: false,
    },
    Row {
        content_type: Some("csv"),
        body: CSV.as_bytes(),
        latin: false,
    },
];

const EXPECTED_MATRIX: &str = "\
Content-Type                            | charset | regex, context $response.body     | regex, context omitted            | output $response.body             | payload {$steps.read.outputs.value}
application/json                        | none    | json                              | RUN_SPEC_VALIDATION/context       | json                              | json
application/json                        | utf-8   | json                              | RUN_SPEC_VALIDATION/context       | json                              | json
application/problem+json                | none    | json                              | RUN_SPEC_VALIDATION/context       | json                              | json
application/problem+json                | utf-8   | json                              | RUN_SPEC_VALIDATION/context       | json                              | json
text/plain                              | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
text/plain                              | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
text/csv                                | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
text/csv                                | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
text/plain; charset=iso-8859-1          | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
text/plain; charset=iso-8859-1          | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/xml                         | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/xml                         | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/x-www-form-urlencoded       | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/x-www-form-urlencoded       | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/octet-stream                | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
application/octet-stream                | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/octet-stream; charset=utf-8 | none    | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/octet-stream; charset=utf-8 | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
image/png                               | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
image/png                               | utf-8   | RUNTIME_VALUE_UNAVAILABLE/invalid | RUN_SPEC_VALIDATION/context       | RUNTIME_VALUE_UNAVAILABLE/invalid | RUNTIME_VALUE_UNAVAILABLE/invalid
application/pdf                         | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
application/pdf                         | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
application/zip                         | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
application/zip                         | utf-8   | RUNTIME_VALUE_UNAVAILABLE/invalid | RUN_SPEC_VALIDATION/context       | RUNTIME_VALUE_UNAVAILABLE/invalid | RUNTIME_VALUE_UNAVAILABLE/invalid
application/x-ndjson                    | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
application/x-ndjson                    | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
(no Content-Type)                       | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
(no Content-Type)                       | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
csv                                     | none    | RUNTIME_VALUE_UNAVAILABLE/bytes   | RUN_SPEC_VALIDATION/context       | bytes                             | RUNTIME_VALUE_UNAVAILABLE/carry
csv                                     | utf-8   | text                              | RUN_SPEC_VALIDATION/context       | text                              | text
";

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).unwrap_or_else(|()| panic!("header {name}: {value}"))
}

struct Host {
    base_url: String,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Host {
    fn serve(handler: Arc<Handler>) -> Self {
        let server = Server::http("127.0.0.1:0").unwrap_or_else(|err| panic!("binding: {err}"));
        let base_url = format!("http://{}", server.server_addr());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let Ok(Some(mut request)) = server.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                let mut body = Vec::new();
                let _ = request.as_reader().read_to_end(&mut body);
                let reply = handler(request.url(), body);
                let _ = request.respond(reply);
            }
        });
        Self {
            base_url,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(prefix: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "arazzo-{prefix}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("creating {}: {err}", dir.display()));
        Self(dir)
    }

    fn write(&self, name: &str, value: &Value) {
        let path = self.0.join(name);
        fs::write(&path, value.to_string())
            .unwrap_or_else(|err| panic!("writing {}: {err}", path.display()));
    }

    fn read_json(&self, name: &str) -> Value {
        let path = self.0.join(name);
        let text = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("{name}: {err}"))
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_arazzo-cli"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap_or_else(|err| panic!("running arazzo-cli {args:?}: {err}"))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

fn charset_label(charset: Option<&str>) -> &str {
    charset.unwrap_or("none")
}

fn workflow_id(row: usize, charset: Option<&str>, mode: &str) -> String {
    format!("r{row}-{}-{mode}", charset_label(charset))
}

fn read_step(row: usize, charset: Option<&str>, criteria: Value, outputs: Value) -> Value {
    let mut step = json!({"stepId":"read", "operationId":format!("r{row}"),
        "successCriteria":criteria, "outputs":outputs});
    if let Some(charset) = charset {
        step["x-response-charset"] = json!(charset);
    }
    step
}

fn anchored(text: &str) -> String {
    format!("^{}$", regex::escape(text))
}

fn regex_workflows(explicit: bool) -> Vec<Value> {
    let mut workflows = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        for charset in CHARSETS {
            let mut patterns = vec![("regex-text", anchored(&row.text()))];
            if let Some(value) = row.json() {
                patterns.push(("regex-json", anchored(&value.to_string())));
            }
            for (mode, pattern) in patterns {
                let mut criterion = json!({"condition":pattern, "type":"regex"});
                if explicit {
                    criterion["context"] = json!("$response.body");
                }
                let criteria = json!([{"condition":"$statusCode == 200"}, criterion]);
                workflows.push(json!({"workflowId":workflow_id(index, charset, mode),
                    "steps":[read_step(index, charset, criteria, json!({}))]}));
            }
        }
    }
    workflows
}

fn output_workflows() -> Vec<Value> {
    let ok = || json!([{"condition":"$statusCode == 200"}]);
    let echo = json!({"stepId":"echo", "operationId":"echo",
        "requestBody":{"contentType":"text/plain", "payload":"read {$steps.read.outputs.value}"},
        "successCriteria":ok(), "outputs":{"value":"$response.body"}});
    let mut workflows = Vec::new();
    for index in 0..ROWS.len() {
        for charset in CHARSETS {
            let read = read_step(index, charset, ok(), json!({"value":"$response.body"}));
            workflows.push(json!({"workflowId":workflow_id(index, charset, "output"),
                "steps":[read], "outputs":{"value":"$steps.read.outputs.value"}}));
            workflows.push(
                json!({"workflowId":workflow_id(index, charset, "interpolate"),
                "steps":[read, echo], "outputs":{"value":"$steps.echo.outputs.value"}}),
            );
        }
    }
    workflows
}

fn arazzo(title: &str, workflows: Vec<Value>) -> Value {
    json!({"arazzo":"1.1.0", "info":{"title":title, "version":"1"},
        "sourceDescriptions":[{"name":"api", "url":"./api.openapi.json", "type":"openapi"}],
        "workflows":workflows})
}

fn failure_outcome(output: &Output) -> String {
    let Ok(error) = serde_json::from_slice::<Value>(&output.stdout) else {
        return format!(
            "unparsed stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    };
    let code = error["code"].as_str().unwrap_or("no code");
    let reason = error["error"].as_str().unwrap_or_default();
    let tag = [
        ("set `x-response-charset` on the step", "bytes"),
        ("is not valid", "invalid"),
        (
            "which only a whole request body payload or a whole output can carry",
            "carry",
        ),
        ("context is required when type is specified", "context"),
    ]
    .into_iter()
    .find_map(|(needle, tag)| reason.contains(needle).then_some(tag));
    match tag {
        Some(tag) => format!("{code}/{tag}"),
        None => format!("{code}: {reason}"),
    }
}

fn value_outcome(row: &Row, value: &Value) -> String {
    if value.get("kind") == Some(&json!("bytes")) {
        let served = BytesDescriptor::of(row.body, None, None).to_value();
        return if value["size"] == served["size"] && value["sha256"] == served["sha256"] {
            "bytes".to_owned()
        } else {
            format!("unexpected {value}")
        };
    }
    if value.as_str() == Some(row.text().as_str()) {
        return "text".to_owned();
    }
    if row.json().as_ref() == Some(value) {
        return "json".to_owned();
    }
    format!("unexpected {value}")
}

fn interpolated_outcome(row: &Row, value: &Value) -> String {
    let Some(rest) = value.as_str().and_then(|text| text.strip_prefix("read ")) else {
        return format!("unexpected {value}");
    };
    if rest == row.text() {
        return "text".to_owned();
    }
    if row.json().map(|json| json.to_string()).as_deref() == Some(rest) {
        return "json".to_owned();
    }
    match serde_json::from_str::<Value>(rest) {
        Ok(descriptor) if descriptor.get("kind") == Some(&json!("bytes")) => "bytes".to_owned(),
        _ => format!("unexpected {value}"),
    }
}

struct Matrix {
    dir: Dir,
    _host: Host,
}

impl Matrix {
    fn new() -> Self {
        let dir = Dir::new("response-readability");
        let host = Host::serve(Arc::new(|url: &str, body: Vec<u8>| {
            if url == "/echo" {
                return TinyResponse::from_data(body)
                    .with_header(header("Content-Type", "text/plain; charset=utf-8"));
            }
            let row = url
                .strip_prefix("/r")
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| ROWS.get(index))
                .unwrap_or_else(|| panic!("unexpected request {url}"));
            let reply = TinyResponse::from_data(row.body.to_vec());
            match row.content_type {
                Some(content_type) => reply.with_header(header("Content-Type", content_type)),
                None => reply,
            }
        }));
        let mut paths: serde_json::Map<String, Value> = (0..ROWS.len())
            .map(|index| {
                (
                    format!("/r{index}"),
                    json!({"get":{"operationId":format!("r{index}"),
                        "responses":{"200":{"description":"ok"}}}}),
                )
            })
            .collect();
        paths.insert(
            "/echo".to_owned(),
            json!({"post":{"operationId":"echo", "responses":{"200":{"description":"ok"}}}}),
        );
        dir.write(
            "api.openapi.json",
            &json!({"openapi":"3.0.3", "info":{"title":"readability", "version":"1"},
                "servers":[{"url":host.base_url}], "paths":paths}),
        );
        let mut explicit = regex_workflows(true);
        explicit.extend(output_workflows());
        dir.write("explicit.arazzo.json", &arazzo("readability", explicit));
        dir.write(
            "default.arazzo.json",
            &arazzo("readability default context", regex_workflows(false)),
        );
        Self { dir, _host: host }
    }

    fn run(&self, document: &str, workflow: &str) -> Output {
        self.dir.cli(&["--json", "run", document, workflow])
    }

    fn regex_cell(&self, document: &str, index: usize, charset: Option<&str>) -> String {
        let text = self.run(document, &workflow_id(index, charset, "regex-text"));
        if text.status.success() {
            return "text".to_owned();
        }
        let text_outcome = failure_outcome(&text);
        if ROWS[index].json().is_none() || text_outcome.starts_with(UNAVAILABLE) {
            return text_outcome;
        }
        let json = self.run(document, &workflow_id(index, charset, "regex-json"));
        if json.status.success() {
            return "json".to_owned();
        }
        failure_outcome(&json)
    }

    fn output_cell(&self, index: usize, charset: Option<&str>, mode: &str) -> String {
        let output = self.run("explicit.arazzo.json", &workflow_id(index, charset, mode));
        if !output.status.success() {
            return failure_outcome(&output);
        }
        let value = &stdout_json(&output)["outputs"]["value"];
        if mode == "interpolate" {
            interpolated_outcome(&ROWS[index], value)
        } else {
            value_outcome(&ROWS[index], value)
        }
    }

    fn line(&self, index: usize, charset: Option<&str>) -> String {
        let cells = [
            self.regex_cell("explicit.arazzo.json", index, charset),
            self.regex_cell("default.arazzo.json", index, charset),
            self.output_cell(index, charset, "output"),
            self.output_cell(index, charset, "interpolate"),
        ];
        let cells: Vec<String> = cells.iter().map(|cell| format!("{cell:<33}")).collect();
        format!(
            "{:<39} | {:<7} | {}",
            ROWS[index].label(),
            charset_label(charset),
            cells.join(" | ")
        )
        .trim_end()
        .to_owned()
    }

    fn render(&self) -> String {
        let keys: Vec<(usize, Option<&str>)> = (0..ROWS.len())
            .flat_map(|index| CHARSETS.map(|charset| (index, charset)))
            .collect();
        let lines = Mutex::new(vec![String::new(); keys.len()]);
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| loop {
                    let slot = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(index, charset)) = keys.get(slot) else {
                        break;
                    };
                    let line = self.line(index, charset);
                    lines.lock().unwrap_or_else(|_| panic!("matrix lines"))[slot] = line;
                });
            }
        });
        let mut table = format!(
            "{:<39} | {:<7} | {:<33} | {:<33} | {:<33} | {}\n",
            "Content-Type",
            "charset",
            "regex, context $response.body",
            "regex, context omitted",
            "output $response.body",
            "payload {$steps.read.outputs.value}"
        );
        for line in lines
            .into_inner()
            .unwrap_or_else(|_| panic!("matrix lines"))
        {
            table.push_str(&line);
            table.push('\n');
        }
        table
    }
}

#[test]
fn response_body_readability_by_media_type_matches_the_committed_matrix() {
    let actual = Matrix::new().render();
    assert!(
        actual == EXPECTED_MATRIX,
        "a response-body readability cell changed; a changed cell is a user-visible change and needs a CHANGELOG upgrade note.\n--- expected\n{EXPECTED_MATRIX}\n--- actual\n{actual}"
    );
}

const RELEASE_CSV: &str = "date,home,away,score\n2026-11-01,Caf\u{e9} United,Rovers,2-1\n";
const LAST_MODIFIED: &str = "Sun, 01 Nov 2026 12:00:00 GMT";
const ERROR_PAGE: &str =
    "<!DOCTYPE html><html><body><h1>Temporarily unavailable</h1></body></html>";
const DOWNLOAD_PATH: &str = "/releases/latest/download/data.csv";

struct Download {
    dir: Dir,
    asset_requests: Arc<AtomicUsize>,
    error_page: Arc<AtomicBool>,
    _assets: Host,
    _origin: Host,
}

impl Download {
    fn new() -> Self {
        let dir = Dir::new("release-download");
        let asset_requests = Arc::new(AtomicUsize::new(0));
        let error_page = Arc::new(AtomicBool::new(false));
        let (requests, failing) = (Arc::clone(&asset_requests), Arc::clone(&error_page));
        let assets = Host::serve(Arc::new(move |url: &str, _: Vec<u8>| {
            assert_eq!(url, "/assets/data.csv", "unexpected asset request");
            requests.fetch_add(1, Ordering::Relaxed);
            if failing.load(Ordering::Relaxed) {
                return TinyResponse::from_data(ERROR_PAGE.as_bytes().to_vec())
                    .with_header(header("Content-Type", "text/html; charset=utf-8"));
            }
            TinyResponse::from_data(RELEASE_CSV.as_bytes().to_vec())
                .with_header(header("Content-Type", "application/octet-stream"))
                .with_header(header("Last-Modified", LAST_MODIFIED))
        }));
        let location = format!("{}/assets/data.csv", assets.base_url);
        let origin = Host::serve(Arc::new(move |url: &str, _: Vec<u8>| {
            assert_eq!(url, DOWNLOAD_PATH, "unexpected origin request");
            TinyResponse::from_data(Vec::new())
                .with_status_code(StatusCode(302))
                .with_header(header("Location", &location))
        }));
        dir.write(
            "api.openapi.json",
            &json!({"openapi":"3.0.3", "info":{"title":"releases", "version":"1"},
                "servers":[{"url":origin.base_url}],
                "paths":{DOWNLOAD_PATH:{"get":{"operationId":"downloadCsv",
                    "responses":{"200":{"description":"ok"}}}}}}),
        );
        dir.write("download.arazzo.json", &download_spec());
        Self {
            dir,
            asset_requests,
            error_page,
            _assets: assets,
            _origin: origin,
        }
    }

    fn run(&self, workflow: &str) -> Output {
        self.dir.cli(&[
            "--json",
            "run",
            "download.arazzo.json",
            workflow,
            "--trace",
            &format!("{workflow}.trace.json"),
        ])
    }

    fn asset_requests(&self) -> usize {
        self.asset_requests.load(Ordering::Relaxed)
    }
}

fn download_spec() -> Value {
    let workflow = |id: &str, charset: Option<&str>, retry: bool| {
        let mut step = json!({"stepId":"download", "operationId":"downloadCsv",
            "successCriteria":[{"condition":"$statusCode == 200"},
                {"context":"$response.body", "condition":"^date,home,away,score\\n",
                    "type":"regex"}],
            "outputs":{"lastModified":"$response.header.Last-Modified",
                "csv":"$response.body"}});
        if let Some(charset) = charset {
            step["x-response-charset"] = json!(charset);
        }
        if retry {
            step["onFailure"] = json!([{"reference":"$components.failureActions.retryDownload"}]);
        }
        json!({"workflowId":id, "steps":[step], "outputs":{
            "csv":"$steps.download.outputs.csv",
            "lastModified":"$steps.download.outputs.lastModified"}})
    };
    json!({
        "arazzo":"1.1.0", "info":{"title":"release download", "version":"1"},
        "sourceDescriptions":[{"name":"releases", "url":"./api.openapi.json", "type":"openapi"}],
        "workflows":[workflow("download-csv", Some("utf-8"), true),
            workflow("download-csv-undeclared", None, true),
            workflow("download-csv-undeclared-once", None, false)],
        "components":{"failureActions":{"retryDownload":
            {"name":"retryDownload", "type":"retry", "retryAfter":0, "retryLimit":1}}}
    })
}

fn failed_with(output: &Output) -> Value {
    assert!(
        !output.status.success(),
        "the run must fail: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let error = stdout_json(output);
    assert_eq!(error["kind"], "error", "{error}");
    error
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

const REMEDY: &str = "successCriteria[1]: $response.body: response body is bytes (application/octet-stream), which is not a readable value; set `x-response-charset` on the step to read it as text";

const RETRY_EXHAUSTED: &str = "step download: max retries (1) exceeded";

fn retry_exhausted(last_attempt: &str) -> Value {
    json!({"kind":"error", "error":format!("{RETRY_EXHAUSTED}; last attempt: {last_attempt}"),
        "code":"RUNTIME_RETRY_LIMIT_EXCEEDED"})
}

#[test]
fn a_redirected_octet_stream_csv_reads_as_text_with_a_declared_charset_and_replays() {
    let download = Download::new();
    let live = succeeded(&download.run("download-csv"));
    assert_eq!(
        live["outputs"],
        json!({"csv":RELEASE_CSV, "lastModified":LAST_MODIFIED})
    );
    assert_eq!(
        live["outputs"]["csv"].as_str().map(str::as_bytes),
        Some(RELEASE_CSV.as_bytes())
    );
    assert_eq!(download.asset_requests(), 1);

    let trace = download.dir.read_json("download-csv.trace.json");
    let steps = trace["steps"]
        .as_array()
        .unwrap_or_else(|| panic!("trace steps: {trace}"));
    assert_eq!(steps.len(), 1, "{trace}");
    let hops = &steps[0]["request"]["redirects"];
    assert_eq!(hops.as_array().map(Vec::len), Some(1), "{hops}");
    assert_eq!(hops[0]["statusCode"], json!(302), "{hops}");
    assert!(
        hops[0]["to"]
            .as_str()
            .is_some_and(|to| to.ends_with("/assets/data.csv")),
        "{hops}"
    );
    let response = &steps[0]["response"];
    assert_eq!(response["mediaType"], json!("application/octet-stream"));
    assert_eq!(response["body"], json!(RELEASE_CSV));
    assert!(response.get("bodyBlob").is_none(), "{response}");

    let replay = succeeded(
        &download
            .dir
            .cli(&["--json", "replay", "download-csv.trace.json"]),
    );
    assert_eq!(replay["outputs"], live["outputs"]);
    assert_eq!(download.asset_requests(), 1, "replay must not refetch");
}

#[test]
fn without_the_field_the_redirected_csv_fails_and_names_the_remedy() {
    let download = Download::new();
    let error = failed_with(&download.run("download-csv-undeclared-once"));
    assert_eq!(error["code"], UNAVAILABLE, "{error}");
    assert!(
        error["error"].as_str().is_some_and(
            |reason| reason.contains("set `x-response-charset` on the step to read it as text")
        ),
        "{error}"
    );
    assert_eq!(download.asset_requests(), 1);

    let retried = failed_with(&download.run("download-csv-undeclared"));
    assert_eq!(
        retried,
        retry_exhausted(&format!("{UNAVAILABLE}: {REMEDY}"))
    );
    let reason = retried["error"].as_str().unwrap_or_default();
    assert!(reason.starts_with(RETRY_EXHAUSTED), "{retried}");
    assert!(
        reason.contains("set `x-response-charset` on the step to read it as text"),
        "{retried}"
    );
    assert_eq!(download.asset_requests(), 3);
    let trace = download.dir.read_json("download-csv-undeclared.trace.json");
    let attempts = trace["steps"]
        .as_array()
        .unwrap_or_else(|| panic!("trace steps: {trace}"));
    assert_eq!(attempts.len(), 2, "{trace}");
    assert_eq!(attempts[0]["error"], json!(REMEDY), "{trace}");
    assert_eq!(attempts[0]["decision"]["path"], json!("retry"), "{trace}");
    assert_eq!(attempts[1]["decision"]["path"], json!("error"), "{trace}");
    for attempt in attempts {
        assert!(attempt["response"].get("body").is_none(), "{attempt}");
        assert_eq!(
            attempt["response"]["bodyBlob"]["size"],
            json!(RELEASE_CSV.len())
        );
    }
}

#[test]
fn an_html_error_page_served_with_200_fails_the_header_row_criterion() {
    let download = Download::new();
    download.error_page.store(true, Ordering::Relaxed);
    let error = failed_with(&download.run("download-csv"));
    assert_eq!(
        error,
        retry_exhausted(&format!(
            "success criteria not met (status=200, body={ERROR_PAGE})"
        ))
    );
    assert!(
        !error["error"]
            .as_str()
            .unwrap_or_default()
            .contains("RUNTIME_"),
        "a false criterion has no code to report: {error}"
    );
    assert_eq!(download.asset_requests(), 2);
    let trace = download.dir.read_json("download-csv.trace.json");
    let attempts = trace["steps"]
        .as_array()
        .unwrap_or_else(|| panic!("trace steps: {trace}"));
    assert_eq!(attempts.len(), 2, "{trace}");
    for attempt in attempts {
        assert_eq!(attempt["response"]["statusCode"], json!(200), "{attempt}");
        assert_eq!(attempt["response"]["body"], json!(ERROR_PAGE), "{attempt}");
        assert_eq!(attempt["criteria"][0]["result"], json!(true), "{attempt}");
        assert_eq!(attempt["criteria"][1]["result"], json!(false), "{attempt}");
        assert!(attempt.get("outputs").is_none(), "{attempt}");
    }
    assert!(attempts[0].get("error").is_none(), "{trace}");
}
