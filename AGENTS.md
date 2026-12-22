# AGENTS.md — arazzo-cli

Runtime executor for the **Arazzo Specification v1.1.0**
(<https://spec.openapis.org/arazzo/latest.html>). Rust workspace, MSRV 1.88,
`unsafe` forbidden. `CLAUDE.md` imports this file; edit this one.

Run the CLI with `--help` to discover commands and usage. None of that belongs
in this file.

## Compliance gate

**The specification is the sole authority on what an Arazzo document may contain
and what it means. Do not extend it.**

Applies to any change touching document shape, field meaning, the `$…`
expression grammar, the `successCriteria` condition grammar, or accepted
`arazzo:` versions. For those:

- **Explicit specification requirements:** follow them.
- **Implementation choices the specification leaves open:** choose documented, predictable behavior that supports ordinary user workflows.
- **Ambiguous specification meaning:** inspect normative text, examples, and maintainer discussions; select the best-supported interpretation, label it as an interpretation, and obtain independent review.
- **New document syntax or a direct contradiction of a normative requirement:** remain outside delegated authority.
- Quote the spec in your plan, from [`spec/`](spec/README.md) — verbatim
  vendored copies of the published documents, so there is no network round trip
  and no drift between what you cited and what you implemented. Do not work
  from memory; model recall of Arazzo is unreliable and is how the existing
  deviations got written.
- **`spec/` is the one citable directory.** Never cite this repo's code, docs,
  `examples/`, or `testdata/` as evidence of what the spec allows — they
  contain known non-conformances. `spec/` is exempt because it is the published
  text itself, byte-for-byte, not our description of it.
- Arazzo defers to OpenAPI by reference — "per OpenAPI constraints". The
  constraints themselves live in [`spec/oas/v3.2.0.html`](spec/oas/v3.2.0.html),
  and a rule is only half-implemented if you stop at the Arazzo sentence.
- Existing deviations are debts, not precedent. Never add one because similar
  ones exist.

Known deviations are tracked in
[`plans/assessments/arazzo-spec-conformance-audit.md`](plans/assessments/arazzo-spec-conformance-audit.md)
— read it before touching spec surface. Closing one of its findings, or
implementing a spec field we don't model yet, needs no approval.

Everything else — CLI, output formats, tracing, debugger, MCP, perf, refactors
— is ordinary work, no gate.

## Build

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
```

All three before committing. The toolchain is pinned in `rust-toolchain.toml`
and CI builds with the same version; the MSRV job builds on 1.88.

## Layout

| Crate | Notes |
|---|---|
| `arazzo-spec` | Typed model. `operation_path.rs` is the one `operationPath` classifier — runtime and validate must not each parse it. |
| `arazzo-validate` | Parse + structural validation; diagnostics carry severity, `--strict` promotes warnings to errors. |
| `arazzo-expr` | Evaluator. Namespace dispatch is the match in `evaluate_with_diagnostics`. |
| `arazzo-runtime` | Engine. `runtime_core/` = execution, `debug/` = DAP backend. |
| `arazzo-generate` | Arazzo from OpenAPI; the `openapiv3` crate models 3.0.x only. |
| `arazzo-cli` | `cli.rs` = clap defs, `handlers.rs` = bodies. **Not `main.rs`.** |
| `arazzo-mcp`, `arazzo-debug-adapter` | MCP stdio server; full DAP. |

[`spec/`](spec/README.md) holds the vendored specification documents: Arazzo
1.1.0 and 1.0.1, OpenAPI 3.2.0. Never hand-edit them — `./spec/fetch.sh`
re-downloads and rewrites `SHA256SUMS`, `--verify` checks the working copies.
The HTML is gitignored and fetched, not tracked: run `./spec/fetch.sh
--if-missing` once per clone or worktree, or the `arazzo-expr` unit tests that
`include_str!` it will not compile. That mode downloads only absent files and
never writes `SHA256SUMS`; a plain run is a deliberate refresh, not a setup
step. CI runs the plain script before building and fails if `SHA256SUMS`
changes.

`RUNTIME_*` codes (`runtime_core/error.rs`) appear in `--json` and in golden
baselines — changing one is a breaking contract change.

The VSIX in `vscode-arazzo-debug/` bundles a `--release` build of
`arazzo-debug-adapter`; build the binary before packaging.

## Expression surface (v1.1.0)

`$url` `$method` `$statusCode` `$self` ·
`$request.header|query|path.<name>` · `$request.body[#/ptr]` ·
`$response.header.<name>` · `$response.body[#/ptr]` ·
`$response.query|path.<name>` ·
`$message.header.<name>` · `$message.payload[#/ptr]` ·
`$inputs.<name>[#/ptr]` · `$outputs.<name>[#/ptr]` ·
`$steps.<id>.outputs.<name>[#/ptr]` ·
`$workflows.<id>.inputs|outputs.<name>[#/ptr]` ·
`$sourceDescriptions.<name>.<ref-id>` ·
`$components.parameters|successActions|failureActions.<name>` ·
`{$expr}` string interpolation

**This list is the spec, not our implementation.** Some entries aren't
implemented; some implemented forms aren't here. Anything absent is not Arazzo —
check the audit before using it.

`simple` conditions, complete grammar: `< <= > >= == != ! && || () [] .` over
`boolean` / `null` / `number` / `string`.

Selector Object = `context` + `selector` + `type` (`jsonpath` | `jsonpointer` |
`xpath`, string or versioned object). A mapping is a selector only if it
satisfies all three fields; otherwise it stays a literal. The spec does not say
what a selector yields for zero/one/many matches; our `null` / scalar / ordered
array normalization is a repository choice, not spec text.

`x-response-charset` on a Step is this repository's Specification Extension,
not Arazzo: it reads a response the media-type table calls bytes as text in
the named charset.

`x-operation` on a Step is Redocly's Specification Extension, not Arazzo: a raw
HTTP request, `method` and `url`, with no OpenAPI description.
`arazzo-spec/src/x_operation.rs` is its one classifier — runtime, validate and
presentation must not each parse it. A document whose operation steps are all
raw may omit `sourceDescriptions` with a warning. That is an accepted departure
from the spec (decision D7), recorded in the 2026-12-21 addendum of the
[conformance audit](plans/assessments/arazzo-spec-conformance-audit.md); it is
not precedent. A raw step sends the client's default headers only to an origin
named by literal url text or a depth-0 workflow input; the runtime's
`x_operation_target.rs` owns that rule.

## Parameter serialization

**Parameters serialize from the Arazzo value alone.** The runtime never reads
the referenced OpenAPI operation's parameter definitions — not `content`, not
`style`, not `explode`. From a source description it takes `paths`, `servers`,
`url`, and `variables`, nothing else.

That is a deliberate stance, not an oversight, and it is uniform across every
`in:` location — so don't make one location consult OpenAPI metadata because a
spec sentence mentions it. The spec sentences that do (Parameter Object:
a `querystring` value *"MUST match the media type format as expressed by the
parameter's `content` field"*) address the document author, not our serializer.

The known consequence is F16 in the conformance audit: a `querystring` value
whose operation declares a non-form media type is inserted verbatim and
unencoded. Changing the stance is a workspace-wide feature, not a per-location
fix — new ticket, not an inline decision.

## Conventions

- Generic Arazzo executor — no domain-specific logic. Smithy is out of scope.
- With `--json`, stdout carries only JSON, never YAML or prose. Every failure
  is one object, `{"kind":"error","error":…,"code":…}`, plus optional
  command-specific fields. It is built as a `CliError` and printed by `main`.
  Diagnostics go to stderr. Changing one means refreshing `docs/schemas/`.
- Hermetic tests, no network (`tiny_http` for servers).
- Spec-surface tests need a negative case rejecting the non-conformant shape,
  not just a positive one.
- Planning docs live in `plans/`, never `docs/` (user-facing).
- The release workflow publishes a version's CHANGELOG section verbatim as the
  GitHub release body, so that section *is* the release page. Open each
  `## [x.y.z]` entry with a one-line lede, an "**Upgrade if**" line, and a
  bulleted highlight list before the `###` sections. `cut-tag.sh` refuses a tag
  whose version has no section; it cannot tell a terse one from a good one.
- **Never** pipe a verification command in a background task — redirect to a file and echo $?; or set set -o pipefail in the harness's background shell.
- `docs/index.html` is the public site, deployed from `main`, and is part of
  every release: review its content in the version-bump commit and update its
  `arazzo-cli:*` meta tags. `scripts/ci/verify-site-version.sh` fails CI,
  `cut-tag.sh`, and the release workflow when they disagree with `Cargo.toml`.

`tests/` holds five drift guards: `golden_spec_baseline`, `schema_drift`,
`operation_path_agreement`, `cli_contract_snapshots`, `site_page_drift`. A
failure is the signal — don't re-baseline without knowing why output moved.
