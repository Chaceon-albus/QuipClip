//! Tests of the autosave entries on a temporary directory (ADR 089).
//!
//! The check of the files of the sources for `match_source_autosaves` runs in the command layer,
//! so its tests with real files are in `commands::recovery`. These tests give the plan of the
//! match its verdicts.

use super::entry::{self, EncodedEntry};
use super::*;
use crate::project::{Clip, Segment, Source, PROJECT_FILE_MAX_BYTES};
use crate::recovery::file::{InvalidRecoveryFile, OWNER_LOCK_FILE_NAME};
use crate::recovery::{EndOutcome, END_BUDGET};
use crate::time::{FrameCount, Pts, Rational, TickCount};
use serde_json::{json, Value};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        for _ in 0..1000 {
            let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "quipclip-autosave-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                // The canonical path, as a project file path of the page is canonical.
                Ok(()) => {
                    return Self {
                        path: fs::canonicalize(&path).unwrap(),
                    }
                }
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

    fn entry(&self, id: &str) -> PathBuf {
        self.recovery().join(entry::entry_file_name(id))
    }

    fn offer(&self, id: &str) -> PathBuf {
        self.recovery().join(file::offer_file_name(id))
    }

    fn current(&self) -> PathBuf {
        self.recovery().join(CURRENT_FILE_NAME)
    }

    /// A path in the test directory, outside the recovery directory, as text.
    fn text(&self, name: &str) -> String {
        self.path.join(name).to_str().unwrap().to_owned()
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
const B: &str = "00000000000000b2";
const C: &str = "00000000000000c3";
const D: &str = "00000000000000d4";
const E: &str = "00000000000000e5";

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

/// [`example_project`] with its one source at `path`.
fn project_with_source(path: &str) -> ProjectFile {
    let mut project = example_project();
    project.sources[0].path = path.to_owned();
    project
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

/// A revision of a project file: the SHA-256 digest of `abc`.
const REVISION: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// The work that the page sends to `write_autosave`, with the revision [`REVISION`] when it has
/// a project file.
fn work(file: Option<&str>, proposed_path: Option<&str>, saved: bool, project: Value) -> Value {
    revised_work(file, file.map(|_| REVISION), proposed_path, saved, project)
}

/// The work that the page sends to `write_autosave`.
fn revised_work(
    file: Option<&str>,
    file_revision: Option<&str>,
    proposed_path: Option<&str>,
    saved: bool,
    project: Value,
) -> Value {
    json!({
        "file": file,
        "fileRevision": file_revision,
        "proposedPath": proposed_path,
        "saved": saved,
        "project": project
    })
}

/// Work of a project with no file, with the example document.
fn plain_work() -> Value {
    work(None, None, false, project_value())
}

fn encoded(work: Value) -> EncodedEntry {
    entry::encode_work(work, PROJECT_FILE_MAX_BYTES).unwrap()
}

/// Writes the entry `id` with `work` and the time `milliseconds`, as an earlier write would
/// have.
fn put_entry(directory: &TestDirectory, id: &str, work: Value, milliseconds: u64) {
    fs::create_dir_all(directory.recovery()).unwrap();
    fs::write(directory.entry(id), encoded(work).bytes).unwrap();
    set_modified(&directory.entry(id), milliseconds);
}

/// Writes a recovery file of ADR 073 at `path`, as an earlier build would have.
fn put_recovery_file(path: &Path, project_path: Option<&str>, milliseconds: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = file::encode(project_path, project_value(), PROJECT_FILE_MAX_BYTES).unwrap();
    fs::write(path, bytes).unwrap();
    set_modified(path, milliseconds);
}

fn set_modified(path: &Path, milliseconds: u64) {
    set_time(path, UNIX_EPOCH + Duration::from_millis(milliseconds));
}

fn set_time(path: &Path, time: SystemTime) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

fn modified_ms(path: &Path) -> u64 {
    unix_millis(fs::metadata(path).unwrap().modified().unwrap())
}

/// The names of the files of the recovery directory, sorted, with no `owner.lock`.
fn file_names(directory: &TestDirectory) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory.recovery())
        .unwrap()
        .map(|item| item.unwrap().file_name().to_str().unwrap().to_owned())
        .filter(|name| name != OWNER_LOCK_FILE_NAME)
        .collect();
    names.sort();
    names
}

/// The identifiers of the entries of the recovery directory, sorted.
fn entry_ids(directory: &TestDirectory) -> Vec<String> {
    file_names(directory)
        .iter()
        .filter_map(|name| entry::entry_id_of_file_name(name).map(str::to_owned))
        .collect()
}

fn ids_of(entries: &[EntrySummary]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

fn checked_ids(entries: &[CheckedEntry]) -> Vec<&str> {
    entries
        .iter()
        .map(|entry| entry.summary.id.as_str())
        .collect()
}

fn session_token(recovery: &Recovery) -> String {
    recovery.start().token
}

fn new_recovery(directory: &TestDirectory) -> (Recovery, String) {
    let recovery = Recovery::new(Some(directory.recovery()));
    let token = session_token(&recovery);
    (recovery, token)
}

// The names of the directory.

#[test]
fn an_entry_has_one_exact_name_form() {
    assert!(entry::is_entry_id("0123456789abcdef"));
    for id in [
        "",
        "0123456789abcde",
        "0123456789abcdef0",
        "0123456789ABCDEF",
        "0123456789abcdeg",
        "../../etc/passwd",
        "0123456789abcde/",
        " 123456789abcdef",
    ] {
        assert!(!entry::is_entry_id(id), "{id:?}");
    }
    assert_eq!(
        entry::entry_file_name("0123456789abcdef"),
        "entry-0123456789abcdef.json"
    );
    assert_eq!(
        entry::entry_id_of_file_name("entry-0123456789abcdef.json"),
        Some("0123456789abcdef")
    );
    for name in [
        "entry-0123456789ABCDEF.json",
        "entry-0123456789abcdef.json.bak",
        "entry-0123456789abcdef",
        "xentry-0123456789abcdef.json",
        "offer-0123456789abcdef.json",
        "entry-.json",
    ] {
        assert_eq!(entry::entry_id_of_file_name(name), None, "{name}");
    }
}

#[test]
fn a_temporary_file_of_an_entry_has_one_exact_name_form() {
    for name in [
        ".entry-0123456789abcdef.json.tmp-1-0",
        ".entry-0123456789abcdef.json.tmp-4021-77",
        ".entry-0123456789abcdef.json.tmp-4294967295-18446744073709551615",
    ] {
        assert!(entry::is_entry_temporary_name(name), "{name}");
    }
    for name in [
        ".entry-0123456789abcdef.json.tmp-",
        ".entry-0123456789abcdef.json.tmp-12",
        ".entry-0123456789abcdef.json.tmp-01-2",
        ".entry-0123456789abcdef.json.tmp-1-2x",
        ".entry-0123456789abcdef.json.tmp-4294967296-1",
        ".entry-0123456789ABCDEF.json.tmp-1-2",
        ".entry-0123456789abcde.json.tmp-1-2",
        ".entry-0123456789abcdefg.json.tmp-1-2",
        "entry-0123456789abcdef.json.tmp-1-2",
        ".entry-0123456789abcdef.tmp-1-2",
        ".current.json.tmp-1-2",
        ".entry-",
        ".",
        "",
        // A name with a character of more than one byte where the cut falls.
        ".entry-0123456789abcdé.json.tmp-1-2",
    ] {
        assert!(!entry::is_entry_temporary_name(name), "{name}");
    }
    // The form is the form of the writer: a write that a test stops leaves its name.
    let directory = TestDirectory::new();
    fs::create_dir_all(directory.recovery()).unwrap();
    let mut seen = None;
    let written = crate::fsutil::write_bytes_atomically_unless(&directory.entry(A), b"{}", || {
        seen = fs::read_dir(directory.recovery())
            .unwrap()
            .map(|item| item.unwrap().file_name().to_str().unwrap().to_owned())
            .next();
        true
    })
    .unwrap();
    assert!(!written);
    let seen = seen.expect("the temporary file exists before the rename");
    assert!(entry::is_entry_temporary_name(&seen), "{seen}");
}

// The entry file.

#[test]
fn a_written_entry_reads_back_with_its_fields() {
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    let file = directory.text("Stream.qcproj");
    let mut value = project_value();
    // The page does not send it, and the backend drops one that comes.
    value["sources"][0]["relPath"] = json!("clips/clip.mp4");

    let answer = recovery.write_autosave(
        &token,
        A,
        &json!(20),
        revised_work(
            Some(&file),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            None,
            true,
            value,
        ),
    );
    assert_eq!(answer, ChangeAnswer::done(CurrentFile::Written));

    let bytes = fs::read(directory.entry(A)).unwrap();
    assert!(!bytes.contains(&b'\n'), "no indentation");
    let text = String::from_utf8(bytes.clone()).unwrap();
    let start = format!(
        r#"{{"recoveryVersion":2,"file":{},"fileRevision":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad","proposedPath":null,"saved":true,"project":{{"#,
        serde_json::to_string(&file).unwrap()
    );
    assert!(text.starts_with(&start), "{text}");
    assert!(!text.contains("relPath"));
    let content = entry::decode(&bytes).unwrap();
    assert_eq!(
        content,
        EntryContent {
            file: Some(file.clone()),
            file_revision: Some(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned()
            ),
            proposed_path: None,
            saved: true,
            project: example_project(),
        }
    );

    let answer = recovery.read_autosave(&token, A);
    assert!(answer.owner);
    assert_eq!(answer.status, RecoveryStatus::Done);
    assert_eq!(answer.error, None);
    let read = answer.entry.unwrap();
    assert_eq!(read.project, example_project());
    assert_eq!(read.candidates, vec![vec!["/clips/clip.mp4".to_owned()]]);
    assert_eq!(
        read.summary,
        EntrySummary {
            id: A.to_owned(),
            written_at_ms: modified_ms(&directory.entry(A)),
            file: Some(file),
            file_revision: Some(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned()
            ),
            proposed_path: None,
            saved: true,
            segment_count: 1,
            source_paths: vec!["/clips/clip.mp4".to_owned()],
        }
    );

    // A second write replaces the entry.
    let answer = recovery.write_autosave(
        &token,
        A,
        &json!(20),
        work(None, Some("/Cuts/Proposed.qcproj"), false, project_value()),
    );
    assert_eq!(answer, ChangeAnswer::done(CurrentFile::Written));
    let content = entry::read(&directory.entry(A), PROJECT_FILE_MAX_BYTES)
        .unwrap()
        .0;
    assert_eq!(content.file, None);
    assert_eq!(content.file_revision, None);
    assert_eq!(
        content.proposed_path.as_deref(),
        Some("/Cuts/Proposed.qcproj")
    );
    assert!(!content.saved);
    assert_eq!(entry_ids(&directory), [A]);
}

#[test]
fn a_recovery_file_of_adr_073_reads_as_an_entry() {
    let directory = TestDirectory::new();
    put_recovery_file(&directory.entry(A), Some("/Cuts/Old.qcproj"), 5_000);
    let (recovery, token) = new_recovery(&directory);

    let read = recovery.read_autosave(&token, A).entry.unwrap();
    assert_eq!(read.summary.file, None);
    assert_eq!(read.summary.file_revision, None);
    assert_eq!(
        read.summary.proposed_path.as_deref(),
        Some("/Cuts/Old.qcproj")
    );
    assert!(!read.summary.saved);
    assert_eq!(read.summary.written_at_ms, 5_000);
    assert_eq!(read.project, example_project());

    let bytes = file::encode(None, project_value(), PROJECT_FILE_MAX_BYTES).unwrap();
    let content = entry::decode(&bytes).unwrap();
    assert_eq!(content.proposed_path, None);
}

/// Fields `(file, fileRevision, saved)` that break a rule of an entry (ADR 089).
fn field_cases_that_break_a_rule() -> Vec<(Option<&'static str>, Option<String>, bool)> {
    let file = Some("/Cuts/Stream.qcproj");
    vec![
        // A revision with no file, and a file with no revision.
        (None, Some(REVISION.to_owned()), false),
        (file, None, false),
        (file, None, true),
        // A revision that is not a digest in lowercase hex.
        (file, Some("1-2".to_owned()), false),
        (file, Some(String::new()), false),
        (file, Some(REVISION.to_uppercase()), false),
        (file, Some(REVISION[1..].to_owned()), false),
        (file, Some(format!("{REVISION}0")), false),
        (file, Some(format!("{}g", &REVISION[1..])), false),
        // A saved entry with no file.
        (None, None, true),
    ]
}

#[test]
fn the_fields_of_an_entry_follow_one_rule_for_the_write_and_the_read() {
    let file = Some("/Cuts/Stream.qcproj");
    for (file, revision, saved) in [
        (None, None, false),
        (file, Some(REVISION), false),
        (file, Some(REVISION), true),
    ] {
        assert_eq!(entry::check_fields(file, revision, saved), Ok(()));
    }
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    for (file, revision, saved) in field_cases_that_break_a_rule() {
        let label = format!("{file:?} {revision:?} {saved}");
        assert!(
            entry::check_fields(file, revision.as_deref(), saved).is_err(),
            "{label}"
        );
        // The write refuses the work, and makes no entry.
        let answer = recovery.write_autosave(
            &token,
            A,
            &json!(20),
            revised_work(file, revision.as_deref(), None, saved, project_value()),
        );
        assert_eq!(answer.status, RecoveryStatus::Refused, "{label}");
        assert_eq!(answer.current, CurrentFile::NotKnown, "{label}");
        assert_eq!(
            answer.error.unwrap().project.unwrap().code,
            crate::commands::project::ProjectCommandErrorCode::InvalidJson,
            "{label}"
        );
        assert!(entry_ids(&directory).is_empty(), "{label}");

        // An entry with such fields, which an earlier build or another program wrote, is not
        // valid: the read fails, and the list removes it.
        let mut value: Value = serde_json::from_slice(&encoded(plain_work()).bytes).unwrap();
        value["file"] = json!(file);
        value["fileRevision"] = json!(revision);
        value["saved"] = json!(saved);
        fs::write(directory.entry(B), serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(
            recovery.read_autosave(&token, B).error.unwrap().code,
            RecoveryErrorCode::InvalidRecoveryFile,
            "{label}"
        );
        let list = recovery.list_autosaves(&token);
        assert!(list.complete, "{label}");
        assert!(list.entries.is_empty(), "{label}");
        assert!(!directory.entry(B).exists(), "{label}");
    }
}

#[test]
fn a_read_refuses_another_version_and_each_unknown_shape() {
    let valid: Value = serde_json::from_slice(
        &encoded(work(Some("/p.qcproj"), None, false, project_value())).bytes,
    )
    .unwrap();
    let decode = |value: &Value| entry::decode(&serde_json::to_vec(value).unwrap());
    assert!(decode(&valid).is_ok());

    for version in [json!(3), json!(0), json!("2"), json!(2.5), json!(null)] {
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

    for field in ["file", "fileRevision", "proposedPath", "saved", "project"] {
        let mut value = valid.clone();
        value.as_object_mut().unwrap().remove(field);
        assert!(
            matches!(decode(&value), Err(InvalidRecoveryFile::Shape)),
            "{field}"
        );
    }
    for (field, wrong) in [
        ("file", json!(5)),
        ("fileRevision", json!(5)),
        ("proposedPath", json!(["a"])),
        ("saved", json!("yes")),
        ("saved", json!(null)),
    ] {
        let mut value = valid.clone();
        value[field] = wrong.clone();
        assert!(
            matches!(decode(&value), Err(InvalidRecoveryFile::Shape)),
            "{field} {wrong}"
        );
    }
    let mut value = valid.clone();
    value["extra"] = json!(true);
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    // The fields of the work: a revision exactly with a file, in the form of a digest, and no
    // saved entry with no file.
    assert_eq!(
        decode(&valid).unwrap().file_revision.as_deref(),
        Some(REVISION)
    );
    for (file, revision, saved) in field_cases_that_break_a_rule() {
        let mut value = valid.clone();
        value["file"] = json!(file);
        value["fileRevision"] = json!(revision);
        value["saved"] = json!(saved);
        assert!(
            matches!(decode(&value), Err(InvalidRecoveryFile::Shape)),
            "{file:?} {revision:?} {saved}"
        );
    }
    // A field of version 1 is not a field of version 2.
    let mut value = valid.clone();
    value["projectPath"] = json!(null);
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    let mut value = valid.clone();
    value["project"]["sources"][0]["relPath"] = json!("clip.mp4");
    assert!(matches!(decode(&value), Err(InvalidRecoveryFile::Shape)));
    let mut value = valid;
    value["project"] = refused_value();
    assert!(matches!(
        decode(&value),
        Err(InvalidRecoveryFile::Document(_))
    ));
    assert!(matches!(
        entry::decode(b"[2]"),
        Err(InvalidRecoveryFile::Shape)
    ));
}

#[test]
fn an_entry_has_the_size_limit_of_a_recovery_file() {
    let measure = crate::fsutil::to_pretty_json_line(&example_project())
        .unwrap()
        .len() as u64;
    // The document fits the limit, and the paths make the whole entry larger than a read
    // accepts.
    let long = "a".repeat(usize::try_from(file::READ_MARGIN_BYTES).unwrap());
    assert!(matches!(
        entry::encode_work(
            work(Some(&long), Some(&long), false, project_value()),
            measure
        ),
        Err(ProjectFileError::TooLarge { .. })
    ));
    assert!(matches!(
        entry::encode_work(plain_work(), measure - 1),
        Err(ProjectFileError::TooLarge { .. })
    ));
    assert!(entry::encode_work(plain_work(), measure).is_ok());
}

// The identifier from the page.

#[test]
fn an_id_from_the_page_is_checked_before_a_path_is_made() {
    let directory = TestDirectory::new();
    fs::create_dir_all(directory.recovery()).unwrap();
    // A file that a path made from a bad id could name.
    let outside = directory.path.join("entry-x.json");
    fs::write(&outside, encoded(plain_work()).bytes).unwrap();
    let (recovery, token) = new_recovery(&directory);
    for id in [
        "../entry-x",
        "0123456789ABCDEF",
        "",
        "0123456789abcdef/../../x",
    ] {
        let write = recovery.write_autosave(&token, id, &json!(20), plain_work());
        assert_eq!(write.status, RecoveryStatus::Failed, "{id}");
        assert_eq!(write.current, CurrentFile::NotKnown);
        assert_eq!(write.error.unwrap().code, RecoveryErrorCode::InvalidEntryId);
        let remove = recovery.remove_autosave(&token, id);
        assert_eq!(remove.status, RecoveryStatus::Failed, "{id}");
        assert_eq!(
            remove.error.unwrap().code,
            RecoveryErrorCode::InvalidEntryId
        );
        let read = recovery.read_autosave(&token, id);
        assert_eq!(read.status, RecoveryStatus::Failed, "{id}");
        assert_eq!(read.error.unwrap().code, RecoveryErrorCode::InvalidEntryId);
    }
    assert!(outside.is_file());
    assert!(file_names(&directory).is_empty());
}

// The session and the owner.

#[test]
fn a_command_with_another_token_changes_nothing() {
    let directory = TestDirectory::new();
    put_recovery_file(&directory.offer(A), None, 1_000);
    let recovery = Recovery::new(Some(directory.recovery()));
    let old = session_token(&recovery);
    recovery.start_session();

    for stale in ["", "abc", "0", "01", &old] {
        let answer = recovery.write_autosave(stale, B, &json!(20), plain_work());
        assert_eq!(
            answer,
            ChangeAnswer::closed(false, RecoveryStatus::StaleSession)
        );
        assert_eq!(answer.current, CurrentFile::NotKnown);
        assert_eq!(
            recovery.remove_autosave(stale, A).status,
            RecoveryStatus::StaleSession
        );
        assert_eq!(
            recovery.list_autosaves(stale),
            AutosaveListAnswer::closed(false, RecoveryStatus::StaleSession)
        );
        assert_eq!(
            recovery.read_autosave(stale, A).status,
            RecoveryStatus::StaleSession
        );
        assert_eq!(
            recovery
                .plan_source_match(stale, &["/clips/clip.mp4".to_owned()])
                .finish(|_| true),
            EntriesAnswer::closed(false, RecoveryStatus::StaleSession)
        );
        assert_eq!(
            recovery.find_project_autosave(stale, "/p.qcproj"),
            EntriesAnswer::closed(false, RecoveryStatus::StaleSession)
        );
    }
    // No step touched the directory: the offer is still an offer.
    assert_eq!(file_names(&directory), [file::offer_file_name(A)]);
}

#[test]
fn a_second_process_is_not_the_owner_and_changes_nothing() {
    let directory = TestDirectory::new();
    let (first, first_token) = new_recovery(&directory);
    assert!(first.list_autosaves(&first_token).owner);
    put_recovery_file(&directory.offer(A), None, 1_000);
    let before = file_names(&directory);

    // The second state on the same directory stands for a second process.
    let (second, token) = new_recovery(&directory);
    assert_eq!(
        second.write_autosave(&token, B, &json!(20), plain_work()),
        ChangeAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        second.remove_autosave(&token, A),
        ChangeAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        second.list_autosaves(&token),
        AutosaveListAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        second.read_autosave(&token, A),
        AutosaveReadAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        second
            .plan_source_match(&token, &["/clips/clip.mp4".to_owned()])
            .finish(|_| true),
        EntriesAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        second.find_project_autosave(&token, "/p.qcproj"),
        EntriesAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    // No migration and no write: the offer is still an offer.
    assert_eq!(file_names(&directory), before);

    // The first process ends, and the second becomes the owner with its next command.
    drop(first);
    let list = second.list_autosaves(&token);
    assert!(list.owner);
    assert!(list.complete);
    assert_eq!(ids_of(&list.entries), [A]);
}

#[test]
fn a_process_with_no_data_directory_is_not_the_owner() {
    let recovery = Recovery::new(None);
    let token = session_token(&recovery);
    assert_eq!(
        recovery.write_autosave(&token, A, &json!(20), plain_work()),
        ChangeAnswer::closed(false, RecoveryStatus::NotOwner)
    );
    assert_eq!(
        recovery.list_autosaves(&token),
        AutosaveListAnswer::closed(false, RecoveryStatus::NotOwner)
    );
}

// The migration of the files of ADR 073.

#[test]
fn the_files_of_adr_073_become_entries_at_the_first_command() {
    let directory = TestDirectory::new();
    // `entry-B` exists, so the offer `B` gets a new identifier.
    put_recovery_file(&directory.offer(A), Some("/a.qcproj"), 1_000);
    put_recovery_file(&directory.offer(B), Some("/b.qcproj"), 2_000);
    put_entry(
        &directory,
        B,
        work(None, Some("/entry.qcproj"), false, project_value()),
        3_000,
    );
    put_recovery_file(&directory.current(), Some("/current.qcproj"), 4_000);
    let (recovery, token) = new_recovery(&directory);

    let list = recovery.list_autosaves(&token);
    assert_eq!(list.status, RecoveryStatus::Done);
    assert!(list.complete);
    assert_eq!(list.entries.len(), 4);
    assert!(!directory.current().exists());
    assert!(file_names(&directory)
        .iter()
        .all(|name| entry::entry_id_of_file_name(name).is_some()));

    // The offer `A` keeps its identifier, and the rename keeps its time.
    let a = list.entries.iter().find(|entry| entry.id == A).unwrap();
    assert_eq!(a.proposed_path.as_deref(), Some("/a.qcproj"));
    assert_eq!(a.written_at_ms, 1_000);
    // The entry `B` stays as it was.
    let b = list.entries.iter().find(|entry| entry.id == B).unwrap();
    assert_eq!(b.proposed_path.as_deref(), Some("/entry.qcproj"));
    // The offer `B` and `current.json` got new identifiers, and kept their times.
    let moved = |path: &str| {
        list.entries
            .iter()
            .find(|entry| entry.proposed_path.as_deref() == Some(path))
            .unwrap()
    };
    let offer_b = moved("/b.qcproj");
    assert!(entry::is_entry_id(&offer_b.id));
    assert_ne!(offer_b.id, B);
    assert_eq!(offer_b.written_at_ms, 2_000);
    let current = moved("/current.qcproj");
    assert!(entry::is_entry_id(&current.id));
    assert_eq!(current.written_at_ms, 4_000);
    assert_eq!(
        ids_of(&list.entries),
        [current.id.as_str(), B, offer_b.id.as_str(), A]
    );
}

#[test]
fn each_autosave_command_migrates_and_no_command_of_adr_073_does() {
    let commands: [(&str, fn(&Recovery, &str)); 6] = [
        ("list", |recovery, token| {
            recovery.list_autosaves(token);
        }),
        ("write", |recovery, token| {
            recovery.write_autosave(token, E, &json!(20), plain_work());
        }),
        ("remove", |recovery, token| {
            recovery.remove_autosave(token, E);
        }),
        ("read", |recovery, token| {
            recovery.read_autosave(token, E);
        }),
        ("match", |recovery, token| {
            recovery.plan_source_match(token, &[]);
        }),
        ("find", |recovery, token| {
            recovery.find_project_autosave(token, "/p.qcproj");
        }),
    ];
    for (name, command) in commands {
        let directory = TestDirectory::new();
        put_recovery_file(&directory.offer(A), None, 1_000);
        put_recovery_file(&directory.current(), None, 2_000);
        let (recovery, token) = new_recovery(&directory);
        command(&recovery, &token);
        assert!(!directory.offer(A).exists(), "{name}");
        assert!(directory.entry(A).is_file(), "{name}");
        assert!(!directory.current().exists(), "{name}");
        assert!(entry_ids(&directory).len() >= 2, "{name}");
    }

    // The list of ADR 073 renames `current.json` of another session to an offer, as before, and
    // it makes no entry.
    let directory = TestDirectory::new();
    put_recovery_file(&directory.offer(A), None, 1_000);
    put_recovery_file(&directory.current(), None, 2_000);
    let (recovery, token) = new_recovery(&directory);
    assert_eq!(recovery.list_offers(&token).offers.len(), 2);
    assert!(entry_ids(&directory).is_empty());
    assert!(directory.offer(A).is_file());
}

#[test]
fn a_current_file_of_this_session_becomes_an_entry_too() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    // The page of ADR 073 wrote `current.json` with this token.
    recovery.write(&token, Some("/old.qcproj"), project_value());
    assert!(directory.current().is_file());

    let list = recovery.list_autosaves(&token);
    assert_eq!(list.entries.len(), 1);
    assert!(!directory.current().exists());
    // The end has no `current.json` of the session to remove, and it leaves the entry.
    assert_eq!(recovery.end(Some(&token)), EndOutcome::NothingToRemove);
    assert_eq!(entry_ids(&directory), [list.entries[0].id.clone()]);
}

#[cfg(unix)]
#[test]
fn a_rename_that_fails_changes_nothing_more_and_says_so() {
    let directory = TestDirectory::new();
    put_recovery_file(&directory.offer(A), None, 1_000);
    put_entry(&directory, B, plain_work(), 2_000);
    let (recovery, token) = new_recovery(&directory);
    // Take the lock first, then forbid each change of the directory.
    {
        let mut state = recovery.lock_commands();
        assert!(crate::recovery::ensure_owner(
            &mut state,
            &directory.recovery()
        ));
    }
    let before = file_names(&directory);
    set_mode(&directory.recovery(), 0o555);
    if fs::write(directory.recovery().join("probe"), b"").is_ok() {
        // The test runs with a user that the mode does not stop, such as root.
        return;
    }

    let answer = recovery.write_autosave(&token, C, &json!(20), plain_work());
    assert!(answer.owner);
    assert_eq!(answer.status, RecoveryStatus::Failed);
    assert_eq!(answer.current, CurrentFile::NotKnown);
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let answer = recovery.write_autosave(&token, C, &json!(20), plain_work());
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let answer = recovery.remove_autosave(&token, B);
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let answer = recovery.read_autosave(&token, B);
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let list = recovery.list_autosaves(&token);
    assert_eq!(list.status, RecoveryStatus::Failed);
    assert!(!list.complete);
    assert!(list.entries.is_empty());
    assert_eq!(list.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let find = recovery.find_project_autosave(&token, "/p.qcproj");
    assert_eq!(find.status, RecoveryStatus::Failed);
    assert_eq!(find.error.unwrap().code, RecoveryErrorCode::RenameFailed);
    let matched = recovery.plan_source_match(&token, &[]).finish(|_| true);
    assert_eq!(matched.error.unwrap().code, RecoveryErrorCode::RenameFailed);

    set_mode(&directory.recovery(), 0o755);
    assert_eq!(file_names(&directory), before);
}

// The write.

#[test]
fn a_refused_document_leaves_the_entry_as_it_was() {
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    recovery.write_autosave(&token, A, &json!(20), plain_work());
    set_modified(&directory.entry(A), 1_000);
    let before = fs::read(directory.entry(A)).unwrap();

    let answer = recovery.write_autosave(
        &token,
        A,
        &json!(20),
        work(None, None, false, refused_value()),
    );
    assert!(answer.owner);
    assert_eq!(answer.status, RecoveryStatus::Refused);
    assert_eq!(answer.current, CurrentFile::NotKnown);
    let error = answer.error.unwrap();
    assert_eq!(error.code, RecoveryErrorCode::DocumentRefused);
    let project = error.project.unwrap();
    assert_eq!(
        project.code,
        crate::commands::project::ProjectCommandErrorCode::InvalidProject
    );
    assert_eq!(project.field.as_deref(), Some("segments[0]"));

    let mut future = project_value();
    future["schemaVersion"] = json!(2);
    let answer = recovery.write_autosave(&token, A, &json!(20), work(None, None, false, future));
    assert_eq!(answer.status, RecoveryStatus::Refused);
    assert_eq!(
        answer.error.unwrap().project.unwrap().code,
        crate::commands::project::ProjectCommandErrorCode::FutureSchemaVersion
    );

    // Work of a wrong shape is refused too, as the backend reads it itself.
    let without = |field: &str| {
        let mut value = plain_work();
        value.as_object_mut().unwrap().remove(field);
        value
    };
    let with = |field: &str, wrong: Value| {
        let mut value = plain_work();
        value[field] = wrong;
        value
    };
    for wrong in [
        without("file"),
        without("fileRevision"),
        without("proposedPath"),
        without("saved"),
        without("project"),
        with("file", json!(5)),
        with("fileRevision", json!(5)),
        with("saved", json!("no")),
        with("extra", json!(1)),
        // Fields that break a rule of an entry.
        with("fileRevision", json!(REVISION)),
        with("saved", json!(true)),
        // Only an object is work: serde would read a sequence into the five fields.
        json!([null, null, null, false, project_value()]),
        json!("work"),
        json!(null),
        json!(5),
    ] {
        let answer = recovery.write_autosave(&token, A, &json!(20), wrong.clone());
        assert_eq!(answer.status, RecoveryStatus::Refused, "{wrong}");
        assert_eq!(answer.current, CurrentFile::NotKnown, "{wrong}");
        assert_eq!(
            answer.error.unwrap().project.unwrap().code,
            crate::commands::project::ProjectCommandErrorCode::InvalidJson,
            "{wrong}"
        );
    }

    // The entry has its bytes and its time, and a refused new entry makes no file.
    assert_eq!(fs::read(directory.entry(A)).unwrap(), before);
    assert_eq!(modified_ms(&directory.entry(A)), 1_000);
    let answer = recovery.write_autosave(
        &token,
        B,
        &json!(20),
        work(None, None, false, refused_value()),
    );
    assert_eq!(answer.status, RecoveryStatus::Refused);
    assert_eq!(entry_ids(&directory), [A]);
}

#[test]
fn the_number_to_keep_must_be_one_to_one_hundred() {
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    for keep in [
        json!(0),
        json!(101),
        json!(u64::MAX),
        json!(-1),
        json!(1.5),
        // Only an integer: 5.0 is a number with a fraction in JSON.
        json!(5.0),
        json!("20"),
        // A missing key: the command reads it as null.
        json!(null),
        json!(true),
        json!([20]),
        json!({ "keep": 20 }),
    ] {
        let answer = recovery.write_autosave(&token, A, &keep, plain_work());
        assert!(answer.owner, "{keep}");
        assert_eq!(answer.status, RecoveryStatus::Failed, "{keep}");
        assert_eq!(answer.current, CurrentFile::NotKnown, "{keep}");
        assert_eq!(
            answer.error.unwrap().code,
            RecoveryErrorCode::InvalidKeepCount,
            "{keep}"
        );
    }
    assert!(entry_ids(&directory).is_empty());
    for (id, keep) in [(A, 1), (B, 100)] {
        assert_eq!(
            recovery.write_autosave(&token, id, &json!(keep), plain_work()),
            ChangeAnswer::done(CurrentFile::Written)
        );
    }
}

#[test]
fn a_write_that_reaches_its_rename_after_the_end_does_not_name_the_entry() {
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    put_entry(&directory, A, plain_work(), 1_000);

    // The command passed its first checks before the end.
    let entered = recovery.enter(&token).unwrap();
    recovery.ended.store(true, Ordering::SeqCst);
    let answer = recovery.write_entry(&entered, B, &encoded(plain_work()), 1);
    assert_eq!(answer.status, RecoveryStatus::StaleSession);
    drop(entered);
    // No entry `B`, no temporary file, and no pruning of `A`.
    assert_eq!(file_names(&directory), [entry::entry_file_name(A)]);
}

// The pruning.

#[test]
fn the_pruning_removes_the_oldest_entries_by_time_and_then_by_id() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    // The same time: the smaller identifier is older.
    put_entry(&directory, C, plain_work(), 2_000);
    put_entry(&directory, B, plain_work(), 2_000);
    put_entry(&directory, D, plain_work(), 3_000);
    let (recovery, token) = new_recovery(&directory);

    assert_eq!(
        recovery.write_autosave(&token, E, &json!(3), plain_work()),
        ChangeAnswer::done(CurrentFile::Written)
    );
    assert_eq!(entry_ids(&directory), [C, D, E]);

    // The list has the reverse order.
    set_modified(&directory.entry(D), 2_000);
    let list = recovery.list_autosaves(&token);
    assert_eq!(ids_of(&list.entries), [E, D, C]);
}

#[test]
fn the_pruning_never_removes_the_written_entry() {
    let directory = TestDirectory::new();
    // Entries that are newer than the write.
    let later = SystemTime::now() + Duration::from_secs(24 * 3600);
    for id in [A, B, C] {
        put_entry(&directory, id, plain_work(), 1_000);
        set_time(&directory.entry(id), later);
    }
    let (recovery, token) = new_recovery(&directory);
    assert_eq!(
        recovery.write_autosave(&token, D, &json!(1), plain_work()),
        ChangeAnswer::done(CurrentFile::Written)
    );
    assert_eq!(entry_ids(&directory), [D]);

    // A write of an entry that exists replaces it and keeps it.
    put_entry(&directory, A, plain_work(), 1_000);
    set_time(&directory.entry(A), later);
    assert_eq!(
        recovery.write_autosave(&token, D, &json!(1), plain_work()),
        ChangeAnswer::done(CurrentFile::Written)
    );
    assert_eq!(entry_ids(&directory), [D]);
}

#[test]
fn the_pruning_keeps_the_unsaved_entries_of_the_written_file() {
    let directory = TestDirectory::new();
    let file = "/Cuts/Stream.qcproj";
    let other = "/Cuts/Other.qcproj";
    // The oldest first: an unsaved entry of the file, a saved entry of the file, an unsaved
    // entry of another file, and an entry with no file.
    put_entry(
        &directory,
        A,
        work(Some(file), None, false, project_value()),
        1_000,
    );
    put_entry(
        &directory,
        B,
        work(Some(file), None, true, project_value()),
        2_000,
    );
    put_entry(
        &directory,
        C,
        work(Some(other), None, false, project_value()),
        3_000,
    );
    put_entry(&directory, D, plain_work(), 4_000);
    let (recovery, token) = new_recovery(&directory);

    assert_eq!(
        recovery
            .write_autosave(
                &token,
                E,
                &json!(2),
                work(Some(file), None, true, project_value())
            )
            .status,
        RecoveryStatus::Done
    );
    assert_eq!(entry_ids(&directory), [A, E]);

    // A written entry of another file, or with no file, does not keep `A`.
    put_entry(
        &directory,
        B,
        work(Some(file), None, false, project_value()),
        2_000,
    );
    assert_eq!(
        recovery
            .write_autosave(
                &token,
                C,
                &json!(2),
                work(Some(other), None, false, project_value())
            )
            .status,
        RecoveryStatus::Done
    );
    assert_eq!(entry_ids(&directory), [C, E]);
    put_entry(
        &directory,
        A,
        work(Some(file), None, false, project_value()),
        1_000,
    );
    assert_eq!(
        recovery
            .write_autosave(&token, D, &json!(1), plain_work())
            .status,
        RecoveryStatus::Done
    );
    assert_eq!(entry_ids(&directory), [D]);
}

#[test]
fn the_pruning_counts_only_entries_and_removes_one_that_is_not_valid() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    fs::write(directory.entry(B), b"not json").unwrap();
    set_modified(&directory.entry(B), 500);
    fs::write(directory.recovery().join("notes.txt"), b"x").unwrap();
    put_recovery_file(&directory.recovery().join("probe.json"), None, 100);
    let (recovery, token) = new_recovery(&directory);

    let file = "/Cuts/Stream.qcproj";
    recovery.write_autosave(
        &token,
        C,
        &json!(2),
        work(Some(file), None, false, project_value()),
    );
    assert_eq!(entry_ids(&directory), [A, C]);
    assert!(directory.recovery().join("notes.txt").is_file());
    assert!(directory.recovery().join("probe.json").is_file());
}

#[test]
fn the_pruning_leaves_a_directory_with_the_name_of_an_entry() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    // A directory with the name of an entry is not an entry: the pruning neither counts it nor
    // removes it.
    fs::create_dir(directory.entry(C)).unwrap();
    fs::write(directory.entry(C).join("inside"), b"x").unwrap();
    let (recovery, token) = new_recovery(&directory);
    let answer = recovery.write_autosave(&token, B, &json!(1), plain_work());
    assert_eq!(answer, ChangeAnswer::done(CurrentFile::Written));
    assert!(!directory.entry(A).exists());
    assert!(directory.entry(B).is_file());
    assert!(directory.entry(C).is_dir());
}

#[test]
fn a_removal_that_fails_keeps_its_entry_and_no_newer_entry_is_removed_in_its_place() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    put_entry(&directory, B, plain_work(), 2_000);
    put_entry(&directory, C, plain_work(), 3_000);
    put_entry(&directory, D, plain_work(), 4_000);
    put_entry(&directory, E, plain_work(), 5_000);
    let oldest = directory.entry(A);
    let mut tried = Vec::new();

    // Five entries and three to keep: the pruning chooses `A` and `B`. The removal of `A`
    // fails, and `C` stays.
    prune(
        &directory.recovery(),
        PROJECT_FILE_MAX_BYTES,
        &Written {
            id: E,
            file: None,
            keep: 3,
        },
        || false,
        |path: &Path| {
            tried.push(path.to_owned());
            if path == oldest {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                remove_if_present(path)
            }
        },
    );
    assert_eq!(tried, [directory.entry(A), directory.entry(B)]);
    assert_eq!(entry_ids(&directory), [A, C, D, E]);

    // A later write removes `A`, the oldest.
    let (recovery, token) = new_recovery(&directory);
    assert_eq!(
        recovery.write_autosave(&token, E, &json!(3), plain_work()),
        ChangeAnswer::done(CurrentFile::Written)
    );
    assert_eq!(entry_ids(&directory), [C, D, E]);
}

/// Six entries, the oldest of which cannot be read, as the pruning of ADR 089 sees them: `A` is
/// unsaved work of `file`, `B` unsaved work of another project, and `C` to `E` work with no file.
/// False when the mode does not stop a read, as for root.
#[cfg(unix)]
fn six_entries_with_an_unreadable_oldest(directory: &TestDirectory, file: &str) -> bool {
    put_entry(
        directory,
        A,
        work(Some(file), None, false, project_value()),
        1_000,
    );
    put_entry(
        directory,
        B,
        work(Some("/Cuts/Other.qcproj"), None, false, project_value()),
        2_000,
    );
    put_entry(directory, C, plain_work(), 3_000);
    put_entry(directory, D, plain_work(), 4_000);
    put_entry(directory, E, plain_work(), 5_000);
    set_mode(&directory.entry(A), 0o000);
    fs::read(directory.entry(A)).is_err()
}

#[cfg(unix)]
#[test]
fn an_entry_that_cannot_be_read_uses_a_place_of_the_pruning_and_stays() {
    let file = "/Cuts/Stream.qcproj";
    let written = "00000000000000f6";
    // Six entries and five to keep. The oldest cannot be read, and the next is unsaved work of
    // another project, which the pruning would remove in its place. Nothing is removed this
    // time, for a write of a project file and for a write with no file.
    for (label, written_work) in [
        (
            "a write of a project file",
            work(Some(file), None, true, project_value()),
        ),
        ("a write with no file", plain_work()),
    ] {
        let directory = TestDirectory::new();
        if !six_entries_with_an_unreadable_oldest(&directory, file) {
            return;
        }
        let (recovery, token) = new_recovery(&directory);
        let answer = recovery.write_autosave(&token, written, &json!(5), written_work);
        let ids = entry_ids(&directory);
        set_mode(&directory.entry(A), 0o644);
        assert_eq!(answer, ChangeAnswer::done(CurrentFile::Written), "{label}");
        assert_eq!(ids, [A, B, C, D, E, written], "{label}");
    }

    // When the entry can be read again, a later write removes it: it is saved work of the
    // written file, so nothing keeps it.
    let directory = TestDirectory::new();
    if !six_entries_with_an_unreadable_oldest(&directory, file) {
        return;
    }
    let (recovery, token) = new_recovery(&directory);
    recovery.write_autosave(
        &token,
        written,
        &json!(5),
        work(Some(file), None, true, project_value()),
    );
    set_mode(&directory.entry(A), 0o644);
    assert_eq!(entry_ids(&directory), [A, B, C, D, E, written]);
    let mut saved: Value = serde_json::from_slice(&fs::read(directory.entry(A)).unwrap()).unwrap();
    saved["saved"] = json!(true);
    fs::write(directory.entry(A), serde_json::to_vec(&saved).unwrap()).unwrap();
    set_modified(&directory.entry(A), 1_000);
    recovery.write_autosave(
        &token,
        written,
        &json!(5),
        work(Some(file), None, true, project_value()),
    );
    assert_eq!(entry_ids(&directory), [B, C, D, E, written]);
}

#[test]
fn a_replacement_that_fails_changes_no_entry_and_prunes_nothing() {
    let directory = TestDirectory::new();
    let written = "00000000000000f6";
    for (id, milliseconds) in [
        (A, 1_000),
        (B, 2_000),
        (C, 3_000),
        (D, 4_000),
        (E, 5_000),
        (written, 6_000),
    ] {
        put_entry(&directory, id, plain_work(), milliseconds);
    }
    // The replacement refuses a read-only destination, on each platform.
    let destination = directory.entry(C);
    let before = fs::read(&destination).unwrap();
    let original = fs::metadata(&destination).unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&destination, read_only).unwrap();
    let (recovery, token) = new_recovery(&directory);

    let answer = recovery.write_autosave(
        &token,
        C,
        &json!(5),
        work(None, Some("/Cuts/New.qcproj"), false, project_value()),
    );
    fs::set_permissions(&destination, original).unwrap();
    assert!(answer.owner);
    assert_eq!(answer.status, RecoveryStatus::Failed);
    assert_eq!(answer.current, CurrentFile::NotKnown);
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::WriteFailed);
    // The entry has its bytes, no entry was pruned, and no temporary file stays.
    assert_eq!(fs::read(&destination).unwrap(), before);
    assert_eq!(entry_ids(&directory), [A, B, C, D, E, written]);
    assert_eq!(file_names(&directory).len(), 6);
}

#[cfg(unix)]
#[test]
fn a_read_of_an_entry_takes_only_a_regular_file_and_follows_no_link() {
    use std::sync::mpsc;
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    assert!(recovery.list_autosaves(&token).complete);

    // A link at the name of an entry, to a valid entry outside the directory.
    let outside = directory.path.join("outside.json");
    fs::write(&outside, encoded(plain_work()).bytes).unwrap();
    std::os::unix::fs::symlink(&outside, directory.entry(A)).unwrap();
    let read = recovery.read_autosave(&token, A);
    assert!(read.owner);
    assert_eq!(read.status, RecoveryStatus::Failed);
    assert_eq!(read.entry, None);
    assert_eq!(read.error.unwrap().code, RecoveryErrorCode::EntryNotFound);
    assert!(matches!(
        entry::read(&directory.entry(A), PROJECT_FILE_MAX_BYTES),
        Err(ReadRecoveryError::Io(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    // The list does not show it, and leaves the link and its target.
    let list = recovery.list_autosaves(&token);
    assert!(list.complete);
    assert!(list.entries.is_empty());
    assert!(fs::symlink_metadata(directory.entry(A)).is_ok());
    assert!(outside.is_file());

    // A named pipe at the name of an entry: no read waits for a writer.
    let pipe = directory.entry(B);
    let made = crate::procutil::command_without_console("mkfifo")
        .arg(&pipe)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        return;
    }
    let (sender, receiver) = mpsc::channel();
    {
        let recovery = Arc::clone(&recovery);
        let token = token.clone();
        std::thread::spawn(move || {
            let read = recovery.read_autosave(&token, B);
            let list = recovery.list_autosaves(&token);
            let write = recovery.write_autosave(&token, C, &json!(1), plain_work());
            let _ = sender.send((read, list, write));
        });
    }
    let (read, list, write) = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("a command waited on a named pipe");
    assert_eq!(read.error.unwrap().code, RecoveryErrorCode::EntryNotFound);
    assert!(list.complete);
    assert!(list.entries.is_empty());
    // The pruning of the write neither counts nor opens the pipe and the link.
    assert_eq!(write, ChangeAnswer::done(CurrentFile::Written));
    assert_eq!(entry_ids(&directory), [A, B, C]);
    assert!(std::os::unix::fs::FileTypeExt::is_fifo(
        &fs::symlink_metadata(&pipe).unwrap().file_type()
    ));
}

#[test]
fn the_pruning_tests_the_end_after_each_read_and_before_each_removal() {
    let directory = TestDirectory::new();
    let file = "/Cuts/Stream.qcproj";
    for (id, milliseconds) in [(A, 1_000), (B, 2_000), (C, 3_000)] {
        put_entry(
            &directory,
            id,
            work(Some(file), None, true, project_value()),
            milliseconds,
        );
    }
    put_entry(
        &directory,
        D,
        work(Some(file), None, true, project_value()),
        4_000,
    );
    let written = Written {
        id: D,
        file: Some(file),
        keep: 1,
    };

    // The recovery ended before the pruning: no step.
    let tests = std::cell::Cell::new(0);
    prune(
        &directory.recovery(),
        PROJECT_FILE_MAX_BYTES,
        &written,
        || {
            tests.set(tests.get() + 1);
            true
        },
        |_: &Path| panic!("no removal after the end"),
    );
    assert_eq!(tests.get(), 1);

    // The recovery ends during the read of the first entry: the test after the read stops the
    // pruning. The first test is at the start, and the second after the list.
    tests.set(0);
    prune(
        &directory.recovery(),
        PROJECT_FILE_MAX_BYTES,
        &written,
        || {
            tests.set(tests.get() + 1);
            tests.get() > 2
        },
        |_: &Path| panic!("no removal after the end"),
    );
    assert_eq!(tests.get(), 3);
    assert_eq!(entry_ids(&directory), [A, B, C, D]);

    // The recovery ends during the first removal: the test before the second removal stops
    // the pruning. The removal of `A` started before the end, so it completes.
    let ended = std::cell::Cell::new(false);
    let mut removed = Vec::new();
    prune(
        &directory.recovery(),
        PROJECT_FILE_MAX_BYTES,
        &written,
        || ended.get(),
        |path: &Path| {
            removed.push(path.to_owned());
            ended.set(true);
            remove_if_present(path)
        },
    );
    assert_eq!(removed, [directory.entry(A)]);
    assert_eq!(entry_ids(&directory), [B, C, D]);
}

#[test]
fn a_pruning_that_runs_when_the_quit_ends_the_recovery_stops_at_the_end() {
    use std::sync::Barrier;
    let directory = TestDirectory::new();
    for (id, milliseconds) in [(A, 1_000), (B, 2_000), (C, 3_000), (D, 4_000), (E, 5_000)] {
        put_entry(&directory, id, plain_work(), milliseconds);
    }
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    assert!(recovery.list_autosaves(&token).owner);

    // A write of `E` with one entry to keep is in its pruning, and its first removal waits for
    // the file system.
    let in_removal = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let pruner = {
        let recovery = Arc::clone(&recovery);
        let token = token.clone();
        let in_removal = Arc::clone(&in_removal);
        let resume = Arc::clone(&resume);
        std::thread::spawn(move || {
            // The write holds the command lock through its pruning, as `write_entry` does.
            let entered = recovery.enter(&token).unwrap();
            let mut first = true;
            prune(
                entered.directory,
                PROJECT_FILE_MAX_BYTES,
                &Written {
                    id: E,
                    file: None,
                    keep: 1,
                },
                || recovery.ended.load(Ordering::SeqCst),
                |path: &Path| {
                    if first {
                        first = false;
                        in_removal.wait();
                        resume.wait();
                    }
                    remove_if_present(path)
                },
            );
        })
    };
    in_removal.wait();

    // The quit ends the recovery now. Its worker waits for the command lock.
    let ender = {
        let recovery = Arc::clone(&recovery);
        let token = token.clone();
        std::thread::spawn(move || recovery.end_discarding(Some(&token), &[]))
    };
    let started = Instant::now();
    while !recovery.ended.load(Ordering::SeqCst) {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::yield_now();
    }
    resume.wait();
    pruner.join().unwrap();
    assert_eq!(ender.join().unwrap(), EndOutcome::NothingToRemove);

    // The removal of `A` started before the end. No removal started after it.
    assert_eq!(entry_ids(&directory), [B, C, D, E]);
}

// The removal.

#[test]
fn a_removal_removes_one_entry_and_an_entry_that_is_gone_is_a_success() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    put_entry(&directory, B, plain_work(), 2_000);
    let (recovery, token) = new_recovery(&directory);

    assert_eq!(
        recovery.remove_autosave(&token, A),
        ChangeAnswer::done(CurrentFile::Nothing)
    );
    assert_eq!(entry_ids(&directory), [B]);
    assert_eq!(
        recovery.remove_autosave(&token, A),
        ChangeAnswer::done(CurrentFile::Nothing)
    );
    assert_eq!(
        recovery.remove_autosave(&token, C),
        ChangeAnswer::done(CurrentFile::Nothing)
    );

    // A removal that fails answers not known.
    fs::create_dir(directory.entry(C)).unwrap();
    fs::write(directory.entry(C).join("inside"), b"x").unwrap();
    let answer = recovery.remove_autosave(&token, C);
    assert_eq!(answer.status, RecoveryStatus::Failed);
    assert_eq!(answer.current, CurrentFile::NotKnown);
    assert_eq!(answer.error.unwrap().code, RecoveryErrorCode::RemoveFailed);
}

// The read.

#[test]
fn a_read_of_a_missing_or_invalid_entry_fails_and_removes_nothing() {
    let directory = TestDirectory::new();
    let (recovery, token) = new_recovery(&directory);
    put_entry(&directory, A, plain_work(), 1_000);

    let missing = recovery.read_autosave(&token, B);
    assert!(missing.owner);
    assert_eq!(missing.status, RecoveryStatus::Failed);
    assert_eq!(missing.entry, None);
    assert_eq!(
        missing.error.unwrap().code,
        RecoveryErrorCode::EntryNotFound
    );

    let mut future: Value = serde_json::from_slice(&fs::read(directory.entry(A)).unwrap()).unwrap();
    future["recoveryVersion"] = json!(3);
    fs::write(directory.entry(A), serde_json::to_vec(&future).unwrap()).unwrap();
    assert_eq!(
        recovery.read_autosave(&token, A).error.unwrap().code,
        RecoveryErrorCode::UnsupportedRecoveryVersion
    );
    future["recoveryVersion"] = json!(2);
    future["project"] = refused_value();
    fs::write(directory.entry(A), serde_json::to_vec(&future).unwrap()).unwrap();
    let error = recovery.read_autosave(&token, A).error.unwrap();
    assert_eq!(error.code, RecoveryErrorCode::InvalidRecoveryFile);
    assert!(error.project.is_some());
    assert!(directory.entry(A).is_file());
}

// The list.

#[test]
fn the_list_removes_temporary_files_and_invalid_entries_and_lists_the_newest_first() {
    let directory = TestDirectory::new();
    let recovery_directory = directory.recovery();
    put_entry(&directory, A, plain_work(), 1_000);
    put_entry(
        &directory,
        B,
        work(None, Some("/b.qcproj"), false, project_value()),
        3_000,
    );
    put_entry(&directory, C, plain_work(), 1_000);
    // Entries that are not valid.
    fs::write(directory.entry(D), b"not json").unwrap();
    let mut future: Value = serde_json::from_slice(&encoded(plain_work()).bytes).unwrap();
    future["recoveryVersion"] = json!(3);
    fs::write(directory.entry(E), serde_json::to_vec(&future).unwrap()).unwrap();

    let temporary = [
        ".entry-00000000000000a1.json.tmp-12-34",
        ".entry-0000000000000099.json.tmp-1-0",
        ".current.json.tmp-1-0",
    ];
    let unknown = [
        ".entry-00000000000000A1.json.tmp-1-2",
        ".entry-00000000000000a1.json.tmp-01-2",
        ".entry-00000000000000a1.json.tmp-1",
        ".entry-00000000000000a1.json.tmp-1-2x",
        ".current.json.tmp-1-2x",
        ".settings.json.tmp-1-2",
        "notes.txt",
        "entry-00000000000000F6.json",
        "entry-00000000000000f6.json.bak",
    ];
    for name in temporary.iter().chain(&unknown) {
        fs::write(recovery_directory.join(name), b"x").unwrap();
    }
    // A directory with the name of an entry is not a file of this record.
    fs::create_dir(directory.entry("00000000000000f7")).unwrap();

    let (recovery, token) = new_recovery(&directory);
    let list = recovery.list_autosaves(&token);
    assert!(list.owner);
    assert_eq!(list.status, RecoveryStatus::Done);
    assert!(list.complete);
    assert_eq!(list.error, None);
    // The newest first, and the larger identifier first for the same time.
    assert_eq!(ids_of(&list.entries), [B, C, A]);
    assert_eq!(list.entries[0].written_at_ms, 3_000);
    assert_eq!(list.entries[0].proposed_path.as_deref(), Some("/b.qcproj"));

    let mut expected: Vec<String> = unknown.iter().map(|name| (*name).to_owned()).collect();
    expected.extend(
        [A, B, C, "00000000000000f7"]
            .iter()
            .map(|id| entry::entry_file_name(id)),
    );
    expected.sort();
    assert_eq!(file_names(&directory), expected);
}

#[cfg(unix)]
#[test]
fn an_entry_that_cannot_be_read_stays_and_the_list_is_not_complete() {
    let directory = TestDirectory::new();
    put_entry(&directory, A, plain_work(), 1_000);
    put_entry(&directory, B, plain_work(), 2_000);
    set_mode(&directory.entry(B), 0o000);
    if fs::read(directory.entry(B)).is_ok() {
        return;
    }
    let (recovery, token) = new_recovery(&directory);
    let list = recovery.list_autosaves(&token);
    let find = recovery.find_project_autosave(&token, "/p.qcproj");
    let matched = recovery
        .plan_source_match(&token, &["/clips/clip.mp4".to_owned()])
        .finish(|_| true);
    set_mode(&directory.entry(B), 0o644);

    assert!(list.owner);
    assert!(!list.complete);
    assert_eq!(list.status, RecoveryStatus::Failed);
    assert_eq!(list.error.unwrap().code, RecoveryErrorCode::ReadFailed);
    assert_eq!(ids_of(&list.entries), [A]);
    assert!(directory.entry(B).is_file());
    // The find says so too.
    assert_eq!(find.status, RecoveryStatus::Failed);
    assert_eq!(find.error.unwrap().code, RecoveryErrorCode::ReadFailed);
    // The match says so, and it still answers the entry that it could read.
    assert!(matched.owner);
    assert_eq!(matched.status, RecoveryStatus::Failed);
    assert_eq!(matched.error.unwrap().code, RecoveryErrorCode::ReadFailed);
    assert_eq!(checked_ids(&matched.entries), [A]);
}

// The find and the facts of the project file.

#[test]
fn the_find_answers_the_entries_of_one_project_file_the_newest_first() {
    let directory = TestDirectory::new();
    let file = directory.text("Stream.qcproj");
    let other = directory.text("Other.qcproj");
    let first = crate::project::file_revision(b"first");
    let second = crate::project::file_revision(b"second");
    put_entry(
        &directory,
        A,
        revised_work(Some(&file), Some(&first), None, true, project_value()),
        1_000,
    );
    put_entry(
        &directory,
        B,
        revised_work(Some(&file), Some(&second), None, false, project_value()),
        2_000,
    );
    put_entry(
        &directory,
        C,
        work(Some(&other), None, false, project_value()),
        3_000,
    );
    put_entry(
        &directory,
        D,
        work(None, Some(&file), false, project_value()),
        4_000,
    );
    let (recovery, token) = new_recovery(&directory);

    let answer = recovery.find_project_autosave(&token, &file);
    assert!(answer.owner);
    assert_eq!(answer.status, RecoveryStatus::Done);
    assert_eq!(answer.error, None);
    assert_eq!(ids_of(&answer.entries), [B, A]);
    let newest = &answer.entries[0];
    assert_eq!(newest.written_at_ms, 2_000);
    assert!(!newest.saved);
    assert_eq!(newest.file.as_deref(), Some(file.as_str()));
    assert_eq!(newest.file_revision.as_deref(), Some(second.as_str()));
    assert_eq!(
        answer.entries[1].file_revision.as_deref(),
        Some(first.as_str())
    );

    assert!(recovery
        .find_project_autosave(&token, "/nowhere.qcproj")
        .entries
        .is_empty());
    // The find changes no file, and it needs no project file: none exists.
    assert!(!Path::new(&file).exists());
    assert_eq!(entry_ids(&directory), [A, B, C, D]);
}

#[test]
fn a_project_file_holds_an_entry_with_the_digest_of_its_bytes() {
    let directory = TestDirectory::new();
    let file = directory.text("Stream.qcproj");
    let source = directory.text("clip.mp4");
    let document = project_with_source(&source);
    let (_, revision) = crate::project::save_with_revision(&file, &document).unwrap();
    let value = serde_json::to_value(&document).unwrap();
    // The saved entry of the file, with the revision that the save answered.
    put_entry(
        &directory,
        A,
        revised_work(Some(&file), Some(&revision), None, true, value.clone()),
        1_000,
    );
    // An entry of the file with another revision.
    let other_revision = crate::project::file_revision(b"other bytes");
    put_entry(
        &directory,
        B,
        revised_work(
            Some(&file),
            Some(&other_revision),
            None,
            false,
            value.clone(),
        ),
        2_000,
    );
    // An entry of another file that is gone, with the revision of this file, and an entry
    // with no file.
    put_entry(
        &directory,
        C,
        revised_work(
            Some(&directory.text("Gone.qcproj")),
            Some(&revision),
            None,
            true,
            value.clone(),
        ),
        3_000,
    );
    put_entry(
        &directory,
        D,
        work(None, Some(&file), false, value.clone()),
        4_000,
    );
    // An entry whose file is a relative path, with the revision of the file.
    put_entry(
        &directory,
        E,
        revised_work(
            Some("Stream.qcproj"),
            Some(&revision),
            None,
            true,
            value.clone(),
        ),
        5_000,
    );
    let (recovery, token) = new_recovery(&directory);
    let paths = [source];

    let holds = |answer: &MatchAnswer| -> Vec<(String, bool)> {
        answer
            .entries
            .iter()
            .map(|entry| (entry.summary.id.clone(), entry.file_holds))
            .collect()
    };
    let expect = |pairs: &[(&str, bool)]| -> Vec<(String, bool)> {
        pairs
            .iter()
            .map(|(id, holds)| ((*id).to_owned(), *holds))
            .collect()
    };
    let none_holds = || {
        let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
        assert_eq!(matched.entries.len(), 5);
        matched.entries.iter().all(|entry| !entry.file_holds)
    };
    let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
    assert_eq!(
        holds(&matched),
        expect(&[(E, false), (D, false), (C, false), (B, false), (A, true)])
    );

    // Only the bytes count: the time of the file, and a second save of the same document,
    // change nothing.
    set_modified(Path::new(&file), 1_000_000);
    crate::project::save(&file, &document).unwrap();
    let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
    assert!(matched.entries[4].file_holds);

    // The file now holds another project.
    let mut other = document.clone();
    other.segments[0].out_pts = Pts::new(30);
    crate::project::save(&file, &other).unwrap();
    assert!(none_holds());

    // The file holds bytes that are not a valid project: the bytes of the entry `B`.
    fs::write(&file, b"other bytes").unwrap();
    let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
    assert_eq!(
        holds(&matched),
        expect(&[(E, false), (D, false), (C, false), (B, true), (A, false)])
    );

    // A file that is gone, and a directory at the path, hold no entry.
    fs::remove_file(&file).unwrap();
    assert!(none_holds());
    fs::create_dir(&file).unwrap();
    assert!(none_holds());
}

#[test]
fn a_project_file_larger_than_the_limit_holds_no_entry() {
    let directory = TestDirectory::new();
    let file = directory.text("Large.qcproj");
    let bytes = vec![b' '; usize::try_from(PROJECT_FILE_MAX_BYTES).unwrap() + 1];
    fs::write(&file, &bytes).unwrap();
    let revision = crate::project::file_revision(&bytes);
    put_entry(
        &directory,
        A,
        revised_work(Some(&file), Some(&revision), None, true, project_value()),
        1_000,
    );
    let (recovery, token) = new_recovery(&directory);
    let matched = recovery
        .plan_source_match(&token, &["/clips/clip.mp4".to_owned()])
        .finish(|_| true);
    assert_eq!(checked_ids(&matched.entries), [A]);
    assert!(!matched.entries[0].file_holds);
}

#[cfg(unix)]
#[test]
fn a_project_file_that_cannot_be_read_holds_no_entry() {
    let directory = TestDirectory::new();
    let file = directory.text("Locked.qcproj");
    fs::write(&file, b"locked").unwrap();
    let revision = crate::project::file_revision(b"locked");
    put_entry(
        &directory,
        A,
        revised_work(Some(&file), Some(&revision), None, true, project_value()),
        1_000,
    );
    let (recovery, token) = new_recovery(&directory);
    let paths = ["/clips/clip.mp4".to_owned()];
    assert!(
        recovery
            .plan_source_match(&token, &paths)
            .finish(|_| true)
            .entries[0]
            .file_holds
    );
    set_mode(Path::new(&file), 0o000);
    if fs::read(&file).is_ok() {
        return;
    }
    let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
    set_mode(Path::new(&file), 0o644);
    assert!(!matched.entries[0].file_holds);
}

#[cfg(unix)]
#[test]
fn a_named_pipe_at_the_path_of_the_project_file_holds_no_entry_and_the_match_does_not_wait() {
    use std::sync::mpsc;
    let directory = TestDirectory::new();
    let file = directory.text("Pipe.qcproj");
    // The revision of no bytes. A read of a named pipe with no writer can end at once with no
    // bytes, so only the check of the type of the open file refuses the pipe.
    let revision = crate::project::file_revision(b"");
    put_entry(
        &directory,
        A,
        revised_work(Some(&file), Some(&revision), None, true, project_value()),
        1_000,
    );
    let (recovery, token) = new_recovery(&directory);
    let recovery = Arc::new(recovery);
    let paths = vec!["/clips/clip.mp4".to_owned()];
    // An empty regular file holds the entry.
    fs::write(&file, b"").unwrap();
    assert!(
        recovery
            .plan_source_match(&token, &paths)
            .finish(|_| true)
            .entries[0]
            .file_holds
    );

    fs::remove_file(&file).unwrap();
    let made = crate::procutil::command_without_console("mkfifo")
        .arg(&file)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        return;
    }
    let (sender, receiver) = mpsc::channel();
    {
        let recovery = Arc::clone(&recovery);
        std::thread::spawn(move || {
            let matched = recovery.plan_source_match(&token, &paths).finish(|_| true);
            let _ = sender.send(matched);
        });
    }
    let matched = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("the match waited on a named pipe");
    assert_eq!(checked_ids(&matched.entries), [A]);
    assert!(!matched.entries[0].file_holds);
}

// The plan of the match.

#[test]
fn the_match_keeps_the_entries_with_a_source_at_a_path_whose_check_holds() {
    let directory = TestDirectory::new();
    let mut two = example_project();
    let mut second = two.sources[0].clone();
    second.id = "s2".to_owned();
    second.path = "/clips/other.mp4".to_owned();
    second.size = 200;
    two.sources.push(second);
    put_entry(&directory, A, plain_work(), 1_000);
    put_entry(
        &directory,
        B,
        work(None, None, false, serde_json::to_value(&two).unwrap()),
        2_000,
    );
    put_entry(
        &directory,
        C,
        work(
            None,
            None,
            false,
            serde_json::to_value(project_with_source("/clips/third.mp4")).unwrap(),
        ),
        3_000,
    );
    let (recovery, token) = new_recovery(&directory);

    let paths = ["/clips/clip.mp4".to_owned(), "/clips/other.mp4".to_owned()];
    let plan = recovery.plan_source_match(&token, &paths);
    // `A` and `B` have the source `clip.mp4` with the same revision: one check.
    let checks = plan.checks();
    assert_eq!(checks.len(), 2);
    assert_eq!(
        checks[0],
        SourceCheck {
            path: "/clips/clip.mp4".to_owned(),
            size: 100,
            mtime: 1_700_000_000,
            fingerprint: None,
        }
    );
    assert_eq!(checks[1].path, "/clips/other.mp4");

    // Every check holds: the newest first.
    let answer = plan.clone().finish(|_| true);
    assert_eq!(answer.status, RecoveryStatus::Done);
    assert_eq!(checked_ids(&answer.entries), [B, A]);
    assert_eq!(answer.entries[0].summary.source_paths.len(), 2);
    // One source of an entry is enough.
    let answer = plan
        .clone()
        .finish(|check| check.path == "/clips/other.mp4");
    assert_eq!(checked_ids(&answer.entries), [B]);
    // No check holds.
    assert!(plan.finish(|_| false).entries.is_empty());
    // No path, no entry.
    assert!(recovery
        .plan_source_match(&token, &[])
        .finish(|_| true)
        .entries
        .is_empty());
}

// The end of the recovery at a confirmed quit.

#[test]
fn the_end_removes_the_named_entries_only_with_the_token_of_the_session() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    for id in [A, B, C] {
        recovery.write_autosave(&token, id, &json!(20), plain_work());
    }
    let named = vec![
        A.to_owned(),
        B.to_owned(),
        // Identifiers that do not have the form name no file.
        "../entry-x".to_owned(),
        "00000000000000A1".to_owned(),
        String::new(),
        A.to_owned(),
    ];
    let outside = directory.path.join("entry-x.json");
    fs::write(&outside, b"x").unwrap();

    // No token, or another token: nothing ends, and nothing is removed.
    assert_eq!(
        recovery.end_discarding(None, &named),
        EndOutcome::NotTheSession
    );
    assert_eq!(
        recovery.end_discarding(Some("999"), &named),
        EndOutcome::NotTheSession
    );
    assert_eq!(entry_ids(&directory), [A, B, C]);
    assert_eq!(
        recovery.remove_autosave(&token, D).status,
        RecoveryStatus::Done,
        "the recovery did not end"
    );

    assert_eq!(
        recovery.end_discarding(Some(&token), &named),
        EndOutcome::Removed
    );
    assert_eq!(entry_ids(&directory), [C]);
    assert!(outside.is_file());
    // Each later command changes nothing.
    assert_eq!(
        recovery
            .write_autosave(&token, D, &json!(20), plain_work())
            .status,
        RecoveryStatus::StaleSession
    );
    assert_eq!(
        recovery.remove_autosave(&token, C).status,
        RecoveryStatus::StaleSession
    );
    assert_eq!(entry_ids(&directory), [C]);
}

#[test]
fn the_end_of_an_old_page_removes_nothing() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let old = session_token(&recovery);
    recovery.write_autosave(&old, A, &json!(20), plain_work());
    recovery.start_session();
    assert_eq!(
        recovery.end_discarding(Some(&old), &[A.to_owned()]),
        EndOutcome::NotTheSession
    );
    assert_eq!(entry_ids(&directory), [A]);
    // The new page names no entry and wrote no `current.json`.
    let new = session_token(&recovery);
    assert_eq!(
        recovery.end_discarding(Some(&new), &[]),
        EndOutcome::NothingToRemove
    );
    assert_eq!(entry_ids(&directory), [A]);
}

#[test]
fn the_end_of_a_process_that_is_not_the_owner_removes_nothing() {
    let directory = TestDirectory::new();
    let (owner, owner_token) = new_recovery(&directory);
    owner.write_autosave(&owner_token, A, &json!(20), plain_work());
    let second = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&second);
    assert_eq!(
        second.list_autosaves(&token).status,
        RecoveryStatus::NotOwner
    );
    assert_eq!(
        second.end_discarding(Some(&token), &[A.to_owned()]),
        EndOutcome::NothingToRemove
    );
    assert_eq!(entry_ids(&directory), [A]);
}

#[test]
fn the_end_removes_current_json_of_the_session_and_the_named_entries_together() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    recovery.write(&token, None, project_value());
    put_entry(&directory, A, plain_work(), 1_000);
    assert_eq!(
        recovery.end_discarding(Some(&token), &[A.to_owned(), B.to_owned()]),
        EndOutcome::Removed
    );
    assert!(file_names(&directory).is_empty());
}

#[test]
fn the_end_removes_an_entry_that_a_running_write_named_before_the_end() {
    let directory = TestDirectory::new();
    let recovery = Arc::new(Recovery::new(Some(directory.recovery())));
    let token = session_token(&recovery);
    assert!(recovery.list_autosaves(&token).owner);

    // A write holds the command lock, and it renames its file before it lets the lock go.
    let (held_sender, held) = std::sync::mpsc::channel();
    let (release, release_receiver) = std::sync::mpsc::channel::<()>();
    let writer = {
        let recovery = Arc::clone(&recovery);
        let path = directory.entry(A);
        std::thread::spawn(move || {
            let _guard = recovery.lock_commands();
            held_sender.send(()).unwrap();
            let _ = release_receiver.recv();
            fs::write(path, encoded(plain_work()).bytes).unwrap();
        })
    };
    held.recv().unwrap();
    let ender = {
        let recovery = Arc::clone(&recovery);
        let token = token.clone();
        std::thread::spawn(move || recovery.end_discarding(Some(&token), &[A.to_owned()]))
    };
    // The end waits for the lock. Let the write name its file now.
    std::thread::sleep(Duration::from_millis(50));
    release.send(()).unwrap();
    writer.join().unwrap();
    assert_eq!(ender.join().unwrap(), EndOutcome::Removed);
    assert!(!directory.entry(A).exists());
}

#[test]
fn the_end_tries_each_refused_removal_in_turn_until_its_budget_ends() {
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
    fn refuse_a(path: &Path) -> io::Result<()> {
        ATTEMPTS.fetch_add(1, Ordering::SeqCst);
        if path.ends_with(entry::entry_file_name(A)) {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        } else {
            remove_if_present(path)
        }
    }
    let directory = TestDirectory::new();
    let recovery = Recovery::new(Some(directory.recovery()));
    let token = session_token(&recovery);
    recovery.write_autosave(&token, A, &json!(20), plain_work());
    recovery.write_autosave(&token, B, &json!(20), plain_work());

    let started = Instant::now();
    let outcome = recovery.remove_at_end(
        crate::recovery::parse_token(&token).unwrap(),
        &[A.to_owned(), B.to_owned()],
        Instant::now() + Duration::from_millis(100),
        refuse_a,
    );
    assert_eq!(outcome, EndOutcome::RemoveFailed);
    assert!(started.elapsed() < END_BUDGET);
    // `A` was tried again while `B` was gone after its first try.
    assert!(ATTEMPTS.load(Ordering::SeqCst) >= 3);
    assert_eq!(entry_ids(&directory), [A]);
}

// The answers.

#[test]
fn the_answers_serialize_in_camel_case() {
    let summary = EntrySummary {
        id: A.to_owned(),
        written_at_ms: 5,
        file: Some("/p.qcproj".to_owned()),
        file_revision: Some(REVISION.to_owned()),
        proposed_path: None,
        saved: true,
        segment_count: 2,
        source_paths: vec!["/clips/clip.mp4".to_owned()],
    };
    let summary_json = json!({
        "id": A,
        "writtenAtMs": 5,
        "file": "/p.qcproj",
        "fileRevision": REVISION,
        "proposedPath": null,
        "saved": true,
        "segmentCount": 2,
        "sourcePaths": ["/clips/clip.mp4"]
    });
    assert_eq!(serde_json::to_value(&summary).unwrap(), summary_json);

    let list = AutosaveListAnswer {
        owner: true,
        status: RecoveryStatus::Done,
        complete: true,
        entries: vec![summary.clone()],
        error: None,
    };
    assert_eq!(
        serde_json::to_value(&list).unwrap(),
        json!({ "owner": true, "status": "done", "complete": true, "entries": [summary_json] })
    );

    let entries = MatchAnswer {
        owner: true,
        status: RecoveryStatus::Failed,
        entries: vec![CheckedEntry {
            summary: summary.clone(),
            file_holds: true,
        }],
        error: Some(RecoveryError::new(RecoveryErrorCode::ReadFailed)),
    };
    assert_eq!(
        serde_json::to_value(&entries).unwrap(),
        json!({
            "owner": true,
            "status": "failed",
            "entries": [{ "summary": summary_json, "fileHolds": true }],
            "error": { "code": "readFailed" }
        })
    );

    let read = AutosaveReadAnswer {
        owner: true,
        status: RecoveryStatus::Done,
        entry: Some(AutosaveEntry {
            summary: summary.clone(),
            project: example_project(),
            candidates: vec![vec!["/clips/clip.mp4".to_owned()]],
        }),
        error: None,
    };
    let value = serde_json::to_value(&read).unwrap();
    assert_eq!(value["entry"]["summary"], summary_json);
    assert_eq!(value["entry"]["candidates"], json!([["/clips/clip.mp4"]]));
    assert_eq!(value["entry"]["project"], project_value());
    assert_eq!(value.as_object().unwrap().len(), 3);
    assert_eq!(value["entry"].as_object().unwrap().len(), 3);

    for (code, text) in [
        (RecoveryErrorCode::InvalidEntryId, "invalidEntryId"),
        (RecoveryErrorCode::EntryNotFound, "entryNotFound"),
        (RecoveryErrorCode::InvalidKeepCount, "invalidKeepCount"),
    ] {
        assert_eq!(
            serde_json::to_value(RecoveryError::new(code)).unwrap(),
            json!({ "code": text })
        );
    }
    assert_eq!(
        serde_json::to_value(AutosaveListAnswer::execution_failed()).unwrap(),
        json!({
            "owner": false, "status": "failed", "complete": false, "entries": [],
            "error": { "code": "commandExecutionFailed" }
        })
    );
    let find = FindAnswer {
        owner: true,
        status: RecoveryStatus::Done,
        entries: vec![summary.clone()],
        error: None,
    };
    assert_eq!(
        serde_json::to_value(&find).unwrap(),
        json!({ "owner": true, "status": "done", "entries": [summary_json] })
    );
    assert_eq!(
        serde_json::to_value(MatchAnswer::execution_failed()).unwrap()["entries"],
        json!([])
    );
    assert_eq!(
        serde_json::to_value(FindAnswer::execution_failed()).unwrap()["entries"],
        json!([])
    );
    assert_eq!(
        serde_json::to_value(AutosaveReadAnswer::execution_failed()).unwrap(),
        json!({ "owner": false, "status": "failed", "error": { "code": "commandExecutionFailed" } })
    );
}
