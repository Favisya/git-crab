use super::{WebResult, bad_request};
use roxmltree::{Document, Node, ParsingOptions};
use serde_json::{Value, json};
use std::io::{Cursor, Read};
use zip::ZipArchive;

const MAX_NUSPEC: u64 = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Version([u64; 4], semver::Prerelease, String);

impl Version {
    pub(super) fn parse(text: &str) -> Option<Self> {
        if text.len() > 255 {
            return None;
        }
        let (release, build) = match text.split_once('+') {
            Some((release, build))
                if !build.is_empty() && semver::BuildMetadata::new(build).is_ok() =>
            {
                (release, build)
            }
            Some(_) => return None,
            None => (text, ""),
        };
        let (core, pre) = match release.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, pre),
            Some(_) => return None,
            None => (release, ""),
        };
        let mut numbers = [0; 4];
        if !core.contains('.') {
            return None;
        }
        for (i, n) in core.split('.').enumerate() {
            if !n.bytes().all(|b| b.is_ascii_digit())
                || (i < 3 && n.len() > 1 && n.starts_with('0'))
            {
                return None;
            }
            *numbers.get_mut(i)? = n.parse().ok()?;
        }
        Some(Self(
            numbers,
            semver::Prerelease::new(&pre.to_ascii_lowercase()).ok()?,
            build.to_ascii_lowercase(),
        ))
    }

    pub(super) fn normalized(&self) -> String {
        let [a, b, c, d] = self.0;
        let mut out = format!("{a}.{b}.{c}");
        if d != 0 {
            out.push_str(&format!(".{d}"));
        }
        if !self.1.is_empty() {
            out.push('-');
            out.push_str(self.1.as_str());
        }
        out
    }
}

pub(super) struct Manifest {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) metadata: Value,
}

pub(super) fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-+._".contains(&b))
}

fn dependency_group(node: Node<'_, '_>) -> WebResult<Value> {
    let mut group = json!({"@type":"PackageDependencyGroup"});
    if let Some(target) = node.attribute("targetFramework") {
        if target.len() > 255 {
            return Err(bad_request("Invalid target framework"));
        }
        group["targetFramework"] = json!(target);
    }
    let mut deps = Vec::new();
    for dep in node.children().filter(|n| n.has_tag_name("dependency")) {
        let id = dep
            .attribute("id")
            .filter(|id| valid_name(id))
            .ok_or_else(|| bad_request("Invalid dependency name"))?;
        let range = dep.attribute("version");
        if range.is_some_and(|s| s.len() > 255) {
            return Err(bad_request("Invalid dependency version"));
        }
        deps.push(json!({"@type":"PackageDependency","id":id,"range":range}));
    }
    if !deps.is_empty() {
        group["dependencies"] = Value::Array(deps);
    }
    Ok(group)
}

fn parse(xml: &str, symbol: bool) -> WebResult<Manifest> {
    let invalid = || bad_request("Invalid NuGet package metadata");
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 32768,
            ..Default::default()
        },
    )
    .map_err(|_| invalid())?;
    let package = doc.root_element();
    if !package.has_tag_name("package") {
        return Err(invalid());
    }
    let mut nodes = package.children().filter(|n| n.has_tag_name("metadata"));
    let metadata = nodes.next().ok_or_else(invalid)?;
    if nodes.next().is_some() {
        return Err(invalid());
    }
    let field = |tag: &str| {
        let mut matches = metadata.children().filter(|n| n.has_tag_name(tag));
        let text = matches
            .next()
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim();
        if matches.next().is_some() {
            Err(invalid())
        } else {
            Ok(text)
        }
    };
    let name = field("id")?;
    let version = field("version")?;
    let normalized = Version::parse(version).ok_or_else(invalid)?.normalized();
    let authors = field("authors")?;
    let description = field("description")?;
    if !valid_name(name)
        || (authors.is_empty() && !symbol)
        || authors.chars().count() > 255
        || description.is_empty()
        || description.chars().count() > 4000
    {
        return Err(invalid());
    }
    let tags = field("tags")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut fields =
        json!({"authors":authors,"description":description,"summary":description,"tags":tags});
    for key in ["projectUrl", "licenseUrl", "iconUrl"] {
        let text = field(key)?;
        if text.is_empty() {
            continue;
        }
        let url = url::Url::parse(text).map_err(|_| invalid())?;
        if text.len() > 255
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(invalid());
        }
        fields[key] = json!(text);
    }
    let mut groups = Vec::new();
    for deps in metadata
        .children()
        .filter(|n| n.has_tag_name("dependencies"))
    {
        if deps.children().any(|n| n.has_tag_name("dependency")) {
            groups.push(dependency_group(deps)?);
        }
        for group in deps.children().filter(|n| n.has_tag_name("group")) {
            groups.push(dependency_group(group)?);
        }
    }
    Ok(Manifest {
        name: name.into(),
        version: version.into(),
        metadata: json!({"normalized":normalized,"fields":fields,"groups":groups}),
    })
}

pub(super) fn extract(data: &[u8], symbol: bool) -> WebResult<Manifest> {
    let invalid = || bad_request("Invalid NuGet package archive");
    let mut zip = ZipArchive::new(Cursor::new(data)).map_err(|_| invalid())?;
    // Only read the manifest, never extract paths supplied by the publisher.
    let path = {
        let mut manifests = zip
            .file_names_raw()
            .filter(|name| name.ends_with(b".nuspec"));
        let path = manifests
            .next()
            .ok_or_else(|| bad_request("nuspec file not found"))?
            .to_owned();
        if manifests.next().is_some() || path.contains(&b'/') || path.contains(&b'\\') {
            return Err(invalid());
        }
        path
    };
    let index = zip.index_for_name_raw(&path).ok_or_else(invalid)?;
    let entry = zip.by_index(index).map_err(|_| invalid())?;
    let size = entry.size();
    if size > MAX_NUSPEC {
        return Err(bad_request("nuspec file too big"));
    }
    let mut xml = String::new();
    let consumed = entry
        .take(MAX_NUSPEC + 1)
        .read_to_string(&mut xml)
        .map_err(|_| invalid())?;
    if consumed as u64 != size {
        return Err(invalid());
    }
    parse(&xml, symbol)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_identity_and_order() {
        let parse = |s| Version::parse(s).unwrap();
        assert_eq!(parse("1.2").normalized(), "1.2.0");
        assert_eq!(parse("1.2.3.0+build").normalized(), "1.2.3");
        assert_eq!(parse("1.2.3.4-RC.1").normalized(), "1.2.3.4-rc.1");
        assert!(parse("1.10.0") > parse("1.9.9.99"));
        assert!(parse("1.0.0") > parse("1.0.0-preview"));
        assert!(parse("1.0.0-preview.10") > parse("1.0.0-preview.2"));
        for invalid in [
            "1",
            "1.2.",
            "1.2.3.4.5",
            "1.2.3-",
            "1.2+/",
            "1.2.3-..",
            "1../2",
        ] {
            assert!(Version::parse(invalid).is_none());
        }
    }

    #[test]
    fn rejects_ambiguous_identity_and_external_entities() {
        let body = "<metadata><id>One</id><version>1.2</version><authors>Test</authors><description>Text</description></metadata>";
        assert!(parse(&format!("<package>{body}</package>"), false).is_ok());
        assert!(parse(&format!("<package>{body}{body}</package>"), false).is_err());
        assert!(parse(&format!("<!DOCTYPE package [<!ENTITY test SYSTEM 'file:///invalid'>]><package>{body}</package>"),false).is_err());
    }
}
