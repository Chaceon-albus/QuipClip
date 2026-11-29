//! The handler of the `asset` protocol, which gives the preview the bytes of a source (ADR 003,
//! ADR 075).
//!
//! The `<video>` element of the preview loads a source from `convertFileSrc(path)`: the URL is
//! `asset://localhost/<path>` on macOS and `http://asset.localhost/<path>` on Windows. Tauri has
//! a handler for this scheme, and it sends at most 1000 KiB for each range. WKWebView reads each
//! sample table of an MP4 `moov` box with one range request. When the answer is shorter than the
//! table, the element fails with `MEDIA_ERR_SRC_NOT_SUPPORTED`. A recording of some hours has
//! tables of several MB, so the preview refused it (ADR 075).
//!
//! The application registers this handler for the same scheme. Tauri then does not register its
//! own handler (`manager/webview.rs` in Tauri 2.12). The scope stays the scope of Tauri:
//! `import_media` adds each file that the user opens, and Tauri adds each dropped file (ADR 003).
//!
//! The handler keeps the rules of the handler of Tauri, with these changes:
//!
//! - A single bounded range (`bytes=first-last` or `bytes=-suffix`) gets all of its bytes, up
//!   to [`BOUNDED_RANGE_LIMIT`].
//! - A single open-ended range (`bytes=N-`) keeps the limit of Tauri, [`OPEN_RANGE_LIMIT`]. It
//!   asks for the rest of the file, which can be gigabytes, and a response is held in memory.
//! - Each part of a multi-range request keeps the limit of Tauri, so the number of parts cannot
//!   multiply the larger limit.
//! - The handler sends no CORS headers. No page reads a source through CORS, and a `<video>`
//!   element without `crossorigin` does not need them.
//! - A HEAD request gets the length and no body, also with a `Range` header.
//! - A response that the file cannot fill, because the file became shorter, gives the bytes that
//!   the file holds, and its headers state them. A single range with no byte left gets 416.
//! - A `Range` header with no range spec gets 416. Tauri sends a 206 with only the closing
//!   boundary of a multipart body.
//! - Each response with a body states `Content-Length`, also a multipart one, and each
//!   successful response states `Accept-Ranges: bytes`.

use std::collections::hash_map::RandomState;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tauri::http::{header, HeaderValue, Method, Request, Response, StatusCode};
use tauri::path::SafePathBuf;
use tauri::utils::mime_type::MimeType;
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

/// The scheme of the handler. `convertFileSrc` builds its URLs with this name.
pub const SCHEME: &str = "asset";

/// The most bytes that the handler sends for an open-ended range, or for one part of a
/// multi-range request. It is the limit of the handler of Tauri (`MAX_LEN`).
pub const OPEN_RANGE_LIMIT: u64 = 1000 * 1024;

/// The most bytes that the handler sends for a single bounded range.
///
/// WKWebView asks for the exact bytes of each MP4 sample table, and it fails the source when it
/// gets fewer. A table holds 4 to 12 bytes for each sample or chunk. The largest table of the
/// recording of ADR 075 grows by 6.2 MB in 4 hours, so 64 MiB holds more than 40 hours of such a
/// recording. A table of 12 bytes for each frame at 60 frames per second, the worst case, reaches
/// 64 MiB after about 25 hours. The response is held in memory, so the limit is not higher.
pub const BOUNDED_RANGE_LIMIT: u64 = 64 * 1024 * 1024;

/// The bytes at the start of a file that select its MIME type, as in the handler of Tauri.
const SNIFF_LEN: u64 = 8192;

/// Answers one request of the `asset` scheme on a blocking thread.
///
/// The read of a range can wait for a slow drive, so it does not run on the thread that called
/// the handler. That thread is the main thread on macOS.
pub fn handle<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let scope = context.app_handle().asset_protocol_scope();
    tauri::async_runtime::spawn_blocking(move || {
        let response = respond(&request, |path| scope.is_allowed(path));
        responder.respond(response);
    });
}

/// A range that a `Range` header asks for, inside the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RequestedRange {
    first: u64,
    /// The last byte, inclusive. It is at most the last byte of the file.
    last: u64,
    /// True for `bytes=N-`, which asks for the rest of the file.
    open_ended: bool,
}

/// The bytes that the handler sends for one range: `first..=last`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByteRange {
    first: u64,
    last: u64,
}

impl ByteRange {
    fn len(self) -> u64 {
        self.last - self.first + 1
    }
}

/// Parses a `Range` header for a file of `len` bytes.
///
/// It accepts and refuses the headers that `http-range` 0.1, the parser of the handler of Tauri,
/// accepts and refuses, with two differences:
///
/// - A header with no range spec at all is refused. `http-range` returns no range.
/// - A suffix range on an empty file is skipped. `http-range` returns a range of zero bytes,
///   which the handler of Tauri cannot serve either.
///
/// - The unit is `bytes`, in any letter case, with `=` after it.
/// - Empty specs between commas are skipped.
/// - `first-last` and `first-` ask from `first`. A `last` past the file ends at the file.
/// - `-suffix` asks for the last `suffix` bytes, or for the whole file when it is longer.
/// - A spec that starts at or after the end of the file, or `-0`, does not overlap the file and is
///   skipped.
///
/// Returns `None` when the header is invalid, when `last` comes before `first`, or when no range
/// overlaps the file. The handler answers 416 for each of these.
fn parse_range_header(header: &str, len: u64) -> Option<Vec<RequestedRange>> {
    let unit = header.get(..6)?;
    if !unit.eq_ignore_ascii_case("bytes=") {
        return None;
    }
    let trim = |text: &str| text.trim_matches([' ', '\t']).to_owned();
    let mut ranges = Vec::new();
    for spec in header[6..].split(',') {
        let spec = trim(spec);
        if spec.is_empty() {
            continue;
        }
        let (first, last) = spec.split_once('-')?;
        let (first, last) = (trim(first), trim(last));
        let (first, last) = (first.as_str(), last.as_str());
        if first.is_empty() {
            let suffix = parse_position(last)?;
            if suffix == 0 || len == 0 {
                continue;
            }
            let suffix = suffix.min(len);
            ranges.push(RequestedRange {
                first: len - suffix,
                last: len - 1,
                open_ended: false,
            });
            continue;
        }
        let first = parse_position(first)?;
        // As in `http-range`, a start past the file skips the spec before its end is read.
        if first >= len {
            continue;
        }
        let range = if last.is_empty() {
            RequestedRange {
                first,
                last: len - 1,
                open_ended: true,
            }
        } else {
            let last = parse_position(last)?;
            if last < first {
                return None;
            }
            RequestedRange {
                first,
                last: last.min(len - 1),
                open_ended: false,
            }
        };
        ranges.push(range);
    }
    if ranges.is_empty() {
        None
    } else {
        Some(ranges)
    }
}

/// A byte position of a range spec: one or more ASCII digits.
fn parse_position(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Applies the limits of the module documentation to the requested ranges.
fn limit_ranges(ranges: &[RequestedRange]) -> Vec<ByteRange> {
    let single = ranges.len() == 1;
    ranges
        .iter()
        .map(|range| {
            let limit = if single && !range.open_ended {
                BOUNDED_RANGE_LIMIT
            } else {
                OPEN_RANGE_LIMIT
            };
            ByteRange {
                first: range.first,
                last: range.last.min(range.first.saturating_add(limit - 1)),
            }
        })
        .collect()
}

/// Builds the response to one request. `allowed` is the scope check of the asset protocol.
fn respond(request: &Request<Vec<u8>>, allowed: impl Fn(&Path) -> bool) -> Response<Vec<u8>> {
    match serve(request, allowed) {
        Ok(response) => response,
        Err(error) => text(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

fn serve(
    request: &Request<Vec<u8>>,
    allowed: impl Fn(&Path) -> bool,
) -> io::Result<Response<Vec<u8>>> {
    let raw = request.uri().path();
    let raw = raw.strip_prefix('/').unwrap_or(raw);
    let decoded = percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .into_owned();

    let path = match SafePathBuf::new(PathBuf::from(&decoded)) {
        Ok(path) => path,
        Err(reason) => {
            eprintln!("asset protocol: the path is not valid: {reason}");
            return Ok(status(StatusCode::FORBIDDEN));
        }
    };
    if !allowed(path.as_ref()) {
        eprintln!("asset protocol: the scope does not allow the path");
        return Ok(status(StatusCode::FORBIDDEN));
    }

    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(status(StatusCode::NOT_FOUND));
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("asset protocol: the system refused the read: {error}");
            return Ok(status(StatusCode::FORBIDDEN));
        }
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();

    let mut head = Vec::with_capacity(len.min(SNIFF_LEN) as usize);
    (&mut file).take(SNIFF_LEN).read_to_end(&mut head)?;
    let mime_type = MimeType::parse(&head, &decoded);

    // A HEAD request never gets a body. It ignores a `Range` header, which HTTP permits.
    if request.method() == Method::HEAD {
        return Ok(whole(&mime_type, len, Vec::new()));
    }

    let range_header = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let Some(range_header) = range_header else {
        // A full body, as in the handler of Tauri. In the test of ADR 075, each request of
        // WKWebView had a range. The body holds at most `len` bytes, and `Content-Length`
        // states the bytes that it holds, also when the file changed after `metadata`.
        let body = if len <= SNIFF_LEN {
            head.truncate(len as usize);
            head
        } else {
            let mut body = Vec::new();
            file.seek(SeekFrom::Start(0))?;
            (&mut file).take(len).read_to_end(&mut body)?;
            body
        };
        return Ok(whole(&mime_type, body.len() as u64, body));
    };

    let Some(requested) = parse_range_header(range_header, len) else {
        return Ok(not_satisfiable(len));
    };
    let ranges = limit_ranges(&requested);
    if let [range] = ranges.as_slice() {
        let bytes = read_range(&mut file, *range)?;
        if bytes.is_empty() {
            return Ok(not_satisfiable(len));
        }
        let last = range.first + bytes.len() as u64 - 1;
        return Ok(Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_TYPE, &mime_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {}-{last}/{len}", range.first),
            )
            .header(header::CONTENT_LENGTH, bytes.len())
            .body(bytes)
            .expect("the response headers are valid"));
    }

    let boundary = boundary();
    let mut body = Vec::new();
    for range in ranges {
        let bytes = read_range(&mut file, range)?;
        if bytes.is_empty() {
            continue;
        }
        let last = range.first + bytes.len() as u64 - 1;
        body.extend_from_slice(
            format!(
                "\r\n--{boundary}\r\n{}: {mime_type}\r\n{}: bytes {}-{last}/{len}\r\n\r\n",
                header::CONTENT_TYPE,
                header::CONTENT_RANGE,
                range.first,
            )
            .as_bytes(),
        );
        body.extend_from_slice(&bytes);
    }
    if body.is_empty() {
        return Ok(not_satisfiable(len));
    }
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/byteranges; boundary={boundary}"),
        )
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, body.len())
        .body(body)
        .expect("the response headers are valid"))
}

/// Reads the bytes of `range`. It returns fewer bytes when the file ends before `range.last`.
fn read_range(file: &mut File, range: ByteRange) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(range.len() as usize);
    file.seek(SeekFrom::Start(range.first))?;
    file.take(range.len()).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A boundary for a multipart body: 32 hexadecimal digits from the random keys of the standard
/// library, as the handler of Tauri uses 30 random bytes.
fn boundary() -> String {
    let random = |seed: u64| {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(seed);
        hasher.finish()
    };
    format!("{:016x}{:016x}", random(0), random(1))
}

/// A 200 response. `content_length` is the length of the file for HEAD, and of `body` for GET.
fn whole(mime_type: &str, content_length: u64, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, content_length)
        .body(body)
        .expect("the response headers are valid")
}

fn not_satisfiable(len: u64) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::CONTENT_RANGE, format!("bytes */{len}"))
        .body(Vec::new())
        .expect("the response headers are valid")
}

fn status(code: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = code;
    response
}

fn text(code: StatusCode, message: String) -> Response<Vec<u8>> {
    let mut response = Response::new(message.into_bytes());
    *response.status_mut() = code;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn requested(first: u64, last: u64, open_ended: bool) -> RequestedRange {
        RequestedRange {
            first,
            last,
            open_ended,
        }
    }

    mod parse {
        use super::*;

        #[test]
        fn a_bounded_range_ends_at_its_last_byte_or_at_the_file() {
            assert_eq!(
                parse_range_header("bytes=0-1", 100),
                Some(vec![requested(0, 1, false)])
            );
            assert_eq!(
                parse_range_header("bytes=10-500", 100),
                Some(vec![requested(10, 99, false)])
            );
        }

        #[test]
        fn an_open_range_runs_to_the_end_of_the_file() {
            assert_eq!(
                parse_range_header("bytes=40-", 100),
                Some(vec![requested(40, 99, true)])
            );
        }

        #[test]
        fn a_suffix_asks_for_the_last_bytes_or_the_whole_file() {
            assert_eq!(
                parse_range_header("bytes=-10", 100),
                Some(vec![requested(90, 99, false)])
            );
            assert_eq!(
                parse_range_header("bytes=-500", 100),
                Some(vec![requested(0, 99, false)])
            );
        }

        #[test]
        fn the_unit_takes_any_letter_case_and_the_specs_take_spaces() {
            assert_eq!(
                parse_range_header("Bytes= 0 - 9 , , 20-", 100),
                Some(vec![requested(0, 9, false), requested(20, 99, true)])
            );
        }

        #[test]
        fn a_range_outside_the_file_is_skipped() {
            assert_eq!(
                parse_range_header("bytes=100-200,0-0", 100),
                Some(vec![requested(0, 0, false)])
            );
            assert_eq!(parse_range_header("bytes=100-", 100), None);
            assert_eq!(parse_range_header("bytes=-0", 100), None);
            assert_eq!(parse_range_header("bytes=0-", 0), None);
            assert_eq!(parse_range_header("bytes=-5", 0), None);
            // The end of a spec that starts past the file is not read, as in `http-range`.
            assert_eq!(
                parse_range_header("bytes=200-x,0-0", 100),
                Some(vec![requested(0, 0, false)])
            );
        }

        #[test]
        fn an_invalid_header_is_refused() {
            for header in [
                "",
                "bytes",
                "bits=0-1",
                "bytes=",
                "bytes=5",
                "bytes=9-5",
                "bytes=a-5",
                "bytes=+1-5",
                "bytes=--5",
                "bytes=-",
                "bytes=0-1,x",
                "bytes=99999999999999999999-",
            ] {
                assert_eq!(parse_range_header(header, 100), None, "{header}");
            }
        }
    }

    /// The parser against `http-range` 0.1, the parser of the handler of Tauri, on headers from a
    /// fixed pseudo-random sequence. The two documented differences are excluded.
    mod differential {
        use super::*;

        /// The noise that a header can hold in place of a spec.
        const PIECES: &[&str] = &[
            "bytes=", "Bytes=", "bytes", "=", "-", "-", ",", ",", " ", "\t", "0", "1", "9", "10",
            "99", "100", "101", "4096", "x", "+",
        ];

        /// The units, with the valid ones most often.
        const UNITS: &[&str] = &["bytes=", "bytes=", "bytes=", "BYTES=", "bytes", "bits=", ""];

        /// The positions of a spec. The empty one makes an open or a suffix range.
        const POSITIONS: &[&str] = &[
            "", "", "0", "1", "9", "50", "99", "100", "101", "4095", "4096",
        ];

        /// The spaces around a spec or a position.
        const SPACES: &[&str] = &["", "", "", " ", "\t", "  "];

        /// A linear congruential generator, so the test has no dependency and no random seed.
        struct Sequence(u64);

        impl Sequence {
            fn next(&mut self, bound: usize) -> usize {
                self.0 = self
                    .0
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((self.0 >> 33) % bound as u64) as usize
            }
        }

        /// The ranges that `http-range` gives, in the form of this parser, or `None` where the
        /// handler of Tauri answers 416 or the documented differences apply.
        fn reference(header: &str, len: u64) -> Option<Vec<(u64, u64)>> {
            let ranges = http_range::HttpRange::parse(header, len).ok()?;
            let ranges: Vec<(u64, u64)> = ranges
                .iter()
                .filter(|range| range.length > 0)
                .map(|range| (range.start, range.start + range.length - 1))
                .collect();
            if ranges.is_empty() {
                None
            } else {
                Some(ranges)
            }
        }

        #[test]
        fn the_parser_matches_http_range() {
            let mut sequence = Sequence(0x5eed);
            let mut accepted = 0;
            for _ in 0..50_000 {
                let mut header = String::from(UNITS[sequence.next(UNITS.len())]);
                for spec in 0..sequence.next(4) {
                    if spec > 0 {
                        header.push(',');
                    }
                    if sequence.next(5) == 0 {
                        // Noise in place of a spec.
                        for _ in 0..sequence.next(4) {
                            header.push_str(PIECES[sequence.next(PIECES.len())]);
                        }
                        continue;
                    }
                    header.push_str(SPACES[sequence.next(SPACES.len())]);
                    header.push_str(POSITIONS[sequence.next(POSITIONS.len())]);
                    header.push_str(SPACES[sequence.next(SPACES.len())]);
                    header.push('-');
                    header.push_str(SPACES[sequence.next(SPACES.len())]);
                    header.push_str(POSITIONS[sequence.next(POSITIONS.len())]);
                    header.push_str(SPACES[sequence.next(SPACES.len())]);
                }
                let len = [0, 1, 100, 4096][sequence.next(4)];
                let ours = parse_range_header(&header, len).map(|ranges| {
                    ranges
                        .iter()
                        .map(|range| (range.first, range.last))
                        .collect::<Vec<_>>()
                });
                assert_eq!(ours, reference(&header, len), "{header:?} on {len} bytes");
                if ours.is_some() {
                    accepted += 1;
                }
            }
            assert!(
                accepted > 1_000,
                "the headers reach the grammar: {accepted}"
            );
        }
    }

    mod limit {
        use super::*;

        #[test]
        fn a_single_bounded_range_gets_its_bytes_up_to_the_bounded_limit() {
            let table = requested(692, 4_613_795, false);
            assert_eq!(
                limit_ranges(&[table]),
                vec![ByteRange {
                    first: 692,
                    last: 4_613_795
                }]
            );
            let huge = requested(0, 11_202_922_076, false);
            assert_eq!(
                limit_ranges(&[huge])[0].len(),
                BOUNDED_RANGE_LIMIT,
                "the bounded limit caps a range that asks for more"
            );
        }

        #[test]
        fn an_open_range_keeps_the_limit_of_tauri() {
            let rest = requested(1_000, 11_202_922_076, true);
            assert_eq!(limit_ranges(&[rest])[0].len(), OPEN_RANGE_LIMIT);
        }

        #[test]
        fn each_part_of_a_multi_range_request_keeps_the_limit_of_tauri() {
            let parts = [
                requested(0, 4_000_000, false),
                requested(5_000_000, 5_000_009, false),
            ];
            assert_eq!(
                limit_ranges(&parts),
                vec![
                    ByteRange {
                        first: 0,
                        last: OPEN_RANGE_LIMIT - 1
                    },
                    ByteRange {
                        first: 5_000_000,
                        last: 5_000_009
                    },
                ]
            );
        }
    }

    mod respond {
        use super::*;

        /// A file of `len` bytes whose byte at offset `i` is `i % 251`.
        struct Fixture {
            path: PathBuf,
            len: u64,
        }

        impl Fixture {
            fn new(name: &str, len: u64) -> Self {
                let path = std::env::temp_dir().join(format!(
                    "quipclip-asset-protocol-{}-{name}.mp4",
                    std::process::id()
                ));
                let mut file = File::create(&path).expect("the fixture is created");
                let bytes: Vec<u8> = (0..len).map(|index| (index % 251) as u8).collect();
                file.write_all(&bytes).expect("the fixture is written");
                Self { path, len }
            }

            fn byte(&self, offset: u64) -> u8 {
                (offset % 251) as u8
            }

            fn uri(&self) -> String {
                let encoded = percent_encoding::utf8_percent_encode(
                    &self.path.to_string_lossy(),
                    percent_encoding::NON_ALPHANUMERIC,
                )
                .to_string();
                format!("asset://localhost/{encoded}")
            }

            fn get(&self, range: Option<&str>) -> Response<Vec<u8>> {
                let mut builder = Request::builder().uri(self.uri());
                if let Some(range) = range {
                    builder = builder.header(header::RANGE, range);
                }
                let request = builder.body(Vec::new()).expect("the request is valid");
                respond(&request, |path| path == self.path)
            }
        }

        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.path);
            }
        }

        fn header_text(response: &Response<Vec<u8>>, name: header::HeaderName) -> &str {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
        }

        #[test]
        fn a_bounded_range_larger_than_the_limit_of_tauri_comes_whole() {
            let fixture = Fixture::new("bounded", 3 * 1024 * 1024);
            let response = fixture.get(Some("bytes=100-2500099"));
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                header_text(&response, header::CONTENT_RANGE),
                format!("bytes 100-2500099/{}", fixture.len)
            );
            assert_eq!(header_text(&response, header::CONTENT_LENGTH), "2500000");
            assert_eq!(header_text(&response, header::ACCEPT_RANGES), "bytes");
            assert_eq!(response.body().len(), 2_500_000);
            assert_eq!(response.body()[0], fixture.byte(100));
            assert_eq!(response.body()[2_499_999], fixture.byte(2_500_099));
        }

        #[test]
        fn an_open_range_comes_in_pieces_of_the_limit_of_tauri() {
            let fixture = Fixture::new("open", 3 * 1024 * 1024);
            let response = fixture.get(Some("bytes=10-"));
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.body().len() as u64, OPEN_RANGE_LIMIT);
            assert_eq!(
                header_text(&response, header::CONTENT_RANGE),
                format!("bytes 10-{}/{}", 10 + OPEN_RANGE_LIMIT - 1, fixture.len)
            );
        }

        #[test]
        fn a_range_outside_the_file_is_not_satisfiable() {
            let fixture = Fixture::new("outside", 1000);
            let response = fixture.get(Some("bytes=1000-1001"));
            assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
            assert_eq!(
                header_text(&response, header::CONTENT_RANGE),
                "bytes */1000"
            );
            let response = fixture.get(Some("bytes=nonsense"));
            assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        }

        #[test]
        fn a_multi_range_request_gets_a_multipart_body() {
            let fixture = Fixture::new("multi", 1000);
            let response = fixture.get(Some("bytes=0-1,10-12"));
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            let content_type = header_text(&response, header::CONTENT_TYPE);
            let boundary = content_type
                .strip_prefix("multipart/byteranges; boundary=")
                .expect("the body is multipart");
            assert_eq!(boundary.len(), 32);
            let body = response.body();
            let expected_start = format!(
                "\r\n--{boundary}\r\ncontent-type: video/mp4\r\ncontent-range: bytes 0-1/1000\r\n\r\n"
            );
            assert!(body.starts_with(expected_start.as_bytes()));
            assert!(body.ends_with(format!("\r\n--{boundary}--\r\n").as_bytes()));
            assert_eq!(
                header_text(&response, header::CONTENT_LENGTH),
                body.len().to_string()
            );
        }

        #[test]
        fn a_request_without_a_range_gets_the_whole_file() {
            let fixture = Fixture::new("whole", 10_000);
            let response = fixture.get(None);
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.body().len(), 10_000);
            assert_eq!(header_text(&response, header::CONTENT_LENGTH), "10000");
            assert_eq!(header_text(&response, header::CONTENT_TYPE), "video/mp4");

            let small = Fixture::new("small", 100);
            let response = small.get(None);
            assert_eq!(response.body().len(), 100);
        }

        #[test]
        fn a_head_request_gets_the_length_and_no_body() {
            let fixture = Fixture::new("head", 10_000);
            let request = Request::builder()
                .method(Method::HEAD)
                .uri(fixture.uri())
                .body(Vec::new())
                .expect("the request is valid");
            let response = respond(&request, |path| path == fixture.path);
            assert_eq!(response.status(), StatusCode::OK);
            assert!(response.body().is_empty());
            assert_eq!(header_text(&response, header::CONTENT_LENGTH), "10000");

            let request = Request::builder()
                .method(Method::HEAD)
                .uri(fixture.uri())
                .header(header::RANGE, "bytes=0-99")
                .body(Vec::new())
                .expect("the request is valid");
            let response = respond(&request, |path| path == fixture.path);
            assert_eq!(response.status(), StatusCode::OK, "HEAD ignores the range");
            assert!(response.body().is_empty());
            assert_eq!(header_text(&response, header::CONTENT_LENGTH), "10000");
        }

        #[test]
        fn a_suffix_larger_than_the_limit_of_tauri_comes_whole() {
            let fixture = Fixture::new("suffix", 3 * 1024 * 1024);
            let response = fixture.get(Some("bytes=-2000000"));
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(response.body().len(), 2_000_000);
            assert_eq!(
                header_text(&response, header::CONTENT_RANGE),
                format!(
                    "bytes {}-{}/{}",
                    fixture.len - 2_000_000,
                    fixture.len - 1,
                    fixture.len
                )
            );
            assert_eq!(response.body()[1_999_999], fixture.byte(fixture.len - 1));
        }

        #[test]
        fn an_empty_file_has_no_range_to_serve() {
            let fixture = Fixture::new("empty", 0);
            let response = fixture.get(None);
            assert_eq!(response.status(), StatusCode::OK);
            assert!(response.body().is_empty());
            assert_eq!(header_text(&response, header::CONTENT_LENGTH), "0");
            for range in ["bytes=0-", "bytes=0-0", "bytes=-1"] {
                let response = fixture.get(Some(range));
                assert_eq!(
                    response.status(),
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    "{range}"
                );
                assert_eq!(header_text(&response, header::CONTENT_RANGE), "bytes */0");
            }
        }

        #[test]
        fn a_path_outside_the_scope_is_forbidden() {
            let fixture = Fixture::new("scope", 100);
            let request = Request::builder()
                .uri(fixture.uri())
                .header(header::RANGE, "bytes=0-1")
                .body(Vec::new())
                .expect("the request is valid");
            let response = respond(&request, |_| false);
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(response.body().is_empty());
        }

        #[test]
        fn a_path_with_a_parent_component_is_forbidden_before_the_scope_check() {
            let request = Request::builder()
                .uri("asset://localhost/%2Ftmp%2F..%2Fetc%2Fpasswd")
                .body(Vec::new())
                .expect("the request is valid");
            let response = respond(&request, |_| panic!("the scope is not asked"));
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }

        #[test]
        fn a_missing_file_is_not_found() {
            let path = std::env::temp_dir().join("quipclip-asset-protocol-missing.mp4");
            let request = Request::builder()
                .uri(format!(
                    "asset://localhost/{}",
                    percent_encoding::utf8_percent_encode(
                        &path.to_string_lossy(),
                        percent_encoding::NON_ALPHANUMERIC
                    )
                ))
                .body(Vec::new())
                .expect("the request is valid");
            let response = respond(&request, |_| true);
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[test]
        fn a_file_that_became_shorter_states_the_bytes_that_it_holds() {
            let fixture = Fixture::new("shorter", 1000);
            let mut file = File::open(&fixture.path).expect("the fixture opens");
            std::fs::OpenOptions::new()
                .write(true)
                .open(&fixture.path)
                .expect("the fixture opens for writing")
                .set_len(500)
                .expect("the fixture becomes shorter");
            let bytes = read_range(
                &mut file,
                ByteRange {
                    first: 400,
                    last: 899,
                },
            )
            .expect("the read succeeds");
            assert_eq!(bytes.len(), 100);
        }
    }
}
