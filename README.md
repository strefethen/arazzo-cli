# arazzo-cli

[![CI](https://github.com/strefethen/arazzo-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/strefethen/arazzo-cli/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-1.88+-000000?logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

**Execute multi-step API workflows from a YAML spec — no code generation, no glue scripts.**

arazzo-cli is a standalone executor for [Arazzo](https://spec.openapis.org/arazzo/latest.html), the OpenAPI Initiative's spec for describing sequences of API calls as declarative workflows. Define your steps, parameters, success criteria, and control flow in YAML or JSON, then run them directly from the command line or step through YAML workflows in VS Code. It targets Arazzo 1.1.0 with [documented conformance gaps](#specification-conformance-extensions-and-gaps).

## Why?

Testing a sequence of API calls today means writing imperative scripts, maintaining collections, or building custom test harnesses. The Arazzo spec (part of the OpenAPI ecosystem) lets you describe these sequences declaratively — but without a runtime, the spec is just documentation.

arazzo-cli makes Arazzo specs executable: validate them, run them, trace them, and [debug them interactively](#vs-code-debugger).

## Demo

[![Watch the CLI demo](docs/images/cli-demo.png)](https://asciinema.org/a/NFjjca0b1lKZ9hNA)

## Quick Start

```bash
git clone https://github.com/strefethen/arazzo-cli.git
cd arazzo-cli
./spec/fetch.sh
cargo run -p arazzo-cli -- validate examples/httpbin-get.arazzo.yaml
cargo run -p arazzo-cli -- run examples/httpbin-get.arazzo.yaml get-origin
```

Or install it:

```bash
cargo install --path ./crates/arazzo-cli --locked
arazzo-cli validate examples/httpbin-get.arazzo.yaml
arazzo-cli run examples/httpbin-get.arazzo.yaml get-origin
```

## Features

| Feature | What it does |
|---|---|
| **Run workflows** | Execute HTTP steps, resolve expressions, evaluate success criteria, route control flow |
| **Run single steps** | Execute one step with automatic dependency resolution (`--step`) |
| **Generate workflows** | Scaffold CRUD workflows from OpenAPI 3.0.x specs (`generate`); OpenAPI 3.1 and 3.2 are rejected |
| **Validate specs** | Parse and structurally validate Arazzo YAML or JSON before running |
| **Parallel execution** | Run independent steps concurrently with DAG-based scheduling (`--parallel`) |
| **Dry-run mode** | Preview requests without sending them; response-dependent values use a simulated response (`--dry-run`) |
| **Test suites** | Run workflows from files or directories with TAP, JUnit XML, or JSON reports (`test`) |
| **Input validation** | Require, type-check, and enforce top-level property enums for workflow inputs, with strict mode (`--strict-inputs`) |
| **Execution traces** | Write detailed `trace.v2` JSON artifacts with pattern-based redaction of recognized sensitive values |
| **Deterministic replay** | Re-execute trace artifacts offline with response injection and drift checks (`replay`) |
| **Sub-workflows** | Call workflows from workflows with input/output passing (up to 10 levels deep) |
| **VS Code debugger** | Set breakpoints, step through workflows, inspect variables, evaluate expressions |
| **JSON output** | Structured command results for scripting and CI; `generate` writes YAML, `serve` speaks MCP |
| **Expression language** | `$inputs`, `$steps`, `$response`, JSON Pointer, interpolation |
| **Arazzo 1.1 selectors** | Typed RFC 9535 JSONPath, JSON Pointer, and XPath Selector Objects across values and outputs |
| **Success criteria** | Simple expressions, regex, XPath, and RFC 9535 JSONPath criterion types |
| **Control flow** | `onSuccess`/`onFailure` actions with goto, delayed retry, and end |
| **Multiple API sources** | Route steps to different APIs via `sourceDescriptions` |
| **AsyncAPI receive (Kafka)** | Wait for the next JSON record on a Kafka topic as an Arazzo `receive` step, then feed its outputs to HTTP steps ([docs](docs/kafka-receive.md)) |
| **SOAP support** | Execute SOAP workflows with XPath-based success criteria |
| **Rate limiting** | Built-in token-bucket rate limiter (10 req/sec, burst 20; configurable through the Rust API) |
| **Transport controls** | Scoped TLS exceptions, redirect limits, HTTPS downgrade protection, and structured transport warnings |
| **Reusable components** | `$ref` for input schemas; `reference` for shared parameters and actions in `components` |
| **MCP server** | `arazzo-cli serve` exposes loaded workflows as tools for AI agents over stdio; see [MCP Server](#mcp-server) for the trust model |

Operation targets use standard Arazzo syntax: an `operationId`, or a source-description expression with a JSON Pointer in `operationPath`. Both resolve the method, path, and server from a bound OpenAPI document; see [Specification Conformance: Extensions and Gaps](#specification-conformance-extensions-and-gaps) for remaining limits.

## Contents

- [CLI Commands](#cli-commands)
- [Examples](#examples)
- [Execution Traces](#execution-traces)
- [Deterministic Replay](#deterministic-replay)
- [VS Code Debugger](#vs-code-debugger)
- [Expression Language](#expression-language)
  - [Specification Conformance: Extensions and Gaps](#specification-conformance-extensions-and-gaps)
  - [Extension: `x-response-charset`](#x-response-charset)
  - [Extension: `x-operation`](#x-operation)
- [How It Works](#how-it-works)
- [Parallel Execution](#parallel-execution)
- [Success Criteria](#success-criteria)
- [Control Flow](#control-flow)
- [Input Validation](#input-validation)
- [Sub-Workflows](#sub-workflows)
- [Generating Workflows](#generating-workflows)
- [MCP Server](#mcp-server)
- [Safety and Correctness](#safety-and-correctness)
- [Programmatic API](#programmatic-api)
- [Repository Layout](#repository-layout)
- [Building from Source](#building-from-source)
- [Acknowledgments](#acknowledgments)
- [Contributing](#contributing)

## CLI Commands

```
arazzo-cli run <spec> <workflow-id>        Execute a workflow
arazzo-cli replay <trace.json>             Replay a trace.v2 artifact with injected responses
arazzo-cli validate <spec>                 Parse and validate a spec
arazzo-cli list <spec>                     List workflows in a spec
arazzo-cli steps <spec> <workflow-id>      List steps within a workflow
arazzo-cli catalog <dir>                   Discover specs directly within a directory
arazzo-cli show <workflow-id> --dir <dir>  Display workflow details (inputs, outputs, steps)
arazzo-cli show <workflow-id> --spec <path>  Inspect one file when IDs repeat
arazzo-cli generate --spec <openapi>       Generate Arazzo workflows from an OpenAPI spec
arazzo-cli schema [command]                Print JSON Schema for a command's --json output
arazzo-cli test <paths>...                 Run workflows as tests (TAP, JUnit XML, or JSON)
arazzo-cli serve [specs...] [--dir <dir>]  Start an MCP server for AI agent integration
```

Global flags:

- `--json` — structured command results; `generate` rejects it, `serve` reserves stdout for MCP protocol messages, and `schema` already writes JSON
- `--verbose` — step-by-step execution details
- `--strict` — promote spec validation warnings to errors in `validate`; distinct from runtime `--strict-inputs`

`validate` admits receive steps offline against their local AsyncAPI documents; use the repeatable `--asyncapi-server <SOURCE=KEY>` flag to select among eligible Kafka servers.

Use `show <workflow-id> --spec <path>` to inspect a specific file when IDs repeat. In MCP, pass the exact `file` from `list_workflows` to `describe_workflow` or `run_workflow`. The server matches its loaded documents only. Ambiguous calls still fail.

Specs may be YAML or JSON. `catalog` and `show` inspect `.yaml`, `.yml`, and `.json` files directly in the selected directory; `test` and `serve --dir` recursively discover `.arazzo.yaml`, `.arazzo.yml`, and `.arazzo.json` files.

`run` flags:

- `--input key=value` — workflow input with scalar coercion and environment-variable lookup (repeatable); use `--input-json` for explicit JSON types
- `--input-json key=<json>` — JSON-typed input (repeatable)
- `--input-file name=<path>` — bytes input read from a file, for an input whose schema declares no `type`; send it whole with `payload: $inputs.<name>` under an explicit non-JSON `contentType` (repeatable)
- `--max-input-file-size <bytes>` — size limit for one `--input-file`, enforced while reading (default `10485760` = 10 MiB)
- `--header Name=value` or `--header "Name: value"` applies a header to all requests, except a [raw step's](#x-operation) request to a host its url does not name. Repeat the flag for more headers. Invalid headers stop the command before execution.
- `--step <step-id>` — execute a single step (auto-resolves upstream dependencies)
- `--no-deps` — skip dependency resolution when using `--step` (isolated execution)
- `--strict-inputs` — make input validation errors fatal (missing required fields, type mismatches, property enum assertions)
- `--http-timeout <duration>` — per-request timeout (default `30s`)
- `--execution-timeout <duration>` — overall workflow deadline (default `5m`)
- `--max-response-size <bytes>` — response body size limit (default `10485760` = 10 MiB)
- `--parallel` — execute independent steps concurrently
- `--dry-run` — resolve requests without sending
- `--openapi <path>` — provide an OpenAPI document for operation ID or pointer resolution (repeatable)
- `--expr-diagnostics <off|warn|error>` — step expression warning level (default `off`); workflow-output warnings are always reported, and `error` fails on them
- `--trace <path>` — write a trace.v2 execution artifact
- `--export-run <path>` — write a versioned JSON run artifact with declared outputs and step history
- `--trace-max-body-bytes <n>` — response body/preview truncation threshold in the trace (default `2048`, maximum `1048576`); declared outputs and request bodies are not capped by this flag
- `--insecure-host <host[:port]>` — disable TLS certificate verification for a specific host (repeatable)
- `--insecure` — disable TLS certificate verification for all hosts
- `--allow-downgrade-redirects` — permit HTTPS → HTTP redirects (refused by default)
- `--max-redirects <n>` — maximum redirect hops per request (default `10`)
- `--no-transport-warnings` — silence transport warnings on stderr; structured warnings remain in JSON and traces (also settable with `ARAZZO_NO_TRANSPORT_WARNINGS`)
- `--kafka-username <user>` — SASL username for AsyncAPI Kafka servers that declare a supported scheme (also `ARAZZO_KAFKA_USERNAME`); the password comes only from `ARAZZO_KAFKA_PASSWORD`, there is no flag
- `--kafka-tls` — use TLS for a plain `kafka` server (`kafka-secure` servers always use TLS)
- `--kafka-ca-cert <pem>` — additional CA certificate(s) trusted for Kafka broker verification
- `--kafka-connect-timeout <duration>` — bound on connecting, authenticating, and snapshotting offsets before the first step (default `30s`)
- `--asyncapi-server <source>=<server-key>` — pick the server for a source whose channel lists several eligible Kafka servers (repeatable)

Dry-run uses a simulated HTTP 200 response with an empty JSON object. A direct
request value derived from skipped transport is displayed as
`<unresolved:SOURCE>` with a request-local warning, including through child
workflow inputs and outputs. For example, `parent-flow` in
`examples/sub-workflow.arazzo.yaml` shows a query marker for
`$response.body#/url`; the URL encodes the marker while the warning keeps the
source readable. Human output prints warnings immediately after each request;
JSON retains the existing `warnings` field. `--expr-diagnostics warn` reports
these warnings; `error` returns `RUNTIME_EXPRESSION_DIAGNOSTICS`.

This is a partial request plan, not live response or control-flow simulation.
Stored synthetic values and ordinary request/trace/debug values stay unchanged.
Markers cover direct aliases; pointer suffixes, interpolated strings and
Selector transformations do not promise reconstructed markers. A skipped object
or array value used as an `in: querystring` Parameter gets no marker; it keeps
`RUNTIME_INVALID_PARAMETER_VALUE`. Genuinely unresolved values or hard Selector
failures stop request preparation with
`RUNTIME_UNRESOLVED_REQUEST_VALUE` in every diagnostics mode. Intentional nulls,
empty values, optional omissions and legitimate zero-match Selectors remain
admitted. Dry-run does not evaluate live success criteria.

`test` flags:

- `<paths>...` — spec files or directories; execute selected workflows as test cases
- `--format <tap|junit|json>` — report format (default `tap`); global `--json` overrides it
- `--filter <regex>` — select workflow IDs; excluding a required workflow dependency is a suite error
- `--fail-fast` — stop after the first failed case or suite error
- `--require-tests` fails an otherwise successful invocation with zero cases across all suites. In JSON mode it returns `TEST_NO_CASES`. In TAP and JUnit modes this is a setup error on stderr with no report.
- Shared execution options: `--input`, `--input-json`, `--header`, `--openapi`, `--http-timeout`, `--execution-timeout`, `--expr-diagnostics`, `--parallel`, `--strict-inputs`, `--max-response-size`, and all transport and Kafka flags listed above

`test` sends real HTTP requests and exits nonzero for failed criteria, execution errors, or suite errors. It has no `--dry-run` option. Use `run --dry-run` to preview individual workflows first.

`schema` targets: `validate`, `list`, `catalog`, `show`, `steps`, `run`, `export-run`, `replay`, and `test`. Omit the target to list them.

`replay` flags:

- `<trace.json>` — trace.v2 file to replay
- `--spec <path>` — override `run.specPath` recorded in the trace
- `--workflow-id <id>` — override `run.workflowId` recorded in the trace
- `--execution-timeout <duration>` — replay timeout (default `5m`)
- `--openapi <path>` — provide an OpenAPI document for operation ID or pointer resolution (repeatable)

`generate` flags:

- `--spec <path>` — path to an OpenAPI 3.0.x spec (YAML or JSON; required; 3.1 and 3.2 are rejected)
- `--scenario <name>` — generation scenario (default `crud`)
- `-o`/`--output <path>` — write generated YAML to file instead of stdout

`serve` flags:

- `[specs...]` — Arazzo spec files to load (positional, repeatable)
- `--dir <path>` — recursively discover `.arazzo.yaml`, `.arazzo.yml`, and `.arazzo.json` files
- `--allowed-dir <path>` and the limit flags — see [MCP Server](#mcp-server)

## Examples

Runnable specs live in `examples/`. See
[`examples/README.md`](examples/README.md) for the catalog: what each spec
demonstrates, its workflow IDs, and a dry-run command per scenario.

Try them:

```bash
# Validate
arazzo-cli validate examples/httpbin-auth.arazzo.yaml

# Run with inputs
arazzo-cli run examples/httpbin-get.arazzo.yaml status-check --input code=200

# Dry-run (no network calls)
arazzo-cli run examples/httpbin-get.arazzo.yaml status-check --dry-run --input code=429

# Verbose output with step details
arazzo-cli run examples/httpbin-parallel.arazzo.yaml independent-steps --parallel --verbose

# Run a single step (auto-resolves its dependencies)
arazzo-cli run examples/httpbin-data-flow.arazzo.yaml chained-outputs --step echo-origin

# Generate CRUD workflows from an OpenAPI spec
arazzo-cli generate --spec petstore.yaml -o petstore-crud.arazzo.yaml

# Write a trace file
arazzo-cli run examples/httpbin-get.arazzo.yaml status-check --input code=429 --trace ./trace.json

# Write a JSON run artifact alongside ordinary stdout
arazzo-cli run examples/httpbin-get.arazzo.yaml status-check --input code=200 --export-run ./run.json

# Run a workflow as a test case (sends real HTTP requests)
arazzo-cli test examples/httpbin-get.arazzo.yaml --filter '^get-origin$' --format junit

# Replay a trace offline
arazzo-cli replay ./trace.json
```

The `run.v1` export keeps typed declared outputs, ordered attempts, HTTP status and body-size metadata, and UTC production timestamps. It also writes completed attempts after a runtime failure. See the [run export contract](docs/run-export-v1.md) or run `arazzo-cli schema export-run` for the schema.

## Execution Traces

`run --trace <path>` writes a `trace.v2` JSON artifact with per-attempt request, response, criteria evaluation, and routing records. JSON and text response bodies are recorded as decoded text and truncated at `--trace-max-body-bytes` (default 2048 bytes, plus a truncation marker). A binary or undecodable body is recorded only as a descriptor (size, SHA-256, media type), never its content.

Trace writing redacts values whose names or text match its common sensitive-value patterns. This is best-effort; secrets that do not match those patterns may remain in a trace:

- Headers: `Authorization`, `Cookie`, `X-API-Key`
- URL query params: `token`, `password`, `session`
- JSON body fields with sensitive keys, and matching secret patterns in non-JSON response bodies

Abbreviated structure (not a complete replayable artifact; the tool version reflects the producing binary):

```json
{
  "schemaVersion": "trace.v2",
  "tool": { "name": "arazzo", "version": "0.14.0" },
  "run": {
    "workflowId": "status-check",
    "status": "success",
    "durationMs": 12
  },
  "steps": [
    {
      "seq": 1,
      "workflowId": "status-check",
      "stepId": "check-status",
      "decision": { "path": "next" }
    }
  ]
}
```

Schema reference: [trace format](docs/trace-schema-v2.md) | [JSON Schema](docs/schemas/trace-v2.schema.json)

## Deterministic Replay

The `replay` command re-executes a workflow using the recorded responses from a trace file instead of making live HTTP requests. Keep the Arazzo spec and its bound OpenAPI documents available locally for offline testing.

Replay uses the trace exactly as stored: redaction can change inputs, headers, or bodies, and response truncation can remove data needed by criteria or later steps. Such traces may fail request comparison or produce different results. Increase `--trace-max-body-bytes` when recording suitable non-sensitive fixtures; replay cannot restore removed data. Records are keyed by workflow and step ID, so those IDs must match the recording.

```bash
# Record a trace
arazzo-cli run spec.yaml my-workflow --trace ./trace.json

# Replay it later — no network calls
arazzo-cli replay ./trace.json
```

### Replay Transport

Replay operates at the HTTP transport layer. The engine resolves expressions, evaluates criteria, and routes control flow exactly as it would during a live run — but instead of sending HTTP requests, it serves the recorded responses from the trace file.

Before injecting each recorded response, the engine compares the replayed request against the original:

| Field | Checked? | What a mismatch means |
|---|---|---|
| HTTP method | Yes | Step target changed |
| URL | Yes | Parameters or base URL changed |
| Prepared request headers | Yes | Workflow header logic changed; client defaults and transport-added headers are not a complete wire capture |
| Request body | Yes (JSON-aware) | Payload construction changed |

If any field differs, the engine reports a `RUNTIME_REPLAY_REQUEST_MISMATCH` error with the specific drift. This catches regressions where spec or expression changes silently alter what gets sent to the API.

### Use Cases

- **CI regression tests** — record a golden trace, replay it on every push to verify that expression resolution and request construction haven't changed
- **Offline development** — work on workflow logic without access to the target API
- **Spec refactoring** — restructure parameters while preserving workflow/step IDs, and check that prepared requests still match
- **Review artifacts** — trace files are plain JSON, easy to diff and inspect in code review

### Overrides

Replay supports overriding the spec path and workflow ID stored in the trace:

```bash
arazzo-cli replay ./trace.json --spec ./updated-spec.yaml --workflow-id new-workflow
```

This is useful when replaying a trace against a modified spec to detect drift.

## VS Code Debugger

Install [Arazzo Debug from the Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=strefethen.arazzo-debug) to debug workflows in VS Code.

The project includes a full Debug Adapter Protocol (DAP) implementation with a VS Code extension for interactive workflow debugging.

![VS Code Debugger](docs/images/vscode-debugger.png)

**Capabilities:** breakpoints on steps/criteria/actions, conditional breakpoints, Step Over / Step In / Step Out / Continue / Pause, variable inspection (Locals, Request, Response, Inputs, Steps scopes), watch expressions, call stack with sub-workflow depth tracking.

### Setup

1. Build the debug adapter and extension:
   ```bash
   cargo build --release -p arazzo-debug-adapter
   cd vscode-arazzo-debug && npm install && npm run build && node scripts/copy-binary.js
   ```
2. In VS Code, press **F5** to launch the Extension Development Host
3. Create `.vscode/launch.json` in the new window:

```json
{
  "version": "0.2.0",
  "configurations": [
    {
      "type": "arazzo",
      "request": "launch",
      "name": "Debug Workflow",
      "spec": "${workspaceFolder}/examples/httpbin-get.arazzo.yaml",
      "workflowId": "get-origin",
      "stopOnEntry": true
    }
  ]
}
```

4. Open the Arazzo YAML file, set breakpoints on step lines, and press **F5**

### Launch Configuration

| Property | Type | Required | Description |
|---|---|---|---|
| `spec` | string | yes | Path to the `.arazzo.yaml` workflow spec |
| `workflowId` | string | no | Workflow to execute (default: first workflow) |
| `inputs` | object | no | Key-value map passed as workflow inputs |
| `stopOnEntry` | boolean | no | Pause before the first step (default: `false`) |
| `runtimeExecutable` | string | no | Override the bundled debug adapter executable |
| `runtimeArgs` | string[] | no | Arguments used with `runtimeExecutable` |
| `runtimeCwd` | string | no | Working directory used with `runtimeExecutable`; bundled launch uses the workspace or spec directory |

### Breakpoints

Set breakpoints on any meaningful line in a YAML spec. The debugger maps source lines to internal checkpoints:

- **Step lines** (`- stepId: fetch-data`) — pause before execution
- **Success criteria** (`- condition: $statusCode == 200`) — pause at evaluation
- **onSuccess / onFailure actions** — pause at dispatch
- **Output lines** (`title: $response.body#/title`) — pause at extraction

Conditional breakpoints are supported — right-click a breakpoint and add an expression:

```
$statusCode == 429
$steps.fetch-auth.outputs.token != null
```

### Stepping

| Control | Behavior |
|---|---|
| **Continue** (F5) | Run to next breakpoint or end |
| **Step Over** (F10) | Next checkpoint at current workflow depth |
| **Step In** (F11) | Descend into sub-workflow calls |
| **Step Out** (Shift+F11) | Run until returning to parent workflow |
| **Pause** (F6) | Pause at next checkpoint |

### Variable Inspection

When paused, the Variables panel shows:

- **Locals** — `workflowId`, `stepId`, `checkpoint`
- **Request** — `method`, `url`, `headers`, `body`
- **Response** — `statusCode`, `contentType`, `headers`, `bodyPreview`
- **Inputs** — workflow input parameters
- **Steps** — completed step outputs as a nested tree

### Watch Expressions

Add expressions to the Watch panel or hover in the editor:

- `$inputs.name` — workflow input
- `$steps.fetch-data.outputs.token` — step output
- `$statusCode` — HTTP status code
- `$response.header.Content-Type` — response header
- `$response.body#/data/origin` — JSON body pointer
- `//item[1]/title` — XPath query

### Debugger Architecture

Three-thread coordinator design prevents deadlocks during slow HTTP requests:

```
stdin ──> [Reader Thread] ──cmd_tx──> [Coordinator] ──> stdout
                                           ^
          [Engine Monitor] ──event_tx──────┘
                |
          [Runtime Engine]
```

Neither channel blocks the other. A slow HTTP request does not prevent processing VS Code commands (pause, disconnect, etc.).

## Expression Language

| Expression | Resolves to |
|---|---|
| `$inputs.name` | Workflow input parameter |
| `$steps.<id>.outputs.<name>` | Previous step output |
| `$outputs.name` | Workflow outputs map (inside `workflow.outputs`) |
| `$workflows.<id>.inputs.<name>` / `.outputs.<name>` | Another workflow's inputs/outputs |
| `$statusCode` | HTTP response status code |
| `$method` | HTTP method (GET, POST, etc.) |
| `$url` | Fully constructed request URL |
| `$self` | The current Arazzo Description's `$self` URI (`null`, with a warning, when the document declares no `$self`) |
| `$response.header.Name` | Response header (case-insensitive) |
| `$response.body` | Whole response body |
| `$response.body#/pointer` | RFC 6901 JSON Pointer body access |
| `$request.header.Name` | Request header |
| `$request.query.Name` | Request query parameter |
| `$request.path.Name` | Request path parameter |
| `$request.body` / `$request.body#/pointer` | Whole request body or JSON Pointer access |
| `$sourceDescriptions.<name>.url` | Source description URL |
| `reference: $components.parameters.<name>` on a Parameter | Named parameter component, via a Reusable Object's `reference` field |
| `reference: $components.successActions\|failureActions.<name>` on an action | Resolves the named action component (the specification's Reusable Object form); `value` is ignored for actions |

Action `name` fields are literal strings; component reuse uses `reference` and replaces the whole action.

**Authoring body and payload references:** Use the bare `$request.body`, `$response.body`, or `$message.payload` for the whole value, or append a `#` JSON Pointer for a member. For nested `{ "a": { "b": 1 } }`, use `$response.body#/a/b`; for a literal property named `a.b`, use `$response.body#/a.b`. Escape `~` as `~0` and `/` as `~1` in each token: `{ "a~b/c": 1 }` uses `$response.body#/a~0b~1c`.

Starting with v0.8.0, required-expression fields such as outputs and Selector/Criterion contexts reject standalone `$response.body.status` with `invalidExpression` and pointer guidance. Use `$response.body#/status` when selection is intended. Literal-capable Parameter/payload fields preserve ordinary unbraced text such as `$USD` or `$response.body.status` as literal strings; `{$response.body#/status}` embeds a selection in text. Only `{$` opens an embedded expression; other braces are literal. This is separate from simple conditions: `$response.body.status == 'active'` and `$response.body.items[0].id == 7` use valid property/index operators. Filters and wildcards require a Selector Object or typed criterion where that field permits one; they have no general pointer replacement.

**Response bodies by media type:** `$response.body` follows the response's `Content-Type`. JSON is parsed; XML, `text/*`, `application/x-www-form-urlencoded` and any type with a `charset` parameter are text. Anything else, including no `Content-Type` or one that does not parse, is bytes: a whole `$response.body` output carries it, but a criterion, pointer or `{}` interpolation over it fails with `RUNTIME_VALUE_UNAVAILABLE`. When a server sends text under such a type (CSV as `application/octet-stream`, say), set [`x-response-charset`](#x-response-charset) on the step to read it as text.

**Not implemented:**
- `$response.query.<name>` and `$response.path.<name>` are listed by the specification but not resolved by arazzo-cli — they evaluate to `null`. Only `$response.header.<name>` and `$response.body...` are supported on `$response`.
- `$message.header.<name>` and `$message.payload...` are populated only by AsyncAPI receive steps on Kafka (see [AsyncAPI: Kafka receive](#asyncapi-kafka-receive)); against an HTTP response both evaluate to `null`, not the response's own header/body (use `$response.*` for that).

**String interpolation:** `{$expr}` embeds any expression in a string value (e.g., `"Bearer {$steps.auth.outputs.token}"`)

**Multi-source routing:** qualify an operation ID with its source description, or use a canonical `operationPath` pointing into that source's document. Resolution stays within the named source even when another document has the same operation ID or path. Static `steps` and `show` output preserves the authored target without guessing a method before the document is resolved.

**Condition operators:** `==`, `!=`, `>`, `<`, `>=`, `<=`, `!`, `&&`, `||`, grouping `()`, property access `.`, and zero-based array indexing `[]`. `contains`, `matches`, and `in` are rejected; see [Simple conditions](#simple-default).

<a id="typed-jsonpath-rfc-9535"></a>
**Typed JSONPath (RFC 9535):** `type: jsonpath` success criteria, [Selector Objects](#arazzo-11-selector-objects), and `targetSelectorType: jsonpath` payload replacement targets all run on one [RFC 9535](https://www.rfc-editor.org/rfc/rfc9535.html) query engine. That is the full query language: child and descendant segments (`$.items[0].name`, `$..sku`), wildcards (`$.items[*].id`, `$.*`), array slices (`$.items[0:2]`), negative indices, unions, filter expressions (`$.items[?@.price > 10 && @.active]`) with existence tests and comparisons, and the standard function extensions `length()`, `count()`, `value()`, `match()` and `search()` — the latter two taking a literal pattern or a pattern drawn from the queried document (`$.items[?search(@.description, @.tag)]`).

A criterion is decided by nodelist cardinality alone: one or more selected nodes pass, zero nodes fail. A single node holding `false`, `0`, `""` or `null` therefore passes, and a null or undefined *context* fails. Selector reads normalize the same nodelist to `null` (zero matches, with a warning), the selected value (one match), or an array in query order (many matches, repeated occurrences kept). A replacement target applies only when it resolves to exactly one location.

**JSONPath versions, limits, and what is not claimed:** JSONPath Criterion and Selector expressions execute under RFC 9535 semantics when the version is omitted or `rfc9535`; any other declared JSONPath version and any syntactically invalid expression are rejected before evaluation (a criterion fails with an error, a selector resolves `null` with one warning). A rejected replacement target or value leaves the body unchanged with a warning. In particular `draft-goessner-dispatch-jsonpath-00` is a **permanent capability limit**: the draft has expired, arazzo-cli will not implement it, and there is no compatibility engine, silent alias, or fallback. Unlike the XPath version rejection above, `validate` carries no JSONPath version advisory — a Goessner declaration validates as document metadata (§5.8.12.1 allows the token) and is rejected only at run time.

Four conservative admission budgets are applied before the parser or the evaluator runs: at most 16,384 UTF-8 bytes per query, at most 128 combined occurrences of the raw bytes `.` `[` `(` `!` `&` `|` in a query (counted in quoted and escaped literals too), at most 8 levels of `[`…`]` nesting in a query (counted outside string literals; sibling brackets such as `$.a[0][1]` add no depth), and at most 128 nested containers in the queried context. Exceeding one names the resource and the limit. `match()` and `search()` delegate to an [I-Regexp](https://www.rfc-editor.org/rfc/rfc9485.html) matcher and inherit its own pattern, repetition, nesting, and compiled-matcher limits; an invalid pattern yields logical false, while a resource or backend failure invalidates the whole query — even under negation — rather than quietly reading as false. These are explicit resource budgets, **not** a universal CPU, heap, or result-size quota for every query, and arazzo-cli does not claim 100% RFC 9535 Compliance Test Suite conformance. The engine is [`serde_json_path`](https://github.com/hiltontj/serde_json_path) 0.7.2 with one eight-line recursive numeric-equality repair vendored under [`vendor/serde_json_path_core`](vendor/serde_json_path_core/PATCHES.md), which records the provenance, the checksum, and the criterion for dropping the patch.

This typed surface is distinct from JSON Pointer body access and simple-condition property/index operators — see [JSONPath](#jsonpath) under Success Criteria.

### Arazzo 1.1 Selector Objects

Step/workflow outputs, parameter values, request-body values, and replacement values accept structured Selector Objects in addition to existing literal and runtime-expression forms:

```yaml
outputs:
  enabledIds:
    context: $response.body
    selector: $.items[?(@.enabled == true)].id
    type:
      type: jsonpath
      version: rfc9535
```

`type` may be the string `jsonpath`, `jsonpointer`, or `xpath`, or an object with an explicit version. Supported schema combinations are JSONPath `rfc9535` / `draft-goessner-dispatch-jsonpath-00`, JSON Pointer `rfc6901`, and XPath `xpath-10` / `xpath-20` / `xpath-30` / `xpath-31`. What a document may *declare* and what this runtime *executes* are different questions, and both version families answer it the same way: an unexecutable version validates as document metadata and is rejected before evaluation.

Runtime JSONPath execution accepts an omitted version or `version: rfc9535`; `draft-goessner-dispatch-jsonpath-00` is rejected permanently — see [Typed JSONPath (RFC 9535)](#typed-jsonpath-rfc-9535). Runtime XPath execution requires an explicit `version: xpath-10`: every other declared version — and the bare `type: xpath` string form, whose omitted version the specification defaults to `xpath-31` — is rejected the same way. A rejected criterion fails its step with an error; a rejected selector resolves to `null` with one warning; a rejected replacement leaves the body unchanged with one warning. For XPath, `validate` flags each such declaration ahead of execution with a warning naming the rejected version and the `xpath-10` remedy, and `--strict` promotes it to an error; there is no equivalent JSONPath version advisory, so a Goessner declaration passes `validate` cleanly and is rejected only at run time.

All selector callers use the same selection engine — RFC 9535 for `jsonpath`. Zero matches resolve to `null`, one match resolves to the value, and multiple matches resolve to an array in query/document order. Invalid syntax, unsupported runtime versions and admission-limit rejections are hard failures: consuming them in a request refuses that request. Zero matches remain a legitimate null selection with a warning. A JSONPath failure is never written into a request body as `null`. A mapping is treated as a Selector Object only when it satisfies the complete `context` + `selector` + `type` contract, so ordinary literal mappings retain their existing recursive expression behavior.

For XPath outputs, use a Selector Object with an explicit version (`type: {type: xpath, version: xpath-10}`). Starting with v0.8.0, bare `//xpath/expression` output strings are rejected as invalid runtime expressions; put the XPath in the Selector Object's `selector` field and supply its `context`.

### Specification Conformance: Extensions and Gaps

arazzo-cli supports Arazzo Specification v1.1.0 documents with known conformance gaps. The [conformance manifest](crates/arazzo-cli/tests/conformance/manifest.json) records current coverage and gaps; the [conformance audit](plans/assessments/arazzo-spec-conformance-audit.md) records the supporting findings.

`operationPath` identifies a source document and an operation within it, using a runtime expression plus a JSON Pointer. The runtime resolves that pointer against the bound document and uses the operation's method, path, and effective server. Operations without an `operationId` are supported. The generator prefers a source-qualified operation ID when representable and otherwise emits a canonical pointer; duplicate IDs are rejected.

Bare paths, absolute request URLs, source/path shortcuts, and method prefixes are rejected. `sourceDescriptions[].url` always identifies a document; an unmatched URL is an error, never a request base. Provided OpenAPI documents must bind to a declared source before their operations can be used. A bare operation ID is permitted with a single eligible source; multiple sources require qualification.

**Specification features not implemented:**

- `$response.query.<name>` and `$response.path.<name>` — listed by the specification's Runtime Expressions grammar; arazzo-cli resolves only `$response.header.<name>` and `$response.body...`, so both evaluate to `null` rather than the request-matched query/path value.
- `$message.header.<name>` and `$message.payload...` — populated by Kafka receive steps only; for an HTTP step no message context exists, so both evaluate to `null` rather than erroring or falling back to `$response.*`.
- Operation pointers through referenced path items, callbacks, webhooks, or other locations without a directly routable path context. Relative server URLs and missing document-level absolute servers also remain unsupported; both ID and pointer routes report these limits explicitly.
- Fetching a remote document from `sourceDescriptions[].url` over the network. The runtime uses local or provided documents. Identity-based referencing (§9.6) binds a provided document without fetching its URL. Vendor a local copy, give it a `$self` matching the url, and hand it over:

  ```json
  { "$self": "https://example.com/v1/openapi/spec.json", "openapi": "3.1.0", "...": "..." }
  ```

  ```bash
  arazzo-cli run spec.arazzo.yaml my-workflow --openapi ./vendored.openapi.json
  ```

  The `$self` is what binds it, and the request resolves against that document's own `servers`. `--openapi` alone is not enough for an absolute url: a provided document with no `$self` answers only to the path it was read from, which binds a relative url. A URL that matches no document is rejected.

<a id="x-response-charset"></a>
### Extension: `x-response-charset`

`x-response-charset` is a field you can add to a step. It is an arazzo-cli extension, not part of Arazzo, and other Arazzo tools may ignore it. It tells arazzo-cli to read a response body as text in the named charset when the body would otherwise be bytes.

Use it when a server sends text under a media type that does not say it is text: a CSV download or release asset served as `application/octet-stream`, a response with no `Content-Type`, or one whose `Content-Type` does not parse. Since 0.10.0 such a body is bytes, and a criterion, JSON Pointer or `{}` interpolation over it fails with `RUNTIME_VALUE_UNAVAILABLE`.

```yaml
- stepId: download
  operationId: downloadScores
  x-response-charset: utf-8
  successCriteria:
    - condition: $statusCode == 200
    - context: $response.body
      condition: "^date,home,away"
      type: regex
  outputs:
    csv: $response.body
```

With the field, `$response.body` is the decoded CSV: the regex runs against the text and `outputs.csv` is a string. Without it, the regex criterion fails the step.

- **Labels:** any [WHATWG encoding label](https://encoding.spec.whatwg.org/#names-and-labels), such as `utf-8`, `iso-8859-1` or `windows-1252`, except the labels that map to the `replacement` encoding, such as `iso-2022-kr`. A byte order mark and UTF-16 follow the same rules as a `charset` parameter on `Content-Type`.
- **Strict:** bytes that are not valid in the charset fail the step with `RUNTIME_VALUE_UNAVAILABLE` and a "not valid ... text" reason. Nothing is decoded lossily, and the body is never sniffed.
- **What it does not change:** a JSON, XML, `text/*`, `application/x-www-form-urlencoded` or `charset`-carrying response reads exactly as it does without the field. A body with a `Content-Encoding` the runtime does not decode stays bytes. On a `workflowId` or `channelPath` step the field has no effect.
- **Text, not bytes:** the decoded body is a string, so `run --output-file` cannot save it. Leave the field off to download a file as bytes.
- **Traces and replay:** a trace records the body as text, and `replay` reads it back as text while the step still sets the field.

Without the field, the failure reason names the fix: "response body is bytes (application/octet-stream), which is not a readable value; set `x-response-charset` on the step to read it as text". If the step has an `onFailure` retry, the unreadable body is retried like any other failure and the final `--json` error is `RUNTIME_RETRY_LIMIT_EXCEEDED`, whose message ends with the last attempt's code and reason, hint included: `; last attempt: RUNTIME_VALUE_UNAVAILABLE: …`.

`validate` reports:

| Diagnostic | Severity | When |
|---|---|---|
| `invalidResponseCharset` | error | The value is not a string, or is not a supported label. |
| `invalidResponseCharset` | warning | The field is on a `workflowId` or `channelPath` step, which receives no HTTP response. |
| `nonTextualResponseBody` | warning | The step reads `$response.body` as text, does not set the field, and its operation declares only non-textual success responses. |

`nonTextualResponseBody` looks at a criterion context or condition, a JSON Pointer into the body, `{}` interpolation and a Selector Object context, in the step's own `successCriteria`, `onSuccess` and `onFailure` criteria and outputs, and in the workflow-level `successActions` and `failureActions` that apply to the step (those whose `name` no step action shares). It reads the operation's `2XX` responses (`default` when there are none); a response with no `content` (such as `204`), a range such as `*/*`, or any textual type means no warning. A whole `$response.body` output is not a text read. Only local source descriptions are read; one that cannot be loaded, or an operation that cannot be resolved, produces no warning. `--strict` turns the warning into an error. The MCP `validate_spec` tool runs the same check on a valid document and reads source descriptions under the server's file policy and document size limit, so a source outside the allowed roots or over the limit produces no warning.

<a id="x-operation"></a>
### Extension: `x-operation`

`x-operation` makes a step send a raw HTTP request, with no OpenAPI description of the endpoint. It is [Redocly's step extension](https://redocly.com/docs/respect/extensions/x-operation), not part of Arazzo, and other Arazzo tools may ignore or reject it. Its value is a mapping with exactly two fields, `method` and `url`.

Raw steps mix with documented ones. Here the feed has no description and `submitScore` does:

```yaml
- stepId: fetchFeed
  x-operation:
    method: GET
    url: https://feed.example.com/scores/{day}
  parameters:
    - name: day
      in: path
      value: $inputs.day
  outputs:
    score: $response.body#/score
- stepId: submit
  operationId: submitScore
  requestBody:
    contentType: application/json
    payload:
      score: $steps.fetchFeed.outputs.score
```

- **Method:** any HTTP method name, sent in uppercase.
- **URL:** a literal, a string with `{$expr}` interpolation, a template whose `{name}` parts are filled by `in: path` parameters, or one whole expression such as `$steps.list.outputs.next`. It must resolve to an absolute `http` or `https` URL. A fragment is dropped.
- **Parameters and body:** `parameters` and `requestBody` work as they do on any step that calls an operation. Every parameter needs `in`.
- **One target:** a step with `x-operation` beside `operationId`, `operationPath`, `channelPath` or `workflowId` does not load.
- **No source descriptions:** `sourceDescriptions` may be empty or absent when the document has a raw step and no `operationId`, `operationPath` or `channelPath` step. This departs from the specification, which requires at least one entry, so `validate` warns and `--strict` makes the warning an error.

`validate` reports:

| Diagnostic | Severity | When |
|---|---|---|
| `invalidStepTarget` | error | The value is not a mapping with exactly `method` and `url`, a field is not a non-empty string, the method is not a valid HTTP method name, or a literal url does not begin with `http://` or `https://`. |
| `invalidExpression` | error | The url contains a malformed `{$…}` expression. |
| `invalidAsyncStep` | error | The step also sets `action`. |
| `missingRequiredField` | warning | A document whose operation steps are all raw has no `sourceDescriptions` entry. |

`validate` checks the scheme only of a literal url: one with no `{` that does not start with `$`. Any other url, including text that starts with `$` but is not an expression, is judged when the step runs. If it does not resolve to a string holding an absolute `http` or `https` URL, the step fails with `RUNTIME_INVALID_X_OPERATION` and no request is sent. An expression with no value fails with `RUNTIME_UNRESOLVED_REQUEST_VALUE`, as in any request value.

**Before you use it:**

- **A returned url does not get your `--header` values.** A raw step sends the headers given with `--header` (`-H`) only when the request's scheme, host and port are named by literal text in the url or by a workflow input. A url taken from a response gets none of them except `User-Agent`, even when it points back at the same API, and the run prints a warning. To send a header there, declare an `in: header` parameter on the step. Inside a workflow called by another workflow, only literal text counts. A workflow-level `in: header` parameter is still sent with every step of its workflow. Redirects are not covered: a redirect from a host you name carries the headers on, except `Authorization` and `Cookie` when the host or port changes.
- **A response can choose the destination.** A url taken from a response can name any address the machine can reach, including `localhost`, a private network or a cloud metadata address. arazzo-cli does not restrict which hosts a workflow contacts.
- **Returned URLs can be logged.** A URL returned by a step, signature included, can appear in traces, verbose output, and transport-failure and redirect-refusal messages. Where it is printed as a request URL, only user info and the values of query parameters with secret-looking names, such as `token`, are masked; `sig` is not one. A trace also records the response body and step output that held the URL, and a URL inside a JSON value is not masked there at all.
- **Interpolated values are not encoded.** An input or response value placed in the url can change its host, path or query, and a `#` in it drops the rest of the url. Only `in: path` values are encoded and checked.
- **Templates in returned URLs are filled.** A `{name}` inside a returned URL is replaced when a path parameter of that name is in effect, workflow-level ones included.
- **The document is not portable Arazzo.**

**Dry run:** a url that is one whole reference to a value from a skipped response, such as `$steps.list.outputs.next`, previews as an `<unresolved:…>` marker with a warning. A url that reaches such a value through a JSON Pointer or interpolation previews with the simulated value in its place, usually `null`, or as an empty url when the whole url is a pointer expression. It gets no unresolved warning; a pointer that does not resolve gets the same warning it gets in a parameter value. A url relayed through another step's `$url` or `$request` output is judged as if it were real, so it can fail the dry run where the live run succeeds.

**Redaction:** `steps`, `show` and the MCP `describe_workflow` tool print the url as written, with user info and secret-named query values masked up to the first `#`. A JSON Pointer contains a `#`, so `https://a.test/{$steps.a.outputs.x#/p}?token=abc` is printed with `abc` visible. Keep secrets out of the authored url.

**Differences from Redocly Respect:** a trailing slash in the url is kept, path values are percent-encoded, the method is always sent in uppercase, and a document whose operation steps are all raw runs here without `sourceDescriptions` but is rejected by Respect.

## How It Works

arazzo-cli is a pure **interpreter** — it reads your Arazzo YAML spec, resolves every expression at runtime, executes real HTTP requests, and routes control flow based on the results. There is no code generation step and no intermediate representation.

### Execution Pipeline

```
YAML spec ──> Parse & Validate ──> Build Engine ──> Execute Steps ──> Collect Results
                                       │
                           ┌───────────┼───────────────┐
                           │           │               │
                      Resolve      Send HTTP      Evaluate
                    expressions    request(s)     criteria
                           │           │               │
                           └───────────┼───────────────┘
                                       │
                                 Route control flow
                              (next / goto / retry / end)
```

For each step, the engine:

1. **Resolves parameters and request body** — evaluates literals, runtime expressions, interpolation, and typed Selector Objects through one value-selection path
2. **Sends the HTTP request** — through a rate-limited client with configurable timeout
3. **Evaluates success criteria** — checks conditions like `$statusCode == 200`, regex patterns, XPath queries, or JSONPath filters against the response
4. **Extracts outputs** — pulls values through runtime expressions or typed JSONPath/JSON Pointer/XPath selectors into the step's output map for downstream steps to consume
5. **Routes control flow** — matches `onSuccess` or `onFailure` action criteria to decide: advance to the next step, jump to another step (`goto`), retry with a delay, or end the workflow

The engine streams execution and trace events for consumers such as the CLI. The VS Code debugger also uses a debug controller and checkpoint gates to pause and inspect execution.

### .env File Support

On startup, arazzo-cli (and arazzo-mcp) loads a `.env` file from the current directory (if one exists) into the process environment. The file supplies defaults: a variable already set in the environment, even to an empty string, keeps its value. To use the file's value instead, unset the variable before running.

Loaded values reach everything that reads the process environment, including the HTTP client's proxy resolution: `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY` in the current directory's `.env` affect outbound requests unless the shell already sets them. The loader does not search beside the spec when it is in a different directory.

Each load is reported on stderr: one line with how many names were set, how many were kept from the environment, and how many lines were ignored, plus a `warning:` naming the line number and reason for each ignored line (no `=`, an empty name, a NUL byte, or an unreadable line). Names and values are never printed. With no `.env`, nothing is printed.

Workflow text cannot read the process environment. The `$env.VAR_NAME` namespace, an arazzo-cli extension the Arazzo specification does not define, was removed in 0.4.0. `validate` and `run` now reject it in required-expression fields and in `{$env.…}` embedded expressions, while direct `$env.…` text in a literal-capable value is sent unchanged, as that text.

To migrate, declare a workflow input, reference it as `$inputs.<name>`, and pass the value explicitly at invocation:

```yaml
# In your Arazzo spec
parameters:
  - name: Authorization
    in: header
    value: "Bearer {$inputs.apiKey}"
```

```bash
# API_KEY comes from .env: single quotes pass the text $API_KEY to the CLI,
# which looks the name up after loading .env
arazzo-cli run workflow.arazzo.yaml my-workflow --input apiKey='$API_KEY'

# API_KEY is already exported in your shell: double quotes let the shell expand it
arazzo-cli run workflow.arazzo.yaml my-workflow --input apiKey="$API_KEY"
```

The shell removes the quotes, so the CLI receives `apiKey=$API_KEY` in the first form. Double quotes cannot read a value that exists only in `.env`, because the shell expands the variable before the CLI loads the file. If the name is set nowhere, the input is the literal text `$API_KEY`.

The caller decides which environment values a workflow receives: only those named on the command line. Inputs keep secrets out of spec files and are declared per workflow.

## Parallel Execution

When you pass `--parallel`, the engine analyzes step dependencies and executes independent steps concurrently.

### How the DAG Scheduler Works

The scheduler uses a variant of [**Kahn's algorithm**](https://en.wikipedia.org/wiki/Topological_sorting#Kahn's_algorithm) for topological sorting:

1. **Scan expressions** — for each step, find all `$steps.<id>.outputs.*` references to identify upstream dependencies
2. **Build a directed acyclic graph (DAG)** — if step B references `$steps.A.outputs.token`, add an edge A → B
3. **Compute execution levels** — Level 0 contains all steps with no dependencies. Level N+1 contains steps whose dependencies are all satisfied by levels 0..N
4. **Execute level by level** — within each level, steps run concurrently via async tasks. The engine waits for all steps in a level to complete before starting the next level
5. **Detect cycles** — if any steps remain with unresolvable dependencies, the engine reports a `RUNTIME_DEPENDENCY_CYCLE` error

```
Level 0:  [fetch-token]  [fetch-config]     ← run concurrently
              │                │
Level 1:  [create-user] ──────┘              ← waits for both
              │
Level 2:  [verify-user]                     ← sequential
```

**Stable trace ordering:** concurrent steps' trace records are emitted per-level in stable step order. Timestamps, durations, live responses, and response-dependent routing can still differ between runs; trace files are not byte-identical merely because inputs match.

### Retries and sequential fallback

A `retry` failure action re-runs only the step that failed, so it works in parallel mode. The step retries inside its own slot of the level, after its `retryAfter` delay, while its siblings keep running. The level still completes before the next one starts, and the trace lists each step's attempts together, in attempt order.

If a retry criterion reads another step's outputs (`$steps.<id>.outputs` in its `condition` or `context`), the scheduler puts that step in an earlier level, as it does for a parameter. The criterion then sees the same outputs it would in sequential mode.

With `--parallel`, a workflow still runs its steps one at a time when:

- a step declares an `onSuccess` action, or a `goto` or `end` `onFailure` action, or the workflow declares one in `successActions` or `failureActions`. These move execution away from dependency order.
- a `retry` failure action names a `stepId` or `workflowId`, which runs another step or workflow before the retry.
- a step calls another workflow. The called workflow can still run its own steps in parallel.
- `--step` selects a single step.
- a debug controller is attached through the Rust API.

`--verbose` prints the workflow, the step, and the reason:

```text
Parallel mode: workflow "checkout" runs sequentially because step "pay" has an onFailure action of type "goto", which redirects control flow
```

`--trace` records the same entries under `run.sequentialFallbacks`.

## Success Criteria

Each step can define success criteria — conditions that must pass for the step to be considered successful. The engine supports four criterion types:

### Simple (default)

Simple conditions (the default when `type` is omitted) combine runtime expressions with boolean, null, number and single-quoted string literals:

```yaml
successCriteria:
  - condition: $statusCode == 200
  - condition: $response.body.status == 'active'
  - condition: $response.body.items[0].id == 7
```

Use `==`, `!=`, `>`, `<`, `>=`, `<=`, `!`, `&&`, `||`, grouping `()`, property access `.`, and zero-based array indexing `[]`. `contains`, `matches`, and `in` are rejected. Escape an apostrophe inside a string by doubling it (`'It''s'`); double quotes are not condition-string delimiters. Comparisons do not chain. Boolean values decide the condition directly; null or missing is false, while a bare number, string, array or object is an evaluation error. Compare those values explicitly.

Property/index access on a missing value stays missing; access on a present wrong type, including explicit null, is an error. Conditions parse completely before evaluation and then short-circuit left to right. A syntax or evaluation error makes the owning condition false; its diagnostic is available in the detailed evaluation result. Ordinary Step failure routing or a later eligible Action can still run.

Numbers use the existing i64/u64/finite-f64 storage. Plain integer literals and numeric strings without a fraction or exponent must fit `[-2^63, 2^64-1]`; excess does not fall back to floating point. Fraction/exponent conversion rejects overflow and nonzero underflow to zero. Integers compare exactly as represented, including against represented floats without rounding the integer; float comparisons use no epsilon, and signed zero compares equal. JSON/YAML loader rounding remains unchanged. Decimal values can coincide after rounding (`0.10000000000000001 == 0.1` is true), so this is not an end-to-end decimal-exactness guarantee and says nothing about typed JSONPath/XPath precision.

For all six comparisons, exactly one number and one string triggers numeric conversion: the string must fully match JSON-number syntax without surrounding whitespace, and invalid spelling/range fails evaluation. `'200' == 200` is true; `' 200 ' == 200` and `'01' == 1` are errors. Two strings remain Unicode-lowercase text: `'10' < '2'` is true and `'01' == '1'` is false. This deliberately adopts only part of the specification's numeric-string SHOULD to keep text ordering independent of its contents.

Equality and inequality are complements whenever comparison succeeds: `value != null` agrees with `!(value == null)`. Null and missing compare equal; any non-null value compares unequal to them. `null == null` is true and `null != null` is false. Test for present non-null data with `$response.body.data != null`; `false`, `0`, empty strings and empty containers all pass that test. Ordering with exactly one null or missing operand remains false. The [local clarification draft](plans/assessments/arazzo-simple-condition-null-clarification.md) records this unresolved ambiguity. These bounded semantics do not establish full Arazzo 1.1 compliance.

### Regex

Pattern matching against a context value:

```yaml
successCriteria:
  - condition: "^2[0-9]{2}$"
    context: $statusCode
    type: regex
```

Compiled regexes are cached so repeated evaluation of the same pattern across steps or retries avoids recompilation.

### XPath

XPath 1.0 queries for XML/SOAP responses:

```yaml
successCriteria:
  - condition: //customer/id
    context: $response.body
    type:
      type: xpath
      version: xpath-10
```

XPath criteria, Selector Objects, and payload replacements evaluate only with an explicit `version: xpath-10`. Every other §5.8.12.1 version token — and the omitted form, which the specification defaults to `xpath-31` — is rejected before evaluation, because this runtime implements XPath 1.0 and nothing else: a criterion fails with an error, a selector yields `null` with one warning, and a replacement leaves the body unchanged with one warning.

Unprefixed XPath name tests match on local names, so `//customer/id` matches `<ns:customer><ns:id>` without namespace qualification — the response body is never rewritten. Prefixed expressions (`//ns:customer`) resolve against the document's root-scope namespace declarations, so two prefixes bound to different URIs are distinguishable; a prefix not declared on the document element falls back to matching the prefix text literally. A document that uses an entirely undeclared prefix is rejected as invalid XML.

### JSONPath

`type: jsonpath` criteria are RFC 9535 queries decided by nodelist cardinality — one or more selected nodes pass, zero fail:

```yaml
successCriteria:
  - condition: $.users[?search(@.email, @.domainPattern)].name
    context: $response.body
    type:
      type: jsonpath
      version: rfc9535
```

The grammar, the version rule, the admission budgets, and the regex-function behavior are documented once under [Typed JSONPath (RFC 9535)](#typed-jsonpath-rfc-9535); the same engine serves Selector Objects and payload replacement targets.

#### Migrating legacy filtered traversal

To require at least one admin user with a `name` property, use a typed JSONPath criterion. Its selected nodelist must contain one or more nodes, preserving the intended existence check without converting a filter to a pointer:

```yaml
successCriteria:
  - condition: $.users[?@.role == "admin"].name
    context: $response.body
    type:
      type: jsonpath
      version: rfc9535
```

Starting with v0.8.0, standalone runtime expressions reject legacy wildcards, array length (`.#`), and bracket/dot filters. Simple-condition property de-reference (`.`) and zero-based array indexing (`[0]`) remain separate valid condition operators. A filter can select zero, one, or many values; choose a typed criterion for existence, or a Selector Object for value selection, checking the destination field and intended cardinality. A JSON Pointer selects one known location and cannot substitute for a wildcard or filter.

The two surfaces do not share syntax. Every GJSON form is rejected on a typed JSONPath criterion, Selector Object, or replacement target with an `invalid JSONPath syntax` diagnostic. In literal-capable fields, an unbraced legacy expression can remain literal text; migrate those fields explicitly rather than relying on validation to identify every intended selection.

## Control Flow

After evaluating a step's success criteria, the engine routes control flow through `onSuccess` and `onFailure` action lists. Each action has optional guard criteria — the first action whose criteria all pass is selected.

### Action Types

| Type | Behavior |
|---|---|
| `end` | Terminate the workflow (success or failure depending on branch) |
| `goto` | Jump to another step by `stepId`, or invoke a sub-workflow by `workflowId` |
| `retry` | Re-execute the current step after `retryAfter` seconds (up to `retryLimit`) |

### Example: Retry with Fallback

```yaml
onFailure:
  - name: retry-on-429
    type: retry
    retryAfter: 2
    retryLimit: 3
    criteria:
      - condition: $statusCode == 429
  - name: fail-hard
    type: end
```

This retries on `429 Too Many Requests` up to 3 times, then proceeds to the failure-ending action if retries are exhausted or the guard does not match. The delay is 2 seconds unless a non-negative integer `Retry-After` response header overrides it. An omitted `retryLimit` performs one retry; explicit limits are exact, and bounded execution uses the declared effective retry budgets with 10 levels of sub-workflow nesting to prevent runaway execution.

### Goto with Criteria Guards

```yaml
onSuccess:
  - name: handle-created
    type: goto
    stepId: verify-created
    criteria:
      - condition: $statusCode == 201
  - name: handle-existing
    type: goto
    stepId: update-existing
    criteria:
      - condition: $statusCode == 200
```

Actions are evaluated in order — the first match wins. An action with no criteria acts as a catch-all.

## Input Validation

Workflow inputs are validated before execution begins:

1. **Default injection** — missing inputs are populated from schema defaults
2. **Required check** — required inputs that are missing or null produce an error
3. **Type check** — top-level values are checked for string, integer, boolean, number, array, or object type; this is not full recursive JSON Schema validation
4. **Top-level property enum check** — present values, including injected defaults, must match a declared top-level property `enum` member
5. **Undeclared input warning** — inputs not defined in the workflow schema are flagged

By default, validation issues are reported as warnings and execution continues. With `--strict-inputs`, all validation errors are fatal:

```bash
# Warns about missing 'name' input but continues
arazzo-cli run spec.yaml my-workflow

# Fails immediately if 'name' is missing
arazzo-cli run spec.yaml my-workflow --strict-inputs
```

## Sub-Workflows

`workflowId` resolves only within the same document; this runtime does not execute cross-document workflow references.

A step can invoke another workflow defined in the same spec by setting `workflowId` instead of an HTTP operation:

```yaml
workflows:
  - workflowId: parent
    steps:
      - stepId: authenticate
        workflowId: auth-flow
        parameters:
          - name: username
            value: $inputs.user
      - stepId: use-token
        operationId: $sourceDescriptions.api.protected
        parameters:
          - name: Authorization
            in: header
            value: "Bearer {$steps.authenticate.outputs.token}"
```

The child workflow executes with its own input context. A step that declares `outputs` publishes exactly those names as `$steps.<stepId>.outputs.<name>`. Inside them, `$outputs.<name>` and `$workflows.<childId>.outputs.<name>` name the child's outputs, and `outputs: {}` publishes nothing. A step with no `outputs` key publishes all of the child's outputs under the same names; this is an arazzo-cli extension. Sub-workflows can nest up to 10 levels deep. Circular calls are prevented by depth tracking.

## AsyncAPI: Kafka receive

A step can wait for the next record on a Kafka topic described by an AsyncAPI 3.0 source description:

```yaml
sourceDescriptions:
  - name: orders
    url: ./descriptions/orders.asyncapi.yaml
    type: asyncapi
workflows:
  - workflowId: order-followup
    steps:
      - stepId: await-order
        operationId: $sourceDescriptions.orders.receiveOrderPlaced
        action: receive
        timeout: 30000
        successCriteria:
          - condition: "$message.payload#/status == 'placed'"
        outputs:
          orderId: $message.payload#/orderId
```

Receivers are armed when the run starts. Without correlation filtering, the first record produced after the verbose `Kafka receiver armed` line decides the step's criteria and outputs. Run the shipped example against the pinned broker:

```bash
scripts/kafka/broker.sh up && scripts/kafka/broker.sh topic orders.placed
python3 scripts/kafka/order-server.py &
arazzo-cli run examples/kafka-order-followup.arazzo.yaml order-followup --verbose
# in another shell, once the armed line appears:
printf 'source:demo\t{"orderId":42,"status":"placed"}\n' | scripts/kafka/broker.sh produce orders.placed
```

To receive only a matching order, use the example's `order-followup-correlated` workflow with `--input orderId=42`; it filters using the message's AsyncAPI Correlation ID Object and skips other orders:

```yaml
action: receive
correlationId: $inputs.orderId
```

The trace records `correlationId` and a nonzero `skippedRecords`; `--verbose` adds `skipped=<n>` when records were skipped. Missing or malformed correlation definitions and non-scalar expected values report `RUNTIME_MESSAGE_TRANSPORT_CONFIG`; disagreeing channel-message locations report `RUNTIME_UNSUPPORTED_ASYNCAPI_TRANSPORT`.

Sending, schema validation, and consumer groups are out of scope. [docs/kafka-receive.md](docs/kafka-receive.md) has the full contract: supported document forms, server and credential configuration, timeouts and cancellation, trace fields, error codes, and the complete reproduction.

## Generating Workflows

The `generate` command scaffolds Arazzo workflows from OpenAPI 3.0.x specs. OpenAPI 3.1 and 3.2 are rejected with an error explaining that generation currently supports 3.0.x:

```bash
arazzo-cli generate --spec petstore.yaml -o petstore-crud.arazzo.yaml
```

The `crud` scenario (currently the only supported scenario) analyzes your OpenAPI spec and produces:

- A workflow per resource with Create → Read → Update → Delete steps
- Chained outputs (the `id` from Create feeds into subsequent steps)
- Realistic request bodies derived from schema examples and property types
- Authentication detection (bearer, basic, API key) applied to all steps
- Source descriptions pointing back to the original OpenAPI spec
- Standard source-qualified operation IDs or JSON Pointer targets for operations without a representable ID

The `openapiv3` model used by generation targets OpenAPI 3.0.x; documents declaring 3.1 or 3.2 are refused before parsing.

This gives you a runnable starting point that you can customize — add assertions, error handling, conditional logic, or compose into larger workflows.

## MCP Server

arazzo-cli includes a built-in [Model Context Protocol](https://modelcontextprotocol.io) (MCP) server that exposes Arazzo workflows as tools for AI agents. Any MCP-compatible client — Claude Desktop, Cursor, or custom agents — can discover and execute your workflows.

### Starting the server

`serve` is included in `arazzo-cli`. To use the standalone `arazzo-mcp` command, install it separately with `cargo install --path ./crates/arazzo-mcp --locked` from the repository root. Both take the same arguments.

```bash
# Standalone binary
arazzo-mcp examples/httpbin-get.arazzo.yaml

# Or via the CLI subcommand
arazzo-cli serve examples/httpbin-get.arazzo.yaml

# Load all specs from a directory and limit file tools to it
arazzo-cli serve --dir examples/ --allowed-dir examples/
```

The server communicates over stdio using Content-Length framed JSON-RPC 2.0 (the same transport as LSP and DAP). Newline-delimited JSON framing is also supported for simpler integrations. stdout carries only protocol messages; the startup notice, file-policy summary, and limits go to stderr.

| Flag | Default | Limits |
|------|---------|--------|
| `--allowed-dir <dir>` | parents of the startup specs | Roots for file tools and referenced documents (repeatable; replaces the defaults) |
| `--max-request-bytes <bytes>` | 262144 | One inbound JSON-RPC frame |
| `--max-pending-requests <count>` | 16 | Decoded requests waiting for the dispatcher |
| `--max-result-bytes <bytes>` | 1048576 | One serialized tool result |
| `--max-response-body-bytes <bytes>` | 4194304 | One HTTP response body |
| `--max-document-bytes <bytes>` | 4194304 | One file read by a tool |
| `--max-http-timeout <duration>` | 30s | Ceiling and default for `http_timeout_seconds` |
| `--max-execution-timeout <duration>` | 300s | Ceiling and default for `execution_timeout_seconds` |

A tool result or document over its limit fails with `MCP_LIMIT_EXCEEDED`.

### Security

**The connected MCP client is trusted.** It can execute every loaded workflow, including its API side effects, with the server process's credentials and environment. The server asks for no approval per operation; load only workflows you are willing to let the agent run, and configure your client to require approval for consequential tool calls. Every startup prints this on stderr.

Restricted:

- File reads by tools and referenced documents, to the configured roots, on every platform: lexical `..` escapes, dot-prefixed names, non-regular files, and paths that resolve outside a root are denied
- Inbound request frame size and the pending-request backlog
- Tool result size and HTTP response body size
- Document size
- HTTP and execution timeout ceilings
- Cancellation of in-flight and queued runs when the client disconnects or cancels
- Credential redaction in failure text

Not restricted:

- Which hosts a workflow may contact, including localhost and private networks
- DNS rebinding
- Broker connections discovered through Kafka metadata
- Memory used by already-parsed values
- A local process changing files while they are being read
- Anything a connected client does with the capabilities you granted

`--allowed-dir` is a path restriction, not a sandbox. For stronger isolation, run the server in a container or VM with only the required directories mounted read-only, narrowly scoped credentials, and outbound network rules enforced outside the process. Follow the [official MCP local-server security guidance](https://modelcontextprotocol.io/docs/tutorials/security/local-server-security). See [SECURITY.md](SECURITY.md) for the security policy and private vulnerability reporting.

### Available tools

**Workflow execution**

| Tool | Description |
|------|-------------|
| `list_workflows` | Discover all workflows across loaded specs (IDs, summaries, inputs, outputs) |
| `describe_workflow` | Inspect inputs, outputs, steps and sources. Use the exact `file` from `list_workflows` to select a document. |
| `run_workflow` | Execute a workflow with optional `file`, `inputs`, `dry_run`, `parallel`, and timeout options. Use the boolean `dry_run: true` for preview. Unknown arguments and malformed controls fail before execution. |
| `validate_spec` | Validate an Arazzo spec YAML file and return any errors and warnings, each with its `kind`, including `nonTextualResponseBody` |

**Authoring assistance**

| Tool | Description |
|------|-------------|
| `describe_openapi` | Inspect an OpenAPI spec — returns endpoints, schemas, and auth schemes |
| `generate_workflow` | Generate Arazzo CRUD workflows from an OpenAPI spec with chained steps, auth, and realistic request bodies |
| `generate_example` | Generate a realistic example value from a JSON Schema using name/format/enum heuristics |

### Claude Desktop configuration

Add to your `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "arazzo": {
      "command": "arazzo-mcp",
      "args": ["path/to/your/workflows.arazzo.yaml"]
    }
  }
}
```

### Example: executing a workflow

An AI agent discovers and executes a workflow:

1. Agent calls `list_workflows` → sees `get-origin` workflow
2. Agent calls `describe_workflow(workflow_id: "get-origin")` → learns it takes no inputs, outputs `origin` and `url`
3. Agent calls `run_workflow(workflow_id: "get-origin")` → gets `{"kind":"success","outputs":{"origin":"1.2.3.4","url":"https://httpbin.org/get"}}`

The agent never constructs raw HTTP requests — all multi-step orchestration, expression evaluation, retry logic, and error handling is managed by the Arazzo spec.

### Example: generating a workflow from an OpenAPI spec

An AI agent creates a new Arazzo workflow from scratch:

1. Agent calls `describe_openapi(file_path: "petstore.openapi.yaml")` → sees 5 endpoints, `Pet`/`PetInput` schemas, `ApiKeyAuth`
2. Agent calls `generate_workflow(file_path: "petstore.openapi.yaml")` → gets a complete Arazzo YAML with chained CRUD steps and realistic payloads
3. Agent calls `generate_example(schema: {"type":"object","properties":{"name":{"type":"string"},"email":{"type":"string","format":"email"}}})` → gets `{"name":"Jane Doe","email":"user@example.com"}`

## Safety and Correctness

arazzo-cli is designed to be reliable and predictable:

- **No unsafe code** — `#![forbid(unsafe_code)]` is enforced across the entire workspace. All concurrency uses safe abstractions (`Arc`, `Mutex`, `tokio::sync`, `CancellationToken`)
- **Error-handling lints** — workspace Clippy lints deny `unwrap_used` and `expect_used`; tests and benchmarks can explicitly allow them. This is not a guarantee that execution cannot panic
- **Stable trace ordering** — parallel step records are ordered by level and step order; timing and live response data can vary
- **Bounded execution** — declared effective retry budgets, 10 sub-workflow nesting levels, configurable per-request and overall timeouts, and a 10 MiB default response-body cap prevent runaway workflows
- **Best-effort redaction** — trace files filter recognized sensitive keys (`authorization`, `token`, `password`, `secret`, `cookie`, `api-key`, etc.) and common secret patterns in non-JSON response text; review artifacts before sharing
- **Rate limiting** — a built-in token-bucket rate limiter defaults to 10 requests/sec with a burst of 20 per client; it is not a global quota across processes

## Programmatic API

The `arazzo-runtime` crate exposes a Rust API for embedding the engine in other tools. The engine uses an async streaming architecture — execution produces a channel of events that consumers can process in real-time.

### EngineBuilder

```rust
use arazzo_runtime::{EngineBuilder, EngineEvent};

let spec_path = std::path::Path::new("examples/httpbin-get.arazzo.yaml");
let spec = arazzo_validate::parse(spec_path)?;
let config = arazzo_runtime::ClientConfig::default();
let inputs = std::collections::BTreeMap::new();
let my_observer = std::sync::Arc::new(MyObserver); // Defined below
let engine = EngineBuilder::new(spec)
    .source_base_dir(spec_path.parent().unwrap_or(std::path::Path::new(".")))
    .client_config(config)          // Custom HTTP settings
    .parallel(true)                 // DAG-based parallel execution
    .dry_run(false)                 // Actually send requests
    .trace(true)                    // Record trace events
    .strict_inputs(true)            // Fatal input validation
    .max_response_bytes(5_242_880)   // 5 MiB response limit
    .observer(my_observer)          // Rich event callbacks
    .build()?;

let handle = engine.execute("get-origin", inputs);

// Collect all events and await the final result
let result = handle.collect().await;
for event in &result.events {
    match event {
        EngineEvent::Observer(obs) => { /* fine-grained lifecycle events */ }
        EngineEvent::TraceStep(step) => { /* per-step trace records */ }
        _ => {}
    }
}
let outputs = result.outputs?; // BTreeMap<String, Value>
```

### ExecutionObserver

Implement the `ExecutionObserver` trait to receive fine-grained lifecycle events without polling:

```rust
use arazzo_runtime::{ExecutionObserver, ObserverEvent};

struct MyObserver;

impl ExecutionObserver for MyObserver {
    fn on_event(&self, event: &ObserverEvent) {
        match event {
            ObserverEvent::StepStarted { workflow_id, step_id, .. } => { }
            ObserverEvent::RequestPrepared { method, url, .. } => { }
            ObserverEvent::CriterionEvaluated { condition, passed, .. } => { }
            ObserverEvent::StepCompleted { duration, outputs, .. } => { }
            ObserverEvent::WorkflowCompleted { duration, outputs, .. } => { }
            _ => {}
        }
    }
}
```

Observer events include: `StepStarted`, `RequestPrepared`, `RequestSent`, `CriterionEvaluated`, `RetryScheduled`, `StepCompleted`, `SubWorkflowStarted`, and `WorkflowCompleted`.

Observers receive events in the order they appear in the execution's event stream, in every mode. Under parallel execution, each step's first `StepStarted` arrives when its level starts. Everything else the level's steps emit, including `RequestPrepared`, `RequestSent`, and `CriterionEvaluated`, arrives in step order once the level finishes.

The internal API types (`EngineEvent`, `ExecutionHandle`, `RuntimeError`, `TraceStepRecord`, etc.) are versioned as `api_v1` with a documented stability contract — backward-compatible additions are allowed, but type shape changes require a version bump.

## Repository Layout

For responsibility boundaries and the path from document to execution evidence,
start with the [system architecture](docs/system-architecture.md). The
[extension guide](docs/extension-guide.md) explains how to evolve those owners;
proposed agent-facing capabilities are labeled Draft in the linked plans.

```text
crates/
  arazzo-spec              Arazzo domain model types
  arazzo-validate          YAML parser + structural validation
  arazzo-expr              Expression parser/evaluator
  arazzo-runtime           Execution engine + debug controller
  arazzo-generate          OpenAPI 3.0.x workflow generation
  arazzo-cli               CLI binary
  arazzo-mcp               MCP server (Model Context Protocol) for AI agents
  arazzo-debug-adapter     DAP server (Debug Adapter Protocol)
vscode-arazzo-debug/       VS Code debugger extension (TypeScript)
examples/                  Runnable workflow specs (see examples/README.md)
testdata/                  Test fixtures
docs/schemas/              JSON Schemas for --json output formats
spec/                      Vendored specification sources and fetch script
```

## Building from Source

**Prerequisites:** `rustup`. The repository pins Rust 1.98.1 for development and
release builds via `rust-toolchain.toml`; the minimum supported Rust version
(MSRV) for source builds remains 1.88.

```bash
git clone https://github.com/strefethen/arazzo-cli.git
cd arazzo-cli
./spec/fetch.sh
cargo build --workspace --locked
cargo test --workspace --locked
```

Quality gates (run by CI on every push):

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```

CI also runs `cargo audit`, locked MSRV verification (Rust 1.88), and locked
Rust 1.98.1 cross-platform builds (Linux, macOS, Windows).

Rust 1.88 is a supported compatibility boundary, not the compiler used to cut
releases. Any future MSRV increase should be intentional, tested, and called out
in the release notes.

## Contributing

Issues, bug reports, and feature requests are welcome.

This is a personal, single-maintainer project. Outside PRs are welcome as illustrations of a bug or proposed fix, but won't be merged directly. I'll independently decide whether and how to address submissions. See [CONTRIBUTING.md](CONTRIBUTING.md) for details before spending time on a change.

## Acknowledgments

Built with these open-source crates:

- [clap](https://crates.io/crates/clap) — CLI argument parsing
- [reqwest](https://crates.io/crates/reqwest) — HTTP client
- [tokio](https://crates.io/crates/tokio) — async runtime
- [serde](https://crates.io/crates/serde) / [serde_json](https://crates.io/crates/serde_json) — serialization
- [serde_yaml_ng](https://crates.io/crates/serde_yaml_ng) — YAML parsing
- [yaml-rust2](https://crates.io/crates/yaml-rust2) — YAML event parsing with source positions (debug adapter)
- [openapiv3](https://crates.io/crates/openapiv3) — OpenAPI 3.0.x spec model used by generation
- [uppsala](https://crates.io/crates/uppsala) — XPath evaluation
- [schemars](https://crates.io/crates/schemars) — JSON Schema generation
- [regex](https://crates.io/crates/regex) — regular expressions
- [url](https://crates.io/crates/url) — URL parsing and manipulation

## License

[MIT](LICENSE)
