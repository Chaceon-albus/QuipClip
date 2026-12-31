//! Tests of the bridge as an AI client sees it, with lines of JSON on its input and output. The
//! local stream and the HTTP service behind it are the real ones. The test plays the pairing.

use super::*;
use crate::mcp::http::Limits;
use crate::mcp::local::tests::new_instance;
use crate::mcp::local::Listener;
use crate::mcp::project::McpPermissions;
use crate::mcp::service::McpService;
use crate::mcp::tests::{service_beside, Page, ACTIONS, MEDIA};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use tauri::async_runtime::block_on;
use tokio::io::{
    duplex, split, AsyncBufReadExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// Longer than each wait of a test that passes, and shorter than [`CALL_TIME`].
const TEST_LIMIT: Duration = Duration::from_secs(20);

const CODE: &str = "QC-K7MX-8256-3941";

/// The first tool for files and jobs in [`TOOLS`]. The four before it act on the editor.
const FIRST_WORKFLOW: usize = 11;

/// The tools of the service.
const TOOLS: [&str; 20] = [
    "get_status",
    "get_project",
    "read_transcript",
    "get_waveform",
    "get_frame",
    "sample_frames",
    "read_audio",
    "control_playback",
    "select_segment",
    "edit_segment",
    "open_export",
    "list_files",
    "import_media",
    "open_project",
    "save_project",
    "start_transcription",
    "list_export_presets",
    "start_export",
    "get_job",
    "cancel_job",
];

fn id_of(digit: char) -> String {
    digit.to_string().repeat(32)
}

fn token() -> String {
    "ab".repeat(32)
}

/// Fails a test that waits for something that does not come.
async fn within<T>(wait: impl Future<Output = T>) -> T {
    timeout(TEST_LIMIT, wait).await.expect("it comes in time")
}

/// An HTTP service that the test plays, with its port.
async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
    let listener = listener.expect("the system gives a port");
    let port = listener.local_addr().expect("it has an address").port();
    (listener, port)
}

/// The next whole request to `listener`, with the stream for its answer.
async fn next_request(listener: &TcpListener) -> (TcpStream, String) {
    within(async {
        let (mut stream, _) = listener.accept().await.expect("the bridge calls");
        let mut request = Vec::new();
        while !request.ends_with(b"}}") {
            let count = stream.read_buf(&mut request).await.expect("a request");
            assert_ne!(count, 0, "the request is complete");
        }
        let request = String::from_utf8(request).expect("the request is a text");
        (stream, request)
    })
    .await
}

/// Answers a request and closes its stream. `head` is the status, and other headers can follow it.
async fn respond(mut stream: TcpStream, head: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {head}\r\nConnection: close\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    // The bridge closes the stream early when the answer is too large.
    let _ = within(stream.write_all(response.as_bytes())).await;
}

fn connection_to(port: u16) -> Connection {
    Connection {
        port,
        token: token(),
        connected_at_ms: 0,
        end: CancellationToken::new(),
    }
}

/// The JSON of a result. A client can read only the text, so it must have the same JSON.
fn content_of(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().expect("a text");
    let content: Value = serde_json::from_str(text).expect("the text is JSON");
    let structured = &result["structuredContent"];
    assert!(structured.is_null() || *structured == content, "{result}");
    content
}

fn error_of(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    let content = content_of(result);
    assert!(content["message"].is_string(), "{result}");
    content["error"].clone()
}

/// An AI client with a bridge of its own.
struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    output: WriteHalf<DuplexStream>,
    last_id: u64,
    cancelled: Vec<u64>,
    /// What each request says about the client, or null after an `initialize`.
    meta: Value,
    bridge: JoinHandle<bool>,
}

impl Client {
    fn new(meta: Value) -> Self {
        let (near, far) = duplex(1024 * 1024);
        let (input, output) = split(far);
        let bridge = tokio::spawn(serve(input, output));
        let (lines, output) = split(near);
        Self {
            lines: BufReader::new(lines).lines(),
            output,
            last_id: 0,
            cancelled: Vec::new(),
            meta,
            bridge,
        }
    }

    /// A client of the newer protocol, which has no `initialize`.
    fn without_initialize() -> Self {
        Self::new(json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": { "name": "Test\u{7} client", "version": "1" },
        }))
    }

    async fn start() -> Self {
        let mut client = Self::new(Value::Null);
        let params = json!({
            "protocolVersion": SERVICE_PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "Test\u{7} client", "version": "1" },
        });
        let result = client.request("initialize", params).await;
        let instructions = result["instructions"].as_str().expect("the instructions");
        assert!(instructions.starts_with(CONNECTION_INSTRUCTIONS));
        assert!(instructions.ends_with(INSTRUCTIONS));
        client
            .send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        client
    }

    async fn send(&mut self, message: &Value) {
        let line = format!("{message}\n");
        let sent = self.output.write_all(line.as_bytes()).await;
        sent.expect("the bridge reads");
    }

    async fn begin(&mut self, method: &str, mut params: Value) -> u64 {
        self.last_id += 1;
        let id = self.last_id;
        if !self.meta.is_null() {
            params["_meta"] = self.meta.clone();
        }
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        id
    }

    async fn begin_call(&mut self, tool: &str, arguments: Value) -> u64 {
        let params = json!({ "name": tool, "arguments": arguments });
        self.begin("tools/call", params).await
    }

    /// Cancels the request `id`, which must get no answer after that.
    async fn cancel(&mut self, id: u64) {
        self.cancelled.push(id);
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": id },
        }))
        .await;
    }

    /// The result of the request `id`.
    async fn answer(&mut self, id: u64) -> Value {
        let answer = async {
            loop {
                let line = self.lines.next_line().await.expect("the output is open");
                let line = line.expect("the bridge answers");
                let message: Value = serde_json::from_str(&line).expect("a line is JSON");
                let is_cancelled = self.cancelled.iter().any(|id| message["id"] == *id);
                assert!(!is_cancelled, "{message}");
                if message["id"] == id {
                    return message["result"].clone();
                }
            }
        };
        timeout(TEST_LIMIT, answer)
            .await
            .expect("it answers in time")
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params).await;
        self.answer(id).await
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let id = self.begin_call(tool, arguments).await;
        self.answer(id).await
    }

    /// The value of a tool that succeeds.
    async fn read(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments).await;
        assert_ne!(result["isError"], true, "{result}");
        assert!(result["structuredContent"].is_object(), "{result}");
        content_of(&result)
    }

    /// The code of a tool that fails.
    async fn refusal(&mut self, tool: &str, arguments: Value) -> Value {
        error_of(&self.call(tool, arguments).await)
    }

    /// The IDs of the open connections.
    async fn open_ids(&mut self) -> Vec<Value> {
        let value = self.read("list_connections", json!({})).await;
        let list = value["connections"].as_array().expect("a list");
        list.iter()
            .map(|open| open[CONNECTION_ID].clone())
            .collect()
    }
}

/// A QuipClip whose pairing the test plays.
struct QuipClip {
    code: String,
    listener: Listener,
    port: u16,
    token: String,
}

impl QuipClip {
    fn new(port: u16, token: String) -> Self {
        let instance = new_instance();
        Self {
            code: format!("QC-{instance}-8256-3941"),
            listener: Listener::bind(&instance).expect("the name is free"),
            port,
            token,
        }
    }

    /// A QuipClip with the real HTTP service, beside a main window that shows `project`.
    async fn with_project(project: &'static str) -> (Self, Arc<McpService>) {
        Self::with_access(&Page::new(project), McpPermissions::default()).await
    }

    /// [`Self::with_project`] beside a main window with `page`, and with `permissions`.
    async fn with_access(page: &Arc<Page>, permissions: McpPermissions) -> (Self, Arc<McpService>) {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let (service, _) = service_beside(page, address, Limits::DEFAULT);
        let status = service.set_enabled_with(true, permissions).await;
        let status = status.expect("it starts");
        let url = status.url.expect("it has an address");
        let port = url
            .trim_end_matches(PATH)
            .rsplit(':')
            .next()
            .and_then(|port| port.parse().ok())
            .expect("the URL has a port");
        let token = service.token().expect("it has a token");
        (Self::new(port, token), service)
    }

    /// The line that gives the access under `id`.
    fn grant(&self, id: &str) -> String {
        let grant = json!({ "id": id, "port": self.port, "token": self.token });
        format!("{grant}\n")
    }

    /// Connects `client` under `id`, and gives the stream that QuipClip keeps.
    async fn connect(
        &mut self,
        client: &mut Client,
        id: &str,
    ) -> Box<dyn AsyncRead + Send + Unpin> {
        let code = self.code.clone();
        let grant = self.grant(id);
        let pairing = within(async {
            let mut stream = self.listener.accept().await.expect("the bridge comes");
            let line = read_line(&mut stream)
                .await
                .expect("the bridge sends a line");
            let request: Value = serde_json::from_slice(&line).expect("the line is JSON");
            assert_eq!(request, json!({ "code": code, "client": "Test client" }));
            let sent = stream.write_all(grant.as_bytes()).await;
            sent.expect("the bridge reads");
            stream
        });
        let connecting = client.read("connect", json!({ "code": code }));
        let (answer, stream) = tokio::join!(connecting, pairing);
        assert_eq!(answer[CONNECTION_ID], id);
        let fields = answer.as_object().expect("an object");
        assert_eq!(fields.len(), 2, "{answer}");
        assert!(fields["connectedAtMs"].is_u64());
        Box::new(stream)
    }
}

async fn wait_for_end(stream: &mut (impl AsyncRead + Unpin)) {
    let read = timeout(TEST_LIMIT, stream.read(&mut [0])).await;
    // Windows gives an error for a pipe whose other side is closed.
    assert!(matches!(read.expect("it ends in time"), Ok(0) | Err(_)));
}

#[test]
fn a_code_has_exactly_one_form() {
    assert_eq!(instance_of(CODE), Some("K7MX"));
    for wrong in [
        "",
        "QC",
        "K7MX-8256-3941",
        "qc-K7MX-8256-3941",
        "QC-k7mx-8256-3941",
        "QC-K7M-8256-3941",
        "QC-K7M\u{e9}-8256-3941",
        "QC-I7MX-8256-3941",
        "QC-O7MX-8256-3941",
        "QC-K0MX-8256-3941",
        "QC-K1MX-8256-3941",
        "QC-K7MX-8256",
        "QC-K7MX-8256-394A",
        "QC-K7MX-8256-39411",
        "QC-K7MX-8256-3941-",
        "QC-K7MX-8256-3941-0000",
        " QC-K7MX-8256-3941",
        "QC-K7MX-8256-3941\n",
        "QC-../x-8256-3941",
        "http://127.0.0.1:1/mcp",
    ] {
        assert_eq!(instance_of(wrong), None, "{wrong:?}");
    }
}

#[test]
fn the_name_of_a_client_is_one_short_line() {
    assert_eq!(label(" Co\r\ndex\u{1b} "), "Codex");
    assert_eq!(label("\n"), "");
    for long in ["\"", "\\", "\u{1f3ac}"] {
        let client = label(&long.repeat(1000));
        assert_eq!(client.chars().count(), MAX_CLIENT_CHARS);
        let line = json!({ "code": CODE, "client": client }).to_string();
        assert!(line.len() < MAX_LINE_BYTES);
    }
}

#[test]
fn the_tools_are_those_of_the_service_with_a_connection_and_four_more() {
    block_on(async {
        let mut client = Client::start().await;
        let list = client.request("tools/list", json!({})).await;
        let tools = list["tools"].as_array().expect("a list of tools");
        let find = |name: &str| {
            let tool = tools.iter().find(|tool| tool["name"] == name);
            tool.unwrap_or_else(|| panic!("no tool {name}"))
        };
        assert_eq!(tools.len(), 24, "{list}");

        let definitions = QuipClipTools::definitions();
        assert_eq!(definitions.each_ref().map(|tool| &*tool.name), TOOLS);
        for definition in definitions {
            let mut expected = serde_json::to_value(&definition).expect("a tool serializes");
            let schema = &mut expected["inputSchema"];
            schema["properties"][CONNECTION_ID] = connection_id_schema();
            let mut required = schema["required"].as_array().cloned().unwrap_or_default();
            required.push(json!(CONNECTION_ID));
            schema["required"] = json!(required);
            assert_eq!(find(&definition.name), &expected);
        }

        for (name, argument, is_read_only) in [
            ("connect", "code", false),
            ("disconnect", CONNECTION_ID, false),
            ("get_connection_status", CONNECTION_ID, true),
        ] {
            let tool = find(name);
            let schema = &tool["inputSchema"];
            assert_eq!(schema["required"], json!([argument]), "{tool}");
            assert_eq!(schema["properties"][argument]["type"], "string", "{tool}");
            assert_eq!(schema["additionalProperties"], false, "{tool}");
            assert_eq!(tool["annotations"]["readOnlyHint"], is_read_only, "{tool}");
            assert_ne!(tool["annotations"]["destructiveHint"], true, "{tool}");
            assert!(tool["description"].is_string(), "{tool}");
        }
        assert_eq!(
            find("list_connections")["annotations"]["readOnlyHint"],
            true
        );
    });
}

#[test]
fn nothing_can_be_read_without_an_open_connection() {
    block_on(async {
        let mut client = Client::start().await;
        let unknown = json!({ CONNECTION_ID: id_of('a') });
        for tool in TOOLS {
            assert_eq!(client.refusal(tool, json!({})).await, "invalidConnectionId");
            for id in [
                Value::Null,
                json!(1),
                json!(""),
                json!("a".repeat(31)),
                json!("A".repeat(32)),
            ] {
                let refusal = client.refusal(tool, json!({ CONNECTION_ID: id })).await;
                assert_eq!(refusal, "invalidConnectionId");
            }
            let result = client.call(tool, unknown.clone()).await;
            assert_eq!(error_of(&result), "connectionNotFound");
            // The output schema of the status does not fit an error.
            let is_text_only = result["structuredContent"].is_null();
            assert_eq!(is_text_only, tool == "get_status", "{result}");
        }
        assert!(client.open_ids().await.is_empty());
        let status = client.read("get_connection_status", unknown.clone()).await;
        assert_eq!(status["connected"], false);
        let ended = client.read("disconnect", unknown).await;
        assert_eq!(ended["disconnected"], false);
    });
}

#[test]
fn a_code_that_opens_nothing_does_not_come_back_in_the_answer() {
    block_on(async {
        let mut client = Client::start().await;
        let code = format!("QC-{}-8256-3941", new_instance());
        for (arguments, error) in [
            (json!({}), "invalidArguments"),
            (json!({ "code": 82_563_941 }), "invalidArguments"),
            (
                json!({ "code": code, "url": "http://127.0.0.1:1/mcp" }),
                "invalidArguments",
            ),
            (json!({ "code": code.to_lowercase() }), "invalidCode"),
            // No QuipClip has this name.
            (json!({ "code": code }), "unavailable"),
        ] {
            let result = client.call("connect", arguments).await;
            assert_eq!(error_of(&result), error);
            assert!(!result.to_string().contains("8256"), "{result}");
        }
        assert!(client.open_ids().await.is_empty());
    });
}

#[test]
fn each_connection_reads_its_own_quipclip_and_ends_alone() {
    block_on(async {
        let (mut first, first_service) = QuipClip::with_project("first").await;
        let (mut second, second_service) = QuipClip::with_project("second").await;
        let mut client = Client::start().await;
        let (first_id, second_id) = (id_of('1'), id_of('2'));
        let mut first_stream = first.connect(&mut client, &first_id).await;
        let _second_stream = second.connect(&mut client, &second_id).await;
        assert_eq!(client.open_ids().await.len(), 2);

        for (id, project) in [(&first_id, "first"), (&second_id, "second")] {
            let value = client
                .read("get_project", json!({ CONNECTION_ID: id }))
                .await;
            assert_eq!(value["projectId"], project);
            let status = client
                .read("get_status", json!({ CONNECTION_ID: id }))
                .await;
            assert_eq!(status["running"], true);

            // The page gets each argument but the connection.
            let mut arguments = json!({
                "projectId": project, "revision": 1, "clipId": "clip",
                "offset": 2, "limit": 3, "query": "word",
            });
            let mut asked = arguments.clone();
            asked["tool"] = json!("read_transcript");
            arguments[CONNECTION_ID] = json!(id);
            let value = client.read("read_transcript", arguments).await;
            assert_eq!(value["answers"], asked);
        }

        // A refusal of the page keeps its code, and one of the protocol does not quote anything.
        let stale = json!({ CONNECTION_ID: first_id, "projectId": "second" });
        assert_eq!(client.refusal("get_project", stale).await, "staleProject");
        let other = json!({ CONNECTION_ID: first_id, "path": "/private/film.mp4" });
        let result = client.call("get_project", other).await;
        assert_eq!(error_of(&result), "invalidArguments");
        assert!(!result.to_string().contains("path"), "{result}");

        // A connection belongs to the bridge that opened it.
        let mut stranger = Client::start().await;
        let of_first = json!({ CONNECTION_ID: first_id });
        assert_eq!(
            stranger.refusal("get_project", of_first.clone()).await,
            "connectionNotFound"
        );
        assert!(stranger.open_ids().await.is_empty());

        let ended = client.read("disconnect", of_first.clone()).await;
        assert_eq!(ended["disconnected"], true);
        wait_for_end(&mut first_stream).await;
        assert_eq!(
            client.refusal("get_project", of_first).await,
            "connectionNotFound"
        );
        assert_eq!(client.open_ids().await, [json!(second_id)]);
        let of_second = json!({ CONNECTION_ID: second_id });
        let value = client.read("get_project", of_second).await;
        assert_eq!(value["projectId"], "second");

        first_service.set_enabled(false).await.expect("it stops");
        second_service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn the_files_of_an_answer_come_through_the_bridge() {
    block_on(async {
        let mut client = Client::start().await;
        for (permissions, digit) in [(ACTIONS, '1'), (MEDIA, '2')] {
            let media = permissions.media;
            let page = Page::new("one");
            let (mut quipclip, service) = QuipClip::with_access(&page, permissions).await;
            let id = id_of(digit);
            let _stream = quipclip.connect(&mut client, &id).await;
            let mut arguments = json!({
                CONNECTION_ID: id, "projectId": "one", "revision": 1, "clipId": "clip",
            });
            let status = client
                .read("get_status", json!({ CONNECTION_ID: id }))
                .await;
            let capabilities = status["capabilities"].as_array().expect("a list");
            assert_eq!(capabilities.contains(&json!("mediaRead")), media);

            let mut frames = arguments.clone();
            frames["timesMs"] = json!([9, 3]);
            arguments["startMs"] = json!(0);
            arguments["durationMs"] = json!(100);
            if media {
                let result = client.call("sample_frames", frames).await;
                assert_eq!(content_of(&result)["timesMs"], json!([9, 3]));
                let picture =
                    |data| json!({ "type": "image", "data": data, "mimeType": "image/jpeg" });
                let blocks = result["content"].as_array().expect("the blocks");
                assert_eq!(blocks[1..], [picture("CQIA"), picture("AwIA")]);
                assert!(!result.to_string().contains("private"), "{result}");

                let result = client.call("read_audio", arguments).await;
                assert_eq!(content_of(&result)["actualDurationMs"], 100);
                assert_eq!(result["content"][1]["type"], "audio");
                assert_eq!(result["content"][1]["mimeType"], "audio/wav");
            } else {
                for (tool, arguments) in [("sample_frames", frames), ("read_audio", arguments)] {
                    assert_eq!(client.refusal(tool, arguments).await, "mediaDisabled");
                }
            }
            service.set_enabled(false).await.expect("it stops");
        }
    });
}

#[test]
fn an_action_goes_through_the_bridge_with_its_permission_alone() {
    block_on(async {
        let mut client = Client::start().await;
        let calls = [
            ("control_playback", json!({ "action": "pause" })),
            ("select_segment", json!({ "segmentId": "segment" })),
            ("open_export", json!({ "scope": "all" })),
            // It comes last, because it makes a new revision.
            (
                "edit_segment",
                json!({
                    "action": "create",
                    "start": { "clipId": "clip", "pts": "9007199254740993" },
                    "end": { "clipId": "clip", "pts": "9007199254740995" },
                }),
            ),
        ];
        for (permissions, digit) in [(MEDIA, '1'), (ACTIONS, '2')] {
            let page = Page::new("one");
            let (mut quipclip, service) = QuipClip::with_access(&page, permissions).await;
            let id = id_of(digit);
            let _stream = quipclip.connect(&mut client, &id).await;
            page.take_heard();
            for (tool, own) in &calls {
                let mut arguments = own.clone();
                arguments["projectId"] = json!("one");
                arguments["revision"] = json!(1);
                let mut asked = arguments.clone();
                arguments[CONNECTION_ID] = json!(id);
                if !permissions.control {
                    let refusal = client.refusal(tool, arguments).await;
                    let refusal = refusal.as_str().expect("a code");
                    assert!(refusal.ends_with("Disabled"), "{tool} {refusal}");
                    assert!(page.take_heard().is_empty(), "{tool}");
                    continue;
                }

                // The refusals of the service keep their codes and quote nothing.
                let mut other = arguments.clone();
                other["owner"] = json!("secret");
                let result = client.call(tool, other).await;
                assert_eq!(error_of(&result), "invalidRequest", "{tool}");
                assert!(!result.to_string().contains("secret"), "{result}");
                assert!(page.take_heard().is_empty(), "{tool}");

                let value = client.read(tool, arguments).await;
                assert_eq!(value["accepted"], true, "{tool}");
                let is_edit = *tool == "edit_segment";
                assert_eq!(value["revision"], if is_edit { 2 } else { 1 }, "{tool}");
                let mut heard = page.take_heard();
                assert_eq!(heard.len(), 1, "{tool}");
                let owner = heard[0]["owner"].take();
                assert!(!value
                    .to_string()
                    .contains(owner.as_str().expect("an owner")));
                // The connection stays in the bridge, and an exact PTS stays a text.
                asked["tool"] = json!(tool);
                asked["owner"] = Value::Null;
                asked["expiresAtMs"] = heard[0]["expiresAtMs"].clone();
                assert_eq!(heard, [asked]);
            }
            service.set_enabled(false).await.expect("it stops");
        }
    });
}

#[test]
fn a_call_for_files_or_jobs_and_its_answer_go_through_the_bridge_unchanged() {
    block_on(async {
        let (service, port) = listen().await;
        let mut quipclip = QuipClip::new(port, token());
        let mut client = Client::start().await;
        let id = id_of('1');
        let _stream = quipclip.connect(&mut client, &id).await;
        let files = json!({
            "entries": [{ "path": "/films/a b.mp4", "kind": "media" }],
            "nextOffset": null,
        });
        let presets = json!({ "activePresetId": null, "presets": [] });
        let job = |operation: &str, state: &str| {
            json!({
                "jobId": "job-1", "operation": operation, "state": state, "cancellable": false,
            })
        };
        let calls = [
            ("list_files", json!({ "directory": "/films" }), files),
            (
                "import_media",
                json!({ "path": "/films/a b.mp4" }),
                job("import_media", "running"),
            ),
            (
                "open_project",
                json!({ "path": "C:\\films\\\u{7247}.qcproj" }),
                job("open_project", "running"),
            ),
            (
                "save_project",
                json!({ "path": "/films/new.qcproj" }),
                job("save_project", "running"),
            ),
            (
                "start_transcription",
                json!({ "clipId": "clip" }),
                job("start_transcription", "running"),
            ),
            ("list_export_presets", json!({}), presets),
            (
                "start_export",
                json!({ "path": "/films/new.mp4", "scope": "all", "audioGainTenthsDb": -30 }),
                job("start_export", "running"),
            ),
            (
                "get_job",
                json!({ "jobId": "job-1" }),
                job("start_export", "succeeded"),
            ),
            (
                "cancel_job",
                json!({ "jobId": "job-1" }),
                job("start_export", "cancelling"),
            ),
        ];
        let names = calls.each_ref().map(|(tool, ..)| *tool);
        assert_eq!(names, TOOLS[FIRST_WORKFLOW..]);
        for (tool, mut own, value) in calls {
            own["projectId"] = json!("one");
            // The tools for one job take no revision, and the other ones need it.
            if !matches!(tool, "get_job" | "cancel_job") {
                own["revision"] = json!(1);
            }
            let mut arguments = own.clone();
            arguments[CONNECTION_ID] = json!(id);
            let call = client.begin_call(tool, arguments).await;
            let (stream, request) = next_request(&service).await;
            let (_, body) = request.split_once("\r\n\r\n").expect("a body");
            let body: Value = serde_json::from_str(body).expect("the body is JSON");
            // The service gets each argument but the connection.
            assert_eq!(body["params"], json!({ "name": tool, "arguments": own }));

            let result = json!({ "structuredContent": value });
            let answer = json!({ "jsonrpc": "2.0", "id": 1, "result": result });
            respond(stream, "200 OK", &answer.to_string()).await;
            let result = client.answer(call).await;
            assert_ne!(result["isError"], true, "{result}");
            assert_eq!(content_of(&result), value, "{tool}");
        }
    });
}

#[test]
fn a_tool_for_files_or_jobs_without_its_permission_is_refused_through_the_bridge() {
    block_on(async {
        let mut client = Client::start().await;
        for (permissions, digit) in [(MEDIA, '1'), (ACTIONS, '2')] {
            let page = Page::new("one");
            let (mut quipclip, service) = QuipClip::with_access(&page, permissions).await;
            let id = id_of(digit);
            let _stream = quipclip.connect(&mut client, &id).await;
            page.take_heard();
            for (tool, error) in [
                ("list_files", "fileAccessDisabled"),
                ("import_media", "fileAccessDisabled"),
                ("open_project", "fileAccessDisabled"),
                ("save_project", "projectSaveDisabled"),
                ("start_transcription", "transcriptionDisabled"),
                // The permission for the export panel gives no presets and does not start an export.
                ("list_export_presets", "directExportDisabled"),
                ("start_export", "directExportDisabled"),
                ("get_job", "jobsDisabled"),
                ("cancel_job", "jobsDisabled"),
            ] {
                let arguments = json!({ CONNECTION_ID: id, "projectId": "one", "revision": 1 });
                // A clear refusal is not an action that nobody confirmed.
                assert_eq!(client.refusal(tool, arguments).await, error, "{tool}");
                assert!(page.take_heard().is_empty(), "{tool}");
            }
            service.set_enabled(false).await.expect("it stops");
        }
    });
}

#[test]
fn an_action_with_no_answer_goes_out_once_and_is_not_called_a_failure() {
    block_on(async {
        let (service, port) = listen().await;
        let mut quipclip = QuipClip::new(port, token());
        let mut client = Client::start().await;
        let id = id_of('1');
        let _stream = quipclip.connect(&mut client, &id).await;
        let arguments = json!({ CONNECTION_ID: id });
        for (tool, error) in [
            ("control_playback", "actionUnconfirmed"),
            ("select_segment", "actionUnconfirmed"),
            ("edit_segment", "actionUnconfirmed"),
            ("open_export", "actionUnconfirmed"),
            ("import_media", "actionUnconfirmed"),
            ("open_project", "actionUnconfirmed"),
            ("save_project", "actionUnconfirmed"),
            ("start_transcription", "actionUnconfirmed"),
            ("start_export", "actionUnconfirmed"),
            ("cancel_job", "actionUnconfirmed"),
            // A read changes nothing, so a client can simply try it again.
            ("get_project", "requestFailed"),
            ("list_files", "requestFailed"),
            ("list_export_presets", "requestFailed"),
            ("get_job", "requestFailed"),
        ] {
            for is_answered in [false, true] {
                let call = client.begin_call(tool, arguments.clone()).await;
                let (request, _) = next_request(&service).await;
                if is_answered {
                    respond(request, "500 Internal Server Error", "secret").await;
                } else {
                    drop(request);
                }
                let result = client.answer(call).await;
                assert_eq!(error_of(&result), error, "{tool}");
                assert!(!result.to_string().contains("secret"), "{result}");
                // A second request would be there before the next answer of the bridge.
                assert_eq!(client.open_ids().await, [json!(id)], "{tool}");
                let again = timeout(Duration::from_millis(50), service.accept()).await;
                assert!(again.is_err(), "{tool} came twice");
            }
        }
    });
}

#[test]
fn a_token_that_quipclip_no_longer_takes_ends_the_connection() {
    block_on(async {
        let (mut quipclip, service) = QuipClip::with_project("one").await;
        let mut client = Client::start().await;
        // QuipClip refuses the token before it reads the call, so an action did not run either.
        for (digit, tool) in [('1', "get_project"), ('2', "edit_segment")] {
            let id = id_of(digit);
            quipclip.token = service.token().expect("it runs");
            let mut stream = quipclip.connect(&mut client, &id).await;
            service.rotate().await.expect("it runs");
            let arguments = json!({ CONNECTION_ID: id });
            let refusal = client.refusal(tool, arguments).await;
            assert_eq!(refusal, "connectionNotFound", "{tool}");
            wait_for_end(&mut stream).await;
            assert!(client.open_ids().await.is_empty());
        }
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn the_end_of_the_stream_or_of_the_input_ends_a_call_under_way() {
    block_on(async {
        // This service takes a request and never answers it.
        let (silent, port) = listen().await;
        let mut quipclip = QuipClip::new(port, token());
        let mut client = Client::start().await;

        for (digit, tool, error) in [
            ('1', "get_project", "connectionNotFound"),
            // QuipClip has the request, so the action can have run.
            ('2', "edit_segment", "actionUnconfirmed"),
            ('3', "start_export", "actionUnconfirmed"),
        ] {
            let id = id_of(digit);
            let stream = quipclip.connect(&mut client, &id).await;
            let arguments = json!({ CONNECTION_ID: id });
            let call = client.begin_call(tool, arguments.clone()).await;
            let _request = next_request(&silent).await;
            drop(stream);
            assert_eq!(error_of(&client.answer(call).await), error, "{tool}");
            let status = client
                .read("get_connection_status", arguments.clone())
                .await;
            assert_eq!(status["connected"], false);
            // A call after the end goes nowhere, so nothing is left to confirm.
            let refusal = client.refusal(tool, arguments).await;
            assert_eq!(refusal, "connectionNotFound", "{tool}");
        }

        let id = id_of('4');
        let mut stream = quipclip.connect(&mut client, &id).await;
        let arguments = json!({ CONNECTION_ID: id });
        client.begin_call("get_project", arguments).await;
        let _last_request = next_request(&silent).await;
        client.output.shutdown().await.expect("the input closes");
        wait_for_end(&mut stream).await;
        let is_complete = timeout(TEST_LIMIT, client.bridge).await;
        assert!(is_complete.expect("it ends in time").expect("no panic"));
    });
}

#[test]
fn a_client_that_names_itself_in_each_call_connects_under_that_name() {
    block_on(async {
        let (mut quipclip, service) = QuipClip::with_project("one").await;
        let mut client = Client::without_initialize();
        let id = id_of('1');
        // This compares the name.
        let _stream = quipclip.connect(&mut client, &id).await;
        let arguments = json!({ CONNECTION_ID: id });
        let value = client.read("get_project", arguments).await;
        assert_eq!(value["projectId"], "one");
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_cancelled_connect_leaves_no_connection_and_the_next_one_works() {
    block_on(async {
        let mut quipclip = QuipClip::new(1, token());
        for mut client in [Client::start().await, Client::without_initialize()] {
            let code = json!({ "code": quipclip.code });
            let call = client.begin_call("connect", code).await;
            let accepted = within(quipclip.listener.accept()).await;
            let mut stream = accepted.expect("the bridge comes");
            let line = within(read_line(&mut stream)).await;
            assert!(line.is_some(), "the bridge sends a line");

            client.cancel(call).await;
            // The bridge takes its messages in order, so this answer comes after the cancellation.
            assert!(client.open_ids().await.is_empty());
            // A grant that is late must not open anything. The stream can have ended already.
            let late = quipclip.grant(&id_of('1'));
            let _ = stream.write_all(late.as_bytes()).await;
            wait_for_end(&mut stream).await;
            assert!(client.open_ids().await.is_empty());

            let id = id_of('2');
            let _stream = quipclip.connect(&mut client, &id).await;
            assert_eq!(client.open_ids().await, [json!(id)]);
        }
    });
}

#[test]
fn a_cancelled_read_ends_its_request_and_keeps_the_connection() {
    block_on(async {
        let (service, port) = listen().await;
        let mut quipclip = QuipClip::new(port, token());
        let mut client = Client::start().await;
        let id = id_of('1');
        let _stream = quipclip.connect(&mut client, &id).await;
        let arguments = json!({ CONNECTION_ID: id });
        for tool in TOOLS {
            let call = client.begin_call(tool, arguments.clone()).await;
            let (mut request, _) = next_request(&service).await;
            client.cancel(call).await;
            wait_for_end(&mut request).await;
            assert_eq!(client.open_ids().await, [json!(id)], "{tool}");
        }

        let call = client.begin_call("get_project", arguments).await;
        let (request, _) = next_request(&service).await;
        respond(request, "200 OK", &valid_answer()).await;
        let result = client.answer(call).await;
        assert_eq!(content_of(&result)["projectId"], "one");
    });
}

#[test]
fn a_call_that_is_cancelled_before_it_starts_reaches_nothing() {
    block_on(async {
        let bridge = Bridge::new(CancellationToken::new()).expect("the client builds");
        let cancel = CancellationToken::new();
        cancel.cancel();

        // Without the cancellation, this name gives `Unavailable`.
        let code = format!("QC-{}-8256-3941", new_instance());
        let arguments = Map::from_iter([("code".to_owned(), json!(code))]);
        let opened = within(bridge.open(&arguments, "", &cancel)).await;
        assert_eq!(opened, Err(BridgeError::Cancelled));
        assert!(lock(&bridge.connections).is_empty());

        // Without the cancellation, this port gives `RequestFailed`.
        let id = id_of('1');
        let grant = Grant {
            id: id.clone(),
            port: 1,
            token: token(),
        };
        let (_near, far) = duplex(64);
        assert!(bridge.hold(grant, far).is_ok());
        let arguments = Map::from_iter([(CONNECTION_ID.to_owned(), json!(id))]);
        let answer = within(bridge.call("get_project", arguments, &cancel)).await;
        assert_eq!(answer.err(), Some(BridgeError::Cancelled));
        assert!(bridge.find(&id).is_ok());
    });
}

#[test]
fn an_input_that_ends_before_the_first_message_is_no_failure() {
    block_on(async {
        let (near, far) = duplex(64);
        drop(near);
        let (input, output) = split(far);
        let is_complete = timeout(TEST_LIMIT, serve(input, output)).await;
        assert!(is_complete.expect("it ends in time"));
    });
}

#[test]
fn a_connection_keeps_its_target_and_ends_when_its_stream_gives_anything() {
    block_on(async {
        let bridge = Bridge::new(CancellationToken::new()).expect("the client builds");
        let id = id_of('1');
        let grant = |port| Grant {
            id: id.clone(),
            port,
            token: token(),
        };
        let (mut near, far) = duplex(64);
        assert!(bridge.hold(grant(1), far).is_ok());
        let (_other, far) = duplex(64);
        let second = bridge.hold(grant(2), far);
        assert_eq!(second, Err(BridgeError::Unavailable));
        assert_eq!(bridge.find(&id).map(|open| open.port).ok(), Some(1));

        near.write_all(b"x").await.expect("the stream is open");
        wait_for_end(&mut near).await;
        assert!(bridge.find(&id).is_err());
        assert!(lock(&bridge.connections).is_empty());
    });
}

/// The error of a pairing in which QuipClip sends `line` and closes the stream.
async fn pairing_error(line: &str) -> Option<BridgeError> {
    let (mut near, mut far) = duplex(4 * MAX_LINE_BYTES);
    far.write_all(line.as_bytes()).await.expect("it has room");
    far.shutdown().await.expect("it closes");
    pair(&mut near, CODE, "").await.err()
}

#[test]
fn only_a_whole_and_valid_grant_opens_a_connection() {
    block_on(async {
        let grant = |id: &str, port: u32, token: &str| {
            json!({ "id": id, "port": port, "token": token }).to_string()
        };
        let valid = grant(&id_of('a'), 12345, &token());
        assert_eq!(pairing_error(&format!("{valid}\n")).await, None);

        for (error, expected) in [
            ("invalidCode", BridgeError::InvalidCode),
            ("tooManyConnections", BridgeError::TooManyConnections),
            ("unavailable", BridgeError::Unavailable),
            ("another", BridgeError::Unavailable),
        ] {
            let line = format!("{}\n", json!({ "error": error }));
            assert_eq!(pairing_error(&line).await, Some(expected), "{error}");
        }
        for line in [
            String::new(),
            valid.clone(),
            "\n".to_owned(),
            "secret\n".to_owned(),
            format!("{valid}\n{valid}\n"),
            format!("{valid}{}\n", " ".repeat(MAX_LINE_BYTES)),
            grant(&id_of('A'), 12345, &token()) + "\n",
            grant("a", 12345, &token()) + "\n",
            grant(&id_of('a'), 0, &token()) + "\n",
            grant(&id_of('a'), 65_536, &token()) + "\n",
            grant(&id_of('a'), 12345, "") + "\n",
        ] {
            let error = pairing_error(&line).await;
            assert_eq!(error, Some(BridgeError::Unavailable), "{line:?}");
        }
    });
}

/// The body of an answer of the service that the bridge takes.
fn valid_answer() -> String {
    let content = json!({ "projectId": "one" });
    json!({ "jsonrpc": "2.0", "id": 1, "result": { "structuredContent": content } }).to_string()
}

/// What a call gives when the service answers with `status` and `body`.
async fn call_with(status: &str, body: &str) -> Result<CallToolResult, BridgeError> {
    let (listener, port) = listen().await;
    let bridge = Bridge::new(CancellationToken::new()).expect("the client builds");
    let connection = connection_to(port);
    let service = async {
        let (stream, request) = next_request(&listener).await;
        respond(stream, status, body).await;
        request
    };
    let call = within(bridge.post(&connection, "get_project", Map::new()));
    let (answer, request) = tokio::join!(call, service);
    let request = request.to_lowercase();
    assert!(request.starts_with("post /mcp http/1.1\r\n"));
    assert!(request.contains(&format!("\r\nhost: 127.0.0.1:{port}\r\n")));
    assert!(request.contains(&format!("\r\nauthorization: bearer {}\r\n", token())));
    assert!(!request.contains("\r\norigin:"));
    answer
}

#[test]
fn an_answer_of_the_service_keeps_its_content_and_no_other_text() {
    block_on(async {
        for is_error in [false, true] {
            let content = json!({ "error": "staleProject", "message": "Call it again." });
            let body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "content": [{ "type": "text", "text": content.to_string() }],
                    "structuredContent": content,
                    "isError": is_error,
                },
            });
            let result = call_with("200 OK", &body.to_string()).await;
            let result = serde_json::to_value(result.expect("a result"));
            let result = result.expect("a result serializes");
            assert_eq!(result["isError"] == true, is_error);
            assert_eq!(result["structuredContent"], content);
            assert_eq!(content_of(&result), content);
        }

        let with_block = |block: Value| {
            let content = json!({ "projectId": "one" });
            let result = json!({ "content": [block], "structuredContent": content });
            json!({ "jsonrpc": "2.0", "id": 1, "result": result }).to_string()
        };
        // Only the known fields of a block come through.
        let block = json!({
            "type": "image", "data": "BQQA", "mimeType": "image/jpeg", "path": "secret",
        });
        let result = call_with("200 OK", &with_block(block)).await;
        let result = serde_json::to_value(result.expect("a result"));
        assert_eq!(
            result.expect("a result serializes")["content"][1],
            json!({ "type": "image", "data": "BQQA", "mimeType": "image/jpeg" })
        );
        for block in [
            json!({ "type": "image", "data": "BQQA", "mimeType": "text/html" }),
            json!({ "type": "audio", "data": "BQQA", "mimeType": "image/jpeg" }),
            json!({ "type": "image", "mimeType": "image/jpeg" }),
            json!({ "type": "resource_link", "uri": "file:///secret", "name": "secret" }),
            json!("secret"),
        ] {
            let answer = call_with("200 OK", &with_block(block)).await;
            assert_eq!(answer.err(), Some(BridgeError::RequestFailed));
        }

        let error = |code: i64| {
            let error = json!({ "code": code, "message": "secret" });
            json!({ "jsonrpc": "2.0", "id": 1, "error": error }).to_string()
        };
        let text_only = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "text", "text": "secret" }], "isError": true },
        })
        .to_string();
        for (status, body, expected) in [
            ("200 OK", error(-32602), BridgeError::InvalidArguments),
            (
                "400 Bad Request",
                error(-32602),
                BridgeError::InvalidArguments,
            ),
            ("200 OK", text_only, BridgeError::InvalidArguments),
            ("200 OK", error(-32600), BridgeError::RequestFailed),
            ("200 OK", "secret".to_owned(), BridgeError::RequestFailed),
            ("200 OK", "{}".to_owned(), BridgeError::RequestFailed),
            (
                "401 Unauthorized",
                String::new(),
                BridgeError::ConnectionNotFound,
            ),
            (
                "500 Internal Server Error",
                String::new(),
                BridgeError::RequestFailed,
            ),
            (
                "200 OK",
                " ".repeat(MAX_ANSWER_BYTES + 1),
                BridgeError::RequestFailed,
            ),
        ] {
            let answer = call_with(status, &body).await;
            assert_eq!(answer.err(), Some(expected), "{status}");
        }
    });
}

#[test]
fn a_redirect_is_a_failure_and_its_target_gets_nothing() {
    block_on(async {
        for status in ["302 Found", "307 Temporary Redirect"] {
            let (service, port) = listen().await;
            let (target, target_port) = listen().await;
            let bridge = Bridge::new(CancellationToken::new()).expect("the client builds");
            let connection = connection_to(port);
            let head = format!("{status}\r\nLocation: http://127.0.0.1:{target_port}{PATH}");
            let redirect = async {
                let (stream, _) = next_request(&service).await;
                // The body is valid, so only the status can make the call fail.
                respond(stream, &head, &valid_answer()).await;
            };
            let call = within(bridge.post(&connection, "get_project", Map::new()));
            let answer = tokio::select! {
                (answer, ()) = async { tokio::join!(call, redirect) } => answer,
                // The target never answers, so a bridge that follows always comes here.
                _ = target.accept() => panic!("the bridge follows {status}"),
            };
            assert_eq!(answer.err(), Some(BridgeError::RequestFailed), "{status}");
        }
    });
}

#[test]
fn a_call_over_the_limit_of_the_service_is_not_sent() {
    block_on(async {
        let bridge = Bridge::new(CancellationToken::new()).expect("the client builds");
        // A request to this port would fail in another way.
        let connection = connection_to(1);
        let query = json!("a".repeat(MAX_REQUEST_BYTES));
        let arguments = Map::from_iter([("query".to_owned(), query)]);
        let answer = bridge.post(&connection, "read_transcript", arguments).await;
        assert_eq!(answer.err(), Some(BridgeError::InvalidArguments));
    });
}
