use super::{Diagnostic, Severity, ValidationError, ValidationErrorKind};

/// Character class for [`check_identifier`]. Implemented as a byte-class
/// predicate rather than `regex`: `arazzo-validate`'s `Cargo.toml` does not
/// depend on `regex`, and the workspace denies `unwrap_used`/`expect_used`,
/// which rules out the usual `LazyLock::new(|| Regex::new(..).unwrap())`.
/// Anchored by construction — `chars().all(..)` covers the entire string end
/// to end, so there is no unanchored-regex failure mode to introduce later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IdentifierClass {
    /// `^[A-Za-z0-9_\-]+$` — the SHOULD-level `workflowId`/`stepId`/
    /// `sourceDescriptions[].name` definition-site positions. Checked via
    /// [`check_identifier_warning`], never [`check_identifier`]: a SHOULD
    /// violation is a warning, not an error.
    Identifier,
    /// `^[a-zA-Z0-9\.\-_]+$` — the MUST-level `outputs` keys and Components
    /// map keys this ticket enforces.
    DottedKey,
}

impl IdentifierClass {
    fn is_valid(self, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        value.chars().all(|c| match self {
            Self::Identifier => c.is_ascii_alphanumeric() || c == '-' || c == '_',
            Self::DottedKey => c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_',
        })
    }

    const fn regex_label(self) -> &'static str {
        match self {
            Self::Identifier => "^[A-Za-z0-9_\\-]+$",
            Self::DottedKey => "^[a-zA-Z0-9\\.\\-_]+$",
        }
    }
}

/// Shared body for [`check_identifier`] and [`check_identifier_warning`].
/// Returns `None` when `value` is valid under `class`, otherwise a
/// diagnostic at `severity` naming the offending value and the regular
/// expression it should or must match.
fn identifier_diagnostic(
    path: &str,
    value: &str,
    class: IdentifierClass,
    severity: Severity,
) -> Option<Diagnostic> {
    if class.is_valid(value) {
        return None;
    }
    let verb = match severity {
        Severity::Error => "must",
        Severity::Warning => "should",
    };
    Some(Diagnostic {
        severity,
        kind: ValidationErrorKind::InvalidIdentifier,
        path: path.to_string(),
        message: format!(
            "{path} value {value:?} {verb} match the regular expression {}",
            class.regex_label()
        ),
    })
}

/// Validates `value` at `path` against `class`. Returns `None` when valid,
/// otherwise an error-severity [`ValidationError`] naming the offending value
/// and the regular expression it must match. MUST-level positions only.
pub(super) fn check_identifier(
    path: &str,
    value: &str,
    class: IdentifierClass,
) -> Option<ValidationError> {
    identifier_diagnostic(path, value, class, Severity::Error)
}

/// Validates `value` at `path` against `class`. Returns `None` when valid,
/// otherwise a warning-severity [`Diagnostic`] naming the offending value and
/// the regular expression it should match. SHOULD-level positions only —
/// never fails validation on its own; promoted to an error by the shared
/// `--strict` mechanism.
pub(super) fn check_identifier_warning(
    path: &str,
    value: &str,
    class: IdentifierClass,
) -> Option<Diagnostic> {
    identifier_diagnostic(path, value, class, Severity::Warning)
}
