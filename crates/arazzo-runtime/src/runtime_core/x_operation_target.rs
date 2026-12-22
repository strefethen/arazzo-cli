use arazzo_spec::{authored_x_operation_url, classify_x_operation, has_http_scheme};
use serde_yaml_ng::Value as Yaml;

use super::operation_target::ResolvedOperation;
use super::request_admission::RequestAdmission;
use super::*;

pub(super) const URL_LOCATION: &str = "x-operation.url";

pub(super) struct RequestTemplate {
    pub(super) to_send: String,
    pub(super) to_show: String,
    pub(super) warnings: Vec<String>,
    judged: Option<AuthoredUrl>,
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
) -> Result<RequestTemplate, RuntimeError> {
    if !matches!(&step.target, Some(StepTarget::XOperation(_))) {
        return Ok(RequestTemplate {
            to_send: path.to_owned(),
            to_show: path.to_owned(),
            warnings: Vec::new(),
            judged: None,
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
    })
}

fn without_fragment(mut url: String) -> String {
    if let Some(start) = url.find('#') {
        url.truncate(start);
    }
    url
}

impl RequestTemplate {
    pub(super) fn admit(&self, url: &str) -> Result<(), RuntimeError> {
        let Some(authored) = &self.judged else {
            return Ok(());
        };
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
