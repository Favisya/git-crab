use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{env, fmt::Write as _, fs, io::Write as _, path::PathBuf};

fn etag(bytes: &[u8]) -> String {
    format!("\"{:x}\"", Sha256::digest(bytes))
}

fn main() {
    const ASSETS: &str = "web/gitlab-ui";
    println!("cargo:rerun-if-changed={ASSETS}");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));

    let mut entries = fs::read_dir(ASSETS)
        .expect("read built GitLab UI assets")
        .collect::<Result<Vec<_>, _>>()
        .expect("enumerate built GitLab UI assets");
    entries.sort_by_key(|entry| entry.file_name());

    let mut table = String::from("&[\n");
    for entry in entries {
        if !entry
            .file_type()
            .expect("inspect GitLab UI asset")
            .is_file()
        {
            continue;
        }
        let name = entry.file_name().into_string().expect("UTF-8 asset name");
        let mime = match name.rsplit_once('.').map(|(_, suffix)| suffix) {
            Some("css") => "text/css; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("txt") => "text/plain; charset=utf-8",
            _ => continue,
        };
        let bytes = fs::read(entry.path()).expect("read GitLab UI asset");
        let relative_path = format!("/{ASSETS}/{name}");
        let mut compressor = GzEncoder::new(Vec::new(), Compression::best());
        compressor
            .write_all(&bytes)
            .expect("compress GitLab UI asset");
        let compressed = compressor.finish().expect("finish GitLab UI compression");
        let gzip = if compressed.len() < bytes.len() {
            let filename = format!("{name}.gz");
            fs::write(output.join(&filename), &compressed)
                .expect("write compressed GitLab UI asset");
            format!(
                "Some(Representation {{ bytes: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/\", {filename:?})), etag: {:?} }})",
                etag(&compressed),
            )
        } else {
            "None".to_owned()
        };
        writeln!(
            table,
            "    Asset {{ name: {name:?}, mime: {mime:?}, identity: Representation {{ bytes: include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {relative_path:?})), etag: {:?} }}, gzip: {gzip} }},",
            etag(&bytes),
        )
        .expect("write asset table");
    }
    table.push_str("]\n");
    fs::write(output.join("gitlab_ui_assets.rs"), table).expect("write GitLab UI asset table");
}
