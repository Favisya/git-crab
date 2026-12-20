use axum::{
    body::Bytes,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

use flate2::{Compression, write::GzEncoder};
use std::io::Write as _;
use std::sync::OnceLock;

// Compress each requested text asset once. Browsers and proxies must cache
// identity and gzip representations independently.
#[derive(Default)]
pub(super) struct Cache(OnceLock<Option<Bytes>>);

impl Cache {
    pub(super) fn serve(
        &self,
        headers: &HeaderMap,
        body: Bytes,
        mime: &'static str,
        etag: HeaderValue,
    ) -> Response {
        if body.len() > 1024
            && (mime.starts_with("text/") || mime == "image/svg+xml")
            && accepts_gzip(headers)
            && let Some(encoded) = self.0.get_or_init(|| {
                let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
                gzip.write_all(&body).ok()?;
                let compressed = gzip.finish().ok()?;
                (compressed.len() < body.len()).then(|| Bytes::from(compressed))
            })
        {
            let tag = etag.to_str().expect("SHA-256 ETag").trim_matches('"');
            let gzip_tag = HeaderValue::from_str(&format!("\"{tag}-gzip\"")).expect("gzip ETag");
            return response(encoded.clone(), mime, gzip_tag, true, headers);
        }
        response(body, mime, etag, false, headers)
    }
}

fn response(
    body: Bytes,
    mime: &'static str,
    etag: HeaderValue,
    gzip: bool,
    headers: &HeaderMap,
) -> Response {
    let unchanged = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(',').map(str::trim))
        .any(|tag| {
            tag == "*" || tag.strip_prefix("W/").unwrap_or(tag).as_bytes() == etag.as_bytes()
        });
    let mut response = if unchanged {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, mime)], body).into_response()
    };
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response_headers.insert(header::ETAG, etag);
    response_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(super::CACHE_CONTROL),
    );
    response_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if gzip {
        response_headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let mut wildcard = None;
    let mut gzip = None;
    for preference in headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(',').map(str::trim))
    {
        let (encoding, parameters) = preference.split_once(';').unwrap_or((preference, ""));
        let quality = parameters
            .split(';')
            .filter_map(|value| value.split_once('='))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"))
            .map_or(1.0, |(_, quality)| {
                quality.trim().parse::<f32>().unwrap_or(0.0)
            });
        let accepted = quality > 0.0 && quality <= 1.0;
        if encoding.trim().eq_ignore_ascii_case("gzip") {
            gzip = Some(accepted);
        } else if encoding.trim() == "*" {
            wildcard = Some(accepted);
        }
    }
    gzip.or(wildcard).unwrap_or(false)
}
