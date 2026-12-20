use super::{Account, ScopedNotification};
use crate::{
    App,
    access::WebResult,
    v4::notification_settings,
    web::{escape, stock_settings},
};
use axum::{
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};

pub(super) const ADDRESS_SCRIPT: &str = "/assets/forge-stock-notification-address.js";

const ASSETS: &str = concat!(
    r#"<script defer src="/assets/webpack/57725.b4fdeb5e.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/pages.profiles.e1df13f7.chunk.js"></script>"#,
    r#"<script defer src="/assets/forge-stock-notification-address.js"></script>"#,
);

pub(super) async fn address_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../web/settings/stock_notification_address.js"),
    )
}

pub(super) async fn render(
    app: &App,
    headers: &HeaderMap,
    actor: &str,
    account: Option<&Account>,
    scoped: &str,
    notice: &str,
) -> WebResult<Response> {
    let level = notification_settings::account_level(app, actor).await?;
    // Address fields are browser-only, as are updates to notification preferences.
    let address = account.map_or_else(String::new, |account| {
        format!(
            include_str!("../../web/settings/notification_address.html"),
            emails = email_list(account),
            primary = escape(account.primary_email.as_deref().unwrap_or_default()),
            notification_email = escape(account.notification_email.as_deref().unwrap_or_default()),
        )
    });
    let content = format!(
        include_str!("../../web/settings/stock_notifications.html"),
        address = address,
        levels = dropdown(&level, ""),
        checked = if account.is_some_and(|user| user.notified_of_own_activity) {
            "checked"
        } else {
            ""
        },
        scoped = scoped,
    );
    stock_settings::render(
        app,
        headers,
        actor,
        stock_settings::NOTIFICATIONS,
        stock_settings::Body {
            assets: ASSETS,
            notice,
            ..stock_settings::Body::html(&content)
        },
    )
    .await
}

fn email_list(account: &Account) -> String {
    escape(&serde_json::json!(&account.verified_emails).to_string())
}

fn dropdown(level: &str, scope: &str) -> String {
    let choices = if scope.is_empty() {
        r#"["watch","participating","mention","disabled"]"#
    } else {
        r#"["global","watch","participating","mention","disabled"]"#
    };
    let choices = escape(choices);
    let level = escape(level);
    format!(
        r#"<div class="js-vue-notification-dropdown" data-dropdown-items="{choices}"
  data-notification-level="{level}" data-help-page-path="/help/user/profile/notifications.md" data-show-label="true" {scope}></div>"#
    )
}

pub(super) fn row(setting: &ScopedNotification, group: Option<&Account>) -> String {
    let id = setting.id;
    let name = escape(&setting.name);
    let path = escape(&setting.path);
    let (scope, prefix, email) = if let Some(account) = group {
        let value = escape(setting.notification_email.as_deref().unwrap_or_default());
        let emails = email_list(account);
        let email = format!(
            r#"<form class="update-notifications gl-flex" method="post" action="/-/profile/groups/{path}/notifications"
  data-notification-address="notification_setting[notification_email]">
  <input type="hidden" name="_method" value="put">
  <div class="js-notification-email-listbox-input" data-name="notification_setting[notification_email]"
    data-emails="{emails}" data-empty-value-text="Global notification email" data-value="{value}" data-placement="bottom-end"></div>
</form>"#
        );
        (
            format!(r#"data-group-id="{id}" data-disabled="false""#),
            "/groups/",
            email,
        )
    } else {
        (
            format!(
                r#"data-project-id="{id}" data-container-class="gl-mr-3" data-disabled="false""#
            ),
            "/",
            String::new(),
        )
    };
    let icon = match setting.level.as_str() {
        "disabled" => "notifications-off",
        "watch" => "eye",
        "mention" => "at",
        "global" => "earth",
        _ => "notifications",
    };
    let levels = dropdown(&setting.level, &scope);
    let sprite = stock_settings::SPRITE;
    format!(
        r##"<li class="gl-py-3">
  <div class="gl-justify-between gl-items-center @md/panel:gl-flex">
    <div class="gl-mb-2 @md/panel:gl-mb-0"><svg class="s16 gl-mr-2" aria-hidden="true"><use href="{sprite}#{icon}"></use></svg><a href="{prefix}{path}">{name}</a></div>
    <div class="gl-flex gl-gap-3 gl-flex-wrap">{levels}{email}</div>
  </div>
</li>"##
    )
}

pub(super) fn scoped_sections(
    group_rows: &str,
    project_rows: &str,
    previous: &str,
    next: &str,
    group_count: i64,
    project_count: usize,
) -> String {
    let groups = if group_rows.is_empty() {
        r#"<p class="gl-text-subtle">You do not belong to any groups yet.</p>"#.to_owned()
    } else {
        format!(r#"<ul class="content-list">{group_rows}</ul>"#)
    };
    let projects = if project_rows.is_empty() {
        r#"<p class="gl-text-subtle">You do not belong to any projects yet.</p>"#.to_owned()
    } else {
        format!(r#"<ul class="content-list">{project_rows}</ul>"#)
    };
    format!(
        r#"<section class="gl-mt-5 gl-border gl-rounded-base">
  <div class="gl-p-4"><h2 class="gl-heading-4">Groups <span class="gl-badge">{group_count}</span></h2></div>
  <div class="gl-px-4">{groups}</div>
  <nav class="gl-flex gl-gap-3 gl-px-4" aria-label="Notification groups">{previous}{next}</nav>
</section>
<section class="gl-mt-5 gl-border gl-rounded-base">
  <div class="gl-p-4">
    <h2 class="gl-heading-4">Projects <span class="gl-badge">{project_count}</span></h2>
    <p class="gl-text-subtle">To specify the notification level per project of a group you belong to, visit the project page and change the notification level there.</p>
  </div>
  <div class="gl-px-4">{projects}</div>
</section>"#
    )
}
