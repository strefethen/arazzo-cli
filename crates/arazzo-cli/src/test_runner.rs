use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use arazzo_runtime::{
    ClientConfig, EngineBuilder, EngineEvent, MessageTransportOptions, RuntimeErrorKind,
    TransportWarning, TransportWarningKind, WorkflowInputs,
};
use arazzo_spec::{classify_workflow_dependency, ArazzoSpec, WorkflowDependency};
use serde_json::Value;

use crate::cli::ExpressionDiagnosticsMode;
use crate::cli_error::CliError;
use crate::input_file::{self, FileInputs, InputFile, Undeclared};
use crate::output::{
    self, TestCaseResult, TestOutput, TestStatus, TestStepResult, TestSuiteResult, TestSummary,
};
use crate::transport::{self, TransportFlags};

/// Options for running the test suite (mirrors CLI flags).
pub struct TestRunOptions {
    pub inputs: BTreeMap<String, Value>,
    pub input_files: Vec<InputFile>,
    pub http_timeout: Duration,
    pub execution_timeout: Duration,
    pub headers: BTreeMap<String, String>,
    /// Each provided OpenAPI document with the path it was read from, so
    /// a sourceDescription reference resolving to that path binds to these
    /// bytes instead of reading the file again.
    pub openapi_bytes: Vec<(PathBuf, Vec<u8>)>,
    pub expr_diagnostics: ExpressionDiagnosticsMode,
    pub parallel: bool,
    pub strict_inputs: bool,
    pub max_response_size: Option<usize>,
    pub fail_fast: bool,
    pub filter: Option<regex::Regex>,
    pub transport: TransportFlags,
    /// Kafka connection options shared by every suite's engine.
    pub message_transport: MessageTransportOptions,
}

/// Discover Arazzo test specs from a list of file paths and directories.
///
/// Explicit files are selected by path; the parser determines whether their
/// contents are valid. Directories are scanned recursively.
pub fn discover_test_specs(paths: &[String]) -> Result<Vec<PathBuf>, CliError> {
    let mut specs = Vec::new();

    for path_str in paths {
        let path = Path::new(path_str);
        if !path.exists() {
            return Err(CliError::new(
                "TEST_PATH_NOT_FOUND",
                format!("path does not exist: {path_str}"),
            ));
        }
        if path.is_dir() {
            let discovered = crate::spec_discovery::discover_specs(path_str).map_err(|err| {
                CliError::new("TEST_PATH_SCAN", format!("scanning {path_str}: {err}"))
            })?;
            for p in discovered {
                specs.push(PathBuf::from(p));
            }
        } else {
            specs.push(path.to_path_buf());
        }
    }

    specs.sort();
    specs.dedup();

    if specs.is_empty() {
        return Err(CliError::new(
            "TEST_NO_SPECS",
            format!("no test specs found in: {}", paths.join(", ")),
        ));
    }

    Ok(specs)
}

/// Run the full test suite: parse specs, execute workflows, collect results.
pub async fn run_test_suite(specs: &[PathBuf], opts: &TestRunOptions) -> TestOutput {
    let run_start = Instant::now();
    let mut suites = Vec::new();
    let mut summary = TestSummary {
        total_suites: specs.len(),
        total_tests: 0,
        passed: 0,
        failed: 0,
        errors: 0,
        suite_errors: 0,
        duration_ms: 0,
    };
    let mut bail = false;
    // Transport-trust bookkeeping across all suites: the engines stay
    // stderr-silent (`apply(.., false)`); this run aggregates their
    // structured warnings, deduplicates them by kind and host so
    // "once per host per run" holds across suites, and tracks which
    // insecure exceptions any suite's request consumed.
    let mut transport_warnings: Vec<TransportWarning> = Vec::new();
    if let Some(startup) = opts.transport.startup_warning() {
        transport_warnings.push(startup);
    }
    let mut warned_hosts: Vec<(TransportWarningKind, String)> = Vec::new();
    let configured_insecure: BTreeSet<String> =
        opts.transport.insecure_hosts.iter().cloned().collect();
    let mut used_insecure: BTreeSet<String> = BTreeSet::new();
    let mut any_live_suite = false;

    for spec_path in specs {
        if bail {
            break;
        }

        let file_str = spec_path.display().to_string();
        let suite_start = Instant::now();

        // Parse the spec.
        let spec = match arazzo_validate::parse(spec_path) {
            Ok(s) => s,
            Err(err) => {
                summary.suite_errors += 1;
                suites.push(TestSuiteResult {
                    file: file_str.clone(),
                    name: spec_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| file_str.clone()),
                    tests: vec![],
                    duration_ms: suite_start.elapsed().as_millis() as u64,
                    error: Some(format!("{err}")),
                });
                if opts.fail_fast {
                    bail = true;
                }
                continue;
            }
        };

        let suite_name = if spec.info.title.is_empty() {
            spec_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| file_str.clone())
        } else {
            spec.info.title.clone()
        };

        // Plan workflow IDs before moving spec into the engine builder. This
        // is a stable topological order, not document-order fallback: a
        // malformed dependency graph is a suite error before any HTTP call.
        let workflow_ids = match plan_workflow_ids(&spec, opts.filter.as_ref()) {
            Ok(ids) => ids,
            Err(error) => {
                summary.suite_errors += 1;
                suites.push(TestSuiteResult {
                    file: file_str.clone(),
                    name: suite_name,
                    tests: vec![],
                    duration_ms: suite_start.elapsed().as_millis() as u64,
                    error: Some(error),
                });
                if opts.fail_fast {
                    bail = true;
                }
                continue;
            }
        };

        let file_inputs = match file_inputs_by_workflow(&spec, &workflow_ids, &opts.input_files) {
            Ok(file_inputs) => file_inputs,
            Err(error) => {
                summary.suite_errors += 1;
                suites.push(TestSuiteResult {
                    file: file_str.clone(),
                    name: suite_name,
                    tests: vec![],
                    duration_ms: suite_start.elapsed().as_millis() as u64,
                    error: Some(error),
                });
                if opts.fail_fast {
                    bail = true;
                }
                continue;
            }
        };

        // Build engine.
        let mut cfg = ClientConfig {
            timeout: opts.http_timeout,
            ..ClientConfig::default()
        };
        opts.transport.apply(&mut cfg, false);
        cfg.default_headers = opts.headers.clone();

        let mut builder = EngineBuilder::new(spec)
            .client_config(cfg)
            .message_transport(opts.message_transport.clone())
            .parallel(opts.parallel)
            .strict_inputs(opts.strict_inputs)
            .trace(true);

        if let Some(dir) = spec_path.parent() {
            builder = builder.source_base_dir(dir);
        }

        if let Some(max_bytes) = opts.max_response_size {
            builder = builder.max_response_bytes(max_bytes);
        }
        for (openapi_path, openapi) in &opts.openapi_bytes {
            builder = builder.openapi_spec(openapi.clone(), Some(openapi_path.clone()));
        }

        let engine = match builder.build() {
            Ok(e) => e,
            Err(err) => {
                summary.suite_errors += 1;
                suites.push(TestSuiteResult {
                    file: file_str.clone(),
                    name: suite_name,
                    tests: vec![],
                    duration_ms: suite_start.elapsed().as_millis() as u64,
                    error: Some(format!("engine build failed: {err}")),
                });
                if opts.fail_fast {
                    bail = true;
                }
                continue;
            }
        };
        any_live_suite = true;

        // Execute each workflow.
        let mut cases = Vec::new();
        let mut completed_workflows = BTreeSet::new();
        for workflow_id in &workflow_ids {
            let wf_start = Instant::now();
            let FileInputs { blobs, values } =
                file_inputs.get(workflow_id).cloned().unwrap_or_default();
            let mut inputs = opts.inputs.clone();
            inputs.extend(values);
            let exec_result = engine
                .execute_with_timeout_and_completed_workflows(
                    workflow_id,
                    WorkflowInputs::new(inputs, blobs),
                    opts.execution_timeout,
                    &completed_workflows,
                )
                .collect()
                .await;

            // Collect engine transport warnings, deduplicated by kind and
            // host across suites so "once per host per run" holds for the
            // whole invocation.
            for event in &exec_result.events {
                if let EngineEvent::TransportWarning(warning) = event {
                    if names_unwarned_host(&mut warned_hosts, warning) {
                        transport_warnings.push(warning.clone());
                    }
                }
            }

            // Extract per-step results from trace events.
            let steps: Vec<TestStepResult> = exec_result
                .events
                .iter()
                .filter_map(|ev| {
                    if let EngineEvent::TraceStep(record) = ev {
                        Some(record)
                    } else {
                        None
                    }
                })
                .map(|record| {
                    let step_status = if record.error.is_some() {
                        TestStatus::Error
                    } else {
                        TestStatus::Pass
                    };
                    TestStepResult {
                        step_id: record.step_id.clone(),
                        status: step_status,
                        duration_ms: record.duration_ms,
                        status_code: record.response.as_ref().map(|r| r.status_code),
                        error: record.error.clone(),
                    }
                })
                .collect();

            // Check for expression diagnostic warnings.
            let workflow_output_warnings = exec_result.workflow_output_warnings();
            for warning in &workflow_output_warnings {
                eprintln!(
                    "warning: {}",
                    output::format_workflow_output_warning(warning)
                );
            }
            let expr_warning_count: usize = exec_result
                .events
                .iter()
                .filter_map(|ev| {
                    if let EngineEvent::TraceStep(record) = ev {
                        Some(record.warnings.len())
                    } else {
                        None
                    }
                })
                .sum::<usize>()
                + workflow_output_warnings.len();

            // Determine workflow-level status.
            let (status, error, error_code) = match &exec_result.outputs {
                Ok(_) => {
                    // Check expr-diagnostics error mode.
                    if opts.expr_diagnostics == ExpressionDiagnosticsMode::Error
                        && expr_warning_count > 0
                    {
                        (
                            TestStatus::Error,
                            Some(format!(
                                "expression diagnostics reported {expr_warning_count} warning(s)"
                            )),
                            Some("RUNTIME_EXPRESSION_DIAGNOSTICS".to_string()),
                        )
                    } else {
                        (TestStatus::Pass, None, None)
                    }
                }
                Err(err) => {
                    let status = if err.kind == RuntimeErrorKind::SuccessCriteriaFailed {
                        TestStatus::Fail
                    } else {
                        TestStatus::Error
                    };
                    (
                        status,
                        Some(err.message.clone()),
                        Some(err.kind.code().to_string()),
                    )
                }
            };

            let duration_ms = wf_start.elapsed().as_millis() as u64;

            // Update summary counts.
            summary.total_tests += 1;
            match &status {
                TestStatus::Pass => summary.passed += 1,
                TestStatus::Fail => summary.failed += 1,
                TestStatus::Error => summary.errors += 1,
            }

            let failed = !matches!(status, TestStatus::Pass);

            cases.push(TestCaseResult {
                workflow_id: workflow_id.clone(),
                status,
                duration_ms,
                steps,
                error,
                error_code,
            });

            // Non-cancelled cases establish workflow completion even on failure.
            // Timeout and cancellation end an invocation without completing it.
            if !matches!(
                &exec_result.outputs,
                Err(err) if matches!(
                    err.kind,
                    RuntimeErrorKind::ExecutionTimeout | RuntimeErrorKind::ExecutionCancelled
                )
            ) {
                completed_workflows.insert(workflow_id.clone());
            }

            if opts.fail_fast && failed {
                bail = true;
                break;
            }
        }

        // An exception is "used" for the whole run when any suite's
        // request targeted it.
        let engine_unused: BTreeSet<String> = engine.unused_insecure_hosts().into_iter().collect();
        used_insecure.extend(configured_insecure.difference(&engine_unused).cloned());

        suites.push(TestSuiteResult {
            file: file_str,
            name: suite_name,
            tests: cases,
            duration_ms: suite_start.elapsed().as_millis() as u64,
            error: None,
        });
    }

    if any_live_suite && !opts.transport.insecure_all {
        let unused: Vec<String> = configured_insecure
            .difference(&used_insecure)
            .cloned()
            .collect();
        if let Some(warning) = transport::unused_warning(unused) {
            transport_warnings.push(warning);
        }
    }

    summary.duration_ms = run_start.elapsed().as_millis() as u64;

    TestOutput::Results {
        summary,
        suites,
        transport_warnings,
    }
}

pub(crate) fn require_cases(result: &TestOutput) -> Result<(), CliError> {
    if matches!(result, TestOutput::Results { summary, .. }
        if summary.total_tests == 0 && summary.suite_errors == 0)
    {
        return Err(CliError::new(
            "TEST_NO_CASES",
            "no workflow test cases ran across the selected suites. Check the paths and --filter",
        ));
    }
    Ok(())
}

fn file_inputs_by_workflow(
    spec: &ArazzoSpec,
    workflow_ids: &[String],
    files: &[InputFile],
) -> Result<BTreeMap<String, FileInputs>, String> {
    if files.is_empty() {
        return Ok(BTreeMap::new());
    }
    workflow_ids
        .iter()
        .map(|workflow_id| {
            let schema = spec
                .workflows
                .iter()
                .find(|workflow| &workflow.workflow_id == workflow_id)
                .and_then(|workflow| workflow.inputs.as_ref());
            input_file::convert(files, workflow_id, schema, Undeclared::Skip)
                .map(|inputs| (workflow_id.clone(), inputs))
                .map_err(|error| format!("workflow \"{workflow_id}\": {error}"))
        })
        .collect()
}

fn plan_workflow_ids(
    spec: &ArazzoSpec,
    filter: Option<&regex::Regex>,
) -> Result<Vec<String>, String> {
    let positions = spec
        .workflows
        .iter()
        .enumerate()
        .map(|(index, workflow)| (workflow.workflow_id.as_str(), index))
        .collect::<std::collections::HashMap<_, _>>();
    let selected = spec
        .workflows
        .iter()
        .enumerate()
        .filter(|(_, workflow)| filter.is_none_or(|re| re.is_match(&workflow.workflow_id)))
        .map(|(index, _)| index)
        .collect::<BTreeSet<_>>();

    if selected.is_empty() {
        return Ok(Vec::new());
    }

    for &index in &selected {
        for dependency in &spec.workflows[index].depends_on {
            match classify_workflow_dependency(dependency) {
                WorkflowDependency::External { .. } => {
                    return Err(format!(
                        "suite cannot execute workflow \"{}\": external workflow dependency \"{dependency}\" cannot be established",
                        spec.workflows[index].workflow_id
                    ));
                }
                WorkflowDependency::Invalid => {
                    return Err(format!(
                        "suite cannot execute workflow \"{}\": invalid workflow dependency \"{dependency}\"",
                        spec.workflows[index].workflow_id
                    ));
                }
                WorkflowDependency::Local(dependency_id) => {
                    let Some(&dependency_index) = positions.get(dependency_id) else {
                        return Err(format!(
                            "suite cannot execute workflow \"{}\": unknown local dependency \"{dependency_id}\"",
                            spec.workflows[index].workflow_id
                        ));
                    };
                    if !selected.contains(&dependency_index) {
                        return Err(format!(
                            "suite filter excludes required workflow \"{dependency_id}\" for \"{}\"",
                            spec.workflows[index].workflow_id
                        ));
                    }
                }
            }
        }
    }

    let mut indegree = vec![0_usize; spec.workflows.len()];
    let mut dependents = vec![Vec::<usize>::new(); spec.workflows.len()];
    for &index in &selected {
        for dependency in &spec.workflows[index].depends_on {
            let WorkflowDependency::Local(dependency_id) = classify_workflow_dependency(dependency)
            else {
                continue;
            };
            let dependency_index = positions[dependency_id];
            indegree[index] += 1;
            dependents[dependency_index].push(index);
        }
    }

    let mut ready: BTreeSet<usize> = selected
        .iter()
        .copied()
        .filter(|&index| indegree[index] == 0)
        .collect();
    let mut order = Vec::with_capacity(selected.len());
    while let Some(next) = ready.pop_first() {
        order.push(spec.workflows[next].workflow_id.clone());
        for &dependent in &dependents[next] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    if order.len() != selected.len() {
        return Err("suite workflow dependency graph contains a cycle".to_string());
    }
    Ok(order)
}

// ── TAP formatter ────────────────────────────────────────────────

pub fn format_tap(output: &TestOutput) -> String {
    let TestOutput::Results {
        summary, suites, ..
    } = output
    else {
        if let TestOutput::Error { error, .. } = output {
            return format!("TAP version 13\n1..0\nBail out! {error}\n");
        }
        return String::new();
    };

    let report_count = summary.total_tests + summary.suite_errors;
    let mut out = format!("TAP version 13\n1..{report_count}\n");
    let mut n: usize = 0;

    for suite in suites {
        if let Some(err) = &suite.error {
            n += 1;
            out.push_str(&format!("not ok {n} - {}::(parse)\n", suite.file));
            out.push_str("  ---\n");
            out.push_str(&format!("  error: \"{}\"\n", yaml_escape(err)));
            out.push_str("  ...\n");
            continue;
        }
        for case in &suite.tests {
            n += 1;
            let ok = matches!(case.status, TestStatus::Pass);
            let prefix = if ok { "ok" } else { "not ok" };
            out.push_str(&format!(
                "{prefix} {n} - {}::{}\n",
                suite.file, case.workflow_id
            ));
            out.push_str("  ---\n");
            out.push_str(&format!("  duration_ms: {}\n", case.duration_ms));
            out.push_str(&format!("  steps: {}\n", case.steps.len()));
            if let Some(err) = &case.error {
                out.push_str(&format!("  error: \"{}\"\n", yaml_escape(err)));
            }
            if let Some(code) = &case.error_code {
                out.push_str(&format!("  error_code: {code}\n"));
            }
            out.push_str("  ...\n");
        }
    }

    out
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

// ── JUnit XML formatter ──────────────────────────────────────────

pub fn format_junit(output: &TestOutput) -> String {
    let TestOutput::Results {
        summary, suites, ..
    } = output
    else {
        if let TestOutput::Error { error, .. } = output {
            return format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <testsuites name=\"arazzo\" tests=\"0\" failures=\"0\" errors=\"1\" time=\"0\">\n\
                 <testsuite name=\"arazzo\" tests=\"1\" failures=\"0\" errors=\"1\" time=\"0\">\n\
                 <testcase name=\"(setup)\" classname=\"arazzo\"><error message=\"{}\"/></testcase>\n\
                 </testsuite>\n</testsuites>\n",
                xml_escape(error)
            );
        }
        return String::new();
    };

    let total_time = summary.duration_ms as f64 / 1000.0;
    let total_tests: usize = suites
        .iter()
        .map(|s| if s.error.is_some() { 1 } else { s.tests.len() })
        .sum();
    let total_failures: usize = suites
        .iter()
        .flat_map(|s| &s.tests)
        .filter(|t| matches!(t.status, TestStatus::Fail))
        .count();
    let total_errors: usize = summary.suite_errors
        + suites
            .iter()
            .flat_map(|s| &s.tests)
            .filter(|t| matches!(t.status, TestStatus::Error))
            .count();

    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <testsuites name=\"arazzo\" tests=\"{total_tests}\" failures=\"{total_failures}\" errors=\"{total_errors}\" time=\"{total_time:.3}\">\n"
    );

    for suite in suites {
        let suite_time = suite.duration_ms as f64 / 1000.0;
        if let Some(err) = &suite.error {
            out.push_str(&format!(
                "<testsuite name=\"{}\" package=\"{}\" tests=\"1\" failures=\"0\" errors=\"1\" time=\"{suite_time:.3}\">\n\
                 <testcase name=\"(parse)\" classname=\"{}\" time=\"{suite_time:.3}\"><error message=\"{}\"/></testcase>\n\
                 </testsuite>\n",
                xml_escape(&suite.name),
                xml_escape(&suite.file),
                xml_escape(&suite.file),
                xml_escape(err),
            ));
            continue;
        }

        let suite_tests = suite.tests.len();
        let suite_failures = suite
            .tests
            .iter()
            .filter(|t| matches!(t.status, TestStatus::Fail))
            .count();
        let suite_errors = suite
            .tests
            .iter()
            .filter(|t| matches!(t.status, TestStatus::Error))
            .count();

        out.push_str(&format!(
            "<testsuite name=\"{}\" package=\"{}\" tests=\"{suite_tests}\" failures=\"{suite_failures}\" errors=\"{suite_errors}\" time=\"{suite_time:.3}\">\n",
            xml_escape(&suite.name),
            xml_escape(&suite.file),
        ));

        for case in &suite.tests {
            let case_time = case.duration_ms as f64 / 1000.0;
            out.push_str(&format!(
                "<testcase name=\"{}\" classname=\"{}\" time=\"{case_time:.3}\"",
                xml_escape(&case.workflow_id),
                xml_escape(&suite.file),
            ));
            match case.status {
                TestStatus::Pass => {
                    out.push_str("/>\n");
                }
                TestStatus::Fail => {
                    out.push_str(">\n");
                    let msg = case.error.as_deref().unwrap_or("criteria failure");
                    out.push_str(&format!(
                        "<failure message=\"{}\" type=\"CriteriaFailure\">{}</failure>\n",
                        xml_escape(msg),
                        xml_escape(msg),
                    ));
                    out.push_str("</testcase>\n");
                }
                TestStatus::Error => {
                    out.push_str(">\n");
                    let msg = case.error.as_deref().unwrap_or("runtime error");
                    let err_type = case.error_code.as_deref().unwrap_or("RuntimeError");
                    out.push_str(&format!(
                        "<error message=\"{}\" type=\"{}\">{}</error>\n",
                        xml_escape(msg),
                        xml_escape(err_type),
                        xml_escape(msg),
                    ));
                    out.push_str("</testcase>\n");
                }
            }
        }

        out.push_str("</testsuite>\n");
    }

    out.push_str("</testsuites>\n");
    out
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// ── Human summary (stderr) ───────────────────────────────────────

pub fn print_human_summary(output: &TestOutput) {
    use std::io::IsTerminal;

    let use_color = std::io::stderr().is_terminal();

    let TestOutput::Results {
        summary, suites, ..
    } = output
    else {
        if let TestOutput::Error { error, .. } = output {
            eprintln!("{}", color_str("ERROR", "\x1b[31m", use_color));
            eprintln!("  {error}");
        }
        return;
    };

    for suite in suites {
        if let Some(err) = &suite.error {
            eprintln!(
                "  {}  {}::(parse)",
                color_str("ERROR", "\x1b[33m", use_color),
                suite.file,
            );
            eprintln!("        {err}");
            continue;
        }
        for case in &suite.tests {
            let (label, color) = match case.status {
                TestStatus::Pass => ("PASS", "\x1b[32m"),
                TestStatus::Fail => ("FAIL", "\x1b[31m"),
                TestStatus::Error => ("ERROR", "\x1b[33m"),
            };
            eprintln!(
                "  {}  {}::{} ({}ms)",
                color_str(label, color, use_color),
                suite.file,
                case.workflow_id,
                case.duration_ms,
            );
            if let Some(err) = &case.error {
                eprintln!("        {err}");
            }
        }
    }

    eprintln!();
    let ok_suites = suites.iter().filter(|s| s.error.is_none()).count();
    let errored_suites = summary.suite_errors;
    eprintln!(
        "Suites: {} total ({ok_suites} ok, {errored_suites} errored)",
        summary.total_suites,
    );

    let mut parts = Vec::new();
    if summary.passed > 0 {
        parts.push(color_str(
            &format!("{} passed", summary.passed),
            "\x1b[32m",
            use_color,
        ));
    }
    if summary.failed > 0 {
        parts.push(color_str(
            &format!("{} failed", summary.failed),
            "\x1b[31m",
            use_color,
        ));
    }
    if summary.errors > 0 {
        parts.push(color_str(
            &format!("{} errored", summary.errors),
            "\x1b[33m",
            use_color,
        ));
    }
    parts.push(format!("{} total", summary.total_tests));
    eprintln!("Tests:  {}", parts.join(", "));

    let secs = summary.duration_ms as f64 / 1000.0;
    eprintln!("Time:   {secs:.3}s");
}

fn names_unwarned_host(
    warned: &mut Vec<(TransportWarningKind, String)>,
    warning: &TransportWarning,
) -> bool {
    let mut unwarned = false;
    for host in &warning.hosts {
        let entry = (warning.kind, host.clone());
        if !warned.contains(&entry) {
            warned.push(entry);
            unwarned = true;
        }
    }
    unwarned
}

fn color_str(text: &str, ansi: &str, use_color: bool) -> String {
    if use_color {
        format!("{ansi}{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{names_unwarned_host, plan_workflow_ids};
    use arazzo_runtime::{TransportWarning, TransportWarningKind};
    use arazzo_spec::{ArazzoSpec, Workflow};

    #[test]
    fn a_transport_warning_is_kept_once_per_kind_and_host() {
        use TransportWarningKind::{CleartextCredentials, DefaultHeadersWithheld};

        let mut warned = Vec::new();
        let kept: Vec<bool> = [
            (CleartextCredentials, "api.example"),
            (DefaultHeadersWithheld, "api.example"),
            (CleartextCredentials, "api.example"),
            (DefaultHeadersWithheld, "api.example"),
            (DefaultHeadersWithheld, "other.example"),
        ]
        .into_iter()
        .map(|(kind, host)| {
            let warning = TransportWarning {
                kind,
                hosts: vec![host.to_string()],
                message: String::new(),
            };
            names_unwarned_host(&mut warned, &warning)
        })
        .collect();

        assert_eq!(kept, [true, true, false, false, true]);
    }

    #[test]
    fn plans_stable_topological_order_and_preserves_document_order_when_ready() {
        let spec = ArazzoSpec {
            workflows: vec![
                Workflow {
                    workflow_id: "later-ready".to_string(),
                    ..Workflow::default()
                },
                Workflow {
                    workflow_id: "dependent".to_string(),
                    depends_on: vec!["root".to_string()],
                    ..Workflow::default()
                },
                Workflow {
                    workflow_id: "root".to_string(),
                    ..Workflow::default()
                },
            ],
            ..ArazzoSpec::default()
        };
        let order = match plan_workflow_ids(&spec, None) {
            Ok(order) => order,
            Err(error) => panic!("expected acyclic graph: {error}"),
        };
        assert_eq!(order, ["later-ready", "root", "dependent"]);
    }

    #[test]
    fn newly_ready_earlier_workflows_precede_later_ready_ones() {
        let mut spec = ArazzoSpec::default();
        for name in ["leaf", "middle", "root", "other"] {
            spec.workflows.push(Workflow {
                workflow_id: name.into(),
                ..Workflow::default()
            });
        }
        spec.workflows[0].depends_on = vec!["middle".into()];
        spec.workflows[1].depends_on = vec!["root".into()];
        let order = plan_workflow_ids(&spec, None).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(order, ["root", "middle", "leaf", "other"]);
        spec.workflows[2].depends_on = vec!["leaf".into()];
        assert!(plan_workflow_ids(&spec, None).is_err());
    }

    #[test]
    fn rejects_filtered_transitive_and_external_dependencies() {
        let spec = ArazzoSpec {
            workflows: vec![
                Workflow {
                    workflow_id: "root".to_string(),
                    ..Workflow::default()
                },
                Workflow {
                    workflow_id: "middle".to_string(),
                    depends_on: vec!["root".to_string()],
                    ..Workflow::default()
                },
                Workflow {
                    workflow_id: "leaf".to_string(),
                    depends_on: vec!["middle".to_string()],
                    ..Workflow::default()
                },
            ],
            ..ArazzoSpec::default()
        };
        let filter = match regex::Regex::new("leaf|middle") {
            Ok(filter) => filter,
            Err(error) => panic!("filter should compile: {error}"),
        };
        let error = match plan_workflow_ids(&spec, Some(&filter)) {
            Ok(order) => panic!("filter should omit root and fail: {order:?}"),
            Err(error) => error,
        };
        assert!(error.contains("root"));

        let external = ArazzoSpec {
            workflows: vec![Workflow {
                workflow_id: "leaf".to_string(),
                depends_on: vec!["$sourceDescriptions.shared.root".to_string()],
                ..Workflow::default()
            }],
            ..ArazzoSpec::default()
        };
        let error = match plan_workflow_ids(&external, None) {
            Ok(order) => panic!("external dependency should fail: {order:?}"),
            Err(error) => error,
        };
        assert!(error.contains("external workflow dependency"));
    }
}
