//! Tool handler implementations for the MCP server.

use std::collections::BTreeMap;
use std::path::Path;

use arazzo_runtime::{
    redact_text_patterns, redact_url, redact_url_components, redacted_dry_run_request,
    ClientConfig, EngineBuilder, ExecutionCancellation, ExecutionResult, MessageTransportOptions,
    Secret,
};
use arazzo_spec::{
    classify_x_operation, presented_method_and_target, ArazzoSpec, Step, StepTarget, Workflow,
};
use serde_json::{json, Value};

use crate::limits::{self, CappedText};
use crate::state::ServerState;

// ---------------------------------------------------------------------------
// Tool result helpers
// ---------------------------------------------------------------------------

fn tool_ok(state: &ServerState, value: &Value) -> Result<Value, String> {
    capped_ok(state.limits().max_result_bytes, value)
}

fn capped_ok(max_result_bytes: usize, value: &Value) -> Result<Value, String> {
    match limits::pretty_text(value, max_result_bytes)? {
        CappedText::Within(text) => Ok(tool_text(text, false)),
        CappedText::Exceeded => Ok(limits::exceeded_tool_result()),
    }
}

fn tool_err(state: &ServerState, message: &str) -> Result<Value, String> {
    Ok(capped_error(state, message))
}

pub(crate) fn capped_error(state: &ServerState, message: &str) -> Value {
    capped_error_within(
        state.limits().max_result_bytes,
        &project_failure_text(message),
    )
}

fn project_failure_text(text: &str) -> String {
    let mut projected = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(separator) = rest.find("://") {
        let start = rest[..separator]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is_url_scheme_char(c))
            .last()
            .map_or(separator, |(index, _)| index);
        let end = rest[separator..]
            .find(ends_url_token)
            .map_or(rest.len(), |offset| separator + offset);
        projected.push_str(&rest[..start]);
        let mut url = rest[start..end].to_string();
        redact_url_components(&mut url);
        projected.push_str(&url);
        rest = &rest[end..];
    }
    projected.push_str(rest);
    redact_text_patterns(&projected)
}

fn is_url_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

fn ends_url_token(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>')
}

const KAFKA_USERNAME_ENV: &str = "ARAZZO_KAFKA_USERNAME";
const KAFKA_PASSWORD_ENV: &str = "ARAZZO_KAFKA_PASSWORD";

fn message_transport_from_env() -> MessageTransportOptions {
    MessageTransportOptions {
        username: std::env::var(KAFKA_USERNAME_ENV)
            .ok()
            .filter(|username| !username.is_empty()),
        password: std::env::var_os(KAFKA_PASSWORD_ENV)
            .map(|raw| Secret::new(raw.to_string_lossy().into_owned())),
        ..MessageTransportOptions::default()
    }
}

fn capped_error_within(max_result_bytes: usize, message: &str) -> Value {
    if message.len() > max_result_bytes {
        return limits::exceeded_tool_result();
    }
    tool_text(message.to_string(), true)
}

fn tool_text(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

// ---------------------------------------------------------------------------
// Spec introspection helpers (adapted from arazzo-cli/src/output.rs)
// ---------------------------------------------------------------------------

fn build_workflow_info(wf: &Workflow, file: &str) -> Value {
    let inputs: Vec<String> = wf
        .inputs
        .as_ref()
        .map(|schema| schema.properties.keys().cloned().collect())
        .unwrap_or_default();
    let outputs: Vec<String> = wf.outputs.keys().cloned().collect();
    json!({
        "id": wf.workflow_id,
        "summary": wf.summary,
        "description": wf.description,
        "inputs": inputs,
        "outputs": outputs,
        "file": file,
    })
}

fn build_sources(spec: &ArazzoSpec) -> Vec<Value> {
    spec.source_descriptions
        .iter()
        .map(|src| {
            json!({
                "name": src.name,
                "url": src.url,
                "type": src.type_.map(|declared| declared.to_string()),
            })
        })
        .collect()
}

fn build_step_summary(step: &Step) -> Value {
    let target = parse_step_target(step);
    let mut summary = json!({
        "stepId": step.step_id,
        "description": step.description,
        "method": target.method,
        "url": target.url,
        "operationId": target.operation_id,
        "referencedWorkflow": target.referenced_workflow,
    });
    if let Some(fields) = summary.as_object_mut() {
        if let Some(channel_path) = target.channel_path {
            fields.insert("channelPath".to_string(), Value::String(channel_path));
        }
        if let Some(action) = step.action {
            fields.insert("action".to_string(), Value::String(action.to_string()));
        }
        if let Some(timeout) = step.timeout {
            fields.insert("timeout".to_string(), Value::from(timeout));
        }
        if let Some(correlation_id) = &step.correlation_id {
            fields.insert(
                "correlationId".to_string(),
                Value::String(correlation_id.clone()),
            );
        }
        if !step.depends_on.is_empty() {
            fields.insert("dependsOn".to_string(), json!(step.depends_on));
        }
    }
    summary
}

/// Extract method and URL from a step's target using static analysis only.
///
/// `operationPath` values route through the canonical
/// [`arazzo_spec::presented_method_and_target`], so the method and target
/// shown here are the ones the runtime derives — never a private re-parse.
#[derive(Default)]
struct ParsedStepTarget {
    method: Option<String>,
    url: Option<String>,
    operation_id: Option<String>,
    channel_path: Option<String>,
    referenced_workflow: Option<String>,
}

fn parse_step_target(step: &Step) -> ParsedStepTarget {
    match &step.target {
        Some(StepTarget::OperationPath(path)) => {
            let (method, target) = presented_method_and_target(path);
            ParsedStepTarget {
                method: method.map(str::to_string),
                url: Some(target.to_string()),
                ..ParsedStepTarget::default()
            }
        }
        Some(StepTarget::OperationId(id)) => ParsedStepTarget {
            operation_id: Some(id.clone()),
            ..ParsedStepTarget::default()
        },
        Some(StepTarget::ChannelPath(path)) => ParsedStepTarget {
            channel_path: Some(path.clone()),
            ..ParsedStepTarget::default()
        },
        Some(StepTarget::WorkflowId(id)) => ParsedStepTarget {
            referenced_workflow: Some(id.clone()),
            ..ParsedStepTarget::default()
        },
        Some(StepTarget::XOperation(value)) => match classify_x_operation(value) {
            Ok(operation) => {
                let mut url = operation.url.to_string();
                redact_url(&mut url);
                ParsedStepTarget {
                    method: Some(operation.method),
                    url: Some(url),
                    ..ParsedStepTarget::default()
                }
            }
            Err(_) => ParsedStepTarget::default(),
        },
        None => ParsedStepTarget::default(),
    }
}

// ---------------------------------------------------------------------------
// Handler: list_workflows
// ---------------------------------------------------------------------------

pub fn list_workflows(state: &ServerState) -> Result<Value, String> {
    let workflows: Vec<Value> = state
        .all_workflows()
        .iter()
        .map(|(loaded, wf)| build_workflow_info(wf, &loaded.file_path))
        .collect();
    tool_ok(state, &json!(workflows))
}

// ---------------------------------------------------------------------------
// Handler: describe_workflow
// ---------------------------------------------------------------------------

fn selected_file(args: &Value) -> Result<Option<&str>, &'static str> {
    match args.get("file") {
        None => Ok(None),
        Some(Value::String(label)) if !label.is_empty() => Ok(Some(label)),
        Some(_) => Err("file must be a nonempty string from list_workflows"),
    }
}

pub fn describe_workflow(state: &ServerState, args: &Value) -> Result<Value, String> {
    let workflow_id = args
        .get("workflow_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required argument: workflow_id".to_string())?;

    let file = selected_file(args).map_err(str::to_owned)?;
    let (loaded, wf) = match state.select_workflow(workflow_id, file) {
        Ok(found) => found,
        Err(err) => return tool_err(state, &err),
    };

    let mut inputs = BTreeMap::new();
    if let Some(schema) = &wf.inputs {
        for (name, prop) in &schema.properties {
            let required = schema.required.iter().any(|r| r == name);
            inputs.insert(
                name.clone(),
                json!({
                    "type": prop.type_.map_or("unknown".to_string(), |t| t.to_string()),
                    "required": required,
                    "description": prop.description,
                }),
            );
        }
    }

    let steps: Vec<Value> = wf.steps.iter().map(build_step_summary).collect();
    let output_names: Vec<String> = wf.outputs.keys().cloned().collect();
    let sources = build_sources(&loaded.spec);

    let detail = json!({
        "id": wf.workflow_id,
        "file": loaded.file_path,
        "title": loaded.spec.info.title,
        "summary": wf.summary,
        "description": wf.description,
        "stepCount": wf.steps.len(),
        "steps": steps,
        "inputs": inputs,
        "outputs": output_names,
        "sources": sources,
    });

    tool_ok(state, &detail)
}

// ---------------------------------------------------------------------------
// Handler: run_workflow
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct StartedWorkflow {
    pub cancellation: ExecutionCancellation,
    pub task: tokio::task::JoinHandle<Value>,
}

pub fn start_workflow(
    state: &ServerState,
    args: &Value,
    runtime: &tokio::runtime::Runtime,
) -> Result<StartedWorkflow, Value> {
    let workflow_id = args
        .get("workflow_id")
        .and_then(Value::as_str)
        .ok_or_else(|| capped_error(state, "missing required argument: workflow_id"))?;

    let invalid = |message: &str| {
        capped_error_within(
            state.limits().max_result_bytes,
            &json!({"code": "MCP_INVALID_ARGUMENT", "message": message}).to_string(),
        )
    };
    if let Some(fields) = args.as_object() {
        if fields
            .keys()
            .any(|key| !crate::tools::RUN_ARGUMENTS.contains(&key.as_str()))
        {
            return Err(invalid("unknown run_workflow argument"));
        }
    }
    let file = selected_file(args).map_err(invalid)?;
    let flag = |name: &str| match args.get(name) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(&format!("{name} must be a boolean"))),
    };
    let dry_run = flag("dry_run")?;
    let parallel = flag("parallel")?;
    let input_map = match args.get("inputs") {
        None => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => return Err(invalid("inputs must be an object")),
    };
    let (http_timeout, execution_timeout) = state.timeouts().parse(args).map_err(|message| {
        capped_error_within(
            state.limits().max_result_bytes,
            &json!({
                "code": "MCP_INVALID_ARGUMENT",
                "message": project_failure_text(&message),
            })
            .to_string(),
        )
    })?;

    let (loaded, _wf) = state
        .select_workflow(workflow_id, file)
        .map_err(|err| capped_error(state, &err))?;

    let inputs: BTreeMap<String, Value> = input_map
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();

    // Relative `type: openapi` source urls resolve against the spec file's
    // directory and are loaded from disk at engine build; vet every resolved
    // path through the same gate as the file-based tools before building.
    let spec_dir = Path::new(&loaded.file_path)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    for (source_name, resolved) in
        arazzo_runtime::relative_openapi_source_paths(&loaded.spec, &spec_dir)
    {
        state
            .authorize_document(&resolved.to_string_lossy())
            .map_err(|error| error.source_tool_result(&source_name))?;
    }

    // Clone the spec because EngineBuilder takes ownership.
    let spec = loaded.spec.clone();

    let cfg = ClientConfig {
        timeout: http_timeout,
        ..ClientConfig::default()
    };

    let engine = EngineBuilder::new(spec)
        .client_config(cfg)
        .max_response_bytes(state.limits().max_response_body_bytes)
        .parallel(parallel)
        .dry_run(dry_run)
        .strict_inputs(true)
        .source_base_dir(spec_dir)
        .source_document_loader(state.source_document_loader())
        .message_transport(message_transport_from_env())
        .build()
        .map_err(|err| capped_error(state, &format!("building engine: {err}")))?;

    let max_result_bytes = state.limits().max_result_bytes;
    let _runtime_context = runtime.enter();
    let handle = engine.execute_with_timeout(workflow_id, inputs, execution_timeout);
    let cancellation = handle.cancel_token().clone();
    let task = runtime.spawn(async move {
        project_run_result(&handle.collect().await, dry_run, max_result_bytes)
    });
    Ok(StartedWorkflow { cancellation, task })
}

pub fn run_workflow(
    state: &ServerState,
    args: &Value,
    runtime: &tokio::runtime::Runtime,
) -> Result<Value, String> {
    match start_workflow(state, args, runtime) {
        Ok(started) => runtime
            .block_on(started.task)
            .map_err(|err| format!("workflow task failed: {err}")),
        Err(result) => Ok(result),
    }
}

/// The `run_workflow` tool result for a finished execution. A bytes output is
/// its descriptor; bytes are never returned.
pub fn project_run_result(
    result: &ExecutionResult,
    dry_run: bool,
    max_result_bytes: usize,
) -> Value {
    let projected = match result.presented_outputs() {
        Ok(outputs) => {
            if dry_run {
                let dry_run_reqs: Vec<_> = result
                    .dry_run_requests()
                    .into_iter()
                    .cloned()
                    .map(redacted_dry_run_request)
                    .collect();
                let reqs_json: Vec<Value> = dry_run_reqs
                    .iter()
                    .map(|r| {
                        json!({
                            "stepId": r.step_id,
                            "method": r.method,
                            "url": r.url,
                            "headers": r.headers,
                            "body": r.body,
                        })
                    })
                    .collect();
                capped_ok(
                    max_result_bytes,
                    &json!({ "kind": "dryRun", "requests": reqs_json }),
                )
            } else {
                capped_ok(
                    max_result_bytes,
                    &json!({ "kind": "success", "outputs": outputs }),
                )
            }
        }
        Err(err) => {
            let error_json = json!({
                "error": project_failure_text(&err.message),
                "code": err.code(),
            });
            let text = serde_json::to_string(&error_json)
                .unwrap_or_else(|_| format!("{{\"error\":\"{}\"}}", err.code()));
            Ok(capped_error_within(max_result_bytes, &text))
        }
    };
    projected
        .unwrap_or_else(|err| capped_error_within(max_result_bytes, &project_failure_text(&err)))
}

// ---------------------------------------------------------------------------
// Handler: validate_spec
// ---------------------------------------------------------------------------

pub fn validate_spec(state: &ServerState, args: &Value) -> Result<Value, String> {
    let file_path = args
        .get("file_path")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required argument: file_path".to_string())?;

    let document = match state.acquire_document(file_path) {
        Ok(document) => document,
        Err(error) => return Ok(error.tool_result()),
    };

    match arazzo_validate::parse_bytes_with_diagnostics(&document.bytes) {
        Ok((spec, mut warnings)) => {
            warnings.extend(response_body_media_diagnostics(state, &spec, file_path));
            tool_ok(
                state,
                &json!({
                    "valid": true,
                    "file": file_path,
                    "version": spec.arazzo,
                    "title": spec.info.title,
                    "workflows": spec.workflows.len(),
                    "sources": spec.source_descriptions.len(),
                    "warnings": build_validate_warnings(&warnings),
                }),
            )
        }
        Err(err) => {
            let errors = build_validate_errors(&err);
            let warnings = match &err {
                arazzo_validate::Error::Validation(report) => report.warnings.clone(),
                _ => Vec::new(),
            };
            tool_ok(
                state,
                &json!({
                    "valid": false,
                    "file": file_path,
                    "errors": errors,
                    "warnings": build_validate_warnings(&warnings),
                }),
            )
        }
    }
}

fn response_body_media_diagnostics(
    state: &ServerState,
    spec: &ArazzoSpec,
    file_path: &str,
) -> Vec<arazzo_validate::Diagnostic> {
    arazzo_runtime::response_body_media_warnings_with_loader(
        spec,
        Path::new(file_path).parent(),
        state.source_document_loader(),
    )
    .into_iter()
    .map(|warning| arazzo_validate::Diagnostic {
        severity: arazzo_validate::Severity::Warning,
        kind: arazzo_validate::ValidationErrorKind::NonTextualResponseBody,
        path: format!(
            "workflows[{}].steps[{}]",
            warning.workflow_index, warning.step_index
        ),
        message: warning.message,
    })
    .collect()
}

/// Renders non-fatal diagnostics in the same shape `validate_spec` uses for
/// errors, so agents parse one entry format.
fn build_validate_warnings(warnings: &[arazzo_validate::Diagnostic]) -> Vec<Value> {
    warnings.iter().map(build_validation_diagnostic).collect()
}

fn build_validation_diagnostic(item: &arazzo_validate::Diagnostic) -> Value {
    json!({
        "source": "validation",
        "kind": item.kind.name(),
        "path": if item.path.is_empty() { Value::Null } else { Value::String(item.path.clone()) },
        "message": project_failure_text(&item.message),
    })
}

fn build_validate_errors(err: &arazzo_validate::Error) -> Vec<Value> {
    match err {
        arazzo_validate::Error::Validation(report) => report
            .errors
            .iter()
            .map(build_validation_diagnostic)
            .collect(),
        arazzo_validate::Error::ReadFile(inner) => {
            vec![
                json!({ "source": "readFile", "message": project_failure_text(&inner.to_string()) }),
            ]
        }
        arazzo_validate::Error::ParseYaml(inner) => {
            vec![
                json!({ "source": "parseYaml", "message": project_failure_text(&inner.to_string()) }),
            ]
        }
        arazzo_validate::Error::ComponentResolution(msg) => {
            vec![json!({ "source": "componentResolution", "message": project_failure_text(msg) })]
        }
    }
}

// ---------------------------------------------------------------------------
// Handler: generate_workflow
// ---------------------------------------------------------------------------

pub fn generate_workflow(state: &ServerState, args: &Value) -> Result<Value, String> {
    let file_path = args
        .get("file_path")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required argument: file_path".to_string())?;

    let document = match state.acquire_document(file_path) {
        Ok(document) => document,
        Err(error) => return Ok(error.tool_result()),
    };

    let openapi = match arazzo_generate::parse_openapi_bytes(&document.bytes) {
        Ok(spec) => spec,
        Err(err) => return tool_err(state, &err),
    };

    // This tool returns YAML as a string with no output path — there is no
    // "directory the generated file will live in" to rebase against, so the
    // document url is just the spec's own file name, which resolves
    // correctly wherever the caller ultimately saves the returned YAML
    // alongside the OpenAPI document. Guarded the same way as the CLI's
    // `relative_document_url`: a file name containing a `:` (e.g.
    // `api:v2.yaml`) is not a valid RFC 3986 §4.2 relative reference on its
    // own — it parses as a URI scheme — so it needs the same `./` prefix.
    let document_name = arazzo_generate::crud::guard_uri_scheme_ambiguity(&document.document_name);

    let result = match arazzo_generate::crud::generate_crud(&openapi, file_path, &document_name) {
        Ok(r) => r,
        Err(err) => return tool_err(state, &err),
    };

    let yaml = serde_yaml_ng::to_string(&result.spec)
        .map_err(|err| format!("serializing Arazzo spec: {err}"))?;

    tool_ok(
        state,
        &json!({
            "yaml": yaml,
            "warnings": result.warnings,
            "resources": result.resources,
            "auth_type": result.auth_type,
        }),
    )
}

// ---------------------------------------------------------------------------
// Handler: describe_openapi
// ---------------------------------------------------------------------------

pub fn describe_openapi(state: &ServerState, args: &Value) -> Result<Value, String> {
    let file_path = args
        .get("file_path")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required argument: file_path".to_string())?;

    let document = match state.acquire_document(file_path) {
        Ok(document) => document,
        Err(error) => return Ok(error.tool_result()),
    };

    let openapi = match arazzo_generate::parse_openapi_bytes(&document.bytes) {
        Ok(spec) => spec,
        Err(err) => return tool_err(state, &err),
    };

    let description = arazzo_generate::openapi_describe::describe(&openapi);
    tool_ok(state, &description)
}

// ---------------------------------------------------------------------------
// Handler: generate_example
// ---------------------------------------------------------------------------

pub fn generate_example(state: &ServerState, args: &Value) -> Result<Value, String> {
    let schema = args
        .get("schema")
        .ok_or_else(|| "missing required argument: schema".to_string())?;

    let field_name = args
        .get("field_name")
        .and_then(Value::as_str)
        .unwrap_or("value");

    let schema = serde_yaml_ng::to_value(schema).map_err(|e| e.to_string())?;
    let example = arazzo_generate::examples::generate_example(&schema, &schema, field_name)?;
    tool_ok(state, &example.value)
}

#[cfg(test)]
mod tests {
    use super::{build_sources, build_step_summary};

    fn step_with_operation_path(yaml_step: &str) -> arazzo_spec::Step {
        let yaml = format!(
            r#"
arazzo: "1.1.0"
info:
  title: Target Summary
  version: "1.0.0"
sourceDescriptions:
  - name: petstore
    type: openapi
    url: https://example.com/openapi.yaml
workflows:
  - workflowId: inspect
    steps:
{yaml_step}
"#
        );
        let spec = match arazzo_spec::parse_unvalidated_bytes(yaml.as_bytes()) {
            Ok(spec) => spec,
            Err(err) => panic!("target summary fixture should parse: {err}"),
        };
        spec.workflows[0].steps[0].clone()
    }

    /// Step summaries derive method and target through the canonical
    /// classifier, so what an MCP client reads is what the runtime resolves.
    /// The lowercase-verb and specification-form rows are the regression
    /// cases: a private parser here used to uppercase `get` into a method
    /// and invent a method for values the runtime refuses to resolve.
    #[test]
    fn step_summary_method_and_url_agree_with_the_runtime() {
        let lowercase = build_step_summary(&step_with_operation_path(
            "      - stepId: s
        operationPath: 'get /pets'",
        ));
        assert_eq!(
            lowercase.get("method").and_then(serde_json::Value::as_str),
            None
        );
        assert_eq!(
            lowercase.get("url").and_then(serde_json::Value::as_str),
            Some("get /pets")
        );

        let spec_form = build_step_summary(&step_with_operation_path(
            "      - stepId: s
        operationPath: '{$sourceDescriptions.petstore.url}#/paths/~1pets/get'",
        ));
        assert_eq!(spec_form.get("method"), Some(&serde_json::Value::Null));
        assert_eq!(
            spec_form.get("url").and_then(serde_json::Value::as_str),
            Some("{$sourceDescriptions.petstore.url}#/paths/~1pets/get")
        );

        let source_routed = build_step_summary(&step_with_operation_path(
            "      - stepId: s
        operationPath: 'POST {petstore}./pets'",
        ));
        assert_eq!(
            source_routed
                .get("method")
                .and_then(serde_json::Value::as_str),
            None
        );
        assert_eq!(
            source_routed.get("url").and_then(serde_json::Value::as_str),
            Some("POST {petstore}./pets")
        );
    }

    #[test]
    fn x_operation_step_summary_has_its_method_and_redacted_url() {
        let summary_of = |value: &str| {
            let step: arazzo_spec::Step =
                serde_json::from_str(&format!(r#"{{"stepId":"s","x-operation":{value}}}"#))
                    .unwrap_or_else(|err| panic!("{value}: {err}"));
            build_step_summary(&step)
        };

        let summary = summary_of(
            r#"{"method":"post","url":"https://user:pass@a.test/{id}?api_key={$inputs.key}&page=2"}"#,
        );
        assert_eq!(summary["method"], "POST");
        assert_eq!(
            summary["url"],
            "https://[REDACTED]@a.test/{id}?api_key=[REDACTED]&page=2"
        );

        for value in ["null", r#"{"method":"GET","url":""}"#] {
            let summary = summary_of(value);
            assert_eq!(
                summary.get("method"),
                Some(&serde_json::Value::Null),
                "{value}"
            );
            assert_eq!(
                summary.get("url"),
                Some(&serde_json::Value::Null),
                "{value}"
            );
        }
    }

    #[test]
    fn step_summary_exposes_async_metadata_without_http_defaults() {
        let yaml = r#"
arazzo: "1.1.0"
info:
  title: Async Summary
  version: "1.0.0"
sourceDescriptions:
  - name: events
    type: asyncapi
    url: https://example.com/asyncapi.yaml
workflows:
  - workflowId: wait-for-event
    steps:
      - stepId: receive-event
        channelPath: '{$sourceDescriptions.events.url}#/channels/events'
        action: receive
        timeout: 5000
        correlationId: $inputs.eventId
        dependsOn:
          - publish-event
"#;
        let spec = match arazzo_spec::parse_unvalidated_bytes(yaml.as_bytes()) {
            Ok(spec) => spec,
            Err(err) => panic!("async summary fixture should parse: {err}"),
        };

        let summary = build_step_summary(&spec.workflows[0].steps[0]);
        assert_eq!(
            summary
                .get("channelPath")
                .and_then(serde_json::Value::as_str),
            Some("{$sourceDescriptions.events.url}#/channels/events")
        );
        assert_eq!(
            summary.get("action").and_then(serde_json::Value::as_str),
            Some("receive")
        );
        assert_eq!(
            summary.get("timeout").and_then(serde_json::Value::as_u64),
            Some(5000)
        );
        assert_eq!(
            summary
                .get("correlationId")
                .and_then(serde_json::Value::as_str),
            Some("$inputs.eventId")
        );
        assert_eq!(
            summary.get("dependsOn"),
            Some(&serde_json::json!(["publish-event"]))
        );
        assert_eq!(summary.get("method"), Some(&serde_json::Value::Null));
        assert_eq!(summary.get("url"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn source_summaries_preserve_exact_source_type_wire_values() {
        let yaml = r#"
arazzo: "1.1.0"
info:
  title: Source Summary
  version: "1.0.0"
sourceDescriptions:
  - name: openapiSource
    type: openapi
    url: https://example.com/openapi.yaml
  - name: arazzoSource
    type: arazzo
    url: https://example.com/child.arazzo.yaml
  - name: asyncapiSource
    type: asyncapi
    url: https://example.com/asyncapi.yaml
workflows:
  - workflowId: inspect-sources
    steps:
      - stepId: inspect
        operationPath: '{$sourceDescriptions.openapiSource.url}#/paths/~1inspect/get'
"#;
        let spec = match arazzo_validate::parse_bytes(yaml.as_bytes()) {
            Ok(spec) => spec,
            Err(err) => panic!("source summary fixture should validate: {err}"),
        };

        let sources = build_sources(&spec);
        let source_types = sources
            .iter()
            .map(|source| {
                source
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| panic!("source summary should contain a string type"))
            })
            .collect::<Vec<_>>();

        assert_eq!(source_types, ["openapi", "arazzo", "asyncapi"]);
    }
}
