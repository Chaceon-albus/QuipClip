use super::json::{json_file, JsonFacts};
use super::subrip::{subrip_file, written_time};
use super::*;
use crate::speech::recognition::engine::Engine;
use crate::speech::status::Language;
use std::time::{Duration, Instant};

fn cue(start_ms: u64, end_ms: u64, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.to_owned(),
    }
}

/// The cues of a SubRip file with this text.
fn srt(text: &str) -> Result<Vec<Cue>, ReadFault> {
    read(SubtitleFormat::Srt, text.as_bytes())
}

/// The cues of a JSON file with this text.
fn json(text: &str) -> Result<Vec<Cue>, ReadFault> {
    read(SubtitleFormat::Json, text.as_bytes())
}

/// The cues of a JSON file of version 1 whose list `cues` has this text.
fn json_cues(cues: &str) -> Result<Vec<Cue>, ReadFault> {
    json(&format!(
        r#"{{"format":"quipclip-subtitles","version":1,"cues":{cues}}}"#
    ))
}

/// The text of the one cue of a SubRip file whose cue has the lines `lines`, or `None` when the file
/// has no cue with a text.
fn srt_text(lines: &str) -> Option<String> {
    match srt(&format!("1\n00:00:01,000 --> 00:00:02,000\n{lines}\n")) {
        Ok(cues) => {
            assert_eq!(cues.len(), 1, "{lines}");
            Some(cues[0].text.clone())
        }
        Err(fault) => {
            assert_eq!(fault, ReadFault::NoSubtitles, "{lines}");
            None
        }
    }
}

/// The start and the end that the time line `line` gives, or `None` when it is no time line.
fn srt_times(line: &str) -> Option<(u64, u64)> {
    srt(&format!("{line}\na\n"))
        .ok()
        .map(|cues| (cues[0].start_ms, cues[0].end_ms))
}

const FACTS: JsonFacts<'_> = JsonFacts {
    video: "recording.flv",
    engine: Some(Engine::FunAsrNano),
    language: Some(Language::Zh),
};

// The write of SubRip.

#[test]
fn a_subrip_file_has_crlf_numbers_times_and_an_empty_line_after_each_cue() {
    let bytes = subrip_file(&[
        cue(0, 1_500, "Hello"),
        cue(1_500, 61_001, "two\nlines"),
        cue(3_723_004, 3_723_005, "你好"),
    ]);
    let text = String::from_utf8(bytes).unwrap();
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
fn no_cue_gives_an_empty_subrip_file() {
    assert!(subrip_file(&[]).is_empty());
}

#[test]
fn the_hours_of_a_written_time_have_two_digits_or_more() {
    // One digit of hours gets a leading zero.
    assert_eq!(written_time(3_600_000), "01:00:00,000");
    assert_eq!(
        written_time(9 * 3_600_000 + 59 * 60_000 + 59_999),
        "09:59:59,999"
    );
    // Two digits.
    assert_eq!(
        written_time(12 * 3_600_000 + 34 * 60_000 + 56_789),
        "12:34:56,789"
    );
    assert_eq!(written_time(99 * 3_600_000), "99:00:00,000");
    // More than two digits keep all of them.
    assert_eq!(written_time(100 * 3_600_000), "100:00:00,000");
    assert_eq!(written_time(123 * 3_600_000 + 7), "123:00:00,007");
    // The latest time of a cue: 2^53 - 1 ms.
    assert_eq!(written_time(MAX_TIME_MS), "2501999792:59:00,991");
}

// The write of JSON.

#[test]
fn a_json_file_has_the_form_of_the_module_comment() {
    let bytes = json_file(&[cue(1_200, 3_400, "你好\n\"a\"")], &FACTS).unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        r#"{
  "format": "quipclip-subtitles",
  "version": 1,
  "video": "recording.flv",
  "engine": "funAsrNano",
  "language": "zh",
  "cues": [
    {
      "startMs": 1200,
      "endMs": 3400,
      "text": "你好\n\"a\""
    }
  ]
}
"#
    );
}

#[test]
fn a_json_file_leaves_out_an_engine_and_a_language_that_the_result_does_not_have() {
    let facts = JsonFacts {
        engine: None,
        language: None,
        ..FACTS
    };
    let text = String::from_utf8(json_file(&[], &facts).unwrap()).unwrap();
    assert!(text.contains("\"video\""));
    assert!(!text.contains("engine"));
    assert!(!text.contains("language"));
}

// The format of a file.

#[test]
fn the_extension_json_in_any_case_selects_json_and_each_other_name_selects_subrip() {
    for (path, format) in [
        ("/work/a.json", SubtitleFormat::Json),
        ("/work/a.JSON", SubtitleFormat::Json),
        ("/work/a.srt.Json", SubtitleFormat::Json),
        ("/work/a.srt", SubtitleFormat::Srt),
        ("/work/a.json.srt", SubtitleFormat::Srt),
        ("/work/a.txt", SubtitleFormat::Srt),
        ("/work/json", SubtitleFormat::Srt),
        ("/work/a.xjson", SubtitleFormat::Srt),
        ("/work/a", SubtitleFormat::Srt),
        ("/", SubtitleFormat::Srt),
    ] {
        assert_eq!(SubtitleFormat::of_file(Path::new(path)), format, "{path}");
    }
}

// The text of the bytes.

#[test]
fn utf8_and_utf16_with_a_byte_order_mark_are_read() {
    let text = "1\r\n00:00:01,000 --> 00:00:02,000\r\n你好 😀\r\n";
    let expected = Ok(vec![cue(1_000, 2_000, "你好 😀")]);
    let utf16 = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| {
        let mut file = mark.to_vec();
        file.extend(text.encode_utf16().flat_map(bytes));
        file
    };
    for bytes in [
        text.as_bytes().to_vec(),
        [&[0xEF, 0xBB, 0xBF], text.as_bytes()].concat(),
        utf16([0xFF, 0xFE], u16::to_le_bytes),
        utf16([0xFE, 0xFF], u16::to_be_bytes),
    ] {
        assert_eq!(read(SubtitleFormat::Srt, &bytes), expected, "{bytes:?}");
    }
    // The mark is not a part of the text, so JSON after it is valid.
    let mut json = vec![0xEF, 0xBB, 0xBF];
    json.extend(json_file(&[cue(1, 2, "a")], &FACTS).unwrap());
    assert_eq!(read(SubtitleFormat::Json, &json), Ok(vec![cue(1, 2, "a")]));
}

#[test]
fn another_encoding_is_not_text() {
    let text = "1\n00:00:01,000 --> 00:00:02,000\na\n";
    let units = |bytes: fn(u16) -> [u8; 2]| text.encode_utf16().flat_map(bytes).collect();
    let utf32 = |mark: &[u8]| -> Vec<u8> {
        let characters = text.chars().flat_map(|ch| u32::from(ch).to_le_bytes());
        mark.iter().copied().chain(characters).collect()
    };
    let refused: [(&str, Vec<u8>); 9] = [
        // GB 18030 for the two characters of "你好".
        ("GB 18030", [text.as_bytes(), b"\xC4\xE3\xBA\xC3"].concat()),
        ("a byte that UTF-8 never has", b"a\xFF".to_vec()),
        ("a UTF-8 character that is cut", b"\xE4\xBD".to_vec()),
        ("UTF-16 with half a unit", b"\xFF\xFEa\0b".to_vec()),
        (
            "UTF-16 with half a surrogate pair",
            b"\xFF\xFE\x3D\xD8a\0".to_vec(),
        ),
        ("UTF-16 LE with no mark", units(u16::to_le_bytes)),
        ("UTF-16 BE with no mark", units(u16::to_be_bytes)),
        ("UTF-32 with no mark", utf32(&[])),
        ("UTF-32 with a mark", utf32(&[0xFF, 0xFE, 0, 0])),
    ];
    for (name, bytes) in refused {
        for format in [SubtitleFormat::Srt, SubtitleFormat::Json] {
            assert_eq!(
                read(format, &bytes),
                Err(ReadFault::NotText),
                "{name}, {format:?}"
            );
        }
    }
}

// The read of SubRip.

#[test]
fn a_line_ends_at_crlf_lf_or_cr() {
    let lines = [
        "1",
        "00:00:01,000 --> 00:00:02,000",
        "a",
        "b",
        "",
        "2",
        "00:00:03,000 --> 00:00:04,000",
        "c",
    ];
    let expected = Ok(vec![cue(1_000, 2_000, "a\nb"), cue(3_000, 4_000, "c")]);
    for end in ["\r\n", "\n", "\r"] {
        assert_eq!(srt(&lines.join(end)), expected, "{end:?}");
        assert_eq!(srt(&(lines.join(end) + end)), expected, "{end:?}");
    }
    // One file can have each of them.
    assert_eq!(
        srt("1\r00:00:01,000 --> 00:00:02,000\r\na\nb\r\r\n2\n00:00:03,000 --> 00:00:04,000\rc"),
        expected
    );
}

#[test]
fn a_time_line_has_two_times_with_an_arrow() {
    let expected = Some((3_723_004, 3_724_005));
    for line in [
        "01:02:03,004 --> 01:02:04,005",
        // One digit of hours, or many.
        "1:02:03,004 --> 1:02:04,005",
        "0001:02:03,004 --> 001:02:04,005",
        // A full stop in the place of the comma.
        "01:02:03.004 --> 01:02:04.005",
        "01:02:03,004 --> 01:02:04.005",
        // The spaces around the arrow are optional.
        "01:02:03,004-->01:02:04,005",
        "01:02:03,004  \t-->01:02:04,005",
        // What follows the second time after a space is ignored.
        "01:02:03,004 --> 01:02:04,005 ",
        "01:02:03,004 --> 01:02:04,005 X1:10 X2:20 Y1:30 Y2:40",
        "01:02:03,004 --> 01:02:04,005\tposition:50%",
    ] {
        assert_eq!(srt_times(line), expected, "{line}");
    }
    assert_eq!(
        srt_times("123:59:59,999 --> 124:00:00,000"),
        Some((446_399_999, 446_400_000))
    );
    for line in [
        "02:03,004 --> 02:04,005",
        ":02:03,004 --> 01:02:04,005",
        "01:2:03,004 --> 01:02:04,005",
        "01:02:3,004 --> 01:02:04,005",
        "01:02:03,04 --> 01:02:04,005",
        "01:02:03,0045 --> 01:02:04,005",
        "01:02:03:004 --> 01:02:04,005",
        "01:02:03 --> 01:02:04",
        "01:02:03,004 -> 01:02:04,005",
        "01:02:03,004 01:02:04,005",
        "01:02:03,004 -->",
        "01:02:03,004 --> 01:02:04,0056",
        "01:02:03,004 --> 01:02:04,005a",
        "a 01:02:03,004 --> 01:02:04,005",
        "-1:02:03,004 --> 01:02:04,005",
        "01:02:03,00é --> 01:02:04,005",
        "０1:02:03,004 --> 01:02:04,005",
    ] {
        assert_eq!(srt_times(line), None, "{line}");
    }
}

#[test]
fn the_text_of_a_cue_goes_to_the_next_time_line() {
    // An empty line in a text does not end it, and a file needs no empty line between two cues.
    assert_eq!(
        srt(concat!(
            "1\n00:00:01,000 --> 00:00:02,000\nfirst\n\nstill first\n",
            "2\n00:00:03,000 --> 00:00:04,000\nsecond\n",
            "00:00:05,000 --> 00:00:06,000\nthird, with no number\n",
        )),
        Ok(vec![
            cue(1_000, 2_000, "first\nstill first"),
            cue(3_000, 4_000, "second"),
            cue(5_000, 6_000, "third, with no number"),
        ])
    );
}

#[test]
fn a_line_of_digits_is_a_number_only_directly_before_a_time_line() {
    assert_eq!(
        srt(concat!(
            "1\n00:00:01,000 --> 00:00:02,000\n1984\n\n",
            // The numbers of a file can have any order, and white space around them.
            " 7 \n00:00:03,000 --> 00:00:04,000\n10\n9\n8\n",
            "00:00:05,000 --> 00:00:06,000\n42\n\n",
            // An empty line between the number and the time line makes the number text.
            "5\n\n00:00:07,000 --> 00:00:08,000\nfive\n6",
        )),
        Ok(vec![
            cue(1_000, 2_000, "1984"),
            cue(3_000, 4_000, "10\n9"),
            cue(5_000, 6_000, "42\n5"),
            // The last line of the file is directly before no time line.
            cue(7_000, 8_000, "five\n6"),
        ])
    );
    // A line that has more than digits is text.
    assert_eq!(
        srt("00:00:01,000 --> 00:00:02,000\na\n3a\n00:00:03,000 --> 00:00:04,000\nb\n"),
        Ok(vec![cue(1_000, 2_000, "a\n3a"), cue(3_000, 4_000, "b")])
    );
}

#[test]
fn the_lines_before_the_first_time_line_belong_to_no_cue() {
    assert_eq!(
        srt("A title\n\n1\n00:00:01,000 --> 00:00:02,000\na\n"),
        Ok(vec![cue(1_000, 2_000, "a")])
    );
}

#[test]
fn the_tags_of_a_format_go_in_any_letter_case() {
    for (line, text) in [
        ("<b>bold</b> <i>it</i> <u>un</u> <s>st</s>", "bold it un st"),
        ("<B>bold</B> <I>it</I>", "bold it"),
        (
            r##"<font color="#ff0000" size='3'>red</font> <FONT face=a>b</Font>"##,
            "red b",
        ),
        ("a<b >b</b >c<i/>", "abc<i/>"),
        ("<b><i>two</i></b>", "two"),
        (r"{\an8}top {\i1}it{\i0}", "top it"),
        (r"{\pos(1,2)\an8}a", "a"),
        // Each other mark is text.
        ("a < b > c", "a < b > c"),
        ("<bold>a</bold>", "<bold>a</bold>"),
        ("a<br>b", "a<br>b"),
        ("<>a</>", "<>a</>"),
        ("< b>a", "< b>a"),
        ("{an8}a", "{an8}a"),
        ("{}", "{}"),
        // A part that does not end in its line.
        ("a <b", "a <b"),
        ("a <font color=red", "a <font color=red"),
        (r"a {\an8", r"a {\an8"),
        ("a <b <i>c", "a <b c"),
        (r"a {\an8 {\i1}c", r"a {\an8 c"),
        ("<<b>你</b>>", "<你>"),
    ] {
        assert_eq!(srt_text(line).as_deref(), Some(text), "{line}");
    }
    // A cue of only tags has no text.
    assert_eq!(srt_text(r"{\an8}<i></i>"), None);
    // A tag does not go over the end of a line.
    assert_eq!(
        srt_text("a <font\ncolor=red>").as_deref(),
        Some("a <font\ncolor=red>")
    );
}

// The read of JSON.

#[test]
fn a_json_file_gives_its_cues_and_its_other_fields_are_ignored() {
    assert_eq!(
        json(
            r#"{
                "cues": [{ "startMs": 5, "endMs": 9, "text": "a", "speaker": "b" }],
                "video": 7,
                "engine": "an engine of another tool",
                "language": null,
                "other": [{}],
                "version": 1,
                "format": "quipclip-subtitles"
            }"#
        ),
        Ok(vec![cue(5, 9, "a")])
    );
}

#[test]
fn a_later_version_is_refused_before_its_shape_is_read() {
    for (version, cues) in [("2", "[]"), ("18446744073709551615", r#""another shape""#)] {
        assert_eq!(
            json(&format!(
                r#"{{"format":"quipclip-subtitles","version":{version},"cues":{cues}}}"#
            )),
            Err(ReadFault::NewerVersion(version.parse().unwrap()))
        );
    }
}

#[test]
fn json_of_another_shape_is_invalid_and_the_fault_says_why() {
    for text in [
        "",
        "null",
        "[]",
        "not json",
        "{}",
        r#"{"version":1,"cues":[]}"#,
        r#"{"format":"quipclip-subtitles","cues":[]}"#,
        r#"{"format":"quipclip-subtitles","version":1}"#,
        r#"{"format":"quipclip-subtitles","version":"1","cues":[]}"#,
        r#"{"format":"quipclip-subtitles","version":1.5,"cues":[]}"#,
        r#"{"format":"quipclip-subtitles","version":-1,"cues":[]}"#,
        r#"{"format":"quipclip-subtitles","version":0,"cues":[]}"#,
        r#"{"format":"quipclip-project","version":1,"cues":[]}"#,
        // The fields in their order, which the derived reader of serde takes.
        r#"["quipclip-subtitles",1]"#,
        // More text after the object.
        r#"{"format":"quipclip-subtitles","version":1,"cues":[]} 1"#,
    ] {
        match json(text) {
            Err(ReadFault::Invalid(fault)) => assert!(!fault.is_empty(), "{text}"),
            other => panic!("{text}: {other:?}"),
        }
    }
    for cues in [
        "null",
        "{}",
        "[1]",
        r#"[[0,1,"a"]]"#,
        r#"[{"startMs":0,"endMs":1}]"#,
        r#"[{"startMs":0,"text":"a"}]"#,
        r#"[{"startMs":-1,"endMs":1,"text":"a"}]"#,
        r#"[{"startMs":0.5,"endMs":1,"text":"a"}]"#,
        r#"[{"startMs":"0","endMs":1,"text":"a"}]"#,
        r#"[{"startMs":0,"endMs":1,"text":null}]"#,
    ] {
        assert!(
            matches!(json_cues(cues), Err(ReadFault::Invalid(_))),
            "{cues}"
        );
    }
}

// The rules that the two formats share.

#[test]
fn a_text_loses_its_control_characters_and_its_empty_lines() {
    for (text, clean) in [
        ("a\tb", "a b"),
        ("a\u{0}b\u{7}c\u{7F}d\u{85}e", "abcde"),
        ("  a  \n\t b \t", "a\nb"),
        ("a\n\n \n\t\nb\n", "a\nb"),
        // The white space of each script goes at the ends of a line, and stays inside.
        ("\u{3000}你\u{3000}好\u{3000}", "你\u{3000}好"),
        // A control character does not keep the white space beside it.
        (" \u{1} a", "a"),
        ("\r\na\r\n", "a"),
        ("\u{200B}a", "\u{200B}a"),
    ] {
        assert_eq!(clean_text(text), clean, "{text:?}");
        // The rule is the same for the two formats.
        let written = serde_json::to_string(text).unwrap();
        assert_eq!(
            json_cues(&format!(r#"[{{"startMs":0,"endMs":1,"text":{written}}}]"#)),
            Ok(vec![cue(0, 1, clean)]),
            "{text:?}"
        );
    }
    assert_eq!(srt_text(" a\u{0}\tb ").as_deref(), Some("a b"));
}

#[test]
fn a_cue_with_no_text_is_left_out_and_does_not_move_another_cue() {
    assert_eq!(
        srt(concat!(
            "1\n00:00:01,000 --> 00:00:09,000\na\n\n",
            "2\n00:00:02,000 --> 00:00:03,000\n \t\n\n",
            "3\n00:00:04,000 --> 00:00:05,000\n\n",
        )),
        Ok(vec![cue(1_000, 9_000, "a")])
    );
}

#[test]
fn a_file_with_no_cue_with_a_text_has_no_subtitles() {
    for text in [
        "",
        "\n\n",
        "a text with no time line",
        "00:00:01,000 --> 00:00:02,000\n",
    ] {
        assert_eq!(srt(text), Err(ReadFault::NoSubtitles), "{text:?}");
    }
    assert_eq!(json_cues("[]"), Err(ReadFault::NoSubtitles));
    assert_eq!(
        json_cues(r#"[{"startMs":0,"endMs":1,"text":"\n "}]"#),
        Err(ReadFault::NoSubtitles)
    );
}

#[test]
fn the_cues_go_in_the_order_of_their_starts_and_keep_the_order_of_the_file_for_one_start() {
    assert_eq!(
        tidy(vec![
            cue(50, 60, "late"),
            cue(10, 13, "first of the file"),
            cue(10, 12, "second of the file"),
            cue(0, 5, "early"),
        ]),
        Ok(vec![
            cue(0, 5, "early"),
            // Rule 6 gives the first one 1 ms, and the second one starts at its end.
            cue(10, 11, "first of the file"),
            cue(11, 12, "second of the file"),
            cue(50, 60, "late"),
        ])
    );
}

#[test]
fn cues_with_the_same_times_become_one_cue_at_the_place_of_the_first() {
    assert_eq!(
        tidy(vec![
            cue(0, 10, "你好"),
            cue(10, 20, "世界"),
            cue(0, 10, "Hello"),
            cue(10, 20, "world\nagain"),
            cue(0, 10, " "),
            cue(0, 10, "Bonjour"),
        ]),
        Ok(vec![
            cue(0, 10, "你好\nHello\nBonjour"),
            cue(10, 20, "世界\nworld\nagain"),
        ])
    );
    // Another cue with the same start can be between them. The place of the joined cue is before it.
    assert_eq!(
        tidy(vec![
            cue(0, 10, "a"),
            cue(0, 20, "between"),
            cue(0, 10, "b"),
        ]),
        Ok(vec![cue(0, 1, "a\nb"), cue(1, 20, "between")])
    );
    // The times of the file decide, not the times after rule 6.
    assert_eq!(
        tidy(vec![cue(0, 30, "a"), cue(20, 40, "b"), cue(0, 20, "c")]),
        Ok(vec![cue(0, 1, "a"), cue(1, 20, "c"), cue(20, 40, "b")])
    );
}

#[test]
fn rule_6_applies_to_the_times_of_a_file() {
    assert_eq!(
        srt(concat!(
            // It ends after the start of the next cue.
            "1\n00:00:01,000 --> 00:00:03,000\na\n\n",
            "2\n00:00:02,000 --> 00:00:04,000\nb\n\n",
            // It ends before its start.
            "3\n00:00:05,000 --> 00:00:04,000\nc\n\n",
            // It starts in the 1 ms of the cue before it, so it moves.
            "4\n00:00:05,000 --> 00:00:06,000\nd\n",
        )),
        Ok(vec![
            cue(1_000, 2_000, "a"),
            cue(2_000, 4_000, "b"),
            cue(5_000, 5_001, "c"),
            cue(5_001, 6_000, "d"),
        ])
    );
}

#[test]
fn a_cue_of_only_punctuation_stays() {
    assert_eq!(srt_text("...").as_deref(), Some("..."));
    assert_eq!(srt_text("？！").as_deref(), Some("？！"));
}

#[test]
fn a_list_past_a_limit_is_invalid_and_the_fault_names_the_limit() {
    // The limits hold for the list after the joins, so 100,001 cues can be valid.
    let cues = |count: u64| -> Vec<Cue> {
        (0..count)
            .map(|index| cue(index * 2, index * 2 + 1, "a"))
            .collect()
    };
    let mut joined = cues(100_000);
    joined.push(cue(0, 1, "b"));
    assert_eq!(tidy(joined).map(|cues| cues.len()), Ok(100_000));
    assert_eq!(
        tidy(cues(100_001)),
        Err(ReadFault::Invalid(
            "there are 100001 cues, more than 100000".to_owned()
        ))
    );

    let of_length = |length: usize| tidy(vec![cue(61_000, 62_000, &"字".repeat(length))]);
    assert!(of_length(1_000).is_ok());
    assert_eq!(
        of_length(1_001),
        Err(ReadFault::Invalid(
            "the text of cue 1 (00:01:01,000) has 1001 characters, more than 1000".to_owned()
        ))
    );
    // A join can pass the limit too: 500 characters, a line feed, and 500 more.
    let half = "a".repeat(500);
    assert!(matches!(
        tidy(vec![cue(0, 1, &half), cue(0, 1, &half)]),
        Err(ReadFault::Invalid(_))
    ));

    assert_eq!(
        tidy(vec![cue(MAX_TIME_MS - 1, MAX_TIME_MS, "a")]),
        Ok(vec![cue(MAX_TIME_MS - 1, MAX_TIME_MS, "a")])
    );
    let late = Err(ReadFault::Invalid(format!(
        "a time of cue 1 is later than {MAX_TIME_MS} ms"
    )));
    assert_eq!(tidy(vec![cue(0, MAX_TIME_MS + 1, "a")]), late);
    assert_eq!(tidy(vec![cue(u64::MAX, u64::MAX, "a")]), late);
    // Hours that no integer holds are too late, and they do not wrap.
    let hours = "9".repeat(400);
    assert_eq!(
        srt(&format!("{hours}:00:00,000 --> {hours}:00:01,000\na\n")),
        late
    );
}

// An export and an import.

/// Cues that a result can have: a break in a text, marks that look like a tag, a number alone,
/// punctuation alone, cues that touch, and the latest time.
fn exported_cues() -> Vec<Cue> {
    vec![
        cue(0, 1, "a"),
        cue(1, 1_500, "你好，\nworld 😀"),
        cue(1_500, 61_001, "42"),
        cue(61_001, 61_002, "7\n8"),
        cue(3_600_000, 3_723_004, "a < b > c {d} \\ \"e\" & <br>"),
        cue(400_000_000, 400_000_001, "…"),
        cue(MAX_TIME_MS - 1, MAX_TIME_MS, "--> 1"),
    ]
}

#[test]
fn a_file_of_each_format_reads_back_as_the_same_cues() {
    let cues = exported_cues();
    assert_eq!(check_cues(&cues), Ok(()));
    assert_eq!(
        read(SubtitleFormat::Srt, &subrip_file(&cues)),
        Ok(cues.clone())
    );
    assert_eq!(
        read(SubtitleFormat::Json, &json_file(&cues, &FACTS).unwrap()),
        Ok(cues)
    );
}

#[test]
fn json_also_keeps_the_two_texts_that_subrip_does_not() {
    let cues = vec![
        cue(0, 10, "a\n00:00:01,000 --> 00:00:02,000\nb"),
        cue(10, 20, r"<i>c</i> {\an8}d"),
    ];
    assert_eq!(
        read(SubtitleFormat::Json, &json_file(&cues, &FACTS).unwrap()),
        Ok(cues.clone())
    );
    assert_eq!(
        read(SubtitleFormat::Srt, &subrip_file(&cues)),
        Ok(vec![
            cue(0, 10, "a"),
            cue(10, 20, "c d"),
            cue(1_000, 2_000, "b"),
        ])
    );
}

// The clean text.

/// The samples of `src/features/speech/subtitles/subtitleTextCases.json`, which the vitest of
/// `cleanSubtitleText` in `src/features/speech/subtitles/text.test.ts` runs too, so the two rules
/// cannot drift.
#[test]
fn a_text_is_clean_as_the_shared_cases_of_the_frontend_say() {
    let table: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../src/features/speech/subtitles/subtitleTextCases.json"
    ))
    .expect("the shared cases are JSON");
    let cases = table["cases"].as_array().expect("the cases are a list");
    assert!(cases.len() >= 30, "the shared cases were read");
    for case in cases {
        let label = case["name"].as_str().expect("each case has a name");
        let clean = case["clean"].as_str().expect("each case has a clean text");
        let Some(text) = case.get("text") else {
            // A surrogate without its pair. A Rust string cannot hold it, so only the frontend can
            // get this text.
            let units: Vec<u16> = serde_json::from_value(case["utf16"].clone())
                .expect("a case without text has UTF-16 units");
            assert!(String::from_utf16(&units).is_err(), "{label}");
            continue;
        };
        let text = text.as_str().expect("a case text is a string");
        assert_eq!(clean_text(text), clean, "{label}");
    }
}

// The time of a read.

#[test]
fn a_file_of_one_mebibyte_takes_a_time_in_proportion_to_its_length() {
    const SIZE: usize = 1 << 20;
    let time_line = "00:00:01,000 --> 00:00:02,000\n";
    let files = [
        // Marks with no end, on one line.
        time_line.to_owned() + &"<b ".repeat(SIZE / 3),
        time_line.to_owned() + &r"{\".repeat(SIZE / 2),
        time_line.to_owned() + &"<".repeat(SIZE),
        // One line of digits, which is not a time.
        "9".repeat(SIZE),
        // Empty lines, and lines of digits.
        time_line.to_owned() + &"\n".repeat(SIZE),
        time_line.to_owned() + &"\r".repeat(SIZE),
        time_line.to_owned() + &"1\n".repeat(SIZE / 2),
        // The same time line many times, each with a text.
        format!("{time_line}a\n").repeat(SIZE / 32),
    ];
    let started = Instant::now();
    for file in &files {
        // Most of these files pass the limit of a text or have no text. Only the time counts here.
        let _ = srt(file);
    }
    let elapsed = started.elapsed();
    // A generous limit: a quadratic step would pass it by far.
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
}
