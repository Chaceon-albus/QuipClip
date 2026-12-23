use super::*;
use crate::commands::export::tests::TestDirectory;
use serde_json::json;
use std::cell::Cell;
use std::fs;

fn cue(start_ms: u64, end_ms: u64, text: &str) -> SubtitleCue {
    SubtitleCue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    }
}

fn request_of(cues: Vec<SubtitleCue>, suggested_name: Option<&str>) -> SaveSubtitlesRequest {
    SaveSubtitlesRequest {
        cues,
        suggested_name: suggested_name.map(str::to_owned),
    }
}

/// The JSON of `request`, as the page sends it.
fn json_of(request: &SaveSubtitlesRequest) -> serde_json::Value {
    json!({
        "cues": request
            .cues
            .iter()
            .map(|cue| json!({ "startMs": cue.start_ms, "endMs": cue.end_ms, "text": cue.text }))
            .collect::<Vec<_>>(),
        "suggestedName": request.suggested_name,
    })
}

/// `count` cues of 1 ms, each 1 ms after the cue before it.
fn cues_of(count: usize) -> Vec<SubtitleCue> {
    (0..count as u64)
        .map(|index| cue(index * 2, index * 2 + 1, "a"))
        .collect()
}

/// The fault of `request`, or `None` when the check accepts it.
fn fault_of(request: &SaveSubtitlesRequest) -> Option<String> {
    check_request(request).err()
}

/// Run [`save_subtitles_with`] on `value` with a dialog that must not open, and give its error.
fn refusal_of(value: Option<serde_json::Value>) -> SubtitlesError {
    let opened = Cell::new(false);
    let error = save_subtitles_with(
        value,
        |_| {
            opened.set(true);
            Ok(Some(PathBuf::from("/never/opened.srt")))
        },
        |_, _| panic!("a refused request must not write"),
    )
    .unwrap_err();
    assert!(!opened.get(), "a refused request must not open the dialog");
    error
}

#[test]
fn the_subrip_text_has_crlf_numbers_times_and_an_empty_line_after_each_cue() {
    let text = subrip_text(&[
        cue(0, 1_500, "Hello"),
        cue(1_500, 61_001, "two\nlines"),
        cue(3_723_004, 3_723_005, "你好"),
    ]);
    assert_eq!(
        text,
        "1\r\n00:00:00,000 --> 00:00:01,500\r\nHello\r\n\r\n\
         2\r\n00:00:01,500 --> 00:01:01,001\r\ntwo\r\nlines\r\n\r\n\
         3\r\n01:02:03,004 --> 01:02:03,005\r\n你好\r\n\r\n"
    );
    // No line ends with a lone line feed, and no line ends with a lone carriage return.
    assert!(!text.replace("\r\n", "").contains('\n'));
    assert!(!text.replace("\r\n", "").contains('\r'));
}

#[test]
fn no_cue_gives_an_empty_text() {
    assert_eq!(subrip_text(&[]), "");
}

#[test]
fn the_hours_of_a_time_keep_two_digits_or_more() {
    // One digit of hours gets a leading zero.
    assert_eq!(subrip_time(3_600_000), "01:00:00,000");
    assert_eq!(
        subrip_time(9 * 3_600_000 + 59 * 60_000 + 59_999),
        "09:59:59,999"
    );
    // Two digits.
    assert_eq!(
        subrip_time(12 * 3_600_000 + 34 * 60_000 + 56_789),
        "12:34:56,789"
    );
    assert_eq!(subrip_time(99 * 3_600_000), "99:00:00,000");
    // More than two digits keep all of them.
    assert_eq!(subrip_time(100 * 3_600_000), "100:00:00,000");
    assert_eq!(subrip_time(123 * 3_600_000 + 7), "123:00:00,007");
    // The latest time of a cue: 2^53 - 1 ms.
    assert_eq!(subrip_time(MAX_TIME_MS), "2501999792:59:00,991");
}

#[test]
fn a_valid_request_is_written_as_utf8_with_no_byte_order_mark() {
    let directory = TestDirectory::new();
    let chosen = directory.path.join("speech.srt");
    let seen_name = Cell::new(None::<String>);
    let saved = save_subtitles_with(
        Some(json_of(&request_of(
            vec![cue(0, 1_000, "première\nligne"), cue(1_000, 2_000, "字幕")],
            Some("interview.srt"),
        ))),
        |name| {
            seen_name.set(name.map(str::to_owned));
            Ok(Some(chosen.clone()))
        },
        fsutil::write_bytes_atomically,
    )
    .unwrap();
    assert_eq!(seen_name.take().as_deref(), Some("interview.srt"));
    assert_eq!(saved.path, chosen.to_string_lossy());
    let bytes = fs::read(&chosen).unwrap();
    assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        "1\r\n00:00:00,000 --> 00:00:01,000\r\npremière\r\nligne\r\n\r\n\
         2\r\n00:00:01,000 --> 00:00:02,000\r\n字幕\r\n\r\n"
    );
}

#[test]
fn the_dialog_gets_no_name_when_the_request_has_none() {
    for value in [
        json!({ "cues": [] }),
        json!({ "cues": [], "suggestedName": null }),
    ] {
        let seen = Cell::new(Some(Some("unset".to_owned())));
        let error = save_subtitles_with(
            Some(value),
            |name| {
                seen.set(Some(name.map(str::to_owned)));
                Ok(None)
            },
            |_, _| panic!("a cancel must not write"),
        )
        .unwrap_err();
        assert_eq!(error, refusal(SubtitlesErrorCode::Canceled));
        assert_eq!(seen.take(), Some(None));
    }
}

#[test]
fn no_path_from_the_dialog_is_canceled_and_writes_nothing() {
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], Some("a.srt")))),
        |_| Ok(None),
        |_, _| panic!("a cancel must not write"),
    )
    .unwrap_err();
    assert_eq!(error, refusal(SubtitlesErrorCode::Canceled));
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({ "code": "canceled" })
    );
}

#[test]
fn a_failed_dialog_ends_the_command_with_its_error() {
    let failure = SubtitlesError {
        code: SubtitlesErrorCode::CommandExecutionFailed,
        detail: Some("the save dialog gave no file path".to_owned()),
    };
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Err(failure.clone()),
        |_, _| panic!("a failed dialog must not write"),
    )
    .unwrap_err();
    assert_eq!(error, failure);
}

#[test]
fn an_empty_list_of_cues_writes_an_empty_file() {
    let directory = TestDirectory::new();
    let chosen = directory.path.join("empty.srt");
    save_subtitles_with(
        Some(json!({ "cues": [] })),
        |_| Ok(Some(chosen.clone())),
        fsutil::write_bytes_atomically,
    )
    .unwrap();
    assert_eq!(fs::read(&chosen).unwrap(), b"");
}

#[test]
fn the_number_of_cues_is_refused_one_past_its_bound() {
    assert_eq!(fault_of(&request_of(cues_of(MAX_CUES), None)), None);
    assert_eq!(
        fault_of(&request_of(cues_of(MAX_CUES + 1), None)),
        Some("the request has 100001 cues, more than 100000".to_owned())
    );
    assert_eq!(MAX_CUES, 100_000);
}

#[test]
fn a_negative_time_or_a_time_that_is_not_an_integer_fails_the_decode() {
    for (start, end) in [
        (json!(-1), json!(5)),
        (json!(0), json!(-1)),
        (json!(0.5), json!(5)),
        (json!(0), json!(1.0)),
        (json!("0"), json!(5)),
        (json!(null), json!(5)),
    ] {
        let error = refusal_of(Some(json!({
            "cues": [{ "startMs": start, "endMs": end, "text": "a" }],
        })));
        assert_eq!(
            error.code,
            SubtitlesErrorCode::InvalidRequest,
            "{start} {end}"
        );
        assert!(error.detail.is_some());
    }
    // A time of 0 is the bound, and it passes.
    assert_eq!(fault_of(&request_of(vec![cue(0, 1, "a")], None)), None);
}

#[test]
fn a_time_later_than_the_largest_safe_integer_is_refused() {
    assert_eq!(
        fault_of(&request_of(
            vec![cue(MAX_TIME_MS - 1, MAX_TIME_MS, "a")],
            None
        )),
        None
    );
    assert_eq!(
        fault_of(&request_of(
            vec![cue(MAX_TIME_MS - 1, MAX_TIME_MS + 1, "a")],
            None
        )),
        Some(format!("a time of cue 1 is later than {MAX_TIME_MS} ms"))
    );
    assert_eq!(
        fault_of(&request_of(
            vec![cue(MAX_TIME_MS + 1, MAX_TIME_MS + 2, "a")],
            None
        )),
        Some(format!("a time of cue 1 is later than {MAX_TIME_MS} ms"))
    );
    assert_eq!(MAX_TIME_MS, 9_007_199_254_740_991);
}

#[test]
fn a_cue_that_does_not_end_after_its_start_is_refused() {
    assert_eq!(fault_of(&request_of(vec![cue(5, 6, "a")], None)), None);
    assert_eq!(
        fault_of(&request_of(vec![cue(5, 5, "a")], None)),
        Some("cue 1 does not end after its start".to_owned())
    );
    assert_eq!(
        fault_of(&request_of(vec![cue(0, 1, "a"), cue(5, 4, "b")], None)),
        Some("cue 2 does not end after its start".to_owned())
    );
}

#[test]
fn a_cue_that_starts_before_the_end_of_the_cue_before_it_is_refused() {
    // A cue may start at the end of the cue before it.
    assert_eq!(
        fault_of(&request_of(vec![cue(0, 10, "a"), cue(10, 20, "b")], None)),
        None
    );
    assert_eq!(
        fault_of(&request_of(vec![cue(0, 10, "a"), cue(9, 20, "b")], None)),
        Some("cue 2 starts before the end of cue 1".to_owned())
    );
    // The check compares each cue with the cue directly before it.
    assert_eq!(
        fault_of(&request_of(
            vec![cue(0, 10, "a"), cue(10, 30, "b"), cue(29, 40, "c")],
            None
        )),
        Some("cue 3 starts before the end of cue 2".to_owned())
    );
}

#[test]
fn a_text_of_more_than_1000_characters_is_refused() {
    // The bound counts characters, not bytes: each of these characters has three bytes.
    let longest = "字".repeat(MAX_TEXT_CHARS);
    assert_eq!(fault_of(&request_of(vec![cue(0, 1, &longest)], None)), None);
    let too_long = "字".repeat(MAX_TEXT_CHARS + 1);
    assert_eq!(
        fault_of(&request_of(vec![cue(0, 1, &too_long)], None)),
        Some("the text of cue 1 has 1001 characters, more than 1000".to_owned())
    );
    assert_eq!(MAX_TEXT_CHARS, 1_000);
}

#[test]
fn a_text_with_a_control_character_other_than_a_line_feed_is_refused() {
    assert_eq!(fault_of(&request_of(vec![cue(0, 1, "a\nb")], None)), None);
    for (ch, name) in [
        ('\r', "U+000D"),
        ('\t', "U+0009"),
        ('\0', "U+0000"),
        ('\u{7F}', "U+007F"),
        ('\u{85}', "U+0085"),
    ] {
        assert_eq!(
            fault_of(&request_of(vec![cue(0, 1, &format!("a{ch}b"))], None)),
            Some(format!(
                "the text of cue 1 holds the control character {name}"
            ))
        );
    }
}

#[test]
fn a_suggested_name_that_is_not_one_file_name_is_refused() {
    assert_eq!(fault_of(&request_of(vec![], None)), None);
    assert_eq!(fault_of(&request_of(vec![], Some("a.srt"))), None);
    let longest = "名".repeat(MAX_SUGGESTED_NAME_CHARS);
    assert_eq!(fault_of(&request_of(vec![], Some(&longest))), None);
    let too_long = "名".repeat(MAX_SUGGESTED_NAME_CHARS + 1);
    assert_eq!(
        fault_of(&request_of(vec![], Some(&too_long))),
        Some("the suggested name has 1001 characters, more than 1000".to_owned())
    );
    assert_eq!(
        fault_of(&request_of(vec![], Some(""))),
        Some("the suggested name is empty".to_owned())
    );
    assert_eq!(
        fault_of(&request_of(vec![], Some("."))),
        Some("the suggested name is ., which names a folder".to_owned())
    );
    assert_eq!(
        fault_of(&request_of(vec![], Some(".."))),
        Some("the suggested name is .., which names a folder".to_owned())
    );
    // A name of three dots is a file name.
    assert_eq!(fault_of(&request_of(vec![], Some("..."))), None);
    assert_eq!(
        fault_of(&request_of(vec![], Some("../a.srt"))),
        Some("the suggested name holds a /".to_owned())
    );
    assert_eq!(
        fault_of(&request_of(vec![], Some("a\nb.srt"))),
        Some("the suggested name holds the control character U+000A".to_owned())
    );
}

#[test]
fn the_dialog_of_windows_gets_a_name_that_windows_takes() {
    for (suggested, offered) in [
        ("clip.srt", Some("clip.srt")),
        ("第1集 – é😀 [x] 100%.srt", Some("第1集 – é😀 [x] 100%.srt")),
        ("a:b\\c*d?e\"f<g>h|i.srt", Some("a_b_c_d_e_f_g_h_i.srt")),
        ("clip.srt. .", Some("clip.srt")),
        (" .srt", Some(" .srt")),
        ("...", None),
    ] {
        assert_eq!(
            offered_name(suggested, true).as_deref(),
            offered,
            "{suggested}"
        );
        // macOS takes each name that passes the check of the request.
        assert_eq!(offered_name(suggested, false).as_deref(), Some(suggested));
        assert_eq!(fault_of(&request_of(vec![], Some(suggested))), None);
    }
}

#[test]
fn a_request_of_the_wrong_shape_is_refused_before_the_dialog() {
    let refused = [
        None,
        Some(json!([])),
        Some(json!("cues")),
        Some(json!({})),
        Some(json!({ "cues": [], "path": "/tmp/a.srt" })),
        Some(json!({ "cues": [{ "startMs": 0, "endMs": 1, "text": "a", "extra": 1 }] })),
        Some(json!({ "cues": [{ "startMs": 0, "endMs": 1 }] })),
        Some(json!({ "cues": null })),
        // The fields of a cue in their order, which the derived reader of serde takes.
        Some(json!({ "cues": [[0, 1, "a"]] })),
        Some(json!({ "cues": [{ "startMs": 0, "endMs": 1, "text": "a" }, [1, 2, "b"]] })),
    ];
    for value in refused {
        let error = refusal_of(value.clone());
        assert_eq!(error.code, SubtitlesErrorCode::InvalidRequest, "{value:?}");
        assert!(error.detail.is_some(), "{value:?}");
    }
}

#[test]
fn a_request_that_fails_a_rule_is_refused_before_the_dialog() {
    let error = refusal_of(Some(json_of(&request_of(
        vec![cue(0, 10, "a"), cue(5, 20, "b")],
        Some("a.srt"),
    ))));
    assert_eq!(
        error,
        SubtitlesError {
            code: SubtitlesErrorCode::InvalidRequest,
            detail: Some("cue 2 starts before the end of cue 1".to_owned()),
        }
    );
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({
            "code": "invalidRequest",
            "detail": "cue 2 starts before the end of cue 1",
        })
    );
}

#[test]
fn a_chosen_name_gets_the_extension_unless_it_ends_with_srt_in_any_case() {
    let cases = [
        ("/work/a.srt", "/work/a.srt"),
        ("/work/a.SRT", "/work/a.SRT"),
        ("/work/a.Srt", "/work/a.Srt"),
        ("/work/a.txt", "/work/a.txt.srt"),
        ("/work/a", "/work/a.srt"),
        ("/work/a.srt.txt", "/work/a.srt.txt.srt"),
        ("/work/srt", "/work/srt.srt"),
    ];
    for (chosen, written) in cases {
        assert_eq!(
            with_subrip_extension(PathBuf::from(chosen)),
            PathBuf::from(written),
            "{chosen}"
        );
    }
}

#[test]
fn the_written_path_and_the_answer_carry_the_added_extension() {
    let directory = TestDirectory::new();
    let saved = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Ok(Some(directory.path.join("notes.txt"))),
        fsutil::write_bytes_atomically,
    )
    .unwrap();
    let written = directory.path.join("notes.txt.srt");
    assert_eq!(saved.path, written.to_string_lossy());
    assert!(written.is_file());
    assert!(!directory.path.join("notes.txt").exists());
    assert_eq!(
        serde_json::to_value(&saved).unwrap(),
        json!({ "path": written.to_string_lossy() })
    );
}

#[test]
fn a_read_only_destination_is_permission_denied_and_keeps_its_contents() {
    let directory = TestDirectory::new();
    let chosen = directory.path.join("old.srt");
    fs::write(&chosen, b"old").unwrap();
    let mut permissions = fs::metadata(&chosen).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&chosen, permissions).unwrap();

    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "new")], None))),
        |_| Ok(Some(chosen.clone())),
        fsutil::write_bytes_atomically,
    )
    .unwrap_err();
    assert_eq!(error.code, SubtitlesErrorCode::PermissionDenied);
    // On Unix, `fsutil` refuses the read-only file with an error that it makes itself, after it
    // wrote the temporary file and before the rename. That error holds no code of the operating
    // system, so it gives no diagnostic (ADR 011, ADR 015). On Windows the refusal is the code 5
    // of the rename.
    if cfg!(unix) {
        assert_eq!(error.detail, None);
    }
    assert_eq!(fs::read(&chosen).unwrap(), b"old");
    // `fsutil` removed its temporary file.
    let names: Vec<_> = fs::read_dir(&directory.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("old.srt")]);

    // Windows refuses to delete a read-only file, so the cleanup of the directory needs this.
    let mut permissions = fs::metadata(&chosen).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&chosen, permissions).unwrap();
}

#[test]
fn another_failure_of_the_write_is_write_failed_with_the_text_of_the_system() {
    let directory = TestDirectory::new();
    // The folder of the chosen path does not exist, so the temporary file cannot be created.
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Ok(Some(directory.path.join("missing").join("a.srt"))),
        fsutil::write_bytes_atomically,
    )
    .unwrap_err();
    assert_eq!(error.code, SubtitlesErrorCode::WriteFailed);
    assert!(error.detail.is_some_and(|detail| !detail.is_empty()));
}

/// On Unix, `rename(2)` onto a folder fails with a code of the system that is not a refused
/// access. Windows reports a folder through the layers of ADR 015, so the test runs on Unix only.
#[cfg(unix)]
#[test]
fn a_rename_onto_a_folder_is_write_failed_and_keeps_the_folder() {
    let directory = TestDirectory::new();
    // The chosen path is a folder that is not empty, so the rename onto it fails and the folder
    // stays as it was.
    let folder = directory.path.join("folder.srt");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inside"), b"kept").unwrap();
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Ok(Some(folder.clone())),
        fsutil::write_bytes_atomically,
    )
    .unwrap_err();
    assert_eq!(error.code, SubtitlesErrorCode::WriteFailed);
    assert!(error.detail.is_some_and(|detail| !detail.is_empty()));
    assert_eq!(fs::read(folder.join("inside")).unwrap(), b"kept");
    // No temporary file is left beside the destination.
    let names: Vec<_> = fs::read_dir(&directory.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("folder.srt")]);
}

/// A failure that `fsutil` makes itself reaches the page with its text (ADR 011): here the path
/// has no file name, so `fsutil` cannot name the temporary file.
#[test]
fn a_failure_that_fsutil_makes_is_write_failed_with_its_text() {
    let directory = TestDirectory::new();
    let chosen = directory.path.join("..");
    assert_eq!(chosen.file_name(), None);
    let expected = fsutil::write_bytes_atomically(&chosen, b"").unwrap_err();
    assert_eq!(expected.raw_os_error(), None);
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Ok(Some(chosen.clone())),
        fsutil::write_bytes_atomically,
    )
    .unwrap_err();
    assert_eq!(
        error,
        SubtitlesError {
            code: SubtitlesErrorCode::WriteFailed,
            detail: Some(expected.to_string()),
        }
    );
}

#[test]
fn the_error_of_a_write_keeps_its_text_but_for_a_refusal_with_no_code_of_the_system() {
    // `permissionDenied` keeps the text of the system only.
    let refused = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(
        write_error(refused),
        refusal(SubtitlesErrorCode::PermissionDenied)
    );
    let refused = io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the destination is read-only",
    );
    assert_eq!(
        write_error(refused),
        refusal(SubtitlesErrorCode::PermissionDenied)
    );
    let system = io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
    let text = system.to_string();
    assert_eq!(system.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        write_error(system),
        SubtitlesError {
            code: SubtitlesErrorCode::PermissionDenied,
            detail: Some(text),
        }
    );
    // `writeFailed` keeps each text, also one with no code of the system.
    assert_eq!(
        write_error(io::Error::other("made in the process")),
        SubtitlesError {
            code: SubtitlesErrorCode::WriteFailed,
            detail: Some("made in the process".to_owned()),
        }
    );
    let system = io::Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
    let text = system.to_string();
    assert_eq!(
        write_error(system),
        SubtitlesError {
            code: SubtitlesErrorCode::WriteFailed,
            detail: Some(text),
        }
    );
}

#[test]
fn a_write_that_fails_is_reported_with_the_rule_of_the_write_error() {
    let error = save_subtitles_with(
        Some(json_of(&request_of(vec![cue(0, 1, "a")], None))),
        |_| Ok(Some(PathBuf::from("/work/a.srt"))),
        |_, _| {
            Err(io::Error::from_raw_os_error(if cfg!(windows) {
                112
            } else {
                28
            }))
        },
    )
    .unwrap_err();
    assert_eq!(error.code, SubtitlesErrorCode::WriteFailed);
    assert!(error.detail.is_some());
}

#[test]
fn only_macos_and_windows_take_a_request() {
    assert_eq!(check_target(true), Ok(()));
    assert_eq!(
        check_target(false),
        Err(refusal(SubtitlesErrorCode::UnsupportedTarget))
    );
    assert_eq!(
        speech::SUPPORTED,
        cfg!(any(target_os = "macos", target_os = "windows"))
    );
    assert_eq!(
        serde_json::to_value(refusal(SubtitlesErrorCode::UnsupportedTarget)).unwrap(),
        json!({ "code": "unsupportedTarget" })
    );
}
