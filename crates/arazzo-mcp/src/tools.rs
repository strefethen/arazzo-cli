//! MCP tool definitions returned by `tools/list`.

use serde_json::{json, Value};

use crate::state::ServerState;

pub(crate) const RUN_ARGUMENTS: &[&str] = &[
    "workflow_id",
    "file",
    "inputs",
    "dry_run",
    "parallel",
    "http_timeout_seconds",
    "execution_timeout_seconds",
];

/// Returns the tool definitions for the MCP `tools/list` response.
pub fn definitions(state: &ServerState) -> Vec<Value> {
    let timeouts = state.timeouts();
    vec![
        json!({
            "name": "list_workflows",
            "description": "List all available Arazzo workflows across loaded specs. Returns workflow IDs, summaries, input names, and output names.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "describe_workflow",
            "description": "Get detailed information about a specific workflow including its full input schema, output descriptions, step summaries, and source descriptions. Use this before run_workflow to discover required inputs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workflow_id": {
                        "type": "string",
                        "description": "The workflow ID to describe"
                    },
                    "file": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Exact file label returned by list_workflows. Selects a loaded document only."
                    }
                },
                "required": ["workflow_id"]
            }
        }),
        json!({
            "name": "run_workflow",
            "description": "Execute an Arazzo workflow with the given inputs and return its outputs. Use list_workflows or describe_workflow first to discover available workflows and their required inputs. Kafka SASL credentials come from the server's ARAZZO_KAFKA_USERNAME and ARAZZO_KAFKA_PASSWORD environment variables, never from tool arguments. A bytes output is returned as its descriptor, {\"kind\":\"bytes\",\"size\":<n>,\"sha256\":\"<hex>\"} with optional mediaType and filename, or {\"kind\":\"bytes\",\"redacted\":true}; bytes are never returned.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "workflow_id": {
                        "type": "string",
                        "description": "The workflow ID to execute"
                    },
                    "file": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Exact file label returned by list_workflows. Selects a loaded document only."
                    },
                    "inputs": {
                        "type": "object",
                        "description": "Workflow input values as key-value pairs"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "If true, resolve requests without sending them"
                    },
                    "parallel": {
                        "type": "boolean",
                        "description": "Execute independent steps in parallel"
                    },
                    "http_timeout_seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": timeouts.http_seconds,
                        "default": timeouts.http_seconds,
                        "description": format!("Per-request HTTP timeout in seconds (default: {})", timeouts.http_seconds)
                    },
                    "execution_timeout_seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": timeouts.execution_seconds,
                        "default": timeouts.execution_seconds,
                        "description": format!("Overall workflow execution timeout in seconds (default: {})", timeouts.execution_seconds)
                    }
                },
                "required": ["workflow_id"]
            }
        }),
        json!({
            "name": "validate_spec",
            "description": "Validate an Arazzo spec YAML file. Returns whether the spec is valid, any validation errors, and warnings, each with its kind. On a valid spec this includes nonTextualResponseBody: a step that reads $response.body as text from an operation whose local OpenAPI source declares only non-textual success responses. Source descriptions are read under the server's file policy; one it refuses or cannot load produces no warning.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Path to the Arazzo spec YAML file to validate"
                    }
                },
                "required": ["file_path"]
            }
        }),
        json!({
            "name": "generate_workflow",
            "description": "Generate Arazzo CRUD workflows from an OpenAPI spec file. Returns the generated Arazzo YAML with chained steps, authentication, and realistic request bodies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Path to the OpenAPI spec file (YAML or JSON)"
                    }
                },
                "required": ["file_path"]
            }
        }),
        json!({
            "name": "describe_openapi",
            "description": "Inspect an OpenAPI spec file. Returns endpoints (path, method, operationId, summary), schemas (name, properties, required), and authentication schemes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Path to the OpenAPI spec file (YAML or JSON)"
                    }
                },
                "required": ["file_path"]
            }
        }),
        json!({
            "name": "generate_example",
            "description": "Generate a realistic example value from a JSON Schema object. Uses smart heuristics based on field name, format, enum values, and min/max constraints.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "schema": {
                        "type": "object",
                        "description": "JSON Schema object with type, format, enum, min/max, properties, etc."
                    },
                    "field_name": {
                        "type": "string",
                        "description": "Field name for name-based heuristics (e.g., 'email', 'phone'). Defaults to 'value'."
                    }
                },
                "required": ["schema"]
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_arguments_match_advertised_properties() {
        let tools = definitions(&ServerState::empty());
        let run = tools
            .iter()
            .find(|tool| tool["name"] == "run_workflow")
            .unwrap_or_else(|| panic!("missing run_workflow"));
        let keys = run["inputSchema"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("missing properties"));
        assert_eq!(keys.len(), RUN_ARGUMENTS.len());
        assert!(RUN_ARGUMENTS.iter().all(|key| keys.contains_key(*key)));
    }
}
