//! Tests of the code alone, and of clients that pair over the real local stream and then use the real
//! HTTP server.

use super::*;
use crate::mcp::local;
use crate::mcp::project::tests::{broker, reply, take_next};
use crate::mcp::service::McpService;
use crate::mcp::tests::{
    read, running, service_beside, start, start_with, status_with, tool_call, Page, ACTIONS,
    FREE_PORT, LONG, TEST_LIMIT,
};
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::cell::RefCell;
use tauri::async_runtime::block_on;
use tokio::task::JoinHandle;

fn access() -> Access {
    Access::new().expect("the system gives random bytes")
}

impl Moment {
    /// The time after `steady` on the one clock and `wall` on the other one.
    fn after(self, steady: Duration, wall: Duration) -> Self {
        Self {
            steady: self.steady + steady,
            wall: self.wall + wall,
        }
    }
}

/// A time later on both clocks.
impl std::ops::Add<Duration> for Moment {
    type Output = Self;

    fn add(self, time: Duration) -> Self {
        self.after(time, time)
    }
}

impl Pairing {
    fn issue(&self, now: Moment) {
        self.refresh_with(|| now, random_digits);
    }

    fn view_at(&self, now: Moment) -> Option<PairingView> {
        self.view_with(|| now)
    }
}

/// A pairing with no stream and with a code from `now`.
fn pairing(access: &Access, now: Moment) -> Arc<Pairing> {
    let pairing = Pairing::new("K7MX".to_owned(), access, 12345);
    pairing.issue(now);
    Arc::new(pairing)
}

fn code_at(pairing: &Pairing, now: Moment) -> Option<String> {
    pairing.view_at(now).expect("the pairing runs").code
}

/// The code of `pairing` with other digits, which differ for each `step` below [`CODES`].
fn wrong_code(pairing: &Pairing, code: &str, step: u32) -> String {
    let digits = pairing.digits_of(code).expect("the code has its form");
    pairing.text_of((digits + step) % CODES)
}

fn try_code(pairing: &Arc<Pairing>, code: &str, now: Moment) -> Result<Lease, Refusal> {
    let line = json!({ "code": code, "client": "Codex" }).to_string();
    pairing.pair(line.as_bytes(), || now)
}

#[test]
fn a_code_names_the_stream_and_has_eight_digits_and_its_whole_time() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let code = code_at(&pairing, now).expect("there is a code");
    let digits = pairing.digits_of(&code).expect("the code has its form");
    assert_eq!(pairing.text_of(digits), code);
    assert_eq!(pairing.text_of(42), "QC-K7MX-0000-0042");
    assert_eq!(pairing.digits_of("QC-K7MX-8256-3941"), Some(82_563_941));
    for other in [
        "",
        "8256-3941",
        "QC-K7MZ-8256-3941",
        "qc-k7mx-8256-3941",
        "QC-K7MX-82563941",
        "QC-K7MX-8256-394",
        "QC-K7MX-8256-+941",
        "QC-K7MX-8256-3941-1",
        " QC-K7MX-8256-3941",
    ] {
        assert_eq!(pairing.digits_of(other), None, "{other:?}");
    }

    let view = |now| serde_json::to_value(pairing.view_at(now)).expect("a view serializes");
    assert_eq!(
        view(now),
        json!({ "code": code, "remainingMs": 120_000, "connections": [] })
    );
    assert_eq!(
        view(now + CODE_TIME),
        json!({ "code": null, "remainingMs": 0, "connections": [] })
    );
}

#[test]
fn a_code_ends_after_its_time() {
    let (access, now) = (access(), Moment::now());
    let last = now + (CODE_TIME - Duration::from_millis(1));
    for (time, is_open) in [(last, true), (now + CODE_TIME, false)] {
        let pairing = pairing(&access, now);
        let code = code_at(&pairing, now).expect("there is a code");
        assert_eq!(try_code(&pairing, &code, time).is_ok(), is_open);
    }
}

#[test]
fn a_code_ends_by_the_clock_that_is_ahead_or_with_a_wall_clock_from_before_it() {
    let (access, now) = (access(), Moment::now());
    let tick = Duration::from_millis(1);
    let last = CODE_TIME - tick;
    let set_back = Moment {
        steady: now.steady + tick,
        wall: now.wall - tick,
    };
    for (time, remaining_ms) in [
        (now.after(last, last), 1),
        (now.after(CODE_TIME, CODE_TIME), 0),
        // The steady clock stood still while the computer slept.
        (now.after(tick, last), 1),
        (now.after(tick, CODE_TIME), 0),
        (now.after(Duration::ZERO, 100 * CODE_TIME), 0),
        // The wall clock was set back, to a time after the start of the code and to one before it.
        (now.after(last, tick), 1),
        (now.after(CODE_TIME, tick), 0),
        (set_back, 0),
    ] {
        let is_open = remaining_ms > 0;
        // The view and the try each find the end by themselves, so each one has its own pairing.
        let (shown, tried) = (pairing(&access, now), pairing(&access, now));
        let view = shown.view_at(time).expect("the pairing runs");
        assert_eq!(view.code.is_some(), is_open);
        assert_eq!(view.remaining_ms, remaining_ms);
        let code = code_at(&tried, now).expect("there is a code");
        assert_eq!(try_code(&tried, &code, time).is_ok(), is_open);

        // A code that ended does not come back with the clock.
        assert_eq!(code_at(&shown, now).is_some(), is_open);
        assert!(try_code(&tried, &code, now).is_err());
    }
}

#[test]
fn a_new_code_is_never_one_that_ended_lately() {
    let (access, now) = (access(), Moment::now());
    let pairing = Arc::new(Pairing::new("K7MX".to_owned(), &access, 12345));
    // Draws `numbers` in their order, and gives the code with the numbers that are left.
    let refresh = |now: Moment, numbers: &[u32]| {
        let mut numbers = numbers.iter().copied();
        let draw = || numbers.next().ok_or(getrandom::Error::UNSUPPORTED);
        let view = pairing.refresh_with(|| now, draw).expect("it runs");
        assert_eq!(view.remaining_ms > 0, view.code.is_some());
        (view.code, numbers.len())
    };
    let text = |digits| Some(pairing.text_of(digits));

    assert_eq!(refresh(now, &[1, 2]), (text(1), 1));
    // The first code was replaced, the second one is used, and the third one runs out of time.
    assert_eq!(refresh(now, &[1, 1, 2]), (text(2), 0));
    assert!(try_code(&pairing, &pairing.text_of(2), now).is_ok());
    assert_eq!(refresh(now, &[2, 1, 3]), (text(3), 0));
    let later = now + CODE_TIME;
    assert_eq!(code_at(&pairing, later), None);
    assert_eq!(refresh(later, &[3, 2, 1, 4]), (text(4), 0));

    // With no other number, or no number at all, there is no code. The old one has ended too.
    assert_eq!(refresh(later, &[4; MAX_DRAWS + 1]), (None, 1));
    assert!(try_code(&pairing, &pairing.text_of(4), later).is_err());
    assert_eq!(refresh(later, &[5]), (text(5), 0));
    assert_eq!(refresh(later, &[]), (None, 0));
    assert!(try_code(&pairing, &pairing.text_of(5), later).is_err());
    assert_eq!(refresh(later, &[6]), (text(6), 0));
    assert!(try_code(&pairing, &pairing.text_of(6), later).is_ok());
}

#[test]
fn requests_at_the_same_time_each_show_a_code_of_their_own() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let mut codes: Vec<String> = std::thread::scope(|scope| {
        let requests: Vec<_> = (0..MAX_RETIRED)
            .map(|_| scope.spawn(|| pairing.refresh_with(|| now, random_digits)))
            .collect();
        requests
            .into_iter()
            .map(|request| {
                let view = request.join().expect("no request panics");
                view.and_then(|view| view.code).expect("there is a code")
            })
            .collect()
    });
    let current = code_at(&pairing, now).expect("there is a code");
    assert!(codes.contains(&current));
    codes.sort();
    codes.dedup();
    assert_eq!(codes.len(), MAX_RETIRED);
}

#[test]
fn the_time_of_a_check_is_never_older_than_the_code() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    // No other code can come between this time and the use of it.
    let clock = || {
        assert!(pairing.state.try_lock().is_err());
        now
    };
    let view = pairing.refresh_with(clock, random_digits);
    let code = view.and_then(|view| view.code).expect("there is a code");
    assert!(pairing.view_with(clock).is_some());
    let line = json!({ "code": code }).to_string();
    assert!(pairing.pair(line.as_bytes(), clock).is_ok());
}

#[test]
fn clients_come_at_a_pace_after_a_burst() {
    let mut pace = Pace::default();
    let mut now = Instant::now();
    for _ in 0..2 {
        for _ in 0..CLIENT_BURST {
            assert_eq!(pace.book(now), Duration::ZERO);
        }
        for _ in 0..100 {
            let wait = pace.book(now);
            assert_eq!(wait, CLIENT_INTERVAL);
            now += wait;
        }
        // A long rest gives one burst back, and no more.
        now += CODE_TIME * 100;
    }
}

#[test]
fn clients_at_the_same_time_cannot_use_one_code_twice() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let code = code_at(&pairing, now).expect("there is a code");
    let results: Vec<_> = std::thread::scope(|scope| {
        let clients: Vec<_> = (0..MAX_SESSIONS)
            .map(|_| scope.spawn(|| try_code(&pairing, &code, now)))
            .collect();
        clients
            .into_iter()
            .map(|client| client.join().expect("no client panics"))
            .collect()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(code_at(&pairing, now), None);
}

#[test]
fn clients_at_the_same_time_share_the_wrong_tries() {
    let (access, now) = (access(), Moment::now());
    for (tries, is_open) in [(MAX_WRONG_TRIES - 1, true), (MAX_WRONG_TRIES, false)] {
        let pairing = pairing(&access, now);
        let code = code_at(&pairing, now).expect("there is a code");
        std::thread::scope(|scope| {
            for step in 1..=tries {
                let wrong = wrong_code(&pairing, &code, step);
                let pairing = &pairing;
                scope.spawn(move || {
                    let refusal = try_code(pairing, &wrong, now).err();
                    assert_eq!(refusal, Some(Refusal::InvalidCode));
                });
            }
        });
        assert_eq!(code_at(&pairing, now).is_some(), is_open);
        assert_eq!(try_code(&pairing, &code, now).is_ok(), is_open);
    }
}

#[test]
fn an_old_code_or_another_text_does_not_use_up_the_tries() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let old = code_at(&pairing, now).expect("there is a code");
    for step in 1..MAX_WRONG_TRIES {
        assert!(try_code(&pairing, &wrong_code(&pairing, &old, step), now).is_err());
    }

    // The new code has all of its tries and all of its time.
    let later = now + CODE_TIME / 2;
    pairing.issue(later);
    let new = code_at(&pairing, later).expect("there is a code");
    assert_ne!(new, old);
    for _ in 0..2 * MAX_WRONG_TRIES {
        for other in [old.as_str(), "QC-ABCD-1234-5678", "code"] {
            let refusal = try_code(&pairing, other, later).err();
            assert_eq!(refusal, Some(Refusal::InvalidCode));
        }
    }
    for step in 1..MAX_WRONG_TRIES {
        assert!(try_code(&pairing, &wrong_code(&pairing, &new, step), later).is_err());
    }
    let last = later + (CODE_TIME - Duration::from_millis(1));
    assert!(try_code(&pairing, &new, last).is_ok());
}

#[test]
fn a_full_pairing_refuses_a_client_and_keeps_the_code() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let mut leases = Vec::new();
    for _ in 0..MAX_SESSIONS {
        pairing.issue(now);
        let code = code_at(&pairing, now).expect("there is a code");
        leases.push(try_code(&pairing, &code, now).expect("there is a place"));
    }
    pairing.issue(now);
    let code = code_at(&pairing, now).expect("there is a code");
    // The answer is the same for a wrong code, so it tells nothing about the right one.
    for tried in [&code, &wrong_code(&pairing, &code, 1)] {
        for _ in 0..2 * MAX_WRONG_TRIES {
            let refusal = try_code(&pairing, tried, now).err();
            assert_eq!(refusal, Some(Refusal::TooManyConnections));
        }
    }
    assert_eq!(code_at(&pairing, now), Some(code.clone()));

    let left = leases.pop().expect("a client is paired");
    let access = Arc::clone(&left.access);
    drop(left);
    assert!(access.has_ended());
    assert!(try_code(&pairing, &code, now).is_ok());
}

#[test]
fn the_end_of_the_service_ends_the_pairing_and_each_client() {
    let (access, now) = (access(), Moment::now());
    let pairing = pairing(&access, now);
    let code = code_at(&pairing, now).expect("there is a code");
    let lease = try_code(&pairing, &code, now).expect("the code is right");
    let token = lease.access.token().as_bytes();
    assert!(pairing.access_of(token).is_some());
    assert!(pairing.access_of(access.token().as_bytes()).is_none());
    pairing.issue(now);
    let next = code_at(&pairing, now).expect("there is a code");

    access.end();
    assert!(lease.access.has_ended());
    assert!(pairing.access_of(token).is_none());
    assert!(pairing.view_at(now).is_none() && pairing.refresh().is_none());
    let refusal = try_code(&pairing, &next, now).err();
    assert_eq!(refusal, Some(Refusal::Unavailable));
}

#[test]
fn each_code_is_equally_probable() {
    for (random, digits) in [
        (0, Some(0)),
        (99_999_999, Some(99_999_999)),
        (100_000_000, Some(0)),
        (4_199_999_999, Some(99_999_999)),
        // The numbers from here on would give only the codes up to 9496-7295.
        (4_200_000_000, None),
        (u32::MAX, None),
    ] {
        assert_eq!(digits_from(random), digits, "{random}");
    }
    let instance = random_instance().expect("the system gives random bytes");
    assert_eq!(instance.len(), 4);
    assert!(instance.bytes().all(|byte| INSTANCE_CHARS.contains(&byte)));
}

#[test]
fn a_name_that_is_taken_leads_to_another_one_a_few_times() {
    let tried = RefCell::new(Vec::new());
    let bind = |free_after: usize, kind: io::ErrorKind| {
        tried.borrow_mut().clear();
        bind_a_free_name(|name| {
            tried.borrow_mut().push(name.to_owned());
            if tried.borrow().len() > free_after {
                Ok(())
            } else {
                Err(kind.into())
            }
        })
    };

    let (name, ()) = bind(3, io::ErrorKind::AddrInUse).expect("the fourth name is free");
    assert_eq!(tried.borrow().len(), 4);
    assert_eq!(tried.borrow().last(), Some(&name));

    assert!(bind(usize::MAX, io::ErrorKind::AddrInUse).is_err());
    assert_eq!(tried.borrow().len(), MAX_BIND_TRIES);

    // Another name does not help when the system refuses the stream itself.
    let error = bind(3, io::ErrorKind::PermissionDenied).expect_err("it is refused");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(tried.borrow().len(), 1);
}

#[test]
fn the_name_of_a_client_is_one_short_and_visible_line() {
    for (name, clean) in [
        ("Codex", "Codex"),
        ("claude-code (cli) 2.1", "claude-code (cli) 2.1"),
        ("  two\r\n\twords\u{2028}more ", "two words more"),
        ("\u{202e}xedoC\u{2066}\u{200b}\u{feff}", "xedoC"),
        ("\u{1b}[31mred\u{7}\0", "31mred"),
        ("<b>\"QC\"</b>", "bQC/b"),
        ("\u{526a}\u{8f91}", "\u{526a}\u{8f91}"),
        ("\u{3164} \u{115f}", ""),
        ("", ""),
    ] {
        assert_eq!(clean_name(name), clean, "{name:?}");
    }
    assert_eq!(clean_name(&"\u{e9}".repeat(500)), "\u{e9}".repeat(40));
}

/// The stream of a client, whose type each system has for itself.
trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for S {}

/// A client that paired.
struct Client {
    stream: Box<dyn Stream>,
    id: String,
    token: String,
    port: u16,
}

async fn in_time<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(TEST_LIMIT, work)
        .await
        .expect("it comes in time")
}

/// Waits until `is_done`, which another task makes true.
async fn until(is_done: impl Fn() -> bool) {
    in_time(async {
        while !is_done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

/// Sends `text` to the service that `code` names, and gives the open stream and the answer.
async fn say(code: &str, text: &str) -> (Box<dyn Stream>, Value) {
    in_time(async {
        let stream = local::connect(&code[3..7]).await;
        let mut stream: Box<dyn Stream> = Box::new(stream.expect("the service listens"));
        stream
            .write_all(text.as_bytes())
            .await
            .expect("the service reads");
        let mut line = Vec::new();
        loop {
            match stream.read_u8().await.expect("the service answers") {
                b'\n' => break,
                byte => line.push(byte),
            }
        }
        assert!(line.len() < MAX_LINE_BYTES);
        let answer = serde_json::from_slice(&line).expect("the answer is JSON");
        (stream, answer)
    })
    .await
}

fn hello(code: &str, client: &str) -> String {
    format!("{}\n", json!({ "code": code, "client": client }))
}

/// Pairs with `code`, which must be right.
async fn pair(code: &str, name: &str) -> Client {
    let (stream, answer) = say(code, &hello(code, name)).await;
    let text = |field: &str| answer[field].as_str().expect("a text").to_owned();
    let client = Client {
        stream,
        id: text("id"),
        token: text("token"),
        port: answer["port"]
            .as_u64()
            .and_then(|port| port.try_into().ok())
            .expect("a port"),
    };
    for (text, length) in [(&client.id, 32), (&client.token, 64)] {
        assert_eq!(text.len(), length);
        assert!(text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    }
    assert_eq!(answer.as_object().map(serde_json::Map::len), Some(3));
    client
}

/// Whether the service closed `stream`. Its end can be an error on Windows.
async fn has_ended(stream: &mut Box<dyn Stream>) -> bool {
    in_time(async { matches!(stream.read(&mut [0; 1]).await, Ok(0) | Err(_)) }).await
}

/// The code of `service` now.
fn code_of(service: &McpService) -> String {
    let view = service.pairing().expect("a client can pair");
    view.code.expect("there is a code")
}

fn new_code_of(service: &McpService) -> String {
    let view = service.refresh_code().expect("a client can pair");
    assert_eq!(view.remaining_ms, 120_000);
    view.code.expect("there is a code")
}

/// The names of the paired clients of `service`.
fn names_of(service: &McpService) -> Vec<String> {
    let view = service.pairing().expect("a client can pair");
    view.connections
        .into_iter()
        .map(|client| client.client)
        .collect()
}

#[test]
fn paired_clients_and_the_holder_of_the_token_use_the_service_together() {
    block_on(async {
        let (service, url, token) = running(LONG).await;
        let code = code_of(&service);
        let mut first = pair(&code, "Codex\u{202e}").await;
        // The first use ends the code.
        assert!(service.pairing().is_some_and(|view| view.code.is_none()));
        let (_stream, refused) = say(&code, &hello(&code, "Late")).await;
        assert_eq!(refused, json!({ "error": "invalidCode" }));

        let second = pair(&new_code_of(&service), "Other").await;
        assert_eq!(names_of(&service), ["Codex", "Other"]);
        let view = service.pairing().expect("a client can pair");
        assert_eq!(view.connections[0].id, first.id);
        assert!(view.connections[0].connected_at_ms.abs_diff(unix_time_ms()) < 60_000);

        assert!(first.token != second.token && first.id != second.id);
        assert!(first.token != token && second.token != token);
        let port = format!(":{}/", first.port);
        assert!(url.contains(&port) && first.port == second.port);
        let wire = [
            serde_json::to_string(&service.status()).expect("a status serializes"),
            serde_json::to_string(&view).expect("a view serializes"),
        ];
        for secret in [&token, &first.token, &second.token] {
            assert!(wire.iter().all(|text| !text.contains(secret)));
        }

        let projects = tokio::join!(
            read(&url, &token, "get_project", json!({})),
            read(&url, &first.token, "get_project", json!({})),
            read(&url, &second.token, "get_project", json!({}))
        );
        for project in [&projects.0, &projects.1, &projects.2] {
            assert_eq!(project["projectId"], "one");
        }
        // The ID is no token.
        assert_eq!(status_with(&url, &first.id).await, StatusCode::UNAUTHORIZED);

        // A client that leaves loses its access, and the others keep theirs.
        drop(second.stream);
        until(|| names_of(&service) == ["Codex"]).await;
        assert_eq!(
            status_with(&url, &second.token).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(status_with(&url, &first.token).await, StatusCode::OK);

        // Any data after the handshake ends the access too.
        first.stream.write_all(b"\n").await.expect("it is open");
        assert!(has_ended(&mut first.stream).await);
        assert!(names_of(&service).is_empty());
        assert_eq!(
            status_with(&url, &first.token).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(status_with(&url, &token).await, StatusCode::OK);
        service.set_enabled(false).await.expect("it stops");
    });
}

/// A slice gives all its bytes to one read. A real stream can split them after the line, and then
/// the line is good and the rest ends the access later.
#[test]
fn a_line_with_more_data_in_the_same_read_is_no_line() {
    block_on(async {
        let line = hello("QC-K7MX-8256-3941", "Codex");
        for (text, expected) in [
            (line.clone(), Some(line.trim_end().as_bytes())),
            (format!("{line}{line}"), None),
            (format!("{line} "), None),
        ] {
            let mut stream = text.as_bytes();
            let read = read_line(&mut stream).await.expect("the line has an end");
            assert_eq!(read.as_deref(), expected, "{text:?}");
            assert!(stream.is_empty(), "one read takes all of {text:?}");
        }
    });
}

#[test]
fn wrong_codes_on_the_stream_end_the_code_and_other_lines_do_not() {
    block_on(async {
        let (service, _, _) = running(LONG).await;
        let code = code_of(&service);
        let right = hello(&code, "Codex");
        for line in [
            "\n".to_owned(),
            "{}\n".to_owned(),
            "[\"code\"]\n".to_owned(),
            "a".repeat(MAX_LINE_BYTES + 1),
            format!("{}\n", " ".repeat(MAX_LINE_BYTES) + &right),
        ] {
            let (_stream, answer) = say(&code, &line).await;
            assert_eq!(answer, json!({ "error": "invalidCode" }), "{}", line.len());
        }
        assert_eq!(code_of(&service), code);
        assert!(names_of(&service).is_empty());

        let digits: u32 = code[8..].replace('-', "").parse().expect("the digits");
        let wrong = |step: u32| {
            let digits = (digits + step) % CODES;
            format!(
                "{}{:04}-{:04}",
                &code[..8],
                digits / 10_000,
                digits % 10_000
            )
        };
        let codes: Vec<String> = (1..=MAX_WRONG_TRIES).map(wrong).collect();
        let tries: Vec<JoinHandle<Value>> = codes
            .into_iter()
            .map(|code| tokio::spawn(async move { say(&code, &hello(&code, "")).await.1 }))
            .collect();
        for answer in tries {
            let answer = answer.await.expect("the try ends");
            assert_eq!(answer, json!({ "error": "invalidCode" }));
        }
        assert!(service.pairing().is_some_and(|view| view.code.is_none()));
        assert_eq!(
            say(&code, &right).await.1,
            json!({ "error": "invalidCode" })
        );

        // A new code is good, also for a client with no name.
        let client = pair(&new_code_of(&service), "").await;
        assert_eq!(names_of(&service), [""]);
        drop(client);
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn silent_clients_hold_their_places_only_for_the_time_of_the_handshake() {
    block_on(async {
        let (service, _, _) = running(LONG).await;
        let code = code_of(&service);
        let mut silent = Vec::new();
        for _ in 0..MAX_HANDSHAKES {
            let stream = in_time(local::connect(&code[3..7])).await;
            silent.push(stream.expect("the service listens"));
        }
        // This one waits for a place, and its code is still good then.
        let client = pair(&code, "Codex").await;
        assert_eq!(names_of(&service), ["Codex"]);
        drop((client, silent));
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_client_over_the_pace_gets_no_answer_yet_and_does_not_hold_up_the_end() {
    block_on(async {
        let access = access();
        let (pairing, listener) =
            Pairing::open(&access, 12345).expect("the system gives a local stream");
        let code = pairing.view().and_then(|view| view.code);
        let code = code.expect("there is a code");
        // As if many clients came just before this one.
        let booked = Some(Instant::now() + Duration::from_secs(3600));
        pairing.lock().pace.full_at = booked;
        let serving = tokio::spawn(Arc::clone(&pairing).serve(listener));

        let stream = in_time(local::connect(&code[3..7])).await;
        let mut stream = stream.expect("the service listens");
        let line = hello(&code, "Codex");
        let sent = stream.write_all(line.as_bytes()).await;
        sent.expect("the stream is open");
        until(|| pairing.lock().pace.full_at > booked).await;

        access.end();
        in_time(serving).await.expect("the pairing ends");
        // The end of the stream can be an error, but nothing comes before it.
        let mut answer = Vec::new();
        let _ = in_time(stream.read_to_end(&mut answer)).await;
        assert!(answer.is_empty());
        assert!(pairing.lock().code.is_some());
    });
}

/// The text that a call of `get_project` gives, or an empty one when the service closes it.
fn call(url: &str, token: &str) -> JoinHandle<String> {
    let call = tool_call(url, token, "get_project", &json!({}));
    tokio::spawn(async move {
        match call.send().await {
            Ok(response) => response.text().await.unwrap_or_default(),
            Err(_) => String::new(),
        }
    })
}

#[test]
fn a_revoke_ends_the_stream_and_the_calls_of_one_client_alone() {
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
        let mut revoked = pair(&code_of(&service), "Revoked").await;
        let mut other = pair(&new_code_of(&service), "Other").await;

        let mut calls = Vec::new();
        for token in [&revoked.token, &other.token, &token] {
            let call = call(&url, token);
            let (id, _) = take_next(&requests, &mut heard).await;
            calls.push((id, call));
        }
        assert!(!service.revoke_connection(&"0".repeat(32)));
        assert!(service.revoke_connection(&revoked.id));
        assert!(!service.revoke_connection(&revoked.id));
        assert_eq!(names_of(&service), ["Other"]);

        let mut texts = Vec::new();
        for (id, call) in calls {
            requests.answer(&id, project.clone());
            texts.push(in_time(call).await.expect("the call ends"));
        }
        // The connection of the revoked client closes with no answer.
        assert_eq!(texts[0], "");
        assert!(texts[1].contains("secret") && texts[2].contains("secret"));
        assert!(has_ended(&mut revoked.stream).await);
        assert_eq!(
            status_with(&url, &revoked.token).await,
            StatusCode::UNAUTHORIZED
        );
        for token in [&other.token, &token] {
            assert_eq!(status_with(&url, token).await, StatusCode::OK);
        }

        // A rotation ends a call of a paired client too.
        let late = call(&url, &other.token);
        let (id, _) = take_next(&requests, &mut heard).await;
        service.rotate().await.expect("it runs");
        requests.answer(&id, project);
        assert_eq!(in_time(late).await.expect("the call ends"), "");
        assert!(has_ended(&mut other.stream).await);
        service.set_enabled(false).await.expect("it stops");
    });
}

/// The arguments of an edit that only its own access can ask for.
fn undo(revision: u64) -> Value {
    json!({ "projectId": "one", "revision": revision, "action": "undo" })
}

#[test]
fn each_paired_client_acts_under_an_owner_of_its_own_that_nobody_else_learns() {
    block_on(async {
        let page = Page::new("one");
        let (service, _) = service_beside(&page, FREE_PORT, LONG);
        let (url, token) = start_with(&service, ACTIONS).await;
        let first = pair(&code_of(&service), "First").await;
        let second = pair(&new_code_of(&service), "Second").await;
        page.take_heard();

        let mut owners = Vec::new();
        let mut answers = String::new();
        // Two programs with the token of the service share its access.
        for (index, token) in [&token, &token, &first.token, &second.token]
            .into_iter()
            .enumerate()
        {
            let revision = u64::try_from(index).expect("a small number") + 1;
            let value = read(&url, token, "edit_segment", undo(revision)).await;
            assert_eq!(value["revision"], revision + 1);
            answers += &value.to_string();
            let heard = page.take_heard();
            assert_eq!(heard.len(), 1, "each call comes to the page once");
            owners.push(heard[0]["owner"].as_str().expect("an owner").to_owned());
        }
        assert_eq!(owners[0], owners[1]);
        owners.remove(0);
        let view = service.pairing().expect("a client can pair");
        assert_eq!(view.connections.len(), 2);
        answers += &serde_json::to_string(&view).expect("a view serializes");
        answers += &serde_json::to_string(&service.status()).expect("a status serializes");

        // A new token is a new access, which does not reach the edits of the old one.
        service.rotate().await.expect("it runs");
        let rotated = service.token().expect("it runs");
        read(&url, &rotated, "edit_segment", undo(5)).await;
        let heard = page.take_heard();
        owners.push(heard[0]["owner"].as_str().expect("an owner").to_owned());

        let secrets = [&token, &first.token, &second.token, &first.id, &second.id];
        for (index, owner) in owners.iter().enumerate() {
            assert!(!owners[..index].contains(owner));
            assert!(!answers.contains(owner));
            assert!(secrets.iter().all(|secret| !secret.contains(owner)));
            // The name opens nothing.
            assert_eq!(status_with(&url, owner).await, StatusCode::UNAUTHORIZED);
        }
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_revoke_takes_back_the_waiting_action_of_one_client_alone() {
    block_on(async {
        // This main window takes a request only when the test does.
        let (requests, mut heard) = broker();
        let service = McpService::with_options(FREE_PORT, LONG, requests.clone(), || {});
        let service = Arc::new(service);
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let ((url, _), _) = tokio::join!(
            start_with(&service, ACTIONS),
            reply(&requests, &mut heard, project)
        );
        let revoked = pair(&code_of(&service), "Revoked").await;
        let other = pair(&new_code_of(&service), "Other").await;
        let mut calls = Vec::new();
        for client in [&revoked, &other] {
            let call = tool_call(&url, &client.token, "edit_segment", &undo(1));
            let call = tokio::spawn(call.send());
            let event = in_time(heard.recv()).await.expect("an event");
            calls.push((event.id, call));
        }

        assert!(service.revoke_connection(&revoked.id));
        assert!(requests.take(&calls[0].0).is_none());
        assert!(requests.take(&calls[1].0).is_some());
        let done = json!({
            "ok": true,
            "value": { "projectId": "one", "revision": 2, "accepted": true, "changed": true },
        });
        assert!(!requests.answer(&calls[0].0, done.clone()));
        assert!(requests.answer(&calls[1].0, done));
        let (_, call) = calls.remove(1);
        let response = in_time(call).await.expect("no panic");
        let text = response.expect("the service answers").text().await;
        assert!(text.expect("the answer is complete").contains("accepted"));
        service.set_enabled(false).await.expect("it stops");
    });
}

#[test]
fn a_rotation_a_stop_and_the_exit_end_each_client_and_only_a_new_code_opens_the_service() {
    block_on(async {
        let (service, url, _) = running(LONG).await;
        let first_code = code_of(&service);
        let mut first = pair(&first_code, "First").await;
        let unused = new_code_of(&service);

        service.rotate().await.expect("it runs");
        assert!(has_ended(&mut first.stream).await);
        assert_eq!(
            status_with(&url, &first.token).await,
            StatusCode::UNAUTHORIZED
        );
        assert!(names_of(&service).is_empty());
        let rotated = code_of(&service);
        assert!(rotated != unused && rotated != first_code);
        let mut second = pair(&rotated, "Second").await;
        assert_eq!(status_with(&url, &second.token).await, StatusCode::OK);

        service.set_enabled(false).await.expect("it stops");
        assert!(has_ended(&mut second.stream).await);
        assert!(service.pairing().is_none() && service.refresh_code().is_none());
        assert!(!service.revoke_connection(&second.id));

        let (url, _) = start(&service).await;
        for old in [&first.token, &second.token] {
            assert_eq!(status_with(&url, old).await, StatusCode::UNAUTHORIZED);
        }
        let mut third = pair(&code_of(&service), "Third").await;
        assert_eq!(status_with(&url, &third.token).await, StatusCode::OK);
        service.close_for_exit();
        assert!(has_ended(&mut third.stream).await);
        assert!(service.pairing().is_none());
    });
}

#[test]
fn a_code_leads_to_the_quipclip_that_made_it() {
    block_on(async {
        let first = service_beside(&Page::new("first"), FREE_PORT, LONG).0;
        let second = service_beside(&Page::new("second"), FREE_PORT, LONG).0;
        let ((first_url, _), (second_url, _)) = tokio::join!(start(&first), start(&second));
        let (first_code, second_code) = (code_of(&first), code_of(&second));
        assert_ne!(first_code[..8], second_code[..8]);

        let one = pair(&first_code, "Codex").await;
        let two = pair(&second_code, "Codex").await;
        for (url, client, project) in [(&first_url, &one, "first"), (&second_url, &two, "second")] {
            let value = read(url, &client.token, "get_project", json!({})).await;
            assert_eq!(value["projectId"], project);
        }
        assert_eq!(
            status_with(&first_url, &two.token).await,
            StatusCode::UNAUTHORIZED
        );
        first.set_enabled(false).await.expect("it stops");
        assert_eq!(status_with(&second_url, &two.token).await, StatusCode::OK);
        second.set_enabled(false).await.expect("it stops");
    });
}
