//! The Apple worker, seen from the main process (ADR 085, "The engines" and "The workers").
//!
//! The engine `appleSpeech` runs in the Apple worker, the Swift program `quipclip-speech-apple`
//! that `build.rs` compiles from `src-tauri/speech-apple/`. This module holds what the main
//! process needs before a recognition: [`version`] reads the version of macOS, because QuipClip
//! starts the worker only on macOS 26.0 or later; [`worker_path`] finds the worker;
//! [`probe`] reads the probe line of the worker; and [`service`] runs one probe at a time and
//! keeps the last result.
//!
//! The module compiles on each target, so that its tests run on each target. On a target other
//! than macOS, QuipClip starts neither the worker nor a probe ([`SUPPORTED`]).

pub mod probe;
pub mod service;
pub mod version;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// True on the target that has the engine `appleSpeech`: macOS only. Windows recognizes speech too
/// ([`crate::speech::SUPPORTED`]), but only with `funAsrNano` (ADR 092). There,
/// `speech_engine_status` says that `appleSpeech` is not available, with the reason
/// `unsupportedTarget`, and a recognition with it is refused with `engineUnavailable`.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// The name of the Apple worker in `Contents/MacOS/` of the bundle. `tauri.macos.conf.json` lists
/// `binaries/quipclip-speech-apple` in `bundle.externalBin`, and the bundler removes the target
/// triple from the name.
pub const WORKER_NAME: &str = "quipclip-speech-apple";

/// The package directory of this build, for the fallback of a debug build ([`worker_path`]).
/// A release build has no fallback, so its executable does not hold the path of the build.
#[cfg(debug_assertions)]
const DEBUG_PACKAGE_DIR: Option<&str> = Some(env!("CARGO_MANIFEST_DIR"));
#[cfg(not(debug_assertions))]
const DEBUG_PACKAGE_DIR: Option<&str> = None;

/// The target triple of this build, which `build.rs` puts in the name of the worker that it
/// writes.
const TARGET_TRIPLE: &str = env!("QUIPCLIP_TARGET_TRIPLE");

/// The place of the Apple worker.
///
/// A bundle has the worker beside the main executable, in `Contents/MacOS/`. tauri-build also
/// copies it beside the executable of a dev build, into the profile directory of the cargo build
/// directory. When `build.build-dir` of cargo is set, that directory is not the directory of the
/// executable, so a debug build also looks at the file that `build.rs` writes:
/// `<package>/binaries/quipclip-speech-apple-<target triple>`. A release build never looks there.
///
/// # Errors
///
/// [`io::ErrorKind::NotFound`] when no file is at any place that this build looks at. The error
/// of the system, with the path, when the path of the executable or a place cannot be read, so
/// that such an error does not look like a missing worker (ADR 011).
pub fn worker_path() -> io::Result<PathBuf> {
    let executable = std::env::current_exe().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("the path of the executable cannot be read: {error}"),
        )
    })?;
    find_worker(&executable, DEBUG_PACKAGE_DIR.map(Path::new), TARGET_TRIPLE)
}

/// The first place of [`worker_candidates`] that holds a file. A place with no entry, or with
/// an entry that is not a file, such as a directory, is skipped. Any other error stops the search.
fn find_worker(
    executable: &Path,
    debug_package: Option<&Path>,
    target_triple: &str,
) -> io::Result<PathBuf> {
    for candidate in worker_candidates(executable, debug_package, target_triple) {
        match fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => return Ok(candidate),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("{}: {error}", candidate.display()),
                ))
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "the Apple worker is not beside the executable",
    ))
}

/// The places of the worker, in the order in which [`worker_path`] tries them: beside
/// `executable`, and then, when `debug_package` is given, the file that `build.rs` writes in that
/// package directory for `target_triple`.
fn worker_candidates(
    executable: &Path,
    debug_package: Option<&Path>,
    target_triple: &str,
) -> Vec<PathBuf> {
    let mut candidates = Vec::with_capacity(2);
    if let Some(directory) = executable.parent() {
        candidates.push(directory.join(WORKER_NAME));
    }
    if let Some(package) = debug_package {
        candidates.push(
            package
                .join("binaries")
                .join(format!("{WORKER_NAME}-{target_triple}")),
        );
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_looks_beside_the_executable_only() {
        let executable = Path::new("QuipClip.app")
            .join("Contents")
            .join("MacOS")
            .join("quipclip");
        assert_eq!(
            worker_candidates(&executable, None, "aarch64-apple-darwin"),
            vec![Path::new("QuipClip.app")
                .join("Contents")
                .join("MacOS")
                .join("quipclip-speech-apple")]
        );
    }

    #[test]
    fn a_debug_build_also_looks_at_the_file_of_build_rs() {
        let executable = Path::new("target").join("debug").join("quipclip");
        let package = Path::new("src-tauri");
        assert_eq!(
            worker_candidates(&executable, Some(package), "aarch64-apple-darwin"),
            vec![
                Path::new("target")
                    .join("debug")
                    .join("quipclip-speech-apple"),
                package
                    .join("binaries")
                    .join("quipclip-speech-apple-aarch64-apple-darwin"),
            ]
        );
    }

    #[test]
    fn the_fallback_belongs_to_a_debug_build_and_names_the_package_of_this_build() {
        // A debug build has the fallback, and it is the package directory that build.rs writes
        // into. A release build, also `cargo test --release`, has none.
        if cfg!(debug_assertions) {
            assert_eq!(
                DEBUG_PACKAGE_DIR.map(Path::new),
                Some(Path::new(env!("CARGO_MANIFEST_DIR")))
            );
        } else {
            assert_eq!(DEBUG_PACKAGE_DIR, None);
        }
        assert!(!TARGET_TRIPLE.is_empty());
        // build.rs writes the worker under the name that tauri-build reads, with the triple of
        // the target that cargo builds.
        assert_eq!(TARGET_TRIPLE, env!("TAURI_ENV_TARGET_TRIPLE"));
    }

    #[test]
    fn a_file_at_the_fallback_is_found_and_a_missing_one_is_not() {
        let directory = crate::flv::test_support::TestDirectory::new();
        let executable = directory.path.join("bin").join("quipclip");
        let package = directory.path.join("package");
        let triple = "x86_64-apple-darwin";
        let missing = find_worker(&executable, Some(&package), triple).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            missing.to_string(),
            "the Apple worker is not beside the executable"
        );

        std::fs::create_dir_all(package.join("binaries")).unwrap();
        let fallback = package
            .join("binaries")
            .join("quipclip-speech-apple-x86_64-apple-darwin");
        std::fs::write(&fallback, b"worker").unwrap();
        assert_eq!(
            find_worker(&executable, Some(&package), triple).unwrap(),
            fallback
        );
        // A release build has no fallback.
        assert_eq!(
            find_worker(&executable, None, triple).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        // A directory with the name of the worker is not the worker.
        std::fs::create_dir_all(directory.path.join("bin").join("quipclip-speech-apple")).unwrap();
        assert_eq!(
            find_worker(&executable, Some(&package), triple).unwrap(),
            fallback
        );
    }

    // Unix only: Windows reports a path through a file as a path that is not found.
    #[cfg(unix)]
    #[test]
    fn a_place_that_cannot_be_read_gives_its_error_and_not_a_missing_worker() {
        // The directory of the executable is a file, so the system cannot look into it.
        let directory = crate::flv::test_support::TestDirectory::new();
        let not_a_directory = directory.path.join("bin");
        std::fs::write(&not_a_directory, b"a file").unwrap();
        let executable = not_a_directory.join("quipclip");
        let error = find_worker(&executable, None, "aarch64-apple-darwin").unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::NotFound, "{error}");
        // The error names the place, and keeps the text of the system.
        let place = not_a_directory.join(WORKER_NAME);
        assert!(
            error
                .to_string()
                .starts_with(&format!("{}: ", place.display())),
            "{error}"
        );
        assert!(
            error.to_string().len() > format!("{}: ", place.display()).len(),
            "{error}"
        );
    }

    #[test]
    fn a_file_beside_the_executable_comes_first() {
        let directory = crate::flv::test_support::TestDirectory::new();
        let executable = directory.path.join("bin").join("quipclip");
        let package = directory.path.join("package");
        std::fs::create_dir_all(package.join("binaries")).unwrap();
        std::fs::write(
            package
                .join("binaries")
                .join("quipclip-speech-apple-aarch64-apple-darwin"),
            b"worker",
        )
        .unwrap();
        std::fs::create_dir_all(directory.path.join("bin")).unwrap();
        let beside = directory.path.join("bin").join("quipclip-speech-apple");
        std::fs::write(&beside, b"worker").unwrap();
        assert_eq!(
            find_worker(&executable, Some(&package), "aarch64-apple-darwin").unwrap(),
            beside
        );
    }
}
