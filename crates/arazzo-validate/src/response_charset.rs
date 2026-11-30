use arazzo_spec::media_type::{
    response_charset, usable_response_charset, RESPONSE_CHARSET_EXTENSION,
};
use arazzo_spec::{Step, StepTarget};

use crate::{Diagnostic, Severity, ValidationErrorKind};

pub(crate) fn check(step: &Step, step_path: &str, diagnostics: &mut Vec<Diagnostic>) {
    let Some(value) = response_charset(step) else {
        return;
    };
    let path = format!("{step_path}.{RESPONSE_CHARSET_EXTENSION}");
    if let Err(unusable) = usable_response_charset(value) {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidResponseCharset,
            path: path.clone(),
            message: format!("{path} {unusable}"),
        });
    }
    let target = match &step.target {
        Some(StepTarget::WorkflowId(_)) => "workflowId",
        Some(StepTarget::ChannelPath(_)) => "channelPath",
        _ => return,
    };
    diagnostics.push(Diagnostic::warning(
        ValidationErrorKind::InvalidResponseCharset,
        path.clone(),
        format!("{path} has no effect on a {target} step, which receives no HTTP response"),
    ));
}
