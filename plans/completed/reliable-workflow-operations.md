---
status: decomposed
epic: ac-98704
created: 2026-12-11
---

# Reliable workflow operations

**Seed:** “orchestrate implementing the proposed revisions in the order recommended using right-sized agents with bounded testing. Follow AGENTS.md and our SDLC.md and summarize the outcome. Commit and push the resulting changes and restart the tkt serve instance”

## Outcome and non-goals

Deliver the fourteen recommendations from the December 11 project review on base 603995e. An operator can preview a particular workflow, execute it with trustworthy failure signals and reproduce it from a trace. Delivery checks exercise that same path. Keep document grammar, transport policy, trace format, successful JSON shapes and release targets stable. No new service, live API access, tag, publication or required VS Code installation.

## User-visible workflows and decisions

1. Protect execution. Reject unknown MCP run arguments and malformed input objects or booleans before lookup (R01). Preflight CLI trace, export and output-file destinations against each other and known local inputs and reject generate --output aliasing its --spec using the same identity rules (R03). Selected steps exhausting their budget fail with the existing iteration error (R04). Expose explicit boolean dryRun in VS Code with an opt-in preview snippet, reject invalid values and misplaced dry_run in DAP, retain live omission (R02). Parse run and test headers identically at the first separator and reject malformed flags without exposing values (R05).
2. Confirm selection. Opt-in test --require-tests fails an otherwise successful aggregate with zero cases, preserving existing suite failures and default behavior (R06). CLI show --spec selects one file. MCP describe and run take an exact loaded file label without opening the supplied label as a path. Missing and ambiguous matches still fail (R09). Align help with actual strictness, generation, schema and replay support (R13).
3. Keep the same results with less redundant work. Maintain dependency order and earliest ready index in suite planning (R07), move owned request rows into replay queues (R08), buffer trace and export JSON into same-directory temporary files with exclusive creation, flush, sync, close and rename, cleaning up only owned temporaries. Trace creates parents and export requires existing parents (R10). Retain live DAP events but drop duplicate runtime history (R11). Release the generator probe before typed parsing (R12).
4. Verify distribution (R14). Install extension dependencies from the lockfile. Exercise the packaged CLI build with an offline request plan and require exactly three nonempty named binaries before generating and verifying checksums.

## Decision-relevant facts and architecture

At the base, MCP and DAP handlers silently default some malformed controls to live execution. CLI run_export/paths.rs alone has the stronger destination check. The runtime engine owns iteration limits. CLI test_runner already owns suite ordering and reports. The adapter consumes observer events separately from runtime result history. Release jobs combine artifacts from a fixed matrix. Keep policy at those boundaries. Cargo enforces the acyclic direction from adapters and CLI into runtime, generator and model libraries. Review checks that protocol validation stays local and adapters use only published APIs. No new crate. CLI flags, MCP arguments, launch configuration, explicit error paths and private Unix trace files (0600 like exports) are the only intended external changes.

## Source layout

- ~ crates/arazzo-mcp/src/{handlers,tools,state}.rs and tests/mcp_integration.rs. + tests/run_arguments.rs verifies rejected controls. + tests/qualified_workflow.rs verifies loaded identity.
- ~ crates/arazzo-debug-adapter/src/dap/{handlers,session}.rs and vscode-arazzo-debug/{package.json,README.md} for launch and event capture.
- ~ crates/arazzo-cli/src/{main,cli,run,run_export,input_file,output_file,workflow_catalog,test_runner,trace}.rs, CLI Cargo.toml, Cargo.lock and tests/{cli_json_errors,cli_output_file}.rs.
- + CLI src/artifact_paths.rs takes over run_export/paths.rs for all destination identities. + src/header_options.rs owns flag decoding. + src/json_artifact.rs owns atomic serialization.
- ! CLI src/handlers.rs may delegate and shed logic only. Keep policy out of dispatch and the large integration suites.
- ~ crates/arazzo-runtime/src/runtime_core/{engine_impl,client,replay}.rs. + tests/selected_step_limit.rs verifies exhaustion. ~ crates/arazzo-generate/src/lib.rs for probe lifetime.
- ~ README.md, docs/architecture.md and .github/workflows/{ci,release}.yml for caller contracts and delivery.

## Verification and operational risks

Use hermetic negative controls, real CLI and stdio transcripts, filesystem sentinels, deterministic graph and replay fixtures, debugger events and generator output. Qualify performance by equivalence and bounded release measurements where feasible. No latency or RSS guarantee. Test complete and incomplete packaging locally. CI covers host differences. Strict controls may reject callers that previously relied on ignored arguments. File checks cannot prevent concurrent path replacement. Atomicity applies per artifact, without a transaction across outputs. Roll back individual changes in reverse dependency order if needed.

## System success condition

On the reviewed head, observe a qualified CLI selection and offline request plan, empty CI selection failure, rejected MCP controls without requests, a replay and debugger event sequence, and a packaging check accepting complete inputs and rejecting incomplete ones. Confirm pushed CI and the same managed tracker endpoint after restart.

The [epic verification record](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-98704) links the four reviewed deliveries and records the system checks, CI and tracker restart. The measured planner comparison covers only the ordering loop. The debugger checks cover protocol transcripts and extension configuration.

---

**Disposition:** Decomposed into [epic:ac-98704](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-98704) by direction to implement the reviewed revisions. Independent review clarified generator aliases and trace permissions.
