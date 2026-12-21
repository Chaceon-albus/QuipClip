//! The version of macOS, and the rule "QuipClip starts the Apple worker only on macOS 26.0 or
//! later" (ADR 085, "The engines" and "The workers").
//!
//! Rust reads the version from the sysctl `kern.osproductversion`, such as `26.1` or `15.7.1`.
//! The worker targets macOS 26.0, the first version with SpeechTranscriber, so it cannot start on
//! an earlier version, and QuipClip does not try.

/// The first major version of macOS on which QuipClip starts the Apple worker. `build.rs` compiles
/// the worker for this version (`SPEECH_APPLE_MACOS`).
pub const FIRST_WORKER_MAJOR: u32 = 26;

/// A version of macOS: the major, the minor and the patch number. A missing minor or patch number
/// is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacosVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl MacosVersion {
    /// Reads a product version of macOS: one to three decimal numbers with a `.` between them,
    /// with no other character. A trailing NUL or white space is ignored.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_end_matches('\0').trim();
        let mut numbers = [0u32; 3];
        for (index, part) in text.split('.').enumerate() {
            if index == numbers.len()
                || part.is_empty()
                || !part.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            numbers[index] = part.parse().ok()?;
        }
        let [major, minor, patch] = numbers;
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// True when QuipClip starts the Apple worker on this version: 26.0 or later.
    #[must_use]
    pub fn runs_apple_worker(self) -> bool {
        self.major >= FIRST_WORKER_MAJOR
    }
}

/// The version of macOS that this process runs on, or `None` when it cannot be read, and on every
/// other target.
#[must_use]
pub fn current() -> Option<MacosVersion> {
    product_version().as_deref().and_then(MacosVersion::parse)
}

/// The text of `kern.osproductversion`.
#[cfg(target_os = "macos")]
fn product_version() -> Option<String> {
    use std::ffi::{c_char, c_int, c_void};
    extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            old: *mut c_void,
            old_length: *mut usize,
            new: *mut c_void,
            new_length: usize,
        ) -> c_int;
    }
    // A product version has some ten characters.
    let mut buffer = [0u8; 64];
    let mut length = buffer.len();
    // SAFETY: the name is a C string with its NUL. `old` points to `length` bytes that this
    // function owns, and sysctlbyname writes at most that many and stores the count in `length`.
    // `new` is null with a length of 0, so the call changes nothing in the system.
    let result = unsafe {
        sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let bytes = buffer.get(..length)?;
    String::from_utf8(bytes.to_vec()).ok()
}

/// No other target has `kern.osproductversion`.
#[cfg(not(target_os = "macos"))]
fn product_version() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(major: u32, minor: u32, patch: u32) -> MacosVersion {
        MacosVersion {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn a_product_version_parses() {
        assert_eq!(MacosVersion::parse("26.0"), Some(version(26, 0, 0)));
        assert_eq!(MacosVersion::parse("26.1"), Some(version(26, 1, 0)));
        assert_eq!(MacosVersion::parse("27.3"), Some(version(27, 3, 0)));
        assert_eq!(MacosVersion::parse("15.7.1"), Some(version(15, 7, 1)));
        assert_eq!(MacosVersion::parse("26"), Some(version(26, 0, 0)));
        // The text of sysctl can end with its NUL.
        assert_eq!(MacosVersion::parse("26.2\0"), Some(version(26, 2, 0)));
        assert_eq!(MacosVersion::parse(" 26.2\n"), Some(version(26, 2, 0)));
    }

    #[test]
    fn a_text_that_is_not_a_product_version_does_not_parse() {
        for text in [
            "",
            "\0",
            "26.",
            ".26",
            "26..1",
            "26.0.1.2",
            "26.a",
            "+26.0",
            "-26.0",
            "26 .0",
            "26.0 beta",
            "99999999999.0",
        ] {
            assert_eq!(MacosVersion::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_worker_starts_on_macos_26_0_or_later_only() {
        for (text, runs) in [
            ("15.7.1", false),
            ("25.0", false),
            ("25.9.9", false),
            ("26.0", true),
            ("26.1", true),
            ("27.3", true),
            ("30.0", true),
        ] {
            let parsed = MacosVersion::parse(text).unwrap();
            assert_eq!(parsed.runs_apple_worker(), runs, "{text}");
        }
    }

    #[test]
    fn this_process_reads_a_version_on_macos_only() {
        let read = current();
        if cfg!(target_os = "macos") {
            let read = read.expect("kern.osproductversion gives a version on macOS");
            assert!(read.major >= 11, "{read:?}");
        } else {
            assert_eq!(read, None);
        }
    }
}
