//! The pairing of a client with a code, for one period of access to the MCP service.
//!
//! The user copies a code such as `QC-K7MX-8256-3941` and gives it to an AI client. The first group
//! names the local stream of this service (`local`), and the eight digits are the secret. A client
//! that presents the code on that stream gets an [`Access`] of its own, with a token for `http`.
//!
//! # The code
//!
//! A code opens one access. It ends after [`CODE_TIME`], at its first use, after
//! [`MAX_WRONG_TRIES`] wrong tries, and when another code replaces it. One lock covers the check of a
//! code, so clients that try at the same time share the tries and cannot use one code twice. The same
//! lock covers the time of that check, and a new code together with the view that shows it.
//!
//! A stream carries one try, and [`Pace`] limits how fast the listener takes streams. This limits the
//! tries of all clients together, also the ones that are no wrong try of the code.
//!
//! # The end of an access
//!
//! The local stream stays open after the handshake. The access of a client ends when that stream
//! closes or carries anything more, when the user revokes it, and with the token of the service. The
//! last one needs no step here, because each access is within the one that the service has.
//!
//! No code, token or text of a client goes to the log, and the types that hold one have no `Debug`.

use super::access::{random_hex, Access};
use super::http::is_failure_of_the_client;
use super::local::Listener;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// The time in which a client can use a code.
const CODE_TIME: Duration = Duration::from_secs(120);

/// The wrong tries that end a code.
const MAX_WRONG_TRIES: u32 = 5;

/// The number of codes that have eight digits.
const CODES: u32 = 100_000_000;

/// The codes that the pairing remembers after their end. See [`State::redeem`] and [`State::issue`].
const MAX_RETIRED: usize = 8;

/// The random numbers that a new code may take. More than one is almost never necessary.
const MAX_DRAWS: usize = 8;

/// The clients that can be paired at a time.
const MAX_SESSIONS: usize = 8;

/// The handshakes that can be under way at a time. Later clients wait in the queue of the system.
const MAX_HANDSHAKES: usize = 8;

/// The clients that can come at once before [`CLIENT_INTERVAL`] applies.
const CLIENT_BURST: u32 = 16;

/// The time between two clients after a burst.
const CLIENT_INTERVAL: Duration = Duration::from_millis(250);

/// The time for a whole handshake.
const HANDSHAKE_TIME: Duration = Duration::from_secs(5);

/// The longest line of a client, with its line end.
const MAX_LINE_BYTES: usize = 1024;

/// The longest name of a client in the AI window, in characters.
const MAX_CLIENT_CHARS: usize = 40;

/// The characters of the first group of a code. Their number is a power of two, so each one is
/// equally probable. The letters I and O and the digits 0 and 1 are missing, because they look alike.
const INSTANCE_CHARS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// The names that a start tries before it gives up. Another QuipClip can have the first one.
const MAX_BIND_TRIES: usize = 8;

/// How often in a row the listener may fail before the pairing ends.
const MAX_ACCEPT_FAILURES: u32 = 50;

/// The wait after a failure of the listener.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

/// What the AI window shows of the pairing. It has the code, so it has no `Debug`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingView {
    /// The code that a client can use now, or `None` after its end.
    code: Option<String>,
    /// The rest of the time of the code, or 0 with no code.
    remaining_ms: u64,
    connections: Vec<PairedClient>,
}

/// A client that is paired now.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PairedClient {
    /// Names the client in [`Pairing::revoke`]. It opens nothing.
    id: String,
    /// The name that the client gave itself, after [`clean_name`].
    client: String,
    /// The time of the handshake, in milliseconds of the Unix epoch.
    connected_at_ms: u64,
}

/// The one line of a client.
#[derive(Deserialize)]
struct Hello {
    code: String,
    #[serde(default)]
    client: String,
}

/// The one line for a client.
#[derive(Serialize)]
#[serde(untagged)]
enum Reply<'a> {
    Paired {
        id: &'a str,
        port: u16,
        token: &'a str,
    },
    Refused {
        error: Refusal,
    },
}

/// Why a client did not get an access. It does not tell which part of a code was wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Refusal {
    InvalidCode,
    Unavailable,
    TooManyConnections,
}

/// One time on the two clocks that limit a code. The steady clock stands still while a Mac sleeps,
/// and the wall clock can be set, so neither one is enough alone.
#[derive(Clone, Copy)]
struct Moment {
    steady: Instant,
    wall: SystemTime,
}

impl Moment {
    fn now() -> Self {
        Self {
            steady: Instant::now(),
            wall: SystemTime::now(),
        }
    }
}

/// The digits of the code that a client can use now.
struct Code {
    digits: u32,
    issued: Moment,
    wrong_tries: u32,
}

impl Code {
    /// The rest of the time by the clock that is ahead. There is none when the wall clock is behind
    /// the start of the code, because it can no longer tell how long a sleep was.
    fn remaining(&self, now: Moment) -> Duration {
        let steady = now.steady.saturating_duration_since(self.issued.steady);
        let wall = now.wall.duration_since(self.issued.wall);
        CODE_TIME.saturating_sub(steady.max(wall.unwrap_or(CODE_TIME)))
    }
}

/// Spaces out the clients that the listener takes. It keeps one time, whatever their number is.
#[derive(Default)]
struct Pace {
    /// When the whole burst is free again. Each client moves it by [`CLIENT_INTERVAL`].
    full_at: Option<Instant>,
}

impl Pace {
    /// Takes the place of one more client, and gives the time that this client must wait.
    fn book(&mut self, now: Instant) -> Duration {
        let full_at = self.full_at.map_or(now, |full_at| full_at.max(now));
        self.full_at = Some(full_at + CLIENT_INTERVAL);
        full_at
            .saturating_duration_since(now)
            .saturating_sub(CLIENT_INTERVAL * (CLIENT_BURST - 1))
    }
}

/// The access of one client.
struct Session {
    id: String,
    client: String,
    connected_at_ms: u64,
    access: Arc<Access>,
}

#[derive(Default)]
struct State {
    code: Option<Code>,
    /// The last codes that ended, the oldest one first.
    retired: VecDeque<u32>,
    sessions: Vec<Session>,
    pace: Pace,
}

impl State {
    /// Ends the current code and makes another one from `draw`. It draws again for the digits of a
    /// code that ended lately, so a client that repeats an old code cannot open the new one. With no
    /// other digits there is no code.
    fn issue(&mut self, now: Moment, mut draw: impl FnMut() -> Result<u32, getrandom::Error>) {
        self.retire();
        for _ in 0..MAX_DRAWS {
            match draw() {
                Ok(digits) if self.retired.contains(&digits) => {}
                Ok(digits) => {
                    self.code = Some(Code {
                        digits,
                        issued: now,
                        wrong_tries: 0,
                    });
                    return;
                }
                Err(error) => {
                    eprintln!("mcp: there is no new code: {error}");
                    return;
                }
            }
        }
        eprintln!("mcp: there is no new code: the random numbers repeat");
    }

    /// Ends the current code.
    fn retire(&mut self) {
        let Some(code) = self.code.take() else {
            return;
        };
        if self.retired.len() == MAX_RETIRED {
            self.retired.pop_front();
        }
        self.retired.push_back(code.digits);
    }

    fn retire_expired(&mut self, now: Moment) {
        if self
            .code
            .as_ref()
            .is_some_and(|code| code.remaining(now).is_zero())
        {
            self.retire();
        }
    }

    /// True when `digits` are the current code, which ends with that. Other digits are a wrong try,
    /// but not the digits of a code that ended: a client that repeats an old code must not use up the
    /// tries of the new one.
    fn redeem(&mut self, digits: u32, now: Moment) -> bool {
        self.retire_expired(now);
        let Some(code) = &mut self.code else {
            return false;
        };
        if code.digits == digits {
            self.retire();
            return true;
        }
        if !self.retired.contains(&digits) {
            code.wrong_tries += 1;
            if code.wrong_tries >= MAX_WRONG_TRIES {
                self.retire();
            }
        }
        false
    }
}

/// The code and the paired clients of one [`Access`] of the service.
pub(super) struct Pairing {
    /// The name of the local stream, which is the first group of each code.
    instance: String,
    /// The port of the HTTP server, for the clients that pair.
    port: u16,
    /// Comes with the end of the access of the service, or when the listener fails for good. The
    /// access of each client is within it.
    end: CancellationToken,
    state: Mutex<State>,
}

impl Pairing {
    /// Opens a local stream for the clients of the service at `port`, and makes the first code. The
    /// pairing ends with `access`. It gives none when the system refuses, and the service then runs
    /// with its own token alone. A Tokio runtime must run the caller.
    pub(super) fn open(access: &Access, port: u16) -> Option<(Arc<Self>, Listener)> {
        match bind_a_free_name(Listener::bind) {
            Ok((instance, listener)) => {
                let pairing = Self::new(instance, access, port);
                pairing.refresh();
                Some((Arc::new(pairing), listener))
            }
            Err(error) => {
                // The text of the error can have the name of the stream, so only its kind is here.
                eprintln!("mcp: no client can pair: {:?}", error.kind());
                None
            }
        }
    }

    fn new(instance: String, access: &Access, port: u16) -> Self {
        Self {
            instance,
            port,
            end: access.end_signal(),
            state: Mutex::default(),
        }
    }

    /// Answers the clients of `listener` until the pairing ends. Each stream is closed when this
    /// returns, and each client has lost its access.
    pub(super) async fn serve(self: Arc<Self>, listener: Listener) {
        let mut clients = JoinSet::new();
        tokio::select! {
            biased;
            () = self.end.cancelled() => {}
            () = self.accept_clients(listener, &mut clients) => {
                eprintln!("mcp: the pairing ended by itself");
            }
        }
        self.end.cancel();
        clients.shutdown().await;
    }

    /// Starts a task for each client. It returns only when the listener fails for good.
    async fn accept_clients(self: &Arc<Self>, mut listener: Listener, clients: &mut JoinSet<()>) {
        let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
        let mut failures = 0;
        while failures < MAX_ACCEPT_FAILURES {
            // The set keeps a finished task until something takes it out.
            while clients.try_join_next().is_some() {}
            let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
                return;
            };
            match listener.accept().await {
                Ok(stream) => {
                    failures = 0;
                    // The later clients wait in the queue of the system meanwhile.
                    let wait = self.lock().pace.book(Instant::now());
                    tokio::time::sleep(wait).await;
                    clients.spawn(Arc::clone(self).attend(stream, slot));
                }
                Err(error) => {
                    if !is_failure_of_the_client(&error) {
                        failures += 1;
                        eprintln!("mcp: a client could not pair: {:?}", error.kind());
                    }
                    tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                }
            }
        }
    }

    /// Does the handshake of a client, and holds its access while `stream` is open. `slot` is for the
    /// handshake alone.
    async fn attend<S>(self: Arc<Self>, mut stream: S, slot: OwnedSemaphorePermit)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        // A handshake that runs out of time drops its lease, if it has one already.
        let handshake = self.shake_hands(&mut stream);
        let Ok(Some(lease)) = tokio::time::timeout(HANDSHAKE_TIME, handshake).await else {
            return;
        };
        drop(slot);
        lease.hold(stream).await;
    }

    /// Reads the line of a client and answers it. It gives none when the client got no access.
    async fn shake_hands<S>(self: &Arc<Self>, stream: &mut S) -> Option<Lease>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let paired = match read_line(stream).await.ok()? {
            Some(line) => self.pair(&line, Moment::now),
            None => Err(Refusal::InvalidCode),
        };
        let reply = match &paired {
            Ok(lease) => Reply::Paired {
                id: &lease.id,
                port: self.port,
                token: lease.access.token(),
            },
            Err(error) => Reply::Refused { error: *error },
        };
        let mut reply = serde_json::to_vec(&reply).ok()?;
        reply.push(b'\n');
        stream.write_all(&reply).await.ok()?;
        stream.flush().await.ok()?;
        if paired.is_err() {
            // The client closes the stream first, so it can always read why it was refused. The limit
            // of the handshake covers this wait too.
            let mut rest = [0_u8; 64];
            while matches!(stream.read(&mut rest).await, Ok(1..)) {}
        }
        paired.ok()
    }

    /// Gives an access for the right code. The limit of the clients comes before the code, so an
    /// answer about it tells nothing about the code and leaves the code as it is.
    ///
    /// This and the other functions with a `clock` read it under the lock. A time from before the
    /// lock could be older than a code that came meanwhile, and would end that code.
    fn pair(
        self: &Arc<Self>,
        line: &[u8],
        clock: impl FnOnce() -> Moment,
    ) -> Result<Lease, Refusal> {
        let hello: Hello = serde_json::from_slice(line).map_err(|_| Refusal::InvalidCode)?;
        let mut state = self.lock();
        if self.end.is_cancelled() {
            return Err(Refusal::Unavailable);
        }
        if state.sessions.len() >= MAX_SESSIONS {
            return Err(Refusal::TooManyConnections);
        }
        let digits = self.digits_of(&hello.code).ok_or(Refusal::InvalidCode)?;
        if !state.redeem(digits, clock()) {
            return Err(Refusal::InvalidCode);
        }
        let access = Access::within(&self.end).map_err(|_| Refusal::Unavailable)?;
        let access = Arc::new(access);
        let id = random_hex::<16>().map_err(|_| Refusal::Unavailable)?;
        state.sessions.push(Session {
            id: id.clone(),
            client: clean_name(&hello.client),
            connected_at_ms: unix_time_ms(),
            access: Arc::clone(&access),
        });
        Ok(Lease {
            pairing: Arc::clone(self),
            id,
            access,
        })
    }

    /// The access of the paired client with this token.
    pub(super) fn access_of(&self, token: &[u8]) -> Option<Arc<Access>> {
        self.lock()
            .sessions
            .iter()
            .find(|session| session.access.admits(token))
            .map(|session| Arc::clone(&session.access))
    }

    /// Ends the access of the client `id`. It gives false when no such client is paired.
    pub(super) fn revoke(&self, id: &str) -> bool {
        let mut state = self.lock();
        let Some(index) = state.sessions.iter().position(|session| session.id == id) else {
            return false;
        };
        state.sessions.remove(index).access.end();
        true
    }

    /// What the AI window shows now, or `None` after the end of the pairing.
    pub(super) fn view(&self) -> Option<PairingView> {
        self.view_with(Moment::now)
    }

    /// Replaces the code by a new one with its whole time. The paired clients stay.
    pub(super) fn refresh(&self) -> Option<PairingView> {
        self.refresh_with(Moment::now, random_digits)
    }

    fn view_with(&self, clock: impl FnOnce() -> Moment) -> Option<PairingView> {
        let mut state = self.lock();
        self.view_of(&mut state, clock())
    }

    /// Makes a code from `draw` and shows it. Both are under one lock, so two calls at the same time
    /// never show the same code.
    fn refresh_with(
        &self,
        clock: impl FnOnce() -> Moment,
        draw: impl FnMut() -> Result<u32, getrandom::Error>,
    ) -> Option<PairingView> {
        let mut state = self.lock();
        let now = clock();
        state.issue(now, draw);
        self.view_of(&mut state, now)
    }

    fn view_of(&self, state: &mut State, now: Moment) -> Option<PairingView> {
        if self.end.is_cancelled() {
            return None;
        }
        state.retire_expired(now);
        let code = state.code.as_ref();
        Some(PairingView {
            code: code.map(|code| self.text_of(code.digits)),
            remaining_ms: code.map_or(0, |code| millis(code.remaining(now))),
            connections: state
                .sessions
                .iter()
                .map(|session| PairedClient {
                    id: session.id.clone(),
                    client: session.client.clone(),
                    connected_at_ms: session.connected_at_ms,
                })
                .collect(),
        })
    }

    fn text_of(&self, digits: u32) -> String {
        let (first, second) = (digits / 10_000, digits % 10_000);
        format!("QC-{}-{first:04}-{second:04}", self.instance)
    }

    /// The digits of a code for this service. A text of another form, or with the name of another
    /// service, gives none. It is no try, because it cannot be the code.
    fn digits_of(&self, code: &str) -> Option<u32> {
        let (first, second) = code
            .strip_prefix("QC-")?
            .strip_prefix(self.instance.as_str())?
            .strip_prefix('-')?
            .split_once('-')?;
        let number = |group: &str| {
            let is_group = group.len() == 4 && group.bytes().all(|byte| byte.is_ascii_digit());
            is_group.then(|| group.parse::<u32>().ok()).flatten()
        };
        Some(number(first)? * 10_000 + number(second)?)
    }

    /// Locks the state. A panic cannot leave it half changed, so a poisoned lock is still good.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The access of a client for as long as its stream is open. Its drop ends the access.
struct Lease {
    pairing: Arc<Pairing>,
    id: String,
    access: Arc<Access>,
}

impl Lease {
    /// Waits for the end of the access or of `stream`. A client has nothing more to say, so any data
    /// is an end too. The access ends before the stream closes.
    async fn hold<S: AsyncRead + Unpin>(self, mut stream: S) {
        let mut rest = [0_u8; 1];
        tokio::select! {
            biased;
            () = self.access.ended() => {}
            _ = stream.read(&mut rest) => {}
        }
        drop(self);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.pairing.revoke(&self.id);
    }
}

/// Reads the one line of a client, without its end. It gives none for a line that is too long and
/// for one with data after it. An error is a client that went away.
async fn read_line<S: AsyncRead + Unpin>(stream: &mut S) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::with_capacity(MAX_LINE_BYTES);
    let mut stream = stream.take(MAX_LINE_BYTES as u64);
    loop {
        if stream.read_buf(&mut line).await? == 0 {
            // The end of the stream, or the limit.
            return if line.len() == MAX_LINE_BYTES {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        if let Some(end) = line.iter().position(|byte| *byte == b'\n') {
            let is_all = end + 1 == line.len();
            line.truncate(end);
            return Ok(is_all.then_some(line));
        }
    }
}

/// Binds a random name with `bind`, and gives it. A name that is taken leads to another one, up to
/// [`MAX_BIND_TRIES`].
fn bind_a_free_name<L>(bind: impl Fn(&str) -> io::Result<L>) -> io::Result<(String, L)> {
    for _ in 0..MAX_BIND_TRIES {
        let instance = random_instance().map_err(|error| io::Error::other(error.to_string()))?;
        match bind(&instance) {
            Ok(listener) => return Ok((instance, listener)),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AddrInUse.into())
}

/// Four random characters of [`INSTANCE_CHARS`].
fn random_instance() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes)?;
    Ok(bytes
        .iter()
        .map(|byte| char::from(INSTANCE_CHARS[usize::from(*byte) % INSTANCE_CHARS.len()]))
        .collect())
}

/// A random number below [`CODES`].
fn random_digits() -> Result<u32, getrandom::Error> {
    loop {
        let mut bytes = [0_u8; 4];
        getrandom::fill(&mut bytes)?;
        if let Some(digits) = digits_from(u32::from_ne_bytes(bytes)) {
            return Ok(digits);
        }
    }
}

/// The code for a random number. It gives none for the numbers above the last whole multiple of
/// [`CODES`], because they would make the low codes more probable.
fn digits_from(random: u32) -> Option<u32> {
    const LIMIT: u32 = u32::MAX / CODES * CODES;
    (random < LIMIT).then_some(random % CODES)
}

/// The name of a client as the AI window can show it. The client chooses the name, so only letters,
/// digits and a few signs stay. That leaves no control character and none that changes the direction
/// of the text. The four fillers count as letters, but nobody can see them.
fn clean_name(name: &str) -> String {
    let is_visible = |character: &char| {
        (character.is_alphanumeric() || "-_.()+/".contains(*character))
            && !matches!(
                *character,
                '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}'
            )
    };
    let words: Vec<String> = name
        .split_whitespace()
        .map(|word| word.chars().filter(is_visible).collect::<String>())
        .filter(|word| !word.is_empty())
        .collect();
    let short: String = words.join(" ").chars().take(MAX_CLIENT_CHARS).collect();
    short.trim_end().to_owned()
}

pub(super) fn unix_time_ms() -> u64 {
    millis(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

pub(super) fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
