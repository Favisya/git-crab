//! CE uses shared/web_hooks for both system and project webhooks. Keep
//! secret values out of the browser and each controller's CSRF tokens intact.
use crate::web::escape;
use serde_json::Value;

pub(super) const SECRET_MASK: &str = "************";

pub(super) struct HookForm<'a> {
    pub(super) system: bool,
    pub(super) root: &'a str,
    pub(super) id: Option<i64>,
    pub(super) token: &'a str,
    pub(super) delete_token: &'a str,
    pub(super) name: Option<&'a str>,
    pub(super) description: Option<&'a str>,
    pub(super) url: Option<&'a str>,
    pub(super) secret: bool,
    pub(super) has_signing: bool,
    pub(super) verify_ssl: bool,
    pub(super) triggers: Value,
}

impl HookForm<'_> {
    pub(super) fn render(self) -> String {
        let root = self.root;
        let path = self
            .id
            .map_or_else(|| root.to_owned(), |id| format!("{root}/{id}"));
        let (form_id, actions, delete_form) = if let Some(id) = self.id {
            (
                format!("edit_hook_{id}"),
                format!(include_str!("../../../web/hooks/edit.html"), root = root),
                format!(
                    r#"<form id="delete-hook" action="{path}" method="post">
<input type="hidden" name="_method" value="delete">
<input type="hidden" name="authenticity_token" value="{}"></form>"#,
                    self.delete_token
                ),
            )
        } else {
            (
                "new_hook".to_owned(),
                include_str!("../../../web/hooks/create.html").to_owned(),
                String::new(),
            )
        };
        format!(
            include_str!("../../../web/hooks/form.html"),
            system = self.system,
            form_id = form_id,
            path = path,
            token = self.token,
            actions = actions,
            delete_form = delete_form,
            new = self.id.is_none(),
            triggers = escape(&self.triggers.to_string()),
            name = escape(self.name.unwrap_or_default()),
            description = escape(self.description.unwrap_or_default()),
            url = escape(self.url.unwrap_or_default()),
            secret = if self.secret { SECRET_MASK } else { "" },
            has_signing = self.has_signing,
            ssl_checked = if self.verify_ssl { "checked" } else { "" }
        )
    }
}
pub(super) fn badge(label: &str, variant: &str) -> String {
    format!(
        r#"<span class="gl-badge badge badge-pill badge-{variant}"><span class="gl-badge-content">{}</span></span> "#,
        escape(label)
    )
}

pub(super) fn status_badge(status: &str) -> String {
    badge(
        status,
        if status.starts_with('2') {
            "success"
        } else {
            "danger"
        },
    )
}

// CE shared/hook_logs/{index,recent_deliveries_table,content}. Each controller
// supplies the already-authorized event and its own retry CSRF token.
pub(super) fn deliveries(rows: String, links: &str) -> String {
    format!(
        include_str!("../../../web/hooks/deliveries.html"),
        rows = rows,
        after = if rows.is_empty() {
            r#"<div class="gl-text-center gl-mt-7"><h4>No webhook events</h4><p>Webhook events are displayed here.</p></div>"#
        } else {
            links
        }
    )
}

pub(super) struct Delivery<'a> {
    pub(super) path: String,
    pub(super) trigger: &'a str,
    pub(super) status: &'a str,
    pub(super) at: chrono::DateTime<chrono::Utc>,
    pub(super) duration: f64,
    pub(super) attempt: Option<i16>,
}

// Service hooks expose only allowlisted request metadata. Their destination,
// credentials, response body and headers never enter the view.
pub(super) struct Transport<'a> {
    pub(super) url: &'a str,
    pub(super) request_headers: &'a Value,
    pub(super) response_headers: &'a Value,
    pub(super) response: &'a str,
}

fn headers(values: &Value) -> String {
    use std::fmt::Write as _;
    let mut html = "<h4>Headers</h4><pre>".to_owned();
    for (name, value) in values.as_object().into_iter().flatten() {
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        write!(
            html,
            r#"<span class="gl-font-bold">{}:</span> {}<br>"#,
            escape(name),
            escape(&text)
        )
        .unwrap();
    }
    html.push_str("</pre>");
    html
}

impl Delivery<'_> {
    fn attempt(&self) -> String {
        self.attempt
            .map_or_else(String::new, |n| badge(&format!("Attempt {n}"), "neutral"))
    }

    pub(super) fn row(&self) -> String {
        format!(
            include_str!("../../../web/hooks/delivery.html"),
            path = self.path,
            at = self.at.to_rfc3339(),
            duration = self.duration,
            status = status_badge(self.status),
            trigger = badge(self.trigger, "neutral"),
            attempt = self.attempt()
        )
    }

    pub(super) fn details(
        &self,
        token: &str,
        request: &Value,
        transport: Option<Transport<'_>>,
        admin_notice: Option<&str>,
    ) -> String {
        let (url, response, request_headers, notice_metadata) = match transport {
            Some(data) => (
                escape(data.url),
                format!(
                    r#"<pre class="gl-mt-3">{}</pre>{}"#,
                    if data.response.is_empty() {
                        "Response body is empty".to_owned()
                    } else {
                        escape(data.response)
                    },
                    headers(data.response_headers)
                ),
                headers(data.request_headers),
                "",
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                r#"<p class="gl-text-subtle">Only request metadata is shown.</p>"#,
            ),
        };
        format!(
            include_str!("../../../web/hooks/log.html"),
            heading = if admin_notice.is_some() {
                r#"<header class="gl-mt-2 gl-mb-5"><h1 class="gl-heading-1 !gl-m-0" data-testid="page-heading">Request details</h1></header>"#
            } else {
                r#"<h2 class="page-title gl-text-size-h-display">Request details</h2><hr>"#
            },
            notice = admin_notice.unwrap_or_default(),
            token = token,
            path = self.path,
            at = self.at.to_rfc3339(),
            duration = self.duration,
            status = status_badge(self.status),
            trigger = badge(self.trigger, "neutral"),
            attempt = self.attempt(),
            url = url,
            response = response,
            request = escape(&serde_json::to_string_pretty(request).unwrap_or_default()),
            request_headers = request_headers,
            notice_metadata = notice_metadata
        )
    }
}
