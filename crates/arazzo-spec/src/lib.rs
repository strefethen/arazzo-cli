#![forbid(unsafe_code)]

//! Core Arazzo specification types for the Rust implementation.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod effective_step;
pub mod media_type;
mod operation_id;
mod operation_path;
mod selector_admission;
mod source_reference;
mod step_expression;
mod workflow_dependency;
mod x_operation;
mod yaml_admission;

pub use effective_step::{
    effective_step_parameters, EffectiveParameterOrigin, EffectiveParameterRef,
};
pub use operation_id::{
    classify_operation_id, MalformedOperationId, OperationIdTarget, SUPPORTED_OPERATION_ID_FORMS,
};
pub use operation_path::{
    classify_operation_path, presented_method_and_target, MalformedOperationPath,
    OperationPathTarget, SUPPORTED_OPERATION_PATH_FORMS,
};
pub use step_expression::{
    step_expression_sites, StepExpressionDeclaration, StepExpressionSite, StepExpressionSiteMode,
    StepValuePathSegment,
};
pub use workflow_dependency::{classify_workflow_dependency, WorkflowDependency};
pub use x_operation::{
    authored_x_operation_url, classify_x_operation, has_http_scheme, MalformedXOperation,
    XOperation, X_OPERATION_EXTENSION,
};
pub use yaml_admission::{
    parse_yaml_typed, parse_yaml_value, yaml_byte_budget, yaml_node_budget, YamlAdmissionError,
};

/// Every field left over once an Arazzo object's known fields are matched,
/// keyed by wire name. This is a superset of the `x-*` prefixed
/// Specification Extension fields the name suggests: it also carries any
/// other unrecognized field (a typo such as `sucessCriteria`, or a field this
/// crate has not modeled) so `arazzo-validate` can warn on it instead of
/// silently discarding it. Serialization filters back down to `x-*` entries
/// only — see [`serialize_vendor_extensions`] — so a retained non-`x-` key
/// never reaches emitted output. Use [`unrecognized_fields`] to read the
/// non-`x-` subset. `SchemaObject` and `PropertyDef` also capture into this
/// type, but their leftover keys are legitimate JSON Schema keywords (e.g.
/// `items`, `enum`), not typos — callers must not treat their captured
/// fields as unrecognized.
pub type VendorExtensions = BTreeMap<String, serde_yaml_ng::Value>;

fn is_vendor_extension_key(key: &str) -> bool {
    key.starts_with("x-")
}

fn vendor_extensions_is_empty(extensions: &VendorExtensions) -> bool {
    extensions.keys().all(|key| !is_vendor_extension_key(key))
}

/// Returns the subset of a captured [`VendorExtensions`] map that is *not* a
/// `x-*` Specification Extension — i.e. every field a validator should treat
/// as unrecognized rather than as an accepted vendor extension.
///
/// Not meaningful for `SchemaObject` or `PropertyDef`: their captured
/// leftovers are JSON Schema keywords this crate does not model as typed
/// fields, not unrecognized ones.
pub fn unrecognized_fields(
    extensions: &VendorExtensions,
) -> impl Iterator<Item = (&str, &serde_yaml_ng::Value)> {
    extensions
        .iter()
        .filter(|(key, _)| !is_vendor_extension_key(key))
        .map(|(key, value)| (key.as_str(), value))
}

fn serialize_vendor_extensions<S>(
    extensions: &VendorExtensions,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    extensions
        .iter()
        .filter(|(key, _)| is_vendor_extension_key(key))
        .collect::<BTreeMap<_, _>>()
        .serialize(serializer)
}

/// Captures every field left over after an object's known fields are
/// matched — both `x-*` Specification Extensions (kept on output, see
/// [`serialize_vendor_extensions`]) and any other unrecognized field (not
/// serialized back out, but visible to `arazzo-validate` via
/// [`unrecognized_fields`] so it can warn on a likely typo).
fn deserialize_vendor_extensions<'de, D>(deserializer: D) -> Result<VendorExtensions, D::Error>
where
    D: Deserializer<'de>,
{
    BTreeMap::<String, serde_yaml_ng::Value>::deserialize(deserializer)
}

/// Root Arazzo specification document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArazzoSpec {
    #[serde(default)]
    pub arazzo: String,
    #[serde(rename = "$self", default, skip_serializing_if = "Option::is_none")]
    pub self_uri: Option<String>,
    #[serde(default)]
    pub info: Info,
    #[serde(default)]
    pub source_descriptions: Vec<SourceDescription>,
    #[serde(default)]
    pub workflows: Vec<Workflow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Components>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Reusable component collections referenced via `$components.*`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Components {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, SchemaObject>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, Parameter>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub success_actions: BTreeMap<String, OnAction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failure_actions: BTreeMap<String, OnAction>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Metadata about the specification.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Source description type discriminator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
    #[default]
    OpenApi,
    Arazzo,
    AsyncApi,
}

impl SourceType {
    /// Returns the exact lowercase discriminator used by Arazzo documents.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenApi => "openapi",
            Self::Arazzo => "arazzo",
            Self::AsyncApi => "asyncapi",
        }
    }
}

impl std::fmt::Display for SourceType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

fn deserialize_declared_source_type<'de, D>(deserializer: D) -> Result<Option<SourceType>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    SourceType::deserialize(deserializer).map(Some)
}

/// API source descriptor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceDescription {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_declared_source_type",
        skip_serializing_if = "Option::is_none"
    )]
    pub type_: Option<SourceType>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// A single workflow in the document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    #[serde(default)]
    pub workflow_id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<SchemaObject>,
    /// Workflow Object Fixed Fields, `dependsOn`: *"A list of workflows that
    /// MUST be completed before this workflow can be processed."*
    #[serde(rename = "dependsOn", default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, OutputValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub success_actions: Vec<OnAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failure_actions: Vec<OnAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// JSON Schema type discriminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonSchemaType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
}

impl std::fmt::Display for JsonSchemaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::String => write!(f, "string"),
            Self::Integer => write!(f, "integer"),
            Self::Number => write!(f, "number"),
            Self::Boolean => write!(f, "boolean"),
            Self::Array => write!(f, "array"),
            Self::Object => write!(f, "object"),
        }
    }
}

/// Schema-like object used for workflow inputs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObject {
    #[serde(rename = "$ref", default, skip_serializing_if = "String::is_empty")]
    pub ref_: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<JsonSchemaType>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, PropertyDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required: Vec<String>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Schema property definition.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PropertyDef {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<JsonSchemaType>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_yaml_ng::Value>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

impl PropertyDef {
    /// Whether the author declared this property with the JSON Schema
    /// `writeOnly: true` annotation. The keyword is not a typed field, so it
    /// is read from the captured leftovers in [`PropertyDef::extensions`].
    /// Any value other than the boolean `true` (absent, `false`, a string)
    /// reads as `false`.
    pub fn is_write_only(&self) -> bool {
        matches!(
            self.extensions.get("writeOnly"),
            Some(serde_yaml_ng::Value::Bool(true))
        )
    }

    pub fn content_encoding(&self) -> Option<Result<&str, &serde_yaml_ng::Value>> {
        self.string_keyword("contentEncoding")
    }

    pub fn content_media_type(&self) -> Option<Result<&str, &serde_yaml_ng::Value>> {
        self.string_keyword("contentMediaType")
    }

    pub fn reference_or_applicator_keyword(&self) -> Option<&'static str> {
        self.first_present(&REFERENCE_AND_APPLICATOR_KEYWORDS)
    }

    pub fn enumeration_keyword(&self) -> Option<&'static str> {
        self.first_present(&["enum", "const"])
    }

    fn string_keyword(&self, keyword: &str) -> Option<Result<&str, &serde_yaml_ng::Value>> {
        self.extensions.get(keyword).map(|value| match value {
            serde_yaml_ng::Value::String(text) => Ok(text.as_str()),
            other => Err(other),
        })
    }

    fn first_present(&self, keywords: &[&'static str]) -> Option<&'static str> {
        keywords
            .iter()
            .copied()
            .find(|keyword| self.extensions.contains_key(*keyword))
    }
}

const REFERENCE_AND_APPLICATOR_KEYWORDS: [&str; 17] = [
    "$ref",
    "$dynamicRef",
    "allOf",
    "anyOf",
    "oneOf",
    "not",
    "if",
    "then",
    "else",
    "dependentSchemas",
    "prefixItems",
    "items",
    "contains",
    "properties",
    "patternProperties",
    "additionalProperties",
    "propertyNames",
];

/// Step target discriminator — exactly one target field is permitted.
#[derive(Debug, Clone, PartialEq)]
pub enum StepTarget {
    OperationId(String),
    OperationPath(String),
    ChannelPath(String),
    WorkflowId(String),
    XOperation(serde_yaml_ng::Value),
}

/// Message-flow intent for an AsyncAPI step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepAction {
    Send,
    Receive,
}

impl StepAction {
    /// Returns the exact lowercase discriminator used by Arazzo documents.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Receive => "receive",
        }
    }
}

impl std::fmt::Display for StepAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Workflow step definition.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Step {
    pub step_id: String,
    pub description: String,
    pub target: Option<StepTarget>,
    pub action: Option<StepAction>,
    pub timeout: Option<u64>,
    pub correlation_id: Option<String>,
    pub depends_on: Vec<String>,
    pub parameters: Vec<Parameter>,
    pub request_body: Option<RequestBody>,
    pub success_criteria: Vec<SuccessCriterion>,
    pub on_success: Vec<OnAction>,
    pub on_failure: Vec<OnAction>,
    pub outputs: BTreeMap<String, OutputValue>,
    pub declares_empty_outputs: bool,
    pub extensions: VendorExtensions,
}

impl Step {
    pub fn declares_outputs(&self) -> bool {
        self.declares_empty_outputs || !self.outputs.is_empty()
    }
}

/// Serde helper that mirrors the flat YAML/JSON shape of a Step.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StepSerde {
    #[serde(default)]
    step_id: String,
    #[serde(default)]
    description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    operation_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    operation_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    channel_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    action: Option<StepAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parameters: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_body: Option<RequestBody>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    success_criteria: Vec<SuccessCriterion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    on_success: Vec<OnAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    on_failure: Vec<OnAction>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_declared_outputs"
    )]
    outputs: Option<BTreeMap<String, OutputValue>>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    extensions: VendorExtensions,
}

fn deserialize_declared_outputs<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<String, OutputValue>>, D::Error> {
    BTreeMap::deserialize(deserializer).map(Some)
}

impl Serialize for Step {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut extensions = self.extensions.clone();
        let (operation_id, operation_path, channel_path, workflow_id) = match &self.target {
            Some(StepTarget::OperationId(v)) => {
                (v.clone(), String::new(), String::new(), String::new())
            }
            Some(StepTarget::OperationPath(v)) => {
                (String::new(), v.clone(), String::new(), String::new())
            }
            Some(StepTarget::ChannelPath(v)) => {
                (String::new(), String::new(), v.clone(), String::new())
            }
            Some(StepTarget::WorkflowId(v)) => {
                (String::new(), String::new(), String::new(), v.clone())
            }
            Some(StepTarget::XOperation(v)) => {
                extensions.insert(X_OPERATION_EXTENSION.to_owned(), v.clone());
                (String::new(), String::new(), String::new(), String::new())
            }
            None => (String::new(), String::new(), String::new(), String::new()),
        };
        StepSerde {
            step_id: self.step_id.clone(),
            description: self.description.clone(),
            operation_id,
            operation_path,
            channel_path,
            workflow_id,
            action: self.action,
            timeout: self.timeout,
            correlation_id: self.correlation_id.clone(),
            depends_on: self.depends_on.clone(),
            parameters: self.parameters.clone(),
            request_body: self.request_body.clone(),
            success_criteria: self.success_criteria.clone(),
            on_success: self.on_success.clone(),
            on_failure: self.on_failure.clone(),
            outputs: self.declares_outputs().then(|| self.outputs.clone()),
            extensions,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Step {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut raw = StepSerde::deserialize(deserializer)?;
        let x_operation = raw.extensions.remove(X_OPERATION_EXTENSION);
        let has_operation_id = !raw.operation_id.is_empty();
        let has_operation_path = !raw.operation_path.is_empty();
        let has_channel_path = !raw.channel_path.is_empty();
        let has_workflow_id = !raw.workflow_id.is_empty();
        let target_count = usize::from(has_operation_id)
            + usize::from(has_operation_path)
            + usize::from(has_channel_path)
            + usize::from(has_workflow_id);

        if x_operation.is_some() && target_count > 0 {
            return Err(serde::de::Error::custom(
                "step must not combine x-operation with operationId, operationPath, channelPath, or workflowId",
            ));
        }
        if target_count > 1 {
            return Err(serde::de::Error::custom(
                "step must specify exactly one of operationId, operationPath, channelPath, or workflowId",
            ));
        }

        let target = if has_workflow_id {
            Some(StepTarget::WorkflowId(raw.workflow_id))
        } else if has_channel_path {
            Some(StepTarget::ChannelPath(raw.channel_path))
        } else if has_operation_path {
            Some(StepTarget::OperationPath(raw.operation_path))
        } else if has_operation_id {
            Some(StepTarget::OperationId(raw.operation_id))
        } else {
            x_operation.map(StepTarget::XOperation)
        };
        Ok(Step {
            step_id: raw.step_id,
            description: raw.description,
            target,
            action: raw.action,
            timeout: raw.timeout,
            correlation_id: raw.correlation_id,
            depends_on: raw.depends_on,
            parameters: raw.parameters,
            request_body: raw.request_body,
            success_criteria: raw.success_criteria,
            on_success: raw.on_success,
            on_failure: raw.on_failure,
            declares_empty_outputs: raw.outputs.as_ref().is_some_and(BTreeMap::is_empty),
            outputs: raw.outputs.unwrap_or_default(),
            extensions: raw.extensions,
        })
    }
}

/// Parameter location discriminator.
///
/// `Querystring` is an Arazzo 1.1.0 addition: the parameter carries the entire
/// query component as a single already-encoded value, and per the Parameter
/// Object it cannot coexist with `query` parameters in the same operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamLocation {
    Path,
    Query,
    Querystring,
    Header,
    Cookie,
}

/// Operation parameter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub in_: Option<ParamLocation>,
    #[serde(default)]
    pub value: ValueSource,
    #[serde(default)]
    pub reference: String,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

impl Parameter {
    /// Returns the value as a string suitable for expression evaluation.
    pub fn value_as_str(&self) -> String {
        match &self.value {
            ValueSource::Literal(serde_yaml_ng::Value::String(s)) => s.clone(),
            ValueSource::Literal(serde_yaml_ng::Value::Number(n)) => {
                if let Some(u) = n.as_u64() {
                    u.to_string()
                } else if let Some(i) = n.as_i64() {
                    i.to_string()
                } else if let Some(f) = n.as_f64() {
                    f.to_string()
                } else {
                    String::new()
                }
            }
            ValueSource::Literal(serde_yaml_ng::Value::Bool(b)) => b.to_string(),
            ValueSource::Literal(serde_yaml_ng::Value::Null) => String::new(),
            ValueSource::Literal(other) => {
                // Convert YAML mappings/sequences to JSON strings so that
                // downstream expression evaluation (which operates on JSON)
                // receives a valid representation.
                let json_val: serde_json::Value =
                    serde_json::to_value(other).unwrap_or(serde_json::Value::Null);
                serde_json::to_string(&json_val).unwrap_or_default()
            }
            ValueSource::Selector(selector) => serde_json::to_string(selector).unwrap_or_default(),
        }
    }

    /// Returns true if the value is empty (null or empty string).
    pub fn is_value_empty(&self) -> bool {
        match &self.value {
            ValueSource::Literal(serde_yaml_ng::Value::Null) => true,
            ValueSource::Literal(serde_yaml_ng::Value::String(s)) => s.is_empty(),
            _ => false,
        }
    }
}

/// Request body metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBody {
    #[serde(default)]
    pub content_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<ValueSource>,
    #[serde(default)]
    pub reference: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replacements: Vec<Replacement>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// A single payload replacement targeting a JSON Pointer (RFC 6901), JSONPath,
/// or XPath location inside the request body. Payload Replacement Object per
/// Arazzo 1.1.0 §5.8.15.1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replacement {
    /// JSON Pointer, JSONPath, or XPath expression resolved against the
    /// request body. Required. Interpreted per `target_selector_type`; when
    /// that field is omitted, §5.8.15.1 keys the interpretation on the
    /// declared media type (JSON → JSON Pointer, XML-based → XPath).
    #[serde(default)]
    pub target: String,

    /// Selector expression type for `target`: plain `jsonpath` / `xpath` /
    /// `jsonpointer`, or the Expression Type Object form carrying a version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_selector_type: Option<SelectorType>,

    /// Value to inject. May be a literal scalar, mapping, sequence, or an
    /// Arazzo runtime expression string resolved at send time.
    #[serde(default)]
    pub value: ValueSource,

    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Step success criterion.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuccessCriterion {
    #[serde(default)]
    pub condition: String,
    #[serde(default)]
    pub context: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<CriterionType>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Selector or criterion expression type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SelectorType {
    Name(String),
    ExpressionType(ExpressionType),
}

/// Object form of a selector or criterion expression type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionType {
    #[serde(rename = "type", default)]
    pub type_: String,
    #[serde(default)]
    pub version: String,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Arazzo Selector Object.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectorObject {
    pub context: String,
    pub selector: String,
    #[serde(rename = "type")]
    pub type_: SelectorType,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

/// Step or workflow output expression.
///
/// Arazzo 1.1 permits either the existing runtime-expression string form or a
/// structured [`SelectorObject`]. Object values are intentionally strict here:
/// a malformed selector is a parse error instead of becoming a silent literal.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum OutputValue {
    RuntimeExpression(String),
    Selector(SelectorObject),
}

impl<'de> Deserialize<'de> for OutputValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_yaml_ng::Value::deserialize(deserializer)?;
        match value {
            serde_yaml_ng::Value::String(expression) => Ok(Self::RuntimeExpression(expression)),
            serde_yaml_ng::Value::Mapping(_) => serde_yaml_ng::from_value::<SelectorObject>(value)
                .map(Self::Selector)
                .map_err(serde::de::Error::custom),
            other => Err(serde::de::Error::custom(format!(
                "output must be a runtime-expression string or Selector Object, got {other:?}"
            ))),
        }
    }
}

impl From<String> for OutputValue {
    fn from(value: String) -> Self {
        Self::RuntimeExpression(value)
    }
}

impl From<&str> for OutputValue {
    fn from(value: &str) -> Self {
        Self::from(value.to_string())
    }
}

impl OutputValue {
    /// Returns the runtime-expression string when this is the legacy form.
    pub fn as_runtime_expression(&self) -> Option<&str> {
        match self {
            Self::RuntimeExpression(expression) => Some(expression),
            Self::Selector(_) => None,
        }
    }

    /// Returns the structured selector when this is the object form.
    pub const fn as_selector(&self) -> Option<&SelectorObject> {
        match self {
            Self::Selector(selector) => Some(selector),
            Self::RuntimeExpression(_) => None,
        }
    }
}

/// Literal/runtime-expression value or a structured Selector Object.
///
/// The selector variant is attempted first. A mapping that does not contain
/// all required Selector Object fields with compatible shapes remains a
/// literal mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ValueSource {
    Selector(SelectorObject),
    Literal(serde_yaml_ng::Value),
}

impl Default for ValueSource {
    fn default() -> Self {
        Self::Literal(serde_yaml_ng::Value::Null)
    }
}

impl From<serde_yaml_ng::Value> for ValueSource {
    fn from(value: serde_yaml_ng::Value) -> Self {
        if selector_admission::borrowed_selector_context(&value).is_none() {
            return Self::Literal(value);
        }
        match serde_yaml_ng::from_value::<Self>(value.clone()) {
            Ok(Self::Selector(selector)) => Self::Selector(selector),
            _ => Self::Literal(value),
        }
    }
}

impl From<String> for ValueSource {
    fn from(value: String) -> Self {
        Self::Literal(serde_yaml_ng::Value::String(value))
    }
}

impl From<&str> for ValueSource {
    fn from(value: &str) -> Self {
        Self::from(value.to_string())
    }
}

impl ValueSource {
    /// Returns the literal YAML value, when this is not a Selector Object.
    pub const fn as_literal(&self) -> Option<&serde_yaml_ng::Value> {
        match self {
            Self::Literal(value) => Some(value),
            Self::Selector(_) => None,
        }
    }

    /// Returns the structured selector, when present.
    pub const fn as_selector(&self) -> Option<&SelectorObject> {
        match self {
            Self::Selector(selector) => Some(selector),
            Self::Literal(_) => None,
        }
    }
}

impl SelectorType {
    /// Returns the normalized selector/criterion type name.
    pub fn resolved_name(&self) -> String {
        match self {
            Self::Name(name) => name.trim().to_lowercase(),
            Self::ExpressionType(expression_type) => expression_type.type_.trim().to_lowercase(),
        }
    }

    /// Returns the declared version from the object form, when non-empty.
    pub fn declared_version(&self) -> Option<&str> {
        match self {
            Self::ExpressionType(expression_type) if !expression_type.version.is_empty() => {
                Some(expression_type.version.as_str())
            }
            _ => None,
        }
    }
}

/// Backward-compatible name for criterion type declarations.
pub type CriterionType = SelectorType;

/// Backward-compatible name for the former criterion-specific object type.
pub type CriterionExpressionType = ExpressionType;

impl SuccessCriterion {
    /// Returns the effective criterion type name (`simple` when omitted).
    pub fn resolved_type_name(&self) -> String {
        match &self.type_ {
            None => "simple".to_string(),
            Some(type_) => type_.resolved_name(),
        }
    }

    /// Returns the declared criterion type version when object form is used.
    pub fn declared_type_version(&self) -> Option<&str> {
        self.type_.as_ref().and_then(SelectorType::declared_version)
    }

    /// Returns whether `type` was explicitly declared in the specification.
    pub fn has_declared_type(&self) -> bool {
        self.type_.is_some()
    }
}

/// Action type discriminator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionType {
    #[default]
    End,
    Goto,
    Retry,
}

impl std::fmt::Display for ActionType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::End => write!(f, "end"),
            Self::Goto => write!(f, "goto"),
            Self::Retry => write!(f, "retry"),
        }
    }
}

/// Action for `onSuccess` / `onFailure`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnAction {
    /// Runtime expression identifying a reusable action component.
    #[serde(
        default,
        deserialize_with = "deserialize_action_reference",
        skip_serializing_if = "String::is_empty"
    )]
    pub reference: String,
    /// Optional reusable-object value. It has meaning only for parameter
    /// references, but is retained here so action references round-trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_yaml_ng::Value>,
    #[serde(default, deserialize_with = "deserialize_action_name")]
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_: Option<ActionType>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub step_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retry_after: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<SuccessCriterion>,
    /// Parameters passed to the workflow referenced by `workflowId`
    /// (Arazzo 1.1.0). Per the Success/Failure Action Objects they map to
    /// callee workflow inputs, must not declare `in`, and must not contain
    /// duplicate names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    #[serde(
        flatten,
        default,
        skip_serializing_if = "vendor_extensions_is_empty",
        serialize_with = "serialize_vendor_extensions",
        deserialize_with = "deserialize_vendor_extensions"
    )]
    pub extensions: VendorExtensions,
}

fn deserialize_action_reference<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    match serde_yaml_ng::Value::deserialize(deserializer)? {
        serde_yaml_ng::Value::String(reference) => Ok(reference),
        _ => Ok(String::new()),
    }
}

/// Retain a null action name as the typed default so the validation boundary
/// can report the required-field violation at its precise document path.
/// Other non-string shapes remain serde-owned parse errors.
fn deserialize_action_name<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    match serde_yaml_ng::Value::deserialize(deserializer)? {
        serde_yaml_ng::Value::String(name) => Ok(name),
        serde_yaml_ng::Value::Null => Ok(String::new()),
        _ => Err(serde::de::Error::custom("action name must be a string")),
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

impl OnAction {
    /// Returns the effective action type (`End` when omitted).
    pub fn action_type(&self) -> ActionType {
        self.type_.unwrap_or_default()
    }

    /// Returns true when the document declared an explicit `type` key.
    pub fn has_declared_type(&self) -> bool {
        self.type_.is_some()
    }
}

/// Parses raw YAML bytes into an unvalidated specification model.
pub fn parse_unvalidated_bytes(data: &[u8]) -> Result<ArazzoSpec, serde_yaml_ng::Error> {
    parse_unvalidated_document(data).map(|(_, spec)| spec)
}

pub fn parse_unvalidated_document(
    data: &[u8],
) -> Result<(serde_yaml_ng::Value, ArazzoSpec), serde_yaml_ng::Error> {
    let raw = parse_yaml_value(data)?;
    let spec = parse_yaml_typed::<ArazzoSpec>(data)?;
    Ok((raw, spec))
}

#[cfg(test)]
mod tests {
    use super::{
        unrecognized_fields, ActionType, ExpressionType, OnAction, ParamLocation, Parameter,
        PropertyDef, Replacement, RequestBody, SelectorType, VendorExtensions,
    };

    fn serialize<T: serde::Serialize>(value: &T) -> String {
        match serde_yaml_ng::to_string(value) {
            Ok(serialized) => serialized,
            Err(err) => panic!("serializing YAML: {err}"),
        }
    }

    fn deserialize_request_body(input: &str) -> RequestBody {
        match serde_yaml_ng::from_str::<RequestBody>(input) {
            Ok(body) => body,
            Err(err) => panic!("deserializing request body YAML: {err}"),
        }
    }

    #[test]
    fn requestbody_replacements_roundtrip() {
        let body = RequestBody {
            content_type: "application/json".to_string(),
            replacements: vec![
                Replacement {
                    target: "/foo".to_string(),
                    value: serde_yaml_ng::Value::String("bar".to_string()).into(),
                    ..Replacement::default()
                },
                Replacement {
                    target: "/count".to_string(),
                    value: serde_yaml_ng::Value::Number(2.into()).into(),
                    ..Replacement::default()
                },
            ],
            ..RequestBody::default()
        };

        let serialized = serialize(&body);
        let reparsed = deserialize_request_body(&serialized);

        assert_eq!(reparsed, body);
    }

    #[test]
    fn on_action_reusable_fields_roundtrip_without_changing_inline_shape() {
        let inline = OnAction {
            name: "stop".to_string(),
            type_: Some(ActionType::End),
            ..OnAction::default()
        };
        let serialized = serialize(&inline);
        assert!(!serialized.contains("reference:"), "{serialized}");
        assert!(!serialized.contains("value:"), "{serialized}");

        let reusable: OnAction =
            serde_yaml_ng::from_str("reference: $components.successActions.stop\nvalue: 1\n")
                .unwrap_or_else(|err| panic!("deserializing reusable action: {err}"));
        let reparsed: OnAction = serde_yaml_ng::from_str(&serialize(&reusable))
            .unwrap_or_else(|err| panic!("reparsing reusable action: {err}"));
        assert_eq!(reparsed, reusable);

        let explicit_empty: OnAction = serde_yaml_ng::from_str("reference: ''\nvalue: null\n")
            .unwrap_or_else(|err| panic!("deserializing explicit empty fields: {err}"));
        assert!(explicit_empty.reference.is_empty());
        assert!(explicit_empty.value.is_none());
    }

    #[test]
    fn replacement_target_selector_type_name_form_roundtrips() {
        let body = deserialize_request_body(
            "contentType: application/json\nreplacements:\n  - target: $.a.b\n    targetSelectorType: jsonpath\n    value: 1\n",
        );
        assert_eq!(
            body.replacements[0].target_selector_type,
            Some(SelectorType::Name("jsonpath".to_string()))
        );

        let reparsed = deserialize_request_body(&serialize(&body));
        assert_eq!(reparsed, body);
    }

    #[test]
    fn replacement_target_selector_type_object_form_roundtrips() {
        // §5.8.15.2's Expression Type Object example shape.
        let body = deserialize_request_body(
            "contentType: application/xml\nreplacements:\n  - target: //x\n    targetSelectorType:\n      type: xpath\n      version: xpath-30\n    value: new\n",
        );
        assert_eq!(
            body.replacements[0].target_selector_type,
            Some(SelectorType::ExpressionType(ExpressionType {
                type_: "xpath".to_string(),
                version: "xpath-30".to_string(),
                ..ExpressionType::default()
            }))
        );

        let reparsed = deserialize_request_body(&serialize(&body));
        assert_eq!(reparsed, body);
    }

    #[test]
    fn replacement_omitted_target_selector_type_roundtrips_without_field() {
        let body = deserialize_request_body(
            "contentType: application/json\nreplacements:\n  - target: /a\n    value: 1\n",
        );
        assert_eq!(body.replacements[0].target_selector_type, None);

        let serialized = serialize(&body);
        assert!(!serialized.contains("targetSelectorType"), "{serialized}");
        assert_eq!(deserialize_request_body(&serialized), body);
    }

    #[test]
    fn replacement_vendor_extension_survives_roundtrip() {
        let body = deserialize_request_body(
            "contentType: application/json\nreplacements:\n  - target: /a\n    value: 1\n    x-note: keep\n",
        );
        assert_eq!(
            body.replacements[0].extensions.get("x-note"),
            Some(&serde_yaml_ng::Value::String("keep".to_string()))
        );

        let serialized = serialize(&body);
        assert!(serialized.contains("x-note"), "{serialized}");
        assert_eq!(deserialize_request_body(&serialized), body);
    }

    #[test]
    fn requestbody_default_has_empty_replacements() {
        assert!(RequestBody::default().replacements.is_empty());
    }

    /// `in: querystring` is an Arazzo 1.1.0 parameter location. Before it was
    /// modeled, this wire value was an unknown serde variant and took the whole
    /// document down with it.
    #[test]
    fn querystring_param_location_roundtrips() {
        let param = match serde_yaml_ng::from_str::<Parameter>(
            "name: filter\nin: querystring\nvalue: a=1&b=2\n",
        ) {
            Ok(param) => param,
            Err(err) => panic!("deserializing querystring parameter: {err}"),
        };

        assert_eq!(param.in_, Some(ParamLocation::Querystring));
        assert!(
            serialize(&param).contains("in: querystring"),
            "expected the wire form to round-trip as `querystring`, got:\n{}",
            serialize(&param)
        );
    }

    #[test]
    fn replacements_skip_serializing_when_empty() {
        let serialized = serialize(&RequestBody {
            replacements: Vec::new(),
            ..RequestBody::default()
        });

        assert!(!serialized.contains("replacements:"));
    }

    /// `unrecognized_fields` is what `arazzo-validate` walks to warn on a
    /// misspelled or unmodeled field (ac-85c4a): it must return exactly the
    /// non-`x-*` entries, in either order of insertion.
    #[test]
    fn unrecognized_fields_excludes_vendor_extensions() {
        let mut extensions = VendorExtensions::new();
        extensions.insert(
            "x-note".to_string(),
            serde_yaml_ng::Value::String("keep".to_string()),
        );
        extensions.insert(
            "typoField".to_string(),
            serde_yaml_ng::Value::String("warn".to_string()),
        );

        let unrecognized: Vec<&str> = unrecognized_fields(&extensions)
            .map(|(key, _)| key)
            .collect();
        assert_eq!(unrecognized, vec!["typoField"]);
    }

    /// `Replacement` had no capture before ac-bd441 — retained non-`x-*`
    /// fields must not leak into serialized output even though they are now
    /// captured (for `arazzo-validate` to warn on), matching the contract
    /// already held by every other captured type.
    #[test]
    fn replacement_captures_but_does_not_serialize_a_non_vendor_field() {
        let body = deserialize_request_body(
            "contentType: application/json\nreplacements:\n  - target: /a\n    value: 1\n    replacementTypo: warn\n",
        );
        assert!(unrecognized_fields(&body.replacements[0].extensions)
            .any(|(key, _)| key == "replacementTypo"));

        let serialized = serialize(&body);
        assert!(!serialized.contains("replacementTypo"), "{serialized}");
    }

    #[test]
    fn property_def_is_write_only_reads_only_a_boolean_true() {
        let cases = [
            ("type: string\nwriteOnly: true\n", true),
            ("type: string\nwriteOnly: false\n", false),
            ("type: string\n", false),
            ("type: string\nwriteOnly: \"true\"\n", false),
            ("type: string\nwriteOnly: [1]\n", false),
        ];
        for (yaml, expected) in cases {
            let prop: PropertyDef = match serde_yaml_ng::from_str(yaml) {
                Ok(prop) => prop,
                Err(err) => panic!("deserializing property YAML {yaml:?}: {err}"),
            };
            assert_eq!(prop.is_write_only(), expected, "{yaml:?}");
        }
    }

    fn property(yaml: &str) -> PropertyDef {
        serde_yaml_ng::from_str(yaml)
            .unwrap_or_else(|err| panic!("deserializing property YAML {yaml:?}: {err}"))
    }

    #[test]
    fn property_def_content_keywords_read_strings_and_surface_other_values() {
        let prop = property("contentEncoding: base64url\ncontentMediaType: image/png\n");
        assert_eq!(prop.content_encoding(), Some(Ok("base64url")));
        assert_eq!(prop.content_media_type(), Some(Ok("image/png")));
        let absent = property("type: string\nformat: binary\n");
        assert_eq!(absent.content_encoding(), None);
        assert_eq!(absent.content_media_type(), None);
        let odd = property("contentEncoding: 64\ncontentMediaType: [a]\n");
        assert!(matches!(odd.content_encoding(), Some(Err(_))));
        assert!(matches!(odd.content_media_type(), Some(Err(_))));
    }

    #[test]
    fn property_def_keyword_accessors_name_the_first_keyword_present() {
        for (yaml, expected) in [
            ("{}", None),
            ("format: binary", None),
            ("enum: [a]", None),
            ("$ref: '#/x'", Some("$ref")),
            ("$dynamicRef: '#x'", Some("$dynamicRef")),
            ("allOf: [{}]", Some("allOf")),
            ("oneOf: [{}]", Some("oneOf")),
            ("not: {}", Some("not")),
            ("if: {}", Some("if")),
            ("items: {}", Some("items")),
            ("properties: {}", Some("properties")),
            ("additionalProperties: false", Some("additionalProperties")),
        ] {
            assert_eq!(
                property(yaml).reference_or_applicator_keyword(),
                expected,
                "{yaml}"
            );
        }
        for (yaml, expected) in [
            ("{}", None),
            ("allOf: [{}]", None),
            ("enum: [a, b]", Some("enum")),
            ("const: a", Some("const")),
        ] {
            assert_eq!(property(yaml).enumeration_keyword(), expected, "{yaml}");
        }
    }
}
