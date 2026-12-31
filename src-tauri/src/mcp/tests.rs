//! Tests of the MCP service over real connections. The tests of its state are in `service`, and the
//! ones of the clients that pair are in `pairing`.

use super::http::{Limits, MAX_REQUEST_BYTES};
use super::media::tests::{endless_decoder, next_event, sample_decoder, source, wav, SAMPLE_MS};
use super::project::tests::{broker, next_id, reply, take_next};
use super::project::{McpPermissions, ProjectRequests};
use super::service::{McpService, McpStatus};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::async_runtime::block_on;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The two versions of the protocol that the service must speak.
const SESSION_PROTOCOL: &str = "2025-11-25";
const STATELESS_PROTOCOL: &str = "2026-07-28";

/// Longer than each wait of a test that passes.
pub(super) const TEST_LIMIT: Duration = Duration::from_secs(20);

/// Limits that no test reaches by accident.
pub(super) const LONG: Limits = Limits {
    connections: 16,
    head_time: TEST_LIMIT,
    body_time: TEST_LIMIT,
    connection_time: TEST_LIMIT,
};

/// The system gives a free port to each start, so the tests can run at the same time.
pub(super) const FREE_PORT: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));

/// The media alone.
pub(super) const MEDIA: McpPermissions = McpPermissions {
    media: true,
    control: false,
    edit: false,
    export: false,
    files: false,
    save: false,
    recognize: false,
    render: false,
};

/// The control, the edits and the export panel. It has no media, no files and no jobs.
pub(super) const ACTIONS: McpPermissions = McpPermissions {
    media: false,
    control: true,
    edit: true,
    export: true,
    files: false,
    save: false,
    recognize: false,
    render: false,
};

/// A new folder on the disk. Its drop removes it.
pub(super) struct TestFolder(PathBuf);

impl TestFolder {
    pub(super) fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..1000 {
            let count = COUNT.fetch_add(1, Ordering::SeqCst);
            let name = format!("quipclip-mcp-folder-{}-{count}", std::process::id());
            let path = std::env::temp_dir().join(name);
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                // Something else made this folder, so the drop must not remove it.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("no new folder: {error}"),
            }
        }
        panic!("no free name for a new folder")
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The page of a main window. It answers each request at once, with the project that it shows or
/// with a refusal, as `src/features/mcpProject/reader.ts` does. It accepts each action and starts
/// each job.
pub(super) struct Page {
    /// The project and its revision, or `None` for a page that cannot read its project.
    project: Mutex<Option<(&'static str, u64)>>,
    /// The requests since the last look at them.
    heard: Mutex<Vec<Value>>,
}

impl Page {
    pub(super) fn new(project_id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            project: Mutex::new(Some((project_id, 1))),
            heard: Mutex::default(),
        })
    }

    pub(super) fn show(&self, project: Option<(&'static str, u64)>) {
        *self.project.lock().expect("no test panicked") = project;
    }

    pub(super) fn take_heard(&self) -> Vec<Value> {
        std::mem::take(&mut self.heard.lock().expect("no test panicked"))
    }

    /// The value has the request in `answers`, so a client can see which one it belongs to.
    fn answer(&self, request: &Value) -> Value {
        let mut heard = self.heard.lock().expect("no test panicked");
        heard.push(request.clone());
        let Some((id, revision)) = *self.project.lock().expect("no test panicked") else {
            return json!({ "ok": false, "error": "readerDisposed" });
        };
        let names_another = |field: &str, current: Value| {
            let named = &request[field];
            !named.is_null() && *named != current
        };
        if names_another("projectId", json!(id)) || names_another("revision", json!(revision)) {
            return json!({ "ok": false, "error": "staleProject" });
        }
        if request["tool"] == "resolve_media" {
            let source = source("/private/film.mp4");
            return json!({
                "ok": true,
                "value": { "projectId": id, "revision": revision, "source": source },
            });
        }
        if request["tool"] == "workflow" {
            let operation = &request["operation"];
            // The page only checks the version of a list.
            if *operation == "list_files" {
                return json!({ "ok": true, "value": {} });
            }
            let mut job = json!({
                "jobId": "job-1", "operation": operation, "state": "running", "cancellable": true,
            });
            if let Some(name) = request["args"].get("name") {
                job["name"] = name.clone();
            }
            return json!({ "ok": true, "value": job });
        }
        // Only an action has an owner here. An edit of this page always changes something.
        if request["owner"].is_string() {
            let mut value = json!({ "projectId": id, "revision": revision, "accepted": true });
            if request["tool"] == "edit_segment" {
                self.show(Some((id, revision + 1)));
                value["revision"] = json!(revision + 1);
                value["changed"] = json!(true);
            }
            return json!({ "ok": true, "value": value });
        }
        json!({
            "ok": true,
            "value": { "projectId": id, "revision": revision, "answers": request },
        })
    }

    /// The requests to the main window with this page, and a decoder that needs no file.
    fn requests(self: &Arc<Self>) -> ProjectRequests {
        let page = Arc::clone(self);
        let command: Arc<OnceLock<ProjectRequests>> = Arc::default();
        let answers = Arc::clone(&command);
        let requests = ProjectRequests::new(move |event| {
            answers.get().is_some_and(|requests| {
                requests
                    .take(&event.id)
                    .is_some_and(|request| requests.answer(&event.id, page.answer(&request)))
            })
        });
        assert!(command.set(requests.clone()).is_ok());
        requests.with_decoder(sample_decoder())
    }
}

/// A service at `address` beside a main window with `page`, and the number of its notifications.
pub(super) fn service_beside(
    page: &Arc<Page>,
    address: SocketAddr,
    limits: Limits,
) -> (Arc<McpService>, Arc<AtomicUsize>) {
    let changes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&changes);
    let service = McpService::with_options(address, limits, page.requests(), move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    (Arc::new(service), changes)
}

/// [`service_beside`] for a test that does not look at the project.
pub(super) fn service_at(
    address: SocketAddr,
    limits: Limits,
) -> (Arc<McpService>, Arc<AtomicUsize>) {
    service_beside(&Page::new("one"), address, limits)
}

pub(super) fn service_on_a_free_port() -> (Arc<McpService>, Arc<AtomicUsize>) {
    service_at(FREE_PORT, LONG)
}

/// Starts `service` with the reads of the project alone, and gives its URL and its token.
pub(super) async fn start(service: &Arc<McpService>) -> (String, String) {
    start_with(service, McpPermissions::default()).await
}

pub(super) async fn start_with(
    service: &Arc<McpService>,
    permissions: McpPermissions,
) -> (String, String) {
    let status = service.set_enabled_with(true, permissions).await;
    let status = status.expect("it starts");
    let url = status.url.expect("a service that runs has an address");
    let token = service.token().expect("a service that runs has a token");
    (url, token)
}

/// A service that runs, with its URL and its token.
pub(super) async fn running(limits: Limits) -> (Arc<McpService>, String, String) {
    let (service, _) = service_at(FREE_PORT, limits);
    let (url, token) = start(&service).await;
    (service, url, token)
}

/// [`running`] beside a main window with `page`, which heard only the grant.
async fn running_beside(page: &Arc<Page>) -> (Arc<McpService>, String, String) {
    let (service, _) = service_beside(page, FREE_PORT, LONG);
    let (url, token) = start(&service).await;
    assert_eq!(page.take_heard(), [json!({ "tool": "current_project" })]);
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

/// A call of a tool by a client with `token`.
pub(super) fn tool_call(url: &str, token: &str, name: &str, arguments: &Value) -> RequestBuilder {
    let params = json!({ "name": name, "arguments": arguments });
    with_token(
        post(url, SESSION_PROTOCOL, &request("tools/call", params)),
        token,
    )
}

/// The content of a tool that ran. A client can read only the text, so it must have the same JSON.
fn content_of(body: &Value, is_error: bool) -> Value {
    let result = &body["result"];
    assert_eq!(result["isError"] == true, is_error, "{body}");
    let text = result["content"][0]["text"].as_str().expect("a text");
    let content: Value = serde_json::from_str(text).expect("the text is JSON");
    assert_eq!(result["structuredContent"], content);
    content
}

/// The value of a tool that succeeds.
pub(super) async fn read(url: &str, token: &str, name: &str, arguments: Value) -> Value {
    content_of(
        &answer(tool_call(url, token, name, &arguments)).await.1,
        false,
    )
}

/// The code of a tool that fails.
async fn refusal(url: &str, token: &str, name: &str, arguments: Value) -> Value {
    let body = answer(tool_call(url, token, name, &arguments)).await.1;
    let content = content_of(&body, true);
    assert!(content["message"].is_string(), "{body}");
    content["error"].clone()
}

/// The status of a request that a client with `token` sends.
pub(super) async fn status_with(url: &str, token: &str) -> StatusCode {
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
        let mut names: Vec<_> = tools.iter().map(|tool| tool["name"].as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                Some("cancel_job"),
                Some("control_playback"),
                Some("edit_segment"),
                Some("get_frame"),
                Some("get_job"),
                Some("get_project"),
                Some("get_status"),
                Some("get_waveform"),
                Some("import_media"),
                Some("list_export_presets"),
                Some("list_files"),
                Some("open_export"),
                Some("open_project"),
                Some("read_audio"),
                Some("read_transcript"),
                Some("sample_frames"),
                Some("save_project"),
                Some("select_segment"),
                Some("start_export"),
                Some("start_transcription"),
            ]
        );
        for tool in tools {
            // The client finds the tools that act also without a permission for them.
            let action = [
                "control_playback",
                "edit_segment",
                "open_export",
                "select_segment",
            ]
            .into_iter()
            .find(|name| tool["name"] == *name);
            let changes_something = [
                "import_media",
                "open_project",
                "save_project",
                "start_transcription",
                "start_export",
                "cancel_job",
            ]
            .into_iter()
            .any(|name| tool["name"] == name);
            let is_read_only = action.is_none() && !changes_something;
            assert_eq!(tool["annotations"]["readOnlyHint"], is_read_only, "{tool}");
            if changes_something {
                // Without this hint, a client takes the tool as destructive.
                let hint = &tool["annotations"]["destructiveHint"];
                assert!(hint.is_boolean(), "{tool}");
            }
            // No client can give a field that only the page gets.
            for private in ["outputPath", "owner", "expiresAtMs"] {
                let field = &tool["inputSchema"]["properties"][private];
                assert!(field.is_null(), "{tool}");
            }
            if let Some(name) = action {
                // Without this hint, a client takes a tool that is not read-only as destructive.
                let is_destructive = name == "edit_segment";
                let hint = &tool["annotations"]["destructiveHint"];
                assert_eq!(*hint, is_destructive, "{tool}");
                assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
                let fields = tool["inputSchema"]["properties"].as_object();
                let fields = fields.expect("the arguments");
                assert!(fields.contains_key("projectId") && fields.contains_key("revision"));
            }
            assert_eq!(tool["annotations"]["openWorldHint"], false, "{tool}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
            // The values of the page have no schema here that could refuse one of them.
            let has_schema = tool["outputSchema"]["type"] == "object";
            assert_eq!(has_schema, tool["name"] == "get_status", "{tool}");
        }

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
            "capabilities": ["status", "projectRead"],
        }),
        "{body}"
    );
}

#[test]
fn a_client_reads_the_project_through_the_main_window() {
    block_on(async {
        let page = Page::new("one");
        let (service, url, token) = running_beside(&page).await;

        for (tool, arguments) in [
            (
                "get_project",
                json!({ "offset": 50, "limit": 10, "projectId": "one", "revision": 1 }),
            ),
            (
                "read_transcript",
                json!({
                    "projectId": "one", "revision": 1, "clipId": "clip",
                    "offset": 2, "limit": 3, "query": "word",
                }),
            ),
            (
                "get_waveform",
                json!({
                    "projectId": "one", "revision": 1, "clipId": "clip",
                    "startMs": 1000, "durationMs": 500, "buckets": 20,
                }),
            ),
        ] {
            let mut asked = arguments.clone();
            asked["tool"] = json!(tool);
            assert_eq!(
                read(&url, &token, tool, arguments).await,
                json!({ "projectId": "one", "revision": 1, "answers": asked })
            );
            assert_eq!(page.take_heard(), [asked]);
        }

        // An argument that the client leaves out is null for the page, and the grant names its
        // project.
        read(&url, &token, "get_project", json!({})).await;
        assert_eq!(
            page.take_heard(),
            [json!({
                "tool": "get_project", "offset": null, "limit": null,
                "projectId": "one", "revision": null,
            })]
        );

        // The status does not need the main window.
        assert_status_result(
            &answer(tool_call(&url, &token, "get_status", &json!({})))
                .await
                .1,
        );
        assert!(page.take_heard().is_empty());
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_call_with_other_arguments_never_comes_to_the_main_window() {
    block_on(async {
        let page = Page::new("one");
        let (service, url, token) = running_beside(&page).await;
        for (tool, arguments) in [
            ("get_project", json!({ "path": "/private/film.mp4" })),
            ("get_project", json!({ "tool": "current_project" })),
            ("get_project", json!({ "limit": "ten" })),
            (
                "read_transcript",
                json!({ "projectId": "one", "revision": 1 }),
            ),
            (
                "get_waveform",
                json!({
                    "projectId": "one", "revision": 1, "clipId": "clip",
                    "startMs": -1, "durationMs": 500,
                }),
            ),
            // The questions of the application itself are not tools of a client.
            ("current_project", json!({})),
            (
                "resolve_media",
                json!({ "projectId": "one", "revision": 1, "clipId": "clip" }),
            ),
        ] {
            let (_, body) = answer(tool_call(&url, &token, tool, &arguments)).await;
            assert!(
                body["error"]["code"].is_i64() || body["result"]["isError"] == true,
                "{body}"
            );
            assert!(body["result"]["structuredContent"].is_null(), "{body}");
        }
        assert!(page.take_heard().is_empty());
        service.set_enabled(false).await.expect("it stops");
    });
}

/// The arguments of a read of media in revision 1 of the project `one`.
fn of_clip(own: Value) -> Value {
    let mut arguments = json!({ "projectId": "one", "revision": 1, "clipId": "clip" });
    for (name, value) in own.as_object().expect("an object") {
        arguments[name] = value.clone();
    }
    arguments
}

#[test]
fn a_client_reads_media_only_when_the_user_allowed_it_at_the_start() {
    block_on(async {
        let page = Page::new("one");
        let (service, _) = service_beside(&page, FREE_PORT, LONG);
        let media_of = |status: &McpStatus| {
            let status = serde_json::to_value(status).expect("a status serializes");
            status.get("media").cloned()
        };
        let calls = [
            ("get_frame", of_clip(json!({ "atMs": 5 }))),
            ("sample_frames", of_clip(json!({ "timesMs": [9, 3] }))),
            (
                "read_audio",
                of_clip(json!({ "startMs": 1000, "durationMs": 500 })),
            ),
        ];

        let (url, token) = start(&service).await;
        assert_eq!(media_of(&service.status()), None);
        page.take_heard();
        for (tool, arguments) in &calls {
            assert_eq!(
                refusal(&url, &token, tool, arguments.clone()).await,
                "mediaDisabled"
            );
        }
        assert!(page.take_heard().is_empty());
        // Only a new start can allow it.
        let same = service.set_enabled_with(true, MEDIA).await;
        assert_eq!(media_of(&same.expect("it runs")), None);
        service.set_enabled(false).await.expect("it stops");

        let (url, _) = start_with(&service, MEDIA).await;
        // The new token has the same rights as the old one.
        let rotated = service.rotate().await.expect("it runs");
        assert_eq!(media_of(&rotated), Some(json!(true)));
        let token = service.token().expect("it runs");
        let status = read(&url, &token, "get_status", json!({})).await;
        assert_eq!(
            status["capabilities"],
            json!(["status", "projectRead", "mediaRead"])
        );
        page.take_heard();

        let sound = STANDARD.encode(wav(SAMPLE_MS));
        let files = [
            (vec!["BQQA"], "image", "image/jpeg"),
            (vec!["CQIA", "AwIA"], "image", "image/jpeg"),
            (vec![&*sound], "audio", "audio/wav"),
        ];
        for ((tool, arguments), (data, block_type, mime_type)) in calls.into_iter().zip(files) {
            let (_, body) = answer(tool_call(&url, &token, tool, &arguments)).await;
            let mut facts = arguments;
            facts["mimeType"] = json!(mime_type);
            if tool == "read_audio" {
                facts["actualDurationMs"] = json!(SAMPLE_MS);
            }
            assert_eq!(content_of(&body, false), facts);
            let blocks = body["result"]["content"].as_array().expect("the blocks");
            let expected: Vec<Value> = data
                .iter()
                .map(|data| json!({ "type": block_type, "data": data, "mimeType": mime_type }))
                .collect();
            assert_eq!(blocks[1..], expected);
            assert!(!body.to_string().contains("private"), "{tool}");

            // The page names the source before and after the decoder.
            let asked = of_clip(json!({ "tool": "resolve_media" }));
            assert_eq!(page.take_heard(), [asked.clone(), asked]);
        }

        let stopped = service.set_enabled(false).await.expect("it stops");
        assert_eq!(media_of(&stopped), None);
        // The next start does not remember the choice.
        start(&service).await;
        assert_eq!(media_of(&service.status()), None);
        service.set_enabled(false).await.expect("it stops");
    });
}

/// The arguments of an action in `revision` of the project `one`.
fn of_project(revision: u64, own: &Value) -> Value {
    let mut arguments = json!({ "projectId": "one", "revision": revision });
    for (name, value) in own.as_object().expect("an object") {
        arguments[name] = value.clone();
    }
    arguments
}

#[test]
fn a_client_acts_only_with_the_permission_that_the_user_gave_at_the_start() {
    block_on(async {
        let page = Page::new("one");
        let (service, _) = service_beside(&page, FREE_PORT, LONG);
        let permissions_of = |status: &McpStatus| -> Vec<&'static str> {
            let status = serde_json::to_value(status).expect("a status serializes");
            let names = ["media", "control", "edit", "export"];
            let given = names.into_iter().filter(|name| {
                let permission = status.get(*name);
                // One that is off is absent and not false.
                assert!(permission.is_none_or(|value| *value == true), "{status}");
                permission.is_some()
            });
            given.collect()
        };
        let calls = [
            (
                "control_playback",
                json!({ "action": "seek", "clipId": "clip", "atMs": 5 }),
                "controlDisabled",
            ),
            (
                "select_segment",
                json!({ "segmentId": "segment" }),
                "controlDisabled",
            ),
            (
                "edit_segment",
                json!({ "action": "update", "segmentId": "segment", "name": "" }),
                "editDisabled",
            ),
            (
                "open_export",
                json!({ "scope": "selected" }),
                "exportDisabled",
            ),
        ];
        let none = McpPermissions::default();
        for (permissions, name, capability) in [
            (none, None, None),
            (
                McpPermissions {
                    control: true,
                    ..none
                },
                Some("control"),
                Some("playbackControl"),
            ),
            (
                McpPermissions { edit: true, ..none },
                Some("edit"),
                Some("segmentEdit"),
            ),
            (
                McpPermissions {
                    export: true,
                    ..none
                },
                Some("export"),
                Some("exportSetup"),
            ),
        ] {
            page.show(Some(("one", 1)));
            let (url, _) = start_with(&service, permissions).await;
            assert_eq!(permissions_of(&service.status()), Vec::from_iter(name));
            // Another choice needs a new start, and a new token has the same rights.
            let same = service.set_enabled_with(true, ACTIONS).await;
            assert_eq!(
                permissions_of(&same.expect("it runs")),
                Vec::from_iter(name)
            );
            let rotated = service.rotate().await.expect("it runs");
            assert_eq!(permissions_of(&rotated), Vec::from_iter(name));
            let token = service.token().expect("it runs");
            let status = read(&url, &token, "get_status", json!({})).await;
            let mut capabilities = vec!["status", "projectRead"];
            capabilities.extend(capability);
            assert_eq!(status["capabilities"], json!(capabilities));
            page.take_heard();

            for (tool, own, error) in &calls {
                let arguments = of_project(1, own);
                if name.is_none_or(|name| *error != format!("{name}Disabled")) {
                    assert_eq!(refusal(&url, &token, tool, arguments).await, *error);
                    assert!(page.take_heard().is_empty(), "{tool}");
                    continue;
                }
                let value = read(&url, &token, tool, arguments.clone()).await;
                let mut expected = json!({ "projectId": "one", "revision": 1, "accepted": true });
                if *tool == "edit_segment" {
                    expected["revision"] = json!(2);
                    expected["changed"] = json!(true);
                }
                assert_eq!(value, expected);

                // The page gets the arguments, and the two fields that no client can send.
                let mut heard = page.take_heard();
                assert_eq!(heard.len(), 1, "{tool}");
                let owner = heard[0]["owner"].take();
                let owner = owner.as_str().expect("an owner");
                assert!(owner.len() == 32 && !token.contains(owner));
                assert!(heard[0]["expiresAtMs"].take().is_u64());
                let mut asked = arguments;
                asked["tool"] = json!(tool);
                asked["owner"] = Value::Null;
                asked["expiresAtMs"] = Value::Null;
                assert_eq!(heard, [asked]);
            }
            let stopped = service.set_enabled(false).await.expect("it stops");
            assert!(permissions_of(&stopped).is_empty());
        }

        // The next start does not remember the choice.
        start(&service).await;
        assert!(permissions_of(&service.status()).is_empty());
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn each_permission_for_files_and_jobs_opens_its_own_tools_in_any_folder() {
    block_on(async {
        let page = Page::new("one");
        let (service, _) = service_beside(&page, FREE_PORT, LONG);
        let folder = TestFolder::new();
        let root = std::fs::canonicalize(folder.path()).expect("the folder is there");
        let secret = root.file_name().and_then(|name| name.to_str());
        let secret = secret.expect("a name in Unicode");
        let path_of = |name: &str| {
            let path = root.join(name);
            path.to_str().expect("a path in Unicode").to_owned()
        };
        for name in ["talk.mp4", "talk.qcproj"] {
            std::fs::write(path_of(name), "content").expect("a file");
        }
        let entries = json!([
            { "path": path_of("talk.mp4"), "kind": "media" },
            { "path": path_of("talk.qcproj"), "kind": "project" },
        ]);
        // Each call with its permission, its refusal, and the name in its answer.
        let calls = [
            (
                "list_files",
                json!({ "directory": root.to_str() }),
                "files",
                "fileAccessDisabled",
                None,
            ),
            (
                "import_media",
                json!({ "path": path_of("talk.mp4") }),
                "files",
                "fileAccessDisabled",
                None,
            ),
            (
                "open_project",
                json!({ "path": path_of("talk.qcproj") }),
                "files",
                "fileAccessDisabled",
                None,
            ),
            (
                "save_project",
                json!({ "path": path_of("new.qcproj") }),
                "save",
                "projectSaveDisabled",
                Some("new.qcproj"),
            ),
            (
                "start_transcription",
                json!({ "clipId": "clip" }),
                "recognize",
                "transcriptionDisabled",
                None,
            ),
            (
                "start_export",
                json!({ "path": path_of("new.mp4") }),
                "render",
                "directExportDisabled",
                Some("new.mp4"),
            ),
        ];
        let none = McpPermissions::default();
        for (permissions, name, capability) in [
            (
                McpPermissions {
                    files: true,
                    ..none
                },
                "files",
                "fileAccess",
            ),
            (McpPermissions { save: true, ..none }, "save", "projectSave"),
            (
                McpPermissions {
                    recognize: true,
                    ..none
                },
                "recognize",
                "transcription",
            ),
            (
                McpPermissions {
                    render: true,
                    ..none
                },
                "render",
                "directExport",
            ),
        ] {
            let started = service.set_enabled_with(true, permissions).await;
            let started = started.expect("it starts");
            // Another choice needs a new start, and a new token has the same rights.
            let same = service.set_enabled_with(true, ACTIONS).await;
            assert_eq!(same.as_ref(), Ok(&started));
            let rotated = service.rotate().await.expect("it runs");
            for status in [&started, &rotated] {
                let status = json!(status);
                for other in [
                    "media",
                    "control",
                    "edit",
                    "export",
                    "files",
                    "save",
                    "recognize",
                    "render",
                ] {
                    // One that is off is absent and not false.
                    let expected = (other == name).then_some(json!(true));
                    assert_eq!(status.get(other).cloned(), expected, "{other}: {status}");
                }
            }

            let url = rotated.url.expect("it runs");
            let token = service.token().expect("it runs");
            let status = read(&url, &token, "get_status", json!({})).await;
            assert_eq!(
                status["capabilities"],
                json!(["status", "projectRead", capability])
            );
            assert_eq!(page.take_heard(), [json!({ "tool": "current_project" })]);

            for (tool, own, permission, error, file) in &calls {
                let arguments = of_project(1, own);
                if *permission != name {
                    assert_eq!(refusal(&url, &token, tool, arguments).await, *error);
                    assert!(page.take_heard().is_empty(), "{tool}");
                    continue;
                }
                let value = read(&url, &token, tool, arguments).await;
                let heard = page.take_heard();
                let operations = heard.iter().map(|request| request["operation"].as_str());
                let operations: Vec<_> = operations.flatten().collect();
                if *tool == "list_files" {
                    assert_eq!(value, json!({ "entries": entries, "nextOffset": null }));
                    assert_eq!(operations, ["list_files"]);
                    continue;
                }
                assert_eq!(value["operation"], *tool);
                assert_eq!(value.get("name"), file.map(|name| json!(name)).as_ref());
                assert!(!value.to_string().contains(secret), "{value}");
                // The page checks the version before a path comes to the disk.
                let expected = if own["path"].is_string() {
                    vec!["list_files", *tool]
                } else {
                    vec![*tool]
                };
                assert_eq!(operations, expected);
            }

            // Neither an error nor a status after the calls tells a path.
            for (tool, file, permission, error) in [
                ("import_media", "missing.mp4", "files", "inputUnavailable"),
                ("open_project", "talk.mp4", "files", "inputUnavailable"),
                ("save_project", "talk.qcproj", "save", "outputUnavailable"),
                ("start_export", "talk.mp4", "render", "outputUnavailable"),
            ] {
                if permission != name {
                    continue;
                }
                let arguments = of_project(1, &json!({ "path": path_of(file) }));
                let body = answer(tool_call(&url, &token, tool, &arguments)).await.1;
                assert_eq!(content_of(&body, true)["error"], error, "{tool}");
                assert!(!body.to_string().contains(secret), "{body}");
            }
            let status = read(&url, &token, "get_status", json!({})).await;
            for status in [status, json!(service.status())] {
                assert!(!status.to_string().contains(secret), "{status}");
            }
            page.take_heard();

            let stopped = service.set_enabled(false).await.expect("it stops");
            assert_eq!(stopped.permissions, none);
        }
    });
}

#[test]
fn an_action_with_other_arguments_or_for_another_revision_does_nothing() {
    block_on(async {
        let page = Page::new("one");
        let (service, _) = service_beside(&page, FREE_PORT, LONG);
        let (url, token) = start_with(&service, ACTIONS).await;
        page.take_heard();

        let play = json!({ "action": "play" });
        for own in [
            json!({ "action": "secret" }),
            json!({ "action": "play", "owner": "secret" }),
            json!({ "action": "play", "expiresAtMs": 1 }),
            json!({ "action": "play", "connectionId": "secret" }),
            json!({ "action": "play", "path": "/secret/film.mp4" }),
            json!({ "action": "play", "projectId": ["secret"] }),
            json!({ "action": "play", "revision": "secret" }),
        ] {
            let call = tool_call(&url, &token, "control_playback", &of_project(1, &own));
            let (_, body) = answer(call).await;
            assert_eq!(content_of(&body, true)["error"], "invalidRequest");
            assert!(!body.to_string().contains("secret"), "{body}");
        }
        let mut other = of_project(1, &play);
        other["projectId"] = json!("two");
        assert_eq!(
            refusal(&url, &token, "control_playback", other).await,
            "staleProject"
        );
        assert!(page.take_heard().is_empty());

        // An edit makes a new revision, so the same edit cannot run again by accident.
        let undo = of_project(1, &json!({ "action": "undo" }));
        let done = read(&url, &token, "edit_segment", undo.clone()).await;
        assert_eq!(done["revision"], 2);
        assert_eq!(
            refusal(&url, &token, "edit_segment", undo).await,
            "staleProject"
        );
        read(&url, &token, "control_playback", of_project(2, &play)).await;

        // Another project is not part of the access.
        page.show(Some(("two", 2)));
        assert_eq!(
            refusal(&url, &token, "control_playback", of_project(2, &play)).await,
            "staleProject"
        );
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn an_action_of_a_client_that_went_away_is_not_handed_over() {
    block_on(async {
        // This main window takes a request only when the test does.
        let (requests, mut heard) = broker();
        let service = McpService::with_options(FREE_PORT, LONG, requests.clone(), || {});
        let service = Arc::new(service);
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let ((url, token), _) = tokio::join!(
            start_with(&service, ACTIONS),
            reply(&requests, &mut heard, project)
        );
        let arguments = of_project(1, &json!({ "action": "undo" }));
        let call = || tokio::spawn(tool_call(&url, &token, "edit_segment", &arguments).send());

        // The service sees the end of a connection a moment later, but before the time of the request
        // is over.
        let gone = call();
        let id = next_id(&mut heard).await;
        gone.abort();
        let ended = Instant::now() + Duration::from_secs(3);
        while requests.is_waiting(&id) {
            assert!(Instant::now() < ended, "the request goes in time");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(requests.take(&id).is_none());

        // A stop ends the access at once, with no wait for the task of the call.
        let stopped = call();
        let id = next_id(&mut heard).await;
        service.close_for_exit();
        assert!(requests.take(&id).is_none());
        let _ = stopped.await;
        assert!(heard.try_recv().is_err());
    });
}

#[test]
fn a_client_that_goes_away_stops_the_decoder() {
    block_on(async {
        let (decoder, mut events) = endless_decoder();
        let requests = Page::new("one").requests().with_decoder(decoder);
        let service = McpService::with_options(FREE_PORT, LONG, requests, || {});
        let service = Arc::new(service);
        let (url, token) = start_with(&service, MEDIA).await;
        let arguments = of_clip(json!({ "atMs": 5 }));
        let call = tokio::spawn(tool_call(&url, &token, "get_frame", &arguments).send());
        assert_eq!(next_event(&mut events).await, "started");
        // The decoder has one place, and the other tools do not wait for it.
        assert_eq!(
            refusal(&url, &token, "get_frame", arguments.clone()).await,
            "busy"
        );
        read(&url, &token, "get_project", json!({})).await;
        call.abort();
        assert_eq!(next_event(&mut events).await, "cancelled");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_rotation_keeps_the_project_and_only_a_new_start_gives_another_one() {
    block_on(async {
        let page = Page::new("one");
        let (service, url, token) = running_beside(&page).await;
        let of_revision =
            |revision: u64| json!({ "projectId": "one", "revision": revision, "clipId": "clip" });

        // An edit gives the project a new revision, which the client can read.
        page.show(Some(("one", 2)));
        assert_eq!(
            refusal(&url, &token, "read_transcript", of_revision(1)).await,
            "staleProject"
        );
        let now = read(&url, &token, "get_project", json!({})).await;
        assert_eq!(now["revision"], 2);
        read(&url, &token, "read_transcript", of_revision(2)).await;

        // Another project is not part of the access, also with a new token.
        page.show(Some(("two", 3)));
        assert_eq!(
            refusal(&url, &token, "get_project", json!({})).await,
            "projectChanged"
        );
        page.take_heard();
        service.rotate().await.expect("it runs");
        assert!(page.take_heard().is_empty());
        let token = service.token().expect("it runs");
        assert_eq!(
            refusal(&url, &token, "get_project", json!({})).await,
            "projectChanged"
        );
        assert_eq!(
            refusal(&url, &token, "get_project", json!({ "projectId": "two" })).await,
            "staleProject"
        );

        service.set_enabled(false).await.expect("it stops");
        let (url, token) = start(&service).await;
        let now = read(&url, &token, "get_project", json!({})).await;
        assert_eq!(now["projectId"], "two");
        assert_eq!(
            refusal(&url, &token, "read_transcript", of_revision(2)).await,
            "staleProject"
        );
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_late_answer_does_not_come_to_a_client_with_an_old_token() {
    block_on(async {
        // This main window answers only when the test does.
        let (requests, mut heard) = broker();
        let service = McpService::with_options(FREE_PORT, LONG, requests.clone(), || {});
        let service = Arc::new(service);
        let project = json!({
            "ok": true,
            "value": { "projectId": "one", "revision": 1, "name": "secret" },
        });
        let ((url, token), _) = tokio::join!(
            start(&service),
            reply(&requests, &mut heard, project.clone())
        );

        let call = tool_call(&url, &token, "get_project", &json!({}));
        let call = tokio::spawn(async move {
            match call.send().await {
                Ok(response) => response.text().await.unwrap_or_default(),
                // The service closed the connection.
                Err(_) => String::new(),
            }
        });
        let (id, _) = take_next(&requests, &mut heard).await;
        service.rotate().await.expect("it runs");
        requests.answer(&id, project);
        let text = call.await.expect("the call ends");
        assert!(!text.contains("secret"), "{text}");
        service.set_enabled(false).await.expect("it stops");
    });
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
        let first = Arc::new(McpService::new(Page::new("first").requests(), || {}));
        let second = Arc::new(McpService::new(Page::new("second").requests(), || {}));
        let ((first_url, first_token), (second_url, second_token)) =
            tokio::join!(start(&first), start(&second));
        // Each one reads the project of its own main window.
        for (url, token, project) in [
            (&first_url, &first_token, "first"),
            (&second_url, &second_token, "second"),
        ] {
            let value = read(url, token, "get_project", json!({})).await;
            assert_eq!(value["projectId"], project);
        }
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
