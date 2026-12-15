use super::{
    append, basic_auth, has_open_review, teamcity_ssl, text, valid_merge_request, valid_push,
};
use crate::{App, web};
use anyhow::{Context, Result};
use serde_json::Value;
use url::Url;

fn queue_document(branch: &str, build_type: &str) -> String {
    // Match Ruby String#encode(xml: :attr), including apostrophes.
    let attr = |s: &str| web::escape(s).replace("&#39;", "&apos;");
    format!(
        r#"<build branchName="{}"><buildType id="{}"/></build>"#,
        attr(branch),
        attr(build_type)
    )
}

pub(super) async fn send(
    app: &App,
    slug: &str,
    props: &Value,
    event: &str,
    payload: &Value,
    key: &str,
) -> Result<Option<u16>> {
    let field = |key| text(props, key).context("missing CI integration setting");
    let branch = match (slug, event) {
        ("bamboo", "push") => None,
        ("teamcity", "push") if valid_push(payload) => {
            if has_open_review(app, payload).await? {
                return Ok(None);
            }
            Some(
                text(payload, "ref")
                    .and_then(|r| r.strip_prefix("refs/heads/"))
                    .context("missing push branch")?,
            )
        }
        ("teamcity", "merge_request") if valid_merge_request(payload) => Some(
            text(&payload["object_attributes"], "source_branch")
                .context("missing source branch")?,
        ),
        _ => return Ok(None),
    };
    let mut headers = vec![
        ("Authorization", basic_auth(props)?),
        ("Idempotency-Key", key.to_owned()),
    ];
    let response = if let Some(branch) = branch {
        let mut url = Url::parse(field("teamcity_url")?)?;
        append(&mut url, ["httpAuth", "app", "rest", "buildQueue"])?;
        let body = queue_document(branch, field("build_type")?);
        headers.push(("Content-Type", "application/xml".to_owned()));
        app.webhook_remote
            .post_webhook(url, &headers, body.as_bytes(), teamcity_ssl(props))
            .await?
    } else {
        let mut url = Url::parse(field("bamboo_url")?)?;
        append(&mut url, ["updateAndBuild.action"])?;
        url.query_pairs_mut()
            .append_pair("buildKey", field("build_key")?)
            .append_pair("os_authType", "basic");
        app.webhook_remote
            .get_webhook(url, &headers, props["enable_ssl_verification"] != false)
            .await?
    };
    Ok(Some(response.status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn teamcity_verifies_only_https_tenants_unless_explicitly_configured() {
        let mut settings = json!({});
        for (host, expected) in [
            ("https://org.teamcity.com/sub", true),
            ("https://org.sub.teamcity.com", false),
            ("https://teamcity.com", false),
            ("http://org.teamcity.com", false),
            ("https://teamcity.example.org", false),
        ] {
            settings["teamcity_url"] = json!(host);
            assert_eq!(teamcity_ssl(&settings), expected, "{host}");
        }
        for explicit in [true, false] {
            settings["enable_ssl_verification"] = json!(explicit);
            for url in ["https://tenant.teamcity.com", "http://teamcity.example.org"] {
                settings["teamcity_url"] = json!(url);
                assert_eq!(teamcity_ssl(&settings), explicit);
            }
        }
    }

    #[test]
    fn xml_attributes_cannot_introduce_build_elements() {
        assert_eq!(
            queue_document("topic/a&b", "build\"><'x'"),
            r#"<build branchName="topic/a&amp;b"><buildType id="build&quot;&gt;&lt;&apos;x&apos;"/></build>"#
        );
    }
}
