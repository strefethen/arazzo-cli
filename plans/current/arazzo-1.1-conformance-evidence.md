---
status: accepted
epic: epic:ac-33d48
---

# Plan: Arazzo 1.1 Conformance Evidence and Settled Semantics

Reconciled: 2026-08-22 after adversarial transfer review. The amendments below
are accepted desired-state authority for Runtime Expression parsing and field
dispatch, action targets, operationPath presentation, XPath boundaries, and
grammar-backed evidence. They replace older ticket prose that treated current
implementation quirks or an unevaluated package candidate as settled design.

Amended: 2026-09-30, Steve-approved. Runtime Expressions and simple conditions
are parsed by one pest grammar generated from the specification's ABNF, and the
simple-condition syntax is accepted. See "Runtime Expression parsing precedes
field dispatch". Evaluation and coordinated cutover were subsequently accepted
on 2026-10-07; the accepted sections below replace the former decision gates.

## Goal

Make Arazzo 1.1.0 support auditable from the vendored specification to an
executable test. Close the implementation gaps whose required behavior is
already settled, and classify every remaining gap as fail-closed,
unsupported, or non-conformant with a durable owner. A green workspace test
run must never be mistaken for an unqualified claim of full compliance.

## Authority and current evidence

`spec/arazzo/v1.1.0.html` is the normative authority. The current implementation
and tests establish existing behavior; `plans/assessments/arazzo-spec-conformance-audit.md`
records known findings but is not a substitute for the specification.

The clauses that directly constrain this initiative include:

- Section 5.1: *"The Arazzo Specification is versioned using a
  `major.minor.patch` versioning scheme"* and the `major.minor` portion
  designates the feature set; tooling should ignore patch differences.
- Section 5.8: a field is optional only when it is not explicitly REQUIRED and
  is not governed by MUST or SHALL language.
- Section 5.8.3: each source location *"MUST be in the form of a
  URI-reference"*.
- Section 5.8.6: Parameter `value` is REQUIRED; `in` MUST be present for
  non-workflowId contexts. For workflow-target Step parameters, valid `in` is
  optional; the explicit prohibition belongs to Success/Failure Action
  parameter lists (Sections 5.8.7 and 5.8.8).
- Sections 5.8.7 and 5.8.8: action `name` and `type` are REQUIRED, Success
  Actions allow only `end`/`goto`, and Failure Actions add `retry`.
- Section 5.8.8: omitted `retryLimit` means one retry, and the limit *"MUST be
  exhausted prior to executing subsequent failure actions"*.
- Section 5.8.11: invalid criterion evaluation MUST fail; implementations
  SHOULD report the error; multiple criteria use logical AND.
- Section 5.8.6 says a Parameter value can be a constant, Runtime Expression,
  or Selector Object, and that *"Runtime expressions can be embedded within
  the string value using `{}` notation."*
- Sections 5.8.7 and 5.8.8 require an action `stepId` to reference a Step in
  the current Workflow; an external Arazzo `workflowId` uses a Runtime
  Expression naming its source description.
- Section 5.9 defines the exhaustive `expression` production and states
  `expression-string = *( literal-char / embedded-expression )` and
  `embedded-expression = "{" expression "}"`. Its `literal-char` production
  includes `$` and excludes braces.

At the accepted baseline, the workspace has 802 passing Rust tests, but only
two of the 26 golden-corpus Arazzo documents declare 1.1.0. The golden sweep
records validation diagnostics plus dry-run step ID, method, and URL. It does
not prove request bodies, parameters, outputs, actions, criteria, or live HTTP
semantics. The focused 1.1 guard proves three cross-feature paths only.

## Architectural decisions

### One traceability contract

Add a versioned, machine-readable conformance manifest under
`crates/arazzo-cli/tests/conformance/`. Split entries by owning area so
independent tickets do not contend on one file. Each entry identifies a stable
spec clause/anchor, normative level, implementation status, executable evidence,
and an owning ticket for every non-covered state. A Rust integration test
validates the manifest and is discovered by `cargo test --workspace`; no
parallel CI-only implementation is added.

Statuses are `covered`, `failClosed`, `unsupported`, and `deviation`.
`covered` requires positive and negative executable evidence. Every other
status requires an owner and cannot contribute to a full-compliance claim.
The repository's extension allowlist remains empty; `deviation` records debt,
not approval.

### Behavior remains with its owning crate

- Wire shape and lossless parsing belong to `arazzo-spec`.
- Structural and reference rejection belongs to `arazzo-validate`.
- Condition parsing belongs to `arazzo-expr`; response-aware evaluation,
  scheduling, retry, and tracing belong to `arazzo-runtime`.
- CLI, MCP, and DAP tests prove propagation and integration; they do not
  duplicate normative parsing or runtime enforcement.
- The broad golden sweep remains intentionally narrow. Focused tests own exact
  semantics, and one final integration member composes the corrected paths.

### Workflow-target Step parameter locations

Steve approved this interpretation on **2026-10-28**, resolving
[ac-1e1d0](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-1e1d0): valid `in`
values are optional on workflow-target Step parameters. Vendored
[Parameter.in](../../spec/arazzo/v1.1.0.html#parameterIn) says: “When the step,
success action, or failure action in context specifies a `workflowId`, then all
parameters map to workflow inputs.” It requires `in` in all other scenarios,
but does not prohibit it on workflow-target Steps. In contrast, both
[Success Action parameters](../../spec/arazzo/v1.1.0.html#successParameters) and
[Failure Action parameters](../../spec/arazzo/v1.1.0.html#failureParameters)
state: “The `in` field MUST NOT be used.” Preserve those action prohibitions.

Validator adoption must demonstrate parsed/direct acceptance without a Step
location-prohibition or OpenAPI-only query/querystring-exclusivity diagnostic,
with operation and action negative controls. Exact `(name, in_)` overlay identity
is unchanged. Child-input schemas and all other Parameter constraints remain unchanged.

Steve approved the runtime collision policy in [ac-b9701](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-b9701) on 2026-11-19: preserve every canonical effective declaration through evaluation, then insert evaluated values into the existing name-keyed child-input map in effective order. The last effective declaration with an exact matching name wins, including declarations whose locations differ. This is a repository policy, not a claim that the specification defines collision order. No new rejection, input representation, or fallback is introduced. Selection preserves nonmatching inherited declarations; final input mapping may collapse matching names. Verification must cover differing locations and multiple inherited declarations as well as exact Step overrides.

### Effective Step views are target-neutral model ownership

`arazzo-spec/src/effective_step.rs` is the sole syntax-neutral owner for
Workflow-to-Step inheritance. It depends on no validator, evaluator, or runtime
crate and performs no target classification, component resolution, expression
parsing, diagnostics, evaluation, or mutation. `arazzo-spec` re-exports only the
following borrowed surfaces; no generic all-concerns `EffectiveStep` facade is
authorized:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectiveParameterOrigin {
    Workflow { parameter_index: usize },
    Step { step_index: usize, parameter_index: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct EffectiveParameterRef<'a> {
    pub parameter: &'a Parameter,
    pub origin: EffectiveParameterOrigin,
}

pub fn effective_step_parameters(
    workflow: &Workflow,
    step_index: usize,
) -> Option<Vec<EffectiveParameterRef<'_>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EffectiveActionOrigin {
    Workflow { action_index: usize },
    Step { step_index: usize, action_index: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct EffectiveActionRef<'a> {
    pub action: &'a OnAction,
    pub origin: EffectiveActionOrigin,
}

pub fn effective_step_success_actions(
    workflow: &Workflow,
    step_index: usize,
) -> Option<Vec<EffectiveActionRef<'_>>>;

pub fn effective_step_failure_actions(
    workflow: &Workflow,
    step_index: usize,
) -> Option<Vec<EffectiveActionRef<'_>>>;
```

Parameter identity is the exact case-sensitive `(name, in_)` pair, including
`None`. Every Step target receives non-overridden Workflow declarations in
Workflow order followed by every Step declaration in Step order. Duplicate
declarations remain visible for validators; an invalid index returns `None`,
and an empty valid view returns `Some(empty)`.

Success and Failure Action lists remain independent and use exact
case-sensitive `name` identity. Their public borrowed/provenance surface is
fixed above, but effective ordering, invalid-duplicate defense, and the mapping
between effective ordinals and declaration indexes remain gated by
[ac-908bc](https://sonos.scapedeck.com/docs/ac-tickets/ac-908bc). Action
implementation tickets must be revisioned to the accepted rows before
lower-cost dispatch. Validators and runtimes consume these canonical references
through local path/context adapters rather than rebuilding inheritance.

### Runtime Expression parsing precedes field dispatch

`arazzo-expr/src/runtime_expression.rs` is the sole lexical owner for Arazzo
1.1 Runtime Expressions. `arazzo-spec` remains independent of expression
parsing. Both `arazzo-validate` and `arazzo-runtime` consume the published
`arazzo-expr` parser; neither adds a regex, prefix heuristic, or second grammar.
Adding the direct `arazzo-validate` dependency on `arazzo-expr` is accepted. It
is acyclic because `arazzo-expr` does not depend on `arazzo-validate`.

The base Runtime Expression parser exposes a borrowed, read-only contract:

```rust
pub fn parse_runtime_expression(
    input: &str,
) -> Result<ParsedRuntimeExpression<'_>, RuntimeExpressionError>;
```

The parsed expression keeps its AST private and exposes only the raw input,
namespace, local Step output reference, source-description reference, and
component reference needed by evaluator, validator, and dependency consumers.
Names borrow from the input; no returned value is self-referential.

Runtime Expressions and simple conditions are parsed by one pest grammar in
`arazzo-expr` (amended 2026-09-30). The Runtime Expression productions are
generated at build time from the Section 5.9 ABNF. That ABNF is committed
verbatim, except that the `expression` rule's closing parenthesis is indented
so RFC 5234 reads it as a continuation. This follows the build-time generation
already used by the `iregexp-rs` dependency. Hand-written rules hold only
accepted decisions: the namespace-exact source forms, the simple-condition
grammar, and its operand boundary. Parsing consumes the full input and uses no
regex. Parse work is linear in input length, and a call-budget test asserts
this. Condition nesting is bounded before parsing. No prefix-end iterator
exists: simple-condition operands reuse the generated productions, and only the
four unbounded terminals have condition-context variants that stop at the
accepted boundary.

Dotted `identifier` values are greedy: `$inputs.foo.bar` names the
single input `foo.bar`; nested access uses `#/bar`. Step, Workflow, and source
names use the strict no-dot identifier. A source-description expression splits
once after that strict source name and retains the entire nonempty remaining
reference ID. JSON Pointer escapes are validated, including rejection of
`~2`. Namespace-specific source forms remain exact; the shared-looking ABNF
does not authorize `$message.query` or `$request.payload`. Keyword literals
match case-insensitively, as ABNF quoted strings do (RFC 5234 Section 2.3), so
`$STATUSCODE` and `$Inputs.x` are valid. This applies to namespace prefixes,
source keywords such as `header.`, `outputs`, and component types. Names and
identifiers remain case-sensitive values (accepted 2026-09-30).

Expression-string classification is a separate parser that depends on this
base parser and on the accepted result of
[ac-d1e2f](https://sonos.scapedeck.com/docs/ac-tickets/ac-d1e2f). That decision
is accepted and recorded here. On 2026-08-23 Steve selected the
explicit-compatibility literal-brace classification: only the two-byte
sequence `{$` opens an embedded-expression candidate, and every other brace —
a `{` not followed by `$`, and any raw `}` outside an open candidate — is
literal expression-string text. This is a maintainer-owned deviation from the
published `literal-char` production, which excludes both braces from literal
text; it is not specification behavior, and the extension allowlist remains
empty. The recorded motivation is internal to the specification: the Section
5.8.14.2 JSON templated payload example contains literal braces the 1.1.0
ABNF row forbids, and no prose binds any field to the `expression-string`
production by name — but neither fact makes the compatibility row conformant.

The delimiter rule is fixed and is not part of the deviation: the first raw
`}` after `{$` is the sole span delimiter because raw `}` is excluded from
`CHAR`, HTTP `token`, both identifier productions, and JSON Pointer
`unescaped` — no Runtime Expression operand can contain it. Escaped document
text such as the six characters `\u007D` contains no raw delimiter.
`$sourceDescriptions.s.ref}tail` therefore has exactly one valid Runtime
Expression prefix, `$sourceDescriptions.s.ref`, ending before the `}`; as a
required complete expression the full string is rejected because `}tail`
remains unconsumed, and inside a template `{$sourceDescriptions.s.ref}tail`
is that span followed by the literal text `tail`.

Representative classification outcomes under the accepted row:

- `{$inputs.pet_id}` — template span; evaluates.
- `{"petOrder": {"petId": "{$inputs.pet_id}"}}` — template; the JSON braces
  are literal text and only the `{$inputs.pet_id}` span evaluates.
- `{name}`, `a{b`, `a}b`, `}`, `{}` — literal text; no candidate, no error.
- `pay in $USD` — literal; bare `$` outside braces stays literal.
- `{$inputs.pet_id` — reserved candidate with no closing raw `}`:
  classification error; no partial evaluation.
- `{$}`, `{$name}`, `{$inputs.a{b}` — exactly delimited candidates whose
  bodies the canonical Runtime Expression parser rejects: classification
  error; no partial evaluation.
- `$sourceDescriptions.s.ref}tail` in a required-expression field —
  `invalidExpression`.

Conformance disposition for the deviation: the literal-brace row is recorded
in the manifest as `deviation` with
[ac-27ced](https://sonos.scapedeck.com/docs/ac-tickets/ac-27ced) as evidence
owner. No grammar-only `covered` claim may cite `literal-char` while this
deviation stands; that same evidence ticket owns the corresponding
conformance-audit finding and a drafted upstream report of the
grammar/example contradiction for maintainer filing. Embedded-span
recognition, first-raw-`}` delimiting, and full-consumption inner parsing
remain grammar-conformant surfaces claimable through `expression-string` and
`embedded-expression`.

Simple Criterion syntax is accepted (2026-09-30, Steve-approved). Section
5.8.11.1 fixes the literal types and single-quote doubling. Section 5.8.11.2
fixes the operator list (`[]` is "Index (0-based)", `.` is "Property
de-reference"). `contains`, `matches`, and `in` are not operators. The rows
below are maintainer-selected interpretations where the specification is
silent, except numbers, which Section 5.4 settles.

| Syntax | Accepted rule | Accepts | Rejects |
|---|---|---|---|
| Whitespace | Optional space, tab, CR, or LF around operators and inside `()` and `[]`; never inside an operand, number, keyword, or two-character operator | `$statusCode==200`, `( $statusCode == 200 )` | `$statusCode = = 200` |
| Precedence | `\|\|` below `&&` below comparison below postfix. `&&` and `\|\|` are n-ary, left to right. Comparisons do not chain. `!` takes one postfix operand (a group counts) and cannot be followed by a comparison operator | `A && B \|\| C` groups as `(A && B) \|\| C`; `!(A == B)`; `!A && B` | `!A == B`, `A == B == C`, `!!A`, `!` |
| Operand boundary | Deterministic, so there is no ambiguity error. Inside a condition, query/path `name`, header `token`, JSON Pointer reference tokens, and source-reference ids stop before whitespace or any of `= ! < > & \| ( ) ' [ ]` | `$request.query.x==true`; `$response.header.X\|\|$inputs.y` | `$response.header.X\|\|Y` (bare word) |
| `.` | `.` followed by `[A-Za-z0-9_-]+`, chainable on any operand. Greedy identifiers keep dots after `$inputs.x`, `$outputs.x`, and step outputs inside the name | `$response.body.items[0].id` | `$response.body.` |
| `[]` | A non-negative integer without sign or leading zero, chainable | `[0]`, `[12]` | `[-1]`, `[01]`, `['a']`, `[]` |
| Numbers | JSON (RFC 8259) numbers: Section 5.8.11.1 defers to "Data Types", and Section 5.4 bases those on JSON Schema types | `200`, `-1`, `2.5`, `2e2` | `+200`, `0200`, `.5`, `5.` |
| Literals | Lowercase `true`, `false`, `null`, not followed by an identifier character. Single-quoted strings, where `''` is the only escape and a backslash is literal | `'It''s'`, `'a\'` | `"apple"`, `$x contains 'a'`, `$x in [1]` |

Conditions nested deeper than 32 levels of `(` or `!` are a `NestingLimit`
syntax error, detected by a linear scan before parsing. Evaluation follows the
accepted contract below; parser and evaluator keep distinct ownership.

Dispatch is field-specific:

- Literal-or-expression values — recursive Parameter, Request Body,
  Replacement, and action/subworkflow Parameter values — first accept a valid
  complete expression with type preservation, then valid `{$expression}` spans
  as a string template, otherwise retain the entire string literally. Thus
  `$inputs.x` evaluates, while `$USD`, direct `$env.X`, and `pay $inputs.x` are
  literal.
- Required-expression values — Workflow/Step outputs, Selector `context`,
  Criterion `context`, and Reusable Object `reference` — require one complete
  valid expression. An unknown namespace, template, malformed expression, or
  trailing text is an `invalidExpression` validation error.
- Regex, JSONPath, and XPath conditions substitute only brace-delimited Runtime
  Expressions. Unbraced `$` remains native condition text.
- Simple conditions use the accepted condition grammar. Operands reuse the
  shared grammar's Runtime Expression productions; only the four unbounded
  terminals have condition-context variants. Quoted `$...` remains a string
  literal. Syntax the accepted grammar rejects fails the condition closed.
- Action IDs, dependencies, and operation targets use their specialized field
  grammar and never the generic literal-value resolver.

Malformed embedded-expression behavior and literal braces are governed only by
the accepted brace decision and the fixed first-raw-`}` delimiter rule.
Implementations must not partially evaluate a rejected candidate, consume raw
`}` as Runtime Expression content, or invent an escape syntax.
Validation and direct-evaluator error projection are specified in the dependent
tickets after that decision is recorded.

### Canonical standalone body and payload references

DEC-5 accepted 2026-10-01 in
[ac-f1e14](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-f1e14): Steve selected
**A: canonical syntax, helpful authoring feedback, and migration before
enforcement**. This amendment changes the affected architecture and order only.
The vendored [Runtime Expressions grammar](../../spec/arazzo/v1.1.0.html#runtime-expressions)
states `body-reference = "body" ["#" json-pointer ]` and
`payload-reference = "payload" ["#" json-pointer ]`. Standalone request/response
body and message payload expressions therefore accept the bare reference or
its `#` JSON Pointer suffix. Dotted/bracket member traversal is not an additional
standalone expression grammar. Simple-condition `.` ("Property de-reference")
and `[]` ("Index (0-based)") remain accepted operators under
[Operators](../../spec/arazzo/v1.1.0.html#operators) and
[Simple Conditions](../../spec/arazzo/v1.1.0.html#simple-conditions).

Required-expression outputs and Selector/Criterion contexts reject dotted
standalone forms with one structured `invalidExpression` at the owning field,
including actionable pointer guidance; they must not silently become literal
strings or null execution results. Direct evaluator callers retain the existing
null-plus-one-diagnostic API. Literal-capable Parameter/payload values keep the
accepted classifier contract: an unbraced non-expression string remains literal,
while a malformed reserved `{$...}` candidate is diagnosed. No global
leading-dollar rejection, new dotted compatibility grammar, automatic execution
rewrite, or warning-only fallback is approved.

For known nested members, `.a.b` migrates to `#/a/b`; a property literally named
`a.b` uses `#/a.b`. JSON Pointer tokens escape `~` as `~0` and `/` as `~1`, in
that order. Suggestions for ordinary chains state the intended interpretation;
wildcards, filters, bracket paths, and ambiguous names are not automatically
converted. The expression crate owns one additive diagnostic-only
`body_pointer_migration_hint(input: &str, error: &RuntimeExpressionError)
-> Option<String>` helper. Consumers append its optional guidance to their
existing diagnostic; it changes neither parser acceptance nor canonical error
kind/range/Display, and performs no evaluation or value classification.

Required order: complete generator output migration
[ac-a9bea](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-a9bea), authored
documentation/fixture migration
[ac-e2aaa](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-e2aaa), and shared
diagnostic guidance
[ac-5c231](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-5c231) before the
evaluator or validator consumer cutover. These are independent prerequisites
after the DEC-5 decision; shared-file writes remain serialized by reservations.
The coordinated cutover owns legacy standalone traversal removal and switches
the condition AST evaluator and runtime/debug adapter in the same candidate,
after private resolution and literal-capable dispatch are established.

The disposition is exact-grammar conformance as the desired state, claimable as
`covered` only after positive and negative executable consumer evidence. This
decision is not that evidence; current legacy behavior remains F13 deviation
debt until removed. The [local upstream-report draft](../assessments/arazzo-dotted-body-spec-report.md)
records contradictory published examples and the separate Sonos owning-repository
migration/verification gate before those consumers upgrade. No cross-repository
change or upstream publication is authorized here.

### Accepted simple-condition evaluation contract (2026-10-07)

Steve approved the complete bounded package on 2026-10-07, including the
numeric scope, null ambiguity, structural comparison order, and safe private
resolver → literal renderer → atomic public/condition/runtime/debug cutover.
This section is the ongoing desired-state authority; the
[assessment](../assessments/arazzo-expression-cutover-order.md) retains evidence
and review history only. No new dependency, precise-storage feature, arithmetic
engine, compatibility parser, or numeric sidecar map is approved. Existing
crates, `EvalContext`, JSON/YAML values, loaders and convenience signatures stay.
Typed JSONPath/XPath numeric behavior and interpolation retirement retain their
existing owners.

The vendored specification supplies these normative requirements:

- [Literals](../../spec/arazzo/v1.1.0.html#literals): “As part of a condition
  expression, you can use boolean, null, number, or string data types.”
- [Operators](../../spec/arazzo/v1.1.0.html#operators): “String comparisons
  MUST be case insensitive.”
- [Simple conditions](../../spec/arazzo/v1.1.0.html#simple-conditions):
  “Numeric strings SHOULD be coerced to numbers when compared with numeric
  operators.” Also: “null only equals itself (null == null is true).
  Comparing null with any other value evaluates to false.”
- [Evaluation errors](../../spec/arazzo/v1.1.0.html#evaluation-errors): “Then
  the condition MUST evaluate to fail, and implementations SHOULD log or
  report the error to aid debugging.”

The private resolver retains absence separately from explicit JSON null; public
expression evaluation projects absence to null and preserves existing lookup
warnings. Never infer absence from null or warning text.

#### Access, truth conversion and evaluation order

| Operation / value | Result |
|---|---|
| `.name` on an object, key present | Exact case-sensitive key lookup |
| `.name` on an object, key absent | Missing; subsequent accesses remain missing |
| `[n]` on an array, in range | Selected element |
| `[n]` on an array, out of range | Missing; subsequent accesses remain missing |
| Property access on any other present type, including explicit null | Evaluation error |
| Index access on any other present type, including explicit null | Evaluation error |
| Syntactically valid index too large for the platform index type | Out of range / missing, without allocating or expanding it |
| Boolean in final result, `!`, `&&`, or `\|\|` | Its boolean value |
| Null or missing in those positions | False |
| Number, string, array or object in those positions | Evaluation error; no implicit truthiness |

Parse the whole condition before evaluation, including branches that will be
skipped. Evaluate left to right; `&&` stops on false, `||` on true. Skipped
branches produce neither lookup warnings nor evaluation errors. Preserve
warnings from evaluated operands in encounter order; the first evaluation
error ends evaluation and makes the whole condition fail, even inside `!` or
`||`. Missing property/index alone produces no new warning; retain existing
root lookup warnings. A missing lookup is absence, not a syntax failure.

Examples: with `{ "customer": {} }`,
`$response.body.customer.address.city == null` passes. With `customer: 42`,
the same condition errors at `.address`. With `address: null`, it errors at
`.city`. `false && $inputs.absent` produces no warning; `true || (` is a
syntax error. `0`, `'false'`, arrays and objects used as final conditions
error; `!null` passes. Authors must compare non-boolean values explicitly.

#### Numeric representation and conversion

Use the existing i64/u64/finite-f64 representation. Plain integer literals and
numeric strings without fraction/exponent must fit `[-2^63, 2^64-1]`; excess
is an evaluation error, never an implicit float conversion. Fraction/exponent
forms use finite f64, with explicit rejection of overflow and nonzero underflow
to zero during condition-literal or numeric-string conversion. Existing values
already rounded by JSON/YAML loading remain represented values; this does not
add new ingestion rejection or recover their original spelling.

Compare signed/unsigned integers exactly. Float/float comparisons use the
represented values with no epsilon; signed zero compares equal. Mixed
integer/float comparisons compare the integer to the represented binary float
without rounding the integer to f64. No new package is necessary for that
bounded comparator. Decimal precision is documented as a limitation, with a
non-covered conformance disposition owned by the evaluator evidence.

Examples: `9007199254740992 == 9007199254740993` is false;
`9007199254740993 > 9007199254740992.0` is true; `1 == 1.0`, `1e3 == 1000`
and `-0 == 0` are true. `18446744073709551615` is accepted as an integer;
`18446744073709551616`, `1e400` and `1e-400` error during literal conversion.
`0.10000000000000001 == 0.1` may be true because both represent the same
float; no end-to-end decimal-exactness claim is made.

Numeric-string conversion applies to all six comparisons when exactly one
operand is a number and the other a string. The string must fully match the
existing Pest JSON-number production, without surrounding whitespace;
conversion then uses the rules above. Invalid spelling or range is an error,
not a lexical comparison. `'200' == 200` passes; `' 200 ' == 200`, `'01' == 1`
and `'NaN' < 1` error. With two strings, comparison remains case-insensitive
text comparison: `'10' < '2'` is true and `'01' == '1'` is false. This is an
explicit partial adoption of the numeric-string SHOULD: coercion is declined
for string/string comparisons to avoid content-dependent string ordering.
Record the rationale and deviation disposition; do not claim full SHOULD coverage.

#### Complete comparison matrix

`N` = bounded numeric comparison; `C` = numeric-string conversion then `N`;
`S` = Unicode-lowercase string comparison, as already accepted;
`B` = boolean identity; `A/O` = structural array/object equality;
`F` = false; `T` = true. The table is for `==` and covers every ordered type pair.

| Left \\ right | Number | String | Boolean | Null/missing | Array | Object |
|---|---|---|---|---|---|---|
| Number | N | C | F | F | F | F |
| String | C | S | F | F | F | F |
| Boolean | F | F | B | F | F | F |
| Null/missing | F | F | F | T | F | F |
| Array | F | F | F | F | A | F |
| Object | F | F | F | F | F | O |

Arrays first compare length; unequal lengths are unequal without visiting
elements. Equal-length arrays compare elements left to right and stop at the
first unequal value or error. Objects first compare exact key sets; a different
key set is unequal without visiting values. Matching objects compare values in
ascending case-sensitive key order, independent of insertion order, and stop
at the first unequal value or error. Nested values use this equality matrix,
including case-insensitive string values and numeric conversion; object keys
remain case-sensitive. Only a visited invalid numeric conversion errors.
For arrays `a=[false,"NaN"]`, `b=[true,1]`, `!($inputs.a == $inputs.b)` passes: comparison
stops before visiting the conversion. With `a=[true,"NaN"]` and the same `b`,
it errors and the negation cannot turn the error into success. Use bounded-stack
traversal for deeply nested runtime values; no unbounded recursive comparison.

For `!=`, negate successful equality for every operand pair, including null/missing.
Equality evaluation errors remain errors under both `!=` and negated `==`. For ordering (`< <= > >=`),
number/number uses `N`, number/string in either direction uses `C`, and
string/string uses `S`. Exactly one null/missing operand yields false. Both
null/missing operands, or any other type pair, produce an evaluation error.
Thus booleans and containers support equality but have no invented ordering.

**Null ambiguity, decision revised 2026-10-08:** the quoted prose above and
the example `$response.body.data != null` are ambiguous when the prose is
applied to every comparison operator. Steve explicitly rejected the previous
2026-10-07 decision because it made `!=` disagree with negated `==`. The accepted
interpretation now reads the null sentence as equality guidance, consistent
with the operator definition “Not equal” and the example. Equality and
inequality are complements whenever equality succeeds: exactly one null/missing
operand makes `==` false and `!=` true; both null/missing makes `==` true and
`!=` false. `value != null` and `!(value == null)` are equivalent non-null
guards. Existing missing propagation, dereference errors and ordering rules
remain unchanged. Retain the ambiguity as an upstream clarification draft,
without filing publicly or adding an alternate compatibility mode.

#### Results and diagnostics

The detailed condition result carries a boolean, ordered expression warnings
and an optional structured `ConditionError`. Syntax, limit and evaluation
errors produce false; ordinary false has no error. Preserve grammar-derived
UTF-8 offsets for operands, operators and accesses in private AST metadata;
no new scanner or public syntax change. Existing boolean/tuple convenience
methods delegate without inventing a second error channel.

The published surface is `ConditionEvaluation { pub result: bool,
pub warnings: Vec<ExpressionWarning>, pub error: Option<ConditionError> }`
and `ExpressionEvaluator::evaluate_condition_detailed(&self, condition: &str)
-> ConditionEvaluation`. Reuse the existing error kinds and fields.

The runtime must consume the detailed result into its existing
`CriterionEvaluation.error`, not lose the error through the tuple wrapper.
The coordinated candidate
[ac-06b3c](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-06b3c) carries the
transferred runtime/debug adapter scope: retain exact error text
`invalid simple condition at byte {byte_offset}: {message}`, explicit debugger `Err`,
invalid-breakpoint non-match, Step failure-action routing and invalid-Action
ineligibility with later Actions still eligible. These are required controls,
not duplicate downstream adapter work. Existing trace warning owners propagate it under
[ac-1946c](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-1946c), with a direct
prerequisite on the condition cutover added during reconciliation. DAP breakpoint
boolean evaluation fails closed. Ordinary trace warnings derive from the central
runtime result. For a Step success-Criterion evaluation error, the existing
`StepResult.err` carries `successCriteria[i]: {CriterionEvaluation.error}`;
ordinary false keeps no error. If no failure Action recovers the workflow,
the existing `RuntimeError.message` carries `step {step_id}: {err}` through
unchanged CLI/MCP/DAP error envelopes with the existing success-criteria-failed
code. This terminal transport does not add a successful-workflow warning channel
to MCP or DAP. Preserve response retention, ordinary failure/later-Action routing
and recoverable/action trace warnings. No new `RUNTIME_*` code or schema field.


### Accepted evaluator ownership and safe sequence (2026-10-07)

All expression implementation stays in `arazzo-expr`: canonical syntax owns
crate-private form access; private `resolution` owns parsed lookup and absence
provenance; `simple_condition::evaluation` owns AST execution and its private
numeric module owns bounded comparison. The classifier owns only syntax; the
renderer consumes parsed resolution independently of the public standalone
switch. The crate root gains only wiring/delegation and shrinks when old
dispatch/traversal is removed. These are bounded repairs/extractions of its
logged God-module responsibility, not new policy in the facade.

1. Preserve completed grammar and generator work. Complete authored-reference
   migration and pointer hints before literal dispatch or consumer tightening.
   The syntax-only expression-string classifier can land independently.
2. Prepare private parsed resolution under
   [ac-1ce2d](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-1ce2d) with explicit missing provenance and
   isolated tests. Public standalone and condition execution remain unchanged;
   the legacy route remains their sole public route. Add no parser.
3. Land literal-capable value dispatch through the classifier and private
   resolver. `$USD` and standalone dotted body text remain literal; exact
   expressions retain type and templates retain conversions/diagnostics.
   Public standalone and condition execution still use the previous routes.
4. In one reviewed candidate,
   [ac-06b3c](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-06b3c), switch public standalone evaluation to parse-once
   resolution, conditions to the AST evaluator, and runtime/debug adapters to
   detailed errors. Remove obsolete standalone traversal and condition scanners,
   including the condition-only `matches` cache/module and its benchmark; the
   accepted grammar rejects `contains`, `matches`, and `in`. Typed regex stays
   with its existing owner.
   Literal dispatch is already canonical, so its Literal class never passes
   through an intermediate null projection.
5. Existing trace, validator, and interpolation-retirement owners consume the
   resulting surfaces under their existing semantic prerequisites. Trace owns
   ordinary CLI/MCP/DAP error projection and directly depends on cutover.

The combined candidate carries the former evaluator, condition evaluator, and
runtime/debug adapter obligations. Private preparation and renderer ordering
replace their unsafe dependency chain. The legacy `interpolate_string` scanner
remains until its existing retirement owner: conformant operands retain values,
while invalid operands adopt direct-evaluator syntax corrections. Unsupported
standalone traversal through that wrapper is not preserved. Checkout writes
remain serialized with live reservations.

Each intermediate candidate proves valid postfix and pointer conditions. The
renderer proves literal dollar/dotted text and type/diagnostic preservation;
cutover rechecks those, dotted-name identity, direct standalone rejection, and
conformant legacy interpolation. Numeric proof covers endpoints, adjacent IDs,
mixed float boundaries, strict conversion errors, and documented ingestion
limits. Matrix proof covers all ordered type pairs, nested equality precedence,
missing versus null, skipped branches and errors under `!`/`||`. Compile the
benchmarks and run focused and pinned-toolchain workspace checks; independent
review assesses each exact candidate.

One hermetic HTTP workflow must show a valid condition passing and invalid
access failing with its condition location in ordinary structured CLI output.
For the invalid-access case, no recovery Action matches; MCP and DAP prove the
same terminal diagnostic and existing code through their existing error paths.
Conformance evidence retains
numeric limitations, partial SHOULD adoption, and the null contradiction as an
upstream clarification draft without public filing. Passing tests alone never
claims complete conformance. Rollback restores both evaluators together to the
previous verified state. No push, release, or cross-repository change is approved.

### Effective Step dependency ownership

Implicit dependency discovery follows effective behavior, not raw Step text.
[ac-89176](https://sonos.scapedeck.com/docs/ac-tickets/ac-89176) is the sole
syntax-neutral model owner for non-action Step expression sites. It consumes the
canonical effective Parameter view, inventories request payload/replacements,
Step success Criteria, and Step outputs with declaration provenance, nested
value path, and field mode, and performs no `$`/brace/condition parsing.
[ac-70691](https://sonos.scapedeck.com/docs/ac-tickets/ac-70691) serially extends
that same owner with effective Success/Failure Action sites after the Action
overlay decision is accepted.

**Accepted `correlationId` disposition (2026-10-28, ac-dc3f2; interpretation,
independently reviewed).** Step `correlationId` is a *literal-or-expression
value*, the same field mode as a Parameter `value`. This is the best-supported
reading of the vendored text, not specification wording: the fixed-field table
types it `string` and says it "has to be in-sync with correlationId defined in
the AsyncAPI document" (`#stepCorrelationId`); the asynchronous-success clause makes
it executable ("If correlationId is specified, only messages matching the
correlation identifier are considered", `#defining-success-for-asynchronous-steps`;
`#tool-behavior` owns the implicit-dependency rule used below); and both Step
examples write it as `$inputs.correlationId` while the paired `send` step puts
the same expression into a header. A plain string is therefore a literal
identifier, a complete Runtime Expression resolves to its typed value, and a
braced template renders to a string; the canonical expression-string
classifier owns that split. The row freezes:

- *Field mode:* literal-or-expression, like `#parameterValue`. Not opaque
  (the asynchronous-success clause requires filtering) and not a required Runtime
  Expression (the field is typed `string` and a fixed identifier is a
  legitimate value).
- *Parser and evaluator ownership:* the syntax owner
  [ac-2f84e](https://sonos.scapedeck.com/docs/ac-tickets/ac-2f84e) classifies
  the text; the runtime resolves it with the existing literal-or-expression
  resolver at receive time. The validator keeps only the existing
  applicability check (receive steps of asyncapi sources) and parses nothing.
- *`$steps` dependency treatment:* a conformant
  `$steps.<stepId>.outputs.<name>` occurrence creates an implicit Step
  dependency exactly as it does in a Parameter value; the non-action
  inventory ([ac-89176](https://sonos.scapedeck.com/docs/ac-tickets/ac-89176))
  lists `correlationId` as an expression site with this mode.
- *Runtime consumer:* the AsyncAPI receive executor. The expected value is
  the resolved Step value; the actual value is read from each received
  message at the location named by the AsyncAPI Correlation ID Object
  (`location` is an AsyncAPI runtime expression over `$message.header` /
  `$message.payload`, vendored AsyncAPI 3.0.0 "Correlation ID Object",
  resolved per message with the Traits Merge Mechanism: the message's own
  object, else the last declaring trait, one local hop into
  `components.correlationIds` allowed). Messages whose located value does
  not equal the expected value are skipped without evaluating criteria; the
  first match is the step's message; the step `timeout` bounds the whole
  wait.
  *Which location applies (repository choice, this release):* the effective
  message set is every message of the channel, for both target spellings,
  because the accepted Kafka scope refuses strict `messages` subsets and
  cannot tell message types apart on the wire. The step can therefore be
  honoured only when every channel message resolves to the **same**
  `location` text; that one location is used for every record. Channel
  messages that resolve to different locations are refused as unsupported
  (`RUNTIME_UNSUPPORTED_ASYNCAPI_TRANSPORT`); a channel where some but not
  all messages define one, or none does, is a configuration error
  (`RUNTIME_MESSAGE_TRANSPORT_CONFIG`), because the Step value must be
  "in-sync" with a document-side definition that identifies every message.
  Trying several locations per record is excluded: a value found at another
  message's location could belong to a different message type.
  *Comparison (repository choice; neither specification defines it):* both
  sides are rendered to text and compared for exact equality. Expected:
  `Value::String` as-is; `Number` and `Bool` as their JSON text; `Null`,
  arrays, and objects are a configuration error raised before any fetch
  (the identifier must be a scalar). Located: a missing location, `Null`,
  arrays, and objects never match; `String` as-is; `Number` and `Bool` as
  their JSON text. So expected `"42"` matches a located number `42` and a
  located header string `42`, which is the pairing the Step examples rely on
  (an input placed in a header by the send step, read back from a header or
  payload field). Numbers render through serde_json's canonical text, so
  `42.0` is not `42`; this is documented, not clever.
- *Direct typed Engine callers:* the model keeps `Step::correlation_id` as
  the authored string; evaluation happens only in the receive executor, so
  typed callers see no behaviour change until that executor accepts the
  field.
- *Unsupported behaviour today:* the Kafka receive executor still refuses a
  step carrying `correlationId` with `RUNTIME_UNSUPPORTED_ASYNCAPI_TRANSPORT`
  (fail-visible). That refusal is a deferral of the filter, not a competing
  semantic, and it cannot contribute to a coverage claim. Implementing the
  filter is a separate contained ticket under the Kafka receive follow-ups.
- *Evidence owner:* the conformance manifest row for `#stepCorrelationId`
  reports "interpretation; filter pending" until the receive executor
  implements it, then cites the executor's hermetic and live filter tests.

[ac-2f84e](https://sonos.scapedeck.com/docs/ac-tickets/ac-2f84e) is the only
syntax owner that turns a field-mode/text pair into ordered exact local
`$steps.<stepId>.outputs.<name>[#/pointer]` occurrences. It composes the
canonical Runtime Expression, expression-string, and simple-condition parsers;
neither `arazzo-spec`, validator, nor runtime may recreate those grammars with a
regex, prefix test, brace scan, or evaluator lookup.

[ac-fae45](https://sonos.scapedeck.com/docs/ac-tickets/ac-fae45) combines
explicit local `dependsOn` edges with parsed implicit edges in the landed
validator dependency owner and reports deterministic unknown references and
mixed cycles at their authored sites. [ac-0686b](https://sonos.scapedeck.com/docs/ac-tickets/ac-0686b)
owns runtime plans for whole Workflow, transitive target closure, and target
direct-only scopes, including stable source-index topological order and levels.
The runtime does not scan expressions or rebuild the model inventory.

Action-free full Workflow and run-step scheduling are separately settled by
[ac-c1a40](https://sonos.scapedeck.com/docs/ac-tickets/ac-c1a40) and
[ac-1bb5e](https://sonos.scapedeck.com/docs/ac-tickets/ac-1bb5e). Actionful full
and filtered control flow remain behind
[ac-a73b6](https://sonos.scapedeck.com/docs/ac-tickets/ac-a73b6); the provisional
[ac-c6a65](https://sonos.scapedeck.com/docs/ac-tickets/ac-c6a65) and
[ac-543d9](https://sonos.scapedeck.com/docs/ac-tickets/ac-543d9) bodies are not
implementation authority until that decision is accepted, every alternative or
placeholder is removed, and fresh frontier review passes. Final evidence in
[ac-f4ea8](https://sonos.scapedeck.com/docs/ac-tickets/ac-f4ea8) may call
actionful execution `covered` only with positive scheduler proof; bounded
rejection remains `unsupported` with fail-closed evidence.

This is a pre-1.0 conformance correction, not a compatibility option. The
existing `starts_with('$')` dispatch, nested-dot fallback for dotted input names,
and any secondary Runtime Expression scanners are removed without a feature
flag, fallback, warning-only mode, or extension entry.

### Action targets are identifiers, not templates

Success and Failure Action `stepId` values are literal IDs in the current
Workflow. A `workflowId` is either a literal ID in the current Arazzo document
or an exact `$sourceDescriptions.<strict-name>.<nonempty-reference-id>` form for
an external Arazzo document. Local membership is checked before interpreting a
leading `$`, because identifier regexes are recommendations rather than hard
syntax at these fields.

`step_{$inputs.target}`, `$steps...` action targets, and all other dynamic
target interpolation are non-spec behavior and are removed in separate
validator and runtime units. External Arazzo execution remains unsupported and
must fail visibly before any external target side effect. Action Parameter
values remain literal-or-expression values and keep their normal diagnostics.

### Grammar clauses are first-class evidence

The conformance-manifest contract must represent ABNF-backed claims without
inventing an RFC 2119 level. An `arazzoSpec` claim keeps its specification
anchor and supplies at least one of `normativeLevels` or `grammarRules`; both are
allowed when the claim genuinely uses both. Grammar rule names are checked
against a manifest-level allowlist with the same unknown, duplicate, and unused
guards as specification anchors. A grammar-only claim never fabricates `MUST`,
`SHALL`, or another normative keyword.

### operationPath presentation does not redefine execution

Section 5.8.5 defines `operationPath` as *"A reference to a Source Description
Object combined with a JSON Pointer to reference an operation"* and requires a
runtime expression to identify the source document. That conformant form is
presented unchanged by CLI and MCP surfaces. The repository also accepts a
runtime-only `METHOD target` form; presenting that existing form consistently
does not make it part of the Arazzo specification.

`arazzo_spec::split_operation_method` is the sole presentation classifier. It
recognizes only exact uppercase `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `HEAD`,
`OPTIONS`, or `TRACE` followed by one literal ASCII space. It returns the entire
remaining target byte-for-byte, including any additional leading space.
Lowercase or mixed-case tokens, unknown tokens, leading whitespace, and values
without that delimiter remain one raw target. CLI human/JSON output and MCP
`describe_workflow` consume this helper; neither adds a second parser.

Execution remains owned by `Engine::prepare_http_request`. For a recognized
runtime form it uses the classified method and target. Otherwise its existing
pre-resolution default is `POST` when the Step has a Request Body Object
(`request_body.is_some()`), even when its payload is absent or null, and `GET`
when the object is absent. A conformant specification-form `operationPath` is
therefore displayed raw and can still fail later through the existing visible
unsupported-resolution path. This presentation work changes no schema, public
Rust API, runtime error code, or execution semantics.

The implementation units are deliberately disjoint: one CLI unit covers list,
inspect, and their JSON contracts; one MCP unit covers `describe_workflow`.
End-to-end evidence uses a shared table containing every supported method plus
lowercase, unknown, leading-whitespace, no-delimiter, double-space, request-body
object with absent/null payload, and specification-form rows. Exact reservations
serialize either unit with contemporaneous writers of the same handler file.

### XPath is a versioned backend boundary, not a preprocessing mode

Section 5.8.11.4.4 says an XPath condition must conform to the selected version,
with XPath 3.1 as the default, and that EBV *"MUST follow the Effective Boolean
Value (EBV) semantics defined by the XPath version being used."* The current
Uppsala 0.3.0 dependency is accepted only as an explicit XPath 1.0 backend. It
must not execute omitted/default-3.1, 2.0, 3.0, 3.1, or unknown versions as 1.0,
and XML namespace text must not be rewritten before evaluation.

`runtime_core/xpath.rs` owns one private parse/version/namespace setup and two
crate-private operations:

1. read-only evaluation over original XML, expression, and declared version,
   returning owned EBV, selector normalization, and cardinality; and
2. replacement over original XML, expression, declared version, and replacement
   value, returning serialized XML.

Uppsala `Document` and `NodeId` values never leave that module. `criteria.rs`
consumes EBV; `payload.rs` retains selector/replacement dispatch, warning, and
unchanged-body policy but no backend-owned mutation state. Bare `//...`
output/debug expressions remain an explicit repository XPath 1.0 extension and
must stay covered through the debugger production caller.

XPath 3.1 adoption is not yet settled. A frontier decision gate must select or
reject a concrete backend and freeze its package/version, public APIs used,
MSRV 1.82 result, dependency and supply-chain delta, sync/owned-result boundary,
criterion/selector/replacement coverage, and unsupported-version behavior.
The implementation ticket remains blocked and is not lower-cost-ready until
that decision is accepted and the ticket is rewritten against it. No candidate
name, fallback, version coercion, or legacy namespace-stripping mode is an
accepted decision merely because it appeared in an older ticket.

### Compatibility and fail-closed policy

New tests that expose a production defect land with the behavior-owning fix,
not as a permanently red test. Unsupported conformant input must fail visibly
before an HTTP side effect. Existing non-spec forms are not treated as
precedent or silently added to an allowlist.

## Execution slices

1. Establish the conformance manifest and its workspace gate.
2. Correct settled model/validator rules for versions, source URI references,
   required Any-value presence, Parameter locations/duplicates, and action
   fixed fields.
3. Correct retry defaults/fall-through and the remaining settled criterion,
   trace, target-reference, and dependency semantics.
4. Promote the existing typed-JSONPath finding instead of duplicating it.
5. Add CLI TAP/JUnit contract tests and extend the committed 1.1 fixture across
   CLI, MCP, and DAP after the behavior members close.
6. Keep OpenAPI source-owned `operationId` routing in the OpenAPI ingestion
   epic, with the final integration member depending on it.
7. Correct the locked XPath 1.0 boundary and prove it through focused runtime
   and debugger coverage without growing the runtime God test.
8. Run the XPath 3.1 backend decision gate; only an accepted concrete dependency
   contract may unlock its implementation unit.
9. Align operationPath presentation in the disjoint CLI and MCP units without
   changing runtime routing.
10. Preserve completed Runtime Expression and condition grammar work; prepare
    private parsed resolution and complete authored-reference migration/hints.
11. Land syntax-only classification, then literal-capable rendering before the
    atomic public/condition/runtime/debug cutover; propagate ordinary trace
    diagnostics and record bounded evidence under existing downstream owners.
12. Apply the accepted expression-string brace decision through the dedicated
    expression-string parser and diagnostic-preserving renderer; apply the
    field-mode matrix through the validator, placing field-mode enforcement in
    its sibling expression module per `god-files.md`. Keep the legacy
    brace-only `interpolate_string` adapter only while action-target cleanup
    still calls it, then remove that adapter and its regex in the dedicated
    post-cleanup transition ticket.
13. Remove dynamic action targets in separate validator and runtime units before
    adding action-Parameter and subworkflow-Parameter warning transport.
14. Extend the manifest contract for grammar-backed claims, then prove the env
    namespace and embedded-expression boundaries in focused CLI targets rather
    than the CLI God test.

## Dependency policy

The manifest is the root for new members. Parameter-context validation follows
the value-presence work; action validation follows Parameter validation; retry
semantics follows action validation. The existing decimal-`retryAfter` ticket
overlaps the retry implementation and is serialized by the single-writer rule,
but it is not a semantic prerequisite. Typed criterion preprocessing follows
the existing XPath 1.0 dispatcher and typed-JSONPath rejection; trace reporting
follows preprocessing. Local
implicit dependency completion precedes cross-scope fail-closed dependency
handling. The final cross-surface guard depends on every behavior member and
the source-owned `operationId` routing ticket.

2026-08-26, Steve-directed: the source-owned `operationId` routing ticket
([ac-c5105](https://sonos.scapedeck.com/docs/ac-tickets/ac-c5105)) was split.
It now owns the runtime half only — the `arazzo-spec` classifier, the
origin-aware operation index, per-source base selection, and pre-HTTP
ambiguity rejection — and no longer depends on the validator train, making it
ready immediately (driven by GitHub issue #5 and sonos-hub's first-party
multi-source requirement). Its validate-time diagnostics half is
[ac-fd667](https://sonos.scapedeck.com/docs/ac-tickets/ac-fd667), which
carries the former ac-d15a3 dependency and follows
[ac-d15a3](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-d15a3). When the
final cross-surface guard's edges are drawn, both
halves count as the routing prerequisite.

For the Runtime Expression slice, `$env` evaluator removal and the syntax-only
parser are completed roots. Private resolver preparation follows their contracts;
literal-capable rendering follows that resolver and syntax-only classification,
after authored migration and hints. The coordinated public/condition/runtime/debug
cutover follows rendering and accepted condition syntax/semantics. The validator decomposition plan was archived on
2026-10-05, and validator work follows the incremental containment rule in
`god-files.md`. Validator field enforcement follows interpolation plus the
settled simple-condition boundary.
Action validation follows field enforcement, and runtime action-target removal
follows action validation. Runtime warning transport follows both interpolation
and action-target removal. CLI evidence follows its runtime/validator owner plus
the grammar-manifest contract.

File overlap alone is not represented as a false semantic dependency. The
single-writer repository policy still serializes overlapping implementation
work.

### Current queue authority

The 2026-10-07 re-decomposition replaces the historical ready-root snapshot.
Use live `tkt ready` and the epic transfer-audit note for current candidates;
queue eligibility does not prove implementation readiness or start clearance.
Decision tickets remain open until transfer audit and commit-backed closure.
Shared-file implementation is serialized even when prerequisites are independent.

## External owners and prerequisites

- [ac-95df9](https://sonos.scapedeck.com/docs/ac-tickets/ac-95df9) owns the
  document-identity and reference-resolution design;
  [ac-93d90](https://sonos.scapedeck.com/docs/ac-tickets/ac-93d90) follows it
  for lossless JSON Schema 2020-12 input support.
- [ac-68f7d](https://sonos.scapedeck.com/docs/ac-tickets/ac-68f7d) owns the
  unsettled duplicate-Action identity rule. The inline
  fixed-field member does not invent that rule.
- [ac-c5105](https://sonos.scapedeck.com/docs/ac-tickets/ac-c5105) remains in
  the OpenAPI ingestion epic and owns source-qualified `operationId` routing.
  Closed [ac-40602](https://sonos.scapedeck.com/docs/ac-tickets/ac-40602) is its
  source-loading baseline.
- Existing [ac-80a8f](https://sonos.scapedeck.com/docs/ac-tickets/ac-80a8f)
  must settle versioned expression semantics before the simple Criterion
  grammar is narrowed. Existing
  [ac-46638](https://sonos.scapedeck.com/docs/ac-tickets/ac-46638) must establish
  the XPath dispatcher before typed Criterion interpolation is completed.
- [ac-4c05c](https://sonos.scapedeck.com/docs/ac-tickets/ac-4c05c) owns the
  unresolved XPath 3.1 package/backend decision. The blocked implementation
  [ac-d45cd](https://sonos.scapedeck.com/docs/ac-tickets/ac-d45cd) cannot select
  a dependency or start until that decision is accepted and its contract is
  rewritten.
- [epic:ac-aeca8](https://sonos.scapedeck.com/docs/ac-tickets/ac-aeca8) owns the
  complete XPath correction sequence, including the locked 1.0 backend and the
  gated 3.1 implementation.
- [epic:ac-62307](https://sonos.scapedeck.com/docs/ac-tickets/ac-62307) owns the
  two presentation-only operationPath adapters.
- [ac-80673](https://sonos.scapedeck.com/docs/ac-tickets/ac-80673) owns only the
  canonical full-consumption Runtime Expression parser, generated from the
  specification ABNF with no prefix iterator (amended 2026-09-30);
  the reconciled private resolver and coordinated cutover migrate evaluation
  to that parser; the old evaluator ticket is transferred during re-decomposition. [ac-d1e2f](https://sonos.scapedeck.com/docs/ac-tickets/ac-d1e2f)
  settles expression-string brace classification before
  [ac-a48b1](https://sonos.scapedeck.com/docs/ac-tickets/ac-a48b1) supplies
  syntax to the renderer owned by
  [ac-28ba3](https://sonos.scapedeck.com/docs/ac-tickets/ac-28ba3). That
  renderer ticket deliberately preserves the legacy brace-only adapter until
  [ac-cd36b](https://sonos.scapedeck.com/docs/ac-tickets/ac-cd36b) removes its
  action-target caller; only then may
  [ac-bb7ab](https://sonos.scapedeck.com/docs/ac-tickets/ac-bb7ab) remove the
  adapter and regex. This ordering prevents a dependency cycle and keeps the
  temporary compatibility surface explicitly bounded.
- This plan records accepted simple Criterion syntax and evaluation. The
  completed syntax and isomorphic extraction remain baselines; the reconciled
  coordinated cutover carries standalone, condition, and runtime/debug behavior.
  [ac-7b681](https://tkt.stevetrefethen.com/docs/ac-tickets/ac-7b681) records
  bounded evaluator evidence after the behavior candidate, retaining its
  post-implementation frontier reconciliation gate.
- [ac-b8d9a](https://sonos.scapedeck.com/docs/ac-tickets/ac-b8d9a) extends the
  finite manifest for grammar-only claims. The env and interpolation surface
  tickets consume that contract; neither fabricates an RFC 2119 level.
- [ac-a7fe9](https://sonos.scapedeck.com/docs/ac-tickets/ac-a7fe9) validates
  Action targets as exact references, and
  [ac-cd36b](https://sonos.scapedeck.com/docs/ac-tickets/ac-cd36b) removes the
  runtime interpolation path before Parameter-warning transport begins.

These tickets are linked to this initiative. Decision owners are not treated as
completed implementation and do not create a false claim that their outcomes
are already settled.

## Explicit non-goals and planning gates

- Full document-set identity, `$self` base precedence, fragments/`$anchor`,
  linked Arazzo loading, and specification-form `operationPath` remain behind
  the existing document-routing design work. Their compatibility and loading
  policy are not silently decided here.
- A full JSON Schema 2020-12 runtime validator and public Success/Failure Rust
  type split require separate compatibility/dependency decisions. This epic
  records those gaps and may produce accepted designs; it does not claim they
  are implemented.
- OpenAPI `style`/`explode`/`content` serialization, AsyncAPI transport,
  `$response.query/path`, and removal of every documented legacy expression
  form are not absorbed into test infrastructure.
- No version bump, release tag, push, publication, or marketplace action.

## System success

The conformance manifest is complete for the defined Arazzo 1.1 claim surface,
validates in the normal workspace test run, and links each covered claim to
focused executable evidence. All new behavior members and the final semantic
guard pass without unrelated golden re-baselining. Remaining unsupported or
non-conformant clauses are visible, fail safely where execution is possible,
and name an owner. Release notes can then state the exact supported subset
without claiming full Arazzo 1.1.0 compliance.
