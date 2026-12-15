//! Same-origin gateway for the complete GitLab CE web application.
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    serve::ListenerExt,
};
use clap::Parser;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo},
};
use percent_encoding::percent_decode_str;
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tower::ServiceExt;
use tower_http::services::ServeDir;
use url::{Position, Url};

mod pipeline_inputs;

#[derive(Parser)]
#[command(
    version,
    about = "Serve the complete GitLab CE web application through a Rust gateway"
)]
struct Options {
    #[arg(long, env = "FORGE_CE_WEB_LISTEN", default_value = "127.0.0.1:3443")]
    listen: SocketAddr,
    /// Private GitLab Workhorse or nginx HTTP origin.
    #[arg(long, env = "FORGE_CE_WEB_UPSTREAM")]
    upstream: Url,
    /// GitLab's configured external_url as seen by the browser.
    #[arg(long, env = "FORGE_CE_WEB_PUBLIC_URL")]
    public_url: Url,
    /// Read-only public/assets directory from the same GitLab CE package.
    #[arg(long, env = "FORGE_CE_WEB_ASSETS")]
    assets: Option<PathBuf>,
    /// Exact peer addresses of proxies that replace X-Forwarded-For with one client IP.
    #[arg(long, env = "FORGE_CE_WEB_TRUSTED_PROXY", value_delimiter = ',')]
    trusted_proxy: Vec<IpAddr>,
    /// Private JSON binding for a read-only Run pipeline preview pilot.
    #[arg(long, env = "FORGE_CE_WEB_PIPELINE_INPUTS_BINDING")]
    pipeline_inputs_binding: Option<PathBuf>,
}

#[derive(Clone)]
struct Gateway {
    client: Client<HttpConnector, Body>,
    upstream: axum::http::uri::Authority,
    public: Url,
    host: HeaderValue,
    scheme: HeaderValue,
    port: HeaderValue,
    assets: Option<ServeDir>,
    trusted_proxy: Arc<[IpAddr]>,
    pipeline_inputs: Option<Arc<pipeline_inputs::Binding>>,
}

fn authority(url: &Url) -> &str {
    &url[Position::BeforeHost..Position::AfterPort]
}

fn validate_origin(url: &Url) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected an HTTP(S) origin without a path, credentials, query or fragment"
    );
    Ok(())
}

impl Gateway {
    fn new(
        upstream: Url,
        public: Url,
        assets: Option<PathBuf>,
        trusted_proxy: Vec<IpAddr>,
    ) -> Result<Self> {
        validate_origin(&upstream)?;
        validate_origin(&public)?;
        ensure!(
            upstream.scheme() == "http",
            "the private upstream must use HTTP"
        );
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new()).build(connector);
        let assets = assets
            .map(|root| -> Result<ServeDir> {
                ensure!(root.is_dir(), "the GitLab CE assets directory is missing");
                Ok(ServeDir::new(root)
                    .append_index_html_on_directories(false)
                    .precompressed_gzip()
                    .precompressed_br())
            })
            .transpose()?;
        Ok(Self {
            client,
            upstream: authority(&upstream).parse()?,
            scheme: HeaderValue::from_str(public.scheme())?,
            port: HeaderValue::from(
                public
                    .port_or_known_default()
                    .context("missing public port")?,
            ),
            host: HeaderValue::from_str(authority(&public))?,
            public,
            assets,
            trusted_proxy: trusted_proxy.iter().map(IpAddr::to_canonical).collect(),
            pipeline_inputs: None,
        })
    }

    fn client_ip(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = peer.to_canonical();
        if !self.trusted_proxy.contains(&peer) {
            return peer;
        }
        let mut forwarded = headers.get_all("x-forwarded-for").iter();
        let address = forwarded.next().and_then(|entry| entry.to_str().ok());
        match (address, forwarded.next().is_none()) {
            (Some(address), true) => address
                .trim()
                .parse::<IpAddr>()
                .map_or(peer, |ip| ip.to_canonical()),
            _ => peer,
        }
    }

    fn accepts(&self, request: &Request) -> bool {
        if request.method() == Method::CONNECT
            || request
                .uri()
                .scheme_str()
                .is_some_and(|scheme| scheme != self.public.scheme())
        {
            return false;
        }
        let authority = request.uri().authority().cloned().or_else(|| {
            request
                .headers()
                .get(header::HOST)?
                .to_str()
                .ok()?
                .parse()
                .ok()
        });
        authority.is_some_and(|authority| {
            let present = authority.host();
            self.public
                .host_str()
                .is_some_and(|host| present.eq_ignore_ascii_case(host))
                && authority
                    .port_u16()
                    .or_else(|| default_port(self.public.scheme()))
                    == self.public.port_or_known_default()
        })
    }

    async fn asset(&self, method: &Method, uri: &Uri, headers: &HeaderMap) -> Option<Response> {
        let service = self.assets.clone()?;
        let path = uri.path().strip_prefix("/assets/")?;
        if !matches!(*method, Method::GET | Method::HEAD)
            || path.is_empty()
            || percent_decode_str(path)
                .decode_utf8()
                .ok()?
                .split('/')
                .any(|part| part.starts_with('.'))
        {
            return None;
        }
        let uri: Uri = format!("/{path}").parse().ok()?;
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .ok()?;
        for name in [
            header::ACCEPT_ENCODING,
            header::IF_MODIFIED_SINCE,
            header::IF_UNMODIFIED_SINCE,
            header::RANGE,
        ] {
            if let Some(value) = headers.get(&name) {
                request.headers_mut().insert(name, value.clone());
            }
        }
        let response = service.oneshot(request).await.ok()?;
        if response.status() == StatusCode::NOT_FOUND {
            return None;
        }
        let mut response = response.map(Body::new);
        let cache_control = if fingerprinted(path) {
            "public, max-age=31536000, immutable"
        } else {
            "public, no-cache"
        };
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        response
            .headers_mut()
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        response
            .headers_mut()
            .insert("x-forge-web", HeaderValue::from_static("gitlab-ce-assets"));
        Some(response)
    }
}

fn fingerprinted(path: &str) -> bool {
    path.rsplit('/').next().is_some_and(|name| {
        let mut parts = name.rsplit(['.', '-']);
        parts.next(); // The file extension cannot be a fingerprint.
        parts.any(|part| part.len() >= 8 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
    })
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

fn connection_options(headers: &HeaderMap) -> Vec<HeaderName> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect()
}

fn websocket(headers: &HeaderMap) -> bool {
    connection_options(headers).contains(&header::UPGRADE)
        && headers
            .get(header::UPGRADE)
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

fn clean_hop_headers(headers: &mut HeaderMap, upgrade: bool) {
    for name in connection_options(headers) {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ] {
        headers.remove(name);
    }
    if upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
}

async fn forward(
    State(gateway): State<Gateway>,
    ConnectInfo(client): ConnectInfo<SocketAddr>,
    mut request: Request,
) -> Response {
    if !gateway.accepts(&request) {
        return (
            StatusCode::MISDIRECTED_REQUEST,
            "Use GitLab's configured web origin",
        )
            .into_response();
    }
    if let Some(asset) = gateway
        .asset(request.method(), request.uri(), request.headers())
        .await
    {
        return asset;
    }
    let Some(path) = request
        .uri()
        .path_and_query()
        .filter(|path| path.path().starts_with('/'))
        .cloned()
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let uri = Uri::builder()
        .scheme("http")
        .authority(gateway.upstream.clone())
        .path_and_query(path)
        .build();
    let Ok(uri) = uri else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let upgrade = websocket(request.headers()).then(|| hyper::upgrade::on(&mut request));
    *request.uri_mut() = uri;
    let headers = request.headers_mut();
    clean_hop_headers(headers, upgrade.is_some());
    let client = gateway.client_ip(client.ip(), headers);
    for name in [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-port",
        "x-forwarded-proto",
        "x-forwarded-prefix",
        "x-forwarded-ssl",
        "x-real-ip",
    ] {
        headers.remove(name);
    }
    headers.insert(header::HOST, gateway.host.clone());
    headers.insert("x-forwarded-host", gateway.host.clone());
    headers.insert("x-forwarded-proto", gateway.scheme.clone());
    headers.insert("x-forwarded-port", gateway.port.clone());
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_str(&client.to_string())
            .expect("IP addresses are valid HTTP header values"),
    );
    let request = if let Some(binding) = &gateway.pipeline_inputs {
        match binding.route(&gateway, request).await {
            pipeline_inputs::Route::Forward(request) => request,
            pipeline_inputs::Route::Respond(response) => return response,
        }
    } else {
        request
    };
    let Ok(mut response) = gateway.client.request(request).await else {
        return (StatusCode::BAD_GATEWAY, "GitLab CE upstream is unavailable").into_response();
    };
    let switching = response.status() == StatusCode::SWITCHING_PROTOCOLS;
    if switching {
        let Some(client_socket) = upgrade.filter(|_| websocket(response.headers())) else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let upstream_socket = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            if let Ok((client, upstream)) = tokio::try_join!(client_socket, upstream_socket) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(client),
                    &mut TokioIo::new(upstream),
                )
                .await;
            }
        });
    }
    clean_hop_headers(response.headers_mut(), switching);
    response
        .headers_mut()
        .insert("x-forge-web", HeaderValue::from_static("gitlab-ce"));
    response.map(Body::new)
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    if options.pipeline_inputs_binding.is_some() {
        ensure!(
            options.listen.ip().is_loopback() && pipeline_inputs::is_loopback(&options.upstream),
            "the pipeline input binding requires a loopback gateway listener and CE upstream"
        );
    }
    let mut gateway = Gateway::new(
        options.upstream,
        options.public_url,
        options.assets,
        options.trusted_proxy,
    )?;
    gateway.pipeline_inputs = options
        .pipeline_inputs_binding
        .as_deref()
        .map(pipeline_inputs::Binding::load)
        .transpose()?
        .map(Arc::new);
    let listener = tokio::net::TcpListener::bind(options.listen).await?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    println!(
        "GitLab CE web gateway listening on {}",
        listener.local_addr()?
    );
    let router = Router::new().fallback(forward).with_state(gateway);
    axum::serve(
        listener.tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        }),
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            _ = terminate.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
    })
    .await?;
    Ok(())
}
