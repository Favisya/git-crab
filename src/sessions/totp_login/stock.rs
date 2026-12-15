use super::{Language, view};
use crate::App;
use std::fmt::Write as _;

const SCRIPTS: [&str; 7] = [
    "/assets/webpack/runtime.badd6bdb.bundle.js",
    "/assets/webpack/vue3_runtime.0e984f22.chunk.js",
    "/assets/webpack/gitlab_ui.d36f5e00.chunk.js",
    "/assets/webpack/framework.2e4fe7c2.chunk.js",
    "/assets/webpack/main_shared.a204bc70.chunk.js",
    "/assets/webpack/33480.6df4a556.chunk.js",
    "/assets/webpack/pages.sessions.2fa5a531.chunk.js",
];
const STYLE: &str = "/assets/page_bundles/login-3ec976d9dffa42e31701205d5ec9278bcebc30cb236179b8ee23a08067fcc2da.css";
const ILLUSTRATIONS: [&str; 2] = [
    "/assets/webpack/empty-secrets-md.5b25120c.svg",
    "/assets/webpack/empty-service-desk-md.7ac3a7da.svg",
];

pub(super) fn page(
    app: &App,
    lang: Language,
    title: &str,
    notice: &str,
    csrf: &str,
    recovery: bool,
    remember: bool,
) -> Option<String> {
    let assets = app.stock_ce_assets.as_deref()?;
    if !SCRIPTS
        .into_iter()
        .chain(ILLUSTRATIONS)
        .chain([STYLE])
        .all(|asset| assets.contains(asset))
    {
        return None;
    }
    let mut head = format!(
        r#"<meta name="csrf-token" content="{csrf}">
<link rel="stylesheet" href="{STYLE}">
<script defer src="/assets/login/totp-stock.js"></script>"#
    );
    if let Some(source) = assets.locale(lang.text("en", "ru")) {
        write!(head, "<script defer src=\"{source}\"></script>").expect("writing HTML to a String");
    }
    for source in SCRIPTS {
        write!(head, "<script defer src=\"{source}\"></script>").expect("writing HTML to a String");
    }
    let method = if recovery { "recovery" } else { "totp" };
    let remember = u8::from(remember);
    let body = format!(
        r#"<div id="js-2fa" data-path="/users/sign_in" data-admin-mode="false"
 data-active-method="{method}" data-remember-me="{remember}" data-remember-me-enabled="true"
 data-webauthn-enabled="false" data-totp-enabled="true" data-email-enabled="false"></div>"#
    );
    Some(view::frame_with_head(lang, &body, title, notice, &head))
}
