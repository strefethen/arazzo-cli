use std::collections::HashSet;

use arazzo_spec::{ParamLocation, StepTarget};

use crate::{
    effective_parameters, expressions, Diagnostic, ParameterDeclarationKey, Severity,
    StepParameterContext, ValidationErrorKind,
};

/// The distinct context constraints that can apply to one structural
/// Parameter declaration. The declaration key plus this class is the internal
/// identity: one workflow Parameter inherited by equivalent Steps reports
/// once, while operation and asynchronous failures remain distinct. Rendered
/// paths are diagnostic output only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ParameterContextConstraint {
    OperationRequiresIn,
    AsyncOperationUnsupported,
    ChannelPathUnsupported,
}

fn push_parameter_context_diagnostic(
    declaration: ParameterDeclarationKey,
    path: String,
    constraint: ParameterContextConstraint,
    message: String,
    seen: &mut HashSet<(ParameterDeclarationKey, ParameterContextConstraint)>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if seen.insert((declaration, constraint)) {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidParameterLocation,
            path,
            message,
        });
    }
}

/// Parameter Object §5.8.6.1 is context-sensitive: HTTP operation targets
/// require `in`, while a `workflowId` target maps every parameter to workflow
/// inputs and accepts absent or valid `in`. An `action: send|receive` marks an
/// AsyncAPI operation target, and `channelPath` is also AsyncAPI; parameter
/// transport for both fails closed because this executor does not implement it.
pub(crate) fn validate_effective_parameter_context(
    context: &StepParameterContext<'_>,
    seen: &mut HashSet<(ParameterDeclarationKey, ParameterContextConstraint)>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let parameters: Vec<_> = effective_parameters(context)
        .into_iter()
        .filter(|parameter| !expressions::has_reference_error(&parameter.path, diagnostics))
        .collect();
    let Some(target) = &context.step.target else {
        return;
    };

    match target {
        StepTarget::OperationId(_) | StepTarget::OperationPath(_)
            if context.step.action.is_some() =>
        {
            for parameter in parameters {
                push_parameter_context_diagnostic(
                    parameter.declaration,
                    parameter.path.clone(),
                    ParameterContextConstraint::AsyncOperationUnsupported,
                    format!(
                        "{} cannot be used with an asynchronous operation target: AsyncAPI \
                         parameter transport is not supported by this executor",
                        parameter.path
                    ),
                    seen,
                    diagnostics,
                );
            }
        }
        StepTarget::OperationId(_) | StepTarget::OperationPath(_) | StepTarget::XOperation(_) => {
            for parameter in parameters {
                if parameter.parameter.in_.is_none() {
                    push_parameter_context_diagnostic(
                        parameter.declaration,
                        format!("{}.in", parameter.path),
                        ParameterContextConstraint::OperationRequiresIn,
                        format!(
                            "{}.in is required when the Step targets an operation",
                            parameter.path
                        ),
                        seen,
                        diagnostics,
                    );
                }
            }
        }
        StepTarget::WorkflowId(_) => {}
        StepTarget::ChannelPath(_) => {
            for parameter in parameters {
                push_parameter_context_diagnostic(
                    parameter.declaration,
                    parameter.path.clone(),
                    ParameterContextConstraint::ChannelPathUnsupported,
                    format!(
                        "{} cannot be used with a channelPath target: AsyncAPI parameter \
                         transport is not supported by this executor",
                        parameter.path
                    ),
                    seen,
                    diagnostics,
                );
            }
        }
    }
}

/// Parameter Object: *"The `querystring` location cannot coexist with `query`
/// parameters in the same operation per OpenAPI constraints."* The OpenAPI
/// 3.2.0 Parameter Object those constraints point at says of `querystring`, in
/// the same sentence, that it *"MUST NOT appear more than once"*. Both halves
/// are enforced here.
///
/// Checked on the effective set rather than the step-declared one: a
/// workflow-level `query` and a step-level `querystring` have different merge
/// keys, so both reach the same request.
pub(crate) fn validate_querystring_exclusivity(
    context: &StepParameterContext<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if !matches!(
        context.step.target,
        Some(StepTarget::OperationId(_) | StepTarget::OperationPath(_) | StepTarget::XOperation(_))
    ) || context.step.action.is_some()
    {
        return;
    }
    let params = effective_parameters(context);
    let named = |location: ParamLocation| {
        params
            .iter()
            .filter(|param| param.parameter.in_ == Some(location))
            .map(|param| format!("{:?}", param.parameter.name))
            .collect::<Vec<_>>()
    };
    let querystring = named(ParamLocation::Querystring);
    if querystring.is_empty() {
        return;
    }
    // Canonical selection overrides on `(name, in)`, so a workflow-level and a
    // step-level `querystring` sharing a name collapse into one parameter —
    // the documented override path, not a duplicate. Distinct names do not
    // collapse, and every one of them reaches the same operation.
    let mut distinct = Vec::<&String>::new();
    for name in &querystring {
        if !distinct.contains(&name) {
            distinct.push(name);
        }
    }
    if distinct.len() > 1 {
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            kind: ValidationErrorKind::InvalidParameterLocation,
            path: format!("{}.parameters", context.step_path),
            message: format!(
                "{} carries more than one in: querystring parameter [{}]; the \
                 querystring location supplies the entire query component and must not \
                 appear more than once in the same operation. Workflow-level parameters \
                 are inherited by this step and count here.",
                context.step_path,
                distinct
                    .iter()
                    .map(|name| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }
    let query = named(ParamLocation::Query);
    if query.is_empty() {
        return;
    }
    diagnostics.push(Diagnostic {
        severity: Severity::Error,
        kind: ValidationErrorKind::InvalidParameterLocation,
        path: format!("{}.parameters", context.step_path),
        message: format!(
            "{} carries in: querystring parameter(s) [{}] alongside in: query \
             parameter(s) [{}]; the querystring location supplies the entire query \
             component and cannot coexist with query parameters in the same operation. \
             Workflow-level parameters are inherited by this step and count here.",
            context.step_path,
            querystring.join(", "),
            query.join(", ")
        ),
    });
}
