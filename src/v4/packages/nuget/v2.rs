//! Chocolatey and explicit V2 NuGet feeds use a public OData descriptor.
//! CE echoes the requested identity, including for nonexistent packages. Only
//! the linked V3 download checks access and looks up the actual package.
use super::{
    App, HeaderMap, Path, Response, State, WebResult, bad_request, discovery, missing, spec,
};
use crate::web::escape;
use axum::{extract::Query, http::header, response::IntoResponse};
use serde::Deserialize;

const EDMX: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<edmx:Edmx xmlns:edmx="http://schemas.microsoft.com/ado/2007/06/edmx" Version="1.0">
<edmx:DataServices xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata" m:DataServiceVersion="2.0" m:MaxDataServiceVersion="2.0">
<Schema xmlns="http://schemas.microsoft.com/ado/2006/04/edm" Namespace="NuGetGallery.OData">
<EntityType Name="V2FeedPackage" m:HasStream="true">
<Key><PropertyRef Name="Id"/><PropertyRef Name="Version"/></Key>
<Property Name="Id" Type="Edm.String" Nullable="false"/>
<Property Name="Version" Type="Edm.String" Nullable="false"/>
<Property Name="Authors" Type="Edm.String"/>
<Property Name="Dependencies" Type="Edm.String"/>
<Property Name="Description" Type="Edm.String"/>
<Property Name="DownloadCount" Type="Edm.Int64" Nullable="false"/>
<Property Name="IconUrl" Type="Edm.String"/>
<Property Name="Published" Type="Edm.DateTime" Nullable="false"/>
<Property Name="ProjectUrl" Type="Edm.String"/>
<Property Name="Tags" Type="Edm.String"/>
<Property Name="Title" Type="Edm.String"/>
<Property Name="LicenseUrl" Type="Edm.String"/>
</EntityType></Schema>
<Schema xmlns="http://schemas.microsoft.com/ado/2006/04/edm" Namespace="NuGetGallery">
<EntityContainer Name="V2FeedContext" m:IsDefaultEntityContainer="true">
<EntitySet Name="Packages" EntityType="NuGetGallery.OData.V2FeedPackage"/>
<FunctionImport Name="FindPackagesById" ReturnType="Collection(NuGetGallery.OData.V2FeedPackage)" EntitySet="Packages">
<Parameter Name="id" Type="Edm.String" FixedLength="false" Unicode="false"/>
</FunctionImport></EntityContainer></Schema>
</edmx:DataServices></edmx:Edmx>"#;

fn xml(body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/xml; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
        ],
        body,
    )
        .into_response()
}

pub(super) async fn index(
    State(app): State<App>,
    Path(project): Path<i64>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let root = escape(&discovery(&app, project, &headers).await?);
    Ok(xml(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<service xmlns="http://www.w3.org/2007/app" xmlns:atom="http://www.w3.org/2005/Atom" xml:base="{root}/v2">
<workspace><atom:title type="text">Default</atom:title><collection href="Packages"><atom:title type="text">Packages</atom:title></collection></workspace>
</service>"#
    )))
}

#[derive(Deserialize, Default)]
pub(super) struct Filter {
    id: Option<String>,
    #[serde(rename = "$filter")]
    filter: Option<String>,
}

fn identity<'a>(resource: &'a str, query: &'a Filter) -> WebResult<(&'a str, &'a str)> {
    let invalid = || bad_request("Invalid NuGet package selector");
    let (name, version) = match resource {
        "FindPackagesById()" => {
            let id = query.id.as_deref().ok_or_else(invalid)?;
            (
                id.strip_prefix('\'')
                    .and_then(|id| id.strip_suffix('\''))
                    .unwrap_or(id),
                "",
            )
        }
        "Packages()" => {
            let filter = query.filter.as_deref().ok_or_else(invalid)?;
            let (_, rest) = filter.split_once("tolower(Id) eq '").ok_or_else(invalid)?;
            (rest.split_once('\'').ok_or_else(invalid)?.0, "")
        }
        _ => {
            let (id, version) = resource
                .strip_prefix("Packages(Id='")
                .and_then(|s| s.strip_suffix("')"))
                .and_then(|s| s.split_once("',Version='"))
                .ok_or_else(missing)?;
            spec::Version::parse(version).ok_or_else(invalid)?;
            (id, version)
        }
    };
    if !spec::valid_name(name) {
        return Err(invalid());
    }
    Ok((name, version))
}

fn entry(root: &str, name: &str, version: &str) -> String {
    let base = escape(&format!("{root}/v2"));
    let src = if version.is_empty() {
        base.clone()
    } else {
        escape(&format!(
            "{root}/download/{name}/{version}/{name}.{version}.nupkg"
        ))
    };
    let id = escape(&format!(
        "{root}/v2/Packages(Id='{name}',Version='{version}')"
    ));
    let title = escape(name);
    let version = escape(version);
    format!(
        r#"<entry xmlns="http://www.w3.org/2005/Atom" xmlns:d="http://schemas.microsoft.com/ado/2007/08/dataservices" xmlns:georss="http://www.georss.org/georss" xmlns:gml="http://www.opengis.net/gml" xmlns:m="http://schemas.microsoft.com/ado/2007/08/dataservices/metadata" xml:base="{base}">
<id>{id}</id><category term="V2FeedPackage" scheme="http://schemas.microsoft.com/ado/2007/08/dataservices/scheme"/>
<title type="text">{title}</title><content type="application/zip" src="{src}"/>
<m:properties><d:Version>{version}</d:Version></m:properties></entry>"#
    )
}

pub(super) async fn resource(
    State(app): State<App>,
    Path((project, resource)): Path<(i64, String)>,
    Query(filter): Query<Filter>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let root = discovery(&app, project, &headers).await?;
    if resource == "$metadata" {
        return Ok(xml(EDMX.to_owned()));
    }
    let (name, version) = identity(&resource, &filter)?;
    Ok(xml(entry(&root, name, version)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors_are_validated_and_text_and_attributes_are_escaped() {
        let query = Filter::default();
        for resource in [
            "Packages(Id='A<B',Version='1.0')",
            "Packages(Id='a',Version='1.0&quot;')",
            "Packages(Id='..',Version='1.0')",
        ] {
            assert!(identity(resource, &query).is_err());
        }
        let body = entry("https://example.test/a&b", "x<'\"&", "1.2");
        let doc = roxmltree::Document::parse(&body).unwrap();
        assert_eq!(
            doc.descendants()
                .find(|n| n.has_tag_name("title"))
                .unwrap()
                .text(),
            Some("x<'\"&")
        );
        assert!(roxmltree::Document::parse(EDMX).is_ok());
    }
}
