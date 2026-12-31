use super::list::{SubtitleGroup, SubtitleRow, SubtitleVideo, MAX_TEXT_CHARS};
use super::*;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::time::Duration;

// The list on the wire.

/// The list of the module comment of `list`, with a second clip.
fn wire_list() -> serde_json::Value {
    json!({
        "revision": 1_798_020_000_000_000_u64,
        "truncated": false,
        "groups": [
            {
                "clipId": "clip-1",
                "subtitles": 3,
                "videoName": "a.mp4",
                "rows": [[1200, 2500, "00:00:01:06", "Hello"], [2500, 4000, "00:00:02:15", "a\nb"]],
            },
            {
                "clipId": "clip-2",
                "subtitles": 7,
                "videoName": null,
                "rows": [[0, 900, "00:01:00:00", "你好"]],
            },
        ],
        "videos": [
            { "sourceId": "source-1", "name": "a.mp4", "hasSubtitles": true, "canRecognize": true },
            { "sourceId": "source-2", "name": "b.mp4", "hasSubtitles": false, "canRecognize": false },
        ],
    })
}

/// A list with one clip that has `rows`.
fn list_of(rows: Vec<SubtitleRow>) -> SubtitleList {
    SubtitleList {
        revision: 1,
        truncated: false,
        groups: vec![SubtitleGroup {
            clip_id: "clip-1".to_owned(),
            subtitles: 1,
            video_name: None,
            rows,
        }],
        videos: Vec::new(),
    }
}

fn row(text: &str) -> SubtitleRow {
    SubtitleRow(0, 1, "00:00:00:00".to_owned(), text.to_owned())
}

fn invalid_detail(value: serde_json::Value) -> String {
    let error = read_list(Some(value)).unwrap_err();
    assert_eq!(error.code, SubtitlesWindowErrorCode::InvalidRequest);
    error.detail.unwrap()
}

#[test]
fn a_list_goes_to_the_page_in_the_form_that_it_came_in() {
    let list = read_list(Some(wire_list())).unwrap();
    assert_eq!(list.groups[0].video_name.as_deref(), Some("a.mp4"));
    assert_eq!(
        list.groups.iter().map(|g| g.subtitles).collect::<Vec<_>>(),
        [3, 7]
    );
    assert_eq!(
        list.videos[1],
        SubtitleVideo {
            source_id: "source-2".to_owned(),
            name: "b.mp4".to_owned(),
            has_subtitles: false,
            can_recognize: false,
        }
    );
    assert_eq!(
        list.groups[1].rows,
        [SubtitleRow(
            0,
            900,
            "00:01:00:00".to_owned(),
            "你好".to_owned()
        )]
    );
    assert_eq!(
        serde_json::to_value(StoredList(Arc::new(list))).unwrap(),
        wire_list()
    );
}

#[test]
fn a_list_with_no_group_is_valid() {
    // The window then says that there are no subtitles.
    let list = read_list(Some(
        json!({ "revision": 0, "truncated": false, "groups": [], "videos": [] }),
    ))
    .unwrap();
    assert!(list.groups.is_empty());
}

#[test]
fn a_list_of_the_wrong_shape_is_refused() {
    assert_eq!(
        read_list(None).unwrap_err().code,
        SubtitlesWindowErrorCode::InvalidRequest
    );
    for (pointer, value) in [
        ("", json!([1, false, [], []])),
        ("/revision", json!(-1)),
        ("/revision", json!(1.5)),
        ("/revision", json!("1")),
        ("/truncated", json!(null)),
        ("/groups", json!(null)),
        ("/groups/0", json!(["clip-1", 3, null, []])),
        ("/groups/0/clipId", json!(null)),
        ("/groups/0/subtitles", json!(null)),
        ("/groups/0/subtitles", json!(-1)),
        ("/groups/0/subtitles", json!(1.5)),
        ("/groups/0/subtitles", json!("3")),
        ("/groups/0/videoName", json!(3)),
        // A row has four values.
        ("/groups/0/rows/0", json!([1200, 2500, "00:00:01:06"])),
        (
            "/groups/0/rows/0",
            json!([1200, 2500, "00:00:01:06", "Hello", 1]),
        ),
        (
            "/groups/0/rows/0",
            json!({ "startMs": 1, "endMs": 2, "label": "", "text": "" }),
        ),
        ("/groups/0/rows/0/0", json!(-1)),
        ("/groups/0/rows/0/1", json!(0.5)),
        ("/groups/0/rows/0/2", json!(1200)),
        ("/groups/0/rows/0/3", json!(null)),
        ("/videos", json!(null)),
        ("/videos/0", json!(["source-1", "a.mp4", true])),
        ("/videos/0/sourceId", json!(null)),
        ("/videos/0/name", json!(null)),
        ("/videos/0/hasSubtitles", json!(1)),
        ("/videos/0/canRecognize", json!(null)),
    ] {
        let mut wire = wire_list();
        *wire.pointer_mut(pointer).unwrap() = value.clone();
        assert!(!invalid_detail(wire).is_empty(), "{pointer}: {value}");
    }
    let mut unnumbered = wire_list();
    let group = unnumbered.pointer_mut("/groups/0").unwrap();
    group.as_object_mut().unwrap().remove("subtitles");
    assert!(invalid_detail(unnumbered).contains("subtitles"));
    for pointer in ["", "/groups/0", "/videos/0"] {
        let mut wire = wire_list();
        wire.pointer_mut(pointer).unwrap()["other"] = json!(1);
        assert!(invalid_detail(wire).contains("other"), "{pointer}");
    }
}

#[test]
fn the_rows_of_all_groups_count_for_the_limit() {
    let half = vec![row("a"); MAX_ROWS / 2];
    let mut list = list_of(half.clone());
    list.groups.push(SubtitleGroup {
        clip_id: "clip-2".to_owned(),
        subtitles: 2,
        video_name: None,
        rows: half,
    });
    assert_eq!(list.check(), Ok(()));
    list.groups[1].rows.push(row("a"));
    assert_eq!(
        list.check(),
        Err("the list has 100001 rows, more than 100000".to_owned())
    );
}

#[test]
fn a_text_has_at_most_1000_characters_and_not_bytes() {
    // Each of these characters takes three bytes, and each emoji four.
    for character in ["a", "字", "🎬"] {
        assert_eq!(
            list_of(vec![row(&character.repeat(MAX_TEXT_CHARS))]).check(),
            Ok(())
        );
        assert_eq!(
            list_of(vec![row("a"), row(&character.repeat(MAX_TEXT_CHARS + 1))]).check(),
            Err("the text of row 1 has 1001 characters, more than 1000".to_owned())
        );
    }
}

#[test]
fn the_other_limits_of_a_list_hold() {
    let too_large = MAX_SAFE_INTEGER + 1;
    let faults: [(fn(&mut SubtitleList, u64), &str); 11] = [
        (|list, large| list.revision = large, "the revision"),
        (|list, _| list.groups[0].rows.clear(), "group 0 has no row"),
        (|list, large| list.groups[0].rows[0].0 = large, "a time"),
        (|list, large| list.groups[0].rows[0].1 = large, "a time"),
        (
            |list, _| list.groups[0].rows[0].2 = "0".repeat(101),
            "the label of row 0",
        ),
        (
            |list, _| list.groups[0].clip_id = "c".repeat(1001),
            "the clip id of group 0",
        ),
        (
            |list, large| list.groups[0].subtitles = large,
            "the number of the subtitles of group 0",
        ),
        (
            |list, _| list.groups[0].video_name = Some("n".repeat(1001)),
            "the video name of group 0",
        ),
        (
            |list, _| list.videos[0].source_id = "s".repeat(1001),
            "the source id of video 0",
        ),
        (
            |list, _| list.videos[0].name = "n".repeat(1001),
            "the name of video 0",
        ),
        (
            |list, _| list.videos = vec![list.videos[0].clone(); 100_001],
            "the list has 100001 videos, more than 100000",
        ),
    ];
    for (break_it, start) in faults {
        let mut list = list_of(vec![row("a")]);
        list.videos = vec![SubtitleVideo {
            source_id: "s".repeat(1000),
            name: "n".repeat(1000),
            has_subtitles: false,
            can_recognize: true,
        }];
        assert_eq!(list.check(), Ok(()));
        break_it(&mut list, too_large);
        let fault = list.check().unwrap_err();
        assert!(fault.starts_with(start), "{fault}");
    }
}

// The requests to the main window.

#[test]
fn the_event_of_a_request_has_the_number_that_a_take_accepts() {
    let number = SubtitlesRequestNumber { number: 7 };
    let payload = serde_json::to_value(number).unwrap();
    assert_eq!(payload, json!({ "number": 7 }));
    assert_eq!(parse_object(Some(payload)), Ok(number));
    for value in [
        json!({}),
        json!({ "number": -1 }),
        json!({ "number": 1.5 }),
        json!({ "number": "7" }),
        json!({ "number": 7, "other": 1 }),
        json!([7]),
        json!(7),
    ] {
        assert!(
            parse_object::<SubtitlesRequestNumber>(Some(value.clone())).is_err(),
            "{value}"
        );
    }
}

#[test]
fn an_answer_is_a_json_object_with_the_number_of_its_request() {
    let read = |value| parse_object::<SubtitlesRequestAnswer>(Some(value));
    let answer = read(json!({ "number": 7, "answer": { "kind": "ready", "cues": [1] } })).unwrap();
    assert_eq!(answer.number, 7);
    assert_eq!(
        serde_json::Value::from(answer.answer),
        json!({ "kind": "ready", "cues": [1] })
    );
    for value in [
        json!({ "number": 7 }),
        json!({ "answer": {} }),
        json!({ "number": 7, "answer": null }),
        json!({ "number": 7, "answer": [] }),
        json!({ "number": 7, "answer": "ready" }),
        json!({ "number": 7, "answer": {}, "other": 1 }),
        json!([7, {}]),
    ] {
        assert!(read(value.clone()).is_err(), "{value}");
    }
}

#[test]
fn a_taken_request_goes_to_the_page_as_it_came() {
    let request = json!({ "kind": "import", "cues": [{ "startMs": 1 }] });
    assert_eq!(
        serde_json::to_value(TakenRequest(Arc::new(request.clone()))).unwrap(),
        request
    );
}

// The jump and the action.

#[test]
fn a_jump_names_a_revision_and_a_row_that_a_list_can_have() {
    let read = |value| {
        parse_object::<SubtitleJump>(Some(value)).and_then(|jump| jump.check().map(|()| jump))
    };
    let jump = read(json!({ "revision": 5, "row": 99_999 })).unwrap();
    assert_eq!(
        jump,
        SubtitleJump {
            revision: 5,
            row: 99_999
        }
    );
    assert_eq!(
        serde_json::to_value(jump).unwrap(),
        json!({ "revision": 5, "row": 99_999 })
    );
    for value in [
        json!({ "revision": 5, "row": 100_000 }),
        json!({ "revision": MAX_SAFE_INTEGER + 1, "row": 0 }),
        json!({ "revision": 5, "row": -1 }),
        json!({ "revision": 5 }),
        json!({ "revision": 5, "row": 0, "clipId": "clip-1" }),
        json!([5, 0]),
        json!(null),
    ] {
        assert!(read(value.clone()).is_err(), "{value}");
    }
}

#[test]
fn a_current_row_names_a_revision_and_a_row_that_a_list_can_have_or_no_row() {
    let read = |value| {
        parse_object::<CurrentSubtitle>(Some(value))
            .and_then(|current| current.check().map(|()| current))
    };
    for value in [
        json!({ "revision": MAX_SAFE_INTEGER, "row": 99_999, "recognition": null, "sequence": 1 }),
        json!({ "revision": 0, "row": 0, "recognition": null, "sequence": 2 }),
        json!({ "revision": 5, "row": null, "recognition": null, "sequence": 3 }),
    ] {
        let current = read(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(current).unwrap(), value);
    }
    for value in [
        json!({ "revision": 5, "row": 100_000, "sequence": 1 }),
        json!({ "revision": MAX_SAFE_INTEGER + 1, "row": 0, "sequence": 1 }),
        json!({ "revision": MAX_SAFE_INTEGER + 1, "row": null, "sequence": 1 }),
        json!({ "revision": 5, "row": -1, "sequence": 1 }),
        json!({ "revision": 5, "row": 0.5, "sequence": 1 }),
        json!({ "row": 0, "sequence": 1 }),
        json!({ "revision": 5, "row": 0 }),
        json!({ "revision": 5, "row": 0, "sequence": -1 }),
        json!({ "revision": 5, "row": 0, "sequence": 1, "clipId": "clip-1" }),
        json!([5, 0, null, 1]),
        json!(null),
    ] {
        assert!(read(value.clone()).is_err(), "{value}");
    }
}

#[test]
fn the_recognition_that_runs_goes_to_the_page_in_the_form_that_it_came_in() {
    let read = |recognition: serde_json::Value| {
        parse_object::<CurrentSubtitle>(Some(
            json!({ "revision": 5, "row": null, "recognition": recognition, "sequence": 1 }),
        ))
        .and_then(|current| current.check().map(|()| current))
    };
    for recognition in [
        json!({ "name": "a.mp4", "step": "starting", "percent": null }),
        json!({ "name": "a.mp4", "step": "checkingAudio", "percent": 0 }),
        json!({ "name": "访谈.mp4", "step": "recognizing", "percent": 100 }),
        json!({ "name": "n".repeat(1000), "step": "canceling", "percent": null }),
    ] {
        let current = read(recognition.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(current).unwrap()["recognition"],
            recognition
        );
    }
    for recognition in [
        json!({ "name": "n".repeat(1001), "step": "starting", "percent": null }),
        json!({ "name": null, "step": "starting", "percent": null }),
        json!({ "name": "a.mp4", "step": "finished", "percent": null }),
        json!({ "name": "a.mp4", "step": "recognizing", "percent": 101 }),
        json!({ "name": "a.mp4", "step": "recognizing", "percent": 0.5 }),
        json!({ "name": "a.mp4", "step": "recognizing", "percent": -1 }),
        json!({ "name": "a.mp4", "step": "recognizing", "percent": 1, "job": 1 }),
        json!("starting"),
    ] {
        assert!(read(recognition.clone()).is_err(), "{recognition}");
    }
}

#[test]
fn only_the_named_actions_are_accepted() {
    let read = |value| parse_object::<SubtitlesShortcut>(Some(value));
    for name in [
        "togglePlayback",
        "markIn",
        "markOut",
        "undo",
        "redo",
        "stepOrJumpBack",
        "stepOrJumpForward",
        "stepBackOneFrame",
        "stepForwardOneFrame",
        "stepBackTenFrames",
        "stepForwardTenFrames",
        "jumpBackOneSecond",
        "jumpForwardOneSecond",
        "jumpBackThirtySeconds",
        "jumpForwardThirtySeconds",
    ] {
        let wire = json!({ "action": name, "repeat": true });
        let shortcut = read(wire.clone()).unwrap();
        assert!(shortcut.repeat);
        assert_eq!(serde_json::to_value(shortcut).unwrap(), wire);
    }
    for value in [
        // An action of the key table that the window does not send.
        json!({ "action": "exportVideo", "repeat": false }),
        json!({ "action": "TogglePlayback", "repeat": false }),
        json!({ "action": "undo" }),
        json!({ "action": "undo", "repeat": "false" }),
        json!({ "action": "undo", "repeat": false, "key": "z" }),
        json!(["undo", false]),
    ] {
        assert!(read(value.clone()).is_err(), "{value}");
    }
}

// The codes and the labels.

#[test]
fn only_macos_and_windows_open_the_window() {
    assert_eq!(check_target(true), Ok(()));
    assert_eq!(
        check_target(false).unwrap_err().code,
        SubtitlesWindowErrorCode::UnsupportedTarget
    );
    assert_eq!(
        speech::SUPPORTED,
        cfg!(any(target_os = "macos", target_os = "windows"))
    );
}

#[test]
fn a_refusal_goes_to_the_page_as_a_code_and_a_diagnostic() {
    for (code, name) in [
        (
            SubtitlesWindowErrorCode::UnsupportedTarget,
            "unsupportedTarget",
        ),
        (SubtitlesWindowErrorCode::InvalidRequest, "invalidRequest"),
        (SubtitlesWindowErrorCode::Superseded, "superseded"),
        (SubtitlesWindowErrorCode::Closed, "closed"),
        (
            SubtitlesWindowErrorCode::WindowUnavailable,
            "windowUnavailable",
        ),
    ] {
        assert_eq!(
            serde_json::to_value(SubtitlesWindowError::from(code)).unwrap(),
            json!({ "code": name })
        );
    }
    assert_eq!(
        serde_json::to_value(invalid_request("a fault".to_owned())).unwrap(),
        json!({ "code": "invalidRequest", "detail": "a fault" })
    );
}

#[test]
fn only_the_label_of_the_subtitle_window_passes() {
    assert!(is_subtitles_window("subtitles"));
    assert!(!is_subtitles_window(crate::MAIN_WINDOW_LABEL));
    assert!(!is_subtitles_window(crate::SETTINGS_WINDOW_LABEL));
}

// The size.

#[test]
fn a_new_window_is_not_higher_than_the_work_area() {
    assert_eq!(initial_height(None), 640.0);
    assert_eq!(initial_height(Some(1055.0)), 640.0);
    assert_eq!(initial_height(Some(680.0)), 640.0);
    // A display of 720 pixels, less the menu bar and the Dock.
    assert_eq!(initial_height(Some(625.0)), 585.0);
    // The window does not get smaller than its minimum size.
    assert_eq!(initial_height(Some(200.0)), 240.0);
}

// The level.

#[test]
fn the_window_floats_only_while_a_window_of_the_application_has_the_focus() {
    assert_eq!(level_for_focus([false, true, false]), WindowLevel::Floating);
    // The subtitle window itself counts too.
    assert_eq!(level_for_focus([true]), WindowLevel::Floating);
    assert_eq!(level_for_focus([false, false]), WindowLevel::Normal);
    assert_eq!(level_for_focus([]), WindowLevel::Normal);
    // On Windows, the main window owns the window, so its level never changes (ADR 092).
    assert_eq!(LEVEL_FOLLOWS_FOCUS, cfg!(target_os = "macos"));
}

// The order of the messages.

/// What can come between two steps of an opening or an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// The page of the main window loads again at this time.
    Reload(u64),
    /// The main window is destroyed.
    End,
    /// The user closes the subtitle window.
    Close,
}

/// The place where a test puts an [`Event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// Before the opening looks for an open window: it waits for a window that is going.
    Raising,
    /// After the opening found the open window, while it brings the window forward.
    Raised,
    /// The build runs, and no window has the label yet.
    Building,
    /// The build ended: the window has the label, and the opening did not check again yet.
    Built,
    /// After the first look of an update or of a current row, before the store.
    Looked,
}

/// A window with no Tauri. Its destroy ends at once, and the end of a window reaches the state as
/// the handler of `Destroyed` in `lib.rs` sends it.
struct FakeWindow<'a> {
    state: &'a SubtitlesWindowState,
    open: Cell<bool>,
    fails: Cell<bool>,
    planned: Cell<Option<(Moment, Event)>>,
    calls: RefCell<Vec<&'static str>>,
    /// The number of the last message of a current row.
    sequence: Cell<u64>,
}

impl<'a> FakeWindow<'a> {
    fn new(state: &'a SubtitlesWindowState) -> Self {
        Self {
            state,
            open: Cell::new(false),
            fails: Cell::new(false),
            planned: Cell::new(None),
            calls: RefCell::new(Vec::new()),
            sequence: Cell::new(0),
        }
    }

    fn plan(&self, moment: Moment, event: Event) {
        self.planned.set(Some((moment, event)));
    }

    fn reach(&self, moment: Moment) {
        if let Some((planned, event)) = self.planned.get() {
            if planned == moment {
                self.planned.set(None);
                self.happen(event);
            }
        }
    }

    fn happen(&self, event: Event) {
        match event {
            Event::Reload(floor) => state::main_page_loaded(self.state, self, floor),
            Event::End => state::main_window_ended(self.state, self),
            Event::Close => self.destroy(),
        }
    }

    /// The calls since the last read.
    fn take_calls(&self) -> Vec<&'static str> {
        self.calls.take()
    }

    fn stored(&self) -> Option<u64> {
        self.state.newest().map(|list| list.revision)
    }

    fn open(&self, revision: u64) -> Result<(), SubtitlesWindowErrorCode> {
        state::open(self.state, self, list_at(revision)).map_err(|error| error.code)
    }

    fn update(&self, revision: u64) -> Result<bool, SubtitlesWindowErrorCode> {
        state::update(self.state, self, list_at(revision)).map_err(|error| error.code)
    }

    /// Sends the row `row` of the list with this revision as the current row.
    fn set_current(
        &self,
        revision: u64,
        row: Option<usize>,
    ) -> Result<bool, SubtitlesWindowErrorCode> {
        self.sequence.set(self.sequence.get() + 1);
        self.set_current_again(self.sequence.get(), revision, row)
    }

    /// Sends a current row in the message with the number `sequence`.
    fn set_current_again(
        &self,
        sequence: u64,
        revision: u64,
        row: Option<usize>,
    ) -> Result<bool, SubtitlesWindowErrorCode> {
        let current = CurrentSubtitle {
            revision,
            row,
            recognition: None,
            sequence,
        };
        state::set_current(self.state, self, current).map_err(|error| error.code)
    }

    /// The revision and the row of the stored current row.
    fn stored_current(&self) -> Option<(u64, Option<usize>)> {
        self.state
            .current()
            .map(|current| (current.revision, current.row))
    }
}

impl ListWindow for FakeWindow<'_> {
    type Built = ();

    fn is_open(&self) -> bool {
        let open = self.open.get();
        self.reach(Moment::Looked);
        open
    }

    fn bring_forward(&self) -> bool {
        self.reach(Moment::Raising);
        let open = self.open.get();
        if open {
            self.calls.borrow_mut().push("raise");
            self.reach(Moment::Raised);
        }
        open
    }

    fn build(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("build");
        self.reach(Moment::Building);
        if self.fails.get() {
            return Err("no window".to_owned());
        }
        assert!(!self.open.replace(true), "two windows");
        self.reach(Moment::Built);
        Ok(())
    }

    fn settle(&self, (): (), _revision: u64) {
        self.calls.borrow_mut().push("settle");
    }

    fn announce_list(&self) {
        self.calls.borrow_mut().push("announce");
    }

    fn announce_current(&self) {
        self.calls.borrow_mut().push("announce current");
    }

    fn destroy(&self) {
        if self.open.replace(false) {
            self.calls.borrow_mut().push("destroy");
            self.state.window_closed();
        }
    }
}

fn list_at(revision: u64) -> SubtitleList {
    SubtitleList {
        revision,
        ..list_of(vec![row("a")])
    }
}

#[test]
fn an_open_builds_one_window_and_a_second_open_brings_it_forward() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    assert_eq!(window.open(10), Ok(()));
    // The page reads the list when it mounts, so it gets no message.
    assert_eq!(window.take_calls(), ["build", "settle"]);
    assert_eq!(window.stored(), Some(10));

    assert_eq!(window.open(11), Ok(()));
    assert_eq!(window.take_calls(), ["raise", "announce"]);
    assert_eq!(window.stored(), Some(11));
}

#[test]
fn an_open_that_arrives_late_keeps_the_newer_list_and_still_raises_the_window() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(20).unwrap();
    window.take_calls();
    assert_eq!(window.open(19), Ok(()));
    assert_eq!(window.stored(), Some(20));
    assert_eq!(window.take_calls(), ["raise", "announce"]);
}

#[test]
fn an_old_or_repeated_open_builds_no_window_after_a_close() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(20).unwrap();
    window.take_calls();
    // The answer to the open got lost, and the IPC sends it a second time.
    assert_eq!(window.open(20), Ok(()));
    assert_eq!(window.take_calls(), ["raise", "announce"]);
    window.happen(Event::Close);
    window.take_calls();
    for revision in [19, 20] {
        assert_eq!(
            window.open(revision),
            Err(SubtitlesWindowErrorCode::Superseded)
        );
        assert_eq!(window.stored(), None);
        assert!(window.take_calls().is_empty());
    }
    assert_eq!(window.open(21), Ok(()));
    assert_eq!(window.stored(), Some(21));
}

#[test]
fn an_update_stores_only_a_newer_list_and_announces_only_that() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.take_calls();

    assert_eq!(window.update(12), Ok(true));
    assert_eq!(window.take_calls(), ["announce"]);
    // The update before it arrives after it, and the same one arrives twice.
    assert_eq!(window.update(11), Ok(true));
    assert_eq!(window.update(12), Ok(true));
    assert_eq!(window.stored(), Some(12));
    assert!(window.take_calls().is_empty());
}

#[test]
fn an_update_with_no_window_answers_false_and_keeps_no_list() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    assert_eq!(window.update(10), Ok(false));
    assert_eq!(window.stored(), None);

    window.open(11).unwrap();
    window.happen(Event::Close);
    assert_eq!(window.stored(), None);
    window.take_calls();
    assert_eq!(window.update(12), Ok(false));
    assert_eq!(window.stored(), None);
    assert!(window.take_calls().is_empty());
}

#[test]
fn an_update_whose_window_closes_before_the_store_leaves_no_list() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.take_calls();
    window.plan(Moment::Looked, Event::Close);
    assert_eq!(window.update(11), Ok(false));
    assert_eq!(window.stored(), None);
    assert_eq!(window.take_calls(), ["destroy"]);
}

#[test]
fn an_update_during_a_reload_or_the_end_is_refused() {
    for (event, code) in [
        (Event::Reload(20), SubtitlesWindowErrorCode::Superseded),
        (Event::End, SubtitlesWindowErrorCode::Closed),
    ] {
        let state = SubtitlesWindowState::default();
        let window = FakeWindow::new(&state);
        window.open(10).unwrap();
        window.plan(Moment::Looked, event);
        assert_eq!(window.update(11), Err(code), "{event:?}");
        assert_eq!(window.stored(), None, "{event:?}");
        assert!(!window.open.get(), "{event:?}");
    }
}

#[test]
fn a_current_row_is_stored_and_announced_also_before_its_list() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.take_calls();
    assert_eq!(window.stored_current(), None);

    assert_eq!(window.set_current(10, Some(3)), Ok(true));
    assert_eq!(window.stored_current(), Some((10, Some(3))));
    assert_eq!(window.set_current(10, None), Ok(true));
    assert_eq!(window.stored_current(), Some((10, None)));

    // Another thread still checks list 12.
    assert_eq!(window.set_current(12, Some(4)), Ok(true));
    assert_eq!(window.stored(), Some(10));
    assert_eq!(window.stored_current(), Some((12, Some(4))));
    assert_eq!(window.update(12), Ok(true));
    assert_eq!(window.stored_current(), Some((12, Some(4))));

    // The row of the list before stays until the next message.
    assert_eq!(window.update(13), Ok(true));
    assert_eq!(window.stored_current(), Some((12, Some(4))));
    assert_eq!(
        window.take_calls(),
        [
            "announce current",
            "announce current",
            "announce current",
            "announce",
            "announce"
        ]
    );
}

#[test]
fn an_old_message_of_a_current_row_does_not_replace_a_newer_one() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.set_current(10, Some(3)).unwrap();
    window.set_current(10, Some(4)).unwrap();
    window.take_calls();

    // The IPC sends each of the two messages a second time.
    for sequence in [1, 2] {
        assert_eq!(window.set_current_again(sequence, 10, Some(3)), Ok(true));
        assert_eq!(window.stored_current(), Some((10, Some(4))));
    }
    assert!(window.take_calls().is_empty());

    assert_eq!(window.set_current_again(3, 10, None), Ok(true));
    assert_eq!(window.stored_current(), Some((10, None)));

    // The first message of a new window counts, and not one for the window before it.
    window.happen(Event::Close);
    window.open(12).unwrap();
    assert_eq!(window.set_current_again(4, 11, Some(3)), Ok(true));
    assert_eq!(window.stored_current(), None);
    assert_eq!(window.set_current_again(5, 12, Some(3)), Ok(true));
    assert_eq!(window.stored_current(), Some((12, Some(3))));
}

#[test]
fn a_current_row_with_no_window_answers_false_and_is_not_kept() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    assert_eq!(window.set_current(10, Some(0)), Ok(false));
    assert_eq!(window.stored_current(), None);

    window.open(11).unwrap();
    window.set_current(11, Some(0)).unwrap();
    window.happen(Event::Close);
    assert_eq!(window.stored_current(), None);
    window.take_calls();
    assert_eq!(window.set_current(11, Some(1)), Ok(false));
    assert_eq!(window.stored_current(), None);

    // The window closes after the look and before the store.
    window.open(12).unwrap();
    window.take_calls();
    window.plan(Moment::Looked, Event::Close);
    assert_eq!(window.set_current(12, Some(1)), Ok(false));
    assert_eq!(window.stored_current(), None);
    assert_eq!(window.take_calls(), ["destroy"]);
}

#[test]
fn a_reload_and_the_end_remove_the_current_row_and_refuse_a_late_one() {
    for (event, code) in [
        (Event::Reload(20), SubtitlesWindowErrorCode::Superseded),
        (Event::End, SubtitlesWindowErrorCode::Closed),
    ] {
        let state = SubtitlesWindowState::default();
        let window = FakeWindow::new(&state);
        window.open(10).unwrap();
        window.set_current(10, Some(2)).unwrap();
        window.happen(event);
        assert_eq!(window.stored_current(), None, "{event:?}");
        assert_eq!(window.set_current(10, Some(3)), Err(code), "{event:?}");

        // The event comes after the look and before the store.
        let state = SubtitlesWindowState::default();
        let window = FakeWindow::new(&state);
        window.open(10).unwrap();
        window.plan(Moment::Looked, event);
        assert_eq!(window.set_current(10, Some(3)), Err(code), "{event:?}");
        assert_eq!(window.stored_current(), None, "{event:?}");
    }
}

#[test]
fn a_reload_destroys_the_window_and_refuses_the_late_lists_of_the_old_page() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.happen(Event::Reload(20));
    assert_eq!(window.take_calls(), ["build", "settle", "destroy"]);
    assert_eq!(window.stored(), None);

    assert_eq!(window.open(19), Err(SubtitlesWindowErrorCode::Superseded));
    assert_eq!(window.update(19), Err(SubtitlesWindowErrorCode::Superseded));
    assert!(window.take_calls().is_empty());
    assert_eq!(window.stored(), None);

    // The new page can take its first revision in the same microsecond as the load.
    assert_eq!(window.open(20), Ok(()));
    assert_eq!(window.take_calls(), ["build", "settle"]);
}

#[test]
fn the_floor_never_goes_down() {
    // A change of the system clock can give a later load an earlier time.
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.happen(Event::Reload(20));
    window.happen(Event::Reload(5));
    assert_eq!(window.open(19), Err(SubtitlesWindowErrorCode::Superseded));
    assert_eq!(window.open(20), Ok(()));
}

#[test]
fn the_end_of_the_main_window_destroys_the_window_and_refuses_each_later_list() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.happen(Event::End);
    assert!(!window.open.get());
    assert_eq!(window.stored(), None);
    assert_eq!(window.open(11), Err(SubtitlesWindowErrorCode::Closed));
    assert_eq!(window.update(12), Err(SubtitlesWindowErrorCode::Closed));
    assert_eq!(window.stored(), None);
}

#[test]
fn a_reload_or_the_end_at_each_step_of_an_opening_leaves_no_window_and_no_list() {
    for (event, code) in [
        (Event::Reload(20), SubtitlesWindowErrorCode::Superseded),
        (Event::End, SubtitlesWindowErrorCode::Closed),
    ] {
        for (moment, calls) in [
            // The opening did not start the build yet.
            (Moment::Raising, &[][..]),
            // The event finds no window, so the opening destroys the window that it built.
            (Moment::Building, &["build", "destroy"][..]),
            // The event finds the window and destroys it.
            (Moment::Built, &["build", "destroy"][..]),
        ] {
            let state = SubtitlesWindowState::default();
            let window = FakeWindow::new(&state);
            window.plan(moment, event);
            assert_eq!(window.open(10), Err(code), "{event:?} {moment:?}");
            assert_eq!(window.take_calls(), calls, "{event:?} {moment:?}");
            assert!(!window.open.get(), "{event:?} {moment:?}");
            assert_eq!(window.stored(), None, "{event:?} {moment:?}");
        }
    }
}

#[test]
fn a_close_during_an_opening_keeps_the_list_for_the_new_window() {
    // The user closes the window, and opens it again before its end arrives.
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    window.set_current(10, Some(1)).unwrap();
    window.take_calls();
    window.plan(Moment::Raising, Event::Close);
    assert_eq!(window.open(11), Ok(()));
    assert_eq!(window.take_calls(), ["destroy", "build", "settle"]);
    assert_eq!(window.stored(), Some(11));
    // The row of the window that closed is not the first one of the new window.
    assert_eq!(window.stored_current(), None);

    // The user closes the window while the opening brings it forward.
    window.plan(Moment::Raised, Event::Close);
    assert_eq!(window.open(12), Ok(()));
    assert_eq!(window.take_calls(), ["raise", "destroy", "build", "settle"]);
    assert_eq!(window.stored(), Some(12));
}

#[test]
fn an_update_whose_window_closed_clears_no_list_of_a_later_opening() {
    // The update stored list 11 for a window that closed. Before it clears that list, the user
    // opens the window again with list 12.
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(12).unwrap();
    state.clear_up_to(11);
    assert_eq!(window.stored(), Some(12));
    state.clear_up_to(12);
    assert_eq!(window.stored(), None);
}

#[test]
fn a_build_that_fails_clears_the_list() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    // The row of a window that closes while the next opening runs.
    window.open(8).unwrap();
    window.set_current(8, Some(1)).unwrap();
    window.plan(Moment::Raising, Event::Close);
    window.fails.set(true);
    assert_eq!(
        state::open(&state, &window, list_at(10)),
        Err(SubtitlesWindowError {
            code: SubtitlesWindowErrorCode::WindowUnavailable,
            detail: Some("no window".to_owned()),
        })
    );
    assert_eq!(window.stored(), None);
    assert_eq!(window.stored_current(), None);

    window.fails.set(false);
    assert_eq!(window.open(11), Ok(()));
    assert_eq!(window.stored(), Some(11));
}

#[test]
fn the_fallback_shows_only_a_window_of_the_page_that_the_main_window_shows() {
    let state = SubtitlesWindowState::default();
    let window = FakeWindow::new(&state);
    window.open(10).unwrap();
    assert!(state.may_reveal(10));
    window.happen(Event::Reload(20));
    assert!(!state.may_reveal(10));

    window.open(21).unwrap();
    assert!(state.may_reveal(21));
    window.happen(Event::End);
    assert!(!state.may_reveal(21));
}

#[test]
fn two_openings_at_the_same_time_build_one_window() {
    // The second opening starts while the build of the first one runs. It waits, and then finds
    // the window.
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;

    struct SlowWindow {
        open: AtomicBool,
        builds: AtomicUsize,
        raises: AtomicUsize,
        building: mpsc::SyncSender<()>,
    }

    impl ListWindow for SlowWindow {
        type Built = ();

        fn is_open(&self) -> bool {
            self.open.load(Ordering::SeqCst)
        }

        fn bring_forward(&self) -> bool {
            let open = self.is_open();
            if open {
                self.raises.fetch_add(1, Ordering::SeqCst);
            }
            open
        }

        fn build(&self) -> Result<(), String> {
            self.builds.fetch_add(1, Ordering::SeqCst);
            self.building.send(()).unwrap();
            // Time for the other opening to come to the lock. The test passes at each speed: with
            // no wait here, the second opening only comes later.
            std::thread::sleep(Duration::from_millis(50));
            self.open.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn settle(&self, (): (), _revision: u64) {}

        fn announce_list(&self) {}

        fn announce_current(&self) {}

        fn destroy(&self) {}
    }

    let state = SubtitlesWindowState::default();
    let (building, started) = mpsc::sync_channel(2);
    let window = SlowWindow {
        open: AtomicBool::new(false),
        builds: AtomicUsize::new(0),
        raises: AtomicUsize::new(0),
        building,
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| state::open(&state, &window, list_at(10)));
        started.recv().unwrap();
        // The main thread does not wait for the opening, and the list of the new window stays.
        state.window_closed();
        assert!(state.newest().is_some());
        let second = scope.spawn(|| state::open(&state, &window, list_at(11)));
        assert_eq!(first.join().unwrap(), Ok(()));
        assert_eq!(second.join().unwrap(), Ok(()));
    });
    assert_eq!(window.builds.load(Ordering::SeqCst), 1);
    assert_eq!(window.raises.load(Ordering::SeqCst), 1);
    assert_eq!(state.newest().unwrap().revision, 11);
}
