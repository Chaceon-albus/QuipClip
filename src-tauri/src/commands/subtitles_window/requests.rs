//! The requests of the subtitle window to the main window (ADR 094, "The requests to the main window").
//!
//! The main window is the only owner of the results, so the subtitle window asks it for an import and
//! for the cues of an export. The page of the subtitle window has no permission to send an event, so
//! each request goes through Rust:
//!
//! 1. The page of the subtitle window calls `ask_main_window` with a request. [`ask`] keeps the
//!    request under a new number, sends that number to the main window, and waits.
//! 2. The main window takes the request with that number ([`SubtitlesRequests::take`]). A request can
//!    hold 100,000 cues, so the event does not hold it. A later take gives the same request again
//!    until the answer comes, because Tauri can repeat a call whose response it cannot read.
//! 3. The main window answers with the same number ([`SubtitlesRequests::answer`]), and [`ask`]
//!    returns the answer.
//!
//! Rust reads neither a request nor an answer. The page that gets one checks its shape. This module
//! sees the main window only through [`MainWindow`], so a test can put each event between two of the
//! steps, with no window at all.
//!
//! # The end of a request
//!
//! A request waits until the first of these events, and each of them removes it:
//!
//! - The main window answers.
//! - The main window did not take the request in [`TAKE_LIMIT`]. The request fails with `noAnswer`,
//!   and a later take gives nothing. So a request that failed in this way changes nothing. The timer
//!   decides: a take that comes before it counts, also a moment after the 10 seconds, and that request
//!   did not fail. A request that the main window took has no limit, because an export can wait for
//!   FFmpeg.
//! - The page of the main window loads again. The request fails with `superseded`. The page that took
//!   it is gone, and the new page did not get its number.
//! - The main window ends. The request fails with `closed`, and so does each later one.
//! - The number could not go to the main window. The request fails with `noAnswer` at once. When one
//!   of the other events ended the request before, that end counts.
//!
//! The end of the subtitle window is not one of them. The main window does the work, and nobody reads
//! the answer. An import that needs no question is then complete. An import that needs a question,
//! because the video has subtitles, changes nothing. The main window answers each request that it
//! takes, and the limit ends each other one, so no request stays in memory.
//!
//! One lock holds all requests, and each step on them is one step under that lock. So a take and the
//! end of the limit cannot both get a request.

use super::{SubtitlesWindowError, SubtitlesWindowErrorCode};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::oneshot;

/// The time in which the main window must take a request (ADR 094).
pub(super) const TAKE_LIMIT: Duration = Duration::from_secs(10);

/// The main window, as [`ask`] sees it. The application gives the window of Tauri
/// (`TauriMainWindow`), and a test gives a window of its own.
pub(super) trait MainWindow {
    /// Makes sure that [`SubtitlesRequests::expire`] runs for the request `number` after
    /// [`TAKE_LIMIT`]. The error is the diagnostic (ADR 011).
    fn start_limit(&self, number: u64) -> Result<(), String>;

    /// Tells the main window that the request `number` waits. The error is the diagnostic.
    fn announce(&self, number: u64) -> Result<(), String>;
}

/// What [`ask`] gets at the end of a request.
type Outcome = Result<Value, SubtitlesWindowErrorCode>;

/// One request that waits for its end.
#[derive(Debug)]
struct Waiting {
    request: Arc<Value>,
    /// The main window took the request, so it has no limit.
    taken: bool,
    /// The way to the [`ask`] that waits.
    outcome: oneshot::Sender<Outcome>,
}

impl Waiting {
    /// Ends the wait, and answers whether somebody still waited.
    fn end(self, outcome: Outcome) -> bool {
        self.outcome.send(outcome).is_ok()
    }
}

/// The state behind the lock.
#[derive(Debug, Default)]
struct Requests {
    /// The main window was destroyed, so each request is refused.
    ended: bool,
    /// The number of the last request. No two requests of one run of the application have the same
    /// number.
    last: u64,
    waiting: HashMap<u64, Waiting>,
}

/// Managed state of the requests. See the module comment.
#[derive(Debug, Default)]
pub struct SubtitlesRequests(Mutex<Requests>);

impl SubtitlesRequests {
    /// Locks the requests. A panic of a thread that held the lock changes nothing here, because no
    /// step on the requests can stop half way.
    fn lock(&self) -> MutexGuard<'_, Requests> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a request under a new number, and gives the number and the way to its outcome. It
    /// refuses with `closed` after the end of the main window.
    fn begin(
        &self,
        request: Value,
    ) -> Result<(u64, oneshot::Receiver<Outcome>), SubtitlesWindowErrorCode> {
        let mut requests = self.lock();
        if requests.ended {
            return Err(SubtitlesWindowErrorCode::Closed);
        }
        requests.last += 1;
        let number = requests.last;
        let (outcome, receiver) = oneshot::channel();
        requests.waiting.insert(
            number,
            Waiting {
                request: Arc::new(request),
                taken: false,
                outcome,
            },
        );
        Ok((number, receiver))
    }

    /// Removes a request that the main window will not hear of. It gives false when another event ended
    /// the request before, and the outcome of that event is then on its way to the [`ask`] that waits.
    fn forget(&self, number: u64) -> bool {
        self.lock().waiting.remove(&number).is_some()
    }

    /// The request `number`, which has no limit from now on. It gives the same request until the
    /// request ends, and then `None`.
    pub(super) fn take(&self, number: u64) -> Option<Arc<Value>> {
        let mut requests = self.lock();
        let waiting = requests.waiting.get_mut(&number)?;
        waiting.taken = true;
        Some(Arc::clone(&waiting.request))
    }

    /// Ends the request `number` with the answer of the main window. It gives false when no such
    /// request waits.
    pub(super) fn answer(&self, number: u64, answer: Value) -> bool {
        let waiting = self.lock().waiting.remove(&number);
        waiting.is_some_and(|waiting| waiting.end(Ok(answer)))
    }

    /// The limit of the request `number` is over. It ends the request with `noAnswer`, unless the
    /// main window took it.
    pub(super) fn expire(&self, number: u64) {
        let mut requests = self.lock();
        let not_taken = requests
            .waiting
            .get(&number)
            .is_some_and(|waiting| !waiting.taken);
        if not_taken {
            if let Some(waiting) = requests.waiting.remove(&number) {
                waiting.end(Err(SubtitlesWindowErrorCode::NoAnswer));
            }
        }
    }

    /// The page of the main window loads again: each request that waits fails with `superseded`.
    pub(super) fn main_page_loaded(&self) {
        self.lock().fail_all(SubtitlesWindowErrorCode::Superseded);
    }

    /// The main window was destroyed: each request that waits fails with `closed`, and so does each
    /// later one.
    pub(super) fn main_window_ended(&self) {
        let mut requests = self.lock();
        requests.ended = true;
        requests.fail_all(SubtitlesWindowErrorCode::Closed);
    }
}

impl Requests {
    /// Ends each request that waits with `code`.
    fn fail_all(&mut self, code: SubtitlesWindowErrorCode) {
        for (_, waiting) in self.waiting.drain() {
            waiting.end(Err(code));
        }
    }
}

/// Sends `request` to the main window and waits for its end: the body of `ask_main_window`. See the
/// module comment.
pub(super) async fn ask<M: MainWindow>(
    state: &SubtitlesRequests,
    main: &M,
    request: Value,
) -> Result<Value, SubtitlesWindowError> {
    let (number, outcome) = state.begin(request)?;
    // The limit starts first, so no request that the main window can hear of has none.
    let told = main
        .start_limit(number)
        .and_then(|()| main.announce(number));
    if let Err(detail) = told {
        if state.forget(number) {
            return Err(SubtitlesWindowError {
                code: SubtitlesWindowErrorCode::NoAnswer,
                detail: Some(detail),
            });
        }
        // Another event ended the request before the failure, such as the end of the main window. Its
        // outcome says more than the failure.
    }
    match outcome.await {
        Ok(outcome) => Ok(outcome?),
        // Each step above sends an outcome before it drops the way to it, so only the end of the
        // application comes here.
        Err(_) => Err(SubtitlesWindowErrorCode::Closed.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::{Cell, RefCell};

    /// What a test does when [`ask`] tells the main window the number of its request.
    type Step<'a> = Box<dyn Fn(u64) + 'a>;

    /// A main window that runs the steps of a test, and records the calls.
    #[derive(Default)]
    struct FakeMain<'a> {
        on_announce: Option<Step<'a>>,
        limit_fails: bool,
        announce_fails: bool,
        calls: RefCell<Vec<(&'static str, u64)>>,
    }

    impl<'a> FakeMain<'a> {
        fn that(step: impl Fn(u64) + 'a) -> Self {
            Self {
                on_announce: Some(Box::new(step)),
                ..Self::default()
            }
        }
    }

    impl MainWindow for FakeMain<'_> {
        fn start_limit(&self, number: u64) -> Result<(), String> {
            self.calls.borrow_mut().push(("limit", number));
            if self.limit_fails {
                return Err("no thread".to_owned());
            }
            Ok(())
        }

        fn announce(&self, number: u64) -> Result<(), String> {
            self.calls.borrow_mut().push(("announce", number));
            if let Some(step) = &self.on_announce {
                step(number);
            }
            if self.announce_fails {
                return Err("no event".to_owned());
            }
            Ok(())
        }
    }

    fn asked(
        state: &SubtitlesRequests,
        main: &FakeMain<'_>,
        request: Value,
    ) -> Result<Value, SubtitlesWindowError> {
        tauri::async_runtime::block_on(ask(state, main, request))
    }

    /// The request that a take gives.
    fn taken(state: &SubtitlesRequests, number: u64) -> Option<Value> {
        state.take(number).map(|request| (*request).clone())
    }

    /// The number of the requests that wait.
    fn waiting(state: &SubtitlesRequests) -> usize {
        state.lock().waiting.len()
    }

    #[test]
    fn the_answer_of_the_main_window_ends_the_request_that_it_took() {
        let state = SubtitlesRequests::default();
        let main = FakeMain::that(|number| {
            // A repeated call gets the same request.
            assert_eq!(taken(&state, number), Some(json!({ "kind": "export" })));
            assert_eq!(taken(&state, number), Some(json!({ "kind": "export" })));
            assert!(state.answer(number, json!({ "kind": "ready" })));
            // The answer ends the request, so there is no second one.
            assert_eq!(taken(&state, number), None);
            assert!(!state.answer(number, json!({ "kind": "late" })));
        });
        assert_eq!(
            asked(&state, &main, json!({ "kind": "export" })),
            Ok(json!({ "kind": "ready" }))
        );
        assert_eq!(*main.calls.borrow(), [("limit", 1), ("announce", 1)]);
        assert_eq!(waiting(&state), 0);
    }

    #[test]
    fn two_requests_have_numbers_of_their_own_and_no_order() {
        let state = SubtitlesRequests::default();
        let (first, first_outcome) = state.begin(json!({ "n": 1 })).unwrap();
        let (second, second_outcome) = state.begin(json!({ "n": 2 })).unwrap();
        assert_ne!(first, second);
        assert_eq!(taken(&state, second), Some(json!({ "n": 2 })));
        assert_eq!(taken(&state, first), Some(json!({ "n": 1 })));
        assert!(state.answer(second, json!({ "of": 2 })));
        assert!(state.answer(first, json!({ "of": 1 })));
        assert_eq!(first_outcome.blocking_recv(), Ok(Ok(json!({ "of": 1 }))));
        assert_eq!(second_outcome.blocking_recv(), Ok(Ok(json!({ "of": 2 }))));
    }

    #[test]
    fn a_request_that_is_not_taken_in_the_limit_fails_and_a_later_take_gives_nothing() {
        let state = SubtitlesRequests::default();
        let number = Cell::new(0);
        let main = FakeMain::that(|asked| {
            number.set(asked);
            state.expire(asked);
        });
        assert_eq!(
            asked(&state, &main, json!({})),
            Err(SubtitlesWindowErrorCode::NoAnswer.into())
        );
        assert_eq!(state.take(number.get()), None);
        assert!(!state.answer(number.get(), json!({})));
        assert_eq!(waiting(&state), 0);
        assert_eq!(TAKE_LIMIT, Duration::from_secs(10));
    }

    #[test]
    fn a_request_that_was_taken_has_no_limit() {
        let state = SubtitlesRequests::default();
        let main = FakeMain::that(|number| {
            assert!(state.take(number).is_some());
            state.expire(number);
            assert!(state.answer(number, json!({ "kind": "ready" })));
            // The end of the limit after the answer changes nothing.
            state.expire(number);
        });
        assert_eq!(
            asked(&state, &main, json!({})),
            Ok(json!({ "kind": "ready" }))
        );
    }

    #[test]
    fn a_reload_of_the_main_page_fails_each_request_and_takes_later_ones() {
        let state = SubtitlesRequests::default();
        let (taken, taken_outcome) = state.begin(json!({})).unwrap();
        assert!(state.take(taken).is_some());
        let main = FakeMain::that(|number| {
            state.main_page_loaded();
            assert_eq!(state.take(number), None);
        });
        let superseded = SubtitlesWindowErrorCode::Superseded;
        assert_eq!(asked(&state, &main, json!({})), Err(superseded.into()));
        assert_eq!(taken_outcome.blocking_recv(), Ok(Err(superseded)));
        assert!(!state.answer(taken, json!({})));
        assert_eq!(waiting(&state), 0);

        let main = FakeMain::that(|number| {
            assert!(state.answer(number, json!({ "after": "reload" })));
        });
        assert_eq!(
            asked(&state, &main, json!({})),
            Ok(json!({ "after": "reload" }))
        );
    }

    #[test]
    fn the_end_of_the_main_window_fails_each_request_and_each_later_one() {
        let state = SubtitlesRequests::default();
        let (taken, taken_outcome) = state.begin(json!({})).unwrap();
        assert!(state.take(taken).is_some());
        let main = FakeMain::that(|_| state.main_window_ended());
        let closed = SubtitlesWindowErrorCode::Closed;
        assert_eq!(asked(&state, &main, json!({})), Err(closed.into()));
        assert_eq!(taken_outcome.blocking_recv(), Ok(Err(closed)));
        assert_eq!(waiting(&state), 0);

        // A later request ends at once, and the main window does not hear of it.
        let main = FakeMain::default();
        assert_eq!(asked(&state, &main, json!({})), Err(closed.into()));
        assert!(main.calls.borrow().is_empty());
    }

    #[test]
    fn a_request_that_cannot_go_to_the_main_window_fails_at_once() {
        for (main, detail) in [
            (
                FakeMain {
                    limit_fails: true,
                    ..FakeMain::default()
                },
                "no thread",
            ),
            (
                FakeMain {
                    announce_fails: true,
                    ..FakeMain::default()
                },
                "no event",
            ),
        ] {
            let state = SubtitlesRequests::default();
            assert_eq!(
                asked(&state, &main, json!({})),
                Err(SubtitlesWindowError {
                    code: SubtitlesWindowErrorCode::NoAnswer,
                    detail: Some(detail.to_owned()),
                })
            );
            assert_eq!(waiting(&state), 0);
        }
    }

    #[test]
    fn an_event_that_ended_the_request_counts_more_than_a_failed_announcement() {
        type End = fn(&SubtitlesRequests);
        let ends: [(End, SubtitlesWindowErrorCode); 2] = [
            (
                SubtitlesRequests::main_window_ended,
                SubtitlesWindowErrorCode::Closed,
            ),
            (
                SubtitlesRequests::main_page_loaded,
                SubtitlesWindowErrorCode::Superseded,
            ),
        ];
        for (end, code) in ends {
            let state = SubtitlesRequests::default();
            let main = FakeMain {
                announce_fails: true,
                ..FakeMain::that(|_| end(&state))
            };
            assert_eq!(asked(&state, &main, json!({})), Err(code.into()));
            assert_eq!(waiting(&state), 0);
        }
    }

    #[test]
    fn a_number_that_no_request_had_gives_nothing() {
        let state = SubtitlesRequests::default();
        assert_eq!(state.take(1), None);
        assert!(!state.answer(1, json!({})));
        state.expire(1);
        assert_eq!(waiting(&state), 0);
    }
}
