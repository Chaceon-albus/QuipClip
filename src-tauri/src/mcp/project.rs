//! The reads of the project for the tools. The main window owns the project, so each read asks its page.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Runtime};
use tokio::sync::oneshot;

/// The event that tells the main window to take a request. Its payload is a [`ReadEvent`]. The
/// frontend holds the same name.
pub const READ_EVENT: &str = "mcp:read";

/// The reads of a client. `current_project` is not one of them, because only a grant asks for it.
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

/// A request that has no answer yet.
struct Pending {
    /// The request, until the main window takes it.
    request: Option<Value>,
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
}

impl Default for ProjectRequests {
    /// Requests with no main window: each one fails with `unavailable`.
    fn default() -> Self {
        Self::new(|_| false)
    }
}

impl ProjectRequests {
    /// `emit` sends the event of a request to the main window, and answers whether it could send it.
    /// It runs with no lock.
    pub(crate) fn new(emit: impl Fn(ReadEvent) -> bool + Send + Sync + 'static) -> Self {
        Self {
            emit: Arc::new(emit),
            waiting: Arc::default(),
            time_limit: TIME_LIMIT,
        }
    }

    pub(crate) fn for_app<R: Runtime>(app: &AppHandle<R>) -> Self {
        let app = app.clone();
        Self::new(move |event| {
            app.emit_to(crate::MAIN_WINDOW_LABEL, READ_EVENT, event)
                .is_ok()
        })
    }

    /// Gives access to the project that is open now, and to no later one.
    pub(crate) async fn grant(&self) -> Result<ProjectGrant, ProjectError> {
        let (version, _) = self.ask(json!({ "tool": "current_project" })).await?;
        if version.project_id.is_empty() {
            return Err(ProjectError::InvalidResponse);
        }
        Ok(ProjectGrant {
            requests: self.clone(),
            project_id: version.project_id.into(),
        })
    }

    /// Gives the request `id` to the main window, once. It gives none when no such request waits.
    /// Only the page of the main window may reach this.
    pub(crate) fn take(&self, id: &str) -> Option<Value> {
        lock(&self.waiting).get_mut(id)?.request.take()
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

    fn begin(&self, request: Value) -> Result<Waiter, ProjectError> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| ProjectError::Unavailable)?;
        let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let (sender, answer) = oneshot::channel();
        let mut waiting = lock(&self.waiting);
        if waiting.len() >= MAX_WAITING {
            return Err(ProjectError::Busy);
        }
        let request = Some(request);
        waiting.insert(id.clone(), Pending { request, sender });
        drop(waiting);
        Ok(Waiter {
            waiting: Arc::clone(&self.waiting),
            id,
            answer,
        })
    }

    async fn ask(&self, request: Value) -> Result<(Version, Value), ProjectError> {
        let mut waiter = self.begin(request)?;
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

/// The access to one project. A clone gives access to the same one.
#[derive(Clone)]
pub(crate) struct ProjectGrant {
    requests: ProjectRequests,
    project_id: Arc<str>,
}

impl ProjectGrant {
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
                return Err(ProjectError::ProjectChanged);
            }
            answer => answer?,
        };
        if *version.project_id != *self.project_id {
            return Err(ProjectError::ProjectChanged);
        }
        if revision.is_some_and(|revision| revision != version.revision) {
            return Err(ProjectError::StaleProject);
        }
        Ok(value)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use tauri::async_runtime::block_on;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    /// The requests, and what the main window hears of them.
    pub(in crate::mcp) fn broker() -> (ProjectRequests, UnboundedReceiver<ReadEvent>) {
        let (sender, heard) = unbounded_channel();
        let requests = ProjectRequests::new(move |event| sender.send(event).is_ok());
        (requests, heard)
    }

    /// Takes the next request as the main window, and gives its ID and the request. An event that
    /// never comes fails the test and does not block it.
    pub(in crate::mcp) async fn take_next(
        requests: &ProjectRequests,
        heard: &mut UnboundedReceiver<ReadEvent>,
    ) -> (String, Value) {
        let event = tokio::time::timeout(Duration::from_secs(20), heard.recv())
            .await
            .expect("an event comes in time");
        let ReadEvent { id } = event.expect("the main window hears an event");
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
                .map(|_| requests.begin(json!({})).expect("a free place"))
                .collect();
            assert_eq!(requests.grant().await.err(), Some(ProjectError::Busy));
            assert!(heard.try_recv().is_err());

            waiters.pop();
            granted(&requests, &mut heard).await;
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
