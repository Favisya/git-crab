use crate::{access::WebResult, v4::bad_request};
use flate2::bufread::GzDecoder;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use url::Url;

const MAX_BYTES: usize = 81_920;
const MAX_EXPANDED_BYTES: usize = 16 * 1024 * 1024;
const MAX_LISTS: usize = 20;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Annotation {
    external_link: ExternalLink,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ExternalLink {
    label: String,
    url: String,
}

pub(crate) fn parse(mut data: &[u8]) -> WebResult<Value> {
    if data.len() > MAX_BYTES {
        return Err(bad_request(
            "Annotations Artifact Too Big. Maximum Allowable Size: 81920",
        ));
    }
    let invalid = || bad_request("Invalid job annotations");
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut sections = IndexMap::new();
    loop {
        let mut expanded = Vec::new();
        let mut member = GzDecoder::new(data);
        member
            .by_ref()
            .take((remaining + 1) as u64)
            .read_to_end(&mut expanded)
            .map_err(|_| invalid())?;
        remaining = remaining.checked_sub(expanded.len()).ok_or_else(invalid)?;
        let text = text(&expanded).ok_or_else(invalid)?;
        let lists: IndexMap<String, Vec<Annotation>> =
            serde_json::from_str(&text).map_err(|_| invalid())?;
        for (name, entries) in lists {
            if name.trim().is_empty()
                || name.chars().count() > 255
                || !entries
                    .iter()
                    .all(|entry| safe_link(&entry.external_link.url))
                || sections.contains_key(&name)
            {
                return Err(invalid());
            }
            sections.insert(name, entries);
            if sections.len() > MAX_LISTS {
                return Err(bad_request(
                    "Annotations files cannot have more than 20 annotation lists",
                ));
            }
        }
        data = member.into_inner();
        if data.is_empty() {
            break;
        }
    }
    Ok(Value::Array(
        sections
            .into_iter()
            .map(|(name, data)| json!({ "name": name, "data": data }))
            .collect(),
    ))
}

fn safe_link(value: &str) -> bool {
    value == value.trim()
        && !value.chars().any(char::is_control)
        && Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

fn text(data: &[u8]) -> Option<String> {
    let utf16 = data
        .strip_prefix(b"\xff\xfe")
        .map(|bytes| (bytes, u16::from_le_bytes as fn([u8; 2]) -> u16))
        .or_else(|| {
            data.strip_prefix(b"\xfe\xff")
                .map(|bytes| (bytes, u16::from_be_bytes as fn([u8; 2]) -> u16))
        });
    if let Some((bytes, decode)) = utf16 {
        let (words, tail) = bytes.as_chunks();
        if !tail.is_empty() {
            return None;
        }
        let words: Vec<u16> = words.iter().copied().map(decode).collect();
        return String::from_utf16(&words).ok();
    }
    String::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data).to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(bytes).unwrap();
        gzip.finish().unwrap()
    }

    #[test]
    fn parses_ordered_annotation_members_and_rejects_bad_reports() {
        let link =
            json!({"external_link":{"label":"Example","url":"https://example.invalid/page"}});
        let first = serde_json::to_vec(&json!({"section-z":[link]})).unwrap();
        let second = serde_json::to_vec(&json!({"section-a":[]})).unwrap();
        let members = [gzip(&first), gzip(&second)].concat();
        assert_eq!(
            parse(&members)
                .unwrap_or_else(|error| panic!("annotation fixture failed: {}", error.1)),
            json!([{"name":"section-z","data":[link]},{"name":"section-a","data":[]}])
        );
        let duplicate = [gzip(&first), gzip(&first)].concat();
        assert!(parse(&duplicate).is_err());
        assert!(
            parse(&gzip(br#"{"section":[{"external_link":{"label":"Email","url":"mailto:qa@example.invalid"}}]}"#)).is_err()
        );
        assert!(parse(&gzip(br#"[]"#)).is_err());
        assert!(parse(b"not a gzip report").is_err());
    }
}
