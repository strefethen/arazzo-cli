//! Document identity and reference resolution for Arazzo Description
//! references (Arazzo 1.1 §5.5 "Parsing Documents", §5.6 "Relative References
//! in Arazzo Description URIs").
//!
//! Resolution and retrieval are separate concerns and only the first lives
//! here. Nothing in this module can reach the network: a reference either
//! matches the identity of a document already provided to the engine, or names
//! a local file, or is refused. That is the mechanism the specification itself
//! describes — §9.6 presents identity-based referencing as what lets an
//! implementation "locate documents from a provided collection without making
//! network requests" — so the absence of retrieval is a design position, not a
//! missing feature.
//!
//! The four ordered phases:
//!
//! 1. Parse the whole provided set and assign each member its identity: its
//!    `$self` when that is an absolute URI, otherwise its retrieval URI as
//!    `file:///abs/path`. Arazzo 1.1 §5.5.2 and OpenAPI 3.2 §4.1.1 state the
//!    same rule — *"references MUST use the target document's `$self` URI if
//!    the `$self` field is present"* — so one rule covers both document kinds.
//!    §5.5 also forbids treating a reference as unresolvable "before
//!    completely parsing all documents provided to the implementation", which
//!    is why the whole set is parsed before any reference is bound.
//! 2. Establish the base URI per §5.6.1: the Arazzo document's `$self` when
//!    absolute; a relative `$self` resolved against the retrieval URI first;
//!    otherwise the retrieval URI itself.
//! 3. Resolve each `sourceDescriptions[].url` against that base URI, then bind
//!    the resulting absolute URI to a document: an identity match in the
//!    provided set wins, a `file://` URI is read from disk, anything else is
//!    refused.
//! 4. Indexing is the caller's job and is unchanged — this module hands back
//!    bytes and a label.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arazzo_spec::{ArazzoSpec, SourceDescription, SourceType};

use super::source_document::{NativeSourceDocumentLoader, SourceDocumentLoader};
use super::url_crate::{ParseError, Url};
use super::{RuntimeError, RuntimeErrorKind};

/// A document handed to the engine by its operator, together with the location
/// it was read from when the caller knows one. The retrieval path is what
/// gives an otherwise anonymous document an identity to be referenced by.
pub(super) struct ProvidedDocument {
    data: Vec<u8>,
    retrieval_path: Option<PathBuf>,
}

impl ProvidedDocument {
    fn label(&self, index: usize) -> String {
        match &self.retrieval_path {
            Some(path) => path.display().to_string(),
            None => format!("#{}", index + 1),
        }
    }

    pub(super) fn new(data: Vec<u8>, retrieval_path: Option<PathBuf>) -> Self {
        Self {
            data,
            retrieval_path,
        }
    }
}

/// One parsed member of the provided set.
struct SetMember {
    /// The URI this document answers to. `None` when it declares no absolute
    /// `$self` and was handed over without a retrieval path, which leaves it
    /// unreachable by reference.
    identity: Option<String>,
    data: Vec<u8>,
}

/// A Source Description bound to the document it names.
pub(super) struct BoundDocument {
    pub(super) data: Vec<u8>,
    /// How diagnostics name this document: the local path when it was read
    /// from disk, otherwise the URI it was bound by.
    pub(super) label: String,
}

/// Failures of the deliberately local-only binding used by the deferred
/// AsyncAPI target resolver. No provided-document or network lookup occurs.
#[allow(dead_code)]
#[derive(Debug)]
pub(super) enum LocalSourceError {
    MissingBase(String),
    InvalidUrl(String),
    UnsupportedUri(String),
    MissingFile(PathBuf),
    ReadFile(PathBuf, std::io::Error),
}

/// The provided set, parsed, with the base URI every reference resolves
/// against.
pub(super) struct DocumentSet {
    /// `None` when the Arazzo document declares no absolute `$self` and the
    /// caller supplied no directory to resolve against, which leaves relative
    /// references unresolvable.
    base: Option<Url>,
    /// The `$self` the Arazzo document declared, and whether a retrieval URI
    /// was available to resolve it against. Kept only so a refusal can tell
    /// the two causes of a missing base URI apart: a `$self` that cannot be
    /// resolved at all, and a relative one with nothing to resolve against.
    declared_self: Option<String>,
    had_retrieval_base: bool,
    members: Vec<SetMember>,
    source_document_loader: Option<Arc<dyn SourceDocumentLoader>>,
}

impl DocumentSet {
    /// Phases 1 and 2: parse every provided document to learn its identity,
    /// then establish the base URI relative references resolve against.
    pub(super) fn new(
        spec: &ArazzoSpec,
        base_dir: Option<&Path>,
        provided: Vec<ProvidedDocument>,
    ) -> Result<Self, RuntimeError> {
        let retrieval_base = match base_dir {
            Some(dir) => Some(directory_uri(dir)?),
            None => None,
        };
        let members = provided
            .into_iter()
            .enumerate()
            .map(|(index, document)| {
                let identity = document_self_uri(&document)
                    .map_err(|err| {
                        RuntimeError::new(
                            RuntimeErrorKind::SourceDescriptionParse,
                            format!(
                                "parsing provided source document \"{}\": {err}",
                                document.label(index)
                            ),
                        )
                    })?
                    .or_else(|| document.retrieval_path.as_deref().and_then(file_uri));
                Ok(SetMember {
                    identity,
                    data: document.data,
                })
            })
            .collect::<Result<_, RuntimeError>>()?;
        Ok(Self {
            had_retrieval_base: retrieval_base.is_some(),
            base: base_uri(spec.self_uri.as_deref(), retrieval_base),
            declared_self: spec.self_uri.clone(),
            members,
            source_document_loader: None,
        })
    }

    pub(super) fn set_source_document_loader(
        &mut self,
        loader: Option<Arc<dyn SourceDocumentLoader>>,
    ) {
        self.source_document_loader = loader;
    }

    /// Phase 3: resolve one Source Description's url and bind it to a document.
    ///
    /// Non-OpenAPI sources are left to their transport; an OpenAPI source must
    /// bind to provided bytes or a local file, with no URL-as-request-base path.
    pub(super) fn bind(
        &mut self,
        sd: &SourceDescription,
    ) -> Result<Option<BoundDocument>, RuntimeError> {
        if sd.type_ != Some(SourceType::OpenApi) {
            return Ok(None);
        }
        let authored_is_relative = is_relative_reference(&sd.url);
        let Some(resolved) = self.resolve(sd, authored_is_relative)? else {
            return Err(RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionNotFound,
                format!(
                    "sourceDescription \"{}\": invalid document URL \"{}\"",
                    sd.name, sd.url
                ),
            ));
        };
        let identity = identity_of(&resolved);

        if let Some(member) = self
            .members
            .iter_mut()
            .find(|member| member.identity.as_deref() == Some(identity.as_str()))
        {
            // An identity match binds without touching the filesystem, which
            // is the whole point of §5.5.2: the document is already here.
            return Ok(Some(BoundDocument {
                data: member.data.clone(),
                label: identity,
            }));
        }

        if resolved.scheme() != "file" {
            return Err(RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionNotFound,
                format!(
                    "sourceDescription \"{name}\": url \"{url}\" resolved against base URI \
                     \"{base}\" to \"{resolved}\", which is not a document provided to this \
                     engine; provide that document so it can be bound by identity — no document \
                     is retrieved over the network",
                    name = sd.name,
                    url = sd.url,
                    base = self.base_display(),
                ),
            ));
        }

        let Some(path) = resolved.to_file_path().ok() else {
            return Err(RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionNotFound,
                format!(
                    "sourceDescription \"{name}\": url \"{url}\" resolved against base URI \
                     \"{base}\" to \"{resolved}\", which is not a usable local file path",
                    name = sd.name,
                    url = sd.url,
                    base = self.base_display(),
                ),
            ));
        };
        let data = match &self.source_document_loader {
            Some(loader) => loader.load(&sd.name, &path)?,
            None => NativeSourceDocumentLoader {
                authored_url: &sd.url,
                base_uri: self.base_display(),
                resolved_uri: resolved.as_str(),
            }
            .load(&sd.name, &path)?,
        };
        Ok(Some(BoundDocument {
            data,
            label: path.display().to_string(),
        }))
    }

    /// Bind exactly one declared source from a local file using the same URI
    /// resolution as OpenAPI. This private seam is not called by engine build.
    #[allow(dead_code)]
    pub(super) fn bind_local_source(
        &self,
        sd: &SourceDescription,
    ) -> Result<BoundDocument, LocalSourceError> {
        let relative = is_relative_reference(&sd.url);
        if relative && self.base.is_none() {
            return Err(LocalSourceError::MissingBase(sd.url.clone()));
        }
        let resolved = self
            .resolve(sd, relative)
            .map_err(|err| LocalSourceError::InvalidUrl(err.to_string()))?
            .ok_or_else(|| LocalSourceError::InvalidUrl(sd.url.clone()))?;
        if resolved.scheme() != "file" {
            return Err(LocalSourceError::UnsupportedUri(resolved.to_string()));
        }
        let path = resolved
            .to_file_path()
            .map_err(|()| LocalSourceError::InvalidUrl(resolved.to_string()))?;
        let data = fs::read(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                LocalSourceError::MissingFile(path.clone())
            } else {
                LocalSourceError::ReadFile(path.clone(), err)
            }
        })?;
        Ok(BoundDocument {
            data,
            label: path.display().to_string(),
        })
    }

    /// Joins an authored url onto the base URI, or refuses when a relative url
    /// has no base to resolve against.
    fn resolve(
        &self,
        sd: &SourceDescription,
        authored_is_relative: bool,
    ) -> Result<Option<Url>, RuntimeError> {
        if !authored_is_relative {
            return Ok(Url::parse(&sd.url).ok());
        }
        let Some(base) = self.base.as_ref() else {
            // Which cause is named decides whether the remedy works. A `$self`
            // that had a retrieval URI to resolve against and still produced no
            // base is itself the fault, and supplying a directory would not
            // help. Every other way to arrive here — no `$self`, or a relative
            // one with nothing to resolve it against — is answered by the
            // directory, so do not blame a `$self` that is merely relative.
            let cause = match self.declared_self.as_deref() {
                Some(declared) if self.had_retrieval_base => format!(
                    "its $self \"{declared}\" is not a URI this runtime can resolve against the \
                     document's retrieval URI"
                ),
                _ => "declare an absolute $self, or provide the Arazzo document's directory via \
                      EngineBuilder::source_base_dir"
                    .to_string(),
            };
            return Err(RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionLoad,
                format!(
                    "sourceDescription \"{}\": relative url \"{}\" has no base URI to resolve \
                     against: {cause}",
                    sd.name, sd.url
                ),
            ));
        };
        base.join(&sd.url).map(Some).map_err(|err| {
            RuntimeError::new(
                RuntimeErrorKind::SourceDescriptionLoad,
                format!(
                    "sourceDescription \"{name}\": url \"{url}\" cannot be resolved against base \
                     URI \"{base}\": {err}",
                    name = sd.name,
                    url = sd.url,
                    base = base.as_str(),
                ),
            )
        })
    }

    fn base_display(&self) -> &str {
        self.base.as_ref().map_or("<none>", Url::as_str)
    }
}

/// The local files a build or a run will read, keyed by source name: every
/// `openapi` source (bound at engine build) and every `asyncapi` source
/// (bound when a receive step is armed).
///
/// Callers that gate filesystem access (the MCP server) vet these before
/// building an engine, and `--export-run` refuses to overwrite them. Identity
/// binding only ever removes a read — a source whose reference matches a
/// provided document reads nothing — so this list covers every read the
/// engine can perform, and covers it exactly whenever no documents are
/// provided, which is the MCP server's case.
pub(super) fn local_source_paths(spec: &ArazzoSpec, base_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(base) = directory_uri(base_dir) else {
        return Vec::new();
    };
    let base = base_uri(spec.self_uri.as_deref(), Some(base));
    spec.source_descriptions
        .iter()
        .filter(|sd| {
            matches!(sd.type_, Some(SourceType::OpenApi | SourceType::AsyncApi))
                && !sd.url.is_empty()
        })
        .filter_map(|sd| {
            let resolved = match Url::parse(&sd.url) {
                Ok(absolute) => absolute,
                Err(ParseError::RelativeUrlWithoutBase) => base.as_ref()?.join(&sd.url).ok()?,
                Err(_) => return None,
            };
            let path = resolved.to_file_path().ok()?;
            Some((sd.name.clone(), path))
        })
        .collect()
}

/// Whether `reference` is an RFC 3986 relative reference: text with no scheme,
/// which can only be resolved against a base URI. The one test for "relative"
/// in this runtime, shared by Source Description urls and server urls.
pub(super) fn is_relative_reference(reference: &str) -> bool {
    matches!(
        Url::parse(reference),
        Err(ParseError::RelativeUrlWithoutBase)
    )
}

/// The base URI relative references resolve against, per §5.6.1: an absolute
/// `$self` wins; a relative `$self` is itself resolved against the retrieval
/// URI before being used as a base; with no `$self` the retrieval URI is the
/// base.
fn base_uri(self_uri: Option<&str>, retrieval: Option<Url>) -> Option<Url> {
    match self_uri {
        Some(declared) => match Url::parse(declared) {
            Ok(absolute) => Some(absolute),
            Err(_) => retrieval.and_then(|base| base.join(declared).ok()),
        },
        None => retrieval,
    }
}

/// A document's self-assigned URI, when it declares an absolute one. A
/// document this runtime cannot parse contributes no identity; the parse
/// failure keeps surfacing where it always has, at indexing.
fn document_self_uri(
    document: &ProvidedDocument,
) -> Result<Option<String>, arazzo_spec::YamlAdmissionError> {
    let root = match arazzo_spec::parse_yaml_value(&document.data) {
        Ok(root) => root,
        Err(err) if err.is_budget_exceeded() => return Err(err),
        Err(_) => return Ok(None),
    };
    Ok(root
        .get("$self")
        .and_then(serde_yaml_ng::Value::as_str)
        .and_then(|declared| Url::parse(declared).ok())
        .map(|uri| identity_of(&uri)))
}

/// The URI a document is referenced by, which is the resolved URI without its
/// fragment: §5.6.2 resolves a fragment inside the referenced document, so the
/// fragment never selects which document is meant.
fn identity_of(uri: &Url) -> String {
    let mut identity = uri.clone();
    identity.set_fragment(None);
    identity.into()
}

/// The `file://` URI of a local path, absolute-ized without touching the
/// filesystem so a path that does not exist still has an identity.
fn file_uri(path: &Path) -> Option<String> {
    let absolute = absolute_path(path).ok()?;
    Url::from_file_path(absolute).ok().map(String::from)
}

/// The `file://` URI of a directory, which is the retrieval URI an Arazzo
/// document read from that directory resolves against. The trailing slash
/// `from_directory_path` adds is what makes RFC 3986 §5.2 resolution treat the
/// directory as the reference point rather than stripping its last segment.
fn directory_uri(dir: &Path) -> Result<Url, RuntimeError> {
    let absolute = absolute_path(dir).map_err(|err| {
        RuntimeError::new(
            RuntimeErrorKind::SourceDescriptionLoad,
            format!(
                "resolving the Arazzo document's directory \"{}\": {err}",
                dir.display()
            ),
        )
    })?;
    Url::from_directory_path(&absolute).map_err(|()| {
        RuntimeError::new(
            RuntimeErrorKind::SourceDescriptionLoad,
            format!(
                "the Arazzo document's directory \"{}\" is not a usable base URI",
                absolute.display()
            ),
        )
    })
}

/// An absolute path in normal form, computed lexically — no filesystem access,
/// so a path that does not exist still has a URI. An empty path means "where
/// the process is", which is what an Arazzo document named without any
/// directory is retrieved relative to.
fn absolute_path(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = if path.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        std::path::absolute(path)?
    };
    Ok(remove_dot_segments(&absolute))
}

/// Drops `.` and `..` segments, which RFC 3986 §5.2.4 requires of a resolved
/// URI and §6.2.2.3 requires before two URIs are compared. Without it a
/// document reached through `../` would carry a different identity than the
/// same document named directly, and no reference to it would ever match.
///
/// This is a URI operation, not a filesystem one, and the two disagree in one
/// place: for `/a/link/../b` where `link` is a symlink, the kernel would
/// answer relative to the link's target and this answers `/a/b`. Resolving
/// symlinks instead would be the wrong trade — it needs the path to exist,
/// which a reference being resolved need not, and §5.6.1 asks for RFC 3986
/// resolution, not for whatever the filesystem would have done.
fn remove_dot_segments(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                // At the root there is nothing above to ascend to, which is
                // the same floor RFC 3986 §5.2.4 puts on the output buffer.
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}
