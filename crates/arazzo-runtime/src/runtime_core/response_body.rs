use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use arazzo_expr::BodySlot;
use arazzo_spec::media_type::{
    charset_encoding, MediaType, UnusableResponseCharset, RESPONSE_CHARSET_EXTENSION,
};
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};
use serde_json::Value;

use super::{Blob, BytesDescriptor, Response, TraceRedirectHop, TraceResponse};

pub(crate) type StepCharset<'a> = Result<&'a str, &'a UnusableResponseCharset>;

const NOT_A_VALUE: &str = "which is not a readable value";
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

pub(crate) enum BodyView<'a> {
    Absent,
    Text(Cow<'a, str>),
    Bytes {
        descriptor: Option<BytesDescriptor>,
        decode_error: Option<&'a str>,
    },
}

impl Response {
    pub(crate) fn decoded(
        status_code: i64,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
        redirects: Vec<TraceRedirectHop>,
        charset: Option<StepCharset<'_>>,
    ) -> Self {
        let declared = content_type_header(&headers);
        let media_type = declared.and_then(MediaType::parse);
        let body: Arc<[u8]> = body.into();
        let textual = media_type
            .as_ref()
            .filter(|media_type| media_type.is_textual());
        let (body_value, body_blob) = if body.is_empty() {
            (BodySlot::Absent, None)
        } else if let Some(reason) = undecoded_coding(&headers) {
            (BodySlot::Unavailable { reason }, None)
        } else if let Some(textual) = textual {
            let value = decode(textual, &body)
                .map_or_else(|reason| BodySlot::Unavailable { reason }, BodySlot::present);
            (value, None)
        } else if let Some(charset) = charset {
            let value = charset
                .map_err(unusable_reason)
                .and_then(|label| decode_labeled(label, &body))
                .map_or_else(
                    |reason| BodySlot::Unavailable { reason },
                    |text| BodySlot::present(Value::String(text)),
                );
            (value, None)
        } else {
            let reason = bytes_reason(declared, media_type.as_ref());
            let blob = Blob::new(Arc::clone(&body));
            let blob = match &media_type {
                Some(media_type) => blob.with_media_type(media_type.essence()),
                None => blob,
            };
            (BodySlot::Unavailable { reason }, Some(blob))
        };
        Self {
            status_code,
            headers,
            body,
            body_value,
            body_blob,
            media_type,
            redirects,
        }
    }

    pub(crate) fn replayed(
        recorded: TraceResponse,
        redirects: Vec<TraceRedirectHop>,
        charset: Option<StepCharset<'_>>,
    ) -> Self {
        let media_type = recorded.media_type.as_deref().and_then(MediaType::parse);
        let declared = content_type_header(&recorded.headers);
        let (body, body_value, body_blob) = match (recorded.body, recorded.body_blob) {
            (Some(text), _) => {
                let value = replayed_text(declared, media_type.as_ref(), &text, charset);
                (text.into_bytes().into(), value, None)
            }
            (None, Some(descriptor)) => {
                match recorded
                    .body_error
                    .or_else(|| undecoded_coding(&recorded.headers))
                {
                    Some(reason) => (Arc::default(), BodySlot::Unavailable { reason }, None),
                    None => (
                        Arc::default(),
                        BodySlot::Unavailable {
                            reason: bytes_reason(declared, media_type.as_ref()),
                        },
                        Some(Blob::from_descriptor(descriptor)),
                    ),
                }
            }
            (None, None) => (Arc::default(), BodySlot::Absent, None),
        };
        Self {
            status_code: recorded.status_code,
            headers: recorded.headers,
            body,
            body_value,
            body_blob,
            media_type,
            redirects,
        }
    }

    pub(crate) fn media_type_text(&self) -> Option<String> {
        self.media_type.as_ref().map(ToString::to_string)
    }

    pub(crate) fn body_view(&self) -> BodyView<'_> {
        match &self.body_value {
            BodySlot::Absent => BodyView::Absent,
            BodySlot::Present(value) => BodyView::Text(match value.as_ref() {
                _ if self.media_type.as_ref().is_some_and(MediaType::is_json) => {
                    std::str::from_utf8(self.body.strip_prefix(UTF8_BOM).unwrap_or(&self.body))
                        .map_or_else(|_| Cow::Owned(value.to_string()), Cow::Borrowed)
                }
                Value::String(text) => Cow::Borrowed(text.as_str()),
                other => Cow::Owned(other.to_string()),
            }),
            BodySlot::Unavailable { reason } => BodyView::Bytes {
                descriptor: match &self.body_blob {
                    Some(blob) => Some(blob.descriptor()),
                    None => (!self.body.is_empty()).then(|| {
                        BytesDescriptor::of(
                            &self.body,
                            self.media_type.as_ref().map(MediaType::essence),
                            None,
                        )
                    }),
                },
                decode_error: (self.media_type.as_ref().is_some_and(MediaType::is_textual)
                    || (self.body_blob.is_none() && undecoded_coding(&self.headers).is_none()))
                .then_some(reason.as_str()),
            },
        }
    }
}

pub(crate) fn truncate_with_ellipsis(text: &mut String, max_bytes: usize) {
    if text.len() > max_bytes {
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("...");
    }
}

fn header<'a>(headers: &'a BTreeMap<String, String>, wanted: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value.as_str())
}

fn content_type_header(headers: &BTreeMap<String, String>) -> Option<&str> {
    header(headers, "content-type")
}

fn undecoded_coding(headers: &BTreeMap<String, String>) -> Option<String> {
    let coding = header(headers, "content-encoding")?.trim();
    coding
        .split(',')
        .map(str::trim)
        .any(|token| !token.is_empty() && !token.eq_ignore_ascii_case("identity"))
        .then(|| {
            format!(
                "response Content-Encoding {coding:?} is not a coding the runtime decodes, so its body is bytes, {NOT_A_VALUE}"
            )
        })
}

fn bytes_kind(declared: Option<&str>, media_type: Option<&MediaType>) -> String {
    match (declared, media_type) {
        (None, _) => "response has no Content-Type header, so its body is bytes".to_owned(),
        (Some(declared), None) => format!(
            "response Content-Type {declared:?} is not a valid media type, so its body is bytes"
        ),
        (Some(_), Some(media_type)) => {
            format!("response body is bytes ({})", media_type.essence())
        }
    }
}

fn bytes_reason(declared: Option<&str>, media_type: Option<&MediaType>) -> String {
    format!(
        "{}, {NOT_A_VALUE}; set `{RESPONSE_CHARSET_EXTENSION}` on the step to read it as text",
        bytes_kind(declared, media_type)
    )
}

fn replayed_text(
    declared: Option<&str>,
    media_type: Option<&MediaType>,
    text: &str,
    charset: Option<StepCharset<'_>>,
) -> BodySlot {
    match media_type {
        Some(media_type) if media_type.is_json() => match serde_json::from_str(text) {
            Ok(value) => BodySlot::present(value),
            Err(err) => BodySlot::Unavailable {
                reason: json_reason(media_type, &err),
            },
        },
        Some(media_type) if media_type.is_textual() => {
            BodySlot::present(Value::String(text.to_owned()))
        }
        _ => match charset {
            Some(Ok(_)) => BodySlot::present(Value::String(text.to_owned())),
            Some(Err(unusable)) => BodySlot::Unavailable {
                reason: unusable_reason(unusable),
            },
            None => BodySlot::Unavailable {
                reason: bytes_reason(declared, media_type),
            },
        },
    }
}

fn unusable_reason(unusable: &UnusableResponseCharset) -> String {
    format!("`{RESPONSE_CHARSET_EXTENSION}` {unusable}")
}

fn json_reason(media_type: &MediaType, err: &serde_json::Error) -> String {
    format!(
        "response body is not valid JSON ({}): {err}",
        media_type.essence()
    )
}

fn decode(media_type: &MediaType, body: &[u8]) -> Result<Value, String> {
    if media_type.is_json() {
        let json = body.strip_prefix(UTF8_BOM).unwrap_or(body);
        return serde_json::from_slice(json).map_err(|err| json_reason(media_type, &err));
    }
    if media_type.is_xml() {
        return decode_xml(media_type.charset(), body).map(Value::String);
    }
    decode_labeled(media_type.charset().unwrap_or("utf-8"), body).map(Value::String)
}

fn decode_xml(charset: Option<&str>, body: &[u8]) -> Result<String, String> {
    if let Some(label) = charset {
        return decode_labeled(label, body);
    }
    if let Some((encoding, bom_length)) = Encoding::for_bom(body) {
        return decode_exact(encoding, &body[bom_length..]);
    }
    match xml_declared_encoding(body) {
        Some(label) => decode_labeled(label, body),
        None => decode_exact(UTF_8, body),
    }
}

fn decode_labeled(label: &str, body: &[u8]) -> Result<String, String> {
    let encoding = charset_encoding(label)
        .ok_or_else(|| format!("response charset {label:?} is not a supported encoding label"))?;
    let byte_order_open = is_utf16(encoding) && !label.trim().eq_ignore_ascii_case(encoding.name());
    match Encoding::for_bom(body) {
        Some((bom_encoding, bom_length))
            if bom_encoding == encoding || (byte_order_open && is_utf16(bom_encoding)) =>
        {
            decode_exact(bom_encoding, &body[bom_length..])
        }
        Some((bom_encoding, _)) => Err(format!(
            "response body starts with a {} byte order mark, contradicting charset {label:?}",
            bom_encoding.name()
        )),
        None if byte_order_open => Err(format!(
            "response charset {label:?} does not fix a byte order and the body has no byte order mark"
        )),
        None => decode_exact(encoding, body),
    }
}

fn is_utf16(encoding: &'static Encoding) -> bool {
    encoding == UTF_16LE || encoding == UTF_16BE
}

fn decode_exact(encoding: &'static Encoding, bytes: &[u8]) -> Result<String, String> {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(std::borrow::Cow::into_owned)
        .ok_or_else(|| format!("response body is not valid {} text", encoding.name()))
}

fn xml_declared_encoding(body: &[u8]) -> Option<&str> {
    let rest = body.strip_prefix(b"<?xml")?;
    if !rest.first().copied().is_some_and(is_xml_space) {
        return None;
    }
    let end = rest.windows(2).position(|pair| pair == b"?>")?;
    let mut cursor = std::str::from_utf8(&rest[..end]).ok()?;
    loop {
        cursor = cursor.trim_start_matches(|ch: char| ch.is_ascii() && is_xml_space(ch as u8));
        if cursor.is_empty() {
            return None;
        }
        let name_end =
            cursor.find(|ch: char| ch == '=' || (ch.is_ascii() && is_xml_space(ch as u8)))?;
        let name = &cursor[..name_end];
        cursor = cursor[name_end..]
            .trim_start_matches(|ch: char| ch.is_ascii() && is_xml_space(ch as u8))
            .strip_prefix('=')?
            .trim_start_matches(|ch: char| ch.is_ascii() && is_xml_space(ch as u8));
        let quote = cursor
            .chars()
            .next()
            .filter(|ch| *ch == '"' || *ch == '\'')?;
        let value_end = cursor[1..].find(quote)? + 1;
        if name == "encoding" {
            return Some(&cursor[1..value_end]);
        }
        cursor = &cursor[value_end + 1..];
    }
}

fn is_xml_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn decoded(content_type: Option<&str>, body: &[u8]) -> Response {
        let headers = content_type
            .map(|value| BTreeMap::from([("content-type".to_owned(), value.to_owned())]))
            .unwrap_or_default();
        Response::decoded(200, headers, body.to_vec(), Vec::new(), None)
    }

    fn value(content_type: Option<&str>, body: &[u8]) -> Value {
        match decoded(content_type, body).body_value {
            BodySlot::Present(value) => value.as_ref().clone(),
            other => panic!("{content_type:?} should decode, got {other:?}"),
        }
    }

    fn reason(content_type: Option<&str>, body: &[u8]) -> String {
        match decoded(content_type, body).body_value {
            BodySlot::Unavailable { reason } => reason,
            other => panic!("{content_type:?} should be unavailable, got {other:?}"),
        }
    }

    #[test]
    fn empty_bodies_are_absent_whatever_the_type() {
        for content_type in [None, Some("application/json"), Some("image/png")] {
            assert_eq!(decoded(content_type, b"").body_value, BodySlot::Absent);
        }
    }

    #[test]
    fn json_ignores_charset_and_a_leading_bom() {
        assert_eq!(
            value(
                Some("application/json; charset=iso-8859-1"),
                b"\xEF\xBB\xBF{\"a\":1}"
            ),
            json!({"a": 1})
        );
        assert_eq!(value(Some("application/problem+json"), b"[1]"), json!([1]));
        assert!(reason(Some("application/json"), b"{")
            .starts_with("response body is not valid JSON (application/json): "));
    }

    #[test]
    fn text_keeps_its_string_and_decodes_by_charset() {
        assert_eq!(value(Some("text/plain"), b"123"), json!("123"));
        assert_eq!(
            value(Some("text/plain; charset=iso-8859-1"), b"caf\xE9"),
            json!("caf\u{e9}")
        );
        assert_eq!(
            value(Some("application/x-www-form-urlencoded"), b"a=1"),
            json!("a=1")
        );
        assert_eq!(
            value(Some("application/javascript; charset=utf-8"), b"x()"),
            json!("x()")
        );
        assert_eq!(value(Some("text/plain"), b"\xEF\xBB\xBFhi"), json!("hi"));
        assert_eq!(
            reason(Some("text/plain"), b"caf\xE9"),
            "response body is not valid UTF-8 text"
        );
        assert_eq!(
            reason(Some("text/plain; charset=klingon"), b"x"),
            "response charset \"klingon\" is not a supported encoding label"
        );
        assert_eq!(
            reason(Some("text/plain; charset=iso-2022-kr"), b"x"),
            "response charset \"iso-2022-kr\" is not a supported encoding label"
        );
        assert_eq!(
            reason(Some("text/plain; charset=iso-8859-1"), b"\xEF\xBB\xBFx"),
            "response body starts with a UTF-8 byte order mark, contradicting charset \"iso-8859-1\""
        );
    }

    #[test]
    fn utf16_needs_an_explicit_byte_order() {
        assert_eq!(
            value(Some("text/plain; charset=utf-16le"), b"h\0i\0"),
            json!("hi")
        );
        assert_eq!(
            value(Some("text/plain; charset=UTF-16BE"), b"\0h\0i"),
            json!("hi")
        );
        assert_eq!(
            value(Some("text/plain; charset=utf-16"), b"\xFE\xFF\0h\0i"),
            json!("hi")
        );
        assert_eq!(
            value(Some("text/plain; charset=utf-16"), b"\xFF\xFEh\0i\0"),
            json!("hi")
        );
        assert_eq!(
            reason(Some("text/plain; charset=utf-16"), b"h\0i\0"),
            "response charset \"utf-16\" does not fix a byte order and the body has no byte order mark"
        );
        assert_eq!(
            reason(Some("text/plain; charset=utf-16le"), b"\xFE\xFF\0h"),
            "response body starts with a UTF-16BE byte order mark, contradicting charset \"utf-16le\""
        );
        assert_eq!(
            reason(Some("text/plain; charset=utf-16le"), b"\0\xD8"),
            "response body is not valid UTF-16LE text"
        );
    }

    #[test]
    fn xml_decodes_by_charset_then_bom_then_declaration_then_utf8() {
        let latin = b"<?xml version=\"1.0\" encoding='ISO-8859-1'?><p>caf\xE9</p>";
        assert_eq!(
            value(Some("application/xml"), latin),
            json!("<?xml version=\"1.0\" encoding='ISO-8859-1'?><p>caf\u{e9}</p>")
        );
        assert_eq!(
            value(Some("text/xml; charset=windows-1252"), b"<p>\x80</p>"),
            json!("<p>\u{20ac}</p>")
        );
        assert_eq!(
            value(Some("application/atom+xml"), b"\xFF\xFE<\0a\0/\0>\0"),
            json!("<a/>")
        );
        assert_eq!(
            value(Some("application/rss+xml"), "<r>\u{e9}</r>".as_bytes()),
            json!("<r>\u{e9}</r>")
        );
        assert_eq!(
            reason(Some("application/xml"), b"<p>caf\xE9</p>"),
            "response body is not valid UTF-8 text"
        );
        assert_eq!(
            reason(
                Some("application/xml"),
                b"<?xml version=\"1.0\" encoding=\"bogus\"?><p/>"
            ),
            "response charset \"bogus\" is not a supported encoding label"
        );
    }

    #[test]
    fn bytes_rows_name_why_the_body_is_not_a_value() {
        assert_eq!(
            reason(Some("image/png"), b"\x89PNG"),
            "response body is bytes (image/png), which is not a readable value; set `x-response-charset` on the step to read it as text"
        );
        assert_eq!(
            reason(None, b"{}"),
            "response has no Content-Type header, so its body is bytes, which is not a readable value; set `x-response-charset` on the step to read it as text"
        );
        assert_eq!(
            reason(Some("json"), b"{}"),
            "response Content-Type \"json\" is not a valid media type, so its body is bytes, which is not a readable value; set `x-response-charset` on the step to read it as text"
        );
    }

    fn with_charset(content_type: Option<&str>, charset: &str, body: &[u8]) -> Response {
        with_field(content_type, &serde_yaml_ng::Value::from(charset), body)
    }

    fn with_field(
        content_type: Option<&str>,
        field: &serde_yaml_ng::Value,
        body: &[u8],
    ) -> Response {
        let headers = content_type
            .map(|value| BTreeMap::from([("content-type".to_owned(), value.to_owned())]))
            .unwrap_or_default();
        let usable = arazzo_spec::media_type::usable_response_charset(field);
        Response::decoded(
            200,
            headers,
            body.to_vec(),
            Vec::new(),
            Some(usable.as_ref().copied()),
        )
    }

    fn unusable_fields() -> Vec<(serde_yaml_ng::Value, &'static str)> {
        ["866", "~", "true", "[utf-8]", "{name: utf-8}", "klingon"]
            .into_iter()
            .zip([
                "`x-response-charset` must be a string naming a charset, not a number",
                "`x-response-charset` must be a string naming a charset, not null",
                "`x-response-charset` must be a string naming a charset, not a boolean",
                "`x-response-charset` must be a string naming a charset, not a list",
                "`x-response-charset` must be a string naming a charset, not a mapping",
                "`x-response-charset` \"klingon\" is not a supported charset label",
            ])
            .map(|(yaml, reason)| {
                let field =
                    serde_yaml_ng::from_str(yaml).unwrap_or_else(|err| panic!("{yaml}: {err}"));
                (field, reason)
            })
            .collect()
    }

    #[test]
    fn an_unusable_step_charset_makes_a_bytes_body_unavailable_and_names_the_field() {
        for (field, reason) in unusable_fields() {
            for content_type in [Some("application/octet-stream"), Some("image/png"), None] {
                let response = with_field(content_type, &field, b"a,b\n");
                assert_eq!(response.body_value, unavailable(reason), "{field:?}");
                assert!(response.body_blob.is_none(), "{field:?}");
                assert!(matches!(
                    response.body_view(),
                    BodyView::Bytes { descriptor: Some(_), decode_error: Some(error) } if error == reason
                ));
            }
            assert_eq!(
                with_field(Some("text/csv"), &field, b"a,b\n").body_value,
                BodySlot::present(json!("a,b\n")),
                "{field:?}"
            );
            assert_eq!(
                with_field(None, &field, b"").body_value,
                BodySlot::Absent,
                "{field:?}"
            );
        }
    }

    #[test]
    fn replay_refuses_recorded_text_when_the_step_charset_is_no_longer_usable() {
        for (field, reason) in unusable_fields() {
            let usable = arazzo_spec::media_type::usable_response_charset(&field);
            let csv = recorded(Some("application/octet-stream"), Some("a,b\n"));
            assert_eq!(
                Response::replayed(csv, Vec::new(), Some(usable.as_ref().copied())).body_value,
                unavailable(reason),
                "{field:?}"
            );
            let typed = recorded(Some("text/csv"), Some("a,b\n"));
            assert_eq!(
                Response::replayed(typed, Vec::new(), Some(usable.as_ref().copied())).body_value,
                BodySlot::present(json!("a,b\n")),
                "{field:?}"
            );
        }
    }

    fn unavailable(reason: &str) -> BodySlot {
        BodySlot::Unavailable {
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn a_step_charset_reads_a_bytes_body_as_text() {
        for content_type in [Some("application/octet-stream"), None, Some("json")] {
            let response = with_charset(content_type, "utf-8", b"a,b\n1,2\n");
            assert_eq!(
                response.body_value,
                BodySlot::present(json!("a,b\n1,2\n")),
                "{content_type:?}"
            );
            assert!(response.body_blob.is_none(), "{content_type:?}");
            assert_eq!(view_text(&response), "a,b\n1,2\n");
        }
        assert_eq!(
            with_charset(Some("application/octet-stream"), "iso-8859-1", b"caf\xE9").body_value,
            BodySlot::present(json!("caf\u{e9}"))
        );
        assert_eq!(
            with_charset(Some("image/png"), "windows-1252", b"\x80").body_value,
            BodySlot::present(json!("\u{20ac}"))
        );
        assert_eq!(
            with_charset(None, "utf-16", b"\xFF\xFEh\0i\0").body_value,
            BodySlot::present(json!("hi"))
        );
        assert_eq!(
            with_charset(None, "utf-8", b"\xEF\xBB\xBFhi").body_value,
            BodySlot::present(json!("hi"))
        );
        assert_eq!(
            with_charset(None, "utf-8", b"{\"a\":1}").body_value,
            BodySlot::present(json!("{\"a\":1}"))
        );
    }

    #[test]
    fn a_step_charset_fails_closed_on_bytes_it_cannot_decode() {
        let invalid = with_charset(Some("application/octet-stream"), "utf-8", b"caf\xE9");
        assert_eq!(
            invalid.body_value,
            unavailable("response body is not valid UTF-8 text")
        );
        assert!(invalid.body_blob.is_none());
        assert!(matches!(
            invalid.body_view(),
            BodyView::Bytes {
                descriptor: Some(_),
                decode_error: Some("response body is not valid UTF-8 text")
            }
        ));
        assert_eq!(
            with_charset(None, "utf-16le", b"\0\xD8").body_value,
            unavailable("response body is not valid UTF-16LE text")
        );
        assert_eq!(
            with_charset(Some("image/png"), "klingon", b"x").body_value,
            unavailable("`x-response-charset` \"klingon\" is not a supported charset label")
        );
        assert_eq!(
            with_charset(None, "iso-8859-1", b"\xEF\xBB\xBFx").body_value,
            unavailable(
                "response body starts with a UTF-8 byte order mark, contradicting charset \"iso-8859-1\""
            )
        );
        assert_eq!(
            with_charset(None, "utf-16", b"h\0i\0").body_value,
            unavailable(
                "response charset \"utf-16\" does not fix a byte order and the body has no byte order mark"
            )
        );
        assert_eq!(
            with_charset(Some("application/octet-stream"), "utf-8", b"").body_value,
            BodySlot::Absent
        );
    }

    #[test]
    fn a_step_charset_leaves_declared_and_coded_bodies_alone() {
        assert_eq!(
            with_charset(Some("application/json"), "iso-8859-1", b"{\"a\":1}").body_value,
            BodySlot::present(json!({"a": 1}))
        );
        assert!(matches!(
            with_charset(Some("application/json"), "utf-8", b"{").body_value,
            BodySlot::Unavailable { reason } if reason.starts_with("response body is not valid JSON")
        ));
        assert_eq!(
            with_charset(Some("text/plain"), "iso-8859-1", b"caf\xC3\xA9").body_value,
            BodySlot::present(json!("caf\u{e9}"))
        );
        assert_eq!(
            with_charset(Some("text/plain"), "utf-8", b"caf\xE9").body_value,
            unavailable("response body is not valid UTF-8 text")
        );
        assert_eq!(
            with_charset(
                Some("application/xml"),
                "iso-8859-1",
                "<a>\u{e9}</a>".as_bytes()
            )
            .body_value,
            BodySlot::present(json!("<a>\u{e9}</a>"))
        );
        assert_eq!(
            with_charset(
                Some("application/javascript; charset=iso-8859-1"),
                "utf-8",
                b"caf\xE9"
            )
            .body_value,
            BodySlot::present(json!("caf\u{e9}"))
        );
        let headers = BTreeMap::from([
            (
                "Content-Type".to_owned(),
                "application/octet-stream".to_owned(),
            ),
            ("Content-Encoding".to_owned(), "compress".to_owned()),
        ]);
        let coded = Response::decoded(200, headers, b"a,b".to_vec(), Vec::new(), Some(Ok("utf-8")));
        assert_eq!(
            coded.body_value,
            unavailable("response Content-Encoding \"compress\" is not a coding the runtime decodes, so its body is bytes, which is not a readable value")
        );
        assert!(coded.body_blob.is_none());
        assert!(matches!(
            coded.body_view(),
            BodyView::Bytes {
                decode_error: None,
                ..
            }
        ));
    }

    fn with_coding(content_type: &str, coding: &str, body: &[u8]) -> BodySlot {
        let headers = BTreeMap::from([
            ("Content-Type".to_owned(), content_type.to_owned()),
            ("Content-Encoding".to_owned(), coding.to_owned()),
        ]);
        Response::decoded(200, headers, body.to_vec(), Vec::new(), None).body_value
    }

    #[test]
    fn a_remaining_content_coding_makes_the_body_unavailable_whatever_the_type() {
        for content_type in ["application/json", "text/plain", "image/png"] {
            assert_eq!(
                with_coding(content_type, "compress", b"{}"),
                BodySlot::Unavailable {
                    reason: "response Content-Encoding \"compress\" is not a coding the runtime decodes, so its body is bytes, which is not a readable value".to_owned()
                },
                "{content_type}"
            );
        }
        assert!(matches!(
            with_coding("application/json", "identity, x-custom", b"{}"),
            BodySlot::Unavailable { reason } if reason.contains("\"identity, x-custom\"")
        ));
        for coding in ["identity", " Identity ", ""] {
            assert_eq!(
                with_coding("application/json", coding, b"{\"a\":1}"),
                BodySlot::present(json!({"a": 1})),
                "{coding:?}"
            );
        }
        assert_eq!(
            with_coding("application/json", "gzip", b""),
            BodySlot::Absent
        );
    }

    #[test]
    fn replay_names_a_recorded_content_coding_when_no_error_was_recorded() {
        let mut coded = recorded(Some("application/octet-stream"), None);
        coded.headers = BTreeMap::from([
            (
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            ),
            ("content-encoding".to_owned(), "compress".to_owned()),
        ]);
        coded.body_blob = Some(BytesDescriptor::of(
            b"\x1f\x9d",
            Some("application/octet-stream".into()),
            None,
        ));
        assert_eq!(
            Response::replayed(coded, Vec::new(), None).body_value,
            BodySlot::Unavailable {
                reason: "response Content-Encoding \"compress\" is not a coding the runtime decodes, so its body is bytes, which is not a readable value".to_owned()
            }
        );
    }

    #[test]
    fn the_media_type_is_the_parsed_type_and_absent_when_unparseable() {
        assert_eq!(
            decoded(Some("Application/Problem+JSON; Charset=UTF-8"), b"{}")
                .media_type_text()
                .as_deref(),
            Some("application/problem+json;charset=UTF-8")
        );
        assert_eq!(decoded(Some("json"), b"x").media_type_text(), None);
        assert_eq!(decoded(None, b"x").media_type_text(), None);
        let header = Response::decoded(
            200,
            BTreeMap::from([("Content-Type".to_owned(), "text/plain".to_owned())]),
            b"x".to_vec(),
            Vec::new(),
            None,
        );
        assert_eq!(header.body_value, BodySlot::present(json!("x")));
    }

    fn view_text(response: &Response) -> String {
        match response.body_view() {
            BodyView::Text(text) => text.into_owned(),
            _ => panic!("expected a text view of {:?}", response.body_value),
        }
    }

    #[test]
    fn body_view_is_decoded_text_never_lossy_bytes() {
        assert_eq!(
            view_text(&decoded(
                Some("application/json"),
                b"\xEF\xBB\xBF{ \"a\" : 1 }"
            )),
            "{ \"a\" : 1 }"
        );
        assert_eq!(
            view_text(&decoded(Some("application/json"), b"\"caf\xC3\xA9\"")),
            "\"caf\u{e9}\""
        );
        assert_eq!(
            view_text(&decoded(Some("text/plain; charset=iso-8859-1"), b"caf\xE9")),
            "caf\u{e9}"
        );
        assert!(matches!(
            decoded(Some("text/plain"), b"").body_view(),
            BodyView::Absent
        ));
    }

    #[test]
    fn only_a_bytes_row_holds_a_blob_and_it_shares_the_body_buffer() {
        let png = decoded(Some("Image/PNG; token=FAKE-PARAM"), b"\x89PNG");
        let Some(blob) = &png.body_blob else {
            panic!("a PNG body is a blob");
        };
        assert_eq!(blob.content(), Some(b"\x89PNG".as_slice()));
        assert!(blob
            .content()
            .is_some_and(|bytes| std::ptr::eq(bytes, &*png.body)));
        assert_eq!(blob.media_type(), Some("image/png"));
        assert_eq!(blob.filename(), None);
        let untyped = decoded(None, b"{}");
        assert_eq!(
            untyped.body_blob.as_ref().map(|blob| blob.media_type()),
            Some(None)
        );
        assert!(decoded(Some("json"), b"{}").body_blob.is_some());
        for (content_type, body) in [
            (Some("application/json"), &b"{"[..]),
            (Some("application/json"), &b"{}"[..]),
            (Some("text/plain"), &b"caf\xE9"[..]),
            (Some("text/plain; charset=klingon"), &b"x"[..]),
            (Some("image/png"), &b""[..]),
        ] {
            assert!(
                decoded(content_type, body).body_blob.is_none(),
                "{content_type:?}"
            );
        }
        let coded = BTreeMap::from([
            ("Content-Type".to_owned(), "image/png".to_owned()),
            ("Content-Encoding".to_owned(), "compress".to_owned()),
        ]);
        assert!(
            Response::decoded(200, coded, b"\x1f\x9d".to_vec(), Vec::new(), None)
                .body_blob
                .is_none()
        );
    }

    #[test]
    fn a_bytes_descriptor_names_only_the_media_type_essence() {
        let response = decoded(Some("Image/PNG; token=FAKE-PARAM"), b"\x89PNG");
        let BodyView::Bytes {
            descriptor: Some(descriptor),
            ..
        } = response.body_view()
        else {
            panic!("a PNG body is bytes");
        };
        assert_eq!(
            descriptor,
            BytesDescriptor::of(b"\x89PNG", Some("image/png".to_owned()), None)
        );
    }

    #[test]
    fn body_view_describes_bytes_and_keeps_only_real_decode_errors() {
        let png = decoded(Some("image/png"), b"\x89PNG");
        let BodyView::Bytes {
            descriptor: Some(descriptor),
            decode_error: None,
        } = png.body_view()
        else {
            panic!("a PNG body is bytes with no decode error");
        };
        assert_eq!(
            descriptor,
            BytesDescriptor::of(b"\x89PNG", Some("image/png".to_owned()), None)
        );
        let broken = decoded(Some("application/json"), b"{\xFF");
        let BodyView::Bytes {
            descriptor: Some(_),
            decode_error: Some(error),
        } = broken.body_view()
        else {
            panic!("undecodable JSON keeps its decode error");
        };
        assert!(error.starts_with("response body is not valid JSON (application/json): "));
        let untyped = decoded(None, b"{}");
        assert!(matches!(
            untyped.body_view(),
            BodyView::Bytes {
                descriptor: Some(_),
                decode_error: None
            }
        ));
    }

    fn recorded(media_type: Option<&str>, body: Option<&str>) -> TraceResponse {
        TraceResponse {
            status_code: 200,
            media_type: media_type.map(str::to_owned),
            body: body.map(str::to_owned),
            ..TraceResponse::default()
        }
    }

    #[test]
    fn replay_rebuilds_text_by_the_recorded_media_type_without_its_charset() {
        let latin = Response::replayed(
            recorded(Some("text/plain;charset=iso-8859-1"), Some("caf\u{e9}")),
            Vec::new(),
            None,
        );
        assert_eq!(latin.body_value, BodySlot::present(json!("caf\u{e9}")));
        let json = Response::replayed(
            recorded(Some("application/json"), Some("{\"a\":1}")),
            Vec::new(),
            None,
        );
        assert_eq!(json.body_value, BodySlot::present(json!({"a": 1})));
        let truncated = Response::replayed(
            recorded(Some("application/json"), Some("{\"a\"...")),
            Vec::new(),
            None,
        );
        assert!(matches!(truncated.body_value, BodySlot::Unavailable { .. }));
        let untyped = Response::replayed(recorded(None, Some("{}")), Vec::new(), None);
        assert_eq!(
            untyped.body_value,
            BodySlot::Unavailable {
                reason: "response has no Content-Type header, so its body is bytes, which is not a readable value; set `x-response-charset` on the step to read it as text".to_owned()
            }
        );
    }

    #[test]
    fn replay_keeps_a_charset_read_body_as_text_only_when_the_step_still_sets_it() {
        for media_type in [Some("application/octet-stream"), None] {
            let csv = recorded(media_type, Some("a,b\n1,2\n"));
            assert_eq!(
                Response::replayed(csv.clone(), Vec::new(), Some(Ok("utf-8"))).body_value,
                BodySlot::present(json!("a,b\n1,2\n")),
                "{media_type:?}"
            );
            assert!(matches!(
                Response::replayed(csv, Vec::new(), None).body_value,
                BodySlot::Unavailable { reason } if reason.ends_with("set `x-response-charset` on the step to read it as text")
            ));
        }
        assert_eq!(
            Response::replayed(
                recorded(Some("application/json"), Some("{\"a\":1}")),
                Vec::new(),
                Some(Ok("utf-8"))
            )
            .body_value,
            BodySlot::present(json!({"a": 1}))
        );
        let mut failed = recorded(Some("application/octet-stream"), None);
        failed.body_blob = Some(BytesDescriptor::of(
            b"caf\xE9",
            Some("application/octet-stream".into()),
            None,
        ));
        failed.body_error = Some("response body is not valid UTF-8 text".to_owned());
        let replayed = Response::replayed(failed, Vec::new(), Some(Ok("utf-8")));
        assert_eq!(
            replayed.body_value,
            unavailable("response body is not valid UTF-8 text")
        );
        assert!(replayed.body_blob.is_none());
    }

    #[test]
    fn replay_rebuilds_a_recorded_descriptor_as_a_content_less_blob() {
        let mut png = recorded(Some("image/png"), None);
        png.headers = BTreeMap::from([("content-type".to_owned(), "image/png".to_owned())]);
        png.body_blob = Some(BytesDescriptor::of(
            b"\x89PNG",
            Some("image/png".into()),
            None,
        ));
        let replayed = Response::replayed(png.clone(), Vec::new(), None);
        assert_eq!(
            replayed.body_value,
            BodySlot::Unavailable {
                reason: "response body is bytes (image/png), which is not a readable value; set `x-response-charset` on the step to read it as text"
                    .to_owned()
            }
        );
        assert!(replayed.body.is_empty());
        let blob = replayed
            .body_blob
            .as_ref()
            .unwrap_or_else(|| panic!("a recorded descriptor replays as a blob"));
        assert_eq!(blob.content(), None);
        assert_eq!(Some(blob.descriptor()), png.body_blob);
        assert!(matches!(
            replayed.body_view(),
            BodyView::Bytes { descriptor, decode_error: None } if descriptor == png.body_blob
        ));
        let mut failed = png.clone();
        failed.body_error = Some("response body is not valid UTF-8 text".to_owned());
        assert!(Response::replayed(failed, Vec::new(), None)
            .body_blob
            .is_none());
        png.body_error = Some("response body is not valid UTF-8 text".to_owned());
        assert_eq!(
            Response::replayed(png, Vec::new(), None).body_value,
            BodySlot::Unavailable {
                reason: "response body is not valid UTF-8 text".to_owned()
            }
        );
        assert_eq!(
            Response::replayed(recorded(Some("text/plain"), None), Vec::new(), None).body_value,
            BodySlot::Absent
        );
    }
}
