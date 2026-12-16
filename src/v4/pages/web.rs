use super::*;
use crate::{
    sessions::{browser_session_digest, page_locale, redirect_to_login, same_origin},
    v4::web_repository::stock_shell,
    web::{auxiliary_page, escape},
};
use axum::{
    Form,
    extract::{DefaultBodyLimit, OriginalUri},
    response::Redirect,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::fmt::Write as _;

const ROOT: &str = "/{owner}/{project}/-/pages";
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(ROOT, get(show).post(change))
        .route("/{owner}/{project}/-/pages/new", get(show))
        .route("/-/pages/auth/{project}", get(site::login))
        .layer(DefaultBodyLimit::max(16 * 1024))
}

fn mac(key: [u8; 32], id: Uuid) -> Hmac<Sha256> {
    let mut mac = Hmac::new_from_slice(&key).expect("session digest");
    mac.update(b"forge/pages/v1");
    mac.update(id.as_bytes());
    mac
}

async fn show(
    State(app): State<App>,
    Path((owner, name)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> WebResult<Response> {
    let Some(session) = browser_session_digest(&headers) else {
        return Ok(redirect_to_login(&app, &uri));
    };
    let mut auth = authorize(&app, &headers, &format!("{owner}/{name}"))
        .await
        .map_err(|e| {
            if e.0 == StatusCode::FORBIDDEN {
                missing()
            } else {
                e
            }
        })?;

    let records:Vec<(i64,i64,String,String)>=sqlx::query_as("SELECT id,job_id,status,coalesce(root_directory,'public') FROM pages_deployments
        WHERE project_id=$1 AND (delete_at IS NULL OR delete_at>now()) ORDER BY (status='active') DESC,id DESC LIMIT 50")
        .bind(auth.site.id).fetch_all(&mut *auth.tx).await.map_err(internal)?;
    auth.tx.commit().await.map_err(internal)?;
    let path = escape(&format!("/{}/{}/-/pages", auth.site.owner, auth.site.name));
    let url = escape(auth.site.url(auth.cfg)?.as_str().trim_end_matches('/'));
    let token = URL_SAFE_NO_PAD.encode(mac(session, auth.site.id).finalize().into_bytes());
    // Stock JavaScript disables the submitter before the browser serializes the form.
    let form = |action: &str| {
        format!(
            r#"<form action="{path}" method="post"><input type="hidden" name="authenticity_token" value="{token}"><input type="hidden" name="action" value="{action}">"#
        )
    };
    let mut body =
        String::from(r#"<div class="gl-mt-5"><h1 class="gl-heading-1">GitCrab Pages</h1>"#);
    if records.iter().any(|r| r.2 == "active") {
        write!(
            body,
            r#"<p>Your pages are served under <a href="{url}/" rel="noreferrer">{url}</a></p>"#
        )
        .unwrap();
    } else {
        body.push_str(r#"<h2 class="gl-heading-2">Deploy your website</h2><p>Add a Pages job to <code>.gitlab-ci.yml</code> and run the pipeline. The job must create the directory it publishes.</p><pre>create-pages:
  script:
    - mkdir -p public
    - echo "Hello" &gt; public/index.html
  pages: true</pre>"#);
    }
    body.push_str(if auth.site.private(auth.cfg) {
        "<p>Only project members can view this site.</p>"
    } else {
        "<p>Anyone can view this site.</p>"
    });
    if !records.is_empty() {
        body.push_str(r#"<h2 class="gl-heading-2">Pages deployments</h2><table class="table"><thead><tr><th>Job</th><th>Root directory</th><th>Status</th><th>Actions</th></tr></thead><tbody>"#);
        for (deployment, job, status, root) in records {
            write!(
                body,
                r#"<tr><td>#{job}</td><td><code>{}</code></td><td>{status}</td><td>"#,
                escape(&root)
            )
            .unwrap();
            let operation = match status.as_str() {
                "active" => Some(("stop", "Stop")),
                "stopped" => Some(("restore", "Restore")),
                _ => None,
            };
            if let Some((action, label)) = operation {
                write!(body,r#"{form}<input type="hidden" name="deployment" value="{deployment}"><button type="submit" class="btn gl-button btn-default" value="{action}">{label}</button></form>"#,form=form(action)).unwrap();
            }
            body.push_str("</td></tr>");
        }
        body.push_str("</tbody></table><p>Stopped deployments can be restored for 30 minutes.</p>");
    }
    let checked = |v: bool| if v { " checked" } else { "" };
    write!(body,r#"<h2 class="gl-heading-2">Pages settings</h2>{form}
        <p><label><input type="checkbox" name="unique" value="true"{}> Use unique domain</label></p>
        <p><label><input type="checkbox" name="https" value="true"{}> Force HTTPS</label></p>
        <button type="submit" class="btn gl-button btn-confirm" value="save">Save changes</button></form>"#,checked(auth.site.pages_unique_domain_enabled),checked(auth.cfg.https && auth.site.pages_https_only),form=form("save")).unwrap();
    if auth.site.pages_unique_domain_enabled {
        write!(body,r#"{form}<button class="btn gl-button btn-default gl-mt-3" value="regenerate">Regenerate unique domain</button></form>"#,form=form("regenerate")).unwrap();
    }
    write!(body,r#"<details class="gl-mt-5"><summary>Remove Pages</summary><p>This permanently removes all published and stopped deployments.</p>{form}<button class="btn gl-button btn-danger" value="remove">Remove Pages</button></form></details></div>"#,form=form("remove")).unwrap();
    if !stock_shell::enabled(&app) {
        return Ok(auxiliary_page(
            &headers,
            "Pages",
            &body,
            false,
            r#"<link rel="stylesheet" href="/assets/gitlab-ui/style.css">"#,
        ));
    }
    stock_shell::render(
        &app,
        &auth.project,
        &auth.actor,
        stock_shell::Page {
            lang: page_locale(&headers),
            active: "pages",
            body: &body,
            assets: &format!(r#"<meta name="csrf-token" content="{token}">"#),
            id: "projects:pages:show",
            type_id: "",
            title: "Pages",
            reference: None,
            globals: None,
        },
    )
    .await
}

#[derive(Deserialize)]
struct Changes {
    authenticity_token: String,
    action: String,
    deployment: Option<i64>,
    unique: Option<bool>,
    https: Option<bool>,
}

async fn change(
    State(app): State<App>,
    Path((owner, name)): Path<(String, String)>,
    headers: HeaderMap,
    Form(input): Form<Changes>,
) -> WebResult<Response> {
    let session = browser_session_digest(&headers)
        .filter(|_| same_origin(&app, &headers))
        .ok_or_else(super::super::issues::forbidden)?;
    let mut auth = authorize(&app, &headers, &format!("{owner}/{name}")).await?;
    if !URL_SAFE_NO_PAD
        .decode(input.authenticity_token)
        .is_ok_and(|bytes| mac(session, auth.site.id).verify_slice(&bytes).is_ok())
    {
        return Err(access::WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid authenticity token.",
        ));
    }
    super::super::lifecycle::writable(&mut auth.tx, auth.site.id).await?;
    match input.action.as_str() {
        "save" => {
            auth.change(
                Settings {
                    pages_unique_domain_enabled: Some(input.unique.unwrap_or(false)),
                    pages_https_only: Some(input.https.unwrap_or(false)),
                    ..Default::default()
                },
                false,
            )
            .await?
        }
        "regenerate" => auth.change(Settings::default(), true).await?,
        "remove" => auth.unpublish().await?,
        "stop" | "restore" => {
            auth.transition(
                input.deployment.ok_or_else(missing)?,
                input.action == "restore",
            )
            .await?
        }
        _ => return Err(bad_request("Unknown Pages operation")),
    }
    auth.tx.commit().await.map_err(internal)?;
    Ok(Redirect::to(&format!("/{}/{}/-/pages", auth.site.owner, auth.site.name)).into_response())
}

impl Authorized<'_> {
    pub(super) async fn transition(&mut self, deployment: i64, restore: bool) -> WebResult<()> {
        let active: bool = sqlx::query_scalar(
            "SELECT status='active' FROM pages_deployments WHERE id=$1 AND project_id=$2
            AND (status='active' OR (status='stopped' AND delete_at>now())) FOR UPDATE",
        )
        .bind(deployment)
        .bind(self.site.id)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
        if active != restore {
            worker::stop(&mut self.tx, self.site.id)
                .await
                .map_err(internal)?;
            if restore {
                sqlx::query(
                    "UPDATE pages_deployments SET status='active',updated_at=now(),delete_at=NULL WHERE id=$1",
                )
                .bind(deployment)
                .execute(&mut *self.tx)
                .await
                .map_err(internal)?;
            }
        }
        Ok(())
    }
}
