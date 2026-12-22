use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::trace::{parse_trace_max_body_bytes, TRACE_BODY_PREVIEW_DEFAULT_BYTES};

#[derive(Parser, Debug)]
#[command(name = "arazzo")]
#[command(
    version,
    about = "Execute Arazzo 1.0 and 1.1 workflows",
    long_about = "Execute, validate, inspect, generate, and test Arazzo 1.0 and 1.1 workflows.\n\nFor agents: use --json for machine-readable output, use schema <command> to discover the JSON contract, and use run --dry-run --json before a live run.",
    after_help = "For agents:\n  1. Discover workflows: arazzo-cli catalog <dir> --json or arazzo-cli list <spec> --json\n  2. Inspect one workflow: arazzo-cli show <workflow-id> --dir <dir> --json\n  3. Inspect steps: arazzo-cli steps <spec> <workflow-id> --json\n  4. Check output contracts: arazzo-cli schema <command>\n  5. Plan execution: arazzo-cli run <spec> <workflow-id> --dry-run --json\n  6. Record a live run with --trace <trace.json>. Try arazzo-cli replay <trace.json> --json when the captured data is sufficient\n  7. Expose workflows to agents: arazzo-cli serve --dir <dir> --allowed-dir <dir>\n\nAll commands support global --json for stable stdout where a JSON contract exists. Diagnostics go to stderr."
)]
pub struct Cli {
    /// Emit machine-readable JSON on stdout when the command has a JSON contract.
    #[arg(long, global = true)]
    pub json: bool,

    /// Emit diagnostic progress to stderr without changing JSON stdout.
    #[arg(short = 'v', long, global = true)]
    pub verbose: bool,

    #[arg(
        long,
        global = true,
        help = "Promote warnings to errors for validate only. For runtime input checks use --strict-inputs on run or test"
    )]
    pub strict: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Execute a workflow from an Arazzo spec.
    #[command(
        after_help = "For agents:\n  - Prefer --json for parseable success/error envelopes.\n  - Use --dry-run --json to preview requests without sending HTTP traffic.\n  - Use --trace <trace.json> to capture redacted replay evidence.\n  - Use schema run to inspect the JSON output contract."
    )]
    Run {
        /// Path to an Arazzo YAML or JSON spec file.
        spec: String,

        /// workflowId to execute from the spec.
        workflow_id: String,

        /// Execute a single step within the workflow (auto-resolves dependencies)
        #[arg(long = "step")]
        step: Option<String>,

        /// Skip dependency resolution when using --step (isolated execution)
        #[arg(long = "no-deps", requires = "step")]
        no_deps: bool,

        /// String input as key=value. Environment variables in values are expanded.
        #[arg(short = 'i', long = "input")]
        input: Vec<String>,

        /// JSON-typed input as `key=<json-value>`, preserving numbers, booleans, arrays, and objects.
        #[arg(long = "input-json")]
        input_json: Vec<String>,

        /// Input read from a file, as `name=path[;type=<media-type>][;filename=<name>]`: bytes when the input's schema declares no type, the file's UTF-8 text or its base64/base64url (per `contentEncoding`) when it declares `type: string`. The path is taken literally up to the first `;type=` or `;filename=`. Repeatable.
        #[arg(long = "input-file", value_name = "NAME=PATH")]
        input_file: Vec<String>,

        /// Maximum size in bytes of one --input-file, enforced while reading (default: 10485760 = 10 MiB)
        #[arg(
            long = "max-input-file-size",
            value_name = "BYTES",
            default_value_t = arazzo_runtime::DEFAULT_MAX_RESPONSE_BYTES
        )]
        max_input_file_size: usize,

        /// Write a bytes workflow output to a file when the run succeeds, as `outputName=path`. The output must be declared by the workflow and the target directory writable, checked before the run starts; an existing file is replaced atomically, and a non-bytes or absent output is an error. Repeatable.
        #[arg(long = "output-file", value_name = "NAME=PATH")]
        output_file: Vec<String>,

        /// Per-request HTTP timeout, for example 500ms, 30s, or 2m.
        #[arg(
            short = 't',
            long = "http-timeout",
            default_value = "30s",
            value_parser = parse_duration_value
        )]
        http_timeout: Duration,

        /// Per-workflow execution timeout, for example 30s, 5m, or 1h.
        #[arg(
            long = "execution-timeout",
            default_value = "5m",
            value_parser = parse_duration_value
        )]
        execution_timeout: Duration,

        /// Custom HTTP header, as 'Name: value' or Name=value. Repeatable. An x-operation step
        /// sends it only to a host its url names.
        #[arg(short = 'H', long = "header")]
        header: Vec<String>,

        /// OpenAPI file used to resolve operationId targets. Repeatable.
        #[arg(long = "openapi")]
        openapi: Vec<String>,

        /// Expression evaluation diagnostics: off, warn, or error.
        /// Workflow-output warnings are always reported; error fails on them.
        #[arg(
            long = "expr-diagnostics",
            value_enum,
            default_value_t = ExpressionDiagnosticsMode::Off
        )]
        expr_diagnostics: ExpressionDiagnosticsMode,

        /// Enable parallel step execution where dependencies allow it.
        #[arg(long)]
        parallel: bool,

        /// Build and print the request plan without sending HTTP requests.
        #[arg(long = "dry-run")]
        dry_run: bool,

        /// Make input validation errors fatal (missing required fields, type mismatches, enum assertions)
        #[arg(long = "strict-inputs")]
        strict_inputs: bool,

        /// Write a redacted trace.v2 JSON file for replay and debugging.
        #[arg(long = "trace")]
        trace: Option<String>,

        /// Write a versioned JSON artifact with declared outputs and step history.
        #[arg(long = "export-run", value_name = "PATH")]
        export_run: Option<String>,

        /// Maximum decoded response body text bytes stored per trace step.
        #[arg(
            long = "trace-max-body-bytes",
            default_value_t = TRACE_BODY_PREVIEW_DEFAULT_BYTES,
            value_parser = parse_trace_max_body_bytes
        )]
        trace_max_body_bytes: usize,

        /// Maximum response body size in bytes (default: 10485760 = 10 MiB)
        #[arg(long = "max-response-size")]
        max_response_size: Option<usize>,

        /// Disable TLS certificate verification for one host or host:port. Repeatable; scoped, unlike --insecure.
        #[arg(long = "insecure-host", value_name = "HOST[:PORT]")]
        insecure_host: Vec<String>,

        /// Disable TLS certificate verification for ALL hosts (curl -k parity). Prefer --insecure-host.
        #[arg(long = "insecure")]
        insecure: bool,

        /// Follow redirects that downgrade https to http (refused by default).
        #[arg(long = "allow-downgrade-redirects")]
        allow_downgrade_redirects: bool,

        /// Maximum redirect hops to follow per request.
        #[arg(long = "max-redirects", default_value_t = arazzo_runtime::DEFAULT_MAX_REDIRECTS)]
        max_redirects: usize,

        /// Silence transport warnings on stderr. Structured warning entries remain in --json output and traces.
        #[arg(
            long = "no-transport-warnings",
            env = "ARAZZO_NO_TRANSPORT_WARNINGS",
            value_parser = clap::builder::FalseyValueParser::new()
        )]
        no_transport_warnings: bool,
        /// SASL username for Kafka servers that declare a supported scheme (also ARAZZO_KAFKA_USERNAME). The password is read only from ARAZZO_KAFKA_PASSWORD; there is no flag.
        #[arg(
            long = "kafka-username",
            value_name = "USER",
            env = "ARAZZO_KAFKA_USERNAME"
        )]
        kafka_username: Option<String>,

        /// Use TLS for Kafka servers whose protocol is plain `kafka` (`kafka-secure` servers always use TLS).
        #[arg(long = "kafka-tls")]
        kafka_tls: bool,

        /// PEM file with additional CA certificate(s) trusted for Kafka broker verification.
        #[arg(long = "kafka-ca-cert", value_name = "PEM")]
        kafka_ca_cert: Option<PathBuf>,

        /// Bound on connecting, authenticating, and snapshotting offsets before the first step, for example 10s.
        #[arg(
            long = "kafka-connect-timeout",
            value_name = "DURATION",
            default_value = "30s",
            value_parser = parse_duration_value
        )]
        kafka_connect_timeout: Duration,

        /// Choose the AsyncAPI server for a source description listing several eligible Kafka servers, as <source>=<server-key>. Repeatable.
        #[arg(long = "asyncapi-server", value_name = "SOURCE=KEY")]
        asyncapi_server: Vec<String>,
    },
    /// Replay a recorded trace.v2 file with deterministic response injection
    #[command(
        after_help = "For agents:\n  - Replay uses recorded responses. Redaction or truncation can prevent faithful reproduction.\n  - Use --json for parseable replay success/error envelopes.\n  - Use schema replay to inspect the JSON output contract."
    )]
    Replay {
        /// Path to trace.v2 JSON file
        trace: String,

        /// Override spec path from trace.run.specPath
        #[arg(long = "spec")]
        spec: Option<String>,

        /// Override workflow id from trace.run.workflowId
        #[arg(long = "workflow-id")]
        workflow_id: Option<String>,

        #[arg(
            long = "execution-timeout",
            default_value = "5m",
            value_parser = parse_duration_value
        )]
        execution_timeout: Duration,

        /// OpenAPI file used to resolve operationId targets (repeatable)
        #[arg(long = "openapi")]
        openapi: Vec<String>,
    },
    /// Validate an Arazzo spec and report structural errors.
    #[command(
        after_help = "For agents:\n  - Use --json for structured valid/error output.\n  - Use schema validate to inspect the JSON output contract."
    )]
    Validate {
        /// Path to an Arazzo YAML or JSON spec file.
        spec: String,
        /// Choose the AsyncAPI server for a source description listing several eligible Kafka servers, as SOURCE=KEY. Repeatable.
        #[arg(long = "asyncapi-server", value_name = "SOURCE=KEY")]
        asyncapi_server: Vec<String>,
    },
    /// List workflow IDs and summaries from one Arazzo spec.
    #[command(
        after_help = "For agents:\n  - Use --json to receive an array of workflows.\n  - Follow with show or steps for deeper inspection.\n  - Use schema list to inspect the JSON output contract."
    )]
    List {
        /// Path to an Arazzo YAML or JSON spec file.
        spec: String,
    },
    /// Scan a directory for Arazzo specs and summarize available workflows.
    #[command(
        after_help = "For agents:\n  - Use --json to receive an array of catalog entries.\n  - Follow with show <workflow-id> --dir <dir> --json.\n  - Use schema catalog to inspect the JSON output contract."
    )]
    Catalog {
        /// Directory containing .yaml or .yml Arazzo specs.
        dir: String,
    },
    /// Show one workflow's inputs, steps, and outputs from a spec directory.
    #[command(
        after_help = "For agents:\n  - Use --json to inspect inputs, outputs, and step summaries.\n  - Use steps <spec> <workflow-id> --json when you only need step rows.\n  - Use schema show to inspect the JSON output contract."
    )]
    Show {
        /// workflowId to find in the catalog directory.
        workflow_id: String,
        /// Directory containing Arazzo spec files.
        #[arg(long = "dir", default_value = ".")]
        dir: String,

        #[arg(
            long,
            conflicts_with = "dir",
            help = "Inspect one exact spec path without scanning a directory"
        )]
        spec: Option<String>,
    },
    /// List steps within a workflow
    #[command(
        after_help = "For agents:\n  - Use --json to receive an array of step rows.\n  - Use show <workflow-id> --dir <dir> --json when you need workflow inputs and outputs too.\n  - Use schema steps to inspect the JSON output contract."
    )]
    Steps {
        /// Path to an Arazzo YAML or JSON spec file.
        spec: String,

        /// workflowId whose steps should be listed.
        workflow_id: String,
    },
    /// Generate Arazzo workflows from an OpenAPI specification
    #[command(
        after_help = "generate writes YAML only: to --output (a .yaml or .yml path) or to stdout. It does not support --json."
    )]
    Generate {
        #[arg(long = "spec", help = "Path to an OpenAPI 3.0.x spec in YAML or JSON")]
        spec: String,

        /// Generation scenario
        #[arg(long = "scenario", default_value = "crud")]
        scenario: String,

        /// Write YAML to this .yaml or .yml file instead of stdout
        #[arg(short = 'o', long = "output")]
        output: Option<String>,
    },
    /// Print JSON Schema for a command's --json output
    Schema {
        #[arg(help = "Schema target. Omit this argument to list available targets.")]
        command: Option<String>,
    },
    /// Run Arazzo specs as tests and report results
    #[command(
        after_help = "For agents:\n  - Use --json for a structured test report regardless of --format.\n  - Directories are scanned recursively for .arazzo.json, .arazzo.yaml, and .arazzo.yml.\n  - Use schema test to inspect the JSON output contract."
    )]
    Test {
        /// Spec files or directories to test (directories scanned recursively
        /// for .arazzo.json / .arazzo.yaml / .arazzo.yml)
        #[arg(required = true)]
        paths: Vec<String>,

        /// Output format (overridden to json when --json is set)
        #[arg(long, value_enum, default_value_t = TestFormat::Tap)]
        format: TestFormat,

        /// Key=value inputs for all workflows
        #[arg(short = 'i', long = "input")]
        input: Vec<String>,

        /// JSON-typed inputs (`key=<json-value>`)
        #[arg(long = "input-json")]
        input_json: Vec<String>,

        /// Input read from a file, as `name=path[;type=<media-type>][;filename=<name>]`: bytes when the input's schema declares no type, the file's UTF-8 text or its base64/base64url (per `contentEncoding`) when it declares `type: string`. The path is taken literally up to the first `;type=` or `;filename=`. Repeatable.
        #[arg(long = "input-file", value_name = "NAME=PATH")]
        input_file: Vec<String>,

        /// Maximum size in bytes of one --input-file, enforced while reading (default: 10485760 = 10 MiB)
        #[arg(
            long = "max-input-file-size",
            value_name = "BYTES",
            default_value_t = arazzo_runtime::DEFAULT_MAX_RESPONSE_BYTES
        )]
        max_input_file_size: usize,

        /// Per-request HTTP timeout
        #[arg(
            short = 't',
            long = "http-timeout",
            default_value = "30s",
            value_parser = parse_duration_value
        )]
        http_timeout: Duration,

        /// Per-workflow execution timeout
        #[arg(
            long = "execution-timeout",
            default_value = "5m",
            value_parser = parse_duration_value
        )]
        execution_timeout: Duration,

        /// Custom HTTP headers
        #[arg(short = 'H', long = "header")]
        header: Vec<String>,

        /// Additional OpenAPI spec files for operationId resolution
        #[arg(long = "openapi")]
        openapi: Vec<String>,

        /// Expression evaluation diagnostics
        /// Workflow-output warnings are always reported; error fails on them.
        #[arg(
            long = "expr-diagnostics",
            value_enum,
            default_value_t = ExpressionDiagnosticsMode::Off
        )]
        expr_diagnostics: ExpressionDiagnosticsMode,

        /// Parallel step execution within each workflow
        #[arg(long)]
        parallel: bool,

        /// Make input validation errors fatal (missing required fields, type mismatches, enum assertions)
        #[arg(long = "strict-inputs")]
        strict_inputs: bool,

        /// Maximum response body size in bytes
        #[arg(long = "max-response-size")]
        max_response_size: Option<usize>,

        /// Stop on first failure
        #[arg(long)]
        fail_fast: bool,

        #[arg(long, help = "Fail if no test cases ran across all suites")]
        require_tests: bool,

        /// Regex filter on workflow IDs
        #[arg(long)]
        filter: Option<String>,

        /// Disable TLS certificate verification for one host or host:port. Repeatable; scoped, unlike --insecure.
        #[arg(long = "insecure-host", value_name = "HOST[:PORT]")]
        insecure_host: Vec<String>,

        /// Disable TLS certificate verification for ALL hosts (curl -k parity). Prefer --insecure-host.
        #[arg(long = "insecure")]
        insecure: bool,

        /// Follow redirects that downgrade https to http (refused by default).
        #[arg(long = "allow-downgrade-redirects")]
        allow_downgrade_redirects: bool,

        /// Maximum redirect hops to follow per request.
        #[arg(long = "max-redirects", default_value_t = arazzo_runtime::DEFAULT_MAX_REDIRECTS)]
        max_redirects: usize,

        /// Silence transport warnings on stderr. Structured warning entries remain in --json output.
        #[arg(
            long = "no-transport-warnings",
            env = "ARAZZO_NO_TRANSPORT_WARNINGS",
            value_parser = clap::builder::FalseyValueParser::new()
        )]
        no_transport_warnings: bool,
        /// SASL username for Kafka servers that declare a supported scheme (also ARAZZO_KAFKA_USERNAME). The password is read only from ARAZZO_KAFKA_PASSWORD; there is no flag.
        #[arg(
            long = "kafka-username",
            value_name = "USER",
            env = "ARAZZO_KAFKA_USERNAME"
        )]
        kafka_username: Option<String>,

        /// Use TLS for Kafka servers whose protocol is plain `kafka` (`kafka-secure` servers always use TLS).
        #[arg(long = "kafka-tls")]
        kafka_tls: bool,

        /// PEM file with additional CA certificate(s) trusted for Kafka broker verification.
        #[arg(long = "kafka-ca-cert", value_name = "PEM")]
        kafka_ca_cert: Option<PathBuf>,

        /// Bound on connecting, authenticating, and snapshotting offsets before the first step, for example 10s.
        #[arg(
            long = "kafka-connect-timeout",
            value_name = "DURATION",
            default_value = "30s",
            value_parser = parse_duration_value
        )]
        kafka_connect_timeout: Duration,

        /// Choose the AsyncAPI server for a source description listing several eligible Kafka servers, as <source>=<server-key>. Repeatable.
        #[arg(long = "asyncapi-server", value_name = "SOURCE=KEY")]
        asyncapi_server: Vec<String>,
    },
    /// Start an MCP server for AI agent integration
    #[command(
        after_help = "For agents:\n  - Load specs with positional files, --dir, or both.\n  - Use --allowed-dir to constrain file access exposed through MCP tools.\n  - This command speaks MCP over stdio; stdout is reserved for protocol messages."
    )]
    Serve {
        /// Arazzo spec files to load
        specs: Vec<String>,

        /// Directory containing .arazzo.json, .arazzo.yaml, or .arazzo.yml files to load
        #[arg(long = "dir")]
        dir: Option<String>,

        #[arg(
            help = "Replace default MCP file roots (repeatable); defaults are startup-spec parents; tool reads deny dot-prefixed descendants"
        )]
        #[arg(long = "allowed-dir")]
        allowed_dir: Vec<String>,

        #[command(flatten)]
        limits: ServeLimitArgs,
    },
}

#[derive(Args, Debug)]
pub struct ServeLimitArgs {
    /// Largest inbound JSON-RPC frame in bytes [default: 262144]
    #[arg(long, value_name = "BYTES")]
    pub max_request_bytes: Option<usize>,

    /// Decoded requests that may wait for the dispatcher [default: 16]
    #[arg(long, value_name = "COUNT")]
    pub max_pending_requests: Option<usize>,

    /// Largest serialized tool result text in bytes [default: 1048576]
    #[arg(long, value_name = "BYTES")]
    pub max_result_bytes: Option<usize>,

    /// Largest HTTP response body in bytes [default: 4194304]
    #[arg(long, value_name = "BYTES")]
    pub max_response_body_bytes: Option<usize>,

    /// Largest file read by a tool in bytes [default: 4194304]
    #[arg(long, value_name = "BYTES")]
    pub max_document_bytes: Option<usize>,

    /// Ceiling and default for http_timeout_seconds, e.g. 30s [default: 30s]
    #[arg(long, value_name = "DURATION", value_parser = parse_duration_value)]
    pub max_http_timeout: Option<Duration>,

    /// Ceiling and default for execution_timeout_seconds, e.g. 5m [default: 300s]
    #[arg(long, value_name = "DURATION", value_parser = parse_duration_value)]
    pub max_execution_timeout: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum TestFormat {
    Json,
    Junit,
    Tap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum ExpressionDiagnosticsMode {
    Off,
    Warn,
    Error,
}

pub fn parse_duration_value(raw: &str) -> Result<Duration, String> {
    if let Ok(seconds) = raw.parse::<u64>() {
        return Ok(Duration::from_secs(seconds));
    }
    humantime::parse_duration(raw).map_err(|err| format!("invalid timeout \"{raw}\": {err}"))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    /// Every subcommand needs a `sweep_<name>` case in
    /// `tests/cli_json_errors.rs`, so a new command cannot skip the `--json`
    /// error object unnoticed.
    #[test]
    fn every_subcommand_has_a_json_error_sweep_case() {
        let sweep = include_str!("../tests/cli_json_errors.rs");
        let missing: Vec<String> = Cli::command()
            .get_subcommands()
            .map(|cmd| cmd.get_name().replace('-', "_"))
            .filter(|name| !sweep.contains(&format!("fn sweep_{name}()")))
            .collect();
        assert!(
            missing.is_empty(),
            "subcommands without a sweep case in tests/cli_json_errors.rs: {missing:?}"
        );
    }
}
