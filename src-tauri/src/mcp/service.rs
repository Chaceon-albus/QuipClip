//! The state of the MCP service: its start, its stop, the rotation of its token, and its status.
//!
//! One start, stop or rotation runs at a time, in the order of the calls. The main thread never
//! waits for one of them: [`McpService::close_for_exit`] only takes the short lock of the state, and
//! then closes the decoder.

use super::access::Access;
use super::http::{self, Limits};
use super::local::Listener;
use super::pairing::{Pairing, PairingView};
use super::project::{
    Folders, McpFolders, McpPermissions, ProjectError, ProjectGrant, ProjectRequests,
};
use serde::Serialize;
use std::fmt::Display;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// The address that the service binds. It is on the loopback interface, so no other computer can
/// reach it. With port zero the system gives a free port to each start, so each QuipClip that runs
/// can have its own service (ADR 115). [`Endpoint::address`] has the port that the system gave.
const ADDRESS: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));

/// Stable error codes of the MCP service (ADR 011).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum McpErrorCode {
    /// The service could not open a port or make a token.
    StartFailed,
    /// The main window gave no access to its project, so the service did not start.
    ProjectUnavailable,
    /// The service ended and the user did not turn it off.
    Stopped,
    /// The command needs a service that runs. Only a rejection has this code, never the status.
    NotRunning,
    /// A permission of the start needs a folder, and the window named none or one that QuipClip cannot
    /// use. Only a rejection has this code, never the status.
    FolderUnavailable,
}

/// The rejection of a command of the service. The status and the log have the diagnostic text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpError {
    pub code: McpErrorCode,
}

impl From<McpErrorCode> for McpError {
    fn from(code: McpErrorCode) -> Self {
        Self { code }
    }
}

/// The status of the service, for the main window and the AI window. It never holds the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    /// It grows with each change of the other fields, so a page can drop an answer that comes late.
    pub revision: u64,
    pub running: bool,
    /// The address for a client while the service runs.
    pub url: Option<String>,
    /// True while a start, a stop or a rotation is under way. A request of a client does not count.
    pub busy: bool,
    /// What the service that runs allows beside the reads. Each field is beside the other ones of the
    /// status, and it is absent when it is false. Without a service that runs, all are absent.
    #[serde(flatten)]
    pub permissions: McpPermissions,
    /// Why the service does not run, or `None` when it runs or when the user turned it off.
    pub error: Option<McpErrorCode>,
    /// The unchanged text of the system for a `StartFailed`, for a bug report (ADR 011). It is absent
    /// for each other failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Why the service does not run. The code and its diagnostic are one value, so a change of the
/// error can never leave the text of an older one behind.
#[derive(Debug)]
struct Failure {
    code: McpErrorCode,
    /// Only [`start_failed`] sets it.
    detail: Option<String>,
}

impl From<McpErrorCode> for Failure {
    fn from(code: McpErrorCode) -> Self {
        Self { code, detail: None }
    }
}

/// What a start opens and a rotation keeps.
#[derive(Clone)]
struct Endpoint {
    /// The same one for each token, so no other program can take the port between two of them.
    listener: Arc<TcpListener>,
    /// The address of `listener`, with its real port. The URL and the check of the host use it.
    address: SocketAddr,
    /// The project that was open at the start, what the user allowed for it, and the folders of that
    /// start. A new token changes none of them.
    project: ProjectGrant,
}

/// What a start and a rotation make: a new token, and the pairing that belongs to it.
struct Opened {
    access: Arc<Access>,
    /// It is `None` when the system gave no local stream. The token works without it.
    pairing: Option<(Arc<Pairing>, Listener)>,
}

impl Opened {
    /// `port` is the one of the HTTP server. This touches the file system, so no lock is held.
    fn new(port: u16) -> Result<Self, Failure> {
        let access = Arc::new(Access::new().map_err(start_failed)?);
        let pairing = Pairing::open(&access, port);
        Ok(Self { access, pairing })
    }
}

/// A service that runs. Its drop ends the access, so no path can lose a server that still answers.
/// The clients that paired lose their access with it.
struct Running {
    endpoint: Endpoint,
    access: Arc<Access>,
    pairing: Option<Arc<Pairing>>,
    /// Ends after the server closed each connection of `access` and of the clients that paired.
    server: JoinHandle<()>,
}

impl Running {
    /// Ends the access and waits until each of its connections is closed.
    async fn end(mut self) {
        self.access.end();
        if let Err(error) = (&mut self.server).await {
            eprintln!("mcp: the end of the server was not seen: {error}");
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.access.end();
    }
}

#[derive(Default)]
struct State {
    revision: u64,
    busy: bool,
    /// The main window is gone or the application quits, so the service does not start again.
    closed: bool,
    failure: Option<Failure>,
    running: Option<Running>,
}

impl State {
    /// Keeps the failure of a start or of a rotation for the status, and gives its code to the
    /// caller. A success clears the last failure.
    fn settle(&mut self, result: Result<(), Failure>) -> Result<(), McpErrorCode> {
        self.failure = result.err();
        self.failure
            .as_ref()
            .map_or(Ok(()), |failure| Err(failure.code))
    }

    fn status(&self) -> McpStatus {
        McpStatus {
            revision: self.revision,
            running: self.running.is_some(),
            url: self
                .running
                .as_ref()
                .map(|running| format!("http://{}{}", running.endpoint.address, http::PATH)),
            busy: self.busy,
            permissions: self
                .running
                .as_ref()
                .map(|running| running.endpoint.project.permissions())
                .unwrap_or_default(),
            error: self.failure.as_ref().map(|failure| failure.code),
            detail: self
                .failure
                .as_ref()
                .and_then(|failure| failure.detail.clone()),
        }
    }
}

/// The MCP service of the application. It is off until [`McpService::set_enabled_in`] starts it.
pub struct McpService {
    /// What each start binds. Its port can be zero, so nothing else may use it as the address.
    address: SocketAddr,
    limits: Limits,
    /// Each start asks the main window for its project here.
    requests: ProjectRequests,
    /// Tells the windows to read the status again. It runs with no lock of the state.
    notify: Box<dyn Fn() + Send + Sync>,
    /// Held for one whole start, stop or rotation.
    turn: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

impl McpService {
    /// `requests` go to the main window of this process. `notify` runs after the service started,
    /// stopped, failed or got another token.
    pub(crate) fn new(
        requests: ProjectRequests,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::with_options(ADDRESS, Limits::DEFAULT, requests, notify)
    }

    pub(super) fn with_options(
        address: SocketAddr,
        limits: Limits,
        requests: ProjectRequests,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            address,
            limits,
            requests,
            notify: Box::new(notify),
            turn: tokio::sync::Mutex::new(()),
            state: Mutex::default(),
        }
    }

    pub fn status(&self) -> McpStatus {
        self.lock().status()
    }

    /// The token of the service that runs now.
    pub fn token(&self) -> Result<String, McpError> {
        self.lock()
            .running
            .as_ref()
            .map(|running| running.access.token().to_owned())
            .ok_or_else(|| McpErrorCode::NotRunning.into())
    }

    /// The code and the paired clients of the service that runs now. It is `None` when the service
    /// is off and when no client can pair.
    pub fn pairing(&self) -> Option<PairingView> {
        self.current_pairing()?.view()
    }

    /// Replaces the code by a new one. The paired clients and the token stay.
    pub fn refresh_code(&self) -> Option<PairingView> {
        self.current_pairing()?.refresh()
    }

    /// Ends the access of the paired client `id`. It gives false when no such client is paired.
    pub fn revoke_connection(&self, id: &str) -> bool {
        self.current_pairing()
            .is_some_and(|pairing| pairing.revoke(id))
    }

    fn current_pairing(&self) -> Option<Arc<Pairing>> {
        self.lock()
            .running
            .as_ref()
            .and_then(|running| running.pairing.clone())
    }

    /// Starts or stops the service. A service that is already in the wanted state stays as it is,
    /// with the same token.
    ///
    /// A start allows what is in `permissions`, for as long as the service runs. A service that runs
    /// already does not change it, so another choice needs a stop and a new start. A stop does not
    /// read it. The same is true for `folders`, which has a folder for each permission that needs one.
    pub async fn set_enabled_in(
        self: &Arc<Self>,
        enabled: bool,
        permissions: McpPermissions,
        folders: McpFolders,
    ) -> Result<McpStatus, McpError> {
        if enabled {
            self.start(permissions, folders).await
        } else {
            Ok(self.stop().await)
        }
    }

    /// [`Self::set_enabled_in`] with no folder.
    #[cfg(test)]
    pub(super) async fn set_enabled_with(
        self: &Arc<Self>,
        enabled: bool,
        permissions: McpPermissions,
    ) -> Result<McpStatus, McpError> {
        self.set_enabled_in(enabled, permissions, McpFolders::default())
            .await
    }

    /// [`Self::set_enabled_with`] with the reads of the project alone.
    #[cfg(test)]
    pub(super) async fn set_enabled(
        self: &Arc<Self>,
        enabled: bool,
    ) -> Result<McpStatus, McpError> {
        self.set_enabled_with(enabled, McpPermissions::default())
            .await
    }

    async fn start(
        self: &Arc<Self>,
        permissions: McpPermissions,
        folders: McpFolders,
    ) -> Result<McpStatus, McpError> {
        let _turn = self.turn.lock().await;
        if self.lock().running.is_some() {
            return Ok(self.status());
        }
        let started = {
            let _busy = Busy::begin(self);
            if let Some(folders) = open_folders(permissions, folders).await {
                let prepared = self.prepare(permissions, folders).await;
                self.change(|state| {
                    let started = match prepared {
                        // The application quit while the start was under way.
                        Ok(_) if state.closed => Err(McpErrorCode::Stopped.into()),
                        Ok((endpoint, opened)) => {
                            state.running = Some(self.run(endpoint, opened));
                            Ok(())
                        }
                        Err(failure) => Err(failure),
                    };
                    state.settle(started)
                })
            } else {
                // The status does not have this code, and the failure of an older start would be a
                // wrong cause.
                self.change(|state| state.failure = None);
                Err(McpErrorCode::FolderUnavailable)
            }
        };
        (self.notify)();
        started?;
        Ok(self.status())
    }

    async fn stop(&self) -> McpStatus {
        let _turn = self.turn.lock().await;
        let status = self.status();
        if !status.running && status.error.is_none() {
            return status;
        }
        {
            let _busy = Busy::begin(self);
            let running = self.change(|state| {
                state.failure = None;
                state.running.take()
            });
            if let Some(running) = running {
                running.end().await;
            }
        }
        (self.notify)();
        self.status()
    }

    /// Replaces the token. The old one is refused from the moment of the change, and its
    /// connections are closed when this returns. The address and the project stay the same. The
    /// clients that paired lose their access too, and there is a new code.
    ///
    /// When the system gives no new token, the service stops: a user rotates a token that somebody
    /// else may know, so the old one must not stay.
    pub async fn rotate(self: &Arc<Self>) -> Result<McpStatus, McpError> {
        let _turn = self.turn.lock().await;
        let port = self
            .lock()
            .running
            .as_ref()
            .map(|running| running.endpoint.address.port());
        let Some(port) = port else {
            return Err(McpErrorCode::NotRunning.into());
        };
        let rotated = {
            let _busy = Busy::begin(self);
            let opened = Opened::new(port);
            let (rotated, old) = self.change(|state| {
                // The server can end by itself after the check above.
                let Some(old) = state.running.take() else {
                    let code = state.status().error;
                    return (Err(code.unwrap_or(McpErrorCode::NotRunning)), None);
                };
                old.access.end();
                let rotated = opened.map(|opened| {
                    state.running = Some(self.run(old.endpoint.clone(), opened));
                });
                (state.settle(rotated), Some(old))
            });
            if let Some(old) = old {
                old.end().await;
            }
            rotated
        };
        (self.notify)();
        rotated?;
        Ok(self.status())
    }

    /// Ends the service for good, at the end of the main window and at the exit of the application.
    /// It does not wait for the connections, and a start that is under way fails.
    ///
    /// The process of the decoder gets the kill here. The end of its connection cancels it too, but
    /// the application can be gone before the decoder sees that.
    pub fn close_for_exit(&self) {
        self.change(|state| {
            state.closed = true;
            state.running = None;
        });
        self.requests.close_for_exit();
    }

    /// Gets the access to the open project, opens the port and makes the first token and the first
    /// code. The project comes first, so without one there is no port, no token and no code.
    async fn prepare(
        &self,
        permissions: McpPermissions,
        folders: Folders,
    ) -> Result<(Endpoint, Opened), Failure> {
        let project = self.requests.grant().await.map_err(no_project)?;
        let project = project.with_permissions(permissions).with_folders(folders);
        let bound = TcpListener::bind(self.address).await;
        let listener = bound.map_err(start_failed)?;
        let address = listener.local_addr().map_err(start_failed)?;
        let opened = Opened::new(address.port())?;
        let endpoint = Endpoint {
            listener: Arc::new(listener),
            address,
            project,
        };
        Ok((endpoint, opened))
    }

    /// Starts the two servers of `opened`, for the requests and for the clients that pair, and a
    /// task that sees their end, also after a panic.
    fn run(self: &Arc<Self>, endpoint: Endpoint, opened: Opened) -> Running {
        let Opened { access, pairing } = opened;
        let (pairing, clients) = match pairing {
            Some((pairing, listener)) => {
                let clients = tokio::spawn(Arc::clone(&pairing).serve(listener));
                (Some(pairing), Some(clients))
            }
            None => (None, None),
        };
        let serving = tokio::spawn(http::serve(
            Arc::clone(&endpoint.listener),
            endpoint.address,
            Arc::clone(&access),
            pairing.clone(),
            endpoint.project.clone(),
            self.limits,
        ));
        let service = Arc::downgrade(self);
        let served = Arc::clone(&access);
        let server = tokio::spawn(async move {
            if let Err(error) = serving.await {
                eprintln!("mcp: the server failed: {error}");
            }
            if let Some(service) = service.upgrade() {
                service.server_ended(&served);
            }
            // The access has ended here on each path, and the pairing ends with it.
            if let Some(clients) = clients {
                if let Err(error) = clients.await {
                    eprintln!("mcp: the pairing failed: {error}");
                }
            }
        });
        Running {
            endpoint,
            access,
            pairing,
            server,
        }
    }

    /// Reports the end of the server of `access` when nobody asked for it. A stop and a rotation
    /// take their server out of the state first, so the end of that server changes nothing here.
    fn server_ended(&self, access: &Arc<Access>) {
        {
            let mut state = self.lock();
            let is_current = state
                .running
                .as_ref()
                .is_some_and(|running| Arc::ptr_eq(&running.access, access));
            if !is_current {
                return;
            }
            state.running = None;
            state.failure = Some(McpErrorCode::Stopped.into());
            state.revision += 1;
        }
        eprintln!("mcp: the service ended by itself");
        (self.notify)();
    }

    /// Changes the state in one step, with a new revision.
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.lock();
        state.revision += 1;
        change(&mut state)
    }

    /// Locks the state, and keeps it when a thread panicked while it held the lock: each change is
    /// a few plain assignments.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks the service as busy until its drop, so also a call that ends early leaves it free.
struct Busy<'a>(&'a McpService);

impl<'a> Busy<'a> {
    fn begin(service: &'a McpService) -> Self {
        service.change(|state| state.busy = true);
        Self(service)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.change(|state| state.busy = false);
    }
}

/// Finds the folders that `permissions` need ([`Folders::open`]). A folder on a network can answer late,
/// so this does not hold up the other tasks. It writes nothing to the log, because a path is private.
async fn open_folders(permissions: McpPermissions, named: McpFolders) -> Option<Folders> {
    tokio::task::spawn_blocking(move || Folders::open(permissions, &named))
        .await
        .ok()
        .flatten()
}

/// The failure to get the project of the main window. The system gave no text for it, so only the log
/// has the name of `error`, which holds nothing that the page sent.
fn no_project(error: ProjectError) -> Failure {
    eprintln!("mcp: the main window gave no access to its project: {error:?}");
    McpErrorCode::ProjectUnavailable.into()
}

/// The failure of a call of the system: the port, its address or the random bytes of a token.
///
/// The windows show the text of `error`, so it must come from these alone. No request of a client,
/// no data of a project and no token may be in it.
fn start_failed(error: impl Display) -> Failure {
    let detail = error.to_string();
    eprintln!("mcp: the service did not start: {detail}");
    Failure {
        code: McpErrorCode::StartFailed,
        detail: Some(detail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::paths;
    use crate::mcp::tests::{
        folders, service_at, service_beside, service_on_a_free_port, status_with, Page, TestFolder,
    };
    use reqwest::StatusCode;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use tauri::async_runtime::block_on;

    #[test]
    fn the_system_gives_the_port_on_the_loopback_interface() {
        assert_eq!(ADDRESS.to_string(), "127.0.0.1:0");
    }

    #[test]
    fn the_status_has_the_wire_shape_that_the_pages_read() {
        let service = McpService::new(ProjectRequests::default(), || {});
        assert_eq!(
            serde_json::to_value(service.status()).expect("a status serializes"),
            serde_json::json!({
                "revision": 0,
                "running": false,
                "url": null,
                "busy": false,
                "error": null,
            })
        );
        for (code, name) in [
            (McpErrorCode::StartFailed, "startFailed"),
            (McpErrorCode::ProjectUnavailable, "projectUnavailable"),
            (McpErrorCode::Stopped, "stopped"),
            (McpErrorCode::NotRunning, "notRunning"),
            (McpErrorCode::FolderUnavailable, "folderUnavailable"),
        ] {
            assert_eq!(
                serde_json::to_value(McpError::from(code)).expect("an error serializes"),
                serde_json::json!({ "code": name })
            );
        }
    }

    #[test]
    fn the_status_has_the_text_of_the_system_only_with_the_failure_that_it_explains() {
        // A test cannot make the random source of the system fail, so this is the state alone.
        let mut state = State::default();
        assert_eq!(
            state.settle(Err(start_failed("no random bytes"))),
            Err(McpErrorCode::StartFailed)
        );
        assert_eq!(
            serde_json::to_value(state.status()).expect("a status serializes"),
            serde_json::json!({
                "revision": 0,
                "running": false,
                "url": null,
                "busy": false,
                "error": "startFailed",
                "detail": "no random bytes",
            })
        );

        // Another failure does not keep the text, and neither does a success.
        assert_eq!(
            state.settle(Err(McpErrorCode::Stopped.into())),
            Err(McpErrorCode::Stopped)
        );
        assert_eq!(state.status().detail, None);
        let _ = state.settle(Err(start_failed("no random bytes")));
        assert_eq!(
            state.settle(Err(no_project(ProjectError::Timeout))),
            Err(McpErrorCode::ProjectUnavailable)
        );
        assert_eq!(
            serde_json::to_value(state.status()).expect("a status serializes"),
            serde_json::json!({
                "revision": 0,
                "running": false,
                "url": null,
                "busy": false,
                "error": "projectUnavailable",
            })
        );
        let _ = state.settle(Err(start_failed("no random bytes")));
        assert_eq!(state.settle(Ok(())), Ok(()));
        let status = state.status();
        assert_eq!((status.error, status.detail), (None, None));
    }

    #[test]
    fn the_service_is_off_until_the_user_turns_it_on() {
        block_on(async {
            let (service, changes) = service_on_a_free_port();
            assert!(!service.status().running);
            assert_eq!(service.token(), Err(McpErrorCode::NotRunning.into()));
            assert_eq!(service.rotate().await, Err(McpErrorCode::NotRunning.into()));
            // A stop of a service that is off changes nothing.
            assert_eq!(service.set_enabled(false).await, Ok(service.status()));
            assert_eq!(service.status().revision, 0);
            assert_eq!(changes.load(Ordering::SeqCst), 0);
        });
    }

    #[test]
    fn each_change_has_a_new_revision_and_no_status_holds_the_token() {
        block_on(async {
            let (service, changes) = service_on_a_free_port();
            let mut last = service.status().revision;
            let mut newer = |status: &McpStatus| {
                assert!(status.revision > last, "{status:?}");
                assert!(!status.busy, "{status:?}");
                last = status.revision;
            };

            let started = service.set_enabled(true).await.expect("it starts");
            newer(&started);
            assert!(started.running);
            assert_eq!(started.error, None);
            let first = service.token().expect("it runs");

            let rotated = service.rotate().await.expect("it runs");
            newer(&rotated);
            assert!(rotated.running);
            assert_eq!(rotated.url, started.url);
            let second = service.token().expect("it runs");
            assert_ne!(first, second);
            let wire = serde_json::to_string(&rotated).expect("a status serializes");
            assert!(!wire.contains(&first) && !wire.contains(&second));

            let stopped = service.set_enabled(false).await.expect("it stops");
            newer(&stopped);
            assert_eq!((stopped.running, stopped.url), (false, None));
            assert_eq!(service.token(), Err(McpErrorCode::NotRunning.into()));
            assert_eq!(changes.load(Ordering::SeqCst), 3);

            // The next start does not bring an old token back.
            service.set_enabled(true).await.expect("it starts again");
            let third = service.token().expect("it runs");
            assert!(third != first && third != second);
            service.set_enabled(false).await.expect("it stops");
        });
    }

    #[test]
    fn a_change_is_busy_until_it_ends() {
        let (service, _) = service_on_a_free_port();
        let before = service.status().revision;
        let busy = Busy::begin(&service);
        let during = service.status();
        assert!(during.busy && during.revision > before);
        drop(busy);
        let after = service.status();
        assert!(!after.busy && after.revision > during.revision);
    }

    #[test]
    fn two_starts_at_a_time_give_one_service_with_one_token() {
        block_on(async {
            let (service, changes) = service_on_a_free_port();
            let (first, second) =
                tokio::join!(service.set_enabled(true), service.set_enabled(true));
            assert_eq!(first.expect("it starts").url, second.expect("it runs").url);
            assert_eq!(changes.load(Ordering::SeqCst), 1);
            service.set_enabled(false).await.expect("it stops");
        });
    }

    #[test]
    fn a_start_a_stop_and_a_rotation_run_in_the_order_of_the_calls() {
        block_on(async {
            let (service, _) = service_on_a_free_port();
            let (started, stopped, rotated) = tokio::join!(
                service.set_enabled(true),
                service.set_enabled(false),
                service.rotate()
            );
            assert!(started.is_ok());
            assert!(!stopped.expect("it stops").running);
            assert_eq!(rotated, Err(McpErrorCode::NotRunning.into()));
            let status = service.status();
            assert!(!status.running && !status.busy);
        });
    }

    #[test]
    fn a_start_that_fails_is_reported_and_the_next_start_can_succeed() {
        block_on(async {
            // A port that is taken is the failure that a test can make and repair.
            let other = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
            let address = other.local_addr().expect("the port is known");
            let cause = std::net::TcpListener::bind(address).expect_err("the port is taken");
            let (service, changes) = service_at(address, Limits::DEFAULT);

            assert_eq!(
                service.set_enabled(true).await,
                Err(McpErrorCode::StartFailed.into())
            );
            let status = service.status();
            assert!(!status.running && !status.busy);
            assert_eq!(status.error, Some(McpErrorCode::StartFailed));
            assert_eq!(status.detail, Some(cause.to_string()));
            assert_eq!(changes.load(Ordering::SeqCst), 1);

            // The switch goes back to off, and the error goes with its text.
            let off = service.set_enabled(false).await.expect("it is off");
            assert_eq!((off.error, off.detail), (None, None));
            assert_eq!(changes.load(Ordering::SeqCst), 2);

            // A start that succeeds right after one that failed clears them too.
            assert!(service.set_enabled(true).await.is_err());
            assert!(service.status().detail.is_some());
            drop(other);
            let on = service.set_enabled(true).await.expect("the port is free");
            assert_eq!(on.url, Some(format!("http://{address}/mcp")));
            assert_eq!((on.error, on.detail), (None, None));
            service.set_enabled(false).await.expect("it stops");
        });
    }

    #[test]
    fn a_start_with_no_project_opens_no_port_and_makes_no_token() {
        block_on(async {
            // The port is taken, so a start that came as far as the port would report that instead.
            let other = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
            let address = other.local_addr().expect("the port is known");
            let page = Page::new("one");
            page.show(None);
            let (service, changes) = service_beside(&page, address, Limits::DEFAULT);

            assert_eq!(
                service.set_enabled(true).await,
                Err(McpErrorCode::ProjectUnavailable.into())
            );
            let status = service.status();
            assert!(!status.running && !status.busy);
            assert_eq!(status.url, None);
            assert_eq!(status.error, Some(McpErrorCode::ProjectUnavailable));
            assert_eq!(status.detail, None);
            assert_eq!(service.token(), Err(McpErrorCode::NotRunning.into()));
            assert_eq!(changes.load(Ordering::SeqCst), 1);

            drop(other);
            page.show(Some(("one", 1)));
            let on = service.set_enabled(true).await.expect("it has a project");
            assert_eq!((on.running, on.error, on.detail), (true, None, None));
            service.set_enabled(false).await.expect("it stops");
        });
    }

    const FILES: McpPermissions = McpPermissions {
        files: true,
        ..NOTHING
    };
    const SAVE: McpPermissions = McpPermissions {
        save: true,
        ..NOTHING
    };
    const RENDER: McpPermissions = McpPermissions {
        render: true,
        ..NOTHING
    };
    const NOTHING: McpPermissions = McpPermissions {
        media: false,
        control: false,
        edit: false,
        export: false,
        files: false,
        save: false,
        recognize: false,
        render: false,
    };

    #[test]
    fn a_start_without_a_folder_that_it_needs_opens_nothing() {
        block_on(async {
            let page = Page::new("one");
            let (service, changes) = service_beside(&page, ADDRESS, Limits::DEFAULT);
            let folder = TestFolder::new();
            let film = folder.path().join("film.mp4");
            std::fs::write(&film, "film").expect("a new file");
            let missing = folder.path().join("missing");

            // The first refusal below must not keep this failure.
            page.show(None);
            assert!(service.set_enabled(true).await.is_err());
            assert!(service.status().error.is_some());
            page.show(Some(("one", 1)));
            page.take_heard();

            let is_folder = Some(folder.path());
            for (permissions, named) in [
                (FILES, folders(None, None)),
                (FILES, folders(None, is_folder)),
                (FILES, folders(Some(&missing), None)),
                (FILES, folders(Some(&film), None)),
                (SAVE, folders(is_folder, None)),
                (SAVE, folders(None, Some(&missing))),
                (RENDER, folders(is_folder, None)),
                (RENDER, folders(None, Some(&film))),
            ] {
                let before = changes.load(Ordering::SeqCst);
                let refused = service.set_enabled_in(true, permissions, named).await;
                assert_eq!(refused, Err(McpErrorCode::FolderUnavailable.into()));
                let status = service.status();
                assert!(!status.running && !status.busy, "{status:?}");
                assert_eq!((status.error, status.detail), (None, None));
                assert_eq!(service.token(), Err(McpErrorCode::NotRunning.into()));
                assert_eq!(changes.load(Ordering::SeqCst), before + 1);
            }
            assert!(page.take_heard().is_empty());

            let named = folders(is_folder, None);
            let started = service.set_enabled_in(true, FILES, named).await;
            assert!(started.expect("it has its folder").running);
            service.set_enabled(false).await.expect("it stops");
        });
    }

    /// The input folder and the output folder of the grant of a service that runs.
    fn folders_of(service: &McpService) -> (Option<PathBuf>, Option<PathBuf>) {
        let state = service.lock();
        let running = state.running.as_ref().expect("it runs");
        let project = &running.endpoint.project;
        (
            project.input_folder().map(Path::to_path_buf),
            project.output_folder().map(Path::to_path_buf),
        )
    }

    #[test]
    fn the_grant_has_only_the_folders_that_its_start_needs_and_keeps_them() {
        block_on(async {
            let (service, _) = service_on_a_free_port();
            let (first, second) = (TestFolder::new(), TestFolder::new());
            let missing = first.path().join("missing");
            let opened = |folder: &TestFolder| {
                let text = folder.path().to_str().expect("a path in Unicode");
                Some(paths::folder(text).expect("the folder is there"))
            };
            let (input, output) = (Some(first.path()), Some(second.path()));
            let recognize = McpPermissions {
                recognize: true,
                ..NOTHING
            };
            let all = McpPermissions {
                files: true,
                save: true,
                ..RENDER
            };
            for (permissions, named, kept) in [
                // A folder that no permission uses is not opened, so it can be missing.
                (NOTHING, folders(input, output), (None, None)),
                (recognize, folders(Some(&missing), None), (None, None)),
                (
                    FILES,
                    folders(input, Some(&missing)),
                    (opened(&first), None),
                ),
                (
                    SAVE,
                    folders(Some(&missing), output),
                    (None, opened(&second)),
                ),
                (RENDER, folders(None, output), (None, opened(&second))),
                (
                    all,
                    folders(input, output),
                    (opened(&first), opened(&second)),
                ),
            ] {
                let started = service.set_enabled_in(true, permissions, named).await;
                started.expect("it starts");
                assert_eq!(folders_of(&service), kept);
                // Neither another start nor a new token changes them.
                let other = folders(output, input);
                let same = service.set_enabled_in(true, all, other).await;
                assert_eq!(same.expect("it runs").permissions, permissions);
                assert_eq!(folders_of(&service), kept);
                service.rotate().await.expect("it runs");
                assert_eq!(folders_of(&service), kept);
                service.set_enabled(false).await.expect("it stops");
            }

            // The next start does not remember them.
            assert_eq!(
                service.set_enabled_with(true, FILES).await,
                Err(McpErrorCode::FolderUnavailable.into())
            );
        });
    }

    #[test]
    fn a_service_with_no_local_stream_runs_with_its_token_alone() {
        block_on(async {
            let (service, _) = service_on_a_free_port();
            let prepared = service.prepare(McpPermissions::default(), Folders::default());
            let (endpoint, mut opened) = prepared.await.expect("it opens");
            assert!(opened.pairing.is_some());
            // What a refusal of the system leaves.
            opened.pairing = None;
            service.change(|state| state.running = Some(service.run(endpoint, opened)));

            assert!(service.pairing().is_none() && service.refresh_code().is_none());
            assert!(!service.revoke_connection("client"));
            let url = service.status().url.expect("it runs");
            let token = service.token().expect("it runs");
            assert_eq!(status_with(&url, &token).await, StatusCode::OK);

            // The next token comes with another try.
            service.rotate().await.expect("it runs");
            assert!(service.pairing().is_some());
            service.set_enabled(false).await.expect("it stops");
        });
    }

    #[test]
    fn a_server_that_ends_by_itself_is_reported_once_and_its_access_ends() {
        block_on(async {
            let (service, changes) = service_on_a_free_port();
            service.set_enabled(true).await.expect("it starts");
            let access = {
                let state = service.lock();
                Arc::clone(&state.running.as_ref().expect("it runs").access)
            };

            service.server_ended(&access);
            let status = service.status();
            assert!(!status.running);
            assert_eq!(status.error, Some(McpErrorCode::Stopped));
            assert_eq!(status.detail, None);
            assert!(access.has_ended());
            assert_eq!(service.token(), Err(McpErrorCode::NotRunning.into()));
            assert_eq!(changes.load(Ordering::SeqCst), 2);

            // A later service is not the one that ended.
            let next = service.set_enabled(true).await.expect("it starts again");
            assert_eq!(next.error, None);
            service.server_ended(&access);
            assert_eq!(service.status(), next);
            assert_eq!(changes.load(Ordering::SeqCst), 3);
            service.set_enabled(false).await.expect("it stops");
        });
    }

    #[test]
    fn the_exit_ends_the_service_and_no_later_start_brings_it_back() {
        block_on(async {
            let (service, _) = service_on_a_free_port();
            service.set_enabled(true).await.expect("it starts");
            let access = {
                let state = service.lock();
                Arc::clone(&state.running.as_ref().expect("it runs").access)
            };

            service.close_for_exit();
            assert!(access.has_ended());
            assert!(!service.status().running);
            assert_eq!(
                service.set_enabled(true).await,
                Err(McpErrorCode::Stopped.into())
            );
            assert!(!service.status().running);
            // An exit passes through two handlers.
            service.close_for_exit();
        });
    }
}
