//! The HTTP server of the MCP service.
//!
//! [`serve`] answers the connections of one [`Access`], and it returns after that access ended and
//! each of its connections is closed.
//!
//! # The checks of a request
//!
//! 1. [`admit`] reads the token. It covers each path and each method, so nothing answers a request
//!    without a token. The service has no MCP sessions, so no session id can replace the token. The
//!    token is the one of the service or the one of a client that paired (`pairing`), and the request
//!    then belongs to exactly that [`Access`]: its end closes the connection with no answer.
//! 2. [`admit`] compares the one `Host` with the exact address of the service, which stops a DNS
//!    rebinding. It refuses each request with an `Origin`, because no web page may use the service,
//!    and each target that has an address of its own.
//! 3. [`admit`] reads the body, up to [`MAX_REQUEST_BYTES`].
//! 4. The MCP transport checks `Host` and `Origin` again. Its check alone is not sufficient, because
//!    it reads only the first `Host` and accepts other forms of the same address.
//!
//! # The limits
//!
//! A connection carries one request. So [`Limits::connections`] also limits the requests, and
//! [`Limits::connection_time`] limits a request from its first byte to the last byte of its answer,
//! also when the answer is a stream. A client that sends or reads slowly cannot hold a place for
//! longer than that. The close of a connection, for any reason, also stops the work for its request
//! ([`Closed`]).

use super::access::Access;
use super::pairing::Pairing;
use super::project::ProjectGrant;
use super::tools::QuipClipTools;
use axum::body::{to_bytes, Body};
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper::service::Service as _;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// The one path of the service.
pub(super) const PATH: &str = "/mcp";

/// The largest body of a request. The calls of the tools are small.
pub(super) const MAX_REQUEST_BYTES: usize = 64 * 1024;

/// The buffer for the head of a request. A longer head is refused.
const HEAD_BUFFER_BYTES: usize = 16 * 1024;

/// How often in a row the listener may fail before the server ends.
const MAX_ACCEPT_FAILURES: u32 = 50;

/// The wait after a failure of the listener, for example when the process has no free file
/// descriptor.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

/// The limits of one server.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// The connections that the server holds at a time. Later ones wait in the queue of the system.
    pub(super) connections: usize,
    /// The time for the head of a request.
    pub(super) head_time: Duration,
    /// The time for the body of a request.
    pub(super) body_time: Duration,
    /// The time for the whole connection.
    pub(super) connection_time: Duration,
}

impl Limits {
    pub(super) const DEFAULT: Self = Self {
        connections: 16,
        head_time: Duration::from_secs(5),
        body_time: Duration::from_secs(5),
        connection_time: Duration::from_secs(30),
    };
}

/// Answers the connections of `listener` until `access` ends, or until the listener fails for good.
/// Each connection is closed when this returns, also one with a request that is under way. The
/// clients of `pairing` come in with their own tokens. The tools read `project` alone.
pub(super) async fn serve(
    listener: Arc<TcpListener>,
    address: SocketAddr,
    access: Arc<Access>,
    pairing: Option<Arc<Pairing>>,
    project: ProjectGrant,
    limits: Limits,
) {
    let gate = Gate {
        access: Arc::clone(&access),
        pairing,
        authority: address.to_string().into(),
        body_time: limits.body_time,
    };
    let router = router(gate, project);
    let mut connections = JoinSet::new();
    tokio::select! {
        // The end comes first, so an access that ended takes no other connection.
        biased;
        () = access.ended() => {}
        () = accept_connections(&listener, &router, limits, &mut connections) => {}
    }
    connections.shutdown().await;
}

/// Starts a task for each connection. It returns only when the listener fails for good.
async fn accept_connections(
    listener: &TcpListener,
    router: &Router,
    limits: Limits,
    connections: &mut JoinSet<()>,
) {
    let slots = Arc::new(Semaphore::new(limits.connections));
    let mut failures = 0;
    while failures < MAX_ACCEPT_FAILURES {
        // The set keeps a finished task until something takes it out.
        while connections.try_join_next().is_some() {}
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
            return;
        };
        match listener.accept().await {
            Ok((stream, _)) => {
                failures = 0;
                connections.spawn(serve_connection(stream, router.clone(), limits, slot));
            }
            Err(error) if is_failure_of_the_client(&error) => {}
            Err(error) => {
                failures += 1;
                eprintln!("mcp: a connection was not accepted: {error}");
                tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
            }
        }
    }
}

/// True when a client went away before the server took its connection. The listener is fine then.
pub(super) fn is_failure_of_the_client(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
    )
}

/// Where [`admit`] puts the access of the one request of a connection.
type Admitted = Arc<watch::Sender<Option<Arc<Access>>>>;

/// The signal that the connection of a request is closed. The MCP transport can run a tool in a task
/// of its own, which does not end with the connection.
#[derive(Clone)]
struct Closed(CancellationToken);

/// Waits for the end of the access that [`admit`] found. It waits forever while there is none.
async fn end_of_admitted(mut admitted: watch::Receiver<Option<Arc<Access>>>) {
    let access = match admitted.wait_for(Option::is_some).await {
        Ok(access) => access.clone(),
        Err(_) => None,
    };
    match access {
        Some(access) => access.ended().await,
        None => std::future::pending().await,
    }
}

/// Answers the one request of a connection, and keeps `slot` until the connection is closed. The end
/// of the access of the request closes the connection at once, also while an answer is on its way.
async fn serve_connection(
    stream: TcpStream,
    router: Router,
    limits: Limits,
    slot: OwnedSemaphorePermit,
) {
    let (admitted, access) = watch::channel(None);
    let admitted: Admitted = Arc::new(admitted);
    let closed = CancellationToken::new();
    // An abort of this task closes the connection too.
    let _guard = closed.clone().drop_guard();
    let router = router
        .layer(Extension(admitted))
        .layer(Extension(Closed(closed)));
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.head_time)
        .max_buf_size(HEAD_BUFFER_BYTES)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(router));
    // An error is a client that went away or that sent no valid HTTP, and nobody can repair it here.
    // The text of such an error can quote the request, so it does not go to the log.
    tokio::select! {
        biased;
        () = end_of_admitted(access) => {}
        _ = tokio::time::timeout(limits.connection_time, connection) => {}
    }
    drop(slot);
}

/// What [`admit`] needs.
#[derive(Clone)]
struct Gate {
    access: Arc<Access>,
    /// The clients that paired. It is `None` when this computer gave no place to pair.
    pairing: Option<Arc<Pairing>>,
    /// The address of the service, as `Host` must give it.
    authority: Arc<str>,
    body_time: Duration,
}

impl Gate {
    /// The one access that `token` opens now.
    fn access_of(&self, token: &[u8]) -> Option<Arc<Access>> {
        if self.access.admits(token) {
            return Some(Arc::clone(&self.access));
        }
        self.pairing.as_ref()?.access_of(token)
    }
}

/// The routes of the service, behind [`admit`]. The fallback comes before the layer, so an unknown
/// path needs a token too.
fn router(gate: Gate, project: ProjectGrant) -> Router {
    let authority = Arc::clone(&gate.authority);
    let tools = move |Extension(access): Extension<Arc<Access>>,
                      Extension(closed): Extension<Closed>,
                      request: Request| {
        let project = project.clone();
        answer(Arc::clone(&authority), project, access, closed, request)
    };
    Router::new()
        .route(PATH, any(tools))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn_with_state(gate, admit))
}

/// Gives `request` to the MCP transport, with tools that hold the access of this request and no
/// other one. The transport keeps nothing between two requests, so each request has its own.
async fn answer(
    authority: Arc<str>,
    project: ProjectGrant,
    access: Arc<Access>,
    Closed(closed): Closed,
    request: Request,
) -> Response {
    let end = access.end_signal();
    let transport = StreamableHttpService::new(
        move || {
            Ok(QuipClipTools::new(
                Arc::clone(&access),
                project.clone(),
                closed.clone(),
            ))
        },
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_allowed_hosts([authority.to_string()])
            // The list of allowed origins stays empty, so this refuses each request with an origin.
            .enforce_origin_validation()
            .with_cancellation_token(end),
    );
    // The transport puts each failure into its response, so its error type has no value.
    let Ok(response) = TowerToHyperService::new(transport).call(request).await;
    response.into_response()
}

/// Lets a request with a token and the exact address through, with its whole body in memory. The
/// request takes the access of its token along, and the connection ends with that access.
async fn admit(
    State(gate): State<Gate>,
    Extension(admitted): Extension<Admitted>,
    request: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let access = bearer_token(&parts.headers).and_then(|token| gate.access_of(token));
    let Some(access) = access else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    };
    admitted.send_replace(Some(Arc::clone(&access)));
    parts.extensions.insert(access);
    if !names_only_the_service(&parts, &gate.authority) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // The transport gives the head of the request to the tools, which have no use for the token.
    parts.headers.remove(header::AUTHORIZATION);
    let body = match tokio::time::timeout(gate.body_time, to_bytes(body, MAX_REQUEST_BYTES)).await {
        Ok(Ok(body)) => body,
        // A body that is too large, or a client that went away and reads no answer.
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    next.run(Request::from_parts(parts, Body::from(body))).await
}

/// True when the request has one `Host`, which is exactly `authority`, and no `Origin`. The target
/// must be a path only, because an address in it could differ from the one in `Host`.
fn names_only_the_service(parts: &Parts, authority: &str) -> bool {
    let mut hosts = parts.headers.get_all(header::HOST).iter();
    hosts
        .next()
        .is_some_and(|host| host.as_bytes() == authority.as_bytes())
        && hosts.next().is_none()
        && !parts.headers.contains_key(header::ORIGIN)
        && parts.uri.scheme().is_none()
        && parts.uri.authority().is_none()
}

/// The token of the one `Authorization` header with the scheme `Bearer`. Two such headers give
/// none, because two readers of the request could then use different ones.
fn bearer_token(headers: &HeaderMap) -> Option<&[u8]> {
    const SCHEME: &[u8] = b"Bearer ";
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.as_bytes().split_at_checked(SCHEME.len())?;
    scheme.eq_ignore_ascii_case(SCHEME).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(values: &[&'static str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(header::AUTHORIZATION, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn one_bearer_header_gives_its_token() {
        // The name of a scheme has no letter case (RFC 9110).
        for value in ["Bearer abc", "bearer abc", "BEARER abc"] {
            assert_eq!(bearer_token(&headers(&[value])), Some(&b"abc"[..]));
        }
        // A second space is part of the token, so it is a wrong token.
        assert_eq!(bearer_token(&headers(&["Bearer  abc"])), Some(&b" abc"[..]));
    }

    #[test]
    fn a_missing_another_or_a_repeated_header_gives_no_token() {
        for values in [
            &[][..],
            &[""],
            &["Bearer"],
            &["abc"],
            &["Basic abcdef"],
            &["Bearer abc", "Bearer abc"],
        ] {
            assert_eq!(bearer_token(&headers(values)), None, "{values:?}");
        }
    }

    #[test]
    fn a_client_that_went_away_does_not_count_as_a_failure_of_the_listener() {
        assert!(is_failure_of_the_client(
            &io::ErrorKind::ConnectionAborted.into()
        ));
        assert!(!is_failure_of_the_client(
            &io::ErrorKind::PermissionDenied.into()
        ));
    }
}
