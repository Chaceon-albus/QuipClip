//! The MCP bridge: this executable as an MCP server on its standard input and output.
//!
//! An AI client starts it with [`ARGUMENT`]. It runs without a window and also before QuipClip
//! does. It has no data of its own. The user copies a code from the AI window, the client gives it
//! to the tool `connect`, and the bridge gets the access to that one QuipClip.
//!
//! # A connection
//!
//! The code names the QuipClip that shows it. The bridge finds that one through `local`, sends the
//! code, and gets an ID, a port and a token. A client sees the ID alone. Each call needs it, so a
//! call never goes to another QuipClip than the client named.
//!
//! The local stream stays open for as long as the connection. Its end, from either side, ends the
//! connection, and an answer that is still on its way goes to nobody. The end of the standard input
//! ends all connections and the process.
//!
//! A client can cancel a call. The protocol then drops its answer but not its work, so the pairing
//! and the calls of the service watch the signal of their call. That signal also comes after each
//! answer, so a connection never depends on it.
//!
//! The bridge sends each call one time and never again. An action can have run in QuipClip although no
//! answer came, also when its connection ended in the meantime. Such a call has an error of its own,
//! `actionUnconfirmed`.
//!
//! # What stays inside
//!
//! No code, token, port or text of a system error goes into an answer or to the standard error. The
//! types that hold them have no `Debug`. The tools take their arguments as a plain map, because the
//! error of a typed argument can quote what the client sent.

use super::http::{MAX_REQUEST_BYTES, PATH};
use super::local;
use super::media;
use super::tools::{QuipClipTools, INSTRUCTIONS};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::StatusCode;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig, Tool};
use rmcp::service::RequestContext;
use rmcp::{tool, tool_handler, tool_router, ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{ready, Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_util::sync::CancellationToken;

/// The first argument that makes this executable the bridge.
pub const ARGUMENT: &str = "--mcp-stdio";

/// The version of the protocol that the bridge speaks to the service.
const SERVICE_PROTOCOL: &str = "2025-11-25";

/// The largest line of the pairing in each direction, with its end.
const MAX_LINE_BYTES: usize = 1024;

/// The time to find a QuipClip and to exchange the two lines with it.
const PAIRING_TIME: Duration = Duration::from_secs(5);

/// The time for one call of the service, which limits a connection to 30 seconds itself.
const CALL_TIME: Duration = Duration::from_secs(35);

/// The largest answer of the service. The page gives at most 1 MiB, and the answer has it twice: as
/// JSON and as a text with escapes. The files of an answer have at most 4 MiB (`media`), which are
/// less than 6 MiB in Base64.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// The time after the end of the input in which the protocol may end by itself.
const CLOSE_TIME: Duration = Duration::from_secs(1);

/// The most characters of the name of a client.
const MAX_CLIENT_CHARS: usize = 64;

const CONNECTION_ID: &str = "connectionId";

/// What a client reads first, in front of the text of the service.
const CONNECTION_INSTRUCTIONS: &str = "Each call needs a connection to one QuipClip. Call connect \
    with the code that the user copied from the AI window of QuipClip, and give the connectionId \
    of the answer to each other tool. Only list_connections needs none. A code works once and for \
    two minutes. When a connection has ended, ask the user for a new code. Do not use another \
    connection in its place, because it can be another project. If you do not know which \
    connection the user means, ask and do not guess. Keep a connection open after an answer, \
    because the user can ask for more. Call disconnect only when the user asks for it.";

/// Runs the bridge until its standard input ends, and gives the exit code of the process.
#[must_use]
pub fn run() -> i32 {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("mcp: the bridge did not start");
        return 1;
    };
    let (input, output) = rmcp::transport::stdio();
    let is_complete = runtime.block_on(serve(input, output));
    // A thread of the runtime can still wait for the standard input, and nothing ends that read.
    runtime.shutdown_background();
    if !is_complete {
        eprintln!("mcp: the bridge failed");
    }
    i32::from(!is_complete)
}

/// Serves one client until `input` ends. It gives false when the bridge failed before that.
async fn serve<R, W>(input: R, output: W) -> bool
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let end = CancellationToken::new();
    // Each way out of here ends the connections.
    let _guard = end.clone().drop_guard();
    let Ok(bridge) = Bridge::new(end.clone()) else {
        return false;
    };
    let input = Input {
        inner: input,
        end: end.clone(),
    };
    let protocol = async {
        match bridge.serve((input, output)).await {
            Ok(service) => service.waiting().await.is_ok(),
            Err(_) => false,
        }
    };
    let is_complete = tokio::select! {
        is_complete = protocol => is_complete,
        () = async {
            end.cancelled().await;
            tokio::time::sleep(CLOSE_TIME).await;
        } => true,
    };
    is_complete || end.is_cancelled()
}

/// An input that cancels `end` when it ends or fails. The protocol alone would first wait for the
/// calls that are under way.
struct Input<R> {
    inner: R,
    end: CancellationToken,
}

impl<R: AsyncRead + Unpin> AsyncRead for Input<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = ready!(Pin::new(&mut self.inner).poll_read(context, buffer));
        let is_at_end = buffer.filled().len() == before && buffer.remaining() > 0;
        if result.is_err() || is_at_end {
            self.end.cancel();
        }
        Poll::Ready(result)
    }
}

/// Why the bridge has no answer of the service. A refusal of the service itself keeps its own code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum BridgeError {
    /// The code has another form, or QuipClip did not take it.
    InvalidCode,
    TooManyConnections,
    /// No QuipClip answers to the code.
    Unavailable,
    InvalidConnectionId,
    /// This process has no such connection, or it has ended.
    ConnectionNotFound,
    /// The connection ended during a call, whose request can have come to QuipClip. The client of a
    /// read needs no other code for it.
    #[serde(rename = "connectionNotFound")]
    ConnectionLost,
    InvalidArguments,
    RequestFailed,
    /// [`Self::RequestFailed`] or [`Self::ConnectionLost`] for a tool that acts: QuipClip can have
    /// done the action.
    ActionUnconfirmed,
    /// The client cancelled the call, so the protocol does not send this answer.
    Cancelled,
}

impl BridgeError {
    fn message(self) -> &'static str {
        match self {
            Self::InvalidCode => {
                "QuipClip did not take the code. It is wrong, used or too old. Ask the user for a \
                 new code from the AI window of QuipClip."
            }
            Self::TooManyConnections => {
                "QuipClip has too many connections. Ask the user to end one in the AI window of \
                 QuipClip."
            }
            Self::Unavailable => {
                "No QuipClip answers to this code. Ask the user to open QuipClip, to turn on the \
                 access in the AI window and to copy a new code."
            }
            Self::InvalidConnectionId => {
                "Give the connectionId from the answer of connect. Call connect first if you have \
                 none."
            }
            Self::ConnectionNotFound | Self::ConnectionLost => {
                "This connection has ended or was never open. Ask the user for a new code and call \
                 connect. Do not use another connection in its place."
            }
            Self::InvalidArguments => {
                "The arguments are not valid. Compare them with the input schema of the tool."
            }
            Self::RequestFailed => "QuipClip gave no valid answer. Try again.",
            Self::ActionUnconfirmed => {
                "QuipClip gave no valid answer, and the action can still have run. Call get_project \
                 to see the state before you ask for it again. If the connection has ended, first \
                 ask the user for a new code and call connect."
            }
            Self::Cancelled => "The client cancelled the call.",
        }
    }
}

/// The result of a tool of the bridge itself.
fn result_of(answer: Result<Value, BridgeError>) -> CallToolResult {
    match answer {
        Ok(value) => CallToolResult::structured(value),
        Err(error) => CallToolResult::structured_error(json!({
            "error": error,
            "message": error.message(),
        })),
    }
}

/// What QuipClip gives for a code.
#[derive(Deserialize)]
struct Grant {
    id: String,
    port: u16,
    token: String,
}

impl Grant {
    fn is_valid(&self) -> bool {
        is_lower_hex(&self.id, 32) && is_lower_hex(&self.token, 64) && self.port != 0
    }
}

/// The one line that QuipClip sends.
#[derive(Deserialize)]
#[serde(untagged)]
enum Reply {
    Granted(Grant),
    Refused { error: String },
}

/// The access to one QuipClip. The local stream is in the task of [`Bridge::hold`].
struct Connection {
    port: u16,
    token: String,
    connected_at_ms: u64,
    end: CancellationToken,
}

type Connections = Mutex<HashMap<String, Arc<Connection>>>;

fn lock(connections: &Connections) -> MutexGuard<'_, HashMap<String, Arc<Connection>>> {
    connections.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The answer of the service to a call, as far as the bridge reads it.
#[derive(Deserialize)]
struct ServiceAnswer {
    result: Option<ServiceResult>,
    error: Option<ServiceError>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceResult {
    #[serde(default)]
    content: Vec<Value>,
    structured_content: Option<Value>,
    is_error: Option<bool>,
}

#[derive(Deserialize)]
struct ServiceError {
    code: i64,
}

impl ServiceAnswer {
    /// The same JSON as structured content and as a text, and the files after it, as the service
    /// gives them. The texts of other errors stay here, because they can quote the arguments.
    fn into_result(self) -> Result<CallToolResult, BridgeError> {
        /// The code of JSON-RPC for arguments that a method does not take.
        const INVALID_PARAMS: i64 = -32602;

        match (self.result, self.error) {
            (Some(result), None) => match (result.structured_content, result.is_error) {
                (Some(content @ Value::Object(_)), Some(true)) => {
                    Ok(CallToolResult::structured_error(content))
                }
                (Some(content @ Value::Object(_)), _) => {
                    let mut answer = CallToolResult::structured(content);
                    for block in result.content {
                        media::copy_block(&mut answer, block).ok_or(BridgeError::RequestFailed)?;
                    }
                    Ok(answer)
                }
                // The refusals of the tools have a content. This one is of the protocol, which did
                // not call the tool.
                (None, Some(true)) => Err(BridgeError::InvalidArguments),
                _ => Err(BridgeError::RequestFailed),
            },
            (None, Some(error)) if error.code == INVALID_PARAMS => {
                Err(BridgeError::InvalidArguments)
            }
            _ => Err(BridgeError::RequestFailed),
        }
    }
}

/// The tools of the bridge, with the connections of this process.
#[derive(Clone)]
struct Bridge {
    connections: Arc<Connections>,
    http: reqwest::Client,
    end: CancellationToken,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl Bridge {
    /// A bridge whose connections end with `end`.
    fn new(end: CancellationToken) -> reqwest::Result<Self> {
        let mut tool_router = Self::tool_router();
        for tool in Self::definitions(&tool_router) {
            if let Some(route) = tool_router.map.get_mut(&*tool.name) {
                route.attr = tool;
            }
        }
        Ok(Self {
            connections: Arc::default(),
            // The token goes to the loopback address alone: through no proxy and to no address that
            // an answer names.
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                // The client can send a request again when a connection from its pool was closed. With
                // no pool, each call has a new connection and goes out once.
                .pool_max_idle_per_host(0)
                .timeout(CALL_TIME)
                .build()?,
            end,
            tool_router,
        })
    }

    #[tool(
        name = "connect",
        description = "Connects to the QuipClip that shows the code. The user copies the code from \
                       the AI window of QuipClip. It works once and for two minutes. The answer \
                       has the connectionId that each other tool needs. It gives access to the \
                       project of that QuipClip alone, with what the user allowed there: \
                       get_status tells which groups of tools work.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn connect(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        // The name is what the client says about itself, in this call or at its start. QuipClip
        // only shows it.
        let client = context
            .client_info()
            .map(|info| label(&info.name))
            .unwrap_or_default();
        let answer = self.open(&arguments, &client, &context.ct).await;
        Ok(result_of(answer))
    }

    #[tool(
        name = "disconnect",
        description = "Ends a connection and its access to QuipClip. disconnected is false when \
                       the connection had ended already.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn disconnect(
        &self,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = only_connection_id(arguments)
            .map(|id| json!({ "disconnected": self.close(&id), CONNECTION_ID: id }));
        Ok(result_of(answer))
    }

    #[tool(
        name = "list_connections",
        description = "Lists the open connections of this client, the oldest first. It does not \
                       list the connections of other clients.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_connections(&self) -> Result<CallToolResult, ErrorData> {
        let mut open: Vec<(u64, String)> = lock(&self.connections)
            .iter()
            .map(|(id, connection)| (connection.connected_at_ms, id.clone()))
            .collect();
        open.sort_unstable();
        let list: Vec<Value> = open
            .into_iter()
            .map(|(at, id)| json!({ CONNECTION_ID: id, "connectedAtMs": at }))
            .collect();
        Ok(result_of(Ok(json!({ "connections": list }))))
    }

    #[tool(
        name = "get_connection_status",
        description = "Reports whether a connection is open. A connection that has ended never \
                       opens again.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_connection_status(
        &self,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = only_connection_id(arguments).map(|id| {
            let at = self.find(&id).ok().map(|open| open.connected_at_ms);
            json!({ CONNECTION_ID: id, "connected": at.is_some(), "connectedAtMs": at })
        });
        Ok(result_of(answer))
    }

    // The tools of the service. `new` gives them its definitions.

    #[tool(name = "get_status")]
    async fn get_status(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut result = self.forward("get_status", arguments, &cancel).await;
        // This tool has an output schema. Some clients also compare the content of an error with it,
        // so an error is a text only.
        if result.is_error == Some(true) {
            result.structured_content = None;
        }
        Ok(result)
    }

    #[tool(name = "get_project")]
    async fn get_project(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("get_project", arguments, &cancel).await)
    }

    #[tool(name = "read_transcript")]
    async fn read_transcript(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("read_transcript", arguments, &cancel).await)
    }

    #[tool(name = "get_waveform")]
    async fn get_waveform(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("get_waveform", arguments, &cancel).await)
    }

    #[tool(name = "get_frame")]
    async fn get_frame(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("get_frame", arguments, &cancel).await)
    }

    #[tool(name = "sample_frames")]
    async fn sample_frames(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("sample_frames", arguments, &cancel).await)
    }

    #[tool(name = "read_audio")]
    async fn read_audio(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("read_audio", arguments, &cancel).await)
    }

    #[tool(name = "control_playback")]
    async fn control_playback(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("control_playback", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "select_segment")]
    async fn select_segment(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("select_segment", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "edit_segment")]
    async fn edit_segment(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("edit_segment", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "open_export")]
    async fn open_export(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("open_export", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "list_files")]
    async fn list_files(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("list_files", arguments, &cancel).await)
    }

    #[tool(name = "import_media")]
    async fn import_media(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("import_media", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "open_project")]
    async fn open_project(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("open_project", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "save_project")]
    async fn save_project(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("save_project", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "start_transcription")]
    async fn start_transcription(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("start_transcription", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "list_export_presets")]
    async fn list_export_presets(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward("list_export_presets", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "start_export")]
    async fn start_export(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("start_export", arguments, &cancel);
        Ok(answer.await)
    }

    #[tool(name = "get_job")]
    async fn get_job(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(self.forward("get_job", arguments, &cancel).await)
    }

    #[tool(name = "cancel_job")]
    async fn cancel_job(
        &self,
        cancel: CancellationToken,
        Parameters(arguments): Parameters<Map<String, Value>>,
    ) -> Result<CallToolResult, ErrorData> {
        let answer = self.forward_action("cancel_job", arguments, &cancel);
        Ok(answer.await)
    }
}

impl Bridge {
    /// The tools whose definitions the macro cannot give: the tools of the service with the
    /// connection beside their own arguments, and the tools of `router` that take one argument.
    fn definitions(router: &ToolRouter<Self>) -> Vec<Tool> {
        let code = json!({
            "type": "string",
            "description": "The code from the AI window of QuipClip, such as QC-K7MX-8256-3941.",
        });
        let own = [
            ("connect", "code", code),
            ("disconnect", CONNECTION_ID, connection_id_schema()),
            (
                "get_connection_status",
                CONNECTION_ID,
                connection_id_schema(),
            ),
        ];
        let own = own.into_iter().filter_map(|(tool, argument, schema)| {
            let mut tool = router.map.get(tool)?.attr.clone();
            tool.input_schema = Arc::new(schema_with_one(argument, schema));
            Some(tool)
        });
        let service = QuipClipTools::definitions().map(with_connection_id);
        own.chain(service).collect()
    }

    /// Opens a connection with the code in `arguments`. After `cancel` it opens none: the end of the
    /// stream also ends an access that QuipClip gave in the meantime.
    async fn open(
        &self,
        arguments: &Map<String, Value>,
        client: &str,
        cancel: &CancellationToken,
    ) -> Result<Value, BridgeError> {
        let code = match arguments.get("code") {
            Some(Value::String(code)) if arguments.len() == 1 => code,
            _ => return Err(BridgeError::InvalidArguments),
        };
        let instance = instance_of(code).ok_or(BridgeError::InvalidCode)?;
        let pairing = async {
            // The reason can name a path of the system, and a client can do nothing with it.
            let mut stream = local::connect(instance)
                .await
                .map_err(|_| BridgeError::Unavailable)?;
            let grant = pair(&mut stream, code, client).await?;
            Ok::<_, BridgeError>((grant, stream))
        };
        let (grant, stream) = tokio::select! {
            biased;
            () = self.end.cancelled() => return Err(BridgeError::Unavailable),
            () = cancel.cancelled() => return Err(BridgeError::Cancelled),
            paired = tokio::time::timeout(PAIRING_TIME, pairing) => {
                paired.unwrap_or(Err(BridgeError::Unavailable))?
            }
        };
        self.hold(grant, stream)
    }

    /// Keeps the connection of `grant` until `stream` ends or gives anything, or until something
    /// ends the connection here. Then it closes the stream, which ends the access in QuipClip.
    fn hold<S>(&self, grant: Grant, mut stream: S) -> Result<Value, BridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let Grant { id, port, token } = grant;
        let end = self.end.child_token();
        let connection = Connection {
            port,
            token,
            connected_at_ms: now_ms(),
            end: end.clone(),
        };
        let answer = json!({ CONNECTION_ID: id, "connectedAtMs": connection.connected_at_ms });
        {
            let mut connections = lock(&self.connections);
            // QuipClip never gives an ID twice, and a connection must not change its target.
            if connections.contains_key(&id) {
                return Err(BridgeError::Unavailable);
            }
            connections.insert(id.clone(), Arc::new(connection));
        }
        let connections = Arc::clone(&self.connections);
        tokio::spawn(async move {
            let mut byte = [0];
            tokio::select! {
                () = end.cancelled() => {}
                _ = stream.read(&mut byte) => {}
            }
            end.cancel();
            lock(&connections).remove(&id);
        });
        Ok(answer)
    }

    fn find(&self, id: &str) -> Result<Arc<Connection>, BridgeError> {
        lock(&self.connections)
            .get(id)
            .filter(|connection| !connection.end.is_cancelled())
            .cloned()
            .ok_or(BridgeError::ConnectionNotFound)
    }

    /// Ends a connection and each call that uses it. It gives false when there is none.
    fn close(&self, id: &str) -> bool {
        let connection = lock(&self.connections).remove(id);
        connection.is_some_and(|connection| {
            let was_open = !connection.end.is_cancelled();
            connection.end.cancel();
            was_open
        })
    }

    /// Calls `tool` of the QuipClip that `arguments` names, with the other arguments.
    async fn forward(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> CallToolResult {
        self.call(tool, arguments, cancel)
            .await
            .unwrap_or_else(|error| result_of(Err(error)))
    }

    /// [`Bridge::forward`] for a tool that acts. A failure of the request and an end of the connection
    /// during the call do not tell whether the action ran, so the client must not simply try again.
    async fn forward_action(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> CallToolResult {
        self.call(tool, arguments, cancel)
            .await
            .unwrap_or_else(|error| {
                result_of(Err(match error {
                    BridgeError::RequestFailed | BridgeError::ConnectionLost => {
                        BridgeError::ActionUnconfirmed
                    }
                    error => error,
                }))
            })
    }

    /// As [`Bridge::forward`]. `cancel` ends the request and leaves the connection open.
    async fn call(
        &self,
        tool: &str,
        mut arguments: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<CallToolResult, BridgeError> {
        let id = take_connection_id(&mut arguments)?;
        let connection = self.find(&id)?;
        let answer = tokio::select! {
            biased;
            () = connection.end.cancelled() => Err(BridgeError::ConnectionLost),
            () = cancel.cancelled() => Err(BridgeError::Cancelled),
            answer = self.post(&connection, tool, arguments) => answer,
        };
        // QuipClip no longer takes the token, so it did nothing and the connection is of no use.
        if matches!(answer, Err(BridgeError::ConnectionNotFound)) {
            self.close(&id);
            return answer;
        }
        // An answer that comes with the end of the connection goes to nobody.
        if connection.end.is_cancelled() {
            return Err(BridgeError::ConnectionLost);
        }
        answer
    }

    /// Sends one call to the service of `connection`, which has no sessions of its own.
    async fn post(
        &self,
        connection: &Connection,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<CallToolResult, BridgeError> {
        let message = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        })
        .to_string();
        if message.len() > MAX_REQUEST_BYTES {
            return Err(BridgeError::InvalidArguments);
        }
        // An error of the request names its address, so its text stays here.
        let mut response = self
            .http
            .post(format!("http://127.0.0.1:{}{PATH}", connection.port))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", SERVICE_PROTOCOL)
            .bearer_auth(&connection.token)
            .body(message)
            .send()
            .await
            .map_err(|_| BridgeError::RequestFailed)?;
        match response.status() {
            // The protocol can give its own errors with the second one.
            StatusCode::OK | StatusCode::BAD_REQUEST => {}
            StatusCode::UNAUTHORIZED => return Err(BridgeError::ConnectionNotFound),
            _ => return Err(BridgeError::RequestFailed),
        }
        let mut body = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|_| BridgeError::RequestFailed)?
        {
            if body.len() + part.len() > MAX_ANSWER_BYTES {
                return Err(BridgeError::RequestFailed);
            }
            body.extend_from_slice(&part);
        }
        serde_json::from_slice::<ServiceAnswer>(&body)
            .map_err(|_| BridgeError::RequestFailed)?
            .into_result()
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Bridge {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("quipclip", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!("{CONNECTION_INSTRUCTIONS}\n{INSTRUCTIONS}"))
    }
}

/// Sends the code and reads the grant. QuipClip then keeps the stream open and sends nothing more.
async fn pair<S>(stream: &mut S, code: &str, client: &str) -> Result<Grant, BridgeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let line = format!("{}\n", json!({ "code": code, "client": client }));
    stream
        .write_all(line.as_bytes())
        .await
        .map_err(|_| BridgeError::Unavailable)?;
    stream.flush().await.map_err(|_| BridgeError::Unavailable)?;
    let line = read_line(stream).await.ok_or(BridgeError::Unavailable)?;
    match serde_json::from_slice(&line) {
        Ok(Reply::Granted(grant)) if grant.is_valid() => Ok(grant),
        Ok(Reply::Refused { error }) => Err(match error.as_str() {
            "invalidCode" => BridgeError::InvalidCode,
            "tooManyConnections" => BridgeError::TooManyConnections,
            _ => BridgeError::Unavailable,
        }),
        _ => Err(BridgeError::Unavailable),
    }
}

/// One line without its end. It gives none when the stream ends first, when the line is too long
/// or when anything follows it.
async fn read_line(stream: &mut (impl AsyncRead + Unpin)) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut buffer = [0; MAX_LINE_BYTES];
    while line.len() < MAX_LINE_BYTES {
        let free = MAX_LINE_BYTES - line.len();
        let count = stream.read(&mut buffer[..free]).await.ok()?;
        if count == 0 {
            return None;
        }
        line.extend_from_slice(&buffer[..count]);
        if let Some(end) = line.iter().position(|byte| *byte == b'\n') {
            let is_alone = end + 1 == line.len();
            line.truncate(end);
            return is_alone.then_some(line);
        }
    }
    None
}

/// The part of a code that names a QuipClip, or none when the code does not have the one form of
/// `QC-K7MX-8256-3941`: a name and eight digits. The name has no I, O, 0 and 1.
fn instance_of(code: &str) -> Option<&str> {
    let mut groups = code.strip_prefix("QC-")?.split('-');
    let instance = groups.next().filter(|group| {
        group.len() == 4
            && group
                .bytes()
                .all(|byte| matches!(byte, b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z' | b'2'..=b'9'))
    })?;
    for _ in 0..2 {
        groups
            .next()
            .filter(|group| group.len() == 4 && group.bytes().all(|byte| byte.is_ascii_digit()))?;
    }
    groups.next().is_none().then_some(instance)
}

fn is_lower_hex(text: &str, length: usize) -> bool {
    text.len() == length
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The name of a client as one short line. With it, the line of the pairing stays under its limit.
fn label(name: &str) -> String {
    let printable = name.chars().filter(|character| !character.is_control());
    let short: String = printable.take(MAX_CLIENT_CHARS).collect();
    short.trim().to_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| u64::try_from(time.as_millis()).ok())
        .unwrap_or_default()
}

/// Takes the connection out of the arguments, because the service does not know it.
fn take_connection_id(arguments: &mut Map<String, Value>) -> Result<String, BridgeError> {
    match arguments.remove(CONNECTION_ID) {
        Some(Value::String(id)) if is_lower_hex(&id, 32) => Ok(id),
        _ => Err(BridgeError::InvalidConnectionId),
    }
}

/// The connection of a tool that takes no other argument.
fn only_connection_id(mut arguments: Map<String, Value>) -> Result<String, BridgeError> {
    let id = take_connection_id(&mut arguments)?;
    if arguments.is_empty() {
        Ok(id)
    } else {
        Err(BridgeError::InvalidArguments)
    }
}

fn connection_id_schema() -> Value {
    json!({
        "type": "string",
        "pattern": "^[0-9a-f]{32}$",
        "description": "The connectionId from connect.",
    })
}

/// The schema of a tool with one argument, which it needs.
fn schema_with_one(argument: &str, schema: Value) -> Map<String, Value> {
    Map::from_iter([
        ("type".to_owned(), json!("object")),
        ("properties".to_owned(), json!({ argument: schema })),
        ("required".to_owned(), json!([argument])),
        ("additionalProperties".to_owned(), json!(false)),
    ])
}

/// A tool of the service that also needs a connection. The rest of its definition stays the same.
fn with_connection_id(mut tool: Tool) -> Tool {
    let mut schema = tool.input_schema.as_ref().clone();
    let properties = schema.entry("properties").or_insert_with(|| json!({}));
    if let Some(properties) = properties.as_object_mut() {
        properties.insert(CONNECTION_ID.to_owned(), connection_id_schema());
    }
    let required = schema.entry("required").or_insert_with(|| json!([]));
    if let Some(required) = required.as_array_mut() {
        required.push(json!(CONNECTION_ID));
    }
    tool.input_schema = Arc::new(schema);
    tool
}

#[cfg(test)]
mod tests;
