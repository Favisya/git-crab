mod branch;
mod commit;
mod history;
mod quarantine;
mod tag;
mod wire;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use http_body_util::{BodyExt, Full, Limited, combinators::UnsyncBoxBody};
use hyper::{
    HeaderMap, Request, Response, Uri,
    body::{Bytes, Incoming},
    header::HeaderValue,
    server::conn::http2,
    service::service_fn,
};
use hyper_util::{
    client::legacy::{Client, connect::Connect},
    rt::{TokioExecutor, TokioIo},
};
use prost::Message;
use ring::hmac;
use std::{
    convert::Infallible,
    error::Error,
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::{TcpListener, UnixListener, UnixStream},
    sync::Semaphore,
};

const FIND_COMMIT: &str = "/gitaly.CommitService/FindCommit";
const FIND_COMMITS: &str = "/gitaly.CommitService/FindCommits";
const LIST_COMMITS: &str = "/gitaly.CommitService/ListCommits";
const COMMIT_STATS: &str = "/gitaly.CommitService/CommitStats";
type BodyError = Box<dyn Error + Send + Sync>;
type Body = UnsyncBoxBody<Bytes, BodyError>;

#[derive(Parser)]
#[command(about = "Private Gitaly proxy with native repository operations")]
struct Options {
    /// Existing mode 0700 directory in which to bind gitaly.socket.
    #[arg(
        long,
        required_unless_present = "local_port",
        conflicts_with = "local_port"
    )]
    socket_dir: Option<PathBuf>,
    /// Listen on 127.0.0.1 at this port, requiring signed Gitaly requests.
    #[arg(long, requires = "token_file")]
    local_port: Option<u16>,
    /// Original Gitaly socket for requests outside the native route.
    #[arg(long)]
    upstream_socket: PathBuf,
    /// Gitaly storage identifier for the native route.
    #[arg(long)]
    storage: String,
    /// Gitaly relative path for the single repository enabled for native reads.
    #[arg(long)]
    relative_path: String,
    /// Local bare repository corresponding exactly to the configured storage and relative path.
    #[arg(long)]
    repository: PathBuf,
    /// Git executable used to read commit objects.
    #[arg(long, default_value = "git")]
    git: PathBuf,
    /// File containing the original Gitaly shared token for HMAC verification.
    #[arg(
        long,
        required_unless_present = "trusted_unix",
        conflicts_with = "trusted_unix"
    )]
    token_file: Option<PathBuf>,
    /// Use only with a private same-user socket when original Gitaly has no token configured.
    #[arg(long)]
    trusted_unix: bool,
    /// Enable supported ref writes for this one project on standalone Gitaly.
    #[arg(long, requires_all = ["token_file", "native_branch_storage_root"], value_parser = clap::value_parser!(u64).range(1..))]
    native_branch_project_id: Option<u64>,
    /// Filesystem root of the explicitly selected standalone Gitaly storage.
    #[arg(long, requires = "native_branch_project_id")]
    native_branch_storage_root: Option<PathBuf>,
    /// Enable native merges and squash on a standalone upstream with no signing key or committer override.
    #[arg(long, requires = "native_branch_project_id")]
    native_unsigned_merge: bool,
    /// Report completed native RPC names without request details.
    #[arg(long)]
    report_native: bool,
}

struct Route {
    storage: String,
    relative_path: String,
    repository: PathBuf,
    git: PathBuf,
    key: Option<hmac::Key>,
    native_branch_project_id: Option<u64>,
    native_unsigned_merge: bool,
    report_native: bool,
    processes: Semaphore,
}

impl Route {
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(key) = &self.key else {
            return true;
        };
        let Some((checksum, issued)) = headers
            .get(hyper::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer v2."))
            .and_then(|value| value.split_once('.'))
        else {
            return false;
        };
        let Ok(timestamp) = issued.parse::<u64>() else {
            return false;
        };
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        if now.as_secs().abs_diff(timestamp) > 10
            || checksum.len() != 64
            || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return false;
        }
        let mut digest = [0; 32];
        for (index, byte) in digest.iter_mut().enumerate() {
            let Ok(value) = u8::from_str_radix(&checksum[index * 2..index * 2 + 2], 16) else {
                return false;
            };
            *byte = value;
        }
        hmac::verify(key, issued.as_bytes(), &digest).is_ok()
    }

    fn matches_repo(&self, repository: Option<&wire::Repository>) -> bool {
        repository.is_some_and(|repository| {
            repository.storage_name == self.storage
                && repository.relative_path == self.relative_path
                && repository.object_directory.is_empty()
                && repository.alternate_object_directories.is_empty()
        })
    }

    async fn find_commit(&self, input: &[u8]) -> Option<Bytes> {
        let request = wire::FindCommitRequest::decode(input).ok()?;
        if request.trailers || !self.matches_repo(request.repository.as_ref()) {
            return None;
        }
        let revision = commit::supported_revision(&request.revision)?;
        let _permit = self.processes.try_acquire().ok()?;
        let commit = commit::read(&self.git, &self.repository, revision)
            .await
            .ok()?;
        frame(wire::FindCommitResponse { commit })
    }

    async fn find_commits(&self, input: &[u8]) -> Option<Bytes> {
        let request = wire::FindCommitsRequest::decode(input).ok()?;
        if !self.matches_repo(request.repository.as_ref()) {
            return None;
        }
        let (arguments, selection) = history::find_arguments(request)?;
        let _permit = self.processes.try_acquire().ok()?;
        let commits = commit::history(&self.git, &self.repository, arguments, selection)
            .await
            .ok()?;
        if commits.is_empty() {
            return Some(Bytes::new());
        }
        frame(wire::FindCommitsResponse { commits })
    }

    async fn list_commits(&self, input: &[u8]) -> Option<Bytes> {
        let request = wire::ListCommitsRequest::decode(input).ok()?;
        if !self.matches_repo(request.repository.as_ref()) {
            return None;
        }
        let (arguments, selection, limit) = history::list_arguments(request)?;
        let _permit = self.processes.try_acquire().ok()?;
        let mut commits = commit::history(&self.git, &self.repository, arguments, selection)
            .await
            .ok()?;
        if commits.is_empty() {
            return Some(Bytes::new());
        }
        let pagination_cursor = if commits.len() > limit {
            commits.truncate(limit);
            Some(wire::PaginationCursor {
                next_cursor: history::encode_cursor(&commits.last()?.id),
            })
        } else {
            None
        };
        frame(wire::ListCommitsResponse {
            commits,
            pagination_cursor,
        })
    }

    async fn commit_stats(&self, input: &[u8]) -> Option<Bytes> {
        let request = wire::CommitStatsRequest::decode(input).ok()?;
        if !self.matches_repo(request.repository.as_ref()) {
            return None;
        }
        let revision = commit::supported_revision(&request.revision)?;
        let _permit = self.processes.try_acquire().ok()?;
        let stats = commit::stats(&self.git, &self.repository, revision)
            .await
            .ok()?;
        frame(stats)
    }
}

fn payload(bytes: &[u8]) -> Option<&[u8]> {
    let header = bytes.get(..5)?;
    let size = u32::from_be_bytes(header[1..].try_into().ok()?) as usize;
    (header[0] == 0 && size == bytes.len() - 5).then(|| &bytes[5..])
}

fn frame(message: impl Message) -> Option<Bytes> {
    let length = message.encoded_len();
    if length > 2 * 1024 * 1024 {
        return None;
    }
    let mut framed = Vec::with_capacity(length + 5);
    framed.push(0);
    framed.extend((length as u32).to_be_bytes());
    message.encode(&mut framed).ok()?;
    Some(framed.into())
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes)
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}

fn grpc_response(bytes: Bytes, status: &'static str, native: bool) -> Response<Body> {
    let mut trailers = HeaderMap::new();
    trailers.insert("grpc-status", HeaderValue::from_static(status));
    let mut response = if bytes.is_empty() {
        let mut response = Response::new(full(bytes));
        response.headers_mut().extend(trailers);
        response
    } else {
        Response::new(
            full(bytes)
                .with_trailers(async { Some(Ok(trailers)) })
                .boxed_unsync(),
        )
    };
    let headers = response.headers_mut();
    headers.insert(
        hyper::header::CONTENT_TYPE,
        HeaderValue::from_static("application/grpc"),
    );
    if native {
        headers.insert("x-forge-gitaly", HeaderValue::from_static("rust"));
    }
    response
}

async fn proxy<C>(
    request: Request<Incoming>,
    route: &Arc<Route>,
    upstream: &Client<C, Body>,
) -> Response<Body>
where
    C: Connect + Clone + Send + Sync + 'static,
{
    let (mut parts, body) = request.into_parts();
    if !route.authorized(&parts.headers) {
        return grpc_response(Bytes::new(), "16", false);
    }
    let method = parts.uri.path();
    let ref_write = matches!(
        method,
        branch::CREATE
            | branch::FAST_FORWARD
            | branch::DELETE
            | branch::CREATE_TAG
            | branch::DELETE_TAG
    ) && route.native_branch_project_id.is_some();
    let squash = method == branch::squash::RPC && route.native_unsigned_merge;
    let body = if method == branch::merge::RPC
        && route.native_unsigned_merge
        && parts.uri.query().is_none()
        && parts.method == hyper::Method::POST
    {
        match branch::merge::serve(route, upstream, &parts.headers, body).await {
            Ok(native) => return native,
            Err(forward) => forward,
        }
    } else if (ref_write
        || squash
        || matches!(
            method,
            FIND_COMMIT | FIND_COMMITS | LIST_COMMITS | COMMIT_STATS
        ))
        && parts.uri.query().is_none()
        && parts.method == hyper::Method::POST
    {
        let Ok(data) = Limited::new(body, 65536).collect().await else {
            return grpc_response(Bytes::new(), "8", false);
        };
        let trailers = data.trailers().cloned();
        let bytes = data.to_bytes();
        if trailers.is_none()
            && let Some(input) = payload(&bytes)
        {
            if ref_write {
                if let Some(response) =
                    branch::write(route, upstream, &parts.headers, method, input).await
                {
                    return response;
                }
            } else if squash {
                if let Some(response) = branch::squash::run(route, &parts.headers, input).await {
                    if route.report_native {
                        eprintln!("Resolved UserSquash in Rust");
                    }
                    return response;
                }
            } else {
                let response = match method {
                    FIND_COMMIT => route.find_commit(input).await,
                    FIND_COMMITS => route.find_commits(input).await,
                    LIST_COMMITS => route.list_commits(input).await,
                    COMMIT_STATS => route.commit_stats(input).await,
                    _ => unreachable!("known native RPC"),
                };
                if let Some(response) = response {
                    if route.report_native {
                        let name = method.rsplit('/').next().expect("RPC method name");
                        eprintln!("Resolved {name} in Rust");
                    }
                    return grpc_response(response, "0", true);
                }
            }
        }
        full(bytes)
            .with_trailers(async { trailers.map(Ok) })
            .boxed_unsync()
    } else {
        body.map_err(Into::into).boxed_unsync()
    };
    parts.uri = Uri::builder()
        .scheme("http")
        .authority("gitaly.local")
        .path_and_query(
            parts
                .uri
                .path_and_query()
                .map_or("/", |value| value.as_str()),
        )
        .build()
        .expect("path and query were parsed by Hyper");
    match upstream.request(Request::from_parts(parts, body)).await {
        Ok(response) => response.map(|body| body.map_err(Into::into).boxed_unsync()),
        Err(_) => grpc_response(Bytes::new(), "14", false),
    }
}

fn serve<I, C>(connection: I, route: Arc<Route>, upstream: Client<C, Body>)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    C: Connect + Clone + Send + Sync + 'static,
{
    tokio::spawn(async move {
        let service = service_fn(move |request| {
            let route = route.clone();
            let upstream = upstream.clone();
            async move { Ok::<_, Infallible>(proxy(request, &route, &upstream).await) }
        });
        let _ = http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(connection), service)
            .await;
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    ensure!(
        fs::metadata(&options.upstream_socket)?
            .file_type()
            .is_socket(),
        "original Gitaly socket is missing"
    );
    let repo = options.repository.canonicalize()?;
    ensure!(
        repo.join("HEAD").is_file() && repo.join("objects").is_dir(),
        "expected a bare Git repository"
    );
    if let Some(root) = &options.native_branch_storage_root {
        use std::path::{Component, Path};

        let root = root
            .canonicalize()
            .context("open standalone Gitaly storage")?;
        let relative = Path::new(&options.relative_path);
        ensure!(
            relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
                && repo.starts_with(&root)
                && root.join(relative).canonicalize()? == repo,
            "native branch repository must match its path in standalone Gitaly storage"
        );
        let format = commit::git_command(&options.git, &repo)
            .args(["rev-parse", "--show-ref-format"])
            .output()
            .await
            .context("read Git reference format")?;
        ensure!(
            format.status.success() && format.stdout == b"files\n",
            "native branch creation requires the Git files reference backend"
        );
    }
    let key = options
        .token_file
        .map(|path| -> Result<_> {
            let token = fs::read_to_string(path).context("read Gitaly token file")?;
            let token = token.trim_end_matches(['\r', '\n']);
            ensure!(!token.is_empty(), "Gitaly token file is empty");
            Ok(hmac::Key::new(hmac::HMAC_SHA256, token.as_bytes()))
        })
        .transpose()?;
    let route = Arc::new(Route {
        storage: options.storage,
        relative_path: options.relative_path,
        repository: repo,
        git: options.git,
        key,
        native_branch_project_id: options.native_branch_project_id,
        native_unsigned_merge: options.native_unsigned_merge,
        report_native: options.report_native,
        processes: Semaphore::new(8),
    });
    let original = Arc::new(options.upstream_socket);
    let connector = tower::service_fn(move |_: Uri| {
        let original = original.clone();
        Box::pin(async move {
            UnixStream::connect(original.as_path())
                .await
                .map(TokioIo::new)
        })
    });
    let upstream = Client::builder(TokioExecutor::new())
        .http2_only(true)
        .build(connector);
    if let Some(port) = options.local_port {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        println!("Gitaly read proxy listening on {}", listener.local_addr()?);
        loop {
            let (connection, _) = listener.accept().await?;
            connection.set_nodelay(true)?;
            serve(connection, route.clone(), upstream.clone());
        }
    }
    let directory = options
        .socket_dir
        .context("missing private socket directory")?;
    let dir = fs::symlink_metadata(&directory).context("open private socket directory")?;
    ensure!(
        dir.is_dir() && dir.permissions().mode() & 0o077 == 0,
        "socket directory must be private"
    );
    let socket = directory.join("gitaly.socket");
    let listener = UnixListener::bind(&socket).context("bind private Gitaly socket")?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    println!("Gitaly read proxy listening on {}", socket.display());
    loop {
        let (connection, _) = listener.accept().await?;
        serve(connection, route.clone(), upstream.clone());
    }
}
