mod common;

use arazzo_runtime::{
    DebugController, EngineEvent, ExecutionEventKind, ExecutionObserver, ExecutionResult,
    ObserverEvent, RuntimeErrorKind, SequentialFallback, SequentialFallbackReason,
    TraceDecisionPath, TraceHook,
};
use arazzo_spec::{
    ActionType, ArazzoSpec, OnAction, ParamLocation, Step, StepTarget, SuccessCriterion, Workflow,
};
use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

fn retry_on_503(retry_limit: u64) -> OnAction {
    OnAction {
        name: "retry-unavailable".to_string(),
        type_: Some(ActionType::Retry),
        retry_limit: Some(retry_limit),
        criteria: vec![SuccessCriterion {
            condition: "$statusCode == 503".to_string(),
            ..SuccessCriterion::default()
        }],
        ..OnAction::default()
    }
}

/// A `GET /<step_id>` step that must answer 200.
fn http_step(step_id: &str, on_failure: Vec<OnAction>) -> Step {
    Step {
        step_id: step_id.to_string(),
        target: Some(StepTarget::OperationPath(format!(
            "{{$sourceDescriptions.test.url}}#/paths/~1{step_id}/get"
        ))),
        success_criteria: success_200(),
        on_failure,
        ..Step::default()
    }
}

/// Counts requests per path and returns this request's 1-based count.
fn count_request(hits: &Mutex<BTreeMap<String, usize>>, url: &str) -> usize {
    let mut guard = hits.lock().unwrap_or_else(PoisonError::into_inner);
    let count = guard.entry(url.to_string()).or_insert(0);
    *count += 1;
    *count
}

fn request_counts(hits: &Mutex<BTreeMap<String, usize>>) -> BTreeMap<String, usize> {
    hits.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn sequential_fallbacks(result: &ExecutionResult) -> Vec<SequentialFallback> {
    result.sequential_fallbacks().into_iter().cloned().collect()
}

// ── Parallel execution tests ────────────────────────────────────────

#[tokio::test]
async fn execute_parallel_independent_steps() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_ref = Arc::clone(&hits);
    let server = start_server(move |_method, _url, _headers, _body| {
        hits_ref.fetch_add(1, Ordering::Relaxed);
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "parallel-ind".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "c".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1c/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("parallel-ind", BTreeMap::new())
        .await
        .outputs;
    if let Err(err) = result {
        panic!("expected success, got: {err}");
    }
    assert_eq!(hits.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn execute_parallel_runs_independent_steps_concurrently() {
    let delay = Duration::from_millis(300);
    let server = start_server_concurrent(move |_method, _url, _headers, _body| {
        std::thread::sleep(delay);
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "parallel-speed".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let sequential = new_test_engine(&server.base_url, spec.clone());
    let seq_started = Instant::now();
    let seq_result = sequential
        .execute_collect("parallel-speed", BTreeMap::new())
        .await
        .outputs;
    if let Err(err) = seq_result {
        panic!("expected sequential success, got: {err}");
    }
    let seq_elapsed = seq_started.elapsed();

    let parallel = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let par_started = Instant::now();
    let par_result = parallel
        .execute_collect("parallel-speed", BTreeMap::new())
        .await
        .outputs;
    if let Err(err) = par_result {
        panic!("expected parallel success, got: {err}");
    }
    let par_elapsed = par_started.elapsed();

    assert!(
        par_elapsed + Duration::from_millis(150) < seq_elapsed,
        "expected true concurrency, got sequential={seq_elapsed:?}, parallel={par_elapsed:?}"
    );
}

#[tokio::test]
async fn execute_parallel_with_dependencies() {
    let server = start_server(|_method, url, _headers, _body| match url.as_str() {
        "/a" => MockHttpResponse::json(200, r#"{"id":"42"}"#),
        "/b?id=42" => MockHttpResponse::json(200, r#"{"name":"Alice"}"#),
        _ => MockHttpResponse::json(200, "{}"),
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "parallel-dep".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    outputs: BTreeMap::from([(
                        "id".to_string(),
                        "$response.body#/id".to_string().into(),
                    )]),
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    parameters: vec![arazzo_spec::Parameter {
                        name: "id".to_string(),
                        in_: Some(ParamLocation::Query),
                        value: serde_yaml_ng::Value::String("$steps.a.outputs.id".to_string())
                            .into(),
                        ..arazzo_spec::Parameter::default()
                    }],
                    success_criteria: success_200(),
                    outputs: BTreeMap::from([(
                        "name".to_string(),
                        "$response.body#/name".to_string().into(),
                    )]),
                    ..Step::default()
                },
            ],
            outputs: BTreeMap::from([(
                "name".to_string(),
                "$steps.b.outputs.name".to_string().into(),
            )]),
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("parallel-dep", BTreeMap::new())
        .await
        .outputs;
    let outputs = match result {
        Ok(outputs) => outputs,
        Err(err) => panic!("expected success, got: {err}"),
    };
    assert_eq!(outputs.get("name"), Some(&json!("Alice")));
}

#[tokio::test]
async fn execute_parallel_respects_explicit_local_depends_on() {
    let prerequisite_completed = Arc::new(AtomicBool::new(false));
    let dependent_started_early = Arc::new(AtomicBool::new(false));
    let prerequisite_completed_ref = Arc::clone(&prerequisite_completed);
    let dependent_started_early_ref = Arc::clone(&dependent_started_early);
    let server = start_server_concurrent(move |_method, url, _headers, _body| {
        if url == "/prerequisite" {
            thread::sleep(Duration::from_millis(100));
            prerequisite_completed_ref.store(true, Ordering::SeqCst);
        } else if url == "/dependent" && !prerequisite_completed_ref.load(Ordering::SeqCst) {
            dependent_started_early_ref.store(true, Ordering::SeqCst);
        }
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "explicit-dependency".to_string(),
            steps: vec![
                Step {
                    step_id: "prerequisite".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1prerequisite/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "dependent".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1dependent/get".to_string(),
                    )),
                    depends_on: vec!["prerequisite".to_string()],
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("explicit-dependency", BTreeMap::new())
        .await
        .outputs;
    if let Err(err) = result {
        panic!("explicit dependency workflow should succeed: {err}");
    }
    assert!(prerequisite_completed.load(Ordering::SeqCst));
    assert!(
        !dependent_started_early.load(Ordering::SeqCst),
        "dependsOn should place the dependent step in a later execution level"
    );
}

#[tokio::test]
async fn execute_parallel_detects_explicit_depends_on_cycle_before_http() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_ref = Arc::clone(&hits);
    let server = start_server(move |_method, _url, _headers, _body| {
        hits_ref.fetch_add(1, Ordering::Relaxed);
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "explicit-cycle".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    depends_on: vec!["b".to_string()],
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    depends_on: vec!["a".to_string()],
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let err = match engine
        .execute_collect("explicit-cycle", BTreeMap::new())
        .await
        .outputs
    {
        Ok(_) => panic!("explicit dependency cycle should fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, RuntimeErrorKind::DependencyCycle);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn execute_parallel_fallback_on_control_flow() {
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let paths_ref = Arc::clone(&paths);
    let server = start_server(move |_method, url, _headers, _body| {
        match paths_ref.lock() {
            Ok(mut guard) => guard.push(url),
            Err(_) => panic!("capturing path"),
        }
        MockHttpResponse::empty(200)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "cf-fallback".to_string(),
            steps: vec![
                Step {
                    step_id: "s1".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    on_success: vec![OnAction {
                        type_: Some(ActionType::End),
                        ..OnAction::default()
                    }],
                    ..Step::default()
                },
                Step {
                    step_id: "s2".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("cf-fallback", BTreeMap::new()).await;
    if let Err(err) = &result.outputs {
        panic!("expected success, got: {err}");
    }

    let observed = match paths.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading paths"),
    };
    assert_eq!(observed, vec!["/a".to_string()]);
    assert_eq!(
        sequential_fallbacks(&result),
        vec![SequentialFallback {
            workflow_id: "cf-fallback".to_string(),
            reason: SequentialFallbackReason::ControlFlowAction,
            step_id: "s1".to_string(),
            message: "workflow \"cf-fallback\" runs sequentially because step \"s1\" has an onSuccess action of type \"end\", which redirects control flow".to_string(),
        }]
    );
}

#[tokio::test]
async fn sequential_mode_reports_no_parallel_fallback() {
    let server = start_server(|_method, _url, _headers, _body| MockHttpResponse::empty(200));
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "not-parallel".to_string(),
            steps: vec![Step {
                on_success: vec![OnAction {
                    name: "stop".to_string(),
                    type_: Some(ActionType::End),
                    ..OnAction::default()
                }],
                ..http_step("s1", Vec::new())
            }],
            ..Workflow::default()
        }],
    );

    let engine = new_test_engine(&server.base_url, spec);
    let result = engine
        .execute_collect("not-parallel", BTreeMap::new())
        .await;
    if let Err(err) = &result.outputs {
        panic!("expected success, got: {err}");
    }
    assert_eq!(sequential_fallbacks(&result), Vec::new());
}

#[tokio::test]
async fn execute_parallel_fallback_on_subworkflow() {
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let paths_ref = Arc::clone(&paths);
    let server = start_server(move |_method, url, _headers, _body| {
        match paths_ref.lock() {
            Ok(mut guard) => guard.push(url.clone()),
            Err(_) => panic!("capturing path"),
        }
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![
            Workflow {
                workflow_id: "parent".to_string(),
                steps: vec![
                    Step {
                        step_id: "call-child".to_string(),
                        target: Some(StepTarget::WorkflowId("child".to_string())),
                        ..Step::default()
                    },
                    Step {
                        step_id: "after".to_string(),
                        target: Some(StepTarget::OperationPath(
                            "{$sourceDescriptions.test.url}#/paths/~1after/get".to_string(),
                        )),
                        success_criteria: success_200(),
                        ..Step::default()
                    },
                ],
                ..Workflow::default()
            },
            Workflow {
                workflow_id: "child".to_string(),
                steps: vec![Step {
                    step_id: "child-step".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1child/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                }],
                ..Workflow::default()
            },
        ],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("parent", BTreeMap::new()).await;
    if let Err(err) = &result.outputs {
        panic!("expected success, got: {err}");
    }

    let observed = match paths.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading paths"),
    };
    assert_eq!(observed, vec!["/child".to_string(), "/after".to_string()]);
    // Only the parent falls back; the action-free child runs in levels.
    assert_eq!(
        sequential_fallbacks(&result),
        vec![SequentialFallback {
            workflow_id: "parent".to_string(),
            reason: SequentialFallbackReason::SubWorkflowStep,
            step_id: "call-child".to_string(),
            message: "workflow \"parent\" runs sequentially because step \"call-child\" calls workflow \"child\"".to_string(),
        }]
    );
}

#[tokio::test]
async fn execute_parallel_retries_a_failed_step_inside_its_level() {
    // "slow" holds its response until "flaky" has been retried. Had the level
    // fallen back to sequential execution, "flaky" could not start before
    // "slow" answered, and the wait would time out instead.
    let retried = Arc::new((Mutex::new(false), Condvar::new()));
    let released_by_retry = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let (retried_ref, released_ref, hits_ref) = (
        Arc::clone(&retried),
        Arc::clone(&released_by_retry),
        Arc::clone(&hits),
    );
    let server = start_server_concurrent(move |_method, url, _headers, _body| {
        let count = count_request(&hits_ref, &url);
        let (seen, signal) = &*retried_ref;
        if url == "/slow" {
            let guard = seen.lock().unwrap_or_else(PoisonError::into_inner);
            let (guard, _) = signal
                .wait_timeout_while(guard, Duration::from_secs(5), |seen| !*seen)
                .unwrap_or_else(PoisonError::into_inner);
            released_ref.store(*guard, Ordering::SeqCst);
            return MockHttpResponse::json(200, r#"{"step":"slow"}"#);
        }
        if count == 1 {
            return MockHttpResponse::empty(503);
        }
        *seen.lock().unwrap_or_else(PoisonError::into_inner) = true;
        signal.notify_all();
        MockHttpResponse::json(200, r#"{"step":"flaky"}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "retry-in-level".to_string(),
            steps: vec![
                http_step("slow", Vec::new()),
                Step {
                    outputs: BTreeMap::from([(
                        "step".to_string(),
                        "$response.body#/step".to_string().into(),
                    )]),
                    ..http_step("flaky", vec![retry_on_503(1)])
                },
            ],
            outputs: BTreeMap::from([(
                "answeredBy".to_string(),
                "$steps.flaky.outputs.step".to_string().into(),
            )]),
            ..Workflow::default()
        }],
    );
    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("retry-in-level", BTreeMap::new())
        .await;
    let outputs = match &result.outputs {
        Ok(outputs) => outputs,
        Err(err) => panic!("expected the retry to succeed, got: {err}"),
    };

    assert_eq!(outputs.get("answeredBy"), Some(&json!("flaky")));
    assert!(
        released_by_retry.load(Ordering::SeqCst),
        "\"flaky\" must be retried while \"slow\" is still in flight"
    );
    assert_eq!(
        request_counts(&hits),
        BTreeMap::from([("/flaky".to_string(), 2), ("/slow".to_string(), 1)])
    );
    assert_eq!(sequential_fallbacks(&result), Vec::new());
}

#[tokio::test]
async fn execute_parallel_retry_exhausts_its_budget_and_still_records_later_siblings() {
    let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let hits_ref = Arc::clone(&hits);
    let server = start_server_concurrent(move |_method, url, _headers, _body| {
        count_request(&hits_ref, &url);
        if url == "/broken" {
            MockHttpResponse::empty(503)
        } else {
            MockHttpResponse::json(200, r#"{"ok":true}"#)
        }
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "exhaust".to_string(),
            steps: vec![
                http_step("broken", vec![retry_on_503(2)]),
                http_step("sibling", Vec::new()),
            ],
            ..Workflow::default()
        }],
    );
    let observer = Arc::new(TestObserver::default());
    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .trace(true)
        .observer(Arc::clone(&observer) as Arc<dyn ExecutionObserver>)
        .build()
    {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("exhaust", BTreeMap::new()).await;
    let err = match &result.outputs {
        Ok(outputs) => panic!("expected the retry budget to run out, got: {outputs:?}"),
        Err(err) => err,
    };

    assert_eq!(err.kind, RuntimeErrorKind::RetryLimitExceeded);
    assert_eq!(err.message, "step broken: max retries (2) exceeded; last attempt: success criteria not met (status=503, body=)");
    assert_eq!(
        request_counts(&hits),
        BTreeMap::from([("/broken".to_string(), 3), ("/sibling".to_string(), 1)])
    );

    // "sibling" ran in the same level as "broken", so its request is on the
    // record even though "broken" is the step that ended the workflow.
    let trace = result
        .trace_steps()
        .into_iter()
        .map(|record| {
            (
                record.step_id.as_str(),
                record.attempt,
                record.decision.path.clone(),
                record.error.as_deref(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        trace,
        vec![
            ("broken", 1, TraceDecisionPath::Retry, None),
            ("broken", 2, TraceDecisionPath::Retry, None),
            (
                "broken",
                3,
                TraceDecisionPath::Error,
                Some("step broken: max retries (2) exceeded; last attempt: success criteria not met (status=503, body=)")
            ),
            ("sibling", 1, TraceDecisionPath::Next, None),
        ]
    );
    let events = observer.events();
    assert!(events.contains(&"StepCompleted:sibling:true".to_string()));
    assert_eq!(
        events.last().map(String::as_str),
        Some("WorkflowCompleted:exhaust:error")
    );
}

#[tokio::test]
async fn execute_parallel_routes_a_failure_after_the_outputs_its_criteria_read() {
    // "consumer" inherits a workflow-level retry whose criterion reads
    // "probe"'s outputs. Routed in the same level as "probe", the criterion
    // would see no output and the failure would end the workflow.
    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let (order_ref, hits_ref) = (Arc::clone(&order), Arc::clone(&hits));
    let server = start_server_concurrent(move |_method, url, _headers, _body| {
        let count = count_request(&hits_ref, &url);
        if url == "/probe" {
            thread::sleep(Duration::from_millis(50));
        }
        order_ref
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url.clone());
        match (url.as_str(), count) {
            ("/probe", _) => MockHttpResponse::json(200, r#"{"retryable":true}"#),
            (_, 1) => MockHttpResponse::empty(503),
            _ => MockHttpResponse::json(200, r#"{"ok":true}"#),
        }
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "routing-dependency".to_string(),
            steps: vec![
                Step {
                    outputs: BTreeMap::from([(
                        "retryable".to_string(),
                        "$response.body#/retryable".to_string().into(),
                    )]),
                    ..http_step("probe", vec![retry_on_503(1)])
                },
                http_step("consumer", Vec::new()),
            ],
            failure_actions: vec![OnAction {
                name: "retry-when-probe-allows".to_string(),
                type_: Some(ActionType::Retry),
                criteria: vec![SuccessCriterion {
                    condition: "$steps.probe.outputs.retryable == true".to_string(),
                    ..SuccessCriterion::default()
                }],
                ..OnAction::default()
            }],
            ..Workflow::default()
        }],
    );
    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("routing-dependency", BTreeMap::new())
        .await;
    if let Err(err) = &result.outputs {
        panic!("expected the inherited retry to apply, got: {err}");
    }

    assert_eq!(
        *order.lock().unwrap_or_else(PoisonError::into_inner),
        vec!["/probe", "/consumer", "/consumer"]
    );
    assert_eq!(sequential_fallbacks(&result), Vec::new());
}

#[tokio::test]
async fn execute_parallel_accepts_routing_criteria_that_read_the_routed_step() {
    // Both steps inherit a retry whose criterion reads "b". A step's routing
    // never sees its own outputs, so "b" gets no edge to itself: the workflow
    // runs in levels rather than failing as a dependency cycle.
    let spec = make_spec(vec![Workflow {
        workflow_id: "inherited".to_string(),
        steps: vec![http_step("a", Vec::new()), http_step("b", Vec::new())],
        failure_actions: vec![OnAction {
            name: "retry-when-b-allows".to_string(),
            type_: Some(ActionType::Retry),
            criteria: vec![SuccessCriterion {
                condition: "$steps.b.outputs.retryable == true".to_string(),
                ..SuccessCriterion::default()
            }],
            ..OnAction::default()
        }],
        ..Workflow::default()
    }]);
    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .dry_run(true)
        .build()
    {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("inherited", BTreeMap::new()).await;
    if let Err(err) = &result.outputs {
        panic!("expected the dry run to succeed, got: {err}");
    }

    // "a" routes through a criterion that reads "b", so "b" runs a level earlier.
    let planned = result
        .dry_run_requests()
        .iter()
        .map(|request| request.step_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(planned, vec!["b", "a"]);
    assert_eq!(sequential_fallbacks(&result), Vec::new());
}

#[tokio::test]
async fn execute_parallel_keeps_retry_references_sequential() {
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let (paths_ref, hits_ref) = (Arc::clone(&paths), Arc::clone(&hits));
    let server = start_server(move |_method, url, _headers, _body| {
        let count = count_request(&hits_ref, &url);
        paths_ref
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url.clone());
        if url == "/fetch" && count == 1 {
            MockHttpResponse::empty(401)
        } else {
            MockHttpResponse::json(200, r#"{"ok":true}"#)
        }
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "reauthenticate".to_string(),
            steps: vec![
                http_step("login", Vec::new()),
                http_step(
                    "fetch",
                    vec![OnAction {
                        name: "login-again".to_string(),
                        type_: Some(ActionType::Retry),
                        step_id: "login".to_string(),
                        criteria: vec![SuccessCriterion {
                            condition: "$statusCode == 401".to_string(),
                            ..SuccessCriterion::default()
                        }],
                        ..OnAction::default()
                    }],
                ),
            ],
            ..Workflow::default()
        }],
    );
    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("reauthenticate", BTreeMap::new())
        .await;
    if let Err(err) = &result.outputs {
        panic!("expected the recovery retry to succeed, got: {err}");
    }

    assert_eq!(
        *paths.lock().unwrap_or_else(PoisonError::into_inner),
        vec!["/login", "/fetch", "/login", "/fetch"]
    );
    assert_eq!(
        sequential_fallbacks(&result),
        vec![SequentialFallback {
            workflow_id: "reauthenticate".to_string(),
            reason: SequentialFallbackReason::RetryReference,
            step_id: "fetch".to_string(),
            message: "workflow \"reauthenticate\" runs sequentially because step \"fetch\" has an onFailure action of type \"retry\" with a stepId, which runs another step before retrying".to_string(),
        }]
    );
}

#[tokio::test]
async fn execute_step_reports_that_parallel_mode_does_not_apply() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "single".to_string(),
            steps: vec![http_step("a", Vec::new()), http_step("b", Vec::new())],
            ..Workflow::default()
        }],
    );
    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_step("single", "b", BTreeMap::new(), false)
        .collect()
        .await;
    if let Err(err) = &result.outputs {
        panic!("expected the selected step to succeed, got: {err}");
    }

    assert_eq!(
        sequential_fallbacks(&result),
        vec![SequentialFallback {
            workflow_id: "single".to_string(),
            reason: SequentialFallbackReason::SingleStep,
            step_id: "b".to_string(),
            message: "workflow \"single\" runs sequentially because step \"b\" was selected for single-step execution, which runs one step at a time".to_string(),
        }]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn execute_parallel_reports_an_attached_debugger() {
    let spec = make_spec(vec![Workflow {
        workflow_id: "debugged".to_string(),
        steps: vec![http_step("a", Vec::new()), http_step("b", Vec::new())],
        ..Workflow::default()
    }]);
    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .dry_run(true)
        .debug_controller(Arc::new(DebugController::new()))
        .build()
    {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("debugged", BTreeMap::new()).await;
    if let Err(err) = &result.outputs {
        panic!("expected the dry run to succeed, got: {err}");
    }

    assert_eq!(
        sequential_fallbacks(&result),
        vec![SequentialFallback {
            workflow_id: "debugged".to_string(),
            reason: SequentialFallbackReason::Debugger,
            step_id: String::new(),
            message:
                "workflow \"debugged\" runs sequentially because a debug controller is attached"
                    .to_string(),
        }]
    );
}

#[tokio::test]
async fn execute_parallel_step_failure() {
    let server = start_server(|_method, url, _headers, _body| match url.as_str() {
        "/ok" => MockHttpResponse::json(200, r#"{"ok":true}"#),
        "/fail" => MockHttpResponse::json(500, r#"{"error":"boom"}"#),
        _ => MockHttpResponse::empty(404),
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "parallel-fail".to_string(),
            steps: vec![
                Step {
                    step_id: "ok".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1ok/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "fail".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1fail/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("parallel-fail", BTreeMap::new())
        .await
        .outputs;
    let err = match result {
        Ok(_) => panic!("expected failure"),
        Err(err) => err,
    };
    assert!(err.message.contains("step fail"));
}

#[tokio::test]
async fn execute_parallel_outputs_preserved_and_diamond_dependency() {
    let request_order = Arc::new(Mutex::new(Vec::<String>::new()));
    let request_order_ref = Arc::clone(&request_order);
    let server = start_server(move |_method, url, _headers, _body| {
        match request_order_ref.lock() {
            Ok(mut guard) => guard.push(url.clone()),
            Err(_) => panic!("capturing request order"),
        }
        match url.as_str() {
            "/a" => MockHttpResponse::json(200, r#"{"val":"alpha"}"#),
            "/b?x=alpha" => MockHttpResponse::json(200, r#"{"val":"beta"}"#),
            "/c?x=alpha" => MockHttpResponse::json(200, r#"{"val":"gamma"}"#),
            "/d?y=beta&z=gamma" => MockHttpResponse::json(200, r#"{"ok":true}"#),
            _ => MockHttpResponse::json(200, r#"{"val":"unknown"}"#),
        }
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "diamond".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    outputs: BTreeMap::from([(
                        "x".to_string(),
                        "$response.body#/val".to_string().into(),
                    )]),
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    parameters: vec![arazzo_spec::Parameter {
                        name: "x".to_string(),
                        in_: Some(ParamLocation::Query),
                        value: serde_yaml_ng::Value::String("$steps.a.outputs.x".to_string())
                            .into(),
                        ..arazzo_spec::Parameter::default()
                    }],
                    success_criteria: success_200(),
                    outputs: BTreeMap::from([(
                        "y".to_string(),
                        "$response.body#/val".to_string().into(),
                    )]),
                    ..Step::default()
                },
                Step {
                    step_id: "c".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1c/get".to_string(),
                    )),
                    parameters: vec![arazzo_spec::Parameter {
                        name: "x".to_string(),
                        in_: Some(ParamLocation::Query),
                        value: serde_yaml_ng::Value::String("$steps.a.outputs.x".to_string())
                            .into(),
                        ..arazzo_spec::Parameter::default()
                    }],
                    success_criteria: success_200(),
                    outputs: BTreeMap::from([(
                        "z".to_string(),
                        "$response.body#/val".to_string().into(),
                    )]),
                    ..Step::default()
                },
                Step {
                    step_id: "d".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1d/get".to_string(),
                    )),
                    parameters: vec![
                        arazzo_spec::Parameter {
                            name: "y".to_string(),
                            in_: Some(ParamLocation::Query),
                            value: serde_yaml_ng::Value::String("$steps.b.outputs.y".to_string())
                                .into(),
                            ..arazzo_spec::Parameter::default()
                        },
                        arazzo_spec::Parameter {
                            name: "z".to_string(),
                            in_: Some(ParamLocation::Query),
                            value: serde_yaml_ng::Value::String("$steps.c.outputs.z".to_string())
                                .into(),
                            ..arazzo_spec::Parameter::default()
                        },
                    ],
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            outputs: BTreeMap::from([
                ("a_val".to_string(), "$steps.a.outputs.x".to_string().into()),
                ("b_val".to_string(), "$steps.b.outputs.y".to_string().into()),
                ("c_val".to_string(), "$steps.c.outputs.z".to_string().into()),
            ]),
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).parallel(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine
        .execute_collect("diamond", BTreeMap::new())
        .await
        .outputs;
    let outputs = match result {
        Ok(outputs) => outputs,
        Err(err) => panic!("expected success, got: {err}"),
    };
    assert_eq!(outputs.get("a_val"), Some(&json!("alpha")));
    assert_eq!(outputs.get("b_val"), Some(&json!("beta")));
    assert_eq!(outputs.get("c_val"), Some(&json!("gamma")));

    let order = match request_order.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading request order"),
    };
    assert_eq!(order.len(), 4);
    assert_eq!(order[0], "/a".to_string());
    assert!(order[1] == "/b?x=alpha" || order[1] == "/c?x=alpha");
    assert!(order[2] == "/b?x=alpha" || order[2] == "/c?x=alpha");
    assert_ne!(order[1], order[2]);
    assert_eq!(order[3], "/d?y=beta&z=gamma".to_string());
}

// ── Trace hook tests ────────────────────────────────────────────────

#[tokio::test]
async fn trace_hook_invoked_and_captures_fields() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![
                Step {
                    step_id: "s1".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "s2".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let hook = Arc::new(TestTraceHook::default());
    let engine = match common::fixture_engine_builder(spec)
        .trace_hook(Arc::clone(&hook) as Arc<dyn TraceHook>)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("wf", BTreeMap::new()).await;
    if let Err(err) = &exec_result.outputs {
        panic!("expected success, got: {err}");
    }

    let before = match hook.before_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading before events"),
    };
    let after = match hook.after_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading after events"),
    };
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), 2);
    assert_eq!(before[0].step_id, "s1".to_string());
    assert_eq!(before[1].step_id, "s2".to_string());
    assert_eq!(after[0].status_code, 200);
    assert!(after[0].duration > Duration::from_nanos(0));

    let events = exec_result.execution_events();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].seq, 1);
    assert_eq!(events[1].seq, 2);
    assert_eq!(events[2].seq, 3);
    assert_eq!(events[3].seq, 4);
    assert_eq!(events[0].kind, ExecutionEventKind::BeforeStep);
    assert_eq!(events[1].kind, ExecutionEventKind::AfterStep);
    assert_eq!(events[2].kind, ExecutionEventKind::BeforeStep);
    assert_eq!(events[3].kind, ExecutionEventKind::AfterStep);
    assert_eq!(events[0].step_id, "s1".to_string());
    assert_eq!(events[3].step_id, "s2".to_string());
}

#[tokio::test]
async fn trace_hook_workflow_id_subworkflow_and_error_capture() {
    let server = start_server(|_method, url, _headers, _body| match url.as_str() {
        "/api" => MockHttpResponse::json(200, r#"{"ok":true}"#),
        "/fail" => MockHttpResponse::json(500, r#"{"error":"fail"}"#),
        _ => MockHttpResponse::json(200, "{}"),
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![
            Workflow {
                workflow_id: "parent".to_string(),
                steps: vec![Step {
                    step_id: "call-child".to_string(),
                    target: Some(StepTarget::WorkflowId("child".to_string())),
                    ..Step::default()
                }],
                ..Workflow::default()
            },
            Workflow {
                workflow_id: "child".to_string(),
                steps: vec![
                    Step {
                        step_id: "s1".to_string(),
                        target: Some(StepTarget::OperationPath(
                            "{$sourceDescriptions.test.url}#/paths/~1api/get".to_string(),
                        )),
                        success_criteria: success_200(),
                        ..Step::default()
                    },
                    Step {
                        step_id: "s2".to_string(),
                        target: Some(StepTarget::OperationPath(
                            "{$sourceDescriptions.test.url}#/paths/~1fail/get".to_string(),
                        )),
                        success_criteria: success_200(),
                        ..Step::default()
                    },
                ],
                ..Workflow::default()
            },
        ],
    );

    let hook = Arc::new(TestTraceHook::default());
    let engine = match common::fixture_engine_builder(spec)
        .trace_hook(Arc::clone(&hook) as Arc<dyn TraceHook>)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    if engine
        .execute_collect("parent", BTreeMap::new())
        .await
        .outputs
        .is_err()
    {
        // Intentional: test validates emitted hook events even on execution failure.
    }

    let before = match hook.before_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading before events"),
    };
    let after = match hook.after_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading after events"),
    };
    assert!(!before.is_empty());
    assert_eq!(before[0].workflow_id, "parent".to_string());
    assert_eq!(before[0].workflow_id_ref, "child".to_string());
    assert!(before
        .iter()
        .any(|ev| ev.operation_path == "{$sourceDescriptions.test.url}#/paths/~1api/get"));
    assert!(after.iter().any(|ev| ev.status_code == 500));
}

#[tokio::test]
async fn trace_hook_parallel_events_are_deterministic() {
    let server = start_server_concurrent(|_method, url, _headers, _body| {
        match url.as_str() {
            "/slow" => thread::sleep(Duration::from_millis(60)),
            "/fast" => thread::sleep(Duration::from_millis(5)),
            "/mid" => thread::sleep(Duration::from_millis(20)),
            _ => {}
        }
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![
                Step {
                    step_id: "s1".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1slow/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "s2".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1fast/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "s3".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1mid/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let hook = Arc::new(TestTraceHook::default());
    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .trace_hook(Arc::clone(&hook) as Arc<dyn TraceHook>)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    if let Err(err) = engine.execute_collect("wf", BTreeMap::new()).await.outputs {
        panic!("expected success, got: {err}");
    }

    let before = match hook.before_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading before events"),
    };
    let after = match hook.after_events.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => panic!("reading after events"),
    };
    assert_eq!(
        before
            .iter()
            .map(|ev| ev.step_id.clone())
            .collect::<Vec<_>>(),
        vec!["s1".to_string(), "s2".to_string(), "s3".to_string()]
    );
    assert_eq!(
        after
            .iter()
            .map(|ev| ev.step_id.clone())
            .collect::<Vec<_>>(),
        vec!["s1".to_string(), "s2".to_string(), "s3".to_string()]
    );
}

#[tokio::test]
async fn trace_records_sequential_include_request_response_criteria_decision() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true,"value":7}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![Step {
                step_id: "s1".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1ok/get".to_string(),
                )),
                success_criteria: success_200(),
                outputs: BTreeMap::from([(
                    "value".to_string(),
                    "$response.body#/value".to_string().into(),
                )]),
                ..Step::default()
            }],
            outputs: BTreeMap::from([(
                "value".to_string(),
                "$steps.s1.outputs.value".to_string().into(),
            )]),
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).trace(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("wf", BTreeMap::new()).await;
    let trace = exec_result.trace_steps();
    let outputs = match &exec_result.outputs {
        Ok(outputs) => outputs,
        Err(err) => panic!("expected success, got: {err}"),
    };
    assert_eq!(outputs.get("value"), Some(&json!(7)));
    assert_eq!(trace.len(), 1);
    let record = &trace[0];
    assert_eq!(record.seq, 1);
    assert_eq!(record.workflow_id, "wf");
    assert_eq!(record.step_id, "s1");
    assert_eq!(record.attempt, 1);
    assert_eq!(record.kind, "http");
    assert_eq!(
        record.operation_path,
        "{$sourceDescriptions.test.url}#/paths/~1ok/get"
    );
    assert_eq!(record.decision.path, TraceDecisionPath::Next);
    assert_eq!(
        record
            .request
            .as_ref()
            .map(|request| request.method.as_str()),
        Some("GET")
    );
    assert!(record
        .request
        .as_ref()
        .map(|request| request.url.contains("/ok"))
        .unwrap_or(false));
    assert_eq!(
        record
            .response
            .as_ref()
            .map(|response| response.status_code),
        Some(200)
    );
    assert_eq!(record.criteria.len(), 1);
    assert!(record.criteria[0].result);
    assert_eq!(record.outputs.get("value"), Some(&json!(7)));
    assert_eq!(record.error, None);
}

#[tokio::test]
async fn trace_records_retry_attempts_increment() {
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_clone = Arc::clone(&calls);
    let server = start_server(move |_method, _url, _headers, _body| {
        let attempt = calls_clone.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            MockHttpResponse::empty(429)
        } else {
            MockHttpResponse::json(200, r#"{"ok":true}"#)
        }
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![Step {
                step_id: "retry-step".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1retry/get".to_string(),
                )),
                success_criteria: success_200(),
                on_failure: vec![OnAction {
                    type_: Some(ActionType::Retry),
                    retry_limit: Some(2),
                    ..OnAction::default()
                }],
                ..Step::default()
            }],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec).trace(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("wf", BTreeMap::new()).await;
    if let Err(err) = exec_result.outputs {
        panic!("expected success, got: {err}");
    }

    let trace = exec_result.trace_steps();
    assert_eq!(trace.len(), 2);
    assert_eq!(trace[0].seq, 1);
    assert_eq!(trace[1].seq, 2);
    assert_eq!(trace[0].attempt, 1);
    assert_eq!(trace[1].attempt, 2);
    assert_eq!(trace[0].decision.path, TraceDecisionPath::Retry);
    assert_eq!(
        trace[0]
            .response
            .as_ref()
            .map(|response| response.status_code),
        Some(429)
    );
    assert_eq!(trace[1].decision.path, TraceDecisionPath::Next);
    assert_eq!(
        trace[1]
            .response
            .as_ref()
            .map(|response| response.status_code),
        Some(200)
    );
}

#[tokio::test]
async fn trace_records_capture_step_error() {
    let spec = make_spec(vec![Workflow {
        workflow_id: "wf".to_string(),
        steps: vec![Step {
            step_id: "broken".to_string(),
            target: Some(StepTarget::OperationPath("http://[::1".to_string())),
            success_criteria: success_200(),
            ..Step::default()
        }],
        ..Workflow::default()
    }]);

    let engine = match common::fixture_engine_builder(spec).trace(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("wf", BTreeMap::new()).await;
    let trace = exec_result.trace_steps();
    assert!(exec_result.outputs.is_err());
    assert_eq!(trace.len(), 1);
    assert_eq!(trace[0].step_id, "broken");
    assert_eq!(trace[0].decision.path, TraceDecisionPath::Error);
    assert!(trace[0].error.is_some());
    assert_eq!(trace[0].request, None);
    assert_eq!(trace[0].response, None);
}

#[tokio::test]
async fn trace_records_subworkflow_parent_and_child_workflow_ids() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![
            Workflow {
                workflow_id: "parent".to_string(),
                steps: vec![Step {
                    step_id: "call-child".to_string(),
                    target: Some(StepTarget::WorkflowId("child".to_string())),
                    ..Step::default()
                }],
                ..Workflow::default()
            },
            Workflow {
                workflow_id: "child".to_string(),
                steps: vec![Step {
                    step_id: "child-step".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1child/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                }],
                ..Workflow::default()
            },
        ],
    );

    let engine = match common::fixture_engine_builder(spec).trace(true).build() {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("parent", BTreeMap::new()).await;
    if let Err(err) = exec_result.outputs {
        panic!("expected success, got: {err}");
    }

    let trace = exec_result.trace_steps();
    assert_eq!(trace.len(), 2);

    let parent_record = match trace.iter().find(|record| record.step_id == "call-child") {
        Some(record) => record,
        None => panic!("missing parent trace record"),
    };
    assert_eq!(parent_record.workflow_id, "parent");
    assert_eq!(parent_record.kind, "workflow");
    assert_eq!(parent_record.workflow_id_ref, "child");
    assert_eq!(parent_record.request, None);
    assert_eq!(parent_record.response, None);
    assert_eq!(parent_record.decision.path, TraceDecisionPath::Next);

    let child_record = match trace.iter().find(|record| record.step_id == "child-step") {
        Some(record) => record,
        None => panic!("missing child trace record"),
    };
    assert_eq!(child_record.workflow_id, "child");
    assert_eq!(child_record.kind, "http");
    assert_eq!(child_record.attempt, 1);
    assert_eq!(child_record.decision.path, TraceDecisionPath::Next);
    assert_eq!(
        child_record
            .response
            .as_ref()
            .map(|response| response.status_code),
        Some(200)
    );
}

#[tokio::test]
async fn trace_records_parallel_order_is_deterministic_by_seq() {
    let server = start_server_concurrent(|_method, url, _headers, _body| {
        match url.as_str() {
            "/slow" => thread::sleep(Duration::from_millis(60)),
            "/fast" => thread::sleep(Duration::from_millis(5)),
            "/mid" => thread::sleep(Duration::from_millis(20)),
            _ => {}
        }
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });

    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![
                Step {
                    step_id: "s1".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1slow/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "s2".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1fast/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "s3".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1mid/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );

    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .trace(true)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };
    let exec_result = engine.execute_collect("wf", BTreeMap::new()).await;
    if let Err(err) = exec_result.outputs {
        panic!("expected success, got: {err}");
    }

    let trace = exec_result.trace_steps();
    assert_eq!(trace.len(), 3);
    assert_eq!(trace[0].seq, 1);
    assert_eq!(trace[1].seq, 2);
    assert_eq!(trace[2].seq, 3);
    assert_eq!(trace[0].step_id, "s1");
    assert_eq!(trace[1].step_id, "s2");
    assert_eq!(trace[2].step_id, "s3");
    assert_eq!(trace[0].decision.path, TraceDecisionPath::Next);
    assert_eq!(trace[1].decision.path, TraceDecisionPath::Next);
    assert_eq!(trace[2].decision.path, TraceDecisionPath::Next);
    assert_eq!(trace[0].attempt, 1);
    assert_eq!(trace[1].attempt, 1);
    assert_eq!(trace[2].attempt, 1);
}

/// One token per step lifecycle record, in stream order.
#[allow(unreachable_patterns)]
fn lifecycle_tokens(events: &[EngineEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::Execution(event) => {
                let kind = match event.kind {
                    ExecutionEventKind::BeforeStep => "before",
                    ExecutionEventKind::AfterStep => "after",
                    _ => "other",
                };
                Some(format!("{kind}:{}", event.step_id))
            }
            EngineEvent::TraceStep(record) => Some(format!(
                "trace:{}#{}:{:?}",
                record.step_id, record.attempt, record.decision.path
            )),
            EngineEvent::Observer(ObserverEvent::RetryScheduled {
                step_id,
                attempt,
                max_attempts,
                ..
            }) => Some(format!("retry:{step_id}:{attempt}/{max_attempts}")),
            _ => None,
        })
        .collect()
}

/// Stream of `run_parallel_retry_level`: step index order, each step's
/// attempts together, in the order sequential execution records them.
const RETRY_LEVEL_TOKENS: [&str; 21] = [
    "before:s1",
    "before:s2",
    "before:s3",
    "after:s1",
    "trace:s1#1:Retry",
    "retry:s1:1/2",
    "before:s1",
    "after:s1",
    "trace:s1#2:Next",
    "after:s2",
    "trace:s2#1:Next",
    "after:s3",
    "trace:s3#1:Retry",
    "retry:s3:1/3",
    "before:s3",
    "after:s3",
    "trace:s3#2:Retry",
    "retry:s3:2/3",
    "before:s3",
    "after:s3",
    "trace:s3#3:Next",
];

/// One level of three steps: "s1" fails once, "s2" never, "s3" twice. Each
/// answers after its `delays_ms` entry. Returns the spec that ran, which names
/// the server's address, alongside the result.
async fn run_parallel_retry_level(delays_ms: [u64; 3]) -> (ArazzoSpec, ExecutionResult) {
    let hits = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let hits_ref = Arc::clone(&hits);
    let server = start_server_concurrent(move |_method, url, _headers, _body| {
        let count = count_request(&hits_ref, &url);
        let (delay_ms, failures) = match url.as_str() {
            "/s1" => (delays_ms[0], 1),
            "/s2" => (delays_ms[1], 0),
            _ => (delays_ms[2], 2),
        };
        thread::sleep(Duration::from_millis(delay_ms));
        if count <= failures {
            MockHttpResponse::empty(503)
        } else {
            MockHttpResponse::json(200, r#"{"ok":true}"#)
        }
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "retry-order".to_string(),
            steps: vec![
                http_step("s1", vec![retry_on_503(2)]),
                http_step("s2", vec![retry_on_503(2)]),
                http_step("s3", vec![retry_on_503(3)]),
            ],
            ..Workflow::default()
        }],
    );
    let engine = match common::fixture_engine_builder(spec.clone())
        .parallel(true)
        .trace(true)
        .build()
    {
        Ok(engine) => engine,
        Err(err) => panic!("building engine: {err}"),
    };
    let result = engine.execute_collect("retry-order", BTreeMap::new()).await;
    (spec, result)
}

#[tokio::test]
async fn trace_records_parallel_retries_in_step_order_whatever_finishes_first() {
    // The step that fails first also finishes first in one run and last in the other.
    for delays_ms in [[60, 5, 20], [5, 20, 60]] {
        let (_, result) = run_parallel_retry_level(delays_ms).await;
        if let Err(err) = &result.outputs {
            panic!("expected every retry to succeed with delays {delays_ms:?}, got: {err}");
        }
        assert_eq!(
            lifecycle_tokens(&result.events),
            RETRY_LEVEL_TOKENS,
            "stream order with delays {delays_ms:?}"
        );
        let trace_seqs = result
            .trace_steps()
            .iter()
            .map(|record| record.seq)
            .collect::<Vec<_>>();
        assert_eq!(trace_seqs, (1..=6).collect::<Vec<u64>>());
        let event_seqs = result
            .execution_events()
            .iter()
            .map(|event| event.seq)
            .collect::<Vec<_>>();
        assert_eq!(event_seqs, (1..=12).collect::<Vec<u64>>());
    }
}

#[tokio::test]
async fn parallel_retry_trace_replays_to_the_same_stream() {
    let (spec, recorded) = run_parallel_retry_level([60, 5, 20]).await;
    if let Err(err) = &recorded.outputs {
        panic!("expected the recorded run to succeed, got: {err}");
    }
    let steps = recorded.trace_steps().into_iter().cloned().collect();

    // The recording server is gone, so every response must come from the trace.
    let engine = match common::fixture_engine_builder(spec)
        .parallel(true)
        .trace(true)
        .replay_trace_steps(steps)
        .build()
    {
        Ok(engine) => engine,
        Err(err) => panic!("building replay engine: {err}"),
    };
    let replayed = engine.execute_collect("retry-order", BTreeMap::new()).await;
    if let Err(err) = &replayed.outputs {
        panic!("expected the replay to succeed, got: {err}");
    }
    assert_eq!(lifecycle_tokens(&replayed.events), RETRY_LEVEL_TOKENS);
}

// ── Observer tests ──────────────────────────────────────────────────

#[tokio::test]
async fn observer_receives_full_event_sequence() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![Step {
                step_id: "s1".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1test/get".to_string(),
                )),
                success_criteria: success_200(),
                ..Step::default()
            }],
            ..Workflow::default()
        }],
    );
    let observer = Arc::new(TestObserver::default());
    let engine = build_observer_engine(spec, Arc::clone(&observer) as Arc<dyn ExecutionObserver>);

    let result = engine.execute_collect("wf", BTreeMap::new()).await.outputs;
    assert!(result.is_ok(), "execution failed: {result:?}");

    let events = observer.events();
    assert!(events.contains(&"StepStarted:s1".to_string()));
    assert!(events.contains(&"RequestPrepared:s1:GET".to_string()));
    assert!(events.contains(&"RequestSent:s1:GET".to_string()));
    assert!(events.contains(&"CriterionEvaluated:s1:0:true".to_string()));
    assert!(events.contains(&"StepCompleted:s1:true".to_string()));
    assert!(events.contains(&"WorkflowCompleted:wf:ok".to_string()));

    // Verify ordering: StepStarted before RequestPrepared before StepCompleted
    let start_pos = find_event_pos(&events, "StepStarted:s1");
    let prep_pos = find_event_pos(&events, "RequestPrepared:s1:GET");
    let sent_pos = find_event_pos(&events, "RequestSent:s1:GET");
    let complete_pos = find_event_pos(&events, "StepCompleted:s1:true");
    let wf_pos = find_event_pos(&events, "WorkflowCompleted:wf:ok");
    assert!(start_pos < prep_pos);
    assert!(prep_pos < sent_pos);
    assert!(sent_pos < complete_pos);
    assert!(complete_pos < wf_pos);
}

#[tokio::test]
async fn observer_and_trace_hook_coexist() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![Step {
                step_id: "s1".to_string(),
                target: Some(StepTarget::OperationPath(
                    "{$sourceDescriptions.test.url}#/paths/~1test/get".to_string(),
                )),
                success_criteria: success_200(),
                ..Step::default()
            }],
            ..Workflow::default()
        }],
    );
    let observer = Arc::new(TestObserver::default());
    let trace_hook = Arc::new(TestTraceHook::default());
    let engine = match common::fixture_engine_builder(spec)
        .observer(Arc::clone(&observer) as Arc<dyn ExecutionObserver>)
        .trace_hook(Arc::clone(&trace_hook) as Arc<dyn TraceHook>)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };

    let result = engine.execute_collect("wf", BTreeMap::new()).await.outputs;
    assert!(result.is_ok());

    // Observer got events
    assert!(!observer.events().is_empty());
    // TraceHook also got events
    let before_count = match trace_hook.before_events.lock() {
        Ok(guard) => guard.len(),
        Err(_) => panic!("before_events lock poisoned"),
    };
    let after_count = match trace_hook.after_events.lock() {
        Ok(guard) => guard.len(),
        Err(_) => panic!("after_events lock poisoned"),
    };
    assert!(before_count > 0);
    assert!(after_count > 0);
}

#[tokio::test]
async fn observer_receives_dry_run_request_prepared() {
    let spec = make_spec(vec![Workflow {
        workflow_id: "wf".to_string(),
        steps: vec![Step {
            step_id: "s1".to_string(),
            target: Some(StepTarget::OperationPath(
                "{$sourceDescriptions.test.url}#/paths/~1test/get".to_string(),
            )),
            ..Step::default()
        }],
        ..Workflow::default()
    }]);
    let observer = Arc::new(TestObserver::default());
    let engine = match common::fixture_engine_builder(spec)
        .observer(Arc::clone(&observer) as Arc<dyn ExecutionObserver>)
        .dry_run(true)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };

    let result = engine.execute_collect("wf", BTreeMap::new()).await.outputs;
    assert!(result.is_ok());

    let events = observer.events();
    // In dry-run mode: RequestPrepared fires but NOT RequestSent
    assert!(events.contains(&"RequestPrepared:s1:GET".to_string()));
    assert!(!events.iter().any(|e| e.starts_with("RequestSent:")));
}

#[tokio::test]
async fn observer_no_events_without_observer() {
    let server = start_server(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec(vec![Workflow {
        workflow_id: "wf".to_string(),
        steps: vec![Step {
            step_id: "s1".to_string(),
            target: Some(StepTarget::OperationPath(
                "{$sourceDescriptions.test.url}#/paths/~1test/get".to_string(),
            )),
            success_criteria: success_200(),
            ..Step::default()
        }],
        ..Workflow::default()
    }]);
    // Build WITHOUT observer — verify no panics and existing behavior preserved
    let engine = new_test_engine(&server.base_url, spec);
    let result = engine.execute_collect("wf", BTreeMap::new()).await.outputs;
    assert!(result.is_ok());
}

#[tokio::test]
async fn observer_parallel_receives_events_for_all_steps() {
    let server = start_server_concurrent(|_method, _url, _headers, _body| {
        MockHttpResponse::json(200, r#"{"ok":true}"#)
    });
    let spec = make_spec_with_base(
        &server.base_url,
        vec![Workflow {
            workflow_id: "wf".to_string(),
            steps: vec![
                Step {
                    step_id: "a".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1a/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
                Step {
                    step_id: "b".to_string(),
                    target: Some(StepTarget::OperationPath(
                        "{$sourceDescriptions.test.url}#/paths/~1b/get".to_string(),
                    )),
                    success_criteria: success_200(),
                    ..Step::default()
                },
            ],
            ..Workflow::default()
        }],
    );
    let observer = Arc::new(TestObserver::default());
    let engine = match common::fixture_engine_builder(spec)
        .observer(Arc::clone(&observer) as Arc<dyn ExecutionObserver>)
        .parallel(true)
        .build()
    {
        Ok(e) => e,
        Err(err) => panic!("building engine: {err}"),
    };

    let result = engine.execute_collect("wf", BTreeMap::new()).await.outputs;
    assert!(result.is_ok(), "execution failed: {result:?}");

    let events = observer.events();
    // Both steps received StepStarted and StepCompleted
    assert!(events.contains(&"StepStarted:a".to_string()));
    assert!(events.contains(&"StepStarted:b".to_string()));
    assert!(events.contains(&"StepCompleted:a:true".to_string()));
    assert!(events.contains(&"StepCompleted:b:true".to_string()));
    assert!(events.contains(&"WorkflowCompleted:wf:ok".to_string()));
}
