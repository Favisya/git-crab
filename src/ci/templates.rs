use anyhow::{Result, ensure};
use std::{
    io::{Cursor, Read},
    sync::LazyLock,
};
use zip::ZipArchive;

pub(super) const SUFFIX: &str = ".gitlab-ci.yml";
pub(super) const RAW_URL: &str =
    "https://gitlab.com/gitlab-org/gitlab/-/raw/master/lib/gitlab/ci/templates/";

// GitLab FOSS 19.6.2. The archive includes the upstream license and is generated
// from Git objects by scripts/generate-ce-ci-templates.sh.
static BUNDLE: LazyLock<ZipArchive<Cursor<&'static [u8]>>> = LazyLock::new(|| {
    ZipArchive::new(Cursor::new(
        include_bytes!("ce-ci-templates.zip").as_slice(),
    ))
    .expect("valid embedded CI template archive")
});

pub(super) fn read(name: &str, limit: usize) -> Result<Option<Vec<u8>>> {
    let Some(key) = name.strip_suffix(SUFFIX) else {
        return Ok(None);
    };
    if key.contains(".latest.") || key.contains("Verify/Browser-Performance") {
        return Ok(None);
    }
    // GlobalTemplateFinder checks the default directory, then each category.
    let categories = ["", "Pages/", "Verify/", "autodeploy/"];
    let mut index = categories.iter().find_map(|category| {
        let path = format!("{category}{name}");
        BUNDLE.index_for_name_raw(path.as_bytes())
    });
    if index.is_none() && name == "SAST.gitlab-ci.yml" {
        index = BUNDLE.index_for_name_raw(b"Security/SAST.gitlab-ci.yml");
    }
    let Some(index) = index else {
        return Ok(None);
    };
    let mut archive = BUNDLE.clone();
    let file = archive.by_index(index)?;
    ensure!(
        file.size() <= limit as u64,
        "CI template {name} exceeds 256 KiB"
    );
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "CI template {name} exceeds 256 KiB");
    Ok(Some(bytes))
}
