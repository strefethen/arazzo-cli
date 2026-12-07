use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use arazzo_generate::{
    ensure_supported_openapi_version, parse_openapi, parse_openapi_bytes, parse_openapi_file,
    OpenApiParseError, MAX_OPENAPI_NESTING_DEPTH,
};

const YAML: &[u8] = b"openapi: 3.0.3\ninfo:\n  title: Byte parser\n  version: 1.0.0\npaths:\n  /pets:\n    get:\n      operationId: listPets\n      responses:\n        '200':\n          description: Pet list\n";
const JSON: &[u8] = br#"{
    "openapi": "3.0.3",
    "info": {"title": "Byte parser", "version": "1.0.0"},
    "paths": {"/pets": {"get": {
        "operationId": "listPets",
        "responses": {"200": {"description": "Pet list"}}
    }}}
}"#;

struct TempSpec(PathBuf);

impl TempSpec {
    fn new(bytes: &[u8]) -> std::io::Result<Self> {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "arazzo-openapi-bytes-{}-{}.yaml",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let spec = Self(path);
        file.write_all(bytes)?;
        Ok(spec)
    }

    fn path(&self) -> &str {
        match self.0.to_str() {
            Some(path) => path,
            None => panic!("temporary fixture path must be UTF-8: {:?}", self.0),
        }
    }
}

impl Drop for TempSpec {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn yaml_and_json_bytes_match_file_models() -> Result<(), Box<dyn std::error::Error>> {
    let mut models = Vec::new();
    for bytes in [YAML, JSON] {
        let file = TempSpec::new(bytes)?;
        let from_bytes = parse_openapi_bytes(bytes)?;
        let from_file = parse_openapi_file(file.path())?;
        assert_eq!(from_bytes.openapi, "3.0.3");
        assert_eq!(from_bytes.info.title, "Byte parser");
        assert_eq!(
            from_bytes
                .paths
                .paths
                .get("/pets")
                .and_then(|item| item.as_item())
                .and_then(|path| path.get.as_ref())
                .and_then(|operation| operation.operation_id.as_deref()),
            Some("listPets")
        );
        let model = serde_json::to_value(from_bytes)?;
        assert_eq!(model, serde_json::to_value(from_file)?);
        models.push(model);
    }
    assert_eq!(models[0], models[1]);
    Ok(())
}

#[test]
fn malformed_and_missing_version_errors_preserve_file_wording() -> std::io::Result<()> {
    for (bytes, detail) in [
        (
            b"not: [valid".as_slice(),
            "did not find expected ',' or ']' at line 2 column 1, while parsing a flow sequence at line 1 column 6",
        ),
        (
            b"info:\n  title: Byte parser\n  version: 1.0.0\npaths: {}\n".as_slice(),
            "missing field `openapi`",
        ),
    ] {
        let file = TempSpec::new(bytes)?;
        assert_eq!(
            parse_openapi_file(file.path()).map(|_| ()),
            Err(format!("parsing OpenAPI spec \"{}\": {detail}", file.path()))
        );
        assert_eq!(
            parse_openapi_bytes(bytes).map(|_| ()),
            Err(format!("parsing OpenAPI spec: {detail}"))
        );
    }
    Ok(())
}

#[test]
fn unsupported_versions_keep_the_actionable_message() -> std::io::Result<()> {
    for version in ["3.1.0", "3.2.0"] {
        let expected = format!(
            "generate supports OpenAPI 3.0.x, but this spec declares {version}. \
             OpenAPI 3.1/3.2 ingestion is not yet supported (these versions use \
             JSON Schema 2020-12 constructs such as `type` arrays)."
        );
        for document in [
            format!("openapi: {version}\n"),
            format!(r#"{{"openapi":"{version}"}}"#),
        ] {
            let bytes = document.as_bytes();
            let file = TempSpec::new(bytes)?;
            assert_eq!(
                parse_openapi_bytes(bytes).map(|_| ()),
                Err(expected.clone())
            );
            assert_eq!(
                parse_openapi_file(file.path()).map(|_| ()),
                Err(expected.clone())
            );
            assert_eq!(
                ensure_supported_openapi_version(bytes),
                Err(expected.clone())
            );
        }
    }
    Ok(())
}

#[test]
fn version_guard_leaves_malformed_missing_and_non_string_versions_to_typed_parser() {
    for bytes in [
        b"not: [valid".as_slice(),
        b"info: {}\npaths: {}\n".as_slice(),
        b"openapi: 3\ninfo: {}\npaths: {}\n".as_slice(),
    ] {
        assert!(ensure_supported_openapi_version(bytes).is_ok());
        assert!(parse_openapi_bytes(bytes).is_err());
    }
}

#[test]
fn file_read_error_keeps_the_supplied_path() -> std::io::Result<()> {
    let file = TempSpec::new(YAML)?;
    std::fs::remove_file(&file.0)?;
    let io_error = match std::fs::read(&file.0) {
        Err(error) => error,
        Ok(_) => panic!("removed fixture must fail to read: {}", file.path()),
    };
    assert_eq!(
        parse_openapi_file(file.path()).map(|_| ()),
        Err(format!(
            "reading OpenAPI spec \"{}\": {io_error}",
            file.path()
        ))
    );
    Ok(())
}

fn openapi_alias_bomb(document: &str) -> String {
    let leaves = vec!["0"; 1500].join(", ");
    let level = |alias: &str| vec![alias; 40].join(", ");
    format!(
        "{document}x-bomb:\n  a: &a [{leaves}]\n  b: &b [{}]\n  c: &c [{}]\n  d: [{}]\n",
        level("*a"),
        level("*b"),
        level("*c"),
    )
}

#[test]
fn admission_rejection_precedes_the_typed_openapi_parse() {
    let bomb = openapi_alias_bomb("openapi: 3.0.3\n");
    let Err(message) = parse_openapi_bytes(bomb.as_bytes()) else {
        panic!("alias bomb must be rejected");
    };
    assert!(
        message.contains("YAML node budget exceeded") && !message.contains("missing field"),
        "{message}"
    );
}

#[test]
fn alias_bomb_is_rejected_by_bytes_and_file_parsers() -> std::io::Result<()> {
    let bomb = openapi_alias_bomb(&String::from_utf8_lossy(YAML));
    assert!(bomb.len() < 8 * 1024, "bomb is {} bytes", bomb.len());
    let file = TempSpec::new(bomb.as_bytes())?;
    for result in [
        parse_openapi_bytes(bomb.as_bytes()),
        parse_openapi_file(file.path()),
    ] {
        let Err(message) = result else {
            panic!("alias bomb must be rejected");
        };
        assert!(message.contains("YAML node budget exceeded"), "{message}");
    }
    assert!(ensure_supported_openapi_version(bomb.as_bytes()).is_ok());
    Ok(())
}

#[test]
fn scalar_alias_bomb_is_rejected_by_bytes_and_file_parsers() -> std::io::Result<()> {
    let bomb = format!(
        "{}x-p: &p \"{}\"\nx-b: [{}]\n",
        String::from_utf8_lossy(YAML),
        "A".repeat(65_536),
        vec!["*p"; 2000].join(",")
    );
    let file = TempSpec::new(bomb.as_bytes())?;
    for result in [
        parse_openapi_bytes(bomb.as_bytes()),
        parse_openapi_file(file.path()),
    ] {
        let Err(message) = result else {
            panic!("scalar alias bomb must be rejected");
        };
        assert!(message.contains("YAML byte budget exceeded"), "{message}");
    }
    assert!(ensure_supported_openapi_version(bomb.as_bytes()).is_ok());
    Ok(())
}

fn openapi_number_alias_bomb() -> String {
    let yaml = String::from_utf8_lossy(YAML);
    let Some((head, paths)) = yaml.split_once("paths:") else {
        panic!("fixture must declare paths");
    };
    let bomb = format!(
        "{head}x-p: &p 1.{}\ntags: [{}]\npaths:{paths}",
        "0".repeat(65_534),
        vec!["{name: *p}"; 1000].join(", ")
    );
    assert!(bomb.len() < 80 * 1024, "bomb is {} bytes", bomb.len());
    bomb
}

#[test]
fn number_alias_bomb_is_rejected_by_bytes_and_file_parsers() -> std::io::Result<()> {
    let bomb = openapi_number_alias_bomb();
    assert!(arazzo_spec::parse_yaml_value(bomb.as_bytes()).is_ok());
    let file = TempSpec::new(bomb.as_bytes())?;
    let budget = arazzo_spec::yaml_byte_budget(bomb.len());
    for result in [
        parse_openapi_bytes(bomb.as_bytes()),
        parse_openapi_file(file.path()),
    ] {
        let Err(message) = result else {
            panic!("number alias bomb must be rejected");
        };
        assert!(
            message.contains("YAML byte budget exceeded")
                && message.contains(&format!("more than {budget} bytes")),
            "{message}"
        );
    }
    assert!(ensure_supported_openapi_version(bomb.as_bytes()).is_ok());
    Ok(())
}

fn collect_openapi_documents(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        std::fs::read_dir(dir).unwrap_or_else(|err| panic!("reading {}: {err}", dir.display()));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|err| panic!("reading {} entry: {err}", dir.display()))
            .path();
        if path.is_dir() {
            collect_openapi_documents(&path, out);
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains("openapi"))
        {
            out.push(path);
        }
    }
}

#[test]
fn every_corpus_openapi_document_parses_through_the_typed_entry_point_as_from_slice() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut documents = Vec::new();
    for dir in ["examples", "testdata"] {
        collect_openapi_documents(&root.join(dir), &mut documents);
    }
    assert!(!documents.is_empty(), "no OpenAPI corpus documents found");
    for path in documents {
        let bytes =
            std::fs::read(&path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        let typed = arazzo_spec::parse_yaml_typed::<openapiv3::OpenAPI>(&bytes)
            .map_err(|err| err.to_string());
        let plain =
            serde_yaml_ng::from_slice::<openapiv3::OpenAPI>(&bytes).map_err(|err| err.to_string());
        assert_eq!(typed, plain, "{}", path.display());
    }
}

fn openapi_with_schema_chain(wrappers: usize) -> String {
    let mut schema = String::from(r#"{"type":"string"}"#);
    for _ in 0..wrappers {
        schema = format!(r#"{{"type":"array","items":{schema}}}"#);
    }
    format!(
        r#"{{"openapi":"3.0.3","info":{{"title":"Deep","version":"1"}},"paths":{{}},"components":{{"schemas":{{"Deep":{schema}}}}}}}"#
    )
}

const DEPTH_49_MESSAGE: &str = "document nesting depth 49 exceeds the limit of 48";

#[test]
fn nesting_depth_over_the_limit_is_rejected_by_every_parse_entry() -> std::io::Result<()> {
    assert_eq!(MAX_OPENAPI_NESTING_DEPTH, 48);
    let document = openapi_with_schema_chain(45);
    assert!(matches!(
        parse_openapi(document.as_bytes()),
        Err(OpenApiParseError::NestingTooDeep {
            depth: 49,
            limit: 48
        })
    ));
    assert_eq!(
        parse_openapi_bytes(document.as_bytes()).map(|_| ()),
        Err(format!("parsing OpenAPI spec: {DEPTH_49_MESSAGE}"))
    );
    let file = TempSpec::new(document.as_bytes())?;
    assert_eq!(
        parse_openapi_file(file.path()).map(|_| ()),
        Err(format!(
            "parsing OpenAPI spec \"{}\": {DEPTH_49_MESSAGE}",
            file.path()
        ))
    );
    Ok(())
}

#[test]
fn nesting_depth_at_the_limit_parses() -> Result<(), String> {
    parse_openapi_bytes(openapi_with_schema_chain(44).as_bytes())?;
    Ok(())
}

#[test]
fn nesting_depth_rejection_precedes_the_typed_parse() {
    let document = format!(
        r#"{{"paths":{{}},"x-deep":{}{}}}"#,
        "[".repeat(48),
        "]".repeat(48)
    );
    let Err(message) = parse_openapi_bytes(document.as_bytes()) else {
        panic!("deep document without a version must be rejected");
    };
    assert!(
        message.contains(DEPTH_49_MESSAGE) && !message.contains("missing field"),
        "{message}"
    );
}

#[test]
fn every_corpus_openapi_document_stays_within_the_nesting_limit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut documents = Vec::new();
    for dir in ["examples", "testdata"] {
        collect_openapi_documents(&root.join(dir), &mut documents);
    }
    assert!(!documents.is_empty(), "no OpenAPI corpus documents found");
    for path in documents {
        let bytes =
            std::fs::read(&path).unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
        if let Err(err @ OpenApiParseError::NestingTooDeep { .. }) = parse_openapi(&bytes) {
            panic!("{}: {err}", path.display());
        }
    }
}

#[test]
fn anchors_within_the_budget_parse_like_their_expansion() -> Result<(), String> {
    let anchored = "openapi: 3.0.3\ninfo:\n  title: Anchors\n  version: 1.0.0\npaths:\n  /a:\n    get: &op\n      responses:\n        '200':\n          description: ok\n  /b:\n    get: *op\n";
    let expanded = "openapi: 3.0.3\ninfo:\n  title: Anchors\n  version: 1.0.0\npaths:\n  /a:\n    get:\n      responses:\n        '200':\n          description: ok\n  /b:\n    get:\n      responses:\n        '200':\n          description: ok\n";
    assert_eq!(
        parse_openapi_bytes(anchored.as_bytes())?,
        parse_openapi_bytes(expanded.as_bytes())?
    );
    Ok(())
}
