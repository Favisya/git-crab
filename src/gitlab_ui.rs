use axum::{
    body::Bytes,
    extract::Path,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

struct Representation {
    bytes: &'static [u8],
    etag: &'static str,
}

struct Asset {
    name: &'static str,
    mime: &'static str,
    identity: Representation,
    gzip: Option<Representation>,
}

const ASSETS: &[Asset] = include!(concat!(env!("OUT_DIR"), "/gitlab_ui_assets.rs"));

pub(crate) async fn asset(Path(name): Path<String>, headers: HeaderMap) -> Response {
    let Ok(index) = ASSETS.binary_search_by_key(&name.as_str(), |asset| asset.name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let asset = &ASSETS[index];
    let gzip = asset.gzip.as_ref().filter(|_| accepts_gzip(&headers));
    let representation = gzip.unwrap_or(&asset.identity);
    response(
        Bytes::from_static(representation.bytes),
        asset.mime,
        HeaderValue::from_static(representation.etag),
        "public, no-cache",
        gzip.is_some(),
        &headers,
    )
}

pub(crate) fn response(
    body: Bytes,
    mime: &'static str,
    etag: HeaderValue,
    cache_control: &'static str,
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
        HeaderValue::from_static(cache_control),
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
