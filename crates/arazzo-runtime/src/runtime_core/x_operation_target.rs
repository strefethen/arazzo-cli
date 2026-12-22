use arazzo_expr::{
    classify_value_string, ParsedRuntimeExpression, RuntimeExpressionNamespace, ValueStringSyntax,
};
use arazzo_spec::{authored_x_operation_url, classify_x_operation, has_http_scheme};
use serde_yaml_ng::Value as Yaml;

use super::engine_http::PreparedRequest;
use super::operation_target::ResolvedOperation;
use super::request_admission::RequestAdmission;
use super::*;

pub(super) const URL_LOCATION: &str = "x-operation.url";

pub(super) struct RequestTemplate {
    pub(super) to_send: String,
    pub(super) to_show: String,
    pub(super) warnings: Vec<String>,
    judged: Option<AuthoredUrl>,
    default_headers: DefaultHeaderReach,
}

enum DefaultHeaderReach {
    EveryOrigin,
    NamedOrigin(Option<url_crate::Origin>),
}

struct AuthoredUrl {
    step_id: String,
    url: String,
}

impl AuthoredUrl {
    fn new(step_id: &str, url: &str) -> Self {
        Self {
            step_id: step_id.to_owned(),
            url: url.to_owned(),
        }
    }

    fn refusal(&self, failure: impl std::fmt::Display) -> RuntimeError {
        refusal(
            &self.step_id,
            format!(
                "{URL_LOCATION} \"{}\": {failure}",
                redaction::redacted_url(&self.url)
            ),
        )
    }
}

fn refusal(step_id: &str, failure: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new(
        RuntimeErrorKind::InvalidXOperation,
        format!("step \"{step_id}\": {failure}; request not sent"),
    )
}

pub(super) fn operation(step_id: &str, value: &Yaml) -> Result<ResolvedOperation, RuntimeError> {
    let target =
        classify_x_operation(value).map_err(|defect| match authored_x_operation_url(value) {
            Some(url) => AuthoredUrl::new(step_id, url).refusal(defect),
            None => refusal(step_id, defect),
        })?;
    Ok(ResolvedOperation {
        method: target.method,
        path: target.url.to_owned(),
        base: String::new(),
    })
}

pub(super) fn request_template(
    step: &Step,
    path: &str,
    vars: &VarStore,
    eval: &ExpressionEvaluator,
    admission: &RequestAdmission<'_>,
    depth: usize,
) -> Result<RequestTemplate, RuntimeError> {
    if !matches!(&step.target, Some(StepTarget::XOperation(_))) {
        return Ok(RequestTemplate {
            to_send: path.to_owned(),
            to_show: path.to_owned(),
            warnings: Vec::new(),
            judged: None,
            default_headers: DefaultHeaderReach::EveryOrigin,
        });
    }

    let authored = AuthoredUrl::new(&step.step_id, path);
    let source = ValueSource::from(Yaml::String(path.to_owned()));
    let resolution = admission.resolve(&source, eval, URL_LOCATION)?;
    let projection = admission.project(&resolution, URL_LOCATION)?;
    let awaits_skipped_response = !vars
        .value_provenance(&resolution, &ProvenancedValues::default(), None)
        .skipped
        .is_empty();
    if !awaits_skipped_response && !resolution.value.is_string() {
        return Err(authored.refusal(format_args!(
            "resolved to {}, not a string",
            json_type_name(&resolution.value)
        )));
    }

    let to_send = without_fragment(value_to_string(&resolution.value));
    let to_show = if projection == resolution.value {
        to_send.clone()
    } else {
        url_crate::form_urlencoded::byte_serialize(value_to_string(&projection).as_bytes())
            .collect()
    };
    Ok(RequestTemplate {
        to_send,
        to_show,
        warnings: resolution
            .warnings
            .into_iter()
            .map(|warning| format!("{URL_LOCATION}: {warning}"))
            .collect(),
        judged: (!awaits_skipped_response).then_some(authored),
        default_headers: DefaultHeaderReach::NamedOrigin(named_origin(path, eval, depth)),
    })
}

fn named_origin(
    authored: &str,
    eval: &ExpressionEvaluator,
    depth: usize,
) -> Option<url_crate::Origin> {
    let prefix = named_prefix(authored, eval, depth)?;
    let before_path_parameter = prefix.split('{').next()?;
    let url = url_crate::Url::parse(before_path_parameter).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then(|| url.origin())
}

fn named_prefix(authored: &str, eval: &ExpressionEvaluator, depth: usize) -> Option<String> {
    match classify_value_string(authored).ok()? {
        ValueStringSyntax::Literal(text) => Some(text.to_owned()),
        ValueStringSyntax::Expression(expression) => caller_input(&expression, eval, depth),
        ValueStringSyntax::Template(embedded) => {
            let mut prefix = String::new();
            let mut position = 0;
            for expression in embedded {
                let range = expression.full_range();
                prefix.push_str(&authored[position..range.start]);
                let Some(input) = caller_input(expression.expression(), eval, depth) else {
                    return Some(prefix);
                };
                prefix.push_str(&input);
                position = range.end;
            }
            prefix.push_str(&authored[position..]);
            Some(prefix)
        }
    }
}

fn caller_input(
    expression: &ParsedRuntimeExpression<'_>,
    eval: &ExpressionEvaluator,
    depth: usize,
) -> Option<String> {
    if depth > 0 || expression.namespace() != RuntimeExpressionNamespace::Inputs {
        return None;
    }
    match eval.evaluate_resolved(expression.raw()) {
        Ok(Some(Value::String(input))) => Some(input),
        _ => None,
    }
}

pub(super) async fn warn_withheld_default_headers(
    client: &HttpClient,
    exec_ctx: &ExecutionContext,
    step_id: &str,
    prep: &PreparedRequest,
) {
    if !prep.withhold_default_headers || !client.is_live() {
        return;
    }
    let names: Vec<String> = client
        .withheld_default_header_names()
        .filter(|name| {
            !prep
                .headers
                .keys()
                .any(|declared| declared.eq_ignore_ascii_case(name))
        })
        .map(|name| format!("{name:?}"))
        .collect();
    if names.is_empty() {
        return;
    }
    let Ok(url) = url_crate::Url::parse(&prep.url_result.url) else {
        return;
    };
    let Some(host) = url.host_str() else {
        return;
    };
    if !client.note_withheld_warned(host) {
        return;
    }
    let warning = TransportWarning {
        kind: TransportWarningKind::DefaultHeadersWithheld,
        hosts: vec![host.to_string()],
        message: format!(
            "default headers ({}) not sent to \"{host}\": step \"{step_id}\" does not name that \
             host in literal url text or an input of the top-level workflow; declare an in: \
             header parameter on the step to send one",
            names.join(", ")
        ),
    };
    if client.transport_warnings_enabled() {
        eprintln!("warning: {}", warning.message);
    }
    let _ = exec_ctx
        .event_tx
        .send(EngineEvent::TransportWarning(warning))
        .await;
}

fn without_fragment(mut url: String) -> String {
    if let Some(start) = url.find('#') {
        url.truncate(start);
    }
    url
}

impl RequestTemplate {
    pub(super) fn admit(&self, url: &str) -> Result<bool, RuntimeError> {
        if let Some(authored) = &self.judged {
            Self::refuse_unrequestable(authored, url)?;
        }
        Ok(self.withholds_default_headers(url))
    }

    fn withholds_default_headers(&self, url: &str) -> bool {
        match &self.default_headers {
            DefaultHeaderReach::EveryOrigin => false,
            DefaultHeaderReach::NamedOrigin(None) => true,
            DefaultHeaderReach::NamedOrigin(Some(named)) => {
                !url_crate::Url::parse(url).is_ok_and(|built| built.origin() == *named)
            }
        }
    }

    fn refuse_unrequestable(authored: &AuthoredUrl, url: &str) -> Result<(), RuntimeError> {
        if !has_http_scheme(url) {
            return Err(
                authored.refusal("did not resolve to a URL that begins with http:// or https://")
            );
        }
        if !url_crate::Url::parse(url).is_ok_and(|parsed| parsed.has_host()) {
            return Err(authored.refusal("did not resolve to a valid URL with a host"));
        }
        Ok(())
    }
}
