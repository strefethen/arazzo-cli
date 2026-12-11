//! OpenAPI-to-Arazzo generation, introspection, and example value synthesis.

pub mod crud;
pub mod examples;
pub mod openapi_describe;
mod operation_targets;
pub mod refs;

/// Read and parse an OpenAPI spec file (YAML or JSON).
pub fn parse_openapi_file(path: &str) -> Result<openapiv3::OpenAPI, String> {
    let bytes =
        std::fs::read(path).map_err(|err| format!("reading OpenAPI spec \"{path}\": {err}"))?;
    parse_openapi(&bytes).map_err(|err| match err {
        OpenApiParseError::UnsupportedVersion(message) => message,
        err => format!("parsing OpenAPI spec \"{path}\": {err}"),
    })
}

/// Parse an already-read OpenAPI spec (YAML or JSON) without filesystem or network I/O.
///
/// The caller owns reading and authorizing the input, including any size limits.
/// External references are not loaded. Parse errors have no input pathname context.
pub fn parse_openapi_bytes(bytes: &[u8]) -> Result<openapiv3::OpenAPI, String> {
    parse_openapi(bytes).map_err(|err| match err {
        OpenApiParseError::UnsupportedVersion(message) => message,
        err => format!("parsing OpenAPI spec: {err}"),
    })
}

/// The deepest mapping/sequence nesting `parse_openapi` admits, counting the root as 1.
///
/// The typed `openapiv3` parse buffers each nested schema level again, so its
/// memory grows with document size times nesting depth.
pub const MAX_OPENAPI_NESTING_DEPTH: usize = 48;

#[derive(Debug)]
pub enum OpenApiParseError {
    UnsupportedVersion(String),
    InvalidDocument(serde_yaml_ng::Error),
    NestingTooDeep { depth: usize, limit: usize },
}

impl std::fmt::Display for OpenApiParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(message) => f.write_str(message),
            Self::InvalidDocument(err) => write!(f, "{err}"),
            Self::NestingTooDeep { depth, limit } => {
                write!(
                    f,
                    "document nesting depth {depth} exceeds the limit of {limit}"
                )
            }
        }
    }
}

/// Parse an already-read OpenAPI spec, keeping the failure kind.
///
/// Refuses unsupported versions and documents nested deeper than
/// [`MAX_OPENAPI_NESTING_DEPTH`] before the typed parse.
pub fn parse_openapi(bytes: &[u8]) -> Result<openapiv3::OpenAPI, OpenApiParseError> {
    let probe = arazzo_spec::parse_yaml_value(bytes)
        .map_err(|err| OpenApiParseError::InvalidDocument(err.into()))?;
    ensure_supported_openapi_value(&probe).map_err(OpenApiParseError::UnsupportedVersion)?;
    let depth = nesting_depth(&probe);
    if depth > MAX_OPENAPI_NESTING_DEPTH {
        return Err(OpenApiParseError::NestingTooDeep {
            depth,
            limit: MAX_OPENAPI_NESTING_DEPTH,
        });
    }
    drop(probe);
    arazzo_spec::parse_yaml_typed(bytes)
        .map_err(|err| OpenApiParseError::InvalidDocument(err.into()))
}

fn nesting_depth(value: &serde_yaml_ng::Value) -> usize {
    match value {
        serde_yaml_ng::Value::Mapping(mapping) => {
            1 + mapping.values().map(nesting_depth).max().unwrap_or(0)
        }
        serde_yaml_ng::Value::Sequence(sequence) => {
            1 + sequence.iter().map(nesting_depth).max().unwrap_or(0)
        }
        serde_yaml_ng::Value::Tagged(tagged) => nesting_depth(&tagged.value),
        _ => 0,
    }
}

/// Rejects OpenAPI 3.1 and newer with an actionable message.
///
/// The `openapiv3` model targets OpenAPI 3.0.x. A 3.1/3.2 document uses JSON
/// Schema 2020-12 constructs — for example `type` as an array such as
/// `["string", "null"]` — that otherwise fail to deserialize with an opaque
/// `invalid type: sequence, expected a string` error. Detecting the declared
/// version up front lets callers explain why ingestion failed.
pub fn ensure_supported_openapi_version(bytes: &[u8]) -> Result<(), String> {
    // A document that is not even valid YAML/JSON is left to the typed parser,
    // which reports the precise syntax error.
    match arazzo_spec::parse_yaml_value(bytes) {
        Ok(probe) => ensure_supported_openapi_value(&probe),
        Err(_) => Ok(()),
    }
}

pub fn ensure_supported_openapi_value(probe: &serde_yaml_ng::Value) -> Result<(), String> {
    let Some(version) = probe.get("openapi").and_then(|value| value.as_str()) else {
        return Ok(());
    };
    let minor = version
        .strip_prefix("3.")
        .and_then(|rest| rest.split('.').next())
        .and_then(|minor| minor.parse::<u32>().ok());
    if matches!(minor, Some(minor) if minor >= 1) {
        return Err(format!(
            "generate supports OpenAPI 3.0.x, but this spec declares {version}. \
             OpenAPI 3.1/3.2 ingestion is not yet supported (these versions use \
             JSON Schema 2020-12 constructs such as `type` arrays)."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod nesting_depth_tests {
    use super::nesting_depth;

    fn depth_of(yaml: &str) -> usize {
        match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) {
            Ok(value) => nesting_depth(&value),
            Err(err) => panic!("fixture {yaml:?} is not YAML: {err}"),
        }
    }

    #[test]
    fn nesting_depth_counts_containers_from_the_root() {
        assert_eq!(depth_of("1"), 0);
        assert_eq!(depth_of("{}"), 1);
        assert_eq!(depth_of("[]"), 1);
        assert_eq!(depth_of("a: 1"), 1);
        assert_eq!(depth_of("a: [{b: 1}]"), 3);
        assert_eq!(depth_of("!t [1]"), 1);
    }
}

#[cfg(test)]
mod version_guard_tests {
    use super::ensure_supported_openapi_version;

    #[test]
    fn accepts_openapi_30() {
        assert!(ensure_supported_openapi_version(br#"{"openapi":"3.0.3"}"#).is_ok());
    }

    #[test]
    fn rejects_openapi_31_and_32() {
        for version in ["3.1.0", "3.2.0"] {
            let doc = format!(r#"{{"openapi":"{version}"}}"#);
            let Err(err) = ensure_supported_openapi_version(doc.as_bytes()) else {
                panic!("expected {version} to be rejected");
            };
            assert!(err.contains(version), "message names the version: {err}");
            assert!(
                err.contains("3.0.x"),
                "message states the supported range: {err}"
            );
        }
    }

    #[test]
    fn ignores_documents_without_a_version() {
        // No `openapi` key and non-parseable input both defer to the typed parser.
        assert!(ensure_supported_openapi_version(br#"{"paths":{}}"#).is_ok());
        assert!(ensure_supported_openapi_version(b"not: [valid").is_ok());
    }
}
