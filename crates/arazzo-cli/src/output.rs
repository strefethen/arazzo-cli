use std::collections::BTreeMap;

use arazzo_runtime::{
    redact_dry_run_request, redact_url, DryRunRequest, TraceStepRecord, TransportWarning,
    WorkflowOutputWarning,
};
use arazzo_spec::{
    classify_x_operation, presented_method_and_target, ArazzoSpec, Step, StepTarget, Workflow,
};
use arazzo_validate::{Diagnostic, Error as ValidateError};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::cli_error::{CliError, CLI_OUTPUT_WRITE};

pub fn format_workflow_output_warning(warning: &WorkflowOutputWarning) -> String {
    format!(
        "workflow \"{}\" output \"{}\": {}: {}",
        warning.workflow_id, warning.output, warning.expression, warning.message
    )
}

// ── Test command output types ────────────────────────────────────

/// Combined schema type for the `test` command output.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[allow(dead_code)]
pub enum TestOutput {
    /// All specs parsed and workflows executed (some may have failed).
    Results {
        summary: TestSummary,
        suites: Vec<TestSuiteResult>,
        /// Structured transport-trust warnings (insecure exceptions,
        /// cleartext credentials, unused exceptions). Present even when
        /// stderr warning text is squelched.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde(rename = "transportWarnings")]
        transport_warnings: Vec<TransportWarning>,
    },
    /// Could not run tests at all (no specs found, invalid filter regex, etc.)
    // `main` prints this shape from a `CliError`.
    Error { error: String, code: String },
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestSummary {
    pub total_suites: usize,
    pub total_tests: usize,
    pub passed: usize,
    pub failed: usize,
    pub errors: usize,
    pub suite_errors: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestSuiteResult {
    pub file: String,
    pub name: String,
    pub tests: Vec<TestCaseResult>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestCaseResult {
    pub workflow_id: String,
    pub status: TestStatus,
    pub duration_ms: u64,
    pub steps: Vec<TestStepResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub enum TestStatus {
    Pass,
    Fail,
    Error,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestStepResult {
    pub step_id: String,
    pub status: TestStatus,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StepInfo {
    pub step_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referenced_workflow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    pub position: usize,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StepSummary {
    pub step_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub file: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub version: String,
    pub sources: Vec<SourceInfo>,
    pub workflows: Vec<WorkflowInfo>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SourceInfo {
    pub name: String,
    pub url: String,
    #[serde(rename = "type")]
    #[schemars(schema_with = "nullable_string_schema")]
    pub type_: Option<String>,
}

fn nullable_string_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<String>>()
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkflowInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct InputDetail {
    #[serde(rename = "type")]
    pub type_: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct WorkflowDetail {
    pub id: String,
    pub file: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub step_count: usize,
    pub steps: Vec<StepSummary>,
    pub inputs: BTreeMap<String, InputDetail>,
    pub outputs: Vec<String>,
    pub sources: Vec<SourceInfo>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ValidateResult {
    pub valid: bool,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflows: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ValidateIssue>,
    /// Non-fatal findings. Present alongside `valid: true`; `--strict`
    /// promotes them into `errors` instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<ValidateIssue>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ValidateIssue {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

/// Schema-only description of a failing `validate --json` run: the shared
/// error object plus the fields that predate it. `main` prints it from a
/// `CliError` built by `validate_error`.
#[derive(Debug, Serialize, JsonSchema)]
#[allow(dead_code)]
pub struct ValidateErrorResult {
    /// Always `"error"`.
    pub kind: String,
    pub error: String,
    pub code: String,
    /// Always `false`.
    pub valid: bool,
    pub file: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ValidateIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<ValidateIssue>,
}

/// Combined schema type for the `validate` command output: the success shape
/// or the error object.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum ValidateOutput {
    Result(ValidateResult),
    Error(ValidateErrorResult),
}

/// Schema-only description of the shared `--json` error object `main` prints
/// from a `CliError` that carries no extra fields.
#[derive(Debug, Serialize, JsonSchema)]
#[allow(dead_code)]
pub struct ErrorObject {
    /// Always `"error"`.
    pub kind: String,
    pub error: String,
    pub code: String,
}

/// Combined schema type for the `list` command output: the workflow array or
/// the error object.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum ListOutput {
    Workflows(Vec<WorkflowInfo>),
    Error(ErrorObject),
}

/// Combined schema type for the `catalog` command output: the catalog array or
/// the error object.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum CatalogOutput {
    Entries(Vec<CatalogEntry>),
    Error(ErrorObject),
}

/// Combined schema type for the `show` command output: the workflow detail or
/// the error object.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum ShowOutput {
    Workflow(WorkflowDetail),
    Error(ErrorObject),
}

/// Combined schema type for the `steps` command output: the step array or the
/// error object.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum StepsOutput {
    Steps(Vec<StepInfo>),
    Error(ErrorObject),
}

/// Combined schema type for the `run` command output.
///
/// The actual shape depends on flags and exit code:
/// - `Success`: `{"kind":"success","outputs":{...},"warnings":[...]?}` (exit 0, no `--dry-run`)
/// - `Error`: `{"kind":"error","error":"...","code":"...","warnings":[...]?}` (non-zero exit)
/// - `DryRun`: `{"kind":"dryRun","requests":[...],"warnings":[...]?}` (exit 0, `--dry-run`)
#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[allow(dead_code)] // Used only for schema generation via schema_for!()
pub enum RunOutput {
    Success {
        /// Workflow outputs. A bytes output is its descriptor,
        /// `{"kind":"bytes","size":…,"sha256":…}` with optional `mediaType` and
        /// `filename`, or `{"kind":"bytes","redacted":true}` for bytes from a
        /// sensitive input; bytes are never printed.
        outputs: BTreeMap<String, Value>,
        /// Step expression diagnostics in warn or error mode, followed by workflow-output warnings in every mode.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde(rename = "transportWarnings")]
        transport_warnings: Vec<TransportWarning>,
    },
    // `main` prints this shape from a `CliError` built by `run_error`.
    Error {
        error: String,
        /// The stage that failed: `RUN_INPUT_FORMAT` for a malformed `--input`
        /// or `--input-json`, `RUN_INPUT_FILE` for an `--input-file` that is
        /// refused or cannot be read, `RUN_OUTPUT_FILE` for an `--output-file`
        /// that is refused before the run or cannot be written after it,
        /// another `RUN_*` code for the spec, trace or export, and a `RUNTIME_*`
        /// code for execution.
        code: String,
        /// Step expression diagnostics in warn or error mode, followed by workflow-output warnings in every mode.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde(rename = "transportWarnings")]
        transport_warnings: Vec<TransportWarning>,
    },
    DryRun {
        requests: Vec<DryRunRequest>,
        /// Step expression diagnostics in warn or error mode, followed by workflow-output warnings in every mode.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[serde(rename = "transportWarnings")]
        transport_warnings: Vec<TransportWarning>,
    },
}

/// JSON output contract for `replay`.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[allow(dead_code)]
pub enum ReplayOutput {
    Success {
        outputs: BTreeMap<String, Value>,
        #[serde(rename = "requestsChecked")]
        requests_checked: usize,
    },
    // `main` prints this shape from a `CliError`.
    Error {
        error: String,
        code: String,
    },
}

pub fn emit_generate_result(path: &str, result: &crate::generate::GenerateOutput) {
    let total_steps: usize = result.spec.workflows.iter().map(|wf| wf.steps.len()).sum();

    println!("Generated: {path}");
    println!("  Workflows: {}", result.spec.workflows.len());
    println!("  Steps: {total_steps}");
    println!("  Resources: {}", result.resources.join(", "));
    if let Some(ref auth) = result.auth_type {
        println!("  Auth: {auth}");
    }
    if !result.warnings.is_empty() {
        println!("  Warnings: {}", result.warnings.len());
    }
}

pub fn output_json<T: Serialize + ?Sized>(value: &T) -> Result<(), String> {
    serde_json::to_writer_pretty(std::io::stdout(), value)
        .map_err(|err| format!("writing JSON: {err}"))?;
    println!();
    Ok(())
}

pub fn emit_validate_result(
    path: &str,
    spec: &ArazzoSpec,
    warnings: &[Diagnostic],
    json: bool,
) -> Result<(), String> {
    if json {
        return output_json(&ValidateResult {
            valid: true,
            file: path.to_string(),
            version: Some(spec.arazzo.clone()),
            title: Some(spec.info.title.clone()),
            workflows: Some(spec.workflows.len()),
            sources: Some(spec.source_descriptions.len()),
            errors: Vec::new(),
            warnings: warnings.iter().map(build_validation_issue).collect(),
        });
    }

    // Human mode keeps stdout the report and sends findings to stderr, matching
    // the CLI-wide "diagnostics go to stderr" contract.
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    println!("Valid Arazzo {} spec: {}", spec.arazzo, spec.info.title);
    println!("  Version: {}", spec.info.version);
    println!("  Workflows: {}", spec.workflows.len());
    println!("  Sources: {}", spec.source_descriptions.len());
    Ok(())
}

/// The failure `main` prints for `validate`: the shared error object plus the
/// `valid`, `file`, `errors`, and `warnings` fields callers already read.
pub fn validate_error(path: &str, err: &ValidateError, code: &'static str) -> CliError {
    let mut error = CliError::new(code, format!("validation failed: {err}"))
        .with_field("valid", Value::Bool(false))
        .with_field("file", Value::String(path.to_string()));
    for (key, issues) in [
        ("errors", build_validate_issues(err)),
        ("warnings", build_validate_warnings(err)),
    ] {
        if !issues.is_empty() {
            error = error.with_field(key, serde_json::to_value(issues).unwrap_or(Value::Null));
        }
    }
    error
}

/// Warnings collected before validation failed, so the error envelope carries
/// them too. Only a validation report can hold them.
fn build_validate_warnings(err: &ValidateError) -> Vec<ValidateIssue> {
    match err {
        ValidateError::Validation(report) => {
            report.warnings.iter().map(build_validation_issue).collect()
        }
        _ => Vec::new(),
    }
}

fn build_validation_issue(diagnostic: &Diagnostic) -> ValidateIssue {
    ValidateIssue {
        source: "validation".to_string(),
        kind: Some(diagnostic.kind.name().to_string()),
        path: if diagnostic.path.is_empty() {
            None
        } else {
            Some(diagnostic.path.clone())
        },
        message: diagnostic.message.clone(),
    }
}

fn build_validate_issues(err: &ValidateError) -> Vec<ValidateIssue> {
    match err {
        ValidateError::Validation(report) => {
            report.errors.iter().map(build_validation_issue).collect()
        }
        ValidateError::ReadFile(inner) => vec![ValidateIssue {
            source: "readFile".to_string(),
            kind: None,
            path: None,
            message: format!("reading arazzo file: {inner}"),
        }],
        ValidateError::ParseYaml(inner) => vec![ValidateIssue {
            source: "parseYaml".to_string(),
            kind: None,
            path: None,
            message: format!("parsing arazzo yaml: {inner}"),
        }],
        ValidateError::ComponentResolution(message) => vec![ValidateIssue {
            source: "componentResolution".to_string(),
            kind: None,
            path: None,
            message: message.clone(),
        }],
    }
}

pub fn emit_workflow_list(spec: &ArazzoSpec, json: bool) -> Result<(), String> {
    if json {
        let rows = spec
            .workflows
            .iter()
            .map(build_workflow_info)
            .collect::<Vec<_>>();
        return output_json(&rows);
    }

    println!("Workflows in {}:\n", spec.info.title);
    for wf in &spec.workflows {
        println!("  {}", wf.workflow_id);
        if !wf.summary.is_empty() {
            println!("    Summary: {}", wf.summary);
        }
        if let Some(inputs) = &wf.inputs {
            if !inputs.properties.is_empty() {
                println!("    Inputs:");
                for (name, prop) in &inputs.properties {
                    let required = if inputs.required.iter().any(|r| r == name) {
                        " (required)"
                    } else {
                        ""
                    };
                    let type_str = prop.type_.map_or("unknown".to_string(), |t| t.to_string());
                    println!("      - {name}: {type_str}{required}");
                }
            }
        }
        if !wf.outputs.is_empty() {
            let out = wf.outputs.keys().cloned().collect::<Vec<_>>();
            println!("    Outputs: {out:?}");
        }
        println!();
    }
    Ok(())
}

pub fn emit_catalog(entries: &[CatalogEntry], json: bool) -> Result<(), String> {
    if json {
        return output_json(entries);
    }

    println!("File                 Workflow ID   Summary");
    println!("-------------------  ------------  ----------------------------------------");
    for row in entries {
        for wf in &row.workflows {
            println!("{:<20} {:<12} {}", row.file, wf.id, wf.summary);
        }
    }
    Ok(())
}

pub fn emit_workflow_detail(
    spec: &ArazzoSpec,
    workflow: &Workflow,
    file: String,
    json: bool,
) -> Result<(), String> {
    if json {
        let mut inputs = BTreeMap::<String, InputDetail>::new();
        if let Some(schema) = &workflow.inputs {
            for (name, prop) in &schema.properties {
                let required = schema.required.iter().any(|r| r == name);
                inputs.insert(
                    name.clone(),
                    InputDetail {
                        type_: prop.type_.map_or(String::new(), |t| t.to_string()),
                        required,
                        description: prop.description.clone(),
                    },
                );
            }
        }

        let step_summaries = workflow.steps.iter().map(build_step_summary).collect();

        return output_json(&WorkflowDetail {
            id: workflow.workflow_id.clone(),
            file,
            title: spec.info.title.clone(),
            summary: workflow.summary.clone(),
            step_count: workflow.steps.len(),
            steps: step_summaries,
            inputs,
            outputs: workflow.outputs.keys().cloned().collect(),
            sources: build_sources(spec),
        });
    }

    println!("Workflow: {}", workflow.workflow_id);
    println!("File:     {file}");
    println!("Title:    {}", spec.info.title);
    if !workflow.summary.is_empty() {
        println!("Summary:  {}", workflow.summary);
    }
    println!("Steps:    {}", workflow.steps.len());
    println!();

    if let Some(schema) = &workflow.inputs {
        if !schema.properties.is_empty() {
            println!("Inputs:");
            for (name, prop) in &schema.properties {
                let required = if schema.required.iter().any(|r| r == name) {
                    " (required)"
                } else {
                    ""
                };
                let desc = if prop.description.is_empty() {
                    String::new()
                } else {
                    format!(" - {}", prop.description)
                };
                let type_str = prop.type_.map_or("unknown".to_string(), |t| t.to_string());
                println!("  --input {name}=<{type_str}>{required}{desc}");
            }
            println!();
        }
    }

    if !workflow.outputs.is_empty() {
        println!("Outputs:");
        for name in workflow.outputs.keys() {
            println!("  {name}");
        }
    }
    Ok(())
}

/// Builds a `run` failure in the `RunOutput::Error` shape: the non-empty
/// warning lists ride along as extra fields of the error object.
pub fn run_error(
    code: &'static str,
    message: impl Into<String>,
    warnings: &[String],
    transport_warnings: &[TransportWarning],
) -> CliError {
    let mut err = CliError::new(code, message);
    if !warnings.is_empty() {
        err = err.with_field("warnings", Value::from(warnings.to_vec()));
    }
    if !transport_warnings.is_empty() {
        match serde_json::to_value(transport_warnings) {
            Ok(value) => err = err.with_field("transportWarnings", value),
            Err(json_err) => {
                return CliError::new(CLI_OUTPUT_WRITE, format!("writing JSON: {json_err}"))
            }
        }
    }
    err
}

pub fn emit_dry_run_requests(
    json: bool,
    mut reqs: Vec<DryRunRequest>,
    warnings: &[String],
    transport_warnings: &[TransportWarning],
) -> Result<(), String> {
    // Redact serialized dry-run requests for both JSON and human-readable paths.
    for r in &mut reqs {
        redact_dry_run_request(r);
    }
    if json {
        return output_json(&RunOutput::DryRun {
            requests: reqs,
            warnings: warnings.to_vec(),
            transport_warnings: transport_warnings.to_vec(),
        });
    }
    for r in reqs {
        println!("{} {}", r.method, r.url);
        for (k, v) in r.headers {
            println!("  {k}: {v}");
        }
        if let Some(body) = r.body {
            println!("  Body: {body}");
        }
        for warning in r.warnings {
            println!("  Warning: {warning}");
        }
        println!();
    }
    Ok(())
}

pub fn emit_run_steps(steps: &[TraceStepRecord]) {
    for step in steps {
        let status_code = step
            .response
            .as_ref()
            .map(|r| r.status_code.to_string())
            .unwrap_or_else(|| "---".to_string());

        let method = step
            .request
            .as_ref()
            .map(|r| r.method.as_str())
            .unwrap_or("???");

        // Redact a copy, as `redact_trace_file` does for the trace file.
        let url = step.request.as_ref().map_or_else(
            || step.operation_path.clone(),
            |r| {
                let mut url = r.url.clone();
                redact_url(&mut url);
                url
            },
        );

        let retry_suffix = if step.attempt > 1 {
            format!(" (attempt {})", step.attempt)
        } else {
            String::new()
        };

        // A receive step has no request; its record names where the
        // message came from. Nothing here is user data.
        if let (None, Some(message)) = (&step.request, &step.message) {
            let skipped_suffix = if message.skipped_records > 0 {
                format!(" skipped={}", message.skipped_records)
            } else {
                String::new()
            };
            println!(
                "  [msg] RECEIVE {}://{}/{} partition={} offset={}{skipped_suffix}  ({duration}ms){retry_suffix}",
                message.transport,
                message.host,
                message.topic,
                message.partition,
                message.offset,
                duration = step.duration_ms,
            );
            continue;
        }

        println!(
            "  [{status_code}] {method} {url}  ({duration}ms){retry_suffix}",
            duration = step.duration_ms,
        );
    }
    println!();
}

pub fn emit_run_outputs(
    outputs: &BTreeMap<String, Value>,
    json: bool,
    warnings: &[String],
    transport_warnings: &[TransportWarning],
) -> Result<(), String> {
    if json {
        return output_json(&RunOutput::Success {
            outputs: outputs.clone(),
            warnings: warnings.to_vec(),
            transport_warnings: transport_warnings.to_vec(),
        });
    }

    if outputs.is_empty() {
        println!("Workflow completed (no outputs)");
        return Ok(());
    }

    println!("Outputs:\n");
    for (key, value) in outputs {
        let display = format_value(value);
        println!("  {key}: {display}");
    }
    Ok(())
}

pub fn emit_replay_success(
    outputs: &BTreeMap<String, Value>,
    requests_checked: usize,
    json: bool,
) -> Result<(), String> {
    if json {
        return output_json(&ReplayOutput::Success {
            outputs: outputs.clone(),
            requests_checked,
        });
    }

    println!("Replay completed");
    println!("Requests checked: {requests_checked}");
    if outputs.is_empty() {
        println!("Workflow outputs: (none)");
        return Ok(());
    }

    println!("Workflow outputs:");
    for (key, value) in outputs {
        println!("  {key}: {}", format_value(value));
    }
    Ok(())
}

fn format_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        // For arrays/objects, fall back to compact JSON
        other => other.to_string(),
    }
}

pub fn build_sources(spec: &ArazzoSpec) -> Vec<SourceInfo> {
    spec.source_descriptions
        .iter()
        .map(|src| SourceInfo {
            name: src.name.clone(),
            url: src.url.clone(),
            type_: src.type_.map(|declared| declared.to_string()),
        })
        .collect()
}

pub fn build_workflow_info(wf: &Workflow) -> WorkflowInfo {
    let inputs = wf
        .inputs
        .as_ref()
        .map(|schema| schema.properties.keys().cloned().collect())
        .unwrap_or_default();
    let outputs = wf.outputs.keys().cloned().collect::<Vec<_>>();
    WorkflowInfo {
        id: wf.workflow_id.clone(),
        summary: wf.summary.clone(),
        inputs,
        outputs,
    }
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

pub fn build_step_info(step: &Step, position: usize) -> StepInfo {
    let target = parse_step_target(step);
    StepInfo {
        step_id: step.step_id.clone(),
        description: step.description.clone(),
        method: target.method,
        url: target.url,
        operation_id: target.operation_id,
        channel_path: target.channel_path,
        referenced_workflow: target.referenced_workflow,
        action: step.action.map(|action| action.to_string()),
        timeout: step.timeout,
        correlation_id: step.correlation_id.clone(),
        depends_on: step.depends_on.clone(),
        position,
    }
}

pub fn build_step_summary(step: &Step) -> StepSummary {
    let target = parse_step_target(step);
    StepSummary {
        step_id: step.step_id.clone(),
        description: step.description.clone(),
        method: target.method,
        url: target.url,
        channel_path: target.channel_path,
        action: step.action.map(|action| action.to_string()),
        timeout: step.timeout,
        correlation_id: step.correlation_id.clone(),
        depends_on: step.depends_on.clone(),
    }
}

pub fn emit_step_list(spec_file: &str, workflow: &Workflow, json: bool) -> Result<(), String> {
    let steps: Vec<StepInfo> = workflow
        .steps
        .iter()
        .enumerate()
        .map(|(i, step)| build_step_info(step, i))
        .collect();

    if json {
        return output_json(&steps);
    }

    println!(
        "Steps in workflow \"{}\" ({}):\n",
        workflow.workflow_id, spec_file
    );
    println!(
        "  {:<4} {:<16} {:<16} Description",
        "#", "Step ID", "Target"
    );
    for info in &steps {
        let target = if let (Some(m), Some(u)) = (&info.method, &info.url) {
            format!("{m} {u}")
        } else if let Some(u) = &info.url {
            // The unsupported specification form has a target but no derived
            // method; show the value rather than hiding the step.
            u.clone()
        } else if let Some(wf) = &info.referenced_workflow {
            format!("workflow:{wf}")
        } else if let Some(channel) = &info.channel_path {
            format!("channel:{channel}")
        } else if let Some(op) = &info.operation_id {
            format!("op:{op}")
        } else {
            "---".to_string()
        };
        println!(
            "  {:<4} {:<16} {:<16} {}",
            info.position, info.step_id, target, info.description
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(operation_path: &str, has_body: bool) -> Step {
        Step {
            step_id: "s".to_string(),
            target: Some(StepTarget::OperationPath(operation_path.to_string())),
            request_body: has_body.then(arazzo_spec::RequestBody::default),
            ..Step::default()
        }
    }

    /// `describe`/`list` derive method and target through the canonical
    /// classifier. The lowercase-verb and specification-form rows are the
    /// regression cases: a private parser here used to uppercase `get` into
    /// a method and invent one for values the runtime refuses to resolve.
    #[test]
    fn step_info_method_and_url_agree_with_the_runtime() {
        let info = build_step_info(&step("get /pets", false), 0);
        assert_eq!(info.method, None);
        assert_eq!(info.url.as_deref(), Some("get /pets"));

        let info = build_step_info(&step("get /pets", true), 0);
        assert_eq!(info.method, None);
        assert_eq!(info.url.as_deref(), Some("get /pets"));

        let spec_form = "{$sourceDescriptions.petstore.url}#/paths/~1pets/get";
        let info = build_step_info(&step(spec_form, true), 0);
        assert_eq!(info.method, None);
        assert_eq!(info.url.as_deref(), Some(spec_form));

        let info = build_step_info(&step("POST {petstore}./pets", false), 0);
        assert_eq!(info.method, None);
        assert_eq!(info.url.as_deref(), Some("POST {petstore}./pets"));
    }

    #[test]
    fn x_operation_step_shows_its_method_and_redacted_url() {
        let x_operation_step = |value: &str| -> Step {
            serde_json::from_str(&format!(r#"{{"stepId":"s","x-operation":{value}}}"#))
                .unwrap_or_else(|err| panic!("{value}: {err}"))
        };

        let raw = x_operation_step(
            r#"{"method":"post","url":"https://user:pass@a.test/{id}?api_key={$inputs.key}&page=2"}"#,
        );
        let url = "https://[REDACTED]@a.test/{id}?api_key=[REDACTED]&page=2";
        let info = build_step_info(&raw, 0);
        assert_eq!(info.method.as_deref(), Some("POST"));
        assert_eq!(info.url.as_deref(), Some(url));
        assert_eq!(info.operation_id, None);
        let summary = build_step_summary(&raw);
        assert_eq!(summary.method.as_deref(), Some("POST"));
        assert_eq!(summary.url.as_deref(), Some(url));

        for value in ["null", r#"{"method":"GET","url":""}"#] {
            let malformed = x_operation_step(value);
            let info = build_step_info(&malformed, 0);
            assert_eq!((info.method, info.url), (None, None), "{value}");
            let summary = build_step_summary(&malformed);
            assert_eq!((summary.method, summary.url), (None, None), "{value}");
        }
    }
}
