#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaType {
    type_: String,
    subtype: String,
    parameters: Vec<(String, String)>,
}

impl MediaType {
    pub fn parse(text: &str) -> Option<Self> {
        let essence_end = text.find(';').unwrap_or(text.len());
        let (type_, subtype) = text[..essence_end].trim_matches(is_ows).split_once('/')?;
        if !is_token(type_) || !is_token(subtype) {
            return None;
        }
        let parameters = parse_parameters(&text[essence_end..])?;
        Some(Self {
            type_: type_.to_ascii_lowercase(),
            subtype: subtype.to_ascii_lowercase(),
            parameters,
        })
    }

    pub fn type_(&self) -> &str {
        &self.type_
    }

    pub fn subtype(&self) -> &str {
        &self.subtype
    }

    pub fn essence(&self) -> String {
        format!("{}/{}", self.type_, self.subtype)
    }

    pub fn suffix(&self) -> Option<&str> {
        self.subtype
            .rsplit_once('+')
            .filter(|(base, suffix)| !base.is_empty() && !suffix.is_empty())
            .map(|(_, suffix)| suffix)
    }

    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn charset(&self) -> Option<&str> {
        self.parameter("charset")
    }

    pub fn boundary(&self) -> Option<&str> {
        self.parameter("boundary")
    }

    pub fn is_json(&self) -> bool {
        self.is("application", "json") || self.suffix() == Some("json")
    }

    pub fn is_xml(&self) -> bool {
        self.is("application", "xml") || self.is("text", "xml") || self.suffix() == Some("xml")
    }

    pub fn is_text(&self) -> bool {
        self.type_ == "text"
    }

    pub fn is_form_urlencoded(&self) -> bool {
        self.is("application", "x-www-form-urlencoded")
    }

    pub fn is_multipart_form_data(&self) -> bool {
        self.is("multipart", "form-data")
    }

    pub fn is_textual(&self) -> bool {
        self.is_json()
            || self.is_xml()
            || self.is_text()
            || self.is_form_urlencoded()
            || self.charset().is_some()
    }

    pub fn is_range(&self) -> bool {
        self.type_ == "*" || self.subtype == "*"
    }

    fn is(&self, type_: &str, subtype: &str) -> bool {
        self.type_ == type_ && self.subtype == subtype
    }
}

impl std::fmt::Display for MediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.type_, self.subtype)?;
        for (name, value) in &self.parameters {
            if is_token(value) {
                write!(f, ";{name}={value}")?;
            } else {
                write!(f, ";{name}=\"")?;
                for ch in value.chars() {
                    if ch == '"' || ch == '\\' {
                        f.write_str("\\")?;
                    }
                    write!(f, "{ch}")?;
                }
                f.write_str("\"")?;
            }
        }
        Ok(())
    }
}

pub fn is_json(content_type: &str) -> bool {
    MediaType::parse(content_type).is_some_and(|media_type| media_type.is_json())
}

pub fn is_xml(content_type: &str) -> bool {
    MediaType::parse(content_type).is_some_and(|media_type| media_type.is_xml())
}

pub fn is_form_urlencoded(content_type: &str) -> bool {
    MediaType::parse(content_type).is_some_and(|media_type| media_type.is_form_urlencoded())
}

pub fn is_multipart_form_data(content_type: &str) -> bool {
    MediaType::parse(content_type).is_some_and(|media_type| media_type.is_multipart_form_data())
}

pub const RESPONSE_CHARSET_EXTENSION: &str = "x-response-charset";

pub fn response_charset(step: &crate::Step) -> Option<&serde_yaml_ng::Value> {
    step.extensions.get(RESPONSE_CHARSET_EXTENSION)
}

pub fn charset_encoding(label: &str) -> Option<&'static encoding_rs::Encoding> {
    encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnusableResponseCharset {
    NotAString(&'static str),
    UnsupportedLabel(String),
}

impl std::fmt::Display for UnusableResponseCharset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAString(found) => write!(f, "must be a string naming a charset, not {found}"),
            Self::UnsupportedLabel(label) => {
                write!(f, "{label:?} is not a supported charset label")
            }
        }
    }
}

impl std::error::Error for UnusableResponseCharset {}

pub fn usable_response_charset(
    value: &serde_yaml_ng::Value,
) -> Result<&str, UnusableResponseCharset> {
    match value.as_str() {
        Some(label) if charset_encoding(label).is_some() => Ok(label),
        Some(label) => Err(UnusableResponseCharset::UnsupportedLabel(label.to_owned())),
        None => Err(UnusableResponseCharset::NotAString(yaml_kind(value))),
    }
}

fn yaml_kind(value: &serde_yaml_ng::Value) -> &'static str {
    use serde_yaml_ng::Value;
    match value {
        Value::Tagged(tagged) => yaml_kind(&tagged.value),
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Sequence(_) => "a list",
        Value::Mapping(_) => "a mapping",
    }
}

fn parse_parameters(mut rest: &str) -> Option<Vec<(String, String)>> {
    let mut parameters: Vec<(String, String)> = Vec::new();
    loop {
        rest = rest.trim_start_matches(is_ows);
        let Some(after_semicolon) = rest.strip_prefix(';') else {
            return rest.is_empty().then_some(parameters);
        };
        rest = after_semicolon.trim_start_matches(is_ows);
        if rest.is_empty() || rest.starts_with(';') {
            continue;
        }
        let name_end = rest.find(|ch: char| !is_tchar(ch)).unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].strip_prefix('=')?;
        if name.is_empty() {
            return None;
        }
        let value;
        (value, rest) = if let Some(quoted) = rest.strip_prefix('"') {
            parse_quoted_string(quoted)?
        } else {
            let value_end = rest.find(|ch: char| !is_tchar(ch)).unwrap_or(rest.len());
            if value_end == 0 {
                return None;
            }
            (rest[..value_end].to_owned(), &rest[value_end..])
        };
        if !parameters
            .iter()
            .any(|(existing, _)| existing.eq_ignore_ascii_case(name))
        {
            parameters.push((name.to_ascii_lowercase(), value));
        }
    }
}

fn parse_quoted_string(text: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = text.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => return Some((value, &text[index + 1..])),
            '\\' => value.push(chars.next().map(|(_, escaped)| escaped)?),
            ch if ch == '\t' || (' '..='~').contains(&ch) || !ch.is_ascii() => value.push(ch),
            _ => return None,
        }
    }
    None
}

fn is_ows(ch: char) -> bool {
    ch == ' ' || ch == '\t'
}

pub(crate) fn is_token(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_tchar)
}

fn is_tchar(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> MediaType {
        MediaType::parse(text).unwrap_or_else(|| panic!("{text:?} should parse"))
    }

    #[test]
    fn type_subtype_and_parameter_names_are_case_insensitive() {
        let media_type = parsed("Application/JSON; CharSet=UTF-8");
        assert_eq!(media_type.essence(), "application/json");
        assert_eq!(media_type.type_(), "application");
        assert_eq!(media_type.subtype(), "json");
        assert_eq!(media_type.charset(), Some("UTF-8"));
        assert_eq!(media_type.parameter("CHARSET"), Some("UTF-8"));
        assert!(media_type.is_json());
        assert!(parsed("TEXT/Plain").is_text());
    }

    #[test]
    fn structured_syntax_suffixes_classify_json_and_xml() {
        assert_eq!(parsed("application/problem+json").suffix(), Some("json"));
        assert!(parsed("application/problem+json").is_json());
        assert!(parsed("application/vnd.api+JSON").is_json());
        assert!(parsed("application/atom+xml").is_xml());
        assert!(parsed("application/rss+xml").is_xml());
        assert!(parsed("text/xml").is_xml());
        assert!(parsed("application/xml").is_xml());
        assert_eq!(parsed("application/+json").suffix(), None);
        assert_eq!(parsed("application/json+").suffix(), None);
        for text in [
            "application/x-ndjson",
            "application/jsonl",
            "text/json",
            "application/json-patch",
            "application/rss",
            "application/xhtml",
            "text/plain",
        ] {
            let media_type = parsed(text);
            assert!(!media_type.is_json(), "{text}");
            assert!(!media_type.is_xml(), "{text}");
        }
    }

    #[test]
    fn form_and_multipart_compare_the_essence_exactly() {
        assert!(is_form_urlencoded(
            "Application/X-WWW-Form-Urlencoded; charset=UTF-8"
        ));
        assert!(!is_form_urlencoded(
            "application/x-www-form-urlencoded-extra"
        ));
        let multipart = parsed("multipart/form-data; boundary=\"a b;c\"");
        assert!(multipart.is_multipart_form_data());
        assert_eq!(multipart.boundary(), Some("a b;c"));
        assert!(!is_multipart_form_data("multipart/mixed; boundary=x"));
    }

    #[test]
    fn textual_media_types_are_the_ones_the_runtime_reads_as_text() {
        for text in [
            "application/json",
            "application/problem+json",
            "application/atom+xml",
            "text/xml",
            "text/csv",
            "application/x-www-form-urlencoded",
            "application/octet-stream; charset=utf-8",
            "image/svg+xml",
        ] {
            assert!(parsed(text).is_textual(), "{text}");
        }
        for text in [
            "application/octet-stream",
            "application/pdf",
            "image/png",
            "multipart/form-data; boundary=x",
            "application/x-ndjson",
        ] {
            assert!(!parsed(text).is_textual(), "{text}");
        }
    }

    #[test]
    fn a_wildcard_type_or_subtype_is_a_range() {
        for text in ["*/*", "application/*", "image/*; q=0.5"] {
            assert!(parsed(text).is_range(), "{text}");
        }
        for text in [
            "application/octet-stream",
            "text/plain",
            "application/x-star*",
        ] {
            assert!(!parsed(text).is_range(), "{text}");
        }
    }

    #[test]
    fn quoted_parameter_values_unescape_and_may_hold_separators() {
        let media_type = parsed(r#"text/plain; charset="iso-8859-1"; note="a\"b\\c; d=e""#);
        assert_eq!(media_type.charset(), Some("iso-8859-1"));
        assert_eq!(media_type.parameter("note"), Some(r#"a"b\c; d=e"#));
        assert_eq!(media_type.parameter("d"), None);
    }

    #[test]
    fn whitespace_empty_segments_and_repeated_names_follow_the_grammar() {
        let media_type = parsed("  text/plain ;; charset=utf-8 ;\tCharset=latin1 ; ");
        assert_eq!(media_type.charset(), Some("utf-8"));
        assert_eq!(media_type.to_string(), "text/plain;charset=utf-8");
        assert_eq!(
            parsed(r#"multipart/form-data;boundary="x y""#).to_string(),
            r#"multipart/form-data;boundary="x y""#
        );
    }

    #[test]
    fn charset_labels_follow_the_whatwg_table_without_replacement() {
        for (label, name) in [
            ("utf-8", "UTF-8"),
            (" UTF8 ", "UTF-8"),
            ("iso-8859-1", "windows-1252"),
            ("latin1", "windows-1252"),
            ("utf-16le", "UTF-16LE"),
            ("shift_jis", "Shift_JIS"),
        ] {
            assert_eq!(
                charset_encoding(label).map(|e| e.name()),
                Some(name),
                "{label}"
            );
        }
        for label in [
            "klingon",
            "",
            "iso-2022-kr",
            "replacement",
            "x-user-defined2",
        ] {
            assert_eq!(charset_encoding(label), None, "{label:?}");
        }
    }

    #[test]
    fn the_response_charset_is_read_from_the_step_extension_only() {
        let step = |yaml: &str| -> crate::Step {
            serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"))
        };
        assert_eq!(
            response_charset(&step(
                "stepId: s\noperationId: op\nx-response-charset: utf-8\n"
            ))
            .and_then(serde_yaml_ng::Value::as_str),
            Some("utf-8")
        );
        assert_eq!(
            response_charset(&step(
                "stepId: s\noperationId: op\nx-response-charset: 866\n"
            ))
            .and_then(serde_yaml_ng::Value::as_str),
            None
        );
        assert!(response_charset(&step(
            "stepId: s\noperationId: op\nx-response-charset: 866\n"
        ))
        .is_some());
        assert!(response_charset(&step(
            "stepId: s\noperationId: op\nresponse-charset: utf-8\n"
        ))
        .is_none());
    }

    #[test]
    fn a_usable_response_charset_is_a_string_with_a_supported_label() {
        let usable = |yaml: &str| {
            let value: serde_yaml_ng::Value =
                serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"));
            usable_response_charset(&value)
                .map(str::to_owned)
                .map_err(|err| err.to_string())
        };
        assert_eq!(usable("utf-8"), Ok("utf-8".to_owned()));
        assert_eq!(usable("' Latin1 '"), Ok(" Latin1 ".to_owned()));
        assert_eq!(usable("!label utf-8"), Ok("utf-8".to_owned()));
        for (yaml, message) in [
            ("866", "must be a string naming a charset, not a number"),
            ("~", "must be a string naming a charset, not null"),
            ("true", "must be a string naming a charset, not a boolean"),
            ("[utf-8]", "must be a string naming a charset, not a list"),
            (
                "{name: utf-8}",
                "must be a string naming a charset, not a mapping",
            ),
            (
                "!label 866",
                "must be a string naming a charset, not a number",
            ),
            ("klingon", "\"klingon\" is not a supported charset label"),
            (
                "iso-2022-kr",
                "\"iso-2022-kr\" is not a supported charset label",
            ),
            ("''", "\"\" is not a supported charset label"),
        ] {
            assert_eq!(usable(yaml), Err(message.to_owned()), "{yaml}");
        }
    }

    #[test]
    fn unparseable_input_is_rejected() {
        for text in [
            "",
            "   ",
            "json",
            "/json",
            "application/",
            "application /json",
            "application/json extra",
            "application/js(on",
            "text/plain; charset",
            "text/plain; charset=",
            "text/plain; =utf-8",
            "text/plain; charset = utf-8",
            "text/plain; charset=\"unterminated",
            "text/plain; charset=\"x\"y",
            "text/plain; charset=a b",
        ] {
            assert_eq!(MediaType::parse(text), None, "{text:?}");
            assert!(!is_json(text) && !is_xml(text), "{text:?}");
        }
    }
}
