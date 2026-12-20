//! Tests of the recovery on a temporary directory (ADR 073): the names of the directory, the
//! session, the owner, the recovery file of an earlier build, and the end at a confirmed quit.
//! The tests of the autosave entries (ADR 089) are in `autosave::tests`.

use super::*;
use crate::project::{self, Clip, ProjectFile, Segment, Source};
use crate::time::{FrameCount, Pts, Rational, TickCount};
use file::{ReadRecoveryError, CURRENT_FILE_NAME};
use serde_json::{json, Value};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        for _ in 0..1000 {
            let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "quipclip-recovery-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("could not create test directory: {error}"),
            }
        }
        panic!("could not create a unique test directory")
    }

    /// The directory `recovery` inside the test directory. The recovery makes it.
    fn recovery(&self) -> PathBuf {
        self.path.join("recovery")
    }

    /// The path of the autosave entry `id`.
    fn entry(&self, id: &str) -> PathBuf {
        self.recovery().join(autosave::entry::entry_file_name(id))
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // A test can leave a directory with no write permission.
            set_mode(&self.recovery(), 0o755);
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

const A: &str = "00000000000000a1";

fn example_project() -> ProjectFile {
    ProjectFile {
        schema_version: 1,
        sources: vec![Source {
            id: "s1".to_owned(),
            path: "/clips/clip.mp4".to_owned(),
            rel_path: None,
            size: 100,
            mtime: 1_700_000_000,
            video_stream_index: 0,
            video_time_base: Rational::new(1, 90_000).unwrap(),
            video_start_pts: Some(Pts::new(0)),
            video_end_pts: Some(Pts::new(900_000)),
            video_duration_ticks: Some(TickCount::new(900_000).unwrap()),
            approximate_duration_seconds: Some(10.0),
            avg_frame_rate: Some(Rational::new(30, 1).unwrap()),
            r_frame_rate: Some(Rational::new(30, 1).unwrap()),
            reported_frame_count: Some(FrameCount::new(300).unwrap()),
            audio_stream_index: None,
            fingerprint: None,
        }],
        clips: vec![Clip {
            id: "c1".to_owned(),
            source_id: "s1".to_owned(),
        }],
        segments: vec![Segment {
            id: "g1".to_owned(),
            in_clip_id: "c1".to_owned(),
            in_pts: Pts::new(10),
            out_clip_id: "c1".to_owned(),
            out_pts: Pts::new(20),
            name: None,
        }],
    }
}

fn project_value() -> Value {
    serde_json::to_value(example_project()).unwrap()
}

/// A document that breaks a rule of a project file: the Out point is not after the In point.
fn refused_value() -> Value {
    let mut value = project_value();
    value["segments"][0]["outPts"] = json!("10");
    value
}

/// The work that the page sends to `write_autosave`, for a project with no file.
fn work(proposed_path: Option<&str>, project: Value) -> Value {
    json!({
        "file": null,
        "fileRevision": null,
        "proposedPath": proposed_path,
        "saved": false,
        "project": project
    })
}

/// Writes the autosave entry `id` with the example document, with the number to keep 20.
fn write_entry(recovery: &Recovery, token: &str, id: &str) -> ChangeAnswer {
    recovery.write_autosave(token, id, &json!(20), work(None, project_value()))
}

fn session_token(recovery: &Recovery) -> String {
    recovery.start().token
}

// The names of the directory.

#[test]
fn an_offer_id_has_exactly_sixteen_lowercase_hexadecimal_digits() {
    assert!(file::is_offer_id("0123456789abcdef"));
    for id in [
        "",
        "0123456789abcde",
        "0123456789abcdef0",
        "0123456789ABCDEF",
        "0123456789abcdeg",
        "../../etc/passwd",
        "0123456789abcde/",
        "0123456789abcd.f",
        " 123456789abcdef",
    ] {
        assert!(!file::is_offer_id(id), "{id:?}");
    }
    assert_eq!(
        file::offer_id_of_file_name("offer-0123456789abcdef.json"),
        Some("0123456789abcdef")
    );
    for name in [
        "offer-0123456789ABCDEF.json",
        "offer-0123456789abcdef.json.bak",
        "offer-0123456789abcdef",
        "xoffer-0123456789abcdef.json",
        "offer-.json",
    ] {
        assert_eq!(file::offer_id_of_file_name(name), None, "{name}");
    }
}

#[test]
fn a_temporary_file_of_a_write_has_one_exact_name_form() {
    for name in [
        ".current.json.tmp-1-0",
        ".current.json.tmp-4021-77",
        ".current.json.tmp-0-0",
        ".current.json.tmp-4294967295-18446744073709551615",
    ] {
        assert!(file::is_current_temporary_name(name), "{name}");
    }
    for name in [
        ".current.json.tmp-",
        ".current.json.tmp-12",
        ".current.json.tmp-12-",
        ".current.json.tmp--3",
        ".current.json.tmp-12-34-5",
        ".current.json.tmp-12-3x",
        ".current.json.tmp-+1-2",
        // Leading zeros and numbers out of range are not the form of the writer.
        ".current.json.tmp-01-00",
        ".current.json.tmp-01-0",
        ".current.json.tmp-1-00",
        ".current.json.tmp-1-01",
        ".current.json.tmp-4294967296-1",
        ".current.json.tmp-1-18446744073709551616",
        ".current.json.tmp- 1-2",
        "current.json.tmp-1-2",
        ".settings.json.tmp-1-2",
        ".offer-0123456789abcdef.json.tmp-1-2",
    ] {
        assert!(!file::is_current_temporary_name(name), "{name}");
    }
    // The form is the form of the writer that an earlier build used for `current.json`: a
    // write that a test stops leaves its name.
    let directory = TestDirectory::new();
    fs::create_dir_all(directory.recovery()).unwrap();
    let path = directory.recovery().join(CURRENT_FILE_NAME);
    let mut seen = None;
    let written = crate::fsutil::write_bytes_atomically_unless(&path, b"{}", || {
        seen = fs::read_dir(directory.recovery())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_str().unwrap().to_owned())
            .next();
        true
    })
    .unwrap();
    assert!(!written);
    let seen = seen.expect("the temporary file exists before the rename");
    assert!(file::is_current_temporary_name(&seen), "{seen}");
    // The stopped write removed its temporary file and made no `current.json`.
    assert_eq!(fs::read_dir(directory.recovery()).unwrap().count(), 0);
}

#[test]
fn a_token_is_a_canonical_decimal_number() {
    assert_eq!(parse_token("1"), Some(1));
    assert_eq!(parse_token("18446744073709551615"), Some(u64::MAX));
    assert_eq!(parse_token("0"), Some(0));
    for text in [
        "",
        " 1",
        "1 ",
        "+1",
        "-1",
        "01",
        "00",
        "007",
        "1.0",
        "0x1",
        "18446744073709551616",
    ] {
        assert_eq!(parse_token(text), None, "{text:?}");
    }
}

// The session.

#[test]
fn each_page_load_gives_a_new_token_that_does_not_repeat() {
    let recovery = Recovery::new(None);
    let mut seen = std::collections::HashSet::new();
    let first = session_token(&recovery);
    assert_eq!(
        session_token(&recovery),
        first,
        "start_recovery reads the session"
    );
    seen.insert(first);
    for _ in 0..100 {
        recovery.start_session();
        assert!(seen.insert(session_token(&recovery)));
    }
}

#[test]
fn a_token_with_a_leading_zero_is_a_stale_token() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    assert_eq!(token, "1");
    let answer = write_entry(&recovery, "01", A);
    assert_eq!(answer.status, RecoveryStatus::StaleSession);
    assert!(!directory.recovery().exists());
    write_entry(&recovery, &token, A);
    assert_eq!(
        recovery.end_discarding(Some("01"), &[A.to_owned()]),
        EndOutcome::NotTheSession
    );
    assert!(directory.entry(A).is_file());
}

// The owner.

#[test]
fn the_owner_keeps_one_handle_and_never_removes_the_lock_file() {
    let directory = TestDirectory::new();
    let recovery = Recovery::new(Some(directory.recovery()));
    let token = session_token(&recovery);
    assert!(recovery.list_autosaves(&token).owner);
    assert!(recovery.lock_commands().owner.is_some());
    assert!(recovery.remove_autosave(&token, A).owner);
    assert!(directory.recovery().join(OWNER_LOCK_FILE_NAME).is_file());
}

#[test]
fn a_data_directory_that_cannot_be_made_is_not_the_owner() {
    let directory = TestDirectory::new();
    // A file stands where the directory `recovery` would be.
    fs::write(directory.recovery(), b"").unwrap();
    let recovery = Recovery::new(Some(directory.recovery()));
    let token = session_token(&recovery);
    let answer = write_entry(&recovery, &token, A);
    assert!(!answer.owner);
    assert_eq!(answer.status, RecoveryStatus::NotOwner);
    assert_eq!(answer.current, CurrentFile::NotKnown);
    assert!(directory.recovery().is_file());
}

// The recovery file of an earlier build, which an entry of version 1 is.

#[test]
fn a_recovery_file_is_read_with_its_version_and_its_shape() {
    let valid: Value = serde_json::from_slice(
        &file::encode(None, project_value(), PROJECT_FILE_MAX_BYTES).unwrap(),
    )
    .unwrap();
    let decode = |value: &Value| file::decode_value(value.clone());
    assert!(decode(&valid).is_ok());

    for version in [json!(2), json!(0), json!("1"), json!(1.5), json!(null)] {
        let mut value = valid.clone();
        value["recoveryVersion"] = version.clone();
        assert!(
            matches!(decode(&value), Err(InvalidRecoveryFile::Version)),
            "{version}"
        );
    }
    let mut value = valid.clone();
    value.as_object_mut().unwrap().remove("recoveryVersion");
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Version)));

    for project_path in [json!(5), json!(["a"]), json!({})] {
        let mut value = valid.clone();
        value["projectPath"] = project_path.clone();
        assert!(
            matches!(decode(&value), Err(InvalidRecoveryFile::Shape)),
            "{project_path}"
        );
    }
    let mut value = valid.clone();
    value.as_object_mut().unwrap().remove("projectPath");
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    let mut value = valid.clone();
    value.as_object_mut().unwrap().remove("project");
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    let mut value = valid.clone();
    value["extra"] = json!(true);
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    let mut value = valid.clone();
    value["project"]["sources"][0]["relPath"] = json!("clip.mp4");
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    assert!(matches!(
        decode(&json!([1])),
        Err(InvalidRecoveryFile::Shape)
    ));

    // The document has the rules of a project file.
    let mut value = valid.clone();
    value["project"] = refused_value();
    assert!(matches!(
        decode(&value),
        Err(InvalidRecoveryFile::Document(_))
    ));
    let mut value = valid;
    value["project"]["schemaVersion"] = json!(2);
    assert!(matches!(
        decode(&value),
        Err(InvalidRecoveryFile::Document(
            project::ProjectFileError::FutureSchemaVersion { .. }
        ))
    ));
}

#[test]
fn a_read_accepts_the_limit_of_a_project_file_and_sixty_four_kibibytes() {
    let directory = TestDirectory::new();
    fs::create_dir_all(directory.recovery()).unwrap();
    let path = directory.recovery().join("probe.json");
    let bytes = file::encode(None, project_value(), PROJECT_FILE_MAX_BYTES).unwrap();
    let project_limit = 100;
    let limit = file::read_limit(project_limit);
    assert_eq!(limit, 100 + 64 * 1024);
    // White space after the object pads the file to exactly the limit, which a read accepts.
    let mut padded = bytes.clone();
    padded.resize(usize::try_from(limit).unwrap(), b' ');
    fs::write(&path, &padded).unwrap();
    assert!(autosave::entry::read(&path, project_limit).is_ok());
    padded.push(b' ');
    fs::write(&path, &padded).unwrap();
    assert!(matches!(
        autosave::entry::read(&path, project_limit),
        Err(ReadRecoveryError::Invalid(InvalidRecoveryFile::TooLarge))
    ));
}

#[test]
fn a_document_that_a_save_accepts_is_never_refused() {
    let directory = TestDirectory::new();
    let root = fs::canonicalize(&directory.path).unwrap();
    // A source next to the project file, so a save writes a `relPath` and a longer file.
    let mut document = example_project();
    document.sources[0].path = root.join("clip.mp4").to_str().unwrap().to_owned();
    let save_path = root.join("cut.qcproj");
    let saved = project::save_within(&save_path, &document, PROJECT_FILE_MAX_BYTES).unwrap();
    assert!(saved.sources[0].rel_path.is_some());
    let length = fs::metadata(&save_path).unwrap().len();
    // The smallest limit that the save accepts.
    assert!(project::save_within(&save_path, &document, length).is_ok());
    assert!(project::save_within(&save_path, &document, length - 1).is_err());

    let recovery = Recovery::with_project_limit(Some(directory.recovery()), length);
    let token = session_token(&recovery);
    let value = serde_json::to_value(&document).unwrap();
    let keep = json!(20);
    assert_eq!(
        recovery
            .write_autosave(
                &token,
                A,
                &keep,
                work(Some(save_path.to_str().unwrap()), value.clone())
            )
            .status,
        RecoveryStatus::Done
    );
    // The document of the save, with its `relPath`, is accepted too.
    let saved_value = serde_json::to_value(&saved).unwrap();
    assert_eq!(
        recovery
            .write_autosave(&token, A, &keep, work(None, saved_value))
            .status,
        RecoveryStatus::Done
    );

    // The measure is that of a save: the readable form of the document with no `relPath`.
    let measure = crate::fsutil::to_pretty_json_line(&document).unwrap().len() as u64;
    let tight = Recovery::with_project_limit(Some(directory.path.join("tight")), measure - 1);
    let tight_token = session_token(&tight);
    let answer = tight.write_autosave(&tight_token, A, &keep, work(None, value));
    assert_eq!(answer.status, RecoveryStatus::Refused);
    assert_eq!(
        answer.error.unwrap().project.unwrap().code,
        crate::commands::project::ProjectCommandErrorCode::TooLarge
    );
}

#[test]
fn the_answers_serialize_in_camel_case_with_no_empty_error() {
    let value = serde_json::to_value(ChangeAnswer::done(CurrentFile::NotKnown)).unwrap();
    assert_eq!(
        value,
        json!({ "owner": true, "status": "done", "current": "notKnown" })
    );
    let value =
        serde_json::to_value(ChangeAnswer::closed(false, RecoveryStatus::StaleSession)).unwrap();
    assert_eq!(value["status"], "staleSession");
    let value = serde_json::to_value(ChangeAnswer::execution_failed()).unwrap();
    assert_eq!(value["error"], json!({ "code": "commandExecutionFailed" }));
    assert_eq!(
        serde_json::to_value(StartAnswer {
            token: "7".to_owned()
        })
        .unwrap(),
        json!({ "token": "7" })
    );
}

// The end of the recovery at a confirmed quit.

#[test]
fn the_end_waits_for_a_command_that_runs_for_its_budget_at_most() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    write_entry(&recovery, &token, A);

    // A command that holds the lock for longer than the budget.
    let (held_sender, held) = std::sync::mpsc::channel();
    let (release, release_receiver) = std::sync::mpsc::channel::<()>();
    let holder = {
        let recovery = Arc::clone(&recovery);
        std::thread::spawn(move || {
            let _guard = recovery.lock_commands();
            held_sender.send(()).unwrap();
            let _ = release_receiver.recv();
        })
    };
    held.recv().unwrap();

    let started = Instant::now();
    // The worker sees the deadline before the lock, and the caller stops to wait at the same
    // deadline, so either answer can come first.
    let outcome = recovery.end_discarding(Some(&token), &[A.to_owned()]);
    assert!(
        matches!(outcome, EndOutcome::CommandStillRan | EndOutcome::TimedOut),
        "{outcome:?}"
    );
    let elapsed = started.elapsed();
    assert!(elapsed >= END_BUDGET, "took {elapsed:?}");
    assert!(
        elapsed < END_BUDGET + Duration::from_millis(500),
        "took {elapsed:?}"
    );
    release.send(()).unwrap();
    holder.join().unwrap();

    // The recovery ended at once, also with no removal: a later command changes nothing.
    assert!(directory.entry(A).is_file());
    assert_eq!(
        recovery.remove_autosave(&token, A).status,
        RecoveryStatus::StaleSession
    );
    assert!(directory.entry(A).is_file());
}

#[test]
fn the_end_removes_the_entry_when_the_command_that_runs_ends_in_time() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    write_entry(&recovery, &token, A);

    let (held_sender, held) = std::sync::mpsc::channel();
    let holder = {
        let recovery = Arc::clone(&recovery);
        std::thread::spawn(move || {
            let _guard = recovery.lock_commands();
            held_sender.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        })
    };
    held.recv().unwrap();
    assert_eq!(
        recovery.end_with(
            Some(&token),
            &[A.to_owned()],
            Duration::from_secs(1),
            remove_if_present
        ),
        EndOutcome::Removed
    );
    holder.join().unwrap();
    assert!(!directory.entry(A).exists());
}

#[test]
fn a_removal_that_blocks_does_not_hold_the_end_past_its_budget() {
    fn blocking_remove(_: &Path) -> io::Result<()> {
        std::thread::sleep(Duration::from_secs(3));
        Ok(())
    }
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    write_entry(&recovery, &token, A);

    let started = Instant::now();
    let outcome = recovery.end_with(Some(&token), &[A.to_owned()], END_BUDGET, blocking_remove);
    let elapsed = started.elapsed();
    assert_eq!(outcome, EndOutcome::TimedOut);
    assert!(elapsed >= END_BUDGET, "took {elapsed:?}");
    assert!(
        elapsed < END_BUDGET + Duration::from_millis(500),
        "took {elapsed:?}"
    );
    // The recovery ended at once on the thread of the caller.
    assert!(recovery.ended.load(Ordering::SeqCst));
}

#[test]
fn the_end_tests_the_deadline_before_each_removal_and_before_the_lock() {
    fn refused_remove(_: &Path) -> io::Result<()> {
        panic!("no removal starts after the deadline");
    }
    let past = Instant::now();
    std::thread::sleep(Duration::from_millis(2));
    assert!(!remove_until(Path::new("unused"), past, refused_remove));

    let recovery = Recovery::new(None);
    assert!(recovery.lock_commands_until(past).is_none());
    assert_eq!(
        recovery.remove_at_end(&[A.to_owned()], past, refused_remove),
        EndOutcome::CommandStillRan
    );
}
