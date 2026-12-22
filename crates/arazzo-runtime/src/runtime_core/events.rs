use super::*;

// ── Streamed event types ────────────────────────────────────────────

/// Event streamed from the engine during execution via the mpsc channel.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(clippy::large_enum_variant)]
pub enum EngineEvent {
    TraceStep(TraceStepRecord),
    /// Body-free facts for one settled step attempt when run capture is enabled.
    RunStep(RunStepRecord),
    DryRunRequest(DryRunRequest),
    Execution(ExecutionEvent),
    Observer(ObserverEvent),
    TransportWarning(TransportWarning),
    /// Parallel mode was requested, but a workflow invocation runs its steps
    /// one at a time.
    SequentialFallback(SequentialFallback),
    /// An expression warning from evaluating a workflow invocation's outputs.
    WorkflowOutputWarning(WorkflowOutputWarning),
    /// A receive step's topic was armed at invocation start.
    ReceiverArmed(ReceiverArmed),
}

/// Handle returned by [`Engine::execute`] for streaming execution results.
///
/// The spawned task drops the event sender before sending the final result
/// via the oneshot channel, guaranteeing that `collect()` can drain all
/// events before awaiting the result.
///
/// Dropping the handle requests cancellation through its shared terminal arbiter.
pub struct ExecutionHandle {
    events: Option<mpsc::Receiver<EngineEvent>>,
    result: Option<oneshot::Receiver<Result<WorkflowOutputs, RuntimeError>>>,
    cancellation: ExecutionCancellation,
    watchdog: Option<tokio::task::JoinHandle<()>>,
}

mod cancellation;
mod execution;
pub(crate) use cancellation::complete;
pub use cancellation::{ExecutionCancellation, ExecutionOutcome};

impl Drop for ExecutionHandle {
    fn drop(&mut self) {
        self.cancellation.claim(ExecutionOutcome::Dropped);
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.abort();
        }
    }
}

impl ExecutionHandle {
    pub(crate) fn new(
        events: mpsc::Receiver<EngineEvent>,
        result: oneshot::Receiver<Result<WorkflowOutputs, RuntimeError>>,
        cancellation: ExecutionCancellation,
    ) -> Self {
        Self {
            events: Some(events),
            result: Some(result),
            cancellation,
            watchdog: None,
        }
    }

    pub fn start_watchdog(&mut self, timeout: Duration) {
        if let Some(watchdog) = self.watchdog.take() {
            watchdog.abort();
        }
        let cancellation = self.cancellation.clone();
        self.watchdog = Some(tokio::spawn(async move {
            cancellation.watchdog(tokio::time::sleep(timeout)).await;
        }));
    }

    pub fn cancel_token(&self) -> &ExecutionCancellation {
        &self.cancellation
    }

    /// Drain all events and await the final result.
    #[allow(clippy::missing_panics_doc)]
    pub async fn collect(mut self) -> ExecutionResult {
        let mut events_rx = self
            .events
            .take()
            .unwrap_or_else(|| panic!("events already consumed"));
        let result_rx = self
            .result
            .take()
            .unwrap_or_else(|| panic!("result already consumed"));
        let mut events = Vec::new();
        while let Some(event) = events_rx.recv().await {
            events.push(event);
        }
        let result = result_rx.await.unwrap_or_else(|_| {
            Err(RuntimeError::new(
                RuntimeErrorKind::InternalError,
                "execution task completed without sending result",
            ))
        });
        let (outputs, output_blobs) = match result {
            Ok(WorkflowOutputs { values, blobs }) => (Ok(values), blobs),
            Err(error) => (Err(error), BTreeMap::new()),
        };
        ExecutionResult {
            outputs,
            output_blobs,
            events,
        }
        // Drop runs here, calling cancel() — task already finished, no-op
    }

    /// Discard events and return only the workflow result.
    #[allow(clippy::missing_panics_doc)]
    pub async fn result_only(mut self) -> Result<WorkflowOutputs, RuntimeError> {
        drop(self.events.take()); // unblock event sends immediately
        let result_rx = self
            .result
            .take()
            .unwrap_or_else(|| panic!("result already consumed"));
        result_rx.await.unwrap_or_else(|_| {
            Err(RuntimeError::new(
                RuntimeErrorKind::InternalError,
                "execution task completed without sending result",
            ))
        })
    }
}

/// Collected execution output from a completed workflow.
///
/// `outputs` holds the JSON outputs; a bytes output is in `output_blobs`
/// under its name instead, and never in `outputs`.
pub struct ExecutionResult {
    pub outputs: Result<BTreeMap<String, Value>, RuntimeError>,
    pub output_blobs: BTreeMap<String, Blob>,
    pub events: Vec<EngineEvent>,
}

impl ExecutionResult {
    /// Every output as it is serialized: a JSON value, or a bytes output's
    /// descriptor (the redacted marker for a sensitive blob).
    pub fn presented_outputs(&self) -> Result<BTreeMap<String, Value>, &RuntimeError> {
        self.outputs
            .as_ref()
            .map(|values| super::blob::presented(values, &self.output_blobs))
    }

    /// Filter run capture records in emission order.
    pub fn run_steps(&self) -> Vec<&RunStepRecord> {
        self.events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::RunStep(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Filter trace step records from the event stream.
    pub fn trace_steps(&self) -> Vec<&TraceStepRecord> {
        self.events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TraceStep(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Filter dry-run requests from the event stream.
    pub fn dry_run_requests(&self) -> Vec<&DryRunRequest> {
        self.events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::DryRunRequest(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Filter execution lifecycle events from the event stream.
    pub fn execution_events(&self) -> Vec<&ExecutionEvent> {
        self.events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Execution(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Filter parallel-mode fallbacks from the event stream.
    pub fn sequential_fallbacks(&self) -> Vec<&SequentialFallback> {
        self.events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::SequentialFallback(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Filter workflow-output warnings in emission order, including child invocations.
    pub fn workflow_output_warnings(&self) -> Vec<&WorkflowOutputWarning> {
        self.events
            .iter()
            .filter_map(|event| match event {
                EngineEvent::WorkflowOutputWarning(warning) => Some(warning),
                _ => None,
            })
            .collect()
    }
}

/// An evaluator warning produced while resolving a workflow output.
/// Emitted once per warning before the invocation completes, regardless of tracing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowOutputWarning {
    /// Workflow invocation whose output was evaluated.
    pub workflow_id: String,
    /// Name of the workflow output being evaluated.
    pub output: String,
    /// Expression that produced the warning.
    pub expression: String,
    /// Evaluator's explanation of the unresolved value.
    pub message: String,
}

impl WorkflowOutputWarning {
    pub(crate) fn new(
        workflow_id: &str,
        output: &str,
        warning: &arazzo_expr::ExpressionWarning,
    ) -> Self {
        Self {
            workflow_id: workflow_id.to_string(),
            output: output.to_string(),
            expression: warning.expression.clone(),
            message: warning.message.clone(),
        }
    }
}

/// Captured request emitted during dry-run mode.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DryRunRequest {
    pub step_id: String,
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The logical request body. Bytes are never printed: a bytes body is
    /// its descriptor, `{"kind":"bytes","size":…,"sha256":…}` with optional
    /// `mediaType` and `filename`, or `{"kind":"bytes","redacted":true}` for
    /// bytes from a sensitive input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Trace path chosen after a step attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum TraceDecisionPath {
    #[default]
    Next,
    Done,
    GotoStep,
    GotoWorkflow,
    Retry,
    Error,
}

/// Trace decision metadata for one step attempt.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceDecision {
    pub path: TraceDecisionPath,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_step_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_workflow_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_limit: Option<u64>,
}

impl TraceDecision {
    /// Creates a `TraceDecision` with the given `path` and all other fields defaulted.
    pub fn with_path(path: TraceDecisionPath) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
}

/// One followed redirect hop recorded for a step request.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TraceRedirectHop {
    /// 30x status that triggered the hop.
    pub status_code: i64,
    /// URL that returned the redirect.
    pub from: String,
    /// Resolved Location the request was re-issued against.
    pub to: String,
}

fn deserialize_present_body<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// Trace request payload for one step attempt.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceRequest {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_present_body"
    )]
    pub body: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub body_blobs: BTreeMap<String, BytesDescriptor>,
    /// Redirect chain followed before the final response, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<TraceRedirectHop>,
}

/// Structured transport-trust warning. Emitted regardless of the
/// stderr squelch (`transport_warnings: false` silences only the
/// stderr text): degraded-trust facts are audit data.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TransportWarning {
    pub kind: TransportWarningKind,
    /// Hosts or `host[:port]` exception entries the warning names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// Human-readable text (the same line written to stderr).
    pub message: String,
}

/// Class of a [`TransportWarning`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum TransportWarningKind {
    /// TLS verification disabled for the listed `host[:port]` entries.
    InsecureHostsActive,
    /// TLS verification disabled for every host (blanket `--insecure`).
    InsecureAllHosts,
    /// Authorization/Cookie sent over non-loopback cleartext http.
    CleartextCredentials,
    /// Default headers left out of a raw step's request to a host its url does not name.
    DefaultHeadersWithheld,
    /// Configured insecure exceptions no request targeted.
    UnusedInsecureHosts,
}

/// Record that a workflow invocation ran its steps one at a time although the
/// engine was built with parallel mode. Emitted before the invocation's first
/// step; `reason` names the first declaration found that requires it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SequentialFallback {
    /// Workflow whose steps run sequentially.
    pub workflow_id: String,
    pub reason: SequentialFallbackReason,
    /// Step that requires it; empty when the cause is not a single step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub step_id: String,
    /// Human-readable explanation (the line `run -v` prints).
    pub message: String,
}

impl SequentialFallback {
    /// `detail` completes the sentence "workflow … runs sequentially because".
    pub(crate) fn new(
        workflow_id: &str,
        reason: SequentialFallbackReason,
        step_id: &str,
        detail: &str,
    ) -> Self {
        Self {
            workflow_id: workflow_id.to_string(),
            reason,
            step_id: step_id.to_string(),
            message: format!("workflow \"{workflow_id}\" runs sequentially because {detail}"),
        }
    }
}

/// Class of a [`SequentialFallback`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum SequentialFallbackReason {
    /// A success action, or a `goto` or `end` failure action, moves execution
    /// away from dependency order.
    ControlFlowAction,
    /// A `retry` failure action names a `stepId` or `workflowId` to run before
    /// the step is retried.
    RetryReference,
    /// A step calls another workflow.
    SubWorkflowStep,
    /// A debug controller is attached to the engine.
    Debugger,
    /// Single-step execution runs the selected step and its dependencies in
    /// order.
    SingleStep,
}

/// Trace response payload for one step attempt.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceResponse {
    pub status_code: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    pub body_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_blob: Option<BytesDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_error: Option<String>,
}

/// Trace result of evaluating one success criterion.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceCriterionResult {
    pub index: usize,
    #[serde(rename = "type", default, skip_serializing_if = "String::is_empty")]
    pub type_: String,
    pub condition: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
    pub result: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Trace record of the message an AsyncAPI receive step consumed (or, in a
/// dry run, simulated). Absent for HTTP steps.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceMessage {
    /// Always `"kafka"` in this release.
    pub transport: String,
    /// Broker `host[:port]` the message came from.
    pub host: String,
    pub topic: String,
    pub partition: i32,
    pub offset: i64,
    pub timestamp_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    pub payload_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub payload_lossy: bool,
    /// True for a dry run: nothing was received, the step evaluated against
    /// an empty object.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub simulated: bool,
    /// Resolved expected correlation text, including on a simulated message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    /// Decoded records skipped before the matching message.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped_records: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// A receive step's topic was armed: its partition end offsets were
/// snapshotted and any message produced from now on is received. Emitted
/// once per topic per invocation, before the first step runs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReceiverArmed {
    pub workflow_id: String,
    pub step_id: String,
    pub source_name: String,
    pub server_key: String,
    pub host: String,
    pub topic: String,
    pub partitions: u32,
}

/// Runtime trace record for one step attempt.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceStepRecord {
    pub seq: u64,
    pub workflow_id: String,
    pub step_id: String,
    pub attempt: u32,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub operation_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow_id_ref: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<TraceRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<TraceResponse>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criteria: Vec<TraceCriterionResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub decision: TraceDecision,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    /// Bytes outputs as descriptors, keyed by output name; never in `outputs`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub output_blobs: BTreeMap<String, BytesDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The message a receive step consumed; absent for HTTP and workflow steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<TraceMessage>,
}

/// Trace payload for step lifecycle events.
#[derive(Debug, Clone, Default)]
pub struct StepEvent {
    pub workflow_id: String,
    pub step_id: String,
    pub operation_path: String,
    pub workflow_id_ref: String,
    pub status_code: i64,
    pub outputs: BTreeMap<String, Value>,
    pub err: Option<String>,
    pub duration: Duration,
}

/// Canonical runtime execution event kind.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum ExecutionEventKind {
    BeforeStep,
    AfterStep,
}

/// Canonical runtime execution event emitted for every step lifecycle transition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionEvent {
    pub seq: u64,
    pub kind: ExecutionEventKind,
    pub workflow_id: String,
    pub step_id: String,
    pub operation_path: String,
    pub workflow_id_ref: String,
    pub status_code: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub outputs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
    pub duration_ns: u64,
}

/// Hook for step-level tracing.
pub trait TraceHook: Send + Sync {
    fn before_step(&self, event: &StepEvent);
    fn after_step(&self, event: &StepEvent);
}

/// Rich execution event for TUI/observer integration.
///
/// Each variant captures a specific lifecycle moment during workflow execution,
/// carrying the relevant data for that moment. Observers receive these events
/// via [`ExecutionObserver::on_event`].
///
/// Observers receive events in the order they appear in the execution's
/// event stream, in every mode. Under parallel execution, each step's first
/// [`StepStarted`](Self::StepStarted) arrives when its level starts.
/// Everything else the level's steps emit, including
/// [`RequestPrepared`](Self::RequestPrepared),
/// [`RequestSent`](Self::RequestSent), and
/// [`CriterionEvaluated`](Self::CriterionEvaluated), arrives in step order
/// once the level finishes.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ObserverEvent {
    /// A receive step's topic was armed (partition end offsets snapshotted)
    /// before the invocation's first step; delivered live, so a caller can
    /// start producing. Fields mirror [`ReceiverArmed`].
    MessageReceiverArmed {
        workflow_id: String,
        step_id: String,
        source_name: String,
        server_key: String,
        host: String,
        topic: String,
        partitions: u32,
    },
    /// Step is about to begin execution.
    StepStarted {
        workflow_id: String,
        step_id: String,
        operation_path: String,
        workflow_id_ref: String,
    },

    /// HTTP request has been resolved and is about to be sent.
    RequestPrepared {
        workflow_id: String,
        step_id: String,
        method: String,
        url: String,
        headers: BTreeMap<String, String>,
        has_body: bool,
    },

    /// HTTP request has been dispatched, awaiting response.
    RequestSent {
        workflow_id: String,
        step_id: String,
        method: String,
        url: String,
    },

    /// A single success criterion has been evaluated.
    CriterionEvaluated {
        workflow_id: String,
        step_id: String,
        index: usize,
        condition: String,
        passed: bool,
    },

    /// A retry will execute. Emitted after the retry delay and any recovery
    /// reference complete successfully, immediately before the retried step is
    /// scheduled; parallel execution delivers it with the rest of its level.
    RetryScheduled {
        workflow_id: String,
        step_id: String,
        attempt: u64,
        max_attempts: u64,
        delay_seconds: f64,
    },

    /// Step completed (success or failure).
    /// Fires BEFORE the action handler decides retry/goto/end.
    StepCompleted {
        workflow_id: String,
        step_id: String,
        status_code: i64,
        duration: Duration,
        outputs: BTreeMap<String, Value>,
        error: Option<String>,
        criteria_passed: bool,
    },

    /// Sub-workflow invocation starting.
    SubWorkflowStarted {
        parent_workflow_id: String,
        parent_step_id: String,
        child_workflow_id: String,
        depth: usize,
    },

    /// Workflow execution finished.
    WorkflowCompleted {
        workflow_id: String,
        outputs: BTreeMap<String, Value>,
        duration: Duration,
        error: Option<String>,
    },
}

/// Observer trait for rich execution event streaming.
///
/// Unlike [`TraceHook`] (which provides only before/after step),
/// `ExecutionObserver` receives fine-grained events including
/// request preparation, HTTP dispatch, criterion evaluation,
/// retry scheduling, and sub-workflow invocation.
///
/// Implementations must be `Send + Sync` (called from async tasks).
/// Callbacks should be non-blocking — do not perform I/O or heavy
/// computation. Send events to a channel and process on another task.
pub trait ExecutionObserver: Send + Sync {
    fn on_event(&self, event: &ObserverEvent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_message_correlation_fields_are_backward_compatible() {
        let old = json!({"transport":"kafka", "host":"localhost", "topic":"orders", "partition":0, "offset":1, "timestampMs":0, "payloadBytes":2});
        let mut message: TraceMessage = serde_json::from_value(old)
            .unwrap_or_else(|err| panic!("old trace message must deserialize: {err}"));
        assert_eq!(message.correlation_id, None);
        assert_eq!(message.skipped_records, 0);
        let encoded =
            serde_json::to_value(&message).unwrap_or_else(|err| panic!("serialize: {err}"));
        assert!(encoded.get("correlationId").is_none());
        assert!(encoded.get("skippedRecords").is_none());
        message.correlation_id = Some("42".into());
        message.skipped_records = 2;
        let encoded =
            serde_json::to_value(&message).unwrap_or_else(|err| panic!("serialize: {err}"));
        assert_eq!(encoded["correlationId"], "42");
        assert_eq!(encoded["skippedRecords"], 2);
        let mut encoded = encoded;
        encoded["skippedRecords"] = json!(0);
        let zero: TraceMessage =
            serde_json::from_value(encoded).unwrap_or_else(|err| panic!("deserialize: {err}"));
        assert!(serde_json::to_value(zero)
            .unwrap_or_else(|err| panic!("serialize: {err}"))
            .get("skippedRecords")
            .is_none());
    }

    #[test]
    fn retry_scheduled_preserves_u64_boundary_values() {
        let event = ObserverEvent::RetryScheduled {
            workflow_id: "workflow".to_string(),
            step_id: "step".to_string(),
            attempt: u64::MAX,
            max_attempts: u64::MAX,
            delay_seconds: 0.0,
        };

        let ObserverEvent::RetryScheduled {
            attempt,
            max_attempts,
            ..
        } = event
        else {
            unreachable!("constructed RetryScheduled variant must match")
        };
        assert_eq!(attempt, u64::MAX);
        assert_eq!(max_attempts, u64::MAX);
        let json = json!({ "attempt": attempt, "maxAttempts": max_attempts });
        assert_eq!(json["attempt"].as_u64(), Some(u64::MAX));
        assert_eq!(json["maxAttempts"].as_u64(), Some(u64::MAX));
    }

    #[test]
    fn trace_retry_after_accepts_integer_v1_wire_values_as_decimal_seconds() {
        let trace: TraceDecision = serde_json::from_value(json!({
            "path": "retry",
            "retryAfterSeconds": 1,
            "retryLimit": 2
        }))
        .unwrap_or_else(|err| panic!("trace v1 integer retryAfter must deserialize: {err}"));
        assert_eq!(trace.retry_after_seconds, Some(1.0));
        assert_eq!(trace.retry_limit, Some(2));
    }
}
