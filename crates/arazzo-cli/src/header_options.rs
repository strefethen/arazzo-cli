use std::collections::BTreeMap;

pub(crate) fn parse(flags: Vec<String>) -> Result<BTreeMap<String, String>, String> {
    let mut headers = BTreeMap::new();
    for (index, flag) in flags.into_iter().enumerate() {
        let invalid = || {
            format!(
                "invalid --header #{} (expected Name: value or Name=value)",
                index + 1
            )
        };
        let separator = flag.find([':', '=']).ok_or_else(invalid)?;
        let (name, tail) = flag.split_at(separator);
        let value = if let Some(raw) = tail.strip_prefix(':') {
            raw.trim_start_matches([' ', '\t'])
        } else {
            &tail[1..]
        };
        let name = name.trim_matches([' ', '\t']);
        http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
        http::HeaderValue::from_bytes(value.as_bytes()).map_err(|_| invalid())?;
        headers.insert(name.to_owned(), value.to_owned());
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_separator_splits_a_header() {
        let values = parse(vec![
            "X-Callback=https://example.org?a=b".into(),
            "X-Tag:  x=y:z".into(),
        ])
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(values["X-Callback"], "https://example.org?a=b");
        assert_eq!(values["X-Tag"], "x=y:z");
        for flag in [
            "canary",
            "=canary",
            "bad name: canary",
            "Name: x\r\ncanary",
            "Name\r\n: canary",
            "\r\nName=canary",
        ] {
            let error = parse(vec![flag.into()])
                .err()
                .unwrap_or_else(|| panic!("accepted invalid flag"));
            assert!(!error.contains("canary"));
        }
    }
}
