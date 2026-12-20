use super::login_csrf::Form;
use crate::{App, access::WebResult};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;

const FORM: &str = include_str!("../../web/login.html");

#[derive(Deserialize, Default)]
pub struct LanguageChoice {
    locale: Option<String>,
    two_factor_method: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Language {
    English,
    Russian,
}

impl Language {
    fn parse(tag: &str) -> Option<Self> {
        match tag.split('-').next()? {
            t if t.eq_ignore_ascii_case("en") => Some(Self::English),
            t if t.eq_ignore_ascii_case("ru") => Some(Self::Russian),
            _ => None,
        }
    }

    pub(super) fn preferred(headers: &HeaderMap) -> Self {
        headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| {
                s.split(';')
                    .find_map(|s| Self::parse(s.trim().strip_prefix("preferred_language=")?))
            })
            .unwrap_or(Self::English)
    }

    pub(super) fn text<'a>(self, en: &'a str, ru: &'a str) -> &'a str {
        match self {
            Self::English => en,
            Self::Russian => ru,
        }
    }
}

pub(super) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub(super) fn response(status: StatusCode, html: String) -> Response {
    (status, [
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'self'; style-src 'self' 'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=' 'sha256-iQi8HnDMYhR/rg/stOXBtxyJeqmkqxpSKKGnAlAKC1w='; style-src-attr 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; font-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ], Html(html)).into_response()
}

pub(super) fn frame(lang: Language, body: &str, title: &str, notice: &str) -> String {
    frame_with_head(lang, body, title, notice, "")
}

pub(super) fn frame_with_head(
    lang: Language,
    body: &str,
    title: &str,
    notice: &str,
    head: &str,
) -> String {
    let locale = lang.text("",r#"<script defer src="/assets/locale/ru/app-59547bbf38dfd8c2318105a2a2e8288e517bfcfb65f7ec1ba959a1ea71d79a0a.js"></script>"#);
    let scripts =
        crate::stock_ce_assets::scripts(&["main", "pages.sessions", "pages.sessions.new"]);
    let layout = FORM
        .replace("{{styles}}", include_str!("../../web/ce_styles.html"))
        .replace("{{scripts}}", &format!("{locale}{scripts}"))
        .replace("{{head}}", head)
        .replace("<title>{{sign-in}}", &format!("<title>{title}"))
        .replace("{{notice}}", notice);
    crate::web::brand::current().login(translate(lang, layout).replace("{{body}}", body))
}
fn translate(lang: Language, mut html: String) -> String {
    let text = |en, ru| lang.text(en, ru);

    for (key, en, ru) in [
        ("{{lang}}", "en", "ru"),
        ("{{sign-in}}", "Sign in", "Войти"),
        ("{{password}}", "Password", "Пароль"),
        ("{{help}}", "Help", "Справка"),
        ("{{about}}", "About GitCrab", "О GitCrab"),
        ("{{forum}}", "GitCrab issues", "Задачи GitCrab"),
        ("{{resources}}", "Resources", "Ресурсы"),
    ] {
        html = html.replace(key, text(en, ru));
    }
    html.replace(
        "{{explore}}",
        &format!(r#"<a href="/explore">{}</a>"#, text("Explore", "Обзор")),
    )
}

pub(super) fn form(lang: Language, csrf: &Form, input: Option<&super::Login>) -> Response {
    sign_in_form(lang, csrf, input, None, super::registration::enabled())
}
pub(super) fn login_notice(
    lang: Language,
    csrf: &Form,
    message: &str,
    status: StatusCode,
) -> Response {
    sign_in_form(
        lang,
        csrf,
        None,
        Some((message, status)),
        super::registration::enabled(),
    )
}
fn sign_in_form(
    lang: Language,
    csrf: &Form,
    input: Option<&super::Login>,
    flash: Option<(&str, StatusCode)>,
    signup_enabled: bool,
) -> Response {
    let title = lang.text("Sign in", "Войти");
    let notice = if input.is_some() {
        lang.text(
            "<p role=\"alert\">Invalid login or password.</p>",
            "<p role=\"alert\">Неверное имя пользователя или пароль.</p>",
        )
    } else {
        ""
    };
    let notice = flash
        .map(|(msg, _)| format!("<p role=\"status\">{}</p>", escape(msg)))
        .unwrap_or_else(|| notice.to_string());
    let signup = if signup_enabled {
        format!(
            "<p class=\"register\">{} <a data-testid=\"register-link\" href=\"/users/sign_up\">{}</a></p>",
            lang.text("Don't have an account yet?", "Ещё нет учётной записи?"),
            lang.text("Register now", "Зарегистрироваться")
        )
    } else {
        String::new()
    };
    let body = include_str!("../../web/login/password-form.html")
        .replace("{{signup}}", &signup)
        .replace(
            "{{remember-value}}",
            if input.is_some_and(super::Login::remember) {
                "1"
            } else {
                "0"
            },
        )
        .replace(
            "{{login-value}}",
            &input.map(|i| escape(&i.username)).unwrap_or_default(),
        );
    let head = format!(r#"<meta name="csrf-token" content="{}">"#, csrf.token());
    let html = frame_with_head(lang, &body, title, &notice, &head);
    let mut response = response(
        if let Some((_, status)) = flash {
            status
        } else if input.is_some() {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::OK
        },
        html,
    );
    csrf.set_cookie(&mut response);
    response
}

pub async fn page(
    State(app): State<App>,
    headers: HeaderMap,
    Query(choice): Query<LanguageChoice>,
) -> WebResult<Response> {
    if super::signed_in(&app, &headers).await? {
        return Ok(super::signed_in_redirect());
    }
    let selected = choice.locale.as_deref().and_then(Language::parse);
    let language = selected.unwrap_or_else(|| Language::preferred(&headers));
    if let Some(method @ ("recovery" | "totp")) = choice.two_factor_method.as_deref()
        && let Some(challenge) = super::totp_login::show(&app, &headers, language, method).await?
    {
        return Ok(challenge);
    }
    let csrf = Form::new(&app, &headers);
    let signup_enabled = super::registration::signup_enabled(&app.db).await?;
    let mut result = super::account_lock::sign_in_notice(&app, &headers, language, &csrf)
        .unwrap_or_else(|| sign_in_form(language, &csrf, None, None, signup_enabled));
    if let Some(lang) = selected {
        result.headers_mut().append(
            header::SET_COOKIE,
            format!(
                "preferred_language={}; Path=/; Max-Age=31536000; SameSite=Lax",
                lang.text("en", "ru")
            )
            .parse()
            .expect("fixed language code"),
        );
    }
    Ok(result)
}

pub async fn asset(Path(name): Path<String>) -> Response {
    let (kind, data): (&str, &[u8]) = match name.as_str() {
        "settings.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../web/login/settings.css"),
        ),
        "style.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../../web/login/style.css"),
        ),
        "passkeys.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../web/login/passkeys.js"),
        ),
        "form.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../../web/login/form.js"),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        data,
    )
        .into_response()
}
