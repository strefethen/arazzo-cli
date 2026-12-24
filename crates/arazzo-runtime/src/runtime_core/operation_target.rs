//! Source-bound operation projection shared by ID indexing and JSON Pointers.
use super::*;
use arazzo_spec::SourceDescription;
use document_set::DocumentSet;
use serde_yaml_ng::Value as Yaml;

/// An `operationId` resolved to the request it names.
pub(crate) struct ResolvedOperation {
    pub method: String,
    pub path: String,
    /// Effective operation/path/document server from its bound source.
    pub base: String,
}

/// Shared final projection for ID and pointer resolution.
pub(super) fn resolved_operation(
    target: &str,
    entry: &OperationEntry,
    document_base: &str,
) -> Result<ResolvedOperation, RuntimeError> {
    Ok(ResolvedOperation {
        method: entry.method.clone(),
        path: entry.path.clone(),
        base: operation_base(target, entry, document_base)?,
    })
}

/// The request base a source-bound operation is sent to: the server it
/// declares for itself, else its source description's document base.
fn operation_base(
    target: &str,
    entry: &OperationEntry,
    document_base: &str,
) -> Result<String, RuntimeError> {
    entry
        .server
        .base(document_base)
        .map_err(|unusable| unusable_operation_server(target, entry, unusable))
}

/// The refusal for an operation whose own `servers` declaration yields no
/// usable request base. Like every refusal at resolution it says whose limit
/// it is: a relative url is this runtime's — OpenAPI allows it, but it
/// resolves against where the document is served from — while a malformed
/// declaration is the document's to correct.
fn unusable_operation_server(
    target: &str,
    entry: &OperationEntry,
    unusable: &UnusableServer,
) -> RuntimeError {
    let named = format!(
        "operation target \"{target}\" names {} {} in {}",
        entry.method,
        entry.path,
        entry.origin.describe()
    );
    let level = unusable.level.object_name();
    let message = match &unusable.issue {
        ServerIssue::Relative(url) => format!(
            "{named}, and its {level} declares servers[0].url \"{url}\", which is relative. \
             OpenAPI resolves a relative server url against the location the document is served \
             from; this runtime reads the document from disk, so it has no HTTP location to \
             resolve it against — declare an absolute server url there"
        ),
        ServerIssue::NotAnArray => format!(
            "{named}, and its {level} declares a servers field that is not an array. OpenAPI \
             requires an array of Server Objects there, so the document must be corrected"
        ),
        ServerIssue::MissingUrl => format!(
            "{named}, and its {level} declares a first Server Object with no url. OpenAPI \
             requires a url on every Server Object, so the document must be corrected"
        ),
    };
    RuntimeError::new(RuntimeErrorKind::SourceDescriptionParse, message)
}

pub(super) struct BoundOpenApi {
    pub(super) root: Yaml,
    pub(super) label: String,
}

const FIXED_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace", "query",
];

/// Project only directly routable Operation Object positions with Path Item
/// context. References require a separate resolver and are explicitly refused.
fn operation_entry(
    root: &Yaml,
    origin: &OperationOrigin,
    tokens: &[&str],
) -> Option<OperationEntry> {
    let (path, method, additional) = match tokens {
        ["paths", path, method] if FIXED_METHODS.contains(method) => (*path, *method, false),
        ["paths", path, "additionalOperations", method] => (*path, *method, true),
        _ => return None,
    };
    if !path.starts_with('/') {
        return None;
    }
    let path_item = root.get("paths")?.get(path)?;
    if !path_item.is_mapping() || path_item.get("$ref").is_some() {
        return None;
    }
    let operation = if additional {
        // Fixed methods have their own fields. Additional keys are HTTP tokens
        // and their case is the method sent on the wire (OAS 3.2).
        if FIXED_METHODS
            .iter()
            .any(|fixed| fixed.to_uppercase() == method)
            || method.is_empty()
            || !method
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
        {
            return None;
        }
        path_item.get("additionalOperations")?.get(method)?
    } else {
        path_item.get(method)?
    };
    if !operation.is_mapping() || operation.get("$ref").is_some() {
        return None;
    }
    Some(OperationEntry {
        method: if additional {
            method.to_string()
        } else {
            method.to_uppercase()
        },
        path: path.to_string(),
        origin: origin.clone(),
        server: operation_server(path_item, operation),
    })
}

pub(super) fn index_operations(root: &Yaml, origin: &OperationOrigin, index: &mut OperationIndex) {
    let Some(paths) = root.get("paths").and_then(Yaml::as_mapping) else {
        return;
    };
    for (path, path_item) in paths {
        let Some(path) = path.as_str() else {
            continue;
        };
        for method in FIXED_METHODS {
            let tokens = ["paths", path, *method];
            index_operation(root, origin, &tokens, path_item.get(*method), index);
        }
        if let Some(additional) = path_item
            .get("additionalOperations")
            .and_then(Yaml::as_mapping)
        {
            for (method, operation) in additional {
                let Some(method) = method.as_str() else {
                    continue;
                };
                index_operation(
                    root,
                    origin,
                    &["paths", path, "additionalOperations", method],
                    Some(operation),
                    index,
                );
            }
        }
    }
}

fn index_operation(
    root: &Yaml,
    origin: &OperationOrigin,
    tokens: &[&str],
    operation: Option<&Yaml>,
    index: &mut OperationIndex,
) {
    let Some(id) = operation
        .and_then(|op| op.get("operationId"))
        .and_then(Yaml::as_str)
    else {
        return;
    };
    if let Some(entry) = operation_entry(root, origin, tokens) {
        index.push(id.to_string(), entry);
    }
}

pub(super) struct OperationLookup<'a> {
    pub(super) spec: &'a ArazzoSpec,
    pub(super) ops: &'a OperationIndex,
    pub(super) documents: &'a BTreeMap<String, BoundOpenApi>,
}

impl OperationLookup<'_> {
    pub(super) fn by_operation_id(
        &self,
        operation_id: &str,
    ) -> Result<OperationEntry, RuntimeError> {
        match classify_operation_id(operation_id) {
            OperationIdTarget::SourceQualified {
                source_name,
                operation_id: name,
            } => self.resolve_in_source(operation_id, source_name, name),
            OperationIdTarget::Bare(name) => self.resolve_bare(operation_id, name),
            OperationIdTarget::Malformed(reason) => Err(RuntimeError::new(
                RuntimeErrorKind::UnsupportedOperationIdForm,
                format!(
                    "operationId \"{operation_id}\" {reason}; supported forms are \
                     {SUPPORTED_OPERATION_ID_FORMS}"
                ),
            )),
        }
    }

    /// Resolves `$sourceDescriptions.<name>.<operationId>` against that one
    /// Source Description and no other. Unclaimed provided documents cannot
    /// satisfy or override a qualified target.
    fn resolve_in_source(
        &self,
        target: &str,
        source_name: &str,
        operation_id: &str,
    ) -> Result<OperationEntry, RuntimeError> {
        let source = self
            .spec
            .source_descriptions
            .iter()
            .find(|sd| sd.name == source_name)
            .ok_or_else(|| {
                RuntimeError::new(
                    RuntimeErrorKind::SourceDescriptionNotFound,
                    format!(
                        "sourceDescription \"{source_name}\" referenced by operationId \
                         \"{target}\" was not found"
                    ),
                )
            })?;
        // The declared `type` decides this, never the url text. The two
        // non-openapi types are refused for different reasons, so they get
        // different messages.
        //
        // An arazzo source is the specification's own limit. Step Object,
        // `operationId`: *"The name of an existing, resolvable operation"*,
        // while `workflowId` is what *"MUST be specified using a Runtime
        // Expression"* when *"the referenced workflow is contained within an
        // arazzo type sourceDescription"*. An arazzo document holds workflows,
        // so no operationId can name one and the remedy is a different field,
        // not a different runtime.
        let Some(declared) = source.type_ else {
            return Err(untyped_source("operationId", target, source_name));
        };
        if declared == SourceType::Arazzo {
            return Err(RuntimeError::new(
                RuntimeErrorKind::UnsupportedSourceDescriptionType,
                format!(
                    "operationId \"{target}\" names sourceDescription \"{source_name}\", whose \
                     type is \"{declared}\"; an arazzo source describes workflows rather than \
                     operations, so the specification does not let an operationId reference one \
                     — workflowId is the specification-correct field for workflow references, but \
                     cross-document workflow references are unsupported by this runtime"
                ),
            ));
        }
        // Any other non-openapi type is this runtime's limit, not the
        // specification's: v1.1.0 shows `operationId:
        // $sourceDescriptions.asyncOrderApi.placeOrder` in its own async step
        // example, so an asyncapi source naming an operation is conformant
        // Arazzo. Nothing here implements AsyncAPI transport, and the message
        // says whose limit it is.
        if declared != SourceType::OpenApi {
            return Err(RuntimeError::new(
                RuntimeErrorKind::UnsupportedSourceDescriptionType,
                format!(
                    "operationId \"{target}\" names sourceDescription \"{source_name}\", whose \
                     type is \"{declared}\"; this runtime resolves an operationId only against a \
                     source of type \"{expected}\"",
                    expected = SourceType::OpenApi,
                ),
            ));
        }
        match self.ops.in_source(source_name, operation_id) {
            OperationMatch::One(entry) => Ok(entry.clone()),
            OperationMatch::Missing => Err(RuntimeError::new(
                RuntimeErrorKind::OperationIdNotFound,
                format!(
                    "operationId \"{operation_id}\" was not found in sourceDescription \
                     \"{source_name}\", named by \"{target}\""
                ),
            )),
            OperationMatch::Ambiguous(entries) => Err(ambiguous_operation_id(target, &entries)),
        }
    }

    /// Resolves an unqualified `operationId`.
    ///
    /// Step Object, `operationId`: *"If multiple (non arazzo type)
    /// sourceDescriptions are defined, then the operationId MUST be specified
    /// using a Runtime Expression […] to avoid ambiguity or potential
    /// clashes."* The refusal below counts the sources the document declares
    /// rather than checking whether this particular id happens to be unique in
    /// the documents indexed today — otherwise a step keeps working until a
    /// second document starts defining the same name, and then silently
    /// changes which server it targets.
    fn resolve_bare(
        &self,
        target: &str,
        operation_id: &str,
    ) -> Result<OperationEntry, RuntimeError> {
        let sources: Vec<&str> = self
            .spec
            .source_descriptions
            .iter()
            .filter(|sd| sd.type_ != Some(SourceType::Arazzo))
            .map(|sd| sd.name.as_str())
            .collect();
        match sources.as_slice() {
            [source] => self.resolve_in_source(target, source, operation_id),
            [] => Err(RuntimeError::new(RuntimeErrorKind::OperationIdNotFound,
                format!("operationId \"{operation_id}\" has no declared operation source; provided OpenAPI documents must bind to a sourceDescription"))),
            _ => Err(RuntimeError::new(RuntimeErrorKind::OperationIdAmbiguous,
                format!("operationId \"{target}\" is unqualified, but {} non-arazzo sourceDescriptions are defined ({}); name the source with \"$sourceDescriptions.<name>.{target}\"", sources.len(), sources.join(", ")))),
        }
    }

    pub(super) fn by_operation_path(&self, target: &str) -> Result<OperationEntry, RuntimeError> {
        let (source_name, encoded_pointer) = match classify_operation_path(target) {
            OperationPathTarget::SourcePointer { source_name, encoded_pointer } => (source_name, encoded_pointer),
            OperationPathTarget::Malformed(reason) => return Err(RuntimeError::new(
                RuntimeErrorKind::UnsupportedOperationPathForm,
                format!("operationPath \"{target}\" {reason}; expected {SUPPORTED_OPERATION_PATH_FORMS}"),
            )),
        };
        let source = self.spec.source_descriptions.iter().find(|sd| sd.name == source_name)
            .ok_or_else(|| RuntimeError::new(RuntimeErrorKind::SourceDescriptionNotFound,
                format!("sourceDescription \"{source_name}\" referenced by operationPath \"{target}\" was not found")))?;
        let Some(declared) = source.type_ else {
            return Err(untyped_source("operationPath", target, source_name));
        };
        if declared != SourceType::OpenApi {
            return Err(RuntimeError::new(RuntimeErrorKind::UnsupportedSourceDescriptionType,
                format!("operationPath \"{target}\" names sourceDescription \"{source_name}\" of type \"{declared}\"; this runtime resolves operation pointers only against OpenAPI documents")));
        }
        let document = self.documents.get(source_name).ok_or_else(|| {
            RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionNotFound,
                format!("sourceDescription \"{source_name}\" has no bound OpenAPI document"),
            )
        })?;
        // The shared parser already checked percent escapes, UTF-8 and RFC6901
        // token escaping. Decode the fragment before splitting pointer tokens.
        let pointer = percent_encoding::percent_decode_str(encoded_pointer)
            .decode_utf8()
            .map_err(|err| {
                RuntimeError::new(
                    RuntimeErrorKind::UnsupportedOperationPathForm,
                    err.to_string(),
                )
            })?;
        let tokens: Vec<String> = pointer
            .strip_prefix('/')
            .into_iter()
            .flat_map(|rest| rest.split('/'))
            .map(|token| token.replace("~1", "/").replace("~0", "~"))
            .collect();
        let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let origin = OperationOrigin::Source {
            name: source_name.to_string(),
            path: document.label.clone(),
        };
        operation_entry(&document.root, &origin, &tokens).ok_or_else(|| RuntimeError::new(
            RuntimeErrorKind::SourceDescriptionParse,
            format!("sourceDescription \"{source_name}\": pointer \"#{encoded_pointer}\" in OpenAPI document \"{}\" does not select a directly routable Operation Object under paths; missing, non-operation, referenced and non-routable locations cannot supply request context", document.label),
        ))
    }

    pub(super) fn operation_object(&self, entry: &OperationEntry) -> Option<(&Yaml, &Yaml)> {
        let root = &self.documents.get(entry.origin.source_name())?.root;
        let path_item = root.get("paths")?.get(entry.path.as_str())?;
        let fixed = entry.method.to_ascii_lowercase();
        let operation =
            if FIXED_METHODS.contains(&fixed.as_str()) && entry.method == fixed.to_uppercase() {
                path_item.get(fixed.as_str())?
            } else {
                path_item
                    .get("additionalOperations")?
                    .get(entry.method.as_str())?
            };
        Some((root, operation))
    }
}

impl Engine {
    pub(super) fn operation_lookup(&self) -> OperationLookup<'_> {
        let index = &self.inner.index;
        OperationLookup {
            spec: &index.spec,
            ops: &index.source_ops,
            documents: &index.source_documents,
        }
    }

    pub(super) fn resolve_operation_path(
        &self,
        target: &str,
    ) -> Result<ResolvedOperation, RuntimeError> {
        let entry = self.operation_lookup().by_operation_path(target)?;
        let source_name = entry.origin.source_name();
        let base = self
            .inner
            .index
            .source_bases
            .get(source_name)
            .ok_or_else(|| {
                RuntimeError::new(
                    RuntimeErrorKind::SourceDescriptionNotFound,
                    format!("sourceDescription \"{source_name}\" has no document request base"),
                )
            })?;
        resolved_operation(target, &entry, base)
    }
}

pub(super) fn bind_openapi(
    documents: &mut DocumentSet,
    sd: &SourceDescription,
) -> Result<Option<BoundOpenApi>, RuntimeError> {
    let Some(bound) = documents.bind(sd)? else {
        return Ok(None);
    };
    let root = arazzo_spec::parse_yaml_value(&bound.data).map_err(|err| {
        RuntimeError::new(
            RuntimeErrorKind::SourceDescriptionParse,
            format!(
                "sourceDescription \"{}\": parsing OpenAPI document \"{}\": {err}",
                sd.name, bound.label
            ),
        )
    })?;
    Ok(Some(BoundOpenApi {
        root,
        label: bound.label,
    }))
}

/// The refusal for an `operationId` that more than one indexed document
/// defines.
///
/// Naming every definition is the point: the previous index kept only the last
/// one indexed, so a clash between two documents was invisible until the
/// request arrived at the wrong host.
fn untyped_source(field: &str, target: &str, source_name: &str) -> RuntimeError {
    RuntimeError::new(
        RuntimeErrorKind::UnsupportedSourceDescriptionType,
        format!(
            "{field} \"{target}\" names sourceDescription \"{source_name}\", which has an unspecified \
             type; this runtime does not infer one, so declare type \"openapi\""
        ),
    )
}

fn ambiguous_operation_id(target: &str, entries: &[&OperationEntry]) -> RuntimeError {
    // Deduplicated, because one document defining the same operationId under
    // two paths is a real case and naming that document twice reads as a bug
    // in the message rather than a clash inside the document.
    let mut origins: Vec<String> = Vec::with_capacity(entries.len());
    for origin in entries.iter().map(|entry| entry.origin.describe()) {
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    RuntimeError::new(
        RuntimeErrorKind::OperationIdAmbiguous,
        format!(
            "operationId \"{target}\" is defined {count} times ({origins}); it does not name one \
             operation",
            count = entries.len(),
            origins = origins.join(", "),
        ),
    )
}

/// Derives the document's request base from its OpenAPI Object `servers`
/// under the one Server Object rule, [`read_servers`]. The document level has
/// no level above it, so declaring nothing is as fatal here as declaring
/// something unusable.
pub(super) fn derive_servers_base(
    root: &serde_yaml_ng::Value,
    sd: &SourceDescription,
    document: &str,
) -> Result<String, RuntimeError> {
    match read_servers(root.get("servers")) {
        ServersField::Base(base) => Ok(base),
        ServersField::Unusable(ServerIssue::Relative(url)) => Err(RuntimeError::new(
            RuntimeErrorKind::SourceDescriptionParse,
            format!(
                "sourceDescription \"{}\": server URL \"{url}\" in OpenAPI document \
                 \"{document}\" is relative; an absolute URL is required to derive the request \
                 base",
                sd.name,
            ),
        )),
        ServersField::Undeclared
        | ServersField::Unusable(ServerIssue::NotAnArray | ServerIssue::MissingUrl) => {
            Err(RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionParse,
                format!(
                    "sourceDescription \"{}\": OpenAPI document \"{document}\" declares no \
                     servers[0].url; an absolute server URL is required to derive the request \
                     base",
                    sd.name,
                ),
            ))
        }
    }
}

/// What one `servers` field yields.
enum ServersField {
    /// The field is absent, or an empty array: this level declares nothing.
    Undeclared,
    /// The request base the field yields.
    Base(String),
    /// The field is present but yields no usable server.
    Unusable(ServerIssue),
}

/// The one Server Object rule, applied alike at the document, Path Item, and
/// Operation levels: the first Server Object's `url`, its variables' defaults
/// substituted, a trailing `/` trimmed, and a relative reference refused
/// rather than guessed at.
fn read_servers(field: Option<&serde_yaml_ng::Value>) -> ServersField {
    let Some(field) = field else {
        return ServersField::Undeclared;
    };
    let Some(servers) = field.as_sequence() else {
        return ServersField::Unusable(ServerIssue::NotAnArray);
    };
    let Some(first_server) = servers.first() else {
        return ServersField::Undeclared;
    };
    let mut url = first_server
        .get("url")
        .and_then(serde_yaml_ng::Value::as_str)
        .unwrap_or_default()
        .to_string();
    if url.is_empty() {
        return ServersField::Unusable(ServerIssue::MissingUrl);
    }
    if let Some(vars) = first_server
        .get("variables")
        .and_then(serde_yaml_ng::Value::as_mapping)
    {
        for (name, var) in vars {
            let (Some(name), Some(default)) = (
                name.as_str(),
                var.get("default").and_then(serde_yaml_ng::Value::as_str),
            ) else {
                continue;
            };
            url = url.replace(&format!("{{{name}}}"), default);
        }
    }
    if document_set::is_relative_reference(&url) {
        return ServersField::Unusable(ServerIssue::Relative(url));
    }
    ServersField::Base(url.trim_end_matches('/').to_string())
}

/// The server an operation declares for itself. The Operation Object's
/// `servers` override the Path Item Object's (OpenAPI 3.2 §4.10.1), which
/// override the document's (§4.9.1); a level that declares nothing passes to
/// the one above, and the document level is the caller's.
///
/// This is the one place that precedence lives. A resolver that reaches an
/// operation other than by operationId — the specification's JSON Pointer
/// `operationPath` — must call it too.
fn operation_server(
    path_item: &serde_yaml_ng::Value,
    operation: &serde_yaml_ng::Value,
) -> OperationServer {
    for (level, object) in [
        (ServerLevel::Operation, operation),
        (ServerLevel::PathItem, path_item),
    ] {
        match read_servers(object.get("servers")) {
            ServersField::Undeclared => continue,
            ServersField::Base(base) => return OperationServer::Declared(base),
            ServersField::Unusable(issue) => {
                return OperationServer::Unusable(UnusableServer { level, issue })
            }
        }
    }
    OperationServer::Inherited
}
