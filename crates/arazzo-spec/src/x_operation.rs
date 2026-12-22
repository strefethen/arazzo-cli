use serde_yaml_ng::{Mapping, Value};

use crate::media_type::is_token;

pub const X_OPERATION_EXTENSION: &str = "x-operation";

const METHOD_FIELD: &str = "method";
const URL_FIELD: &str = "url";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XOperation<'a> {
    pub method: String,
    pub url: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MalformedXOperation {
    NotAMapping,
    MissingField(&'static str),
    UnsupportedField(String),
    NonStringFieldName,
    NotANonEmptyString(&'static str),
    MethodNotAToken,
}

impl std::fmt::Display for MalformedXOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAMapping => {
                write!(
                    f,
                    "{X_OPERATION_EXTENSION} must be a mapping with exactly the fields \
                     {METHOD_FIELD} and {URL_FIELD}"
                )
            }
            Self::MissingField(field) => write!(f, "{X_OPERATION_EXTENSION}.{field} is required"),
            Self::UnsupportedField(field) => write!(
                f,
                "{X_OPERATION_EXTENSION} has unsupported field {field:?}; only {METHOD_FIELD} \
                 and {URL_FIELD} are allowed"
            ),
            Self::NonStringFieldName => write!(
                f,
                "{X_OPERATION_EXTENSION} has a field name that is not a string; only \
                 {METHOD_FIELD} and {URL_FIELD} are allowed"
            ),
            Self::NotANonEmptyString(field) => {
                write!(
                    f,
                    "{X_OPERATION_EXTENSION}.{field} must be a non-empty string"
                )
            }
            Self::MethodNotAToken => write!(
                f,
                "{X_OPERATION_EXTENSION}.{METHOD_FIELD} must be an HTTP method token"
            ),
        }
    }
}

impl std::error::Error for MalformedXOperation {}

pub fn classify_x_operation(value: &Value) -> Result<XOperation<'_>, MalformedXOperation> {
    let fields = value.as_mapping().ok_or(MalformedXOperation::NotAMapping)?;
    for name in fields.keys() {
        match name {
            Value::String(name) if name == METHOD_FIELD || name == URL_FIELD => {}
            Value::String(name) => {
                return Err(MalformedXOperation::UnsupportedField(name.clone()));
            }
            _ => return Err(MalformedXOperation::NonStringFieldName),
        }
    }
    let method = non_empty_string(fields, METHOD_FIELD)?;
    let url = non_empty_string(fields, URL_FIELD)?;
    if !is_token(method) {
        return Err(MalformedXOperation::MethodNotAToken);
    }
    Ok(XOperation {
        method: method.to_ascii_uppercase(),
        url,
    })
}

pub fn authored_x_operation_url(value: &Value) -> Option<&str> {
    non_empty_string(value.as_mapping()?, URL_FIELD).ok()
}

fn non_empty_string<'a>(
    fields: &'a Mapping,
    field: &'static str,
) -> Result<&'a str, MalformedXOperation> {
    fields
        .get(field)
        .ok_or(MalformedXOperation::MissingField(field))?
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or(MalformedXOperation::NotANonEmptyString(field))
}

pub fn has_http_scheme(url: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    })
}
