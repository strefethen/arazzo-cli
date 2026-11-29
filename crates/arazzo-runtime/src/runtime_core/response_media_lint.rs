use std::collections::BTreeMap;
use std::path::Path;

use arazzo_expr::{
    classify_value_string, parse_runtime_expression, parse_simple_condition,
    ComponentReferenceSection, ParsedRuntimeExpression, RuntimeExpressionNamespace,
    ValueStringSyntax,
};
use arazzo_spec::media_type::{response_charset, MediaType, RESPONSE_CHARSET_EXTENSION};
use arazzo_spec::{ArazzoSpec, OnAction, OutputValue, Step, StepTarget, SuccessCriterion};
use serde_yaml_ng::Value as Yaml;

use super::document_set::DocumentSet;
use super::operation_target::{bind_openapi, index_operations, OperationLookup};
use super::{OperationIndex, OperationOrigin};

const MAX_REFERENCE_HOPS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseBodyMediaWarning {
    pub workflow_id: String,
    pub step_id: String,
    pub workflow_index: usize,
    pub step_index: usize,
    pub media_types: Vec<String>,
    pub message: String,
}

pub fn response_body_media_warnings(
    spec: &ArazzoSpec,
    source_base_dir: Option<&Path>,
) -> Vec<ResponseBodyMediaWarning> {
    let candidates: Vec<(usize, usize, &str, &Step)> = spec
        .workflows
        .iter()
        .enumerate()
        .flat_map(|(workflow_index, workflow)| {
            workflow
                .steps
                .iter()
                .enumerate()
                .map(move |(step_index, step)| {
                    (
                        workflow_index,
                        step_index,
                        workflow.workflow_id.as_str(),
                        step,
                    )
                })
        })
        .filter(|(_, _, _, step)| {
            response_charset(step).is_none() && step_reads_body_as_text(spec, step)
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let Ok(mut documents) = DocumentSet::new(spec, source_base_dir, Vec::new()) else {
        return Vec::new();
    };
    let mut ops = OperationIndex::default();
    let mut bound = BTreeMap::new();
    for sd in &spec.source_descriptions {
        let Ok(Some(document)) = bind_openapi(&mut documents, sd) else {
            continue;
        };
        let origin = OperationOrigin::Source {
            name: sd.name.clone(),
            path: document.label.clone(),
        };
        index_operations(&document.root, &origin, &mut ops);
        bound.insert(sd.name.clone(), document);
    }
    let lookup = OperationLookup {
        spec,
        ops: &ops,
        documents: &bound,
    };
    candidates
        .into_iter()
        .filter_map(|(workflow_index, step_index, workflow_id, step)| {
            let entry = match &step.target {
                Some(StepTarget::OperationId(target)) => lookup.by_operation_id(target).ok()?,
                Some(StepTarget::OperationPath(target)) => lookup.by_operation_path(target).ok()?,
                _ => return None,
            };
            let (root, operation) = lookup.operation_object(&entry)?;
            let media_types = non_textual_success_media(root, operation)?;
            let message = format!(
                "step \"{step_id}\" reads $response.body as text, but {method} {path} in {origin} \
                 declares only non-textual success responses ({media}), so the body will be \
                 bytes and cannot be read as text; set `{RESPONSE_CHARSET_EXTENSION}` on the step \
                 to read it as text",
                step_id = step.step_id,
                method = entry.method,
                path = entry.path,
                origin = entry.origin.describe(),
                media = media_types.join(", "),
            );
            Some(ResponseBodyMediaWarning {
                workflow_id: workflow_id.to_string(),
                step_id: step.step_id.clone(),
                workflow_index,
                step_index,
                media_types,
                message,
            })
        })
        .collect()
}

fn step_reads_body_as_text(spec: &ArazzoSpec, step: &Step) -> bool {
    criteria_read_body(&step.success_criteria)
        || step
            .on_success
            .iter()
            .chain(&step.on_failure)
            .any(|action| action_reads_body(spec, action))
        || step.outputs.values().any(output_reads_body)
}

fn action_reads_body(spec: &ArazzoSpec, action: &OnAction) -> bool {
    if action.reference.is_empty() {
        return criteria_read_body(&action.criteria);
    }
    let Some(reference) = parse_runtime_expression(&action.reference)
        .ok()
        .and_then(|parsed| parsed.component_reference())
    else {
        return false;
    };
    let Some(components) = &spec.components else {
        return false;
    };
    let actions = match reference.section() {
        ComponentReferenceSection::SuccessActions => &components.success_actions,
        ComponentReferenceSection::FailureActions => &components.failure_actions,
        ComponentReferenceSection::Parameters => return false,
    };
    actions
        .get(reference.name())
        .is_some_and(|component| criteria_read_body(&component.criteria))
}

fn criteria_read_body(criteria: &[SuccessCriterion]) -> bool {
    criteria.iter().any(|criterion| {
        let typed = matches!(
            criterion.resolved_type_name().as_str(),
            "regex" | "jsonpath" | "xpath"
        );
        let context = criterion.context.trim();
        let context_reads = if context.is_empty() {
            typed
        } else {
            text_reads_body(context)
        };
        let condition_reads = if typed {
            text_reads_body(&criterion.condition)
        } else {
            parse_simple_condition(&criterion.condition)
                .is_ok_and(|condition| condition.runtime_expressions().iter().any(is_response_body))
        };
        context_reads || condition_reads
    })
}

fn output_reads_body(output: &OutputValue) -> bool {
    match output {
        OutputValue::RuntimeExpression(text) => match classify_value_string(text.trim()) {
            Ok(ValueStringSyntax::Expression(expression)) => {
                is_response_body(&expression) && expression.raw() != "$response.body"
            }
            Ok(ValueStringSyntax::Template(embedded)) => embedded
                .iter()
                .any(|embedded| is_response_body(embedded.expression())),
            Ok(ValueStringSyntax::Literal(_)) | Err(_) => false,
        },
        OutputValue::Selector(selector) => text_reads_body(selector.context.trim()),
    }
}

fn text_reads_body(text: &str) -> bool {
    match classify_value_string(text) {
        Ok(ValueStringSyntax::Expression(expression)) => is_response_body(&expression),
        Ok(ValueStringSyntax::Template(embedded)) => embedded
            .iter()
            .any(|embedded| is_response_body(embedded.expression())),
        Ok(ValueStringSyntax::Literal(_)) | Err(_) => false,
    }
}

fn is_response_body(expression: &ParsedRuntimeExpression<'_>) -> bool {
    let raw = expression.raw();
    expression.namespace() == RuntimeExpressionNamespace::Response
        && (raw == "$response.body" || raw.starts_with("$response.body#"))
}

fn non_textual_success_media(root: &Yaml, operation: &Yaml) -> Option<Vec<String>> {
    let responses = operation.get("responses")?.as_mapping()?;
    let mut selected: Vec<&Yaml> = responses
        .iter()
        .filter(|(code, _)| is_success_code(code))
        .map(|(_, response)| response)
        .collect();
    if selected.is_empty() {
        selected.extend(responses.get("default"));
    }
    if selected.is_empty() {
        return None;
    }
    let mut media_types: Vec<String> = Vec::new();
    for response in selected {
        let content = dereference(root, response)?.get("content")?.as_mapping()?;
        if content.is_empty() {
            return None;
        }
        for key in content.keys() {
            let key = key.as_str()?;
            let media_type = MediaType::parse(key)?;
            if media_type.is_range() || media_type.is_textual() {
                return None;
            }
            if !media_types.iter().any(|known| known == key) {
                media_types.push(key.to_string());
            }
        }
    }
    Some(media_types)
}

fn is_success_code(code: &Yaml) -> bool {
    match code {
        Yaml::String(code) => {
            code.len() == 3
                && code.starts_with('2')
                && (code[1..].bytes().all(|byte| byte.is_ascii_digit()) || &code[1..] == "XX")
        }
        Yaml::Number(code) => code.as_u64().is_some_and(|code| (200..300).contains(&code)),
        _ => false,
    }
}

fn dereference<'a>(root: &'a Yaml, value: &'a Yaml) -> Option<&'a Yaml> {
    let mut current = value;
    for _ in 0..MAX_REFERENCE_HOPS {
        let Some(reference) = current.get("$ref") else {
            return Some(current);
        };
        current = local_pointer(root, reference.as_str()?)?;
    }
    None
}

fn local_pointer<'a>(root: &'a Yaml, reference: &str) -> Option<&'a Yaml> {
    let fragment = reference.strip_prefix('#')?;
    let pointer = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .ok()?;
    if pointer.is_empty() {
        return Some(root);
    }
    pointer
        .strip_prefix('/')?
        .split('/')
        .map(|token| token.replace("~1", "/").replace("~0", "~"))
        .try_fold(root, |node, token| match node {
            Yaml::Sequence(items) => items.get(token.parse::<usize>().ok()?),
            _ => node.get(token.as_str()),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn criterion(yaml: &str) -> SuccessCriterion {
        serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"))
    }

    #[test]
    fn a_typed_criterion_without_context_reads_the_body_by_default() {
        assert!(criteria_read_body(&[criterion(
            "condition: '^id,'\ntype: regex\n"
        )]));
        assert!(criteria_read_body(&[criterion(
            "condition: $.id\ntype: jsonpath\n"
        )]));
        assert!(!criteria_read_body(&[criterion(
            "condition: $statusCode == 200\n"
        )]));
        assert!(!criteria_read_body(&[criterion(
            "context: $response.header.content-type\ncondition: '^text'\ntype: regex\n"
        )]));
    }
}
