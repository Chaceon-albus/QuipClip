//! The reads and the actions of the tools. The main window owns the project, so each of them asks its
//! page.
//!
//! An action changes something, so its request has a [`Gate`] that a read does not need. The page gets
//! it one time at most, and only while its client still has the access and waits for the answer. Nothing
//! here asks again. After the page took the request, nothing can call it back.

use super::access::Access;
use super::action::{ActionCall, ActionError, ActionTool, Outcome};
use super::decode::{self, Failure, Output, ProcessSlot, RecentRecording, Request, Source};
use super::media::{Decoder, MediaError};
use super::pairing::{millis, unix_time_ms};
use super::paths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// The event that tells the main window to take a request. Its payload is a [`ReadEvent`]. The
/// frontend holds the same name.
pub const READ_EVENT: &str = "mcp:read";

/// The reads of a client. `current_project` and `resolve_media` are not among them, because only this
/// file asks for them. The answer to the second one has the path of a file. The actions are not among
/// them either, because each one needs a permission ([`ProjectGrant::act`] and
/// [`ProjectGrant::workflow_request`]).
const READ_TOOLS: [&str; 3] = ["get_project", "read_transcript", "get_waveform"];

/// The requests that can wait at a time.
const MAX_WAITING: usize = 8;

/// The time in which the main window must answer.
const TIME_LIMIT: Duration = Duration::from_secs(4);

/// The largest answer as JSON. A usual page is far below it. A client can ask for a smaller page.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// Why a read or a grant failed. No code carries a text of the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProjectError {
    InvalidRequest,
    /// The request names a project or a revision that is not the current one.
    StaleProject,
    ClipNotFound,
    TranscriptUnavailable,
    NoAudio,
    WaveformUnavailable,
    WaveformNotReady,
    WaveformFailed,
    RangeOutOfBounds,
    ReaderDisposed,
    // The main window cannot send the codes from here on.
    /// The project of the grant is gone, so no later read of this grant can succeed.
    #[serde(skip_deserializing)]
    ProjectChanged,
    #[serde(skip_deserializing)]
    Busy,
    #[serde(skip_deserializing)]
    Timeout,
    /// The request could not go to the main window.
    #[serde(skip_deserializing)]
    Unavailable,
    #[serde(skip_deserializing)]
    InvalidResponse,
    #[serde(skip_deserializing)]
    TooLarge,
}

impl ProjectError {
    /// The text for a client, which can show it to its model.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => "The arguments are not valid.",
            Self::StaleProject => {
                "The project ID or the revision is not the current one. Call get_project without a \
                 project ID and a revision to read both again."
            }
            Self::ProjectChanged => {
                "The project that the user gave access to is no longer open in QuipClip. Ask the \
                 user to turn the access off and on again for the current project."
            }
            Self::ClipNotFound => "The project has no clip with this ID.",
            Self::TranscriptUnavailable => "The audio of this clip has no subtitles.",
            Self::NoAudio => "This clip has no audio.",
            Self::WaveformUnavailable => "QuipClip has no waveform of this clip.",
            Self::WaveformNotReady => "QuipClip is still making this waveform. Try again later.",
            Self::WaveformFailed => "QuipClip could not make the waveform of this clip.",
            Self::RangeOutOfBounds => "The range starts at or after the end of the audio.",
            Self::ReaderDisposed | Self::Unavailable => "QuipClip cannot read the project now.",
            Self::Busy => "Too many requests are waiting. Try again later.",
            Self::Timeout => "QuipClip did not answer in time. Try again later.",
            Self::InvalidResponse => "QuipClip could not give a valid result.",
            Self::TooLarge => "The result is too large. Ask for a smaller page.",
        }
    }
}

/// The payload of [`READ_EVENT`]. A listener in any window can hear an event for the main window (ADR
/// 038), and a request can have a text of the client. So the event has only the ID, and the main
/// window gets the request with [`ProjectRequests::take`].
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReadEvent {
    pub(crate) id: String,
}

/// The project and the revision that a result describes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    project_id: String,
    revision: u64,
}

/// One clip in one revision of a project, as a client names it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClipVersion {
    pub(super) project_id: String,
    pub(super) revision: u64,
    pub(super) clip_id: String,
}

/// Until when the main window may take the request of an action.
///
/// The call that waits for the answer ends for the same reasons, but only when its task runs again.
/// [`ProjectRequests::take`] asks the gate itself, so it does not depend on that.
struct Gate {
    /// The access of the client. A stop, a rotation and a revoke end it.
    access: Arc<Access>,
    /// Comes when the connection of the client closes.
    closed: CancellationToken,
    /// The end of the wait for the answer.
    deadline: Instant,
    /// The same end by the clock of the system, which the page can read. That clock also runs while
    /// the computer sleeps, and a user can change it, so the gate looks at both.
    expires_at_ms: u64,
}

impl Gate {
    fn new(access: &Arc<Access>, closed: &CancellationToken, time_limit: Duration) -> Self {
        // The order matters: the time for the page must not be later than the end of the wait.
        let expires_at_ms = unix_time_ms().saturating_add(millis(time_limit));
        let deadline = Instant::now() + time_limit;
        Self {
            access: Arc::clone(access),
            closed: closed.clone(),
            deadline,
            expires_at_ms,
        }
    }

    fn is_open(&self) -> bool {
        !self.access.has_ended()
            && !self.closed.is_cancelled()
            && Instant::now() < self.deadline
            && unix_time_ms() < self.expires_at_ms
    }
}

/// A request that has no answer yet.
struct Pending {
    /// The request, until the main window takes it.
    request: Option<Value>,
    /// Only an action has one.
    gate: Option<Gate>,
    sender: oneshot::Sender<Value>,
}

/// The requests that wait, by their ID.
type Waiting = HashMap<String, Pending>;

/// Locks the requests. A panic cannot leave them half changed, so a poisoned lock is still good.
fn lock(waiting: &Mutex<Waiting>) -> MutexGuard<'_, Waiting> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The caller of a request that waits. Its drop forgets the request, also when the caller is
/// cancelled.
struct Waiter {
    waiting: Arc<Mutex<Waiting>>,
    id: String,
    answer: oneshot::Receiver<Value>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        lock(&self.waiting).remove(&self.id);
    }
}

/// The requests to the main window. The clones share them.
#[derive(Clone)]
pub(crate) struct ProjectRequests {
    emit: Arc<dyn Fn(ReadEvent) -> bool + Send + Sync>,
    waiting: Arc<Mutex<Waiting>>,
    time_limit: Duration,
    /// It is here because there is one of it in a process, also after a new start of the service.
    decoder: Decoder,
    /// The process of `decoder`, for [`Self::close_for_exit`].
    process: Arc<ProcessSlot>,
}

impl Default for ProjectRequests {
    /// Requests with no main window: each one fails with `unavailable`.
    fn default() -> Self {
        Self::new(|_| false)
    }
}

impl ProjectRequests {
    /// `emit` sends the event of a request to the main window, and answers whether it could send it.
    /// It runs with no lock. These requests have no decoder, so each read of media fails.
    pub(crate) fn new(emit: impl Fn(ReadEvent) -> bool + Send + Sync + 'static) -> Self {
        Self {
            emit: Arc::new(emit),
            waiting: Arc::default(),
            time_limit: TIME_LIMIT,
            decoder: Decoder::new(|_, _, _| Err(Failure::Unavailable)),
            process: Arc::default(),
        }
    }

    pub(super) fn with_decoder(self, decoder: Decoder) -> Self {
        Self { decoder, ..self }
    }

    /// Decodes with FFmpeg, which the decoder finds with the settings in the directory `app_data`.
    fn with_ffmpeg(self, app_data: Option<PathBuf>) -> Self {
        let process = Arc::clone(&self.process);
        let decoder =
            Decoder::with_recent(move |source, request, recent, cancel| match &app_data {
                Some(app_data) => {
                    decode::decode(app_data, source, request, recent, cancel, &process)
                }
                None => Err(Failure::Unavailable),
            });
        self.with_decoder(decoder)
    }

    pub(crate) fn for_app<R: Runtime>(app: &AppHandle<R>) -> Self {
        let app_data = app.path().app_data_dir().ok();
        let app = app.clone();
        Self::new(move |event| {
            app.emit_to(crate::MAIN_WINDOW_LABEL, READ_EVENT, event)
                .is_ok()
        })
        .with_ffmpeg(app_data)
    }

    /// Kills the process of the decoder and refuses each later one, for all clones and for good. It
    /// does not wait for the end of the process ([`ProcessSlot::close`]).
    pub(super) fn close_for_exit(&self) {
        self.process.close();
    }

    /// Gives access to the project that is open now, and to no later one. The access has only the reads
    /// of the project, until [`ProjectGrant::with_permissions`] adds more.
    pub(crate) async fn grant(&self) -> Result<ProjectGrant, ProjectError> {
        let (version, _) = self.ask(json!({ "tool": "current_project" })).await?;
        if version.project_id.is_empty() {
            return Err(ProjectError::InvalidResponse);
        }
        Ok(ProjectGrant {
            requests: self.clone(),
            project_id: version.project_id.into(),
            permissions: McpPermissions::default(),
            folders: Arc::default(),
            recent: Arc::default(),
        })
    }

    /// Gives the request `id` to the main window, once. It gives none when no such request waits, and
    /// when the gate of an action is closed. Only the page of the main window may reach this.
    pub(crate) fn take(&self, id: &str) -> Option<Value> {
        let mut waiting = lock(&self.waiting);
        let pending = waiting.get_mut(id)?;
        let request = pending.request.take()?;
        if pending.gate.as_ref().is_none_or(Gate::is_open) {
            return Some(request);
        }
        // A closed gate never opens again. The drop tells the caller, if one still waits.
        let refused = waiting.remove(id);
        drop(waiting);
        drop(refused);
        None
    }

    /// Ends the request `id` with the result of the main window. It gives false when no such request
    /// waits. It also gives false before the main window took the request, which then still waits.
    /// Only the page of the main window may reach this.
    pub(crate) fn answer(&self, id: &str, result: Value) -> bool {
        let mut waiting = lock(&self.waiting);
        if waiting.get(id).is_none_or(|read| read.request.is_some()) {
            return false;
        }
        let read = waiting.remove(id);
        drop(waiting);
        read.is_some_and(|read| read.sender.send(result).is_ok())
    }

    fn begin(&self, request: Value, gate: Option<Gate>) -> Result<Waiter, ProjectError> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| ProjectError::Unavailable)?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let (sender, answer) = oneshot::channel();
        let mut waiting = lock(&self.waiting);
        if waiting.len() >= MAX_WAITING {
            return Err(ProjectError::Busy);
        }
        let pending = Pending {
            request: Some(request),
            gate,
            sender,
        };
        waiting.insert(id.clone(), pending);
        drop(waiting);
        Ok(Waiter {
            waiting: Arc::clone(&self.waiting),
            id,
            answer,
        })
    }

    /// Asks the main window for an action, one time, and gives its answer with no check. The end of this
    /// future takes a request back that the main window did not take yet.
    async fn ask_for_action(&self, request: Value, gate: Gate) -> Result<Value, ActionError> {
        let deadline = gate.deadline;
        let mut waiter = self
            .begin(request, Some(gate))
            .map_err(|error| match error {
                ProjectError::Busy => ActionError::Busy,
                _ => ActionError::Unavailable,
            })?;
        let id = waiter.id.clone();
        if !(self.emit)(ReadEvent { id }) {
            return Err(ActionError::Unavailable);
        }
        match tokio::time::timeout_at(deadline, &mut waiter.answer).await {
            Ok(Ok(answer)) => Ok(answer),
            // The time is over, or `take` found the gate closed.
            Ok(Err(_)) | Err(_) => Err(ActionError::Timeout),
        }
    }

    async fn ask(&self, request: Value) -> Result<(Version, Value), ProjectError> {
        let mut waiter = self.begin(request, None)?;
        let id = waiter.id.clone();
        if !(self.emit)(ReadEvent { id }) {
            return Err(ProjectError::Unavailable);
        }
        let result = tokio::time::timeout(self.time_limit, &mut waiter.answer)
            .await
            .map_err(|_| ProjectError::Timeout)?
            .map_err(|_| ProjectError::Unavailable)?;
        let value = value_of(result)?;
        let version = Version::deserialize(&value).map_err(|_| ProjectError::InvalidResponse)?;
        Ok((version, value))
    }
}

/// The value of a result of the main window. A refusal that is not a known code tells nothing about
/// its content.
fn value_of(result: Value) -> Result<Value, ProjectError> {
    if result.to_string().len() > MAX_ANSWER_BYTES {
        return Err(ProjectError::TooLarge);
    }
    let Value::Object(mut result) = result else {
        return Err(ProjectError::InvalidResponse);
    };
    match result.get("ok") {
        Some(Value::Bool(true)) => result.remove("value").ok_or(ProjectError::InvalidResponse),
        Some(Value::Bool(false)) => Err(result
            .remove("error")
            .and_then(|error| serde_json::from_value(error).ok())
            .unwrap_or(ProjectError::InvalidResponse)),
        _ => Err(ProjectError::InvalidResponse),
    }
}

/// What the user allowed at a start beside the reads of the project. Each permission is independent of
/// the other ones and off by default. They are for all clients of the service, and only a new start
/// can change them.
///
/// The windows read these names in the status, where a permission that is off is absent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpPermissions {
    /// The pictures and the sound of the media.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub media: bool,
    /// The playback and the selection of a segment.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub control: bool,
    /// The edits of the segments.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edit: bool,
    /// The open of the export panel, where only the user can start an export.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub export: bool,
    /// The list of the files in the input folder, the import of media and the open of a project there.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
    /// The save of a copy of the project in the output folder.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub save: bool,
    /// The start of a speech recognition.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recognize: bool,
    /// The start of an export into the output folder, with no confirmation of the user.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub render: bool,
}

/// The folders that the user chose for one start, as the AI window sent them.
///
/// The path of a folder is private: no status, event, error or log has it. So neither this type nor
/// [`Folders`] has a `Debug`.
#[derive(Default)]
pub struct McpFolders {
    /// For [`McpPermissions::files`].
    pub input: Option<String>,
    /// For [`McpPermissions::save`] and [`McpPermissions::render`].
    pub output: Option<String>,
}

/// The folders of a service that runs. Each one is there only with a permission that uses it.
#[derive(Default)]
pub(super) struct Folders {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
}

impl Folders {
    /// Finds the folders that `permissions` need. It gives `None` when one of them is not named or is
    /// no folder that QuipClip can use. This touches the file system.
    pub(super) fn open(permissions: McpPermissions, named: &McpFolders) -> Option<Self> {
        let input = if permissions.files {
            Some(paths::folder(named.input.as_deref()?)?)
        } else {
            None
        };
        let output = if permissions.save || permissions.render {
            Some(paths::folder(named.output.as_deref()?)?)
        } else {
            None
        };
        Some(Self { input, output })
    }
}

/// The access to one project. A clone gives access to the same one.
#[derive(Clone)]
pub(crate) struct ProjectGrant {
    requests: ProjectRequests,
    project_id: Arc<str>,
    permissions: McpPermissions,
    folders: Arc<Folders>,
    /// What the decoder knows about the last FLV that this grant read. It is here and not beside the
    /// decoder, which stays after the end of the service, so it ends with the last clone.
    recent: Arc<RecentRecording>,
}

impl ProjectGrant {
    pub(super) fn with_permissions(self, permissions: McpPermissions) -> Self {
        Self {
            permissions,
            ..self
        }
    }

    pub(super) fn with_folders(self, folders: Folders) -> Self {
        Self {
            folders: Arc::new(folders),
            ..self
        }
    }

    pub(super) fn permissions(&self) -> McpPermissions {
        self.permissions
    }

    /// The folder that a client can read, or `None` without the permission for it.
    pub(super) fn input_folder(&self) -> Option<&Path> {
        self.folders.input.as_deref()
    }

    /// The folder that a client can write to, or `None` without a permission for it.
    pub(super) fn output_folder(&self) -> Option<&Path> {
        self.folders.output.as_deref()
    }

    /// Whether `id` is the project of this grant.
    pub(super) fn owns_project(&self, id: &str) -> bool {
        *self.project_id == *id
    }

    /// Asks the main window to do the action of `tool` with the `arguments` of the client that has
    /// `access`. `closed` comes when the connection of that client closes.
    ///
    /// Only a call with the permission and with valid arguments for the project of this grant comes to
    /// the main window. An error after the main window took the request does not tell whether the
    /// action ran, so a client must look at the project before it asks again.
    pub(super) async fn act(
        &self,
        tool: ActionTool,
        arguments: Map<String, Value>,
        access: &Arc<Access>,
        closed: &CancellationToken,
    ) -> Result<Outcome, ActionError> {
        tool.check(self.permissions)?;
        let call = ActionCall::parse(tool, arguments).ok_or(ActionError::InvalidRequest)?;
        if !call.is_for(&self.project_id) {
            return Err(ActionError::StaleProject);
        }
        let gate = Gate::new(access, closed, self.requests.time_limit);
        let request = call.request(access.owner(), gate.expires_at_ms);
        let answer = self.requests.ask_for_action(request, gate).await?;
        call.outcome_of(&answer)
    }

    /// Passes a `request` that `workflow` made on to the main window, with the same gate as an action.
    /// It is an object with the tool `workflow` and the project of this grant.
    ///
    /// `workflow` checks the permission and the arguments before this. The answer is the one of the
    /// main window with no check, so `workflow` must also check it before a client gets any of it.
    pub(super) async fn workflow_request(
        &self,
        mut request: Value,
        access: &Arc<Access>,
        closed: &CancellationToken,
    ) -> Result<Value, ActionError> {
        let fields = request.as_object_mut();
        let fields = fields.ok_or(ActionError::InvalidRequest)?;
        let text_of = |name: &str| fields.get(name).and_then(Value::as_str);
        if text_of("tool") != Some("workflow") {
            return Err(ActionError::InvalidRequest);
        }
        if !text_of("projectId").is_some_and(|id| self.owns_project(id)) {
            return Err(ActionError::StaleProject);
        }
        let gate = Gate::new(access, closed, self.requests.time_limit);
        // These replace a field of the same name, so no caller can choose them.
        fields.insert("owner".to_owned(), json!(access.owner()));
        fields.insert("expiresAtMs".to_owned(), json!(gate.expires_at_ms));
        self.requests.ask_for_action(request, gate).await
    }

    /// Reads the project of this grant. `request` is a flat object with one of [`READ_TOOLS`] in
    /// `tool`. A request with no project ID gets the one of the grant.
    pub(crate) async fn read(&self, request: Value) -> Result<Value, ProjectError> {
        let Value::Object(mut request) = request else {
            return Err(ProjectError::InvalidRequest);
        };
        let tool = request.get("tool").and_then(Value::as_str);
        if !tool.is_some_and(|tool| READ_TOOLS.contains(&tool)) {
            return Err(ProjectError::InvalidRequest);
        }
        let revision = match request.get("revision") {
            None | Some(Value::Null) => None,
            Some(revision) => Some(revision.as_u64().ok_or(ProjectError::InvalidRequest)?),
        };
        let project_id = request.entry("projectId").or_insert(Value::Null);
        if project_id.is_null() {
            *project_id = Value::from(&*self.project_id);
        } else if *project_id != *self.project_id {
            return Err(ProjectError::StaleProject);
        }

        let (version, value) = match self.requests.ask(Value::Object(request)).await {
            // The request named only the project, so the project is what changed.
            Err(ProjectError::StaleProject) if revision.is_none() => {
                return Err(self.project_changed());
            }
            answer => answer?,
        };
        self.check(&version, revision)?;
        Ok(value)
    }

    /// Checks that an answer is about the project of this grant, in the revision of the request.
    fn check(&self, version: &Version, revision: Option<u64>) -> Result<(), ProjectError> {
        if *version.project_id != *self.project_id {
            return Err(self.project_changed());
        }
        if revision.is_some_and(|revision| revision != version.revision) {
            return Err(ProjectError::StaleProject);
        }
        Ok(())
    }

    /// The error for a project that is gone. No later read of this grant can succeed, so the grant
    /// forgets the recording.
    fn project_changed(&self) -> ProjectError {
        self.recent.clear();
        ProjectError::ProjectChanged
    }

    /// Decodes pictures or sound of `clip`. The end of this future cancels the decoder.
    pub(super) async fn read_media(
        &self,
        clip: &ClipVersion,
        request: Request,
    ) -> Result<Output, MediaError> {
        if !self.permissions.media {
            return Err(MediaError::MediaDisabled);
        }
        let decoder = &self.requests.decoder;
        let place = decoder.reserve()?;
        let source = self.resolve_media(clip).await?;
        let is_audio = matches!(request, Request::Audio { .. });
        if is_audio && source.audio_stream_index.is_none() {
            return Err(ProjectError::NoAudio.into());
        }
        let recent = Arc::clone(&self.recent);
        let output = decoder
            .decode(place, source.clone(), request, recent)
            .await?;
        // The user can edit the project while the decoder works. The client then must read it again.
        if self.resolve_media(clip).await? != source {
            return Err(MediaError::SourceChanged);
        }
        Ok(output)
    }

    /// The source of `clip`, for the decoder alone.
    async fn resolve_media(&self, clip: &ClipVersion) -> Result<Source, ProjectError> {
        if *clip.project_id != *self.project_id {
            return Err(ProjectError::StaleProject);
        }
        let mut request = json!(clip);
        request["tool"] = json!("resolve_media");
        let (version, mut value) = self.requests.ask(request).await?;
        self.check(&version, Some(clip.revision))?;
        // The text of a parse error could quote the path, so it ends here.
        value
            .get_mut("source")
            .and_then(|source| serde_json::from_value(source.take()).ok())
            .ok_or(ProjectError::InvalidResponse)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::mcp::media::tests::{sample_decoder, source};
    use crate::mcp::tests::{ACTIONS, MEDIA};
    use tauri::async_runtime::block_on;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    /// The requests, and what the main window hears of them.
    pub(in crate::mcp) fn broker() -> (ProjectRequests, UnboundedReceiver<ReadEvent>) {
        let (sender, heard) = unbounded_channel();
        let requests = ProjectRequests::new(move |event| sender.send(event).is_ok());
        (requests, heard)
    }

    /// The ID of the next request, which the main window can still take. An event that never comes
    /// fails the test and does not block it.
    pub(in crate::mcp) async fn next_id(heard: &mut UnboundedReceiver<ReadEvent>) -> String {
        let event = tokio::time::timeout(Duration::from_secs(20), heard.recv())
            .await
            .expect("an event comes in time");
        event.expect("the main window hears an event").id
    }

    /// Takes the next request as the main window, and gives its ID and the request.
    pub(in crate::mcp) async fn take_next(
        requests: &ProjectRequests,
        heard: &mut UnboundedReceiver<ReadEvent>,
    ) -> (String, Value) {
        let id = next_id(heard).await;
        let request = requests.take(&id).expect("the request waits");
        (id, request)
    }

    /// Takes and answers the next request as the main window, and gives that request.
    pub(in crate::mcp) async fn reply(
        requests: &ProjectRequests,
        heard: &mut UnboundedReceiver<ReadEvent>,
        result: Value,
    ) -> Value {
        let (id, request) = take_next(requests, heard).await;
        assert!(requests.answer(&id, result));
        request
    }

    fn version(project_id: &str, revision: u64) -> Value {
        json!({ "ok": true, "value": { "projectId": project_id, "revision": revision } })
    }

    /// A grant for the project `a`.
    async fn granted(
        requests: &ProjectRequests,
        heard: &mut UnboundedReceiver<ReadEvent>,
    ) -> ProjectGrant {
        let (grant, request) =
            tokio::join!(requests.grant(), reply(requests, heard, version("a", 1)));
        assert_eq!(request, json!({ "tool": "current_project" }));
        grant.expect("the main window names a project")
    }

    fn waiting(requests: &ProjectRequests) -> usize {
        lock(&requests.waiting).len()
    }

    impl ProjectRequests {
        /// Whether the request `id` has no answer yet. This does not take it.
        pub(in crate::mcp) fn is_waiting(&self, id: &str) -> bool {
            lock(&self.waiting).contains_key(id)
        }
    }

    #[test]
    fn the_event_has_only_the_id_and_the_main_window_takes_the_request_once() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let request = json!({
                "tool": "read_transcript", "projectId": "a", "revision": 1, "clipId": "clip",
                "query": "secret",
            });
            let (read, ()) = tokio::join!(grant.read(request.clone()), async {
                let event = heard.recv().await.expect("the main window hears an event");
                let id = event.id.clone();
                assert_eq!(id.len(), 32);
                assert!(id.bytes().all(|byte| b"0123456789abcdef".contains(&byte)));
                assert_eq!(
                    serde_json::to_value(event).expect("an event serializes"),
                    json!({ "id": id })
                );

                // An answer before the take, or with another ID, changes nothing.
                assert!(!requests.answer(&id, version("b", 1)));
                assert!(requests.take("other").is_none());
                assert_eq!(requests.take(&id), Some(request));
                assert!(requests.take(&id).is_none());
                assert!(!requests.answer("other", version("b", 1)));
                assert!(requests.answer(&id, version("a", 1)));
                assert!(requests.take(&id).is_none());
            });
            assert_eq!(read, Ok(json!({ "projectId": "a", "revision": 1 })));
            assert_eq!(waiting(&requests), 0);
        });
    }

    #[test]
    fn a_read_names_the_project_of_the_grant_and_gives_the_whole_value() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let value = json!({ "projectId": "a", "revision": 7, "kind": "video" });
            for request in [
                json!({ "tool": "get_project", "limit": 5 }),
                json!({ "tool": "get_project", "limit": 5, "projectId": null }),
                json!({ "tool": "get_project", "limit": 5, "projectId": "a" }),
            ] {
                let (read, asked) = tokio::join!(
                    grant.read(request),
                    reply(
                        &requests,
                        &mut heard,
                        json!({ "ok": true, "value": value.clone() })
                    )
                );
                assert_eq!(read, Ok(value.clone()));
                assert_eq!(
                    asked,
                    json!({ "tool": "get_project", "limit": 5, "projectId": "a" })
                );
            }
            assert_eq!(waiting(&requests), 0);
        });
    }

    #[test]
    fn a_grant_needs_a_project_id_and_a_revision() {
        block_on(async {
            let (requests, mut heard) = broker();
            for (result, error) in [
                (version("", 1), ProjectError::InvalidResponse),
                (json!(null), ProjectError::InvalidResponse),
                (json!({ "ok": true }), ProjectError::InvalidResponse),
                (
                    json!({ "value": { "projectId": "a", "revision": 1 } }),
                    ProjectError::InvalidResponse,
                ),
                (
                    json!({ "ok": true, "value": { "projectId": "a" } }),
                    ProjectError::InvalidResponse,
                ),
                (
                    json!({ "ok": true, "value": { "projectId": "a", "revision": -1 } }),
                    ProjectError::InvalidResponse,
                ),
                (
                    json!({ "ok": false, "error": "readerDisposed" }),
                    ProjectError::ReaderDisposed,
                ),
            ] {
                let (grant, _) =
                    tokio::join!(requests.grant(), reply(&requests, &mut heard, result));
                assert_eq!(grant.err(), Some(error));
            }
            assert_eq!(waiting(&requests), 0);
        });
    }

    #[test]
    fn the_main_window_does_not_hear_of_a_request_outside_the_grant() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            for (request, error) in [
                (json!([]), ProjectError::InvalidRequest),
                (json!({}), ProjectError::InvalidRequest),
                (
                    json!({ "tool": "current_project" }),
                    ProjectError::InvalidRequest,
                ),
                (
                    json!({ "tool": "resolve_media", "revision": 1, "clipId": "clip" }),
                    ProjectError::InvalidRequest,
                ),
                (
                    json!({ "tool": "get_project", "revision": "1" }),
                    ProjectError::InvalidRequest,
                ),
                (
                    json!({ "tool": "get_project", "projectId": "b" }),
                    ProjectError::StaleProject,
                ),
            ] {
                assert_eq!(grant.read(request).await, Err(error));
            }
            assert!(heard.try_recv().is_err());
        });
    }

    fn clip_of(project_id: &str) -> ClipVersion {
        ClipVersion {
            project_id: project_id.to_owned(),
            revision: 1,
            clip_id: "clip".to_owned(),
        }
    }

    fn a_frame() -> Request {
        Request::Frames {
            times_ms: vec![5],
            max_edge: 1024,
        }
    }

    #[test]
    fn media_needs_the_same_source_before_and_after_the_decoder() {
        block_on(async {
            let (requests, mut heard) = broker();
            let requests = requests.with_decoder(sample_decoder());
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(MEDIA);
            let refusal = |code: &str| json!({ "ok": false, "error": code });
            let resolved = |project_id: &str, revision: u64, path: &str| {
                let mut result = version(project_id, revision);
                result["value"]["source"] = source(path);
                result
            };
            let film = || resolved("a", 1, "/private/film.mp4");
            let clip = clip_of("a");
            // Each round needs the one place of the decoder, so each one also gave it back.
            for (before, after, error) in [
                (film(), Some(film()), None),
                (
                    film(),
                    Some(resolved("a", 1, "/private/other.mp4")),
                    Some(MediaError::SourceChanged),
                ),
                (
                    film(),
                    Some(refusal("staleProject")),
                    Some(ProjectError::StaleProject.into()),
                ),
                (
                    film(),
                    Some(resolved("b", 1, "/private/film.mp4")),
                    Some(ProjectError::ProjectChanged.into()),
                ),
                (
                    resolved("a", 2, "/private/film.mp4"),
                    None,
                    Some(ProjectError::StaleProject.into()),
                ),
                (
                    refusal("clipNotFound"),
                    None,
                    Some(ProjectError::ClipNotFound.into()),
                ),
                // An answer with no source.
                (
                    version("a", 1),
                    None,
                    Some(ProjectError::InvalidResponse.into()),
                ),
            ] {
                let (read, ()) = tokio::join!(grant.read_media(&clip, a_frame()), async {
                    let asked = reply(&requests, &mut heard, before).await;
                    assert_eq!(
                        asked,
                        json!({
                            "tool": "resolve_media", "projectId": "a", "revision": 1,
                            "clipId": "clip",
                        })
                    );
                    if let Some(after) = after {
                        assert_eq!(reply(&requests, &mut heard, after).await, asked);
                    }
                });
                assert_eq!(read.err(), error);
                assert!(heard.try_recv().is_err());
            }
        });
    }

    #[test]
    fn the_last_recording_ends_with_its_grant_and_with_its_project() {
        block_on(async {
            let (requests, mut heard) = broker();
            let decoder = Decoder::with_recent(|_, _, recent, _| {
                let is_first = recent.is_empty();
                recent.fill();
                Err(if is_first {
                    Failure::NoVideo
                } else {
                    Failure::TooLarge
                })
            });
            let requests = requests.with_decoder(decoder);
            let first = granted(&requests, &mut heard).await;
            let first = first.with_permissions(MEDIA);
            let second = granted(&requests, &mut heard).await;
            let second = second.with_permissions(MEDIA);
            let clip = clip_of("a");
            for (grant, error) in [
                (first.clone(), MediaError::NoVideo),
                // The clones share one recording, and another grant does not see it.
                (first.clone(), MediaError::TooLarge),
                (second.clone(), MediaError::NoVideo),
            ] {
                let mut film = version("a", 1);
                film["value"]["source"] = source("/private/film.mp4");
                let (read, _) = tokio::join!(
                    grant.read_media(&clip, a_frame()),
                    reply(&requests, &mut heard, film)
                );
                assert_eq!(read.err(), Some(error));
            }

            let (read, _) = tokio::join!(
                second.read(json!({ "tool": "get_project" })),
                reply(&requests, &mut heard, version("b", 1))
            );
            assert_eq!(read, Err(ProjectError::ProjectChanged));
            assert!(second.recent.is_empty());

            // The requests and their decoder stay after the service stopped.
            assert!(!first.recent.is_empty());
            let recent = Arc::downgrade(&first.recent);
            drop(first);
            assert!(recent.upgrade().is_none());
        });
    }

    #[test]
    fn sound_needs_an_audio_stream() {
        block_on(async {
            let (requests, mut heard) = broker();
            let requests = requests.with_decoder(sample_decoder());
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(MEDIA);
            let mut silent = version("a", 1);
            silent["value"]["source"] = source("/private/film.mp4");
            silent["value"]["source"]["audioStreamIndex"] = Value::Null;
            let clip = clip_of("a");
            let request = Request::Audio {
                start_ms: 0,
                duration_ms: 1000,
            };
            let (read, _) = tokio::join!(
                grant.read_media(&clip, request),
                reply(&requests, &mut heard, silent)
            );
            assert_eq!(read.err(), Some(ProjectError::NoAudio.into()));
        });
    }

    #[test]
    fn the_main_window_does_not_hear_of_media_outside_the_grant() {
        block_on(async {
            let (requests, mut heard) = broker();
            let requests = requests.with_decoder(sample_decoder());
            let grant = granted(&requests, &mut heard).await;
            assert_eq!(grant.permissions(), McpPermissions::default());
            // The permissions of the actions do not open the media.
            for grant in [grant.clone(), grant.clone().with_permissions(ACTIONS)] {
                let read = grant.read_media(&clip_of("a"), a_frame()).await;
                assert_eq!(read.err(), Some(MediaError::MediaDisabled));
            }

            let grant = grant.with_permissions(MEDIA);
            let read = grant.read_media(&clip_of("b"), a_frame()).await;
            assert_eq!(read.err(), Some(ProjectError::StaleProject.into()));
            assert!(heard.try_recv().is_err());
        });
    }

    /// The arguments of a play in revision 1 of the project `project_id`.
    fn play(project_id: &str) -> Map<String, Value> {
        Map::from_iter([
            ("projectId".to_owned(), json!(project_id)),
            ("revision".to_owned(), json!(1)),
            ("action".to_owned(), json!("play")),
        ])
    }

    /// The result of the main window for [`play`] in the project `a`.
    fn accepted() -> Value {
        let mut result = version("a", 1);
        result["value"]["accepted"] = json!(true);
        result
    }

    /// A client whose connection is open.
    fn a_client() -> (Arc<Access>, CancellationToken) {
        let access = Access::new().expect("the system gives random bytes");
        (Arc::new(access), CancellationToken::new())
    }

    #[test]
    fn the_main_window_does_not_hear_of_an_action_outside_the_grant() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let allowed = grant.clone().with_permissions(ACTIONS);
            let with_media = grant.clone().with_permissions(MEDIA);
            let (access, closed) = a_client();
            let control = ActionTool::ControlPlayback;
            for (grant, tool, arguments, error) in [
                (&grant, control, play("a"), ActionError::ControlDisabled),
                // The permission comes first, so a client hears of it also with other arguments.
                (&grant, control, Map::new(), ActionError::ControlDisabled),
                (
                    &grant,
                    ActionTool::SelectSegment,
                    Map::new(),
                    ActionError::ControlDisabled,
                ),
                (
                    &grant,
                    ActionTool::EditSegment,
                    Map::new(),
                    ActionError::EditDisabled,
                ),
                (
                    &with_media,
                    ActionTool::OpenExport,
                    Map::new(),
                    ActionError::ExportDisabled,
                ),
                (&allowed, control, Map::new(), ActionError::InvalidRequest),
                (&allowed, control, play("b"), ActionError::StaleProject),
            ] {
                let done = grant.act(tool, arguments, &access, &closed).await;
                assert_eq!(done.err(), Some(error), "{tool:?}");
            }

            // A read is no way around the permission.
            let mut request = Value::Object(play("a"));
            request["tool"] = json!("control_playback");
            for grant in [&grant, &allowed] {
                let read = grant.read(request.clone()).await;
                assert_eq!(read, Err(ProjectError::InvalidRequest));
            }
            assert!(heard.try_recv().is_err());
        });
    }

    #[test]
    fn an_action_names_its_access_and_the_end_of_its_wait() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(ACTIONS);
            let (access, closed) = a_client();
            let before = unix_time_ms();
            let (done, mut asked) = tokio::join!(
                grant.act(ActionTool::ControlPlayback, play("a"), &access, &closed),
                reply(&requests, &mut heard, accepted())
            );
            let latest = unix_time_ms() + millis(TIME_LIMIT);
            let expires_at = asked["expiresAtMs"].take().as_u64().expect("a time");
            assert!((before + millis(TIME_LIMIT)..=latest).contains(&expires_at));
            assert!(!asked.to_string().contains(access.token()));
            assert_eq!(
                asked,
                json!({
                    "tool": "control_playback", "action": "play", "projectId": "a", "revision": 1,
                    "owner": access.owner(), "expiresAtMs": null,
                })
            );
            let outcome = done.expect("the main window accepts it");
            assert_eq!(json!(outcome), accepted()["value"]);
            assert_eq!(waiting(&requests), 0);
        });
    }

    /// A request of `workflow` in revision 1 of the project `project_id`.
    fn workflow(project_id: &str) -> Value {
        json!({
            "tool": "workflow", "operation": "get_job", "projectId": project_id, "revision": 1,
            "args": { "jobId": "job" },
        })
    }

    #[test]
    fn a_workflow_request_names_its_access_and_gets_the_answer_as_it_is() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let (access, closed) = a_client();
            // Only the grant sets these two.
            let mut request = workflow("a");
            request["owner"] = json!("other");
            request["expiresAtMs"] = json!(1);
            let raw = json!({ "ok": false, "error": "a text", "path": "/private/film.mp4" });
            let before = unix_time_ms();
            let (done, mut asked) = tokio::join!(
                grant.workflow_request(request, &access, &closed),
                reply(&requests, &mut heard, raw.clone())
            );
            let latest = unix_time_ms() + millis(TIME_LIMIT);
            let expires_at = asked["expiresAtMs"].take().as_u64().expect("a time");
            assert!((before + millis(TIME_LIMIT)..=latest).contains(&expires_at));
            assert!(!asked.to_string().contains(access.token()));
            let mut expected = workflow("a");
            expected["owner"] = json!(access.owner());
            expected["expiresAtMs"] = Value::Null;
            assert_eq!(asked, expected);
            assert_eq!(done, Ok(raw));
            assert_eq!(waiting(&requests), 0);
        });
    }

    #[test]
    fn the_main_window_does_not_hear_of_a_workflow_request_outside_the_grant() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            assert!(grant.owns_project("a"));
            assert!(!grant.owns_project("b") && !grant.owns_project(""));
            assert!(grant.input_folder().is_none() && grant.output_folder().is_none());

            let (access, closed) = a_client();
            let mut read = workflow("a");
            read["tool"] = json!("resolve_media");
            let mut unnamed = workflow("a");
            unnamed["projectId"] = Value::Null;
            for (request, error) in [
                (json!([]), ActionError::InvalidRequest),
                (json!({ "projectId": "a" }), ActionError::InvalidRequest),
                (read, ActionError::InvalidRequest),
                (unnamed, ActionError::StaleProject),
                (workflow("b"), ActionError::StaleProject),
            ] {
                let done = grant.workflow_request(request, &access, &closed).await;
                assert_eq!(done, Err(error));
            }
            // A read is no way to a workflow request.
            let read = grant.read(workflow("a")).await;
            assert_eq!(read, Err(ProjectError::InvalidRequest));
            assert!(heard.try_recv().is_err());
        });
    }

    #[test]
    fn a_workflow_request_whose_client_is_gone_is_not_handed_over() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            for ends_access in [true, false] {
                let (access, closed) = a_client();
                let (done, ()) = tokio::join!(
                    grant.workflow_request(workflow("a"), &access, &closed),
                    async {
                        let id = next_id(&mut heard).await;
                        if ends_access {
                            access.end();
                        } else {
                            closed.cancel();
                        }
                        assert!(requests.take(&id).is_none());
                    }
                );
                assert_eq!(done, Err(ActionError::Timeout));
                assert_eq!(waiting(&requests), 0);
                assert!(heard.try_recv().is_err());
            }
        });
    }

    #[test]
    fn an_action_whose_client_is_gone_or_whose_time_is_over_is_not_handed_over() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(ACTIONS);
            for end in ["access", "connection", "time"] {
                let mut grant = grant.clone();
                if end == "time" {
                    grant.requests.time_limit = Duration::from_millis(20);
                }
                let (access, closed) = a_client();
                let (done, ()) = tokio::join!(
                    grant.act(ActionTool::ControlPlayback, play("a"), &access, &closed),
                    async {
                        let id = next_id(&mut heard).await;
                        // Nothing waits from here on, so the call has not run again at the take.
                        match end {
                            "access" => access.end(),
                            "connection" => closed.cancel(),
                            _ => std::thread::sleep(Duration::from_millis(40)),
                        }
                        assert!(requests.take(&id).is_none(), "{end}");
                        assert!(!requests.answer(&id, accepted()), "{end}");
                    }
                );
                assert_eq!(done.err(), Some(ActionError::Timeout), "{end}");
                assert_eq!(waiting(&requests), 0, "{end}");
                // Nothing asks again.
                assert!(heard.try_recv().is_err(), "{end}");
            }
        });
    }

    #[test]
    fn the_end_of_one_access_keeps_the_waiting_action_of_another_one() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(ACTIONS);
            let (first, first_closed) = a_client();
            let (second, second_closed) = a_client();
            let control = ActionTool::ControlPlayback;
            let (refused, done, ()) = tokio::join!(
                grant.act(control, play("a"), &first, &first_closed),
                grant.act(control, play("a"), &second, &second_closed),
                async {
                    let earlier = next_id(&mut heard).await;
                    let later = next_id(&mut heard).await;
                    first.end();
                    assert!(requests.take(&earlier).is_none());
                    let asked = requests.take(&later).expect("the second access is open");
                    assert_eq!(asked["owner"], second.owner());
                    // An end after the take does not lose the answer of what the page did.
                    second_closed.cancel();
                    assert!(requests.answer(&later, accepted()));
                }
            );
            assert!(refused.is_err());
            assert!(done.is_ok());
        });
    }

    #[test]
    fn an_action_with_no_answer_ends_in_time_and_is_not_repeated() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let mut grant = grant.with_permissions(ACTIONS);
            grant.requests.time_limit = Duration::from_millis(200);
            let (access, closed) = a_client();
            let (done, (id, _)) = tokio::join!(
                grant.act(ActionTool::ControlPlayback, play("a"), &access, &closed),
                take_next(&requests, &mut heard)
            );
            assert_eq!(done.err(), Some(ActionError::Timeout));
            assert!(!requests.answer(&id, accepted()));
            assert!(heard.try_recv().is_err());

            // A caller that goes away takes a request back that still waits.
            let ReadEvent { id } = tokio::select! {
                biased;
                _ = grant.act(ActionTool::ControlPlayback, play("a"), &access, &closed) => {
                    panic!("nobody answered")
                }
                event = heard.recv() => event.expect("an event"),
            };
            assert!(requests.take(&id).is_none());
            assert_eq!(waiting(&requests), 0);
        });
    }

    #[test]
    fn the_exit_of_the_service_closes_the_decoder() {
        block_on(async {
            let (requests, _heard) = broker();
            let requests = requests.with_ffmpeg(Some(std::env::temp_dir()));
            let service = crate::mcp::McpService::new(requests.clone(), || {});
            let decode = || async {
                let place = requests.decoder.reserve().expect("the place is free");
                let film = serde_json::from_value(source("/missing/film.mp4")).expect("a source");
                let output = requests
                    .decoder
                    .decode(place, film, a_frame(), Arc::default());
                output.await.err()
            };
            // It comes as far as the file, which is missing.
            assert_eq!(decode().await, Some(MediaError::SourceChanged));
            service.close_for_exit();
            // The decoder is canceled before that, although this call still waits for it.
            assert_eq!(decode().await, Some(MediaError::MediaUnavailable));
        });
    }

    #[test]
    fn a_change_of_the_project_differs_from_a_change_of_the_revision() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let stale = json!({ "ok": false, "error": "staleProject" });
            for (revision, result, error) in [
                (None, stale.clone(), ProjectError::ProjectChanged),
                (Some(1), stale, ProjectError::StaleProject),
                (None, version("b", 1), ProjectError::ProjectChanged),
                (Some(1), version("b", 1), ProjectError::ProjectChanged),
                (Some(1), version("a", 2), ProjectError::StaleProject),
            ] {
                let request = json!({ "tool": "get_project", "revision": revision });
                let (read, _) =
                    tokio::join!(grant.read(request), reply(&requests, &mut heard, result));
                assert_eq!(read, Err(error));
            }
        });
    }

    #[test]
    fn only_a_known_refusal_and_a_bounded_value_reach_the_client() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let refusal = |error: Value| json!({ "ok": false, "error": error });
            let mut large = version("a", 1);
            large["value"]["text"] = json!("x".repeat(MAX_ANSWER_BYTES));
            for (result, error) in [
                (refusal(json!("clipNotFound")), ProjectError::ClipNotFound),
                // A code of this module, which the main window has no reason to send.
                (refusal(json!("busy")), ProjectError::InvalidResponse),
                (
                    refusal(json!("cannot open /private/film.mp4")),
                    ProjectError::InvalidResponse,
                ),
                (refusal(json!(null)), ProjectError::InvalidResponse),
                (large, ProjectError::TooLarge),
            ] {
                let (read, _) = tokio::join!(
                    grant.read(json!({ "tool": "get_waveform", "revision": 1 })),
                    reply(&requests, &mut heard, result)
                );
                assert_eq!(read, Err(error));
            }
        });
    }

    #[test]
    fn each_answer_goes_once_to_its_own_request_in_any_order() {
        block_on(async {
            let (requests, mut heard) = broker();
            let grant = granted(&requests, &mut heard).await;
            let request =
                |clip: &str| json!({ "tool": "get_waveform", "revision": 1, "clipId": clip });
            let (first, second, ()) = tokio::join!(
                grant.read(request("one")),
                grant.read(request("two")),
                async {
                    let earlier = take_next(&requests, &mut heard).await;
                    let later = take_next(&requests, &mut heard).await;
                    assert_ne!(earlier.0, later.0);
                    for (id, request) in [later, earlier] {
                        let mut result = version("a", 1);
                        result["value"]["clipId"] = request["clipId"].clone();
                        assert!(requests.answer(&id, result.clone()));
                        assert!(!requests.answer(&id, result));
                    }
                }
            );
            assert_eq!(first.expect("a value")["clipId"], "one");
            assert_eq!(second.expect("a value")["clipId"], "two");
        });
    }

    #[test]
    fn a_request_with_no_answer_ends_and_a_late_take_or_answer_goes_nowhere() {
        block_on(async {
            let (mut requests, mut heard) = broker();
            requests.time_limit = Duration::from_millis(20);
            assert_eq!(requests.grant().await.err(), Some(ProjectError::Timeout));
            let ReadEvent { id: untaken } = heard.recv().await.expect("an event");
            let (grant, (taken, _)) =
                tokio::join!(requests.grant(), take_next(&requests, &mut heard));
            assert_eq!(grant.err(), Some(ProjectError::Timeout));
            assert_eq!(waiting(&requests), 0);
            for id in [untaken, taken] {
                assert!(requests.take(&id).is_none());
                assert!(!requests.answer(&id, version("a", 1)));
            }
        });
    }

    #[test]
    fn a_cancelled_request_does_not_wait_any_more() {
        block_on(async {
            let (requests, mut heard) = broker();
            let ReadEvent { id } = tokio::select! {
                biased;
                _ = requests.grant() => panic!("nobody answered"),
                event = heard.recv() => event.expect("an event"),
            };
            assert_eq!(waiting(&requests), 0);
            assert!(requests.take(&id).is_none());
            assert!(!requests.answer(&id, version("a", 1)));
        });
    }

    #[test]
    fn a_request_above_the_limit_is_refused_until_another_one_ends() {
        block_on(async {
            let (requests, mut heard) = broker();
            let mut waiters: Vec<_> = (0..MAX_WAITING)
                .map(|_| requests.begin(json!({}), None).expect("a free place"))
                .collect();
            assert_eq!(requests.grant().await.err(), Some(ProjectError::Busy));
            assert!(heard.try_recv().is_err());

            waiters.pop();
            let grant = granted(&requests, &mut heard).await;
            let grant = grant.with_permissions(ACTIONS);
            waiters.push(requests.begin(json!({}), None).expect("a free place"));
            let (access, closed) = a_client();
            let done = grant.act(ActionTool::ControlPlayback, play("a"), &access, &closed);
            assert_eq!(done.await.err(), Some(ActionError::Busy));
            assert!(heard.try_recv().is_err());
        });
    }

    #[test]
    fn a_request_that_cannot_be_sent_fails_at_once() {
        let requests = ProjectRequests::default();
        assert_eq!(
            block_on(requests.grant()).err(),
            Some(ProjectError::Unavailable)
        );
        assert_eq!(waiting(&requests), 0);
    }

    #[test]
    fn the_codes_have_the_names_that_the_pages_know() {
        // The refusals of `MCP_READ_ERROR_CODES` in `src/features/mcpProject/types.ts`.
        for code in [
            "invalidRequest",
            "staleProject",
            "clipNotFound",
            "transcriptUnavailable",
            "noAudio",
            "waveformUnavailable",
            "waveformNotReady",
            "waveformFailed",
            "rangeOutOfBounds",
            "readerDisposed",
        ] {
            let error: ProjectError = serde_json::from_value(json!(code)).expect("a known code");
            assert_eq!(serde_json::to_value(error).expect("a code"), json!(code));
        }
    }
}
