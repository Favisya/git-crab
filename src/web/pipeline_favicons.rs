use crate::access::{WebResult, missing};
use axum::{extract::Path, http::header, response::IntoResponse};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::LazyLock};

macro_rules! pinned_icons {
    ($($icon:literal),+ $(,)?) => {
        [$((
            $icon,
            include_bytes!(concat!("../../web/ci_favicons/favicon_", $icon, ".png")).as_slice(),
        )),+]
    };
}

static ASSETS: LazyLock<HashMap<&'static str, (String, &'static [u8])>> = LazyLock::new(|| {
    pinned_icons![
        "status_canceled",
        "status_created",
        "status_failed",
        "status_manual",
        "status_not_found",
        "status_pending",
        "status_preparing",
        "status_running",
        "status_scheduled",
        "status_skipped",
        "status_success",
        "status_warning",
    ]
    .into_iter()
    .map(|(icon, bytes)| {
        (
            icon,
            (
                format!("favicon_{icon}-{:x}.png", Sha256::digest(bytes)),
                bytes,
            ),
        )
    })
    .collect()
});

pub(crate) fn path(icon: &str) -> Option<String> {
    let icon = match icon {
        "status_canceling" => "status_canceled",
        "status_waiting_for_resource" | "status_waiting_for_callback" => "status_pending",
        icon => icon,
    };
    ASSETS
        .get(icon)
        .map(|(filename, _)| format!("/assets/ci_favicons/{filename}"))
}

pub(crate) async fn asset(Path(name): Path<String>) -> WebResult<impl IntoResponse> {
    let (_, bytes) = ASSETS
        .values()
        .find(|(filename, _)| *filename == name)
        .ok_or_else(missing)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public,max-age=31536000,immutable"),
        ],
        *bytes,
    ))
}
