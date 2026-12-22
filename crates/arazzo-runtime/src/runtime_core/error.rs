/// Runtime error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuntimeErrorKind {
    Unspecified,
    ExecutionTimeout,
    ExecutionCancelled,
    WorkflowNotFound,
    /// A workflow-level dependency lacks completion evidence in this
    /// invocation. External dependencies are always rejected because this
    /// runtime does not load external Arazzo documents.
    WorkflowDependencyUnsatisfied,
    StepNotFound,
    OperationIdNotFound,
    /// An `operationId` names more than one indexed operation, or is
    /// unqualified in a document that defines multiple non-`arazzo` source
    /// descriptions (Step Object: the qualified Runtime Expression is a MUST
    /// there). Refused before any request is sent, never resolved by
    /// insertion order.
    OperationIdAmbiguous,
    /// An `operationId` reaches for `$sourceDescriptions.<name>.<operationId>`
    /// without being it.
    UnsupportedOperationIdForm,
    /// A source-qualified `operationId` names a source description whose
    /// declared `type` this runtime cannot resolve operations from.
    ///
    /// A runtime limitation, not a specification rule: v1.1.0's own async step
    /// example is `operationId: $sourceDescriptions.asyncOrderApi.placeOrder`.
    /// Nothing here implements AsyncAPI transport, so only `openapi` resolves.
    UnsupportedSourceDescriptionType,
    UnsupportedAsyncApiTransport,
    UnsupportedOperationPathForm,
    InvalidXOperation,
    MaxCallDepthExceeded,
    RetryLimitExceeded,
    /// A retry action's `stepId`/`workflowId` recovery reference failed to
    /// execute, so the step cannot be retried (Failure Action Object: the
    /// reference is executed before the current step is retried).
    RetryReferenceFailed,
    DependencyCycle,
    GotoTargetNotFound,
    GotoTargetMissing,
    InvalidHttpMethod,
    /// A parameter resolved to a value that cannot be placed where the
    /// parameter says it belongs.
    InvalidParameterValue,
    InvalidRequestBody,
    UnresolvedRequestValue,
    HttpClientBuild,
    HttpRequest,
    HttpResponseRead,
    RedirectDowngradeRefused,
    RedirectLimitExceeded,
    RateLimiterLockPoisoned,
    ParallelThreadPanic,
    JsonParse,
    SourceDescriptionParse,
    SourceDescriptionLoad,
    SourceDescriptionNotFound,
    SubWorkflowFailed,
    SuccessCriteriaFailed,
    DebugController,
    StepMissingDependency,
    InputValidation,
    InternalError,
    ResponseTooLarge,
    ReplayTraceExhausted,
    ReplayRequestMismatch,
    ReplayResponseMissing,
    IterationLimitExceeded,
    /// A message transport (AsyncAPI receive) cannot be configured from the
    /// document and options: no eligible server, an unresolved server
    /// variable, credentials without a scheme or a scheme without
    /// credentials, an unreadable CA bundle. Document errors precede connection;
    /// unresolved or non-scalar correlationId values fail before any fetch.
    MessageTransportConfig,
    /// A message transport operation failed against the broker: connect,
    /// TLS, authentication, metadata, a missing topic, the preparation
    /// deadline, or a fetch.
    MessageTransport,
    /// An AsyncAPI receive step's `timeout` elapsed before a message arrived.
    MessageReceiveTimeout,
    /// A received record could not become `$message.*`: its value is not
    /// JSON or a header value is not UTF-8.
    MessageMalformed,
    /// An expression references a value that exists but cannot be read where
    /// it is used. The reference is never resolved to `null`: the step fails,
    /// and a request whose preparation reads the value is not sent.
    ValueUnavailable,
}

impl RuntimeErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unspecified => "RUNTIME_UNSPECIFIED",
            Self::ExecutionTimeout => "RUNTIME_EXECUTION_TIMEOUT",
            Self::ExecutionCancelled => "RUNTIME_EXECUTION_CANCELLED",
            Self::WorkflowNotFound => "RUNTIME_WORKFLOW_NOT_FOUND",
            Self::WorkflowDependencyUnsatisfied => "RUNTIME_WORKFLOW_DEPENDENCY_UNSATISFIED",
            Self::StepNotFound => "RUNTIME_STEP_NOT_FOUND",
            Self::OperationIdNotFound => "RUNTIME_OPERATION_ID_NOT_FOUND",
            Self::OperationIdAmbiguous => "RUNTIME_OPERATION_ID_AMBIGUOUS",
            Self::UnsupportedOperationIdForm => "RUNTIME_UNSUPPORTED_OPERATION_ID_FORM",
            Self::UnsupportedSourceDescriptionType => "RUNTIME_UNSUPPORTED_SOURCE_DESCRIPTION_TYPE",
            Self::UnsupportedAsyncApiTransport => "RUNTIME_UNSUPPORTED_ASYNCAPI_TRANSPORT",
            Self::UnsupportedOperationPathForm => "RUNTIME_UNSUPPORTED_OPERATION_PATH_FORM",
            Self::InvalidXOperation => "RUNTIME_INVALID_X_OPERATION",
            Self::MaxCallDepthExceeded => "RUNTIME_MAX_CALL_DEPTH_EXCEEDED",
            Self::RetryLimitExceeded => "RUNTIME_RETRY_LIMIT_EXCEEDED",
            Self::RetryReferenceFailed => "RUNTIME_RETRY_REFERENCE_FAILED",
            Self::DependencyCycle => "RUNTIME_DEPENDENCY_CYCLE",
            Self::GotoTargetNotFound => "RUNTIME_GOTO_TARGET_NOT_FOUND",
            Self::GotoTargetMissing => "RUNTIME_GOTO_TARGET_MISSING",
            Self::InvalidHttpMethod => "RUNTIME_INVALID_HTTP_METHOD",
            Self::InvalidRequestBody => "RUNTIME_INVALID_REQUEST_BODY",
            Self::InvalidParameterValue => "RUNTIME_INVALID_PARAMETER_VALUE",
            Self::UnresolvedRequestValue => "RUNTIME_UNRESOLVED_REQUEST_VALUE",
            Self::HttpClientBuild => "RUNTIME_HTTP_CLIENT_BUILD",
            Self::HttpRequest => "RUNTIME_HTTP_REQUEST",
            Self::HttpResponseRead => "RUNTIME_HTTP_RESPONSE_READ",
            Self::RedirectDowngradeRefused => "RUNTIME_REDIRECT_DOWNGRADE_REFUSED",
            Self::RedirectLimitExceeded => "RUNTIME_REDIRECT_LIMIT_EXCEEDED",
            Self::RateLimiterLockPoisoned => "RUNTIME_RATE_LIMITER_LOCK_POISONED",
            Self::ParallelThreadPanic => "RUNTIME_PARALLEL_THREAD_PANIC",
            Self::JsonParse => "RUNTIME_JSON_PARSE",
            Self::SourceDescriptionParse => "RUNTIME_SOURCE_DESCRIPTION_PARSE",
            Self::SourceDescriptionLoad => "RUNTIME_SOURCE_DESCRIPTION_LOAD",
            Self::SourceDescriptionNotFound => "RUNTIME_SOURCE_DESCRIPTION_NOT_FOUND",
            Self::SubWorkflowFailed => "RUNTIME_SUB_WORKFLOW_FAILED",
            Self::SuccessCriteriaFailed => "RUNTIME_SUCCESS_CRITERIA_FAILED",
            Self::DebugController => "RUNTIME_DEBUG_CONTROLLER",
            Self::StepMissingDependency => "STEP_MISSING_DEPENDENCY",
            Self::InputValidation => "RUNTIME_INPUT_VALIDATION",
            Self::InternalError => "RUNTIME_INTERNAL_ERROR",
            Self::ResponseTooLarge => "RUNTIME_RESPONSE_TOO_LARGE",
            Self::ReplayTraceExhausted => "RUNTIME_REPLAY_TRACE_EXHAUSTED",
            Self::ReplayRequestMismatch => "RUNTIME_REPLAY_REQUEST_MISMATCH",
            Self::ReplayResponseMissing => "RUNTIME_REPLAY_RESPONSE_MISSING",
            Self::IterationLimitExceeded => "RUNTIME_ITERATION_LIMIT_EXCEEDED",
            Self::MessageTransportConfig => "RUNTIME_MESSAGE_TRANSPORT_CONFIG",
            Self::MessageTransport => "RUNTIME_MESSAGE_TRANSPORT",
            Self::MessageReceiveTimeout => "RUNTIME_MESSAGE_RECEIVE_TIMEOUT",
            Self::MessageMalformed => "RUNTIME_MESSAGE_MALFORMED",
            Self::ValueUnavailable => "RUNTIME_VALUE_UNAVAILABLE",
        }
    }

    /// Whether an error of this kind ends an invocation because its execution
    /// was cancelled: `ExecutionCancelled`, or `ExecutionTimeout` when the
    /// execution timeout fired. During execution only
    /// `control::cancellation_error` produces either kind.
    pub(crate) fn is_cancellation(self) -> bool {
        matches!(self, Self::ExecutionCancelled | Self::ExecutionTimeout)
    }

    /// Whether a step attempt that fails with an error of this kind ends the
    /// invocation without consulting the step's failure actions: the
    /// debugger failed, not the step, so neither a retry nor a goto applies.
    /// Only `DebugController` qualifies, wherever its checkpoint sits.
    pub(crate) fn bypasses_failure_routing(self) -> bool {
        matches!(self, Self::DebugController)
    }
}

#[derive(Debug)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub message: String,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl RuntimeError {
    pub fn new(kind: RuntimeErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            source: None,
        }
    }

    pub fn with_source(
        kind: RuntimeErrorKind,
        message: impl Into<String>,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }

    pub fn unspecified(message: impl Into<String>) -> Self {
        Self::new(RuntimeErrorKind::Unspecified, message)
    }

    pub(crate) fn value_unavailable(site: &str, unavailable: impl std::fmt::Display) -> Self {
        Self::new(
            RuntimeErrorKind::ValueUnavailable,
            format!("{site}: {unavailable}"),
        )
    }

    pub fn code(&self) -> &'static str {
        self.kind.code()
    }
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RuntimeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn std::error::Error + 'static))
    }
}

impl From<reqwest::Error> for RuntimeError {
    fn from(err: reqwest::Error) -> Self {
        Self::with_source(RuntimeErrorKind::HttpRequest, err.to_string(), err)
    }
}

impl From<serde_json::Error> for RuntimeError {
    fn from(err: serde_json::Error) -> Self {
        Self::with_source(
            RuntimeErrorKind::JsonParse,
            format!("JSON parse error: {err}"),
            err,
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)] // Fixture construction and expected failures use labeled assertions.

    use super::{RuntimeError, RuntimeErrorKind};
    use std::error::Error;
    use std::time::Duration;

    #[tokio::test]
    async fn reqwest_timeout_is_http_request_with_original_source() {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind timeout fixture");
        let url = format!("http://{}/timeout", server.server_addr());
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(50))
            .build()
            .expect("build timeout client");
        // Keep the listener alive without receiving or responding. No fixture
        // worker needs to be released or joined when the request times out.
        let error = tokio::time::timeout(Duration::from_secs(2), client.get(&url).send())
            .await
            .expect("request deadline must finish within the fixture bound")
            .expect_err("unanswered request must time out");
        assert!(error.is_timeout(), "fixture must produce a real timeout");
        let message = error.to_string();

        let converted = RuntimeError::from(error);

        assert_eq!(converted.kind, RuntimeErrorKind::HttpRequest);
        assert_eq!(converted.code(), "RUNTIME_HTTP_REQUEST");
        assert!(!converted.kind.is_cancellation());
        assert_eq!(converted.message, message);
        assert_eq!(converted.to_string(), message);
        let source = converted
            .source()
            .and_then(|source| source.downcast_ref::<reqwest::Error>())
            .expect("preserve the reqwest source error");
        assert!(source.is_timeout());
        assert_eq!(source.to_string(), message);
        assert_eq!(source.url().map(reqwest::Url::as_str), Some(url.as_str()));
    }

    #[test]
    fn reqwest_non_timeout_remains_http_request_with_original_source() {
        let error = reqwest::Client::new()
            .get("://invalid")
            .build()
            .expect_err("invalid URL must produce a builder error");
        assert!(error.is_builder());
        assert!(!error.is_timeout());
        let message = error.to_string();

        let converted = RuntimeError::from(error);

        assert_eq!(converted.kind, RuntimeErrorKind::HttpRequest);
        assert_eq!(converted.code(), "RUNTIME_HTTP_REQUEST");
        assert!(!converted.kind.is_cancellation());
        assert_eq!(converted.message, message);
        assert_eq!(converted.to_string(), message);
        let source = converted
            .source()
            .and_then(|source| source.downcast_ref::<reqwest::Error>())
            .expect("preserve the reqwest source error");
        assert!(source.is_builder());
        assert!(!source.is_timeout());
        assert_eq!(source.to_string(), message);
    }
}
