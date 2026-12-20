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
