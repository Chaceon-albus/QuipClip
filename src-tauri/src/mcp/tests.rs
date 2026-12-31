//! Tests of the MCP service over real connections. The tests of its state are in `service`.

use super::http::{Limits, MAX_REQUEST_BYTES};
use super::service::McpService;
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::async_runtime::block_on;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The two versions of the protocol that the service must speak.
const SESSION_PROTOCOL: &str = "2025-11-25";
const STATELESS_PROTOCOL: &str = "2026-07-28";

/// Longer than each wait of a test that passes.
const TEST_LIMIT: Duration = Duration::from_secs(20);

/// Limits that no test reaches by accident.
const LONG: Limits = Limits {
    connections: 16,
    head_time: TEST_LIMIT,
    body_time: TEST_LIMIT,
    connection_time: TEST_LIMIT,
};

/// A service at `address`, and the number of its notifications.
pub(super) fn service_at(
    address: SocketAddr,
    limits: Limits,
) -> (Arc<McpService>, Arc<AtomicUsize>) {
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&changes);
    let service = McpService::with_options(address, limits, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    (Arc::new(service), changes)
}

/// A service that takes a free port at each start, so the tests can run at the same time.
pub(super) fn service_on_a_free_port() -> (Arc<McpService>, Arc<AtomicUsize>) {
    service_at(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), LONG)
}

/// Starts `service`, and gives its URL and its token.
async fn start(service: &Arc<McpService>) -> (String, String) {
    let status = service.set_enabled(true).await.expect("it starts");
    let url = status.url.expect("a service that runs has an address");
    let token = service.token().expect("a service that runs has a token");
    (url, token)
}

/// A service that runs, with its URL and its token.
async fn running(limits: Limits) -> (Arc<McpService>, String, String) {
    let (service, _) = service_at(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), limits);
    let (url, token) = start(&service).await;
    (service, url, token)
}

/// The address in the URL of a service.
fn address_of(url: &str) -> SocketAddr {
    url.strip_prefix("http://")
        .and_then(|rest| rest.strip_suffix("/mcp"))
        .and_then(|address| address.parse().ok())
        .expect("the URL of the service")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(TEST_LIMIT)
        .build()
        .expect("the client builds")
}

/// A POST with the headers that each MCP client sends, but with no token.
fn post(url: &str, version: &str, message: &Value) -> RequestBuilder {
    client()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", version)
        .body(message.to_string())
}

fn with_token(request: RequestBuilder, token: &str) -> RequestBuilder {
    request.header("Authorization", format!("Bearer {token}"))
}

/// The status and the JSON body of the answer. A body that is not JSON gives `null`.
async fn answer(request: RequestBuilder) -> (StatusCode, Value) {
    let response = request.send().await.expect("the service answers");
    let status = response.status();
    let body = response.bytes().await.expect("the answer is complete");
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn request(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
}

fn list_tools() -> Value {
    request("tools/list", json!({}))
}

/// The status of a request that a client with `token` sends.
async fn status_with(url: &str, token: &str) -> StatusCode {
    answer(with_token(
        post(url, SESSION_PROTOCOL, &list_tools()),
        token,
    ))
    .await
    .0
}

/// Opens a connection and sends `text`.
async fn connect(url: &str, text: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address_of(url))
        .await
        .expect("the service listens");
    stream
        .write_all(text.as_bytes())
        .await
        .expect("the service reads");
    stream
}

/// The head of a request with `token` that promises a body of `length` bytes. `fields` has each
/// `Host` and each `Origin`, as lines with their ends.
fn head(target: &str, fields: &str, token: &str, length: usize) -> String {
    format!(
        "POST {target} HTTP/1.1\r\n{fields}Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         MCP-Protocol-Version: {SESSION_PROTOCOL}\r\nContent-Length: {length}\r\n\r\n"
    )
}

/// A valid request with `token` that promises a body of 100 bytes and sends one of them.
fn unfinished_request(url: &str, token: &str) -> String {
    let host = format!("Host: {}\r\n", address_of(url));
    head("/mcp", &host, token, 100) + "{"
}

/// What the service sends until it closes the connection. A reset is a close too.
async fn read_until_closed(mut stream: TcpStream) -> String {
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(TEST_LIMIT / 2, stream.read_to_end(&mut bytes))
        .await
        .expect("the service closes the connection");
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn a_request_needs_the_token_on_each_path_and_with_each_method() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let other_path = url.replace("/mcp", "/other");

        for target in [&url, &other_path] {
            let message = list_tools();
            let none = client().post(target.as_str()).body(message.to_string());
            let response = none.send().await.expect("the service answers");
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()["www-authenticate"], "Bearer");

            for method in [
                reqwest::Method::GET,
                reqwest::Method::DELETE,
                reqwest::Method::OPTIONS,
            ] {
                let (status, _) = answer(client().request(method, target.as_str())).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED);
            }
        }
        for wrong in ["", "wrong", &token[1..]] {
            assert_eq!(status_with(&url, wrong).await, StatusCode::UNAUTHORIZED);
        }
        // An id of a session does not replace the token.
        let session =
            post(&url, SESSION_PROTOCOL, &list_tools()).header("Mcp-Session-Id", "session");
        assert_eq!(answer(session).await.0, StatusCode::UNAUTHORIZED);

        assert_eq!(status_with(&url, &token).await, StatusCode::OK);
        assert_eq!(
            status_with(&other_path, &token).await,
            StatusCode::NOT_FOUND
        );
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_request_with_another_host_or_with_an_origin_is_refused() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let port = url
            .trim_end_matches("/mcp")
            .rsplit(':')
            .next()
            .expect("the URL has a port")
            .to_owned();
        let base = || with_token(post(&url, SESSION_PROTOCOL, &list_tools()), &token);

        for host in [format!("localhost:{port}"), format!("evil.example:{port}")] {
            let (status, _) = answer(base().header("Host", &host)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        }
        // Not even the address of the service itself is an origin that may use it.
        for origin in [
            format!("http://127.0.0.1:{port}"),
            "https://evil.example".to_owned(),
            "null".to_owned(),
        ] {
            let (status, _) = answer(base().header("Origin", &origin)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
        }
        assert_eq!(answer(base()).await.0, StatusCode::OK);
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_request_that_does_not_name_exactly_the_service_is_refused_before_its_body() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let own = address_of(&url);
        let host = format!("Host: {own}\r\n");

        let fields = [
            String::new(),
            "Host:\r\n".to_owned(),
            "Host: \u{e9}\r\n".to_owned(),
            format!("Host: {}\r\n", own.ip()),
            format!("Host: {}:0{}\r\n", own.ip(), own.port()),
            format!("Host: user@{own}\r\n"),
            format!("Host: {own}/\r\n"),
            format!("Host: {own}, {own}\r\n"),
            format!("{host}{host}"),
            format!("{host}Host: evil.example\r\n"),
            format!("Host: evil.example\r\n{host}"),
            format!("{host}Origin:\r\n"),
            format!("{host}Origin: \u{e9}\r\n"),
            format!("{host}Origin: http://{own}\r\nOrigin: null\r\n"),
        ];
        let targets = [
            format!("http://{own}/mcp"),
            format!("http://user@{own}/mcp"),
            "http://evil.example/mcp".to_owned(),
        ];
        let requests = fields
            .map(|fields| ("/mcp".to_owned(), fields))
            .into_iter()
            .chain(targets.map(|target| (target, host.clone())));
        for (target, fields) in requests {
            // The body never comes, so an answer shows that the service does not wait for it.
            let open = connect(&url, &head(&target, &fields, &token, 100)).await;
            let answer = read_until_closed(open).await;
            assert!(
                answer.starts_with("HTTP/1.1 403 "),
                "{target} {fields:?}: {answer}"
            );
        }

        let body = list_tools().to_string();
        let valid = head("/mcp", &host, &token, body.len()) + &body;
        let answer = read_until_closed(connect(&url, &valid).await).await;
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_client_of_the_protocol_with_sessions_lists_and_calls_the_status_tool() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let send = |message: Value| with_token(post(&url, SESSION_PROTOCOL, &message), &token);

        let response = send(request(
            "initialize",
            json!({
                "protocolVersion": SESSION_PROTOCOL,
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            }),
        ))
        .send()
        .await
        .expect("the service answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get("mcp-session-id").is_none());
        let body = response.bytes().await.expect("the answer is complete");
        let body: Value = serde_json::from_slice(&body).expect("the answer is JSON");
        let result = &body["result"];
        assert_eq!(result["protocolVersion"], SESSION_PROTOCOL);
        assert_eq!(result["serverInfo"]["name"], "quipclip");
        assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(result["capabilities"]["tools"].is_object());
        for absent in ["resources", "prompts"] {
            assert!(result["capabilities"][absent].is_null(), "{absent}");
        }

        let (status, _) = answer(send(
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        ))
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);

        let (status, body) = answer(send(list_tools())).await;
        assert_eq!(status, StatusCode::OK);
        let tools = body["result"]["tools"].as_array().expect("a list of tools");
        assert_eq!(tools.len(), 1, "{tools:?}");
        assert_eq!(tools[0]["name"], "get_status");
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[0]["inputSchema"]["type"], "object");
        assert_eq!(tools[0]["outputSchema"]["type"], "object");

        let (status, body) = answer(send(request(
            "tools/call",
            json!({ "name": "get_status", "arguments": {} }),
        )))
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_status_result(&body);

        // A tool that does not exist gives an explicit error and no result. No tool may ever have
        // this name.
        let (_, body) = answer(send(request(
            "tools/call",
            json!({ "name": "no_such_tool", "arguments": {} }),
        )))
        .await;
        assert!(
            body["error"]["code"].is_i64() || body["result"]["isError"] == true,
            "{body}"
        );
        assert!(body["result"]["structuredContent"].is_null(), "{body}");

        // The service has no sessions, so it has no stream for the messages of one.
        let get = client()
            .get(&url)
            .header("Accept", "text/event-stream")
            .header("MCP-Protocol-Version", SESSION_PROTOCOL);
        assert_eq!(
            answer(with_token(get, &token)).await.0,
            StatusCode::METHOD_NOT_ALLOWED
        );
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_client_of_the_stateless_protocol_calls_the_status_tool_with_no_handshake() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let message = request(
            "tools/call",
            json!({
                "name": "get_status",
                "arguments": {},
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": STATELESS_PROTOCOL,
                    "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            }),
        );
        let call = post(&url, STATELESS_PROTOCOL, &message)
            .header("Mcp-Method", "tools/call")
            .header("Mcp-Name", "get_status");
        let (status, body) = answer(with_token(call, &token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_status_result(&body);
        service.set_enabled(false).await.expect("it stops");
    });
}

/// Checks the answer to a call of `get_status`.
fn assert_status_result(body: &Value) {
    let result = &body["result"];
    assert_ne!(result["isError"], true, "{body}");
    assert_eq!(
        result["structuredContent"],
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "running": true,
            "capabilities": ["status"],
        }),
        "{body}"
    );
}

#[test]
fn a_rotation_refuses_the_old_token_and_closes_its_connections() {
    block_on(async {
        let (service, url, old) = running(LONG).await;
        // A request with the old token that passed the check and whose body is still on its way.
        let open = connect(&url, &unfinished_request(&url, &old)).await;
        assert_eq!(status_with(&url, &old).await, StatusCode::OK);

        let status = service.rotate().await.expect("it runs");
        assert_eq!(status.url.as_deref(), Some(url.as_str()));
        let new = service.token().expect("it runs");
        assert_eq!(status_with(&url, &old).await, StatusCode::UNAUTHORIZED);
        assert_eq!(status_with(&url, &new).await, StatusCode::OK);
        assert_eq!(read_until_closed(open).await, "");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn two_services_at_a_time_have_their_own_port_and_token() {
    block_on(async {
        // The constructor of the application, because this is about the port that it asks for.
        let first = Arc::new(McpService::new(|| {}));
        let second = Arc::new(McpService::new(|| {}));
        let ((first_url, first_token), (second_url, second_token)) =
            tokio::join!(start(&first), start(&second));
        for url in [&first_url, &second_url] {
            let address = address_of(url);
            assert!(address.ip().is_loopback() && address.port() != 0, "{url}");
        }
        assert_ne!(first_url, second_url);

        let own = tokio::join!(
            status_with(&first_url, &first_token),
            status_with(&second_url, &second_token)
        );
        assert_eq!(own, (StatusCode::OK, StatusCode::OK));
        let crossed = tokio::join!(
            status_with(&first_url, &second_token),
            status_with(&second_url, &first_token)
        );
        assert_eq!(
            crossed,
            (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED)
        );
        // The host of a request must have the port of the service that gets it.
        let other_host = post(&first_url, SESSION_PROTOCOL, &list_tools())
            .header("Host", address_of(&second_url).to_string());
        assert_eq!(
            answer(with_token(other_host, &first_token)).await.0,
            StatusCode::FORBIDDEN
        );

        let rotated = first.rotate().await.expect("it runs");
        assert_eq!(rotated.url.as_deref(), Some(first_url.as_str()));
        let new_token = first.token().expect("it runs");
        assert_eq!(
            status_with(&first_url, &first_token).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(status_with(&first_url, &new_token).await, StatusCode::OK);
        assert_eq!(
            status_with(&second_url, &second_token).await,
            StatusCode::OK
        );

        let stopped = first.set_enabled(false).await.expect("it stops");
        assert!(!stopped.running);
        assert_eq!(
            status_with(&second_url, &second_token).await,
            StatusCode::OK
        );
        second.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_request_under_way_does_not_make_the_service_busy() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let before = service.status();
        assert!(!before.busy);
        let open = connect(&url, &unfinished_request(&url, &token)).await;
        // The server takes the connections in their order, so it has the open one after this.
        assert_eq!(status_with(&url, &token).await, StatusCode::OK);
        assert_eq!(service.status(), before);

        service.set_enabled(false).await.expect("it stops");
        assert_eq!(read_until_closed(open).await, "");
    });
}

#[test]
fn a_stop_closes_the_connections_and_the_port() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let open = connect(&url, &unfinished_request(&url, &token)).await;
        assert_eq!(status_with(&url, &token).await, StatusCode::OK);

        service.set_enabled(false).await.expect("it stops");
        assert_eq!(read_until_closed(open).await, "");
        let late = with_token(post(&url, SESSION_PROTOCOL, &list_tools()), &token);
        assert!(late.send().await.is_err());
    });
}

#[test]
fn the_exit_closes_the_connections_with_no_wait() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let open = connect(&url, &unfinished_request(&url, &token)).await;
        assert_eq!(status_with(&url, &token).await, StatusCode::OK);

        service.close_for_exit();
        assert_eq!(read_until_closed(open).await, "");
    });
}

#[test]
fn a_body_over_the_limit_is_refused() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let send = |length: usize| {
            let request = post(&url, SESSION_PROTOCOL, &Value::Null).body(" ".repeat(length));
            answer(with_token(request, &token))
        };
        assert_eq!(
            send(MAX_REQUEST_BYTES + 1).await.0,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        // The largest body comes to the protocol, which finds no message in it.
        let (status, _) = send(MAX_REQUEST_BYTES).await;
        assert!(status.is_client_error());
        assert_ne!(status, StatusCode::PAYLOAD_TOO_LARGE);
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_client_that_sends_its_body_too_slowly_gets_a_timeout() {
    block_on(async {
        let (service, url, token) = running(Limits {
            body_time: Duration::from_millis(200),
            ..LONG
        })
        .await;
        let open = connect(&url, &unfinished_request(&url, &token)).await;
        let answer = read_until_closed(open).await;
        assert!(answer.starts_with("HTTP/1.1 408 "), "{answer}");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_connection_ends_at_its_limit_also_with_a_request_under_way() {
    block_on(async {
        let (service, url, token) = running(Limits {
            connection_time: Duration::from_millis(300),
            ..LONG
        })
        .await;
        let open = connect(&url, &unfinished_request(&url, &token)).await;
        assert_eq!(read_until_closed(open).await, "");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_slow_client_without_a_token_holds_its_place_only_for_the_time_of_the_head() {
    block_on(async {
        let head_time = Duration::from_millis(400);
        let (service, url, token) = running(Limits {
            connections: 1,
            head_time,
            ..LONG
        })
        .await;
        let started = Instant::now();
        // The system gives the connections to the server in their order, so this one takes the only
        // place and the request waits for it.
        let slow = connect(&url, "POST /mcp HTTP/1.1\r\n").await;
        assert_eq!(status_with(&url, &token).await, StatusCode::OK);
        assert!(started.elapsed() >= head_time);
        assert!(!read_until_closed(slow).await.contains("200 OK"));
        service.set_enabled(false).await.expect("it stops");
    });
}
