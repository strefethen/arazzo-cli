//! Source Description Object fields. `type` is not REQUIRED and has no
//! default, so an omitted one stays unknown.

use std::collections::{HashMap, HashSet};

use arazzo_spec::{SourceDescription, SourceType};
use iri_string::types::UriReferenceStr;

use crate::{
    check_identifier_warning, check_unknown_fields, Diagnostic, IdentifierClass, Severity,
    ValidationErrorKind,
};

pub(crate) fn check<'a>(
    sources: &'a [SourceDescription],
    diagnostics: &mut Vec<Diagnostic>,
) -> HashMap<&'a str, Option<SourceType>> {
    let mut names = HashSet::<&str>::new();
    let mut types = HashMap::<&str, Option<SourceType>>::new();
    for (idx, source) in sources.iter().enumerate() {
        let path = format!("sourceDescriptions[{idx}]");
        check_unknown_fields(&path, &source.extensions, diagnostics);
        if source.name.is_empty() {
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                kind: ValidationErrorKind::MissingRequiredField,
                path: format!("{path}.name"),
                message: format!("{path}.name is required"),
            });
        } else if !names.insert(&source.name) {
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                kind: ValidationErrorKind::DuplicateIdentifier,
                path: format!("{path}.name"),
                message: format!("{path}.name '{}' is duplicate", source.name),
            });
        } else if let Some(diagnostic) = check_identifier_warning(
            &format!("{path}.name"),
            &source.name,
            IdentifierClass::Identifier,
        ) {
            diagnostics.push(diagnostic);
        }
        types.insert(source.name.as_str(), source.type_);
        if source.url.is_empty() {
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                kind: ValidationErrorKind::MissingRequiredField,
                path: format!("{path}.url"),
                message: format!("{path}.url is required"),
            });
        } else if let Err(err) = UriReferenceStr::new(&source.url) {
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                kind: ValidationErrorKind::InvalidReference,
                path: format!("{path}.url"),
                message: format!("{path}.url must be a valid RFC 3986 URI-reference: {err}"),
            });
        }
    }
    types
}
