use arazzo_spec::{
    classify_x_operation, has_http_scheme, ArazzoSpec, Step, StepTarget, X_OPERATION_EXTENSION,
};

use crate::expressions::validate_value_source;
use crate::{Diagnostic, Severity, ValidationErrorKind};

const RAW_ONLY_WITHOUT_SOURCES: &str = "sourceDescriptions is absent or empty; this document runs \
     here because every request step uses x-operation, but Arazzo requires at least one entry and \
     other tools, Redocly Respect included, reject a document without one";

pub(crate) fn check(
    step: &Step,
    value: &serde_yaml_ng::Value,
    step_path: &str,
    arazzo_version: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match classify_x_operation(value) {
        Ok(target) => check_url(
            target.url,
            &format!("{step_path}.{X_OPERATION_EXTENSION}.url"),
            arazzo_version,
            diagnostics,
        ),
        Err(defect) => diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidStepTarget,
            path: format!("{step_path}.{X_OPERATION_EXTENSION}"),
            message: format!("{step_path}.{defect}"),
        }),
    }
    if step.action.is_some() {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidAsyncStep,
            path: format!("{step_path}.action"),
            message: format!(
                "{step_path}.action is not applicable to {X_OPERATION_EXTENSION} targets"
            ),
        });
    }
}

fn check_url(url: &str, path: &str, arazzo_version: &str, diagnostics: &mut Vec<Diagnostic>) {
    let is_literal = !url.contains('{') && !url.starts_with('$');
    if is_literal && !has_http_scheme(url) {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidStepTarget,
            path: path.to_owned(),
            message: format!("{path} must begin with http:// or https://"),
        });
    }
    validate_value_source(path, &url.into(), arazzo_version, diagnostics);
}

pub(crate) fn raw_only_without_sources_warning(spec: &ArazzoSpec) -> Option<&'static str> {
    let mut has_raw_step = false;
    for step in spec.workflows.iter().flat_map(|workflow| &workflow.steps) {
        match &step.target {
            Some(StepTarget::XOperation(_)) => has_raw_step = true,
            Some(
                StepTarget::OperationId(_)
                | StepTarget::OperationPath(_)
                | StepTarget::ChannelPath(_),
            ) => return None,
            Some(StepTarget::WorkflowId(_)) | None => {}
        }
    }
    has_raw_step.then_some(RAW_ONLY_WITHOUT_SOURCES)
}
