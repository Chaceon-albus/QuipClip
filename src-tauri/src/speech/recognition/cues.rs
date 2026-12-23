//! The cues of a recognition (ADR 085, "The cues").
//!
//! A worker writes a `segment` line for each piece of text that it recognized, with the start and
//! the end of the segment in seconds from the first sample of its stdin. The Apple worker also
//! gives `spans`: one span for each run of the text that has a time range, in the order of the
//! text. [`make_cues`] makes the cues from the segments of both workers with the same six rules:
//!
//! 1. **Text.** It removes the spaces at the two ends, makes each run of spaces one space, and
//!    removes each space next to a full-width punctuation mark or between two CJK characters.
//! 2. **Sentences.** It ends a sentence after `。`, `！`, `？` and `…`, and after `.`, `!` and `?`
//!    when a space or the end of the text follows.
//! 3. **Width.** A CJK character or a full-width mark has the width 2, and each other character
//!    the width 1. A sentence wider than [`MAX_WIDTH`] ends after the last `，`, `、`, `；`, `：`,
//!    `,`, `;` or `:` that keeps it at [`MAX_WIDTH`] or less. With no such mark, it ends at the last
//!    space that keeps it at [`MAX_WIDTH`] or less, and then at the width [`MAX_WIDTH`].
//! 4. **Times with spans.** A cue starts at the start of its first span and ends at the end of its
//!    last span. A break of rule 2 or rule 3 inside a span moves to the end of that span.
//! 5. **Times without spans.** The cues of one segment share the time of the segment, in
//!    proportion to their widths.
//! 6. **Order.** A cue that ends after the start of the next cue ends at that start. A cue with no
//!    text, or with only punctuation, is removed. A cue ends at least 1 ms after its start.
//!    [`order_times`] holds the part of this rule for the times. A subtitle file that the user
//!    imports uses that part too (ADR 094, "The files").
//!
//! The implementation adds these details to the rules:
//!
//! - Rule 1: a space is each character that [`char::is_whitespace`] accepts, such as a tab, a line
//!   feed or the ideographic space U+3000. A run of spaces becomes one U+0020. Rule 1 also removes
//!   each control character (the general category Cc) that is not a space, such as U+0001 or
//!   U+007F. A full-width punctuation mark is a character of [`FULL_WIDTH_MARKS`] that is also
//!   punctuation ([`is_punctuation`], the general category P), so a space next to a full-width
//!   symbol such as `￥` stays. Rule 1 changes only spaces and control characters, so each other
//!   character of the text stays as it is, for example the `.` of `e.g.` and the `'` of `don't`.
//! - Rules 1 and 3: [`CJK_CHARACTERS`] and [`FULL_WIDTH_MARKS`] list their two classes as ranges of
//!   code points. A character in neither class has the width 1.
//! - Rule 2: after `。`, `！`, `？` or `…`, the sentence also takes each next `。`, `！`, `？`, `…`
//!   and closing mark ([`CLOSING_MARKS`]), and each next run of `.`, `!` and `?` that a space or
//!   the end of the text follows. So `？！`, `……` and `。」` stay in their sentence, and `好了。.NET`
//!   ends after `。`.
//! - Rule 3: an ASCII `,`, `;` or `:` between two ASCII digits is not a break point, so a number
//!   such as `1,000` or a time such as `12:30` is not cut at its mark. The break at the width
//!   [`MAX_WIDTH`] can still cut it. A break at a space drops that space.
//! - Rule 4: [`make_cues`] finds the text of each span in the text of its segment, in order, at
//!   the first place after the span before it. When the text of a span is not there, the segment
//!   uses rule 5. A span with no text holds no character. The search is greedy: when the same text
//!   comes twice and the worker timed only the second one, the time goes to the first one. Cues
//!   with no character of a span, one after the other, share the time from the end of the span
//!   before them, or the start of the segment, to the start of the span after them, or the end of
//!   the segment, in proportion to their widths, as rule 5 shares a segment. So a segment where no
//!   span holds a character gets the times of rule 5.
//! - Rules 4 and 5 compute each time in seconds and round it once, to the nearest millisecond.
//! - Rule 6: a cue with only punctuation is a cue of characters of the general category P and
//!   spaces only. A cue that holds a symbol, such as `♪` or `+`, stays. The cues are put in the
//!   order of their starts, and cues with the same start keep the order of the worker. When a cue
//!   must end 1 ms after its start and that end is after the start of the next cue, the next cue
//!   starts at that end. So the first of two cues with the same start lasts 1 ms, the second
//!   starts 1 ms later, and the cues never overlap, as the SubRip file of `save_subtitles` requires.
//!   Rule 6 keeps each cue that it moves, also a cue that it moves past [`MAX_TIME_MS`].
//!
//! A time of a cue is a whole millisecond, because the SubRip file writes whole milliseconds and
//! rule 6 counts 1 ms: a cue that lasts at least 1 ms here lasts at least 1 ms in the file. A time
//! is the nearest millisecond of the `f64` value of seconds that the line gave. A decimal value
//! that lies halfway between two milliseconds can have an `f64` value just under the half, so
//! `0.5005` gives 500 ms. A time that is not more than 0, or that is NaN, becomes 0. A time
//! later than [`MAX_TIME_MS`] becomes [`MAX_TIME_MS`]. Rule 6 can still move a time past the cap,
//! and the run of a recognition then fails (`job::run`), because the page requires a safe
//! integer.
//!
//! The scans of the text of a segment take time in proportion to its length. Rule 2 reads each
//! character of a sentence once. After `。` it reads all of a run of `.`, `!` and `?`, however
//! long, and when it does not take that run, as in `好了。..x`, the next sentence starts with the
//! run and reads it once more. So for each sentence at most one refused run is read again, and
//! rule 2 reads no character more than twice. Rule 3 reads at most [`MAX_WIDTH`] + 1 characters for each cue, because each
//! character has a width of 1 or more, and rule 4 reads once each character of a span that it
//! moves a break past. The sort of rule 6, a stable sort of all the cues of a recognition by their
//! starts, costs O(c log c) for c cues.

use super::punctuation::is_punctuation;
use crate::speech::json::objects;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The widest cue of rule 3, in the widths of that rule.
pub const MAX_WIDTH: usize = 42;

/// The cap on the times of the cues, in milliseconds: 2^53 - 1 ms, the largest safe integer of
/// JavaScript (`Number.MAX_SAFE_INTEGER`), which the page requires of a time, and more than
/// 285,000 years. A later time of a worker becomes this time. Rule 6 can move a cue past the cap:
/// a cue with n cues before it starts at most n ms after the cap and ends at most n + 1 ms after
/// it, which a `u64` holds. The run of a recognition fails with `workerFailed` when a cue ends
/// after the cap (`job::run`).
pub const MAX_TIME_MS: u64 = (1 << 53) - 1;

/// An inclusive range of code points.
type CodePoints = (char, char);

/// The CJK characters of rules 1 and 3: the ideographs, the kana, Bopomofo, and the letters and
/// numbers of the block CJK Symbols and Punctuation. Hangul is not here, because Korean puts spaces
/// between its words. The full-width forms of Latin letters and digits (U+FF10 to U+FF5A) are not
/// here either: they are neither CJK characters nor marks, so they have the width 1.
pub const CJK_CHARACTERS: &[CodePoints] = &[
    // CJK Radicals Supplement and Kangxi Radicals.
    ('\u{2E80}', '\u{2FDF}'),
    // 々 〆 〇.
    ('\u{3005}', '\u{3007}'),
    // The Hangzhou numerals 〡 to 〩.
    ('\u{3021}', '\u{3029}'),
    // The kana repeat marks 〱 to 〵.
    ('\u{3031}', '\u{3035}'),
    // The Hangzhou numerals 〸 〹 〺, 〻 and 〼.
    ('\u{3038}', '\u{303C}'),
    // Hiragana, with its sound marks and iteration marks.
    ('\u{3041}', '\u{309F}'),
    // The Katakana letters ァ to ヺ.
    ('\u{30A1}', '\u{30FA}'),
    // ー ヽ ヾ ヿ, and the block Bopomofo (U+3100 to U+312F) right after them, in one range.
    ('\u{30FC}', '\u{312F}'),
    // Bopomofo Extended.
    ('\u{31A0}', '\u{31BF}'),
    // Katakana Phonetic Extensions.
    ('\u{31F0}', '\u{31FF}'),
    // CJK Unified Ideographs Extension A.
    ('\u{3400}', '\u{4DBF}'),
    // CJK Unified Ideographs.
    ('\u{4E00}', '\u{9FFF}'),
    // CJK Compatibility Ideographs.
    ('\u{F900}', '\u{FAFF}'),
    // The three assigned runs of Kana Extended-B (Unicode 17): Katakana letters for Taiwanese.
    ('\u{1AFF0}', '\u{1AFF3}'),
    ('\u{1AFF5}', '\u{1AFFB}'),
    ('\u{1AFFD}', '\u{1AFFE}'),
    // Kana Supplement, Kana Extended-A and Small Kana Extension.
    ('\u{1B000}', '\u{1B16F}'),
    // The planes of the ideographs: extensions B to J and the compatibility supplement.
    ('\u{20000}', '\u{3FFFF}'),
];

/// The full-width marks of rules 1 and 3: the punctuation and the symbols of the block CJK
/// Symbols and Punctuation, the two marks of Katakana, and the full-width punctuation and signs of
/// the block Halfwidth and Fullwidth Forms. The ideographic space U+3000 is a space, so it is not
/// here. `…`, `—`, `“` and `”` are not here, because English text uses them too, and rule 1 would
/// then remove the spaces around them.
pub const FULL_WIDTH_MARKS: &[CodePoints] = &[
    // 、 。 〃 〄.
    ('\u{3001}', '\u{3004}'),
    // 〈 〉 《 》 「 」 『 』 【 】 〒 〓 〔 〕 〖 〗 〘 〙 〚 〛 〜 〝 〞 〟 〠.
    ('\u{3008}', '\u{3020}'),
    // 〰.
    ('\u{3030}', '\u{3030}'),
    // 〶 〷.
    ('\u{3036}', '\u{3037}'),
    // 〽 〾 〿.
    ('\u{303D}', '\u{303F}'),
    // ゠.
    ('\u{30A0}', '\u{30A0}'),
    // ・.
    ('\u{30FB}', '\u{30FB}'),
    // ！ ＂ ＃ ＄ ％ ＆ ＇ （ ） ＊ ＋ ， － ． ／.
    ('\u{FF01}', '\u{FF0F}'),
    // ： ； ＜ ＝ ＞ ？ ＠.
    ('\u{FF1A}', '\u{FF20}'),
    // ［ ＼ ］ ＾ ＿ ｀.
    ('\u{FF3B}', '\u{FF40}'),
    // ｛ ｜ ｝ ～ ｟ ｠.
    ('\u{FF5B}', '\u{FF60}'),
    // ￠ ￡ ￢ ￣ ￤ ￥ ￦.
    ('\u{FFE0}', '\u{FFE6}'),
];

/// The marks after which rule 2 always ends a sentence.
const FULL_WIDTH_SENTENCE_ENDS: [char; 4] = ['。', '！', '？', '…'];

/// The marks after which rule 2 ends a sentence when a space or the end of the text follows.
const ASCII_SENTENCE_ENDS: [char; 3] = ['.', '!', '?'];

/// The marks after which rule 3 can end a sentence that is too wide.
const FULL_WIDTH_BREAKS: [char; 4] = ['，', '、', '；', '：'];

/// The marks after which rule 3 can end a sentence that is too wide, unless the mark stands
/// between two ASCII digits.
const ASCII_BREAKS: [char; 3] = [',', ';', ':'];

/// The closing marks that stay with a sentence that ends after a full-width mark of rule 2.
pub const CLOSING_MARKS: [char; 17] = [
    '”', '’', '」', '』', '）', '】', '》', '〉', '〕', '〗', '〙', '〛', '］', '｝', ')', ']', '}',
];

/// One span of a `segment` line of the Apple worker: a run of the text with a time range.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    /// The start, in seconds from the first sample of the stdin of the worker.
    pub start: f64,
    /// The end, in seconds from the first sample of the stdin of the worker.
    pub end: f64,
    /// The text of the run.
    pub text: String,
}

/// The fields of a `segment` line of a worker, after `kind` (ADR 085, "The protocol of a
/// recognition").
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    /// The start, in seconds from the first sample of the stdin of the worker.
    pub start: f64,
    /// The end, in seconds from the first sample of the stdin of the worker.
    pub end: f64,
    /// The whole text of the segment.
    pub text: String,
    /// The spans of the text, in the order of the text, or `None` when the line has no `spans`.
    /// Each span must be a JSON object ([`objects`]).
    #[serde(default, deserialize_with = "objects")]
    pub spans: Option<Vec<Span>>,
}

/// One cue: a text and its time.
///
/// [`make_cues`] gives the cues of a recognition. `speech::subtitle_file` reads and writes the cues
/// of a subtitle file, and the commands `save_subtitles` and `open_subtitle_file` take and give
/// them as the JSON of this struct.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cue {
    /// The start, in whole milliseconds. In a recognition, it counts from the first sample of the
    /// audio.
    pub start_ms: u64,
    /// The end, in whole milliseconds, at least 1 ms after the start.
    pub end_ms: u64,
    /// The text, with no space at either end. In a subtitle file, it can have more than one line.
    pub text: String,
}

/// Make the cues of `segments`, the segments of one recognition in the order that the worker
/// wrote them, with the six rules of this module. The cues are in the order of their starts, and
/// each one ends at or before the start of the next one.
#[must_use]
pub fn make_cues(segments: &[Segment]) -> Vec<Cue> {
    let mut cues = Vec::new();
    for segment in segments {
        segment_cues(segment, &mut cues);
    }
    order(cues)
}

/// One character of the text of a segment, with the index of the span that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Glyph {
    ch: char,
    span: Option<usize>,
}

fn in_ranges(ch: char, ranges: &[CodePoints]) -> bool {
    ranges
        .iter()
        .any(|(first, last)| (*first..=*last).contains(&ch))
}

/// True for a character of [`CJK_CHARACTERS`].
#[must_use]
pub fn is_cjk(ch: char) -> bool {
    in_ranges(ch, CJK_CHARACTERS)
}

/// True for a character of [`FULL_WIDTH_MARKS`].
#[must_use]
pub fn is_full_width_mark(ch: char) -> bool {
    in_ranges(ch, FULL_WIDTH_MARKS)
}

/// True for a full-width punctuation mark of rule 1: a character of [`FULL_WIDTH_MARKS`] that is
/// also of the general category P.
#[must_use]
pub fn is_full_width_punctuation(ch: char) -> bool {
    is_full_width_mark(ch) && is_punctuation(ch)
}

/// The width of rule 3: 2 for a CJK character or a full-width mark, 1 for each other character.
#[must_use]
pub fn width(ch: char) -> usize {
    if is_cjk(ch) || is_full_width_mark(ch) {
        2
    } else {
        1
    }
}

fn width_of(glyphs: &[Glyph]) -> usize {
    glyphs.iter().map(|glyph| width(glyph.ch)).sum()
}

/// A time of a worker in whole milliseconds: the nearest millisecond of `seconds`, from 0 to
/// [`MAX_TIME_MS`].
fn milliseconds(seconds: f64) -> u64 {
    let milliseconds = (seconds * 1000.0).round();
    if milliseconds >= MAX_TIME_MS as f64 {
        MAX_TIME_MS
    } else {
        // `as` gives 0 for NaN and for a value less than 0, and converts a whole number from 0 to
        // `MAX_TIME_MS` exactly.
        milliseconds as u64
    }
}

/// The span of each character of `segment.text`, or `None` when the segment uses rule 5: the line
/// has no field `spans` (`segment.spans` is `None`), or the text of a span is not in the text after
/// the span before it. An empty list of spans is not the same: it gives `Some`, with `None` for
/// each character. A span with no text holds no character. When no span holds a character, no cue
/// has a span, and all the cues share the time of the segment as rule 5 shares it, so the cues of
/// an empty list are the cues of a line with no field `spans`.
fn span_of_each_character(segment: &Segment) -> Option<Vec<Option<usize>>> {
    let spans = segment.spans.as_ref()?;
    // The byte range of each span in the text.
    let mut ranges: Vec<(usize, Range<usize>)> = Vec::with_capacity(spans.len());
    let mut cursor = 0;
    for (index, span) in spans.iter().enumerate() {
        let found = segment.text[cursor..].find(&span.text)? + cursor;
        let end = found + span.text.len();
        ranges.push((index, found..end));
        cursor = end;
    }
    let mut next = ranges.iter().peekable();
    let mut result = Vec::with_capacity(segment.text.len());
    for (offset, _) in segment.text.char_indices() {
        while next.peek().is_some_and(|(_, range)| range.end <= offset) {
            next.next();
        }
        result.push(
            next.peek()
                .filter(|(_, range)| range.contains(&offset))
                .map(|(index, _)| *index),
        );
    }
    Some(result)
}

/// Rule 1: one U+0020 for each run of spaces, no space at either end, no control character that is
/// not a space, and no space next to a full-width punctuation mark or between two CJK characters.
fn normalize(glyphs: impl IntoIterator<Item = Glyph>) -> Vec<Glyph> {
    let mut collapsed: Vec<Glyph> = Vec::new();
    for glyph in glyphs {
        if glyph.ch.is_whitespace() {
            if collapsed.last().is_some_and(|last| last.ch != ' ') {
                collapsed.push(Glyph { ch: ' ', ..glyph });
            }
        } else if !glyph.ch.is_control() {
            collapsed.push(glyph);
        }
    }
    if collapsed.last().is_some_and(|last| last.ch == ' ') {
        collapsed.pop();
    }
    // After the collapse each space has a character that is not a space on each side.
    let mut result = Vec::with_capacity(collapsed.len());
    for (index, glyph) in collapsed.iter().enumerate() {
        if glyph.ch == ' ' {
            let before = collapsed[index - 1].ch;
            let after = collapsed[index + 1].ch;
            if is_full_width_punctuation(before)
                || is_full_width_punctuation(after)
                || (is_cjk(before) && is_cjk(after))
            {
                continue;
            }
        }
        result.push(*glyph);
    }
    result
}

/// The end, exclusive, of the run of `.`, `!` and `?` that starts at `index`: `index` when the
/// glyph there is not one of them.
fn ascii_run_end(glyphs: &[Glyph], index: usize) -> usize {
    let mut end = index;
    while glyphs
        .get(end)
        .is_some_and(|glyph| ASCII_SENTENCE_ENDS.contains(&glyph.ch))
    {
        end += 1;
    }
    end
}

/// True when a space or the end of the text comes at `index`.
fn space_or_end(glyphs: &[Glyph], index: usize) -> bool {
    glyphs.get(index).is_none_or(|glyph| glyph.ch == ' ')
}

/// Rule 2: the end, exclusive, of the sentence that starts at `start`. It reads each glyph of the
/// sentence once, and after the sentence it reads at most one run of `.`, `!` and `?` that it
/// does not take: the next sentence starts with that run and reads it again.
fn sentence_end(glyphs: &[Glyph], start: usize) -> usize {
    let mut index = start;
    while let Some(glyph) = glyphs.get(index) {
        if FULL_WIDTH_SENTENCE_ENDS.contains(&glyph.ch) {
            // The run of marks after it stays in the sentence: full-width marks of rule 2,
            // closing marks, and a run of ASCII marks that a space or the end of the text follows.
            let mut end = index + 1;
            loop {
                let Some(next) = glyphs.get(end) else {
                    return end;
                };
                if FULL_WIDTH_SENTENCE_ENDS.contains(&next.ch) || CLOSING_MARKS.contains(&next.ch) {
                    end += 1;
                    continue;
                }
                let run_end = ascii_run_end(glyphs, end);
                if run_end > end && space_or_end(glyphs, run_end) {
                    end = run_end;
                } else {
                    return end;
                }
            }
        }
        let run_end = ascii_run_end(glyphs, index);
        if run_end > index {
            // The last mark of a run of ASCII marks ends the sentence when a space or the end of
            // the text follows it, and no other mark of the run can.
            if space_or_end(glyphs, run_end) {
                return run_end;
            }
            index = run_end;
        } else {
            index += 1;
        }
    }
    glyphs.len()
}

/// Rule 3: true when a sentence can end after the mark at `index`. An ASCII mark between two ASCII
/// digits is part of a number.
fn breaks_after(glyphs: &[Glyph], index: usize) -> bool {
    let ch = glyphs[index].ch;
    if FULL_WIDTH_BREAKS.contains(&ch) {
        return true;
    }
    let digit = |at: Option<usize>| {
        at.and_then(|at| glyphs.get(at))
            .is_some_and(|g| g.ch.is_ascii_digit())
    };
    ASCII_BREAKS.contains(&ch) && !(digit(index.checked_sub(1)) && digit(Some(index + 1)))
}

/// Rule 3: the end, exclusive, of the cue that starts at `start` in the sentence that ends at
/// `end`. It is `end` when the glyphs from `start` to `end` are [`MAX_WIDTH`] wide or less. It reads
/// the glyphs only up to the first one past the width. The glyph at `start` is not a space, so the
/// end is after `start`.
fn cue_end(glyphs: &[Glyph], start: usize, end: usize) -> usize {
    let mut width = 0;
    let mut mark = None;
    let mut space = None;
    let mut hard = start;
    for (offset, glyph) in glyphs[start..end].iter().enumerate() {
        let index = start + offset;
        // Here `width` is the width from `start` to `index`, which is `MAX_WIDTH` or less.
        if glyph.ch == ' ' {
            space = Some(index);
        }
        width += self::width(glyph.ch);
        if width > MAX_WIDTH {
            return mark.or(space).unwrap_or(hard);
        }
        hard = index + 1;
        if breaks_after(glyphs, index) {
            mark = Some(index + 1);
        }
    }
    end
}

/// Rule 4: a break at `at` that is inside a span moves to the end of that span. `at` is more
/// than 0.
fn past_span(glyphs: &[Glyph], at: usize) -> usize {
    let Some(span) = glyphs[at - 1].span else {
        return at;
    };
    let mut end = at;
    while glyphs.get(end).is_some_and(|g| g.span == Some(span)) {
        end += 1;
    }
    end
}

/// Rules 2 and 3, with the moves of rule 4 when `spanned`: the ranges of the cues of `glyphs`,
/// with no space at either end.
fn split(glyphs: &[Glyph], spanned: bool) -> Vec<Range<usize>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    // The end of the sentence that holds `start`. `sentence_end` reads a sentence once, whatever
    // the count of its cues, and `cue_end` reads at most `MAX_WIDTH` + 1 glyphs for each cue.
    let mut sentence = 0;
    while start < glyphs.len() {
        if glyphs[start].ch == ' ' {
            start += 1;
            continue;
        }
        if start >= sentence {
            sentence = sentence_end(glyphs, start);
        }
        let mut end = cue_end(glyphs, start, sentence);
        if spanned {
            end = past_span(glyphs, end);
        }
        let mut last = end;
        while last > start && glyphs[last - 1].ch == ' ' {
            last -= 1;
        }
        pieces.push(start..last);
        start = end;
    }
    pieces
}

/// Rule 5: the times of the cues of `widths` that share the time from `start` to `end`, in
/// seconds, in proportion to their widths. Each time is computed in seconds and rounded once. An
/// `end` before `start`, or NaN, is taken as `start`.
fn share(start: f64, end: f64, widths: &[usize]) -> Vec<(u64, u64)> {
    let end = if end >= start { end } else { start };
    let total: usize = widths.iter().sum();
    let at = |part: usize| {
        milliseconds(if part == 0 {
            start
        } else if part >= total {
            end
        } else {
            start + (end - start) * (part as f64 / total as f64)
        })
    };
    let mut before = 0;
    widths
        .iter()
        .map(|piece_width| {
            let cue_start = at(before);
            before += piece_width;
            (cue_start, at(before))
        })
        .collect()
}

/// Rules 1 to 5 for one segment: append its cues to `cues`.
fn segment_cues(segment: &Segment, cues: &mut Vec<Cue>) {
    let spans = span_of_each_character(segment);
    let glyphs = normalize(segment.text.chars().enumerate().map(|(index, ch)| Glyph {
        ch,
        span: spans.as_ref().and_then(|spans| spans[index]),
    }));
    let pieces = split(&glyphs, spans.is_some());
    let widths: Vec<usize> = pieces
        .iter()
        .map(|range| width_of(&glyphs[range.clone()]))
        .collect();
    let times = match (&segment.spans, spans.is_some()) {
        (Some(segment_spans), true) => {
            spanned_times(segment, segment_spans, &glyphs, &pieces, &widths)
        }
        _ => share(segment.start, segment.end, &widths),
    };
    for (range, (start_ms, end_ms)) in pieces.iter().zip(times) {
        cues.push(Cue {
            start_ms,
            end_ms,
            text: glyphs[range.clone()].iter().map(|glyph| glyph.ch).collect(),
        });
    }
}

/// Rule 4: the times of the cues `pieces` of a segment with spans.
fn spanned_times(
    segment: &Segment,
    spans: &[Span],
    glyphs: &[Glyph],
    pieces: &[Range<usize>],
    widths: &[usize],
) -> Vec<(u64, u64)> {
    // The last span before each position of `glyphs`, and the first span at or after it.
    let mut span_before = Vec::with_capacity(glyphs.len() + 1);
    let mut last = None;
    span_before.push(None);
    for glyph in glyphs {
        last = glyph.span.or(last);
        span_before.push(last);
    }
    let mut span_after = vec![None; glyphs.len() + 1];
    for (index, glyph) in glyphs.iter().enumerate().rev() {
        span_after[index] = glyph.span.or(span_after[index + 1]);
    }
    // The first and the last span of each cue, when it has a span.
    let timed: Vec<Option<(usize, usize)>> = pieces
        .iter()
        .map(|range| {
            let inside = &glyphs[range.clone()];
            Some((
                inside.iter().find_map(|glyph| glyph.span)?,
                inside.iter().rev().find_map(|glyph| glyph.span)?,
            ))
        })
        .collect();
    let mut times = Vec::with_capacity(pieces.len());
    let mut index = 0;
    while index < pieces.len() {
        if let Some((first, last)) = timed[index] {
            times.push((
                milliseconds(spans[first].start),
                milliseconds(spans[last].end),
            ));
            index += 1;
            continue;
        }
        // The cues from `index` to `run_end` have no span: they share the gap between their
        // neighbours.
        let run_end = (index..pieces.len())
            .find(|&next| timed[next].is_some())
            .unwrap_or(pieces.len());
        let gap_start =
            span_before[pieces[index].start].map_or(segment.start, |span| spans[span].end);
        let gap_end =
            span_after[pieces[run_end - 1].end].map_or(segment.end, |span| spans[span].start);
        times.extend(share(gap_start, gap_end, &widths[index..run_end]));
        index = run_end;
    }
    times
}

/// True for the text of a cue that rule 6 removes: no character, or only punctuation and spaces.
fn only_punctuation(text: &str) -> bool {
    text.chars()
        .all(|ch| is_punctuation(ch) || ch.is_whitespace())
}

/// Rule 6 for all the cues of a recognition.
fn order(mut cues: Vec<Cue>) -> Vec<Cue> {
    cues.retain(|cue| !only_punctuation(&cue.text));
    order_times(&mut cues);
    cues
}

/// The part of rule 6 for the times: put the cues in the order of their starts, end each cue at the
/// start of the next one or before it, and give each cue at least 1 ms. It removes no cue.
///
/// A cue can end up to 1 ms for each cue before it, and 1 ms more, after the latest time of `cues`.
/// The caller refuses a time after [`MAX_TIME_MS`].
pub fn order_times(cues: &mut [Cue]) {
    // A stable sort: cues with the same start keep the order in which they came.
    cues.sort_by_key(|cue| cue.start_ms);
    for index in 0..cues.len() {
        if index > 0 {
            let previous_end = cues[index - 1].end_ms;
            cues[index].start_ms = cues[index].start_ms.max(previous_end);
        }
        if let Some(next_start) = cues.get(index + 1).map(|next| next.start_ms) {
            cues[index].end_ms = cues[index].end_ms.min(next_start);
        }
        // A cue of a recognition with `index` cues before it starts at most `index` ms after the
        // cap, so it ends at most `index` + 1 ms after the cap. A file can hold a later time, up to
        // `u64::MAX`.
        let minimum = cues[index].start_ms.saturating_add(1);
        cues[index].end_ms = cues[index].end_ms.max(minimum);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: f64, end: f64, text: &str) -> Segment {
        Segment {
            start,
            end,
            text: text.to_owned(),
            spans: None,
        }
    }

    fn spanned(text: &str, spans: &[(f64, f64, &str)]) -> Segment {
        let start = spans.first().map_or(0.0, |span| span.0);
        let end = spans.last().map_or(0.0, |span| span.1);
        Segment {
            start,
            end,
            text: text.to_owned(),
            spans: Some(
                spans
                    .iter()
                    .map(|(start, end, text)| Span {
                        start: *start,
                        end: *end,
                        text: (*text).to_owned(),
                    })
                    .collect(),
            ),
        }
    }

    fn cue(start_ms: u64, end_ms: u64, text: &str) -> Cue {
        Cue {
            start_ms,
            end_ms,
            text: text.to_owned(),
        }
    }

    /// The texts of the cues of one segment of 0 to 10 s.
    fn texts(text: &str) -> Vec<String> {
        make_cues(&[segment(0.0, 10.0, text)])
            .into_iter()
            .map(|cue| cue.text)
            .collect()
    }

    /// The text of rule 1 alone.
    fn normalized(text: &str) -> String {
        normalize(text.chars().map(|ch| Glyph { ch, span: None }))
            .iter()
            .map(|glyph| glyph.ch)
            .collect()
    }

    fn previous(ch: char) -> Option<char> {
        char::from_u32(u32::from(ch) - 1)
    }

    fn following(ch: char) -> Option<char> {
        char::from_u32(u32::from(ch) + 1)
    }

    #[test]
    fn each_range_of_cjk_characters_has_the_width_2_at_both_ends() {
        for (first, last) in CJK_CHARACTERS {
            for ch in [*first, *last] {
                assert!(is_cjk(ch), "U+{:04X}", u32::from(ch));
                assert!(!is_full_width_mark(ch), "U+{:04X}", u32::from(ch));
                assert_eq!(width(ch), 2, "U+{:04X}", u32::from(ch));
            }
            // The code points just outside a range are in no other range of the class.
            for outside in [previous(*first), following(*last)].into_iter().flatten() {
                assert!(!is_cjk(outside), "U+{:04X}", u32::from(outside));
            }
        }
    }

    #[test]
    fn each_range_of_full_width_marks_has_the_width_2_at_both_ends() {
        for (first, last) in FULL_WIDTH_MARKS {
            for ch in [*first, *last] {
                assert!(is_full_width_mark(ch), "U+{:04X}", u32::from(ch));
                assert!(!is_cjk(ch), "U+{:04X}", u32::from(ch));
                assert_eq!(width(ch), 2, "U+{:04X}", u32::from(ch));
            }
            for outside in [previous(*first), following(*last)].into_iter().flatten() {
                assert!(!is_full_width_mark(outside), "U+{:04X}", u32::from(outside));
            }
        }
    }

    #[test]
    fn the_classes_hold_the_characters_of_the_three_languages() {
        for ch in [
            '中',
            '你',
            '㐀',
            '豈',
            '𠀀',
            '𰀀',
            '⺀',
            '⼀',
            '々',
            '〆',
            '〇',
            '〡',
            '〱',
            '〻',
            'あ',
            'ぁ',
            'ゟ',
            'ア',
            'ヺ',
            'ー',
            'ヽ',
            'ㇰ',
            // Bopomofo, Bopomofo Extended and the kana of the supplementary plane, at both ends.
            '\u{3105}',
            '\u{312F}',
            '\u{31A0}',
            '\u{31BF}',
            '\u{1B000}',
            '\u{1B11F}',
            '\u{1B16F}',
            // The ends of the three assigned runs of Kana Extended-B.
            '\u{1AFF0}',
            '\u{1AFF3}',
            '\u{1AFF5}',
            '\u{1AFFB}',
            '\u{1AFFD}',
            '\u{1AFFE}',
        ] {
            assert!(is_cjk(ch), "{ch}");
            assert_eq!(width(ch), 2, "{ch}");
        }
        // A space between a Katakana letter and a letter of Kana Extended-B goes, as between two
        // CJK characters.
        assert_eq!(normalized("カ \u{1AFF0}"), "カ\u{1AFF0}");
        for ch in [
            '、', '。', '「', '」', '『', '』', '【', '】', '《', '》', '〜', '〰', '〽', '゠',
            '・', '！', '，', '．', '？', '：', '；', '（', '）', '［', '］', '～', '｛', '｝',
            '￥',
        ] {
            assert!(is_full_width_mark(ch), "{ch}");
        }
        // Neither class: Latin, digits, the space, marks that English uses too, full-width Latin,
        // the half-width forms, Hangul, and the CJK combining tone marks.
        for ch in [
            'a',
            'Z',
            '0',
            ' ',
            '\u{3000}',
            '…',
            '—',
            '“',
            '”',
            '·',
            'Ａ',
            '１',
            'ｱ',
            '｡',
            '한',
            '\u{302A}',
            'é',
            '😀',
            // Kanbun, CJK Strokes, and the code points just outside the kana of the supplementary
            // plane: the unassigned code points of Kana Extended-B, and the one before it.
            '\u{319F}',
            '\u{31C0}',
            '\u{1AFEF}',
            '\u{1AFF4}',
            '\u{1AFFC}',
            '\u{1AFFF}',
            '\u{1B170}',
        ] {
            assert!(!is_cjk(ch) && !is_full_width_mark(ch), "{ch}");
            assert_eq!(width(ch), 1, "{ch}");
        }
    }

    #[test]
    fn rule_1_removes_the_spaces_at_the_ends_and_joins_a_run() {
        assert_eq!(normalized("  hello   world  "), "hello world");
        assert_eq!(normalized("a\t\n b\u{3000}c"), "a b c");
        assert_eq!(normalized(" \t "), "");
        assert_eq!(normalized(""), "");
    }

    #[test]
    fn rule_1_removes_each_control_character_that_is_not_a_space() {
        assert_eq!(normalized("a\u{1}b\u{7F}c"), "abc");
        assert_eq!(normalized("a \u{1} b"), "a b");
        assert_eq!(normalized("\u{1}\u{7F}"), "");
        assert_eq!(texts("\u{1}\u{7F}"), Vec::<String>::new());
        // A control character that is a space becomes a space.
        assert_eq!(normalized("a\u{85}b\rc"), "a b c");
    }

    #[test]
    fn rule_1_removes_a_space_between_two_cjk_characters() {
        assert_eq!(normalized("你 好  世界"), "你好世界");
        assert_eq!(normalized("你\u{3000}好"), "你好");
        // Japanese with kana.
        assert_eq!(normalized("これは テスト です"), "これはテストです");
        // A space between a CJK character and a Latin word stays.
        assert_eq!(normalized("我用 Python 写代码"), "我用 Python 写代码");
        assert_eq!(normalized("第 3 个"), "第 3 个");
    }

    #[test]
    fn rule_1_removes_a_space_next_to_a_full_width_punctuation_mark() {
        // Text from the transcriber of the Apple worker has had a space in front of a Chinese
        // comma. The worker copies the text of the transcriber unchanged.
        assert_eq!(normalized("你好 ，世界"), "你好，世界");
        assert_eq!(normalized("Hello ，world"), "Hello，world");
        assert_eq!(normalized("「 Hi 」"), "「Hi」");
        assert_eq!(normalized("OK 。 Next"), "OK。Next");
        assert_eq!(normalized("100 ％"), "100％");
        // A full-width symbol is not punctuation, so the spaces next to it stay.
        for text in ["cost ￥ 50", "a ＋ b", "〒 100", "x ～ y"] {
            assert!(text.chars().any(is_full_width_mark), "{text}");
            assert_eq!(normalized(text), text);
        }
        assert!(is_full_width_punctuation('，'));
        assert!(!is_full_width_punctuation('￥'));
        assert!(!is_full_width_punctuation(','));
    }

    #[test]
    fn rule_1_changes_no_text_inside_a_latin_word() {
        for text in [
            "don't stop",
            "e.g. this",
            "3.14 and 1,000",
            "naïve café",
            "U.S.A.",
            "“quoted” … — dash",
        ] {
            assert_eq!(normalized(text), text);
        }
    }

    #[test]
    fn rule_2_ends_a_sentence_after_each_full_width_mark() {
        assert_eq!(
            texts("你好。世界！真的？好"),
            ["你好。", "世界！", "真的？", "好"]
        );
        assert_eq!(texts("嗯…好的"), ["嗯…", "好的"]);
        assert_eq!(texts("wait… what"), ["wait…", "what"]);
        // A run of marks and a closing mark stay with their sentence.
        assert_eq!(texts("真的？！好"), ["真的？！", "好"]);
        assert_eq!(texts("好……走"), ["好……", "走"]);
        assert_eq!(
            texts("他说“好。”然后走了。」"),
            ["他说“好。”", "然后走了。」"]
        );
        // An ASCII mark joins the run only when a space or the end of the text follows it.
        assert_eq!(texts("好了。.NET 很好"), ["好了。", ".NET 很好"]);
        assert_eq!(texts("好了。. 很好"), ["好了。.", "很好"]);
        assert_eq!(texts("好了。?!"), ["好了。?!"]);
        assert_eq!(texts("好了。..x 好"), ["好了。", "..x 好"]);
    }

    #[test]
    fn rule_2_ends_a_sentence_after_an_ascii_mark_only_before_a_space_or_the_end() {
        assert_eq!(
            texts("It costs 3.14 in the U.S.A. Today it is free!"),
            ["It costs 3.14 in the U.S.A.", "Today it is free!"]
        );
        assert_eq!(texts("Really?! Yes. No"), ["Really?!", "Yes.", "No"]);
        assert_eq!(texts("v1.2.3 is out"), ["v1.2.3 is out"]);
        assert_eq!(texts("Hi.Hi"), ["Hi.Hi"]);
        // In a run of ASCII marks, only the last one can end the sentence.
        assert_eq!(texts("Wait.. what?! Ok"), ["Wait..", "what?!", "Ok"]);
        assert_eq!(texts("a...b c"), ["a...b c"]);
    }

    #[test]
    fn rule_3_keeps_a_sentence_of_width_42_and_breaks_one_of_43() {
        let latin = "a".repeat(42);
        assert_eq!(texts(&latin), std::slice::from_ref(&latin));
        let han = "中".repeat(21);
        assert_eq!(texts(&han), std::slice::from_ref(&han));
        // A sentence of width 42 stays whole, also with a mark and a space inside it.
        let marked = format!("{}, {}", "a".repeat(20), "b".repeat(20));
        assert_eq!(texts(&marked), std::slice::from_ref(&marked));
        let marked = format!("{}，{}", "中".repeat(10), "国".repeat(10));
        assert_eq!(texts(&marked), std::slice::from_ref(&marked));
        // Width 43 with no mark and no space: the break comes at the width 42.
        assert_eq!(texts(&format!("{latin}b")), [latin.clone(), "b".to_owned()]);
        assert_eq!(texts(&format!("{han}a")), [han.clone(), "a".to_owned()]);
        // A CJK character that would make the width 43 goes to the next cue.
        let odd = format!("a{han}");
        assert_eq!(
            texts(&odd),
            [format!("a{}", "中".repeat(20)), "中".to_owned()]
        );
    }

    #[test]
    fn rule_3_breaks_after_the_last_mark_that_keeps_the_width() {
        // 10 characters, a comma, 9 characters, a comma (width 42 with it), then 9 more.
        let text = format!(
            "{}，{}，{}",
            "一".repeat(10),
            "二".repeat(9),
            "三".repeat(9)
        );
        assert_eq!(
            texts(&text),
            [
                format!("{}，{}，", "一".repeat(10), "二".repeat(9)),
                "三".repeat(9)
            ]
        );
        // The second comma at width 44 does not keep the width, so the first one breaks.
        let text = format!(
            "{}，{}，{}",
            "一".repeat(10),
            "二".repeat(10),
            "三".repeat(9)
        );
        assert_eq!(
            texts(&text),
            [
                format!("{}，", "一".repeat(10)),
                format!("{}，{}", "二".repeat(10), "三".repeat(9))
            ]
        );
        // `、`, `；` and `：` break too.
        for mark in ['、', '；', '：'] {
            let text = format!("{}{mark}{}", "一".repeat(15), "二".repeat(15));
            assert_eq!(
                texts(&text),
                [format!("{}{mark}", "一".repeat(15)), "二".repeat(15)],
                "{mark}"
            );
        }
        // An ASCII comma before a space breaks, and a mark beats a later space.
        assert_eq!(
            texts("The first part of it, and then the second part of it"),
            ["The first part of it,", "and then the second part of it"]
        );
        // An ASCII comma with no space after it breaks too: width 45.
        assert_eq!(
            texts("我说,今天我们一起去公园走一走看看那边的风景吧"),
            ["我说,", "今天我们一起去公园走一走看看那边的风景吧"]
        );
        for mark in [';', ':'] {
            let text = format!("{}{mark}{}", "一".repeat(15), "二".repeat(15));
            assert_eq!(
                texts(&text),
                [format!("{}{mark}", "一".repeat(15)), "二".repeat(15)],
                "{mark}"
            );
        }
    }

    #[test]
    fn rule_3_breaks_no_number_at_an_ascii_mark() {
        assert_eq!(
            texts("It cost 1,000,000 dollars at 12:30 on the last day of it"),
            [
                "It cost 1,000,000 dollars at 12:30 on the",
                "last day of it"
            ]
        );
        // A mark with an ASCII digit on one side only breaks, and so does a mark between two
        // full-width digits.
        assert_eq!(
            texts("我们买了3,然后又去公园走一走看看那边的风景吧"),
            ["我们买了3,", "然后又去公园走一走看看那边的风景吧"]
        );
        assert_eq!(
            texts("我们买了,3个然后又去公园走一走看看那边的风景吧"),
            ["我们买了,", "3个然后又去公园走一走看看那边的风景吧"]
        );
        assert_eq!(
            texts("我们买了１,２个然后又去公园走一走看看那边的风景吧"),
            ["我们买了１,", "２个然后又去公园走一走看看那边的风景吧"]
        );
        // A number wider than the width breaks at the width 42.
        let number = format!("1{}", ",000".repeat(15));
        assert_eq!(
            texts(&number),
            [number[..42].to_owned(), number[42..].to_owned()]
        );
    }

    #[test]
    fn rule_3_breaks_at_the_last_space_that_keeps_the_width() {
        // The first 42 characters end in `fortytw`, and the space right after them breaks.
        let first = "this is a sentence that is exactly fortytw";
        assert_eq!(first.len(), 42);
        assert_eq!(texts(&format!("{first} more words")), [first, "more words"]);
        // A space at width 43 does not keep the width, so the space before it breaks.
        let first = "this is a sentence that is exactly fortytwo";
        assert_eq!(
            texts(&format!("{first} more")),
            ["this is a sentence that is exactly", "fortytwo more"]
        );
    }

    #[test]
    fn mixed_chinese_and_english_breaks_by_the_widths() {
        let cues = texts(
            "我们今天用 Python 和 Rust 写一个程序，然后把它部署到服务器上面去运行一下看看效果",
        );
        assert_eq!(
            cues,
            [
                "我们今天用 Python 和 Rust 写一个程序，",
                "然后把它部署到服务器上面去运行一下看看效果"
            ]
        );
        for cue in &cues {
            assert!(cue.chars().map(width).sum::<usize>() <= MAX_WIDTH, "{cue}");
        }
    }

    #[test]
    fn japanese_with_kana_breaks_after_its_marks() {
        assert_eq!(
            texts("今日は いい 天気 ですね。散歩に 行きましょう！"),
            ["今日はいい天気ですね。", "散歩に行きましょう！"]
        );
    }

    #[test]
    fn rule_4_times_a_cue_from_its_first_span_to_its_last_span() {
        let segment = spanned(
            "你好 ，世界。再见",
            &[
                (1.0, 1.2, "你"),
                (1.2, 1.4, "好"),
                (1.5, 1.7, "世"),
                (1.7, 1.9, "界"),
                (2.5, 2.7, "再"),
                (2.7, 3.0, "见"),
            ],
        );
        assert_eq!(
            make_cues(&[segment]),
            [cue(1000, 1900, "你好，世界。"), cue(2500, 3000, "再见")]
        );
    }

    #[test]
    fn rule_4_moves_a_break_inside_a_span_to_the_end_of_the_span() {
        // A sentence break of rule 2 inside the span `好。你`.
        let segment = spanned("好。你们", &[(1.0, 1.5, "好。你"), (1.5, 2.0, "们")]);
        assert_eq!(
            make_cues(&[segment]),
            [cue(1000, 1500, "好。你"), cue(1500, 2000, "们")]
        );
        // A break of rule 3 at the width 42, after 21 characters, inside the span of the 21st and
        // 22nd characters.
        let han: Vec<String> = (0..25)
            .map(|index| char::from_u32(0x4E00 + index).unwrap().to_string())
            .collect();
        let text: String = han.concat();
        let pairs: Vec<(f64, f64, String)> = han
            .chunks(2)
            .enumerate()
            .map(|(index, pair)| (index as f64, index as f64 + 1.0, pair.concat()))
            .collect();
        let spans: Vec<(f64, f64, &str)> = pairs
            .iter()
            .map(|(start, end, text)| (*start, *end, text.as_str()))
            .collect();
        let cues = make_cues(&[spanned(&text, &spans)]);
        assert_eq!(
            cues,
            [
                cue(0, 11_000, &han[..22].concat()),
                cue(11_000, 13_000, &han[22..].concat())
            ]
        );
        // Without spans the same text breaks at the width 42.
        assert_eq!(texts(&text), [han[..21].concat(), han[21..].concat()]);
        // A span that ends with a space: the break moves past the space, and the cue does not
        // keep it.
        let segment = spanned(
            "Hi. there you",
            &[(1.0, 1.5, "Hi. "), (1.5, 2.0, "there you")],
        );
        assert_eq!(
            make_cues(&[segment]),
            [cue(1000, 1500, "Hi."), cue(1500, 2000, "there you")]
        );
    }

    #[test]
    fn rule_4_times_a_cue_without_a_span_between_its_neighbours() {
        // The worker gave no time to `abc`, and `？` keeps the cue `abc？` apart.
        let segment = Segment {
            start: 0.5,
            end: 4.0,
            text: "你好。abc？再见".to_owned(),
            spans: Some(vec![
                Span {
                    start: 1.0,
                    end: 1.5,
                    text: "你好。".to_owned(),
                },
                Span {
                    start: 3.0,
                    end: 3.5,
                    text: "再见".to_owned(),
                },
            ]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [
                cue(1000, 1500, "你好。"),
                cue(1500, 3000, "abc？"),
                cue(3000, 3500, "再见")
            ]
        );
        // The first cue has no span and ends at the start of the span after it, also when rule 6
        // removes the cue `...` of that span.
        let segment = Segment {
            start: 0.0,
            end: 4.0,
            text: "Hello. ... World.".to_owned(),
            spans: Some(vec![
                Span {
                    start: 2.0,
                    end: 2.5,
                    text: "...".to_owned(),
                },
                Span {
                    start: 3.0,
                    end: 4.0,
                    text: "World.".to_owned(),
                },
            ]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [cue(0, 2000, "Hello."), cue(3000, 4000, "World.")]
        );
    }

    #[test]
    fn rule_4_shares_a_gap_between_the_cues_without_a_span_by_their_widths() {
        // `B.` and `C.` have no span: they share the 2 s from the end of `A.` to the start of
        // `D.`.
        let segment = Segment {
            start: 0.0,
            end: 4.0,
            text: "A. B. C. D.".to_owned(),
            spans: Some(vec![
                Span {
                    start: 0.0,
                    end: 1.0,
                    text: "A.".to_owned(),
                },
                Span {
                    start: 3.0,
                    end: 4.0,
                    text: "D.".to_owned(),
                },
            ]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [
                cue(0, 1000, "A."),
                cue(1000, 2000, "B."),
                cue(2000, 3000, "C."),
                cue(3000, 4000, "D.")
            ]
        );
        // Widths 2 and 6 share 0.8 s from the start of the segment.
        let segment = Segment {
            start: 1.0,
            end: 2.0,
            text: "A. 你好。 D.".to_owned(),
            spans: Some(vec![Span {
                start: 1.8,
                end: 2.0,
                text: "D.".to_owned(),
            }]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [
                cue(1000, 1200, "A."),
                cue(1200, 1800, "你好。"),
                cue(1800, 2000, "D.")
            ]
        );
        // Widths 2 and 2 share the 3 s from the end of `A.` to the end of the segment.
        let segment = Segment {
            start: 0.0,
            end: 4.0,
            text: "A. B. C.".to_owned(),
            spans: Some(vec![Span {
                start: 0.5,
                end: 1.0,
                text: "A.".to_owned(),
            }]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [
                cue(500, 1000, "A."),
                cue(1000, 2500, "B."),
                cue(2500, 4000, "C.")
            ]
        );
    }

    #[test]
    fn rule_4_gives_the_time_of_repeated_text_to_its_first_place() {
        // The worker timed the second `好`, but the search finds the first one: the limit of the
        // greedy search.
        let segment = Segment {
            start: 0.0,
            end: 2.0,
            text: "好。好。".to_owned(),
            spans: Some(vec![Span {
                start: 1.0,
                end: 1.5,
                text: "好".to_owned(),
            }]),
        };
        assert_eq!(
            make_cues(&[segment]),
            [cue(1000, 1500, "好。"), cue(1500, 2000, "好。")]
        );
    }

    #[test]
    fn spans_that_do_not_match_the_text_give_rule_5() {
        let segment = Segment {
            start: 0.0,
            end: 2.0,
            text: "你好。世界".to_owned(),
            spans: Some(vec![
                Span {
                    start: 0.0,
                    end: 0.1,
                    text: "世界".to_owned(),
                },
                Span {
                    start: 0.1,
                    end: 0.2,
                    text: "你好".to_owned(),
                },
            ]),
        };
        // Widths 6 and 4 of 10 share the 2 s of the segment.
        assert_eq!(
            make_cues(std::slice::from_ref(&segment)),
            [cue(0, 1200, "你好。"), cue(1200, 2000, "世界")]
        );
        // No span with text, and an empty list, give rule 5 too.
        for spans in [
            vec![],
            vec![Span {
                start: 0.0,
                end: 0.1,
                text: String::new(),
            }],
        ] {
            let segment = Segment {
                spans: Some(spans),
                ..segment.clone()
            };
            assert_eq!(
                make_cues(&[segment]),
                [cue(0, 1200, "你好。"), cue(1200, 2000, "世界")]
            );
        }
    }

    #[test]
    fn rule_5_shares_the_time_of_a_segment_by_the_widths() {
        // Widths 6 (你好。), 12 (Hello world.) and 4 (再见) of 22, over 2.2 s.
        assert_eq!(
            make_cues(&[segment(1.0, 3.2, "你好。Hello world. 再见")]),
            [
                cue(1000, 1600, "你好。"),
                cue(1600, 2800, "Hello world."),
                cue(2800, 3200, "再见")
            ]
        );
        // The shares round to the nearest millisecond: three widths of 4 over 2 s.
        assert_eq!(
            make_cues(&[segment(0.0, 2.0, "A b. C d. E f.")]),
            [
                cue(0, 667, "A b."),
                cue(667, 1333, "C d."),
                cue(1333, 2000, "E f.")
            ]
        );
        // Each time is computed in seconds and rounded once: the middle of 2.00075 s is
        // 1.000375 s, which rounds to 1000 ms, not to the middle of 2001 ms.
        assert_eq!(
            make_cues(&[segment(0.0, 2.00075, "Go. No.")]),
            [cue(0, 1000, "Go."), cue(1000, 2001, "No.")]
        );
        assert_eq!(share(0.0, 0.003, &[1, 1]), [(0, 2), (2, 3)]);
    }

    #[test]
    fn rule_6_ends_a_cue_at_the_start_of_the_next() {
        assert_eq!(
            make_cues(&[segment(0.0, 2.0, "one"), segment(1.5, 3.0, "two")]),
            [cue(0, 1500, "one"), cue(1500, 3000, "two")]
        );
        // The cues follow their starts, whatever the order of the segments.
        assert_eq!(
            make_cues(&[segment(5.0, 6.0, "late"), segment(1.0, 2.0, "early")]),
            [cue(1000, 2000, "early"), cue(5000, 6000, "late")]
        );
    }

    #[test]
    fn rule_6_removes_a_cue_of_only_punctuation_and_a_segment_with_no_text() {
        assert_eq!(
            make_cues(&[
                segment(0.0, 1.0, "。"),
                segment(1.0, 2.0, ""),
                segment(2.0, 3.0, "  \t "),
                segment(3.0, 4.0, "?! ..."),
                segment(4.0, 5.0, "「」…——"),
                segment(5.0, 6.0, "好"),
            ]),
            [cue(5000, 6000, "好")]
        );
        // A digit is not punctuation, and a symbol is not either.
        assert_eq!(texts("3"), ["3"]);
        assert_eq!(texts("♪"), ["♪"]);
        assert_eq!(texts("+"), ["+"]);
        assert_eq!(texts("♪ ♪"), ["♪ ♪"]);
        assert_eq!(texts("( ♪ )"), ["( ♪ )"]);
        assert!(only_punctuation("「 」"));
        assert!(only_punctuation(""));
        assert!(!only_punctuation("¥"));
    }

    #[test]
    fn rule_6_gives_a_cue_at_least_1_ms() {
        // A segment of no length, and one shorter than half a millisecond.
        assert_eq!(
            make_cues(&[segment(1.0, 1.0, "a"), segment(2.0, 2.0004, "b")]),
            [cue(1000, 1001, "a"), cue(2000, 2001, "b")]
        );
        // A span that ends before it starts.
        assert_eq!(
            make_cues(&[spanned("a", &[(1.0, 0.5, "a")])]),
            [cue(1000, 1001, "a")]
        );
        // A segment without spans that ends before it starts.
        assert_eq!(
            make_cues(&[segment(2.0, 1.0, "a. b.")]),
            [cue(2000, 2001, "a."), cue(2001, 2002, "b.")]
        );
    }

    #[test]
    fn rule_6_moves_the_next_cue_behind_a_cue_of_1_ms() {
        // Three cues that start in the same millisecond.
        assert_eq!(
            make_cues(&[
                segment(1.0, 1.0, "a"),
                segment(1.0, 1.0, "b"),
                segment(1.0002, 1.5, "c")
            ]),
            [
                cue(1000, 1001, "a"),
                cue(1001, 1002, "b"),
                cue(1002, 1500, "c")
            ]
        );
    }

    #[test]
    fn a_time_that_is_not_valid_is_limited() {
        assert_eq!(milliseconds(f64::NAN), 0);
        assert_eq!(milliseconds(-1.0), 0);
        assert_eq!(milliseconds(0.0), 0);
        assert_eq!(milliseconds(0.0004), 0);
        assert_eq!(milliseconds(0.0006), 1);
        assert_eq!(milliseconds(1.0625), 1063);
        // The `f64` value of 0.5005 is just under the half, so it rounds down. A transcribe
        // segment that ends at sample 8008 at 16000 Hz writes this value.
        assert_eq!(milliseconds(0.5005), 500);
        assert_eq!(milliseconds(8_008.0 / 16_000.0), 500);
        assert_eq!(milliseconds(1e300), MAX_TIME_MS);
        assert_eq!(milliseconds(f64::INFINITY), MAX_TIME_MS);
        assert_eq!(
            make_cues(&[segment(-5.0, 1e300, "a")]),
            [cue(0, MAX_TIME_MS, "a")]
        );
        // The cap is the largest safe integer of the page.
        assert_eq!(MAX_TIME_MS, 9_007_199_254_740_991);
        assert_eq!(milliseconds(9_007_199_254_740.0), 9_007_199_254_740_000);
        assert_eq!(milliseconds(9.1e12), MAX_TIME_MS);
    }

    #[test]
    fn rule_6_keeps_a_cue_that_it_moves_past_the_cap() {
        // The job fails such a run, so no text is lost without a word.
        assert_eq!(
            order(vec![
                cue(MAX_TIME_MS - 1, MAX_TIME_MS, "a"),
                cue(MAX_TIME_MS - 1, MAX_TIME_MS, "b"),
                cue(MAX_TIME_MS, MAX_TIME_MS, "c"),
            ]),
            [
                cue(MAX_TIME_MS - 1, MAX_TIME_MS, "a"),
                cue(MAX_TIME_MS, MAX_TIME_MS + 1, "b"),
                cue(MAX_TIME_MS + 1, MAX_TIME_MS + 2, "c"),
            ]
        );
        // A cue with no cue before it ends at most 1 ms after the cap: a segment at the cap
        // lasts 1 ms past it, and a symbol stays.
        assert_eq!(
            make_cues(&[segment(1e13, 1.1e13, "♪")]),
            [cue(MAX_TIME_MS, MAX_TIME_MS + 1, "♪")]
        );
        // A cue with n cues before it ends at most n + 1 ms after the cap.
        let at_cap = |text: &str| cue(MAX_TIME_MS, MAX_TIME_MS, text);
        let moved = order(vec![at_cap("a"), at_cap("b"), at_cap("c")]);
        assert_eq!(
            moved.iter().map(|cue| cue.end_ms).collect::<Vec<_>>(),
            [MAX_TIME_MS + 1, MAX_TIME_MS + 2, MAX_TIME_MS + 3]
        );
    }

    #[test]
    fn a_segment_of_one_mebibyte_takes_a_time_in_proportion_to_its_length() {
        // Each text has about 1 MiB and no sentence end for the most part. Steps that read the
        // rest of a sentence for each cue would take minutes here.
        let size = 1 << 20;
        // The text, and the least count of its cues. Rule 6 removes the cues of only `.`, so the
        // third text gives 2 cues.
        let texts = [
            ("a".repeat(size), 1000),
            ("word ".repeat(size / 5), 1000),
            (format!("a{}b", ".".repeat(size)), 2),
            ("中".repeat(size / 3), 1000),
        ];
        let started = std::time::Instant::now();
        for (text, least) in &texts {
            let cues = make_cues(&[segment(0.0, 10.0, text)]);
            assert!(cues.len() >= *least, "{}", cues.len());
            assert!(cues
                .iter()
                .all(|cue| cue.text.chars().map(width).sum::<usize>() <= MAX_WIDTH));
        }
        // With spans: one span for each word, and every other word without a span. The text has
        // about 1.1 MiB.
        let words: Vec<String> = (0..size / 7).map(|index| format!("w{index}")).collect();
        let text = words.join(" ");
        let spans: Vec<(f64, f64, &str)> = words
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 2 == 0)
            .map(|(index, word)| (index as f64, index as f64 + 0.5, word.as_str()))
            .collect();
        let cues = make_cues(&[spanned(&text, &spans)]);
        assert!(cues.len() > 1000, "{}", cues.len());
        let elapsed = started.elapsed();
        println!("five segments of about 1 MiB: {elapsed:?}");
        // A generous limit: the time grows in proportion to the length, and a quadratic step
        // would pass it by far.
        assert!(elapsed < std::time::Duration::from_secs(20), "{elapsed:?}");
    }

    #[test]
    fn a_segment_line_of_each_worker_reads_into_a_segment() {
        let apple: Segment = serde_json::from_str(
            r#"{"start":1.5,"end":2.25,"text":"你好 ，世界","spans":[{"start":1.5,"end":1.75,"text":"你好"},{"start":2,"end":2.25,"text":"世界"}]}"#,
        )
        .unwrap();
        assert_eq!(apple.spans.as_ref().map(Vec::len), Some(2));
        assert_eq!(make_cues(&[apple]), [cue(1500, 2250, "你好，世界")]);
        let transcribe: Segment =
            serde_json::from_str(r#"{"start":0.03,"end":1.5,"text":"你好，世界。"}"#).unwrap();
        assert_eq!(transcribe.spans, None);
        assert!(
            serde_json::from_str::<Segment>(r#"{"start":0,"end":1,"text":"a","x":1}"#).is_err()
        );

        // The job reads a line as one variant of an enum tagged by `kind`.
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase")]
        enum Line {
            Segment(Segment),
            Finished,
        }
        let line: Line =
            serde_json::from_str(r#"{"kind":"segment","start":0,"end":1,"text":"a"}"#).unwrap();
        assert!(matches!(line, Line::Segment(segment) if segment.text == "a"));
        assert!(matches!(
            serde_json::from_str::<Line>(r#"{"kind":"finished"}"#),
            Ok(Line::Finished)
        ));
    }
}
