//! Operator branding for GitCrab templates and the CE sidebar adapter.
use super::escape;
use anyhow::{Context as _, Result, ensure};
use axum::{
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{env, fs::File, io::Read as _, os::unix::fs::OpenOptionsExt as _, sync::OnceLock};

static BRAND: OnceLock<Brand> = OnceLock::new();
const DEFAULT_LOGO: &str = "/assets/shell/gitcrab.svg";
const CUSTOM_LOGO: &str = "/assets/brand/logo.png";
const DEFAULT_ICON: &str = r#"<link rel="icon" id="favicon" href="/assets/shell/gitcrab.svg">"#;
const CUSTOM_ICON: &str = r#"<link rel="icon" id="favicon" href="/assets/brand/favicon.png">"#;

#[derive(Default)]
pub(crate) struct Brand {
    name: Option<String>,
    label: Option<String>,
    logo: Option<Vec<u8>>,
    favicon: Option<Vec<u8>>,
}

pub(crate) fn current() -> &'static Brand {
    BRAND.get_or_init(Brand::default)
}

pub(crate) fn init() -> Result<()> {
    let name = text("FORGE_BRAND_NAME")?;
    let brand = Brand {
        label: text("FORGE_BRAND_LABEL")?.or_else(|| name.clone()),
        name,
        logo: image("FORGE_BRAND_LOGO")?,
        favicon: image("FORGE_BRAND_FAVICON")?,
    };
    ensure!(BRAND.set(brand).is_ok(), "Branding already initialized");
    Ok(())
}

fn text(key: &str) -> Result<Option<String>> {
    let Some(value) = env::var_os(key).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .with_context(|| format!("{key} must be UTF-8"))?;
    Ok(Some(
        html_text(value).with_context(|| format!("Invalid {key}"))?,
    ))
}

fn html_text(value: &str) -> Result<String> {
    ensure!(
        !value.trim().is_empty()
            && !value.contains(char::is_control)
            && value.chars().count() <= 128,
        "Expected 1 to 128 printable characters"
    );
    Ok(escape(value.trim()))
}

fn image(key: &str) -> Result<Option<Vec<u8>>> {
    env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(|path| read_png(path.as_ref()).with_context(|| format!("Load {key} from {path:?}")))
        .transpose()
}

fn read_png(path: &std::path::Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 1024 * 1024;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
        "Expected a PNG up to 1 MiB"
    );
    Ok(bytes)
}

impl Brand {
    pub(crate) fn logo_url(&self) -> &'static str {
        if self.logo.is_some() {
            CUSTOM_LOGO
        } else {
            DEFAULT_LOGO
        }
    }

    pub(crate) fn login(&self, mut html: String) -> String {
        if self.logo.is_some() {
            html = html.replacen(DEFAULT_LOGO, CUSTOM_LOGO, 1);
        }
        if let Some(label) = &self.label {
            html = html.replacen(r#"alt="GitCrab""#, &format!(r#"alt="{label}""#), 1);
        }
        if let Some(name) = &self.name {
            html = html.replacen(">GitCrab</h1>", &format!(">{name}</h1>"), 1);
        }
        self.page(html, false)
    }

    pub(crate) fn shell(&self, mut html: String) -> String {
        if self.logo.is_some() {
            html = html.replacen(DEFAULT_LOGO, CUSTOM_LOGO, 1).replacen(
                "brand-header-default-logo",
                "brand-header-custom-logo",
                1,
            );
        }
        if let Some(label) = &self.label {
            html = html.replacen(
                r#"aria-label="Homepage""#,
                &format!(r#"aria-label="{label}""#),
                1,
            );
        }
        self.page(html, true)
    }

    pub(crate) fn page(&self, mut html: String, navigation: bool) -> String {
        let icon = if self.favicon.is_some() {
            CUSTOM_ICON
        } else {
            DEFAULT_ICON
        };
        let head_end = html.find("</head>").expect("page head");
        if let Some(start) = html[..head_end].find(r#"<link rel="icon""#) {
            let end = start + html[start..].find('>').expect("icon tag") + 1;
            html.replace_range(start..end, icon);
        } else {
            html.insert_str(head_end, icon);
        }
        let name = self.name.as_deref().unwrap_or("GitCrab");
        if self.name.is_some() {
            html = html.replacen(" · GitCrab</title>", &format!(" · {name}</title>"), 1);
        }
        html.insert_str(
            html.find("<html").expect("page root") + 5,
            &format!(r#" data-brand-name="{name}""#),
        );
        if navigation {
            let label = self.label.as_deref().unwrap_or_default();
            html.insert_str(
                html.find("</head>").expect("page head"),
                &format!(
                    r#"<script defer src="/assets/shell/brand.js" data-label="{label}"></script>"#
                ),
            );
        }
        html
    }
}

pub(crate) async fn asset(Path(name): Path<String>) -> Response {
    let body = match name.as_str() {
        "logo.png" => current().logo.as_deref(),
        "favicon.png" => current().favicon.as_deref(),
        _ => None,
    };
    let Some(body) = body else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brands_only_the_chrome_and_respects_operator_overrides() -> Result<()> {
        let login = include_str!("../../web/login.html");
        let shell = include_str!("../../web/index.html");
        let profile = include_str!("../../web/settings/profile_stock.html");
        let default = Brand::default();
        let sign_in = default.login(login.into());
        assert!(sign_in.contains(">GitCrab</h1>"));
        assert!(sign_in.contains(r#"alt="GitCrab""#));
        assert!(sign_in.contains(default.logo_url()));
        let home = default.shell(shell.into());
        assert!(home.contains(default.logo_url()));
        assert!(home.contains(r#"aria-label="Homepage""#));
        assert!(home.contains(r#"data-label="""#));
        for page in [
            sign_in,
            default.shell(shell.into()),
            default.page(profile.into(), true),
        ] {
            assert!(page.contains(r#"data-brand-name="GitCrab""#));
            assert!(page.contains(" · GitCrab</title>"));
            assert!(!page.contains(" · GitCrab · GitCrab"));
            assert!(page.contains(DEFAULT_ICON));
            assert_eq!(page.matches(r#"<link rel="icon""#).count(), 1);
        }

        let brand = Brand {
            name: Some(html_text("A & B")?),
            label: Some(html_text(r#"Home"><script>"#)?),
            logo: Some(vec![]),
            favicon: Some(vec![]),
        };
        let login = brand.login(login.into());
        assert!(
            login.contains(r#"src="/assets/brand/logo.png" alt="Home&quot;&gt;&lt;script&gt;""#)
        );
        assert!(login.contains(">A &amp; B</h1>"));
        assert!(login.contains("https://github.com/git-rust/git-crab"));
        let shell = brand.shell(shell.into());
        assert!(shell.contains(r#"aria-label="Home&quot;&gt;&lt;script&gt;""#));
        assert!(shell.contains(r#"src="/assets/brand/logo.png""#));
        let profile = brand.page(profile.replace("{content}", "GitLab and Forge"), true);
        assert!(profile.contains("GitLab and Forge"));
        assert!(profile.contains(r#"data-label="Home&quot;&gt;&lt;script&gt;""#));
        for page in [login, shell, profile] {
            assert!(page.contains(r#"data-brand-name="A &amp; B""#));
            assert!(page.contains(" · A &amp; B</title>"));
            assert!(page.contains(CUSTOM_ICON));
            assert_eq!(page.matches(r#"<link rel="icon""#).count(), 1);
            assert!(!page.contains(r#"Home"><script>"#));
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_text_and_images() -> Result<()> {
        assert!(html_text(" ").is_err());
        assert!(html_text("line\nbreak").is_err());
        assert!(html_text(&"x".repeat(129)).is_err());
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("logo.png");
        std::fs::write(&path, b"<svg></svg>")?;
        assert!(read_png(&path).is_err());
        let png = include_bytes!("../../web/ci_favicons/favicon_status_success.png");
        std::fs::write(&path, png)?;
        assert_eq!(read_png(&path)?, png.as_slice());
        File::options()
            .write(true)
            .open(&path)?
            .set_len(1024 * 1024 + 1)?;
        assert!(read_png(&path).is_err());
        Ok(())
    }
}
