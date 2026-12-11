use super::*;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ReplayKey {
    pub(super) workflow_id: String,
    pub(super) step_id: String,
}

#[derive(Debug, Clone)]
pub(super) struct ReplayRecord {
    pub(super) seq: u64,
    pub(super) attempt: u32,
    pub(super) request: TraceRequest,
    pub(super) response: Option<TraceResponse>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ReplayState {
    pub(super) records_by_step: BTreeMap<ReplayKey, VecDeque<ReplayRecord>>,
}

impl ReplayState {
    pub(super) fn from_trace_steps(steps: Vec<TraceStepRecord>) -> Self {
        let mut records_by_step = BTreeMap::<ReplayKey, VecDeque<ReplayRecord>>::new();
        for step in steps {
            let Some(request) = step.request else {
                continue;
            };
            let key = ReplayKey {
                workflow_id: step.workflow_id,
                step_id: step.step_id,
            };
            records_by_step
                .entry(key)
                .or_default()
                .push_back(ReplayRecord {
                    seq: step.seq,
                    attempt: step.attempt,
                    request,
                    response: step.response,
                    error: step.error,
                });
        }
        Self { records_by_step }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_request_rows_are_skipped_and_each_queue_keeps_trace_order() {
        let row = |seq, id: &str| TraceStepRecord {
            seq,
            workflow_id: "wf".into(),
            step_id: id.into(),
            request: Some(TraceRequest::default()),
            ..TraceStepRecord::default()
        };
        let state = ReplayState::from_trace_steps(vec![
            row(1, "a"),
            row(2, "b"),
            TraceStepRecord::default(),
            row(4, "a"),
        ]);
        assert_eq!(state.records_by_step.len(), 2);
        let key = ReplayKey {
            workflow_id: "wf".into(),
            step_id: "a".into(),
        };
        let seqs: Vec<_> = state.records_by_step[&key].iter().map(|r| r.seq).collect();
        assert_eq!(seqs, [1, 4]);
    }
}
