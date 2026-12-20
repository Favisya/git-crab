//! CE exposes service descriptions and OData selectors even on private
//! projects. These checks make no claim about reading a NuGet package.
use super::Probe;
use roxmltree::Document;
use serde_json::Value;

const INDEX: &str = "/projects/:id/packages/nuget/index";
const V2: &str = "/projects/:id/packages/nuget/v2";
const METADATA: &str = "/projects/:id/packages/nuget/v2/$metadata";
const FIND: &str = r"/projects/:project_id/packages/nuget/v2/FindPackagesById\(\)";
const FILTER: &str = r"/projects/:project_id/packages/nuget/v2/Packages\(\)";
const PACKAGE: &str = r"/projects/:project_id/packages/nuget/v2/Packages\(Id='*package_name',Version='*package_version'\)";
const XML_BASE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "base");

pub(super) fn contract(route: &str) -> Option<&'static str> {
    match route.strip_prefix("GET ")? {
        INDEX => Some(
            "Reporter and outsider see identical NuGet v3 discovery URLs for all nine resources",
        ),
        V2 => Some("Reporter and outsider see the same public NuGet v2 Packages collection"),
        METADATA => Some(
            "Reporter and outsider see the same NuGet v2 feed schema and FindPackagesById operation",
        ),
        FIND | FILTER => Some(
            "Reporter and outsider see identical public OData selectors without a resolved version",
        ),
        PACKAGE => Some(
            "Reporter and outsider see the same versioned OData selector and project download URL",
        ),
        _ => None,
    }
}

fn endpoint(address: Option<&str>, path: &str) -> bool {
    address
        .and_then(|s| url::Url::parse(s).ok())
        .is_some_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.path() == path
                && url.query().is_none()
                && url.fragment().is_none()
        })
}

fn index(v: &Value, root: &str) -> bool {
    let expected = [
        ("SearchQueryService", "/query"),
        ("SearchQueryService/3.0.0-beta", "/query"),
        ("SearchQueryService/3.0.0-rc", "/query"),
        ("RegistrationsBaseUrl", "/metadata"),
        ("RegistrationsBaseUrl/3.0.0-beta", "/metadata"),
        ("RegistrationsBaseUrl/3.0.0-rc", "/metadata"),
        ("PackageBaseAddress/3.0.0", "/download"),
        ("PackagePublish/2.0.0", ""),
        ("SymbolPackagePublish/4.9.0", "/symbolpackage"),
    ];
    let Some(rows) = v["resources"].as_array() else {
        return false;
    };
    let Some(base) = rows
        .iter()
        .find(|row| row["@type"] == "PackagePublish/2.0.0")
        .and_then(|row| row["@id"].as_str())
    else {
        return false;
    };
    v["version"] == "3.0.0"
        && rows.len() == expected.len()
        && endpoint(Some(base), root)
        && expected.iter().all(|&(kind, path)| {
            rows.iter().any(|row| {
                row["@type"] == kind
                    && row["@id"] == format!("{base}{path}")
                    && row["comment"].as_str().is_some_and(|s| !s.is_empty())
            })
        })
}

fn xml(v: &Value) -> Option<Document<'_>> {
    Document::parse(v.as_str()?).ok()
}

fn metadata(v: &Value) -> bool {
    let Some(doc) = xml(v) else {
        return false;
    };
    let root = doc.root_element();
    let schema = "http://schemas.microsoft.com/ado/2006/04/edm";
    root.has_tag_name(("http://schemas.microsoft.com/ado/2007/06/edmx", "Edmx"))
        && root.attribute("Version") == Some("1.0")
        && root.descendants().any(|n| {
            n.has_tag_name((schema, "EntitySet"))
                && n.attribute("Name") == Some("Packages")
                && n.attribute("EntityType") == Some("NuGetGallery.OData.V2FeedPackage")
        })
        && root.descendants().any(|n| {
            n.has_tag_name((schema, "FunctionImport"))
                && n.attribute("Name") == Some("FindPackagesById")
                && n.attribute("EntitySet") == Some("Packages")
                && n.attribute("ReturnType") == Some("Collection(NuGetGallery.OData.V2FeedPackage)")
        })
}

fn entry(v: &Value, root: &str, name: &str, version: &str) -> bool {
    let Some(doc) = xml(v) else {
        return false;
    };
    let entry = doc.root_element();
    let Some(base) = entry.attribute(XML_BASE) else {
        return false;
    };
    let atom = "http://www.w3.org/2005/Atom";
    let id = format!("{base}/Packages(Id='{name}',Version='{version}')");
    let download = if version.is_empty() {
        base.to_owned()
    } else {
        format!(
            "{}/download/{name}/{version}/{name}.{version}.nupkg",
            base.trim_end_matches("/v2")
        )
    };
    entry.has_tag_name((atom, "entry"))
        && endpoint(Some(base), &format!("{root}/v2"))
        && entry
            .children()
            .any(|n| n.has_tag_name((atom, "title")) && n.text() == Some(name))
        && entry
            .children()
            .any(|n| n.has_tag_name((atom, "id")) && n.text() == Some(id.as_str()))
        && entry.children().any(|n| {
            n.has_tag_name((atom, "content"))
                && n.attribute("type") == Some("application/zip")
                && n.attribute("src") == Some(download.as_str())
        })
        && entry.descendants().any(|n| {
            n.has_tag_name((
                "http://schemas.microsoft.com/ado/2007/08/dataservices",
                "Version",
            )) && n.text().unwrap_or_default() == version
        })
}

pub(super) fn run(p: &mut Probe, registry: u64, version: &str) {
    let path = format!("/projects/{registry}/packages/nuget");
    let root = format!("/api/v4{path}");
    p.check(INDEX, "reporter", &format!("{path}/index.json"), |v| {
        index(v, &root)
    });
    p.check(V2, "reporter", &format!("{path}/v2"), |v| {
        let Some(doc) = xml(v) else {
            return false;
        };
        let service = doc.root_element();
        service.has_tag_name(("http://www.w3.org/2007/app", "service"))
            && endpoint(service.attribute(XML_BASE), &format!("{root}/v2"))
            && service.descendants().any(|node| {
                node.has_tag_name("collection") && node.attribute("href") == Some("Packages")
            })
    });
    p.check(
        METADATA,
        "reporter",
        &format!("{path}/v2/$metadata"),
        metadata,
    );
    for (route, selector, name) in [
        (FIND, "FindPackagesById()?id=%27Demo%27", "Demo"),
        (
            FILTER,
            "Packages()?$filter=tolower(Id)%20eq%20%27demo%27",
            "demo",
        ),
    ] {
        p.check(route, "reporter", &format!("{path}/v2/{selector}"), |v| {
            entry(v, &root, name, "")
        });
    }
    p.check(
        PACKAGE,
        "reporter",
        &format!("{path}/v2/Packages(Id='Demo',Version='{version}')"),
        |v| entry(v, &root, "Demo", version),
    );
}

#[test]
fn odata_selectors_bind_project_version_and_content_url() {
    let path = "/api/v4/projects/42/packages/nuget";
    let base = format!("https://example.invalid{path}");
    let body = format!(
        r#"<entry xmlns="http://www.w3.org/2005/Atom" xml:base="{base}/v2">
        <id>{base}/v2/Packages(Id='Demo',Version='1.0.100')</id><title>Demo</title>
        <content type="application/zip" src="{base}/download/Demo/1.0.100/Demo.1.0.100.nupkg"/>
        <d:Version xmlns:d="http://schemas.microsoft.com/ado/2007/08/dataservices">1.0.100</d:Version>
        </entry>"#
    );
    let value = Value::String(body.clone());
    assert!(entry(&value, path, "Demo", "1.0.100"));
    assert!(!entry(&value, path, "Demo", ""));
    assert!(!entry(
        &value,
        "/api/v4/projects/43/packages/nuget",
        "Demo",
        "1.0.100"
    ));
    assert!(!entry(
        &Value::String(body.replace(".nupkg", ".zip")),
        path,
        "Demo",
        "1.0.100"
    ));
}
