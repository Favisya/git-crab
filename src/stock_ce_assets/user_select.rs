//! CSP compatibility for the four lodash templates in CE's users_select/index.js.
//! The pinned CE chunks call new Function during picker initialization. Render the
//! same template literals directly, retaining lodash.escape (848795) on every
//! interpolated field. Originals stay available at their immutable URLs.
use super::Asset;
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

struct Picker {
    source: &'static str,
    output: &'static str,
    source_digest: &'static str,
    output_digest: &'static str,
    start: &'static str,
    end: &'static str,
}

const PICKERS: &[Picker] = &[
    Picker {
        source: "38667.cbc2077e.chunk.js",
        output: "38667.62a9908d.chunk.js",
        source_digest: "6d6faf4e7574ce5c2dfd48a7b291580e7bb4cf17ce965156f294493b0ce061a2",
        output_digest: "62a9908dd3b6a9e1d35681ecfb02cc0442e48b71b1424dfa8f1f9b29e4ae58d3",
        start: "656296(a,b,c)",
        end: "},555925(a,b,c)",
    },
    Picker {
        source: "55651.2f75a628.chunk.js",
        output: "55651.5ddc1b73.chunk.js",
        source_digest: "f6573c0698ec176b7275f4fbb0ba64dbe23dd1acf17b383ef636bebb3150efd8",
        output_digest: "5ddc1b735c11fd06f98a0b956dfbe379292ca30215d7f319b5b850a7ac1c5eee",
        start: "566800(a,b,c)",
        end: "},340081(a,b,c)",
    },
];

pub(super) fn filename(file: &str) -> &str {
    PICKERS
        .iter()
        .find(|p| p.source == file)
        .map_or(file, |p| p.output)
}

pub(super) fn install(assets: &mut Vec<Asset>) -> Result<()> {
    for picker in PICKERS {
        let path = format!("/assets/webpack/{}", picker.source);
        let original = assets
            .iter()
            .find(|a| a.path == path)
            .context("CE user picker missing")?;
        ensure!(
            format!("{:x}", Sha256::digest(&original.body)) == picker.source_digest,
            "Unexpected CE user picker source"
        );
        let source = std::str::from_utf8(&original.body)?;
        let start = source
            .find(picker.start)
            .context("CE user picker module missing")?;
        let end = start
            + source[start..]
                .find(picker.end)
                .context("CE user picker module boundary missing")?;
        let mut module = source[start..end]
            .replace("f=c(401635)", "f=c(848795)")
            .replace("M=(0,f.A)(`", "M=(({header})=>`")
            .replace("h=(0,f.A)(`", "h=(({fieldName,userName,userId})=>`")
            .replace(
                "r=(0,f.A)(`<% if( avatar ) { %>",
                "r=(({avatar,username})=>avatar?`",
            )
            .replace(
                "j=(0,f.A)(`<% if (username) { %>",
                "j=(({avatar,username,name})=>username?`",
            )
            .replace("<% if( avatar ) { %>", "${avatar?`")
            .replace(
                r#"<% } %> <span class="author">"#,
                r#"`:""} <span class="author">"#,
            )
            .replace("<% } else { %>", "`:`")
            .replace("<% } %>", "");
        for key in [
            "header",
            "fieldName",
            "userName",
            "userId",
            "username",
            "avatar",
            "name",
        ] {
            module = module.replace(&format!("<%- {key} %>"), &format!("${{(0,f.A)({key})}}"));
        }
        let mut body = source.to_owned();
        body.replace_range(start..end, &module);
        let digest = format!("{:x}", Sha256::digest(body.as_bytes()));
        ensure!(
            digest == picker.output_digest,
            "Unexpected CE user picker output"
        );
        assets.push(Asset {
            path: format!("/assets/webpack/{}", picker.output),
            mime: original.mime,
            etag: format!("\"{digest}\""),
            body: body.into(),
        });
    }
    Ok(())
}
