use arazzo_spec::media_type::{charset_encoding, response_charset, RESPONSE_CHARSET_EXTENSION};
use arazzo_spec::{Step, StepTarget};

use crate::{Diagnostic, Severity, ValidationErrorKind};

pub(crate) fn check(step: &Step, step_path: &str, diagnostics: &mut Vec<Diagnostic>) {
    let Some(value) = response_charset(step) else {
        return;
    };
    let path = format!("{step_path}.{RESPONSE_CHARSET_EXTENSION}");
    let refusal = match value.as_str() {
        None => Some(format!("{path} must be a string naming a charset")),
        Some(label) if charset_encoding(label).is_none() => Some(format!(
            "{path} \"{label}\" is not a supported charset label"
        )),
        Some(_) => None,
    };
    if let Some(message) = refusal {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidResponseCharset,
            path: path.clone(),
            message,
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
