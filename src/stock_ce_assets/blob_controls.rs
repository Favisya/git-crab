//! CE's blob_controls.vue uses showWebIdeButton as the permission gate for
//! *both* editors. Keep the Web IDE absent while allowing the stock single-file
//! editor when Git says the user can modify this blob. Keep CE's original URL
//! immutable, and serve the one-condition adaptation under its own digest.
use super::Asset;
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

const SOURCE: &str = "43959.6092a4f4.chunk.js";
const OUTPUT: &str = "43959.4620afab.chunk.js";

pub(super) fn filename(file: &str) -> &str {
    if file == SOURCE { OUTPUT } else { file }
}

pub(super) fn install(assets: &mut Vec<Asset>) -> Result<()> {
    let path = format!("/assets/webpack/{SOURCE}");
    let original = assets
        .iter()
        .find(|asset| asset.path == path)
        .context("CE blob controls missing")?;
    ensure!(
        format!("{:x}", Sha256::digest(&original.body))
            == "6951dd8de80e1270ad8b4fd9bd716ed5780750c8eda2586ca5b5c5a0084a192a",
        "Unexpected CE blob controls source"
    );
    let body = std::str::from_utf8(&original.body)?.replace(
        "fileModifyPermission:{condition:()=>!this.showWebIdeButton,",
        "fileModifyPermission:{condition:()=>!this.showWebIdeButton&&!this.blobInfo.canModifyBlob,",
    );
    let digest = format!("{:x}", Sha256::digest(body.as_bytes()));
    ensure!(
        digest == "4620afabe07af8a37699588b0b4f2ed017abcac5b83ccd79d63c083c7ec66562",
        "Unexpected CE blob controls output"
    );
    assets.push(Asset {
        path: format!("/assets/webpack/{OUTPUT}"),
        mime: original.mime,
        etag: format!("\"{digest}\""),
        body: body.into(),
    });
    Ok(())
}
