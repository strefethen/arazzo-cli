---
status: completed
epic: epic:ac-b52ac
created: 2026-12-12
completed: 2026-12-21
---

# Raw HTTP steps with Redocly’s x-operation

**Seed.** Steve asked “Why do we require a description that seems arbitrarily mean”
and “How are other authoring tools handling this?” After reviewing Redocly’s
approach, he asked “Write this as a plan into Arazzo CLI repos plans/current folder”.
On 2026-12-13 he set the direction: “Having specs, especially valid ones is
often a luxury and I want to offer an Arazzo CLI that’s more flexible and
allows for mixing raw requests of any kind with OpenAPI backed requests.” On
2026-12-21 he asked for review rounds “until you are satisfied that we have
the most accretive solution for raw API calls for Arazzo specifications”, then
decomposition and implementation with testing “bounded to the implementation
with final testing of both raw and spec'ed API calls”.

## Outcome and non-goals

An author can write a raw HTTP request as a Step: a method and a URL, with
the parameters, body, criteria and outputs any Step has. Raw steps mix freely
with OpenAPI-backed steps in one workflow, and a workflow may consist of raw
steps alone. A raw step behaves like an operationPath step in every respect
except where its method and URL come from. `show`, `steps` and MCP describe
show each raw step’s method and URL.

Adopt Redocly’s spelling. Reuse the standard target grammar, the value
resolver, the URL builder and the HTTP engine. Add no URL machinery, no output
field and no schema change.

Non-goals: method guessing, URL-shaped operationPath, implicit OpenAPI
fabrication, a second workflow language, automatic fallback when a standard
operation fails to resolve, changes to Sonos Hub, import or export
converters, generator changes, any claim of full Respect compatibility, a
per-step portability warning, a URL composer of our own, and changes to
`docs/index.html`, which is reviewed in the release commit. Also out: a
destination allowlist (D3), origin-bound credentials, which the accepted
[origin credential policy](../assessments/origin-credential-policy.md) owns
for every step kind (D4), and suppressing secret-bearing URLs beyond today’s
redaction (D6).

## Why this shape

- **`x-operation`, chosen.** Two tools execute it with the same two fields,
  upstream points this need at extensions, and a search of public Arazzo
  documents found no rival spelling. The facts are below.
- **Describe the endpoint.** A minimal OpenAPI file plus operationId works
  today and stays the portable answer. The seed rejects it as the only route.
- **Wait for the standard.** The open 1.2 proposal for function targets
  drafted a bare-HTTP profile and cut it before posting. Nothing has landed,
  and new standard syntax is outside this repository’s authority.
- **URL-shaped operationPath.** Contradicts the Step Object and reopens
  finding F1 of the
  [conformance audit](../assessments/arazzo-spec-conformance-audit.md).
- **A spelling of our own.** No other tool would read it.

## Decision-relevant facts

The Sonos Hub investigation found 100 legacy operation paths across 30 files.
74 point to four documented Hub operations. The other 26 call external
services, and some use path parameters, query strings, credentials, XML
selectors or plain HTTP on the local network. Those are the requests this plan
must be able to express.

**Ecosystem, read on 2026-12-21.** Evidence for interoperability only.

- [Redocly’s page](https://redocly.com/docs/respect/extensions/x-operation)
  requires `url` and `method`. Its code at
  [aa49ec0](https://github.com/Redocly/redocly-cli/tree/aa49ec03e85cc561d00f08b27ee2f0c85ad5ae08)
  models a closed two-field object with ten method names in all-upper or
  all-lower case. It evaluates expressions in the url first, then fills
  `{name}` from `in: path` parameters in the result, unencoded, and trims a
  trailing slash. `parameters` and `requestBody` are ordinary step fields and
  `in` is required. It keeps `sourceDescriptions` required and non-empty, and
  rejects a standard target beside x-operation.
- [RapiDoc](https://github.com/rapi-doc/RapiDoc/blob/master/sites/rapi-flow/docs/extensions.mdx)
  adopts the same field: “`method` is any HTTP method, in any case” and “a
  path parameter fills its `{name}` in the URL.”
- When Redocly proposed the field upstream, a maintainer answered “If it's
  something you want to utilize, then I would suggest you continue to do so
  via an extension”
  ([issue 179](https://github.com/OAI/Arazzo-Specification/issues/179#issuecomment-2074358328)).
  [Issue 523](https://github.com/OAI/Arazzo-Specification/issues/523), the
  open 1.2 proposal, would make sourceDescriptions optional unless a step
  targets an operation or channel.
- The [published 1.1 schema](https://spec.openapis.org/arazzo/1.1/schema/2026-04-15)
  requires a standard target on every step and a source description. Its
  README says the schema “is not the source of truth for the Specification.”

**Specification, from the vendored 1.1.0 text.**

- The [definition of an Arazzo Description](../../spec/arazzo/v1.1.0.html)
  says it MUST contain “a sourceDescriptions field with at least one defined
  Source Description”. The
  [Arazzo Specification Object](../../spec/arazzo/v1.1.0.html#arazzo-specification-object)
  marks the field “REQUIRED” and says “The list MUST have at least one
  entry.” Finding F21 closed that gap in August
  ([ac-a10c2](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-a10c2)).
  Decision D7 departs from all three sentences and reopens F21 on purpose.
- The [Step Object](../../spec/arazzo/v1.1.0.html#step-object) “Describes a
  single workflow step which MAY be a call to an API operation”. Its prose
  calls the target fields “mutually exclusive” and has no MUST requiring one
  of them. Of operationPath it says “The operation being referenced MUST be
  described within one of the sourceDescriptions descriptions.” The Step also
  says “This object MAY be extended with Specification Extensions.”
- [Specification Extensions](../../spec/arazzo/v1.1.0.html#specification-extensions)
  says “The field name MUST begin with x-” and “The value MAY be null, a
  primitive, an array or an object.” This permits carrying extension data. It
  supplies no standard semantics for executing x-operation.
- The Step defines parameters as “A list of parameters that MUST be passed to
  an operation or workflow as referenced by operationId, operationPath, or
  workflowId” and requestBody as “The request body to pass to an operation as
  referenced by operationId or operationPath.” The Parameter Object says “In
  all other scenarios (e.g., a step specifies an operationId), the in field
  MUST be specified” and, of `path`, “This does not include the host or base
  path of the API.” Applying these fields to a raw request is vendor behavior
  (D2, D8).

**Repository at 99dacdb.**

- `Step` keeps vendor extensions, null values included. `StepTarget` is a
  four-variant enum, and a Step with no standard target decodes with no
  target. Six matches on the target are exhaustive. About twenty other sites
  read it through a wildcard or a single-variant test; four of them need a
  decision for a raw step.
- `x-response-charset` is the existing executable Step extension. It has its
  own validator module, test cases and README section, needs no run flag, and
  a valid one raises no diagnostic.
- Parameters serialize from the Arazzo value alone, so a raw step loses
  nothing a standard step has.
- The value resolver already gives one string the literal-or-expression
  contract: a whole expression, `{$expr}` interpolation, or literal text in
  which `{name}` and a bare `$` survive untouched.
- The URL builder joins a base and a path and fills every `{name}` in the
  joined text from `in: path` parameters, percent-encoded, then checks dot
  segments. It appends `in: query` parameters to a query the URL already
  carries and refuses `in: querystring` when it carries one. It appends at
  the end of the text, so after a fragment, and trims trailing slashes from
  the base only.
- Under dry run a value that awaits a skipped response carries skipped
  provenance. A parameter value that is one direct reference to an input, a
  step output or a workflow output is shown as an `<unresolved:…>` marker
  with a warning. Any other skipped form, a pointer or an interpolation, is
  shown as its ordinary text with no unresolved warning; a pointer that does
  not resolve keeps the resolver’s own warning. The marker usually contains
  `#`, and URL redaction ends the query at the first `#`.
- The client parses every URL with `url`, adds caller default headers (`-H`)
  to every request, and strips `Authorization` and `Cookie` when a redirect
  changes host. It reports a URL it cannot parse after the request-sent
  event, and never under dry run. It sends a method in the case it is given.
- The runtime finds step dependencies by its own scan of the target,
  parameters and body, and does not depend on `arazzo-validate`. `url` is a
  dependency of the runtime and the CLI only.
- A standard step already reaches whatever host its OpenAPI `servers` entry
  names, with `-H` headers attached and no grant. The README lists under MCP
  “Not restricted: Which hosts a workflow may contact”. The origin credential
  policy is accepted and not yet implemented.
- `run`, `test`, `show` and `steps` refuse a document that has validation
  errors. `validate --strict` promotes every warning, and the site recommends
  it for CI.
- `show`, `steps` and MCP describe already carry nullable method and URL
  fields. No standard step fills the method today.
- `arazzo-validate/src/lib.rs` sits exactly at its enforced cap of 2,754
  lines and owns the empty-sourceDescriptions error and the parameter checks.
  It and `engine_http.rs` are recorded in [god-files.md](../../god-files.md),
  whose table still shows older counts.

## Decisions

Steve answered D4, D6 and D7 on 2026-12-13. The rest are recommendations his
direction to decompose accepts. D1 and D7 were narrowed, and D8 to D11 added,
in the 2026-12-21 reviews.

- **D1. `x-operation` is an executable Step target.** A Specification
  Extension, as `x-response-charset` is, and it changes no standard field’s
  meaning. A well-formed raw step raises no diagnostic, as a valid
  `x-response-charset` raises none, so `validate --strict` still passes a
  mixed workflow.
- **D2. Full reuse of `parameters` and `requestBody`.** Both apply to a raw
  step exactly as they apply to an operationPath step: every `in` location,
  `in` required, any body the runtime can encode.
- **D3. No destination grant.** A raw step follows the destination, TLS,
  cleartext-warning and redirect rules a standard step follows, on the CLI,
  MCP and the debugger alike. A grant would not stop a standard step from
  reaching the same host. The open MCP destination tickets
  ([ac-950a8](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-950a8),
  [ac-33962](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-33962)) act at
  the client, so whatever they decide covers both step kinds.
- **D4. Ambient values are uniform.** A raw step receives `-H` headers and
  workflow-level parameters as any step does. A `-H` credential therefore
  reaches every host in the run, including a host a response names (D6),
  until the origin credential policy ships for all steps.
- **D5. The target is typed.** `StepTarget` gains an `XOperation` variant
  holding the raw extension value. Every exhaustive match must then handle it.
- **D6. Every URL form, with existing redaction.** The url may be literal,
  use `{$expr}` interpolation, carry `{name}` path templates, or be one whole
  runtime expression such as a URL an earlier step returned. An interpolated
  value is inserted as text, unencoded, so a returned URL arrives intact.
  Resolved URLs are shown and redacted as any step’s are. A signed link
  returned by a step can therefore appear in traces and verbose output; the
  documentation says so.
- **D7. A raw-only document may omit source descriptions.** When a document
  has at least one raw step and no operationId, operationPath or channelPath
  step, an empty or absent sourceDescriptions is a warning, and an error under
  `--strict`. Every other document keeps today’s error. The warning says
  other tools, Redocly Respect included, require an entry. This reopens F21
  as an accepted departure and matches the direction of issue 523.
- **D8. The url is a value, then a template.** The url resolves exactly as a
  parameter value resolves. The result is the URL template the builder fills:
  `in: path` parameters fill each `{name}` in it, encoded and checked as in
  an OpenAPI path. This is Redocly’s order with our existing encoding. A
  resolved value is never evaluated again as an expression.
- **D9. One method rule.** The method is an RFC 9110 token and is sent in
  uppercase, whatever case it is written in. Redocly accepts all-upper or
  all-lower names and RapiDoc any case, and every registered HTTP method is
  uppercase. A method whose name is not uppercase cannot be sent.
- **D10. A fragment is not sent.** HTTP excludes the fragment from the
  request target, so a resolved url’s fragment is dropped before the URL is
  built. A query parameter then lands in the query.
- **D11. One scheme rule, no new dependency.** A request URL must begin with
  `http://` or `https://` in any ASCII case. The validator applies that to a
  literal url; the runtime applies it and its existing parser to the URL it
  will send.

## User-visible workflows

1. **Mix a raw request with a documented API.** Declare the API description
   once. Give the feed Step an x-operation with method GET and a URL. Select
   the returned title and pass it to a later operationId Step.
2. **Write a workflow with no description.** Every step is a raw request.
   The document declares no source descriptions and runs.
3. **Use the request features a standard step has.** A raw step takes a path
   parameter into a `{name}` template, query and header parameters, a
   workflow-level auth header, an input interpolated into the host, and a
   body on any method. `-H` headers apply.
4. **Follow a returned URL.** A step outputs a URL from its response; a later
   raw step uses that output as its whole url. The later step runs after the
   earlier one, including under parallel execution. A missing, non-string,
   relative or non-HTTP value fails that step before any request is sent, and
   the failure takes the authored recovery path as any step failure does.
5. **Inspect, then run.** `validate`, `show`, `steps`, MCP describe and
   `run --dry-run` cover a raw step as the Architecture section states. `run`
   needs no new option: timeouts, cancellation, limits, retry and failure
   actions, criteria, selectors, outputs, trace, export and replay treat the
   request as they treat any other.

## Architecture

**One classifier, in `arazzo-spec`.** `x_operation.rs` owns the extension’s
shape, the method rule (D9) and the scheme rule (D11), and is the only code
that interprets the raw value. Validation, the runtime and presentation all
call it, as they call the operationPath classifier. Accepted shape: a mapping
with exactly two fields, `method` and `url`, each a non-empty string, the
method a token. It returns the method in uppercase and the url as authored,
so what is shown is what is sent.

**Decoding.** The exact `x-operation` key selects the target even when its
value is null or malformed; a malformed extension is an invalid target, never
a missing one and never a route to another target. The value leaves the
extension map and round-trips under its own key. Beside a non-empty standard
target it fails decoding with its own message, which names x-operation.
Standard-only documents decode as before and their pinned error text does not
change.

**Resolving the url.** One runtime owner, `x_operation_target.rs`, turns the
authored url into the request URL. Request preparation calls it once before
the existing builder and once after:

1. *Resolve.* The url resolves and projects through the request admission
   the engine already built, as a parameter value does, at the location
   `x-operation.url`. An expression with no value keeps today’s
   unresolved-value errors. A result that is not a string is refused. A
   fragment is dropped (D10).
2. *Build.* The resolved string goes to the existing builder in its path
   slot with an empty base, so no byte of it is trimmed. The builder fills
   `{name}` from `in: path` parameters, appends `in: query` parameters and
   keeps its refusal of `in: querystring` on a url that already carries a
   query.
3. *Admit.* The URL the builder returns must satisfy the scheme rule and
   parse with a host.

A refusal in step 1 or 3, and a malformed target that reaches the runtime,
fail the step before dispatch under one new code,
`RUNTIME_INVALID_X_OPERATION`, routed as the unsupported-operationPath
refusal is today. Its message names the step and the failure, and carries
the authored url after the existing URL redaction whenever the target has
one. A malformed target with no string url gets the classifier’s sentence
alone, which names a field and no value. No message prints the resolved
value.
The builder’s own refusals keep their codes and texts. Template cases follow
the builder as it stands: an unfilled `{name}` stays literal, an unused path
parameter is ignored, and the dot-segment check covers the path component
only.

**Dry run.** The owner also returns the template for the request dry run
shows, and the builder fills it from the projected parameter values it
already keeps.

- A url depends on a skipped response when any expression in it has skipped
  provenance in the variable store the engine passes. For such a url only
  the non-string refusal and step 3 are suspended, and the step previews.
  The admission check and the fragment rule still apply. Every other url is
  judged under dry run as in a live run.
- Its ordinary value is turned into text as a parameter’s is, so a missing
  value is empty. The trace url, `$url` and the request-prepared event carry
  that value, as they do for any request value dry run could not resolve.
- The url shown follows the existing projection exactly. A url that is one
  direct reference to an input, a step output or a workflow output is shown
  as the unresolved marker, form-encoded as the querystring marker is, so
  appended query parameters stay in the query and stay redacted. The
  fragment rule does not apply to a marker. Its warning comes first among
  the request’s dry-run warnings.
- Any other skipped form, a pointer or an interpolation, is shown as its
  ordinary text and warned about only as a parameter value is today: no
  dry-run unresolved warning, and the resolver’s own warning when a pointer
  does not resolve. A whole-expression url with a pointer therefore previews
  as an empty url.
- Skipped provenance follows response values only. A url relayed through
  another step’s `$url` or `$request` output is judged, and fails the dry
  run where the live run would succeed. The documentation says so.

**Sites that read the target.** The six exhaustive matches gain an arm:

- The Step encoder writes the value back under its key.
- Parameter-context validation requires `in`, as for an operation.
- The two message-receive matches refuse, as they refuse an operationPath.
- CLI and MCP step presentation fill the method and URL (see Presentation).

Four non-exhaustive sites change:

- Query and querystring exclusivity: checked, as for an operation.
- Step-target validation: delegates to the raw-target checks.
- Runtime dependency scan: scans the url for step references.
- HTTP request preparation: delegates to the runtime owner.

Every other site already defaults correctly for a raw step and does not
change. Trace keeps step kind `http` and records no operation identity: the
request method and URL are in the trace once a request is prepared, and a
step refused before that is identified by its error, which names it. Message
routing is unchanged: validation rejects `action` on a raw step, and an
unvalidated one takes the message engine’s existing refusal.

**Validation.** A sibling module, as `operation_id_target.rs` is, owns the
diagnostics, all under existing kinds:

- a malformed target, as the invalid-step-target kind;
- `action` on a raw step;
- a literal url, with no expression and no template, that fails the scheme
  rule;
- expression syntax in the url, through the existing syntax checks;
- the D7 predicate. The existing source check keeps its kind and path and
  becomes a warning when the predicate holds.

**Presentation.** `show`, `steps` and MCP describe fill their existing method
and URL fields from the classifier, so a raw step reads `GET https://…` where
a standard step shows its operation. The authored url passes through the
existing URL redaction first, which masks it as it masks any URL: userinfo
and secret-named query values, the expression feeding one included, up to
the first `#`. A malformed target fills neither field. No field is added and
no schema changes. Existing sink redaction applies to traces unchanged, and
replay compares the request as it does for any step.

**Required order.** Strictly serial; each step depends on the one before.
The feature is unreachable from the CLI and MCP until step 4, because
validation keeps rejecting a raw step until then.

1. **Extract.** Move parameter-context and querystring-exclusivity
   validation out of the validator’s `lib.rs` into its own module. No
   behavior change, and the cap is left alone. It frees the headroom every
   later validator change needs.
2. **Typed target.** The classifier, the variant and decoding in
   `arazzo-spec`, with the final arm in each of the six exhaustive matches.
   Step-target validation groups the raw target with the missing one, so a
   document with x-operation still fails validation with today’s error. The
   one observable change is that a standard target beside x-operation no
   longer loads.
3. **Runtime.** Url resolution, the refusal code, dependency scanning and
   dry run, proved on the wire by runtime tests that load documents without
   the validator.
4. **Validation.** The raw-target diagnostics, querystring exclusivity and
   the D7 rule. This switches the feature on. As the last validator change
   it lowers the cap once to the measured count and records D7 in the
   conformance audit.
5. **Proof and documentation.** Both fixtures of the system success
   condition through the CLI and MCP, and every document that says the
   feature exists.

## Source layout

Extends the [workspace](../../Cargo.toml) crates and
[repository layout](../../AGENTS.md#layout) at 99dacdb, following three
existing patterns: the operationPath classifier in `arazzo-spec`, the
validator’s private sibling modules with their own cases files, and the
runtime’s `operation_target.rs` and `asyncapi_target.rs`. Paths are relative
to `crates/` unless marked repo. `+` creates, `~` modifies, and `!` marks a
recorded God file that gains no responsibility, only the edits listed. The
number is the required-order step.

    arazzo-spec/src/
      + x_operation.rs            2  Classifies the raw extension value: shape, method rule, scheme rule;
                                     in 3, the authored-url accessor for a target that did not classify
      ~ lib.rs                    2  XOperation variant, Step decode and encode, re-export; the accessor's in 3
      ~ media_type.rs             2  Its token test becomes crate-visible for the method rule
    arazzo-spec/tests/
      + x_operation.rs            2  Classifier, decoding and round trip; the accessor's cases in 3
    arazzo-validate/src/
      + parameter_context.rs      1  Parameter-context and querystring checks moved from lib.rs;
                                     the raw-step arm in 2, querystring exclusivity in 4
      + x_operation_target.rs     4  Raw-target diagnostics and the no-source predicate
      ~ step_targets.rs           2  Groups the raw target with the missing one; delegates it in 4
      ! lib.rs                    1, 4  Module lines, delegating calls and the D7 severity on the
                                     existing source check only; its line count falls
      tests/
        + cases/x_operation.rs    4  Raw-step validation cases
        ~ mod.rs                  4  Registers the cases file
    arazzo-validate/tests/
      ~ lib_rs_size_guard.rs      4  Lower the cap once
    arazzo-runtime/src/runtime_core/
      + x_operation_target.rs     3  Authored url to request URL; the URL rule; pre-dispatch refusal
      ~ deps.rs                   3  Scans the url for step references
      ~ dry_run.rs                3  The url location, first in the warning order
      ~ error.rs                  3  RUNTIME_INVALID_X_OPERATION
      ~ asyncapi_receive.rs       2  The raw target joins the refusing arm of its two matches
      ! engine_http.rs            3  Delegation and one builder parameter, listed below
    arazzo-runtime/src/
      ~ runtime_core.rs           3  Module declaration only
    arazzo-runtime/tests/
      + x_operation_steps.rs      3  Raw steps on the wire, under dry run and under replay
    arazzo-cli/src/
      ~ output.rs                 2  Method and redacted url for a raw target, with its unit test
    arazzo-cli/tests/
      + cli_x_operation.rs        5  Both fixtures through every command
    arazzo-mcp/src/
      ~ handlers.rs               2  Method and redacted url for a raw target, with its unit test
    arazzo-mcp/tests/
      + x_operation.rs            5  Both fixtures through describe and run
    repo README.md                5  ~ “Extension: x-operation” beside x-response-charset: the rules
                                     above, the new code, the risks, and how it differs from Respect
    repo AGENTS.md                5  ~ Names x-operation and the D7 departure
    repo CHANGELOG.md             5  ~ Unreleased entry
    repo god-files.md             5  ~ Measured counts and the two new owners
    repo plans/assessments/arazzo-spec-conformance-audit.md  4  ~ F21 reopened by D7; notes the extension

Nothing else changes: not `url.rs`, the client, `engine_trace.rs`, the
operationPath classifier, the CLI `handlers.rs` or `docs/schemas/`.
`arazzo-generate`, `arazzo-debug-adapter` and the VS Code extension
construct or pass targets without matching on them; the debugger runs raw
steps through the runtime.

`engine_http.rs` gains exactly this, all inside request preparation and the
URL construction it already owns:

- the target match gains the raw arm, which takes the method from the owner
  and carries the authored url with an empty base;
- once the evaluator and admission exist, one call to the owner resolves the
  url and returns the template to send, the template to show and its
  warnings, which precede the builder’s;
- the builder takes the template to show as a parameter, and its test-only
  caller passes one path for both;
- one call to the owner admits the URL the builder returned.

No x-operation parsing, URL rule, refusal text or header policy lands there.
Its record asks that new policy receive its own owner, and the owner holds
all of it. The validator’s standing approval covers its module lines and
delegating calls. Anything more in either file returns to Steve.

Dependency direction: `arazzo-cli` → `arazzo-mcp`, `arazzo-runtime`,
`arazzo-validate`, `arazzo-generate` → `arazzo-expr`, `arazzo-spec`.
`arazzo-spec` depends on no workspace crate and gains no dependency. The
runtime keeps `arazzo-validate` as a dev-dependency only. Enforced by the
crate manifests, where Cargo rejects cycles; no new CI script. The
validator’s line cap is enforced by `lib_rs_size_guard`.

## Verification and operational risks

Use hermetic tiny_http fixtures with separate API and feed origins, and
capture the method, request target, headers, body and request count at each.
The evidence must show:

- **Every URL form on the wire.** Literal, interpolated, templated and
  whole-expression urls reach the server with the path and query the author
  wrote, trailing slash included. A path parameter is encoded and cannot
  introduce a dot segment, a `$` or `{$…}` inside a resolved value arrives as
  text, a fragment is not sent, and a lowercase method is sent in uppercase.
- **A returned URL.** A signed query with repeated keys, returned by one step
  and followed by another, arrives with its query unchanged. The follower
  runs after the producer under parallel execution and previews under dry
  run, where a secret-named query parameter appended to it is redacted.
- **Every refusal sends nothing.** Malformed targets, `action` on a raw step,
  and resolved values that are missing, non-string, relative or non-HTTP. No
  `RUNTIME_INVALID_X_OPERATION` message contains a resolved value.
- **Nothing standard moved.** Every document without a raw step decodes,
  validates, runs and presents as before.

Testing is bounded, by Steve’s direction. Each ticket runs format, Clippy on
the crates it touches and only the test targets its change can reach, and
lands as one local commit. After the last ticket the workspace format,
Clippy and test gates and the five drift guards run once, with the system
success condition. The epic is then pushed once, and CI must be green. No
snapshot or schema is expected to move; explain any that does. Never call
live feeds, speakers or paid services.

Risks, each accepted by a decision above and stated in the documentation:

- A followed URL is a new request, so a response can choose a host that
  receives a `-H` credential; the header stripping that protects a redirect
  does not apply (D4). The origin credential policy is the fix.
- A signed URL returned by a step can appear in traces and verbose output
  (D6), in transport-failure and redirect-refusal messages, and in the
  builder’s existing refusal when a querystring parameter is set on a url
  that already carries a query.
- An interpolated input or response value can change the host, path or query
  of the request; only `in: path` values are encoded and checked (D6). A `#`
  in such a value drops the rest of the url (D10).
- A `{name}` inside a returned URL is filled when a path parameter of that
  name is in effect, workflow-level ones included (D8).
- Documents using x-operation are not portable Arazzo (D1, D7). Respect also
  trims a trailing slash and does not encode path values.

Roll back by reverting the feature as a unit; documents using it then fail
validation with the missing-target error.

## System success condition

From a clean checkout, two fixtures run against loopback servers.

The mixed fixture has one local API description and an undocumented feed. It
passes `validate` and `validate --strict` with no diagnostic, and previews
under `run --dry-run` with no request at either server. A live run fetches
the feed with one raw step, follows a URL the feed returned with a second,
and submits a value from that response once to the documented operation.

The raw-only fixture declares no source description and uses a path
parameter, a query parameter, a header and a body. It validates with one
warning, fails `--strict`, and runs.

Both run through MCP. Record the CLI results, the traces and the servers’
request evidence. Standard fixtures keep their results and no legacy
operationPath becomes valid.

---

**Disposition.** Accepted and decomposed on 2026-12-21 by Steve’s direction,
into [epic:ac-b52ac](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-b52ac).
Revised that day through two independent review rounds, an ecosystem check
and a recheck that found nothing blocking. D4, D6 and D7 carry Steve’s 2026-12-13 answers; D7’s
predicate was narrowed so documents without a raw step keep today’s error.
The other decisions are recommendations, which his direction to decompose
accepts together with the `engine_http.rs` edits listed under Source layout.

**Observed result.** On 2026-12-21 both fixtures ran through the CLI
(`crates/arazzo-cli/tests/cli_x_operation.rs`, 9 tests) and through MCP
(`crates/arazzo-mcp/tests/x_operation.rs`, 5 tests) on the final commit
[5c9c99c](https://github.com/strefethen/arazzo-cli/commit/5c9c99c6e55590d07695e777f8bcbfffe98dd7f0).
The mixed document fetched a feed, followed the URL the response returned
and submitted once to the documented operation on a separate origin. Both
servers’ logs were checked for method, request target, headers, body and
count. Its dry run reached neither server and `validate --strict` reported
nothing. The raw-only document validated with one warning, failed `--strict`
and ran. One workspace run passed on the assembled epic: format, strict
Clippy and `cargo test --workspace` with 2,405 passed, 0 failed and 36
ignored, the five drift guards among them, so standard fixtures keep their
results. Only `README.md`, `CHANGELOG.md` and the CLI test file changed after
that run, and the CLI target was rerun. Each ticket passed a fresh
independent review. The close notes on the five tickets hold the commands,
counts and review identities.

**Completed** on 2026-12-21 in
[e68efc1](https://github.com/strefethen/arazzo-cli/commit/e68efc12202b757b3137d11ce8c1f2644ad57835),
[643dcbc](https://github.com/strefethen/arazzo-cli/commit/643dcbc9f8e1d0a38ad08654b598ae93208c08a2),
[2e14ffd](https://github.com/strefethen/arazzo-cli/commit/2e14ffdc41e187ac1537bf3eeb0a7f210dd40dc4),
[fba3237](https://github.com/strefethen/arazzo-cli/commit/fba3237efab2ab1aaf6b9044c389dee9adfc0b1d)
and
[5c9c99c](https://github.com/strefethen/arazzo-cli/commit/5c9c99c6e55590d07695e777f8bcbfffe98dd7f0).
The credential and destination risks listed above stay open with their
owners,
[epic:ac-b4699](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-b4699) and
[ac-33962](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-33962).

**After completion, 2026-12-22.** The builder’s refusal of a querystring
parameter on a url that already carries a query now names the query’s
parameters and prints none of its values
([ac-37235](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-37235)), so
that clause of the second accepted risk no longer holds. Steve’s decision of
the same date narrowed D4: a raw step sends the client’s default headers,
`User-Agent` aside, only to an origin named by literal url text or by an
input of the workflow the caller ran
([ac-12bb0](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-12bb0)).
