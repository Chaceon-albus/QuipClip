//! Tauri commands of the recovery (ADR 073) and of its autosave entries (ADR 089).
//!
//! The rules live in `crate::recovery`. Each command here reads the managed
//! [`Recovery`], and runs the work that touches files on `spawn_blocking`, so no file step holds
//! the main thread. Each command answers with a value, also when a step failed: the answer
//! carries the facts that the page needs, and a stable error code.

use crate::commands::media::{is_safe_revision, ExpectedRevision, OpenedMedia};
use crate::recovery::autosave::{
    AutosaveListAnswer, AutosaveReadAnswer, FindAnswer, MatchAnswer, SourceCheck,
};
use crate::recovery::{
    ChangeAnswer, DiscardAnswer, ListAnswer, ReadAnswer, Recovery, RecoveryError, StartAnswer,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

/// The managed recovery, or `None` before the setup hook managed it.
fn recovery(app: &AppHandle) -> Option<Arc<Recovery>> {
    app.try_state::<Arc<Recovery>>()
        .map(|state| Arc::clone(state.inner()))
}

/// Answers with the token of the recovery session of the page. It reads no file.
#[tauri::command]
pub fn start_recovery(recovery: State<'_, Arc<Recovery>>) -> StartAnswer {
    recovery.start()
}

/// Removes the temporary files of a write of `current.json`, and lists the valid offers.
#[tauri::command]
pub async fn list_recovery_offers(app: AppHandle, token: String) -> ListAnswer {
    let Some(recovery) = recovery(&app) else {
        return ListAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.list_offers(&token))
        .await
        .unwrap_or_else(|_| ListAnswer::execution_failed())
}

/// Validates the document and writes `current.json`. The document comes as JSON, so the
/// backend reads it with the rules of a project file and refuses a document of a wrong shape
/// in its answer.
#[tauri::command]
pub async fn write_recovery(
    app: AppHandle,
    token: String,
    project_path: Option<String>,
    project: serde_json::Value,
) -> ChangeAnswer {
    let Some(recovery) = recovery(&app) else {
        return ChangeAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || {
        recovery.write(&token, project_path.as_deref(), project)
    })
    .await
    .unwrap_or_else(|_| ChangeAnswer::execution_failed())
}

/// Removes `current.json` when a command with the token wrote it.
#[tauri::command]
pub async fn clear_recovery(app: AppHandle, token: String) -> ChangeAnswer {
    let Some(recovery) = recovery(&app) else {
        return ChangeAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.clear(&token))
        .await
        .unwrap_or_else(|_| ChangeAnswer::execution_failed())
}

/// Reads and validates one offer, and answers with its path, its document and its candidates.
#[tauri::command]
pub async fn read_recovery(app: AppHandle, token: String, id: String) -> ReadAnswer {
    let Some(recovery) = recovery(&app) else {
        return ReadAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.read_offer(&token, &id))
        .await
        .unwrap_or_else(|_| ReadAnswer::execution_failed())
}

/// Removes one offer.
#[tauri::command]
pub async fn discard_recovery(app: AppHandle, token: String, id: String) -> DiscardAnswer {
    let Some(recovery) = recovery(&app) else {
        return DiscardAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.discard_offer(&token, &id))
        .await
        .unwrap_or_else(|_| DiscardAnswer::execution_failed())
}

/// The `state` argument of `finish_restore`, as the page sent it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RestoreArgument {
    /// The page sent no `state`. The core never sees this as "nothing".
    Missing,
    /// The page sent `state: null`: nothing to recover.
    Nothing,
    /// The page sent another value. The core reads it as `{ projectPath, project }`, and
    /// refuses each other shape.
    Work(serde_json::Value),
}

/// Reads the `state` argument from the arguments of the call. A typed argument cannot do it:
/// Tauri gives `None` both for a missing key and for null, and one wrong call of the page would
/// then remove `current.json` and the offer, both copies of the work.
pub(crate) fn restore_argument(arguments: Option<&serde_json::Value>) -> RestoreArgument {
    match arguments.and_then(|arguments| arguments.get("state")) {
        None => RestoreArgument::Missing,
        Some(serde_json::Value::Null) => RestoreArgument::Nothing,
        Some(value) => RestoreArgument::Work(value.clone()),
    }
}

/// Runs `finish_restore` for a decoded argument. A missing argument changes no file and keeps
/// the offer.
pub(crate) fn finish_restore_with(
    recovery: &Recovery,
    token: &str,
    id: &str,
    argument: RestoreArgument,
) -> ChangeAnswer {
    match argument {
        RestoreArgument::Missing => ChangeAnswer::missing_restore_state(recovery.is_owner()),
        RestoreArgument::Nothing => recovery.finish_restore(token, id, None),
        RestoreArgument::Work(value) => recovery.finish_restore(token, id, Some(value)),
    }
}

/// Writes `current.json` from `state`, or removes it when `state` is null, and then removes the
/// offer `id`. `state` is required: the command reads it from the request itself (see
/// [`restore_argument`]).
///
/// Tauri requires a `Result` from an async command that borrows its request. The command
/// never answers `Err`: each failure is in the answer.
#[tauri::command]
pub async fn finish_restore(
    app: AppHandle,
    token: String,
    id: String,
    request: tauri::ipc::Request<'_>,
) -> Result<ChangeAnswer, RecoveryError> {
    let arguments = match request.body() {
        tauri::ipc::InvokeBody::Json(arguments) => Some(arguments),
        tauri::ipc::InvokeBody::Raw(_) => None,
    };
    let argument = restore_argument(arguments);
    let Some(recovery) = recovery(&app) else {
        return Ok(ChangeAnswer::execution_failed());
    };
    Ok(tauri::async_runtime::spawn_blocking(move || {
        finish_restore_with(&recovery, &token, &id, argument)
    })
    .await
    .unwrap_or_else(|_| ChangeAnswer::execution_failed()))
}

/// Removes the temporary files of a write, of an entry or of `current.json`, and the entries
/// that are not valid, and lists the valid entries, the newest first (ADR 089).
#[tauri::command]
pub async fn list_autosaves(app: AppHandle, token: String) -> AutosaveListAnswer {
    let Some(recovery) = recovery(&app) else {
        return AutosaveListAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.list_autosaves(&token))
        .await
        .unwrap_or_else(|_| AutosaveListAnswer::execution_failed())
}

/// Validates the work and writes the entry `id`, and then removes the oldest entries until the
/// directory holds `keep` entries (ADR 089). `work` is `{ file, fileRevision, proposedPath,
/// saved, project }`. Both come as JSON, so the backend reads them itself: work of a wrong shape
/// is refused in the answer, as a document that breaks a rule, and a `keep` that is not an
/// integer from 1 to 100, or that is missing, answers `invalidKeepCount`. Neither gives an error
/// of the call.
#[tauri::command]
pub async fn write_autosave(
    app: AppHandle,
    token: String,
    id: String,
    keep: Option<serde_json::Value>,
    work: serde_json::Value,
) -> ChangeAnswer {
    let Some(recovery) = recovery(&app) else {
        return ChangeAnswer::execution_failed();
    };
    let keep = keep.unwrap_or(serde_json::Value::Null);
    tauri::async_runtime::spawn_blocking(move || recovery.write_autosave(&token, &id, &keep, work))
        .await
        .unwrap_or_else(|_| ChangeAnswer::execution_failed())
}

/// Removes the entry `id` (ADR 089). An entry that is already gone is a success.
#[tauri::command]
pub async fn remove_autosave(app: AppHandle, token: String, id: String) -> ChangeAnswer {
    let Some(recovery) = recovery(&app) else {
        return ChangeAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.remove_autosave(&token, &id))
        .await
        .unwrap_or_else(|_| ChangeAnswer::execution_failed())
}

/// Reads and validates the entry `id`, and answers its summary, its document and its candidates
/// (ADR 089).
#[tauri::command]
pub async fn read_autosave(app: AppHandle, token: String, id: String) -> AutosaveReadAnswer {
    let Some(recovery) = recovery(&app) else {
        return AutosaveReadAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.read_autosave(&token, &id))
        .await
        .unwrap_or_else(|_| AutosaveReadAnswer::execution_failed())
}

/// Answers each valid entry, the newest first, that has a source at the path of one of the
/// sources that the page imported, `sources`, and whose file holds the revision of that source
/// of the entry (ADR 089). Each entry comes with whether its project file holds it: whether the
/// revision of that file now is the `fileRevision` of the entry.
///
/// `sources` is `[{ path, size, mtime, fingerprint? }]`: each source that the page imported,
/// with the revision that its import read, as `import_media` answered it. A recorder can replace
/// a file between its import and the match, so the match binds each path to that revision:
///
/// 1. The file at the path must still hold the revision of its import: the same size and
///    modification time, and the fingerprint of the import when the import kept one. A file
///    that changed after its import matches nothing.
/// 2. The source of an entry at that path is then checked against the file with the check of a
///    source of ADR 072: the verdict `Same` or `Grown` holds.
///
/// Both steps read one open file (see [`holding_checks_at`]), so a file that a recorder renames
/// over the path between them cannot give a match.
///
/// `sources` comes as JSON, and [`imported_sources`] reads it: an element that is not valid is
/// left out, and is no error of the command.
#[tauri::command]
pub async fn match_source_autosaves(
    app: AppHandle,
    token: String,
    sources: Option<serde_json::Value>,
) -> MatchAnswer {
    let Some(recovery) = recovery(&app) else {
        return MatchAnswer::execution_failed();
    };
    match_source_autosaves_with(
        recovery,
        token,
        imported_sources(sources.as_ref()),
        |_path: &str| {},
    )
    .await
}

/// The sources of `match_source_autosaves`, read from its argument `sources`: each path with
/// the revision that its import read.
///
/// Only an array gives sources; each other value gives none. An element is one source when it
/// is an object with exactly the keys `path`, `size`, `mtime` and, when the import kept one,
/// `fingerprint`, with the types of an `ExpectedRevision` of ADR 072: `path` an absolute path,
/// `size` a non-negative integer, `mtime` an integer, and `fingerprint` a fingerprint of ADR 058
/// (a present `null` is not one). `size` and `mtime` must also be inside the bounds of a
/// revision that `import_media` reads ([`is_safe_revision`]), and
/// `project::parse_fingerprint` must accept `fingerprint` for that `size`, as the check of the
/// match reads it. Each other element is left out, and does not take its path. A path that a
/// valid element before it already gave is left out too: the first valid revision of a path
/// counts.
pub(crate) fn imported_sources(
    argument: Option<&serde_json::Value>,
) -> Vec<(String, ExpectedRevision)> {
    let Some(serde_json::Value::Array(items)) = argument else {
        return Vec::new();
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut sources = Vec::new();
    for item in items {
        let Some(fields) = item.as_object() else {
            continue;
        };
        let mut fields = fields.clone();
        let Some(serde_json::Value::String(path)) = fields.remove("path") else {
            continue;
        };
        if !std::path::Path::new(&path).is_absolute() {
            continue;
        }
        let Ok(revision) =
            serde_json::from_value::<ExpectedRevision>(serde_json::Value::Object(fields))
        else {
            continue;
        };
        // A size or a time that no import reads, or a fingerprint that names no revision of
        // `size` bytes, makes the whole element not valid, before the element can take the path
        // from a valid element after it.
        if !is_safe_revision(revision.size, revision.mtime)
            || revision.fingerprint.as_ref().is_some_and(|fingerprint| {
                crate::project::parse_fingerprint(fingerprint, revision.size).is_none()
            })
        {
            continue;
        }
        if seen.insert(path.clone()) {
            sources.push((path, revision));
        }
    }
    sources
}

/// The body of [`match_source_autosaves`], so a test can run it with a recovery of its own.
/// `sources` holds each path once. `between` runs for each path that [`holding_checks_at`]
/// checks, between its first step and its second; the command gives it nothing to do.
///
/// The entries are read under the command lock on `spawn_blocking`. The files are checked after
/// that, with no command lock, on `spawn_blocking` too: each file once, and only when an entry
/// has a source at its path. A check that fails for any reason, such as a file that is gone,
/// does not hold.
pub(crate) async fn match_source_autosaves_with(
    recovery: Arc<Recovery>,
    token: String,
    sources: Vec<(String, ExpectedRevision)>,
    mut between: impl FnMut(&str) + Send + 'static,
) -> MatchAnswer {
    let imports: HashMap<String, ExpectedRevision> = sources.into_iter().collect();
    let paths: Vec<String> = imports.keys().cloned().collect();
    let Ok(plan) =
        tauri::async_runtime::spawn_blocking(move || recovery.plan_source_match(&token, &paths))
            .await
    else {
        return MatchAnswer::execution_failed();
    };
    // The checks of each path, in the order of the plan.
    let mut groups: Vec<(String, ExpectedRevision, Vec<SourceCheck>)> = Vec::new();
    let mut group_of: HashMap<String, usize> = HashMap::new();
    for check in plan.checks() {
        let Some(import) = imports.get(&check.path) else {
            continue;
        };
        match group_of.get(&check.path) {
            Some(&index) => groups[index].2.push(check),
            None => {
                group_of.insert(check.path.clone(), groups.len());
                groups.push((check.path.clone(), import.clone(), vec![check]));
            }
        }
    }
    let Ok(holding) = tauri::async_runtime::spawn_blocking(move || {
        let mut holding: HashSet<SourceCheck> = HashSet::new();
        for (path, import, checks) in groups {
            holding.extend(holding_checks_at(&path, &import, checks, &mut || {
                between(&path)
            }));
        }
        holding
    })
    .await
    else {
        return MatchAnswer::execution_failed();
    };
    plan.finish(|check| holding.contains(check))
}

/// The checks of `checks`, each of a source at `path`, that the file at `path` holds, when that
/// file is still `import`, the revision that its import read (ADR 089).
///
/// The file is opened once, and each step reads that one open file ([`OpenedMedia`]):
///
/// 1. The open file must be exactly `import`: the same size and modification time, and the
///    fingerprint of the import when the import kept one.
/// 2. A check holds when the open file holds its revision, with the check of a source of
///    ADR 072 (`Same` or `Grown`).
/// 3. The open file must still be exactly `import`. A program that writes the open file itself
///    during step 2, and so changes its size, its time or the bytes of the fingerprint of the
///    import, makes no check hold.
///
/// A file that a recorder renames over the path after the open is not the open file, so it
/// changes no step: no step can read the file of the import and another step the file of a
/// replacement. `between` runs after step 1 and before step 2.
fn holding_checks_at(
    path: &str,
    import: &ExpectedRevision,
    checks: Vec<SourceCheck>,
    between: &mut dyn FnMut(),
) -> Vec<SourceCheck> {
    let Ok(opened) = OpenedMedia::open(path) else {
        return Vec::new();
    };
    if !opened.is_exactly(import) {
        return Vec::new();
    }
    between();
    let holding: Vec<SourceCheck> = checks
        .into_iter()
        .filter(|check| {
            opened.holds(&ExpectedRevision {
                size: check.size,
                mtime: check.mtime,
                fingerprint: check.fingerprint.clone(),
            })
        })
        .collect();
    if !opened.is_exactly(import) {
        return Vec::new();
    }
    holding
}

/// Answers each valid entry whose `file` is `file`, the newest first (ADR 089). The page
/// compares the `fileRevision` of each with the revision that `load_project` answered.
#[tauri::command]
pub async fn find_project_autosave(app: AppHandle, token: String, file: String) -> FindAnswer {
    let Some(recovery) = recovery(&app) else {
        return FindAnswer::execution_failed();
    };
    tauri::async_runtime::spawn_blocking(move || recovery.find_project_autosave(&token, &file))
        .await
        .unwrap_or_else(|_| FindAnswer::execution_failed())
}

/// The identifiers of the entries that `confirm_quit` names, read from its argument
/// `discardAutosaves`. Each string of an array is an identifier, and each other value names no
/// entry. A typed argument would make a page that sends one wrong item fail the whole call, and
/// the quit would then not happen.
pub(crate) fn discard_ids(argument: Option<&serde_json::Value>) -> Vec<String> {
    argument
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The end of the recovery for `confirm_quit` (ADR 073, ADR 089). With the token of the session,
/// it ends the recovery at once, and a worker thread removes `current.json` of the session and
/// each autosave entry of `discard` with an identifier of the right form. The caller waits for
/// the worker for `recovery::END_BUDGET` at most, so the main thread is held for one second at
/// most. With no token, another token, or no managed recovery, it does nothing.
pub fn end_recovery(app: &AppHandle, token: Option<&str>, discard: &[String]) {
    let Some(recovery) = recovery(app) else {
        return;
    };
    // No output here: this is the thread of the quit, and a write to a standard error stream
    // that is a full pipe can block it. The worker writes the line for an outcome that it knows.
    let _ = recovery.end_discarding(token, discard);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::SourceFingerprint;
    use crate::recovery::{CurrentFile, RecoveryErrorCode, RecoveryStatus};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let sequence = TEST_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "quipclip-recovery-command-test-{}-{sequence}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn project_value() -> serde_json::Value {
        json!({
            "schemaVersion": 1,
            "sources": [{
                "id": "s1",
                "path": "/clips/clip.mp4",
                "size": 100,
                "mtime": 1_700_000_000,
                "videoStreamIndex": 0,
                "videoTimeBase": { "n": 1, "d": 90_000 },
                "videoStartPts": "0",
                "videoEndPts": "900000",
                "videoDurationTicks": "900000",
                "approximateDurationSeconds": 10.0,
                "avgFrameRate": { "n": 30, "d": 1 },
                "rFrameRate": { "n": 30, "d": 1 },
                "reportedFrameCount": "300"
            }],
            "clips": [{ "id": "c1", "sourceId": "s1" }],
            "segments": [{
                "id": "g1", "inClipId": "c1", "inPts": "10", "outClipId": "c1", "outPts": "20"
            }]
        })
    }

    const ID: &str = "0123456789abcdef";

    /// A recovery whose session wrote `current.json`, beside one offer. Answers the paths of
    /// the two files and the token.
    fn written_with_offer(directory: &TestDirectory) -> (Recovery, String, PathBuf, PathBuf) {
        let recovery = Recovery::new(Some(directory.path.join("recovery")));
        let token = recovery.start().token;
        assert_eq!(
            recovery.write(&token, None, project_value()).current,
            CurrentFile::Written
        );
        let current = directory.path.join("recovery").join("current.json");
        let offer = directory
            .path
            .join("recovery")
            .join(format!("offer-{ID}.json"));
        fs::copy(&current, &offer).unwrap();
        (recovery, token, current, offer)
    }

    #[test]
    fn the_state_argument_is_read_from_the_arguments_of_the_call() {
        let arguments = json!({ "token": "1", "id": ID });
        assert_eq!(restore_argument(Some(&arguments)), RestoreArgument::Missing);
        assert_eq!(restore_argument(None), RestoreArgument::Missing);
        let arguments = json!({ "token": "1", "id": ID, "state": null });
        assert_eq!(restore_argument(Some(&arguments)), RestoreArgument::Nothing);
        let state = json!({ "projectPath": null, "project": project_value() });
        let arguments = json!({ "token": "1", "id": ID, "state": state.clone() });
        assert_eq!(
            restore_argument(Some(&arguments)),
            RestoreArgument::Work(state)
        );
        let arguments = json!({ "state": {} });
        assert_eq!(
            restore_argument(Some(&arguments)),
            RestoreArgument::Work(json!({}))
        );
    }

    #[test]
    fn a_missing_state_changes_no_file_and_keeps_the_offer() {
        let directory = TestDirectory::new();
        let (recovery, token, current, offer) = written_with_offer(&directory);
        let before = fs::read(&current).unwrap();

        let answer = finish_restore_with(
            &recovery,
            &token,
            ID,
            restore_argument(Some(&json!({ "token": token, "id": ID }))),
        );
        // The write made this process the owner.
        assert!(answer.owner);
        assert_eq!(answer.status, RecoveryStatus::Failed);
        assert_eq!(answer.current, CurrentFile::NotKnown);
        assert_eq!(
            answer.error.unwrap().code,
            RecoveryErrorCode::MissingRestoreState
        );
        assert_eq!(fs::read(&current).unwrap(), before);
        assert!(offer.is_file());

        // A second process on the same directory is not the owner, and the answer says so.
        let second = Recovery::new(Some(directory.path.join("recovery")));
        let second_token = second.start().token;
        let answer = finish_restore_with(&second, &second_token, ID, RestoreArgument::Missing);
        assert!(!answer.owner);
        assert_eq!(answer.status, RecoveryStatus::Failed);
        assert_eq!(
            answer.error.unwrap().code,
            RecoveryErrorCode::MissingRestoreState
        );
        assert!(
            !second.is_owner(),
            "the answer made no try to take the lock"
        );
        assert_eq!(fs::read(&current).unwrap(), before);
        assert!(offer.is_file());
    }

    #[test]
    fn an_explicit_null_removes_the_file_and_then_the_offer() {
        let directory = TestDirectory::new();
        let (recovery, token, current, offer) = written_with_offer(&directory);
        let answer = finish_restore_with(
            &recovery,
            &token,
            ID,
            restore_argument(Some(&json!({ "token": token, "id": ID, "state": null }))),
        );
        assert_eq!(answer.status, RecoveryStatus::Done);
        assert_eq!(answer.current, CurrentFile::Nothing);
        assert!(!current.exists());
        assert!(!offer.exists());
    }

    #[test]
    fn a_state_of_a_wrong_shape_is_refused_and_keeps_the_offer() {
        let directory = TestDirectory::new();
        let (recovery, token, current, offer) = written_with_offer(&directory);
        let answer = finish_restore_with(
            &recovery,
            &token,
            ID,
            restore_argument(Some(
                &json!({ "token": token, "id": ID, "state": { "projectPath": null } }),
            )),
        );
        assert_eq!(answer.status, RecoveryStatus::Refused);
        assert_eq!(answer.current, CurrentFile::Nothing);
        assert!(!current.exists());
        assert!(offer.is_file());
    }

    /// A project with one source of each revision: `(path, size, mtime, fingerprint)`.
    fn project_of(sources: &[(&str, u64, i64, Option<SourceFingerprint>)]) -> serde_json::Value {
        let mut project = project_value();
        let template = project["sources"][0].clone();
        let mut values = Vec::new();
        for (index, (path, size, mtime, fingerprint)) in sources.iter().enumerate() {
            let mut source = template.clone();
            source["id"] = json!(format!("s{index}"));
            source["path"] = json!(path);
            source["size"] = json!(size);
            source["mtime"] = json!(mtime);
            if let Some(fingerprint) = fingerprint {
                source["fingerprint"] = serde_json::to_value(fingerprint).unwrap();
            }
            values.push(source);
        }
        project["sources"] = serde_json::Value::Array(values);
        project["clips"] = json!([{ "id": "c1", "sourceId": "s0" }]);
        project
    }

    fn put_entry(recovery: &Recovery, token: &str, id: &str, project: serde_json::Value) {
        let work = json!({
            "file": null, "fileRevision": null, "proposedPath": null, "saved": false,
            "project": project
        });
        assert_eq!(
            recovery
                .write_autosave(token, id, &json!(100), work)
                .current,
            CurrentFile::Written
        );
    }

    /// The source that an import of the file at `path` gives now: its path, its size, its time
    /// and, for an FLV that a recorder can still write, its fingerprint (ADR 058).
    fn import_of(path: &str, fingerprinted: bool) -> serde_json::Value {
        let media = crate::commands::media::validate_media(path).unwrap();
        let mut source = json!({ "path": path, "size": media.size, "mtime": media.mtime });
        if fingerprinted {
            let found = crate::flv::growth::fingerprint(&media.path, media.size).unwrap();
            source["fingerprint"] = serde_json::to_value(SourceFingerprint::from_parts(
                found.start(),
                found.fnv1a64(),
            ))
            .unwrap();
        }
        source
    }

    /// A project with one source, at the path and of the revision of `import`.
    fn project_of_import(import: &serde_json::Value) -> serde_json::Value {
        let fingerprint = import
            .get("fingerprint")
            .map(|value| serde_json::from_value(value.clone()).unwrap());
        project_of(&[(
            import["path"].as_str().unwrap(),
            import["size"].as_u64().unwrap(),
            import["mtime"].as_i64().unwrap(),
            fingerprint,
        )])
    }

    fn matched_ids(
        recovery: &Arc<Recovery>,
        token: &str,
        sources: &[&serde_json::Value],
    ) -> Vec<String> {
        matched_ids_with(recovery, token, sources, |_path: &str| {})
    }

    /// The identifiers of the entries that the match answers, when `between` runs between the
    /// check of the import of each path and the checks of the entries.
    fn matched_ids_with(
        recovery: &Arc<Recovery>,
        token: &str,
        sources: &[&serde_json::Value],
        between: impl FnMut(&str) + Send + 'static,
    ) -> Vec<String> {
        let sources =
            serde_json::Value::Array(sources.iter().map(|source| (*source).clone()).collect());
        let answer = tauri::async_runtime::block_on(match_source_autosaves_with(
            Arc::clone(recovery),
            token.to_owned(),
            imported_sources(Some(&sources)),
            between,
        ));
        assert_eq!(answer.status, RecoveryStatus::Done, "{answer:?}");
        answer
            .entries
            .into_iter()
            .map(|entry| entry.summary.id)
            .collect()
    }

    #[test]
    fn the_match_checks_each_source_as_an_open_does() {
        use crate::commands::media::validate_media;
        use crate::flv::growth;

        let directory = TestDirectory::new();
        // A plain video: its revision holds while the size and the time are the same.
        let clip = directory.path.join("clip.mp4");
        fs::write(&clip, vec![7u8; 4096]).unwrap();
        let clip = validate_media(clip.to_str().unwrap()).unwrap();
        // An FLV that a recorder still writes: its revision holds while its first bytes are the
        // same (ADR 058).
        let bytes = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        )
        .bytes;
        let live = directory.path.join("live.flv");
        fs::write(&live, &bytes[..bytes.len() - 1000]).unwrap();
        let live = validate_media(live.to_str().unwrap()).unwrap();
        let fingerprint = growth::fingerprint(&live.path, live.size).unwrap();
        let fingerprint = SourceFingerprint::from_parts(fingerprint.start(), fingerprint.fnv1a64());

        let recovery = Arc::new(Recovery::new(Some(directory.path.join("recovery"))));
        let token = recovery.start().token;
        let same = "0000000000000001";
        let grown = "0000000000000002";
        let changed = "0000000000000003";
        let elsewhere = "0000000000000004";
        put_entry(
            &recovery,
            &token,
            same,
            project_of(&[(&clip.path_text, clip.size, clip.mtime, None)]),
        );
        put_entry(
            &recovery,
            &token,
            grown,
            project_of(&[(
                &live.path_text,
                live.size,
                live.mtime,
                Some(fingerprint.clone()),
            )]),
        );
        // A revision that the file does not hold: another size.
        put_entry(
            &recovery,
            &token,
            changed,
            project_of(&[(&clip.path_text, clip.size + 1, clip.mtime, None)]),
        );
        // A source at a path that the request does not name, beside one that it names.
        put_entry(
            &recovery,
            &token,
            elsewhere,
            project_of(&[
                ("/clips/elsewhere.mp4", 100, 1_700_000_000, None),
                (&live.path_text, live.size, live.mtime, Some(fingerprint)),
            ]),
        );
        for (id, milliseconds) in [
            (same, 1_000),
            (grown, 2_000),
            (changed, 3_000),
            (elsewhere, 4_000),
        ] {
            let entry = directory
                .path
                .join("recovery")
                .join(crate::recovery::autosave::entry::entry_file_name(id));
            fs::OpenOptions::new()
                .write(true)
                .open(entry)
                .unwrap()
                .set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_millis(milliseconds),
                )
                .unwrap();
        }

        let clip_import = import_of(&clip.path_text, false);
        let live_import = import_of(&live.path_text, true);
        let both = [&clip_import, &live_import];
        assert_eq!(
            matched_ids(&recovery, &token, &both),
            [elsewhere, grown, same]
        );
        assert_eq!(matched_ids(&recovery, &token, &[&clip_import]), [same]);
        let elsewhere_import = json!({
            "path": "/clips/elsewhere.mp4", "size": 100, "mtime": 1_700_000_000
        });
        assert!(matched_ids(&recovery, &token, &[&elsewhere_import]).is_empty());
        assert!(matched_ids(&recovery, &token, &[]).is_empty());

        // The recorder writes on: the file grew after its import. The import of the smaller
        // file matches nothing, though the file still holds the revision of the entries.
        fs::write(&live.path, &bytes).unwrap();
        assert_eq!(matched_ids(&recovery, &token, &both), [same]);
        // An import of the grown file reads its grown size: it matches the entries (`Grown`).
        let grown_import = import_of(&live.path_text, true);
        assert_ne!(grown_import["size"], live_import["size"]);
        assert_eq!(
            matched_ids(&recovery, &token, &[&clip_import, &grown_import]),
            [elsewhere, grown, same]
        );

        // The time of the file changed after its import, with the same bytes: the import
        // matches nothing. A new import matches again, as the entries take a later time of a
        // growing file.
        let later = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(u64::try_from(live.mtime).unwrap() + 3_600);
        fs::OpenOptions::new()
            .write(true)
            .open(&live.path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(
            matched_ids(&recovery, &token, &[&clip_import, &grown_import]),
            [same]
        );
        let touched_import = import_of(&live.path_text, true);
        assert_ne!(touched_import["mtime"], grown_import["mtime"]);
        assert_eq!(
            matched_ids(&recovery, &token, &[&clip_import, &touched_import]),
            [elsewhere, grown, same]
        );

        // The recorder started the file again: a new import does not hold the revision of the
        // entries any more.
        let mut restarted = bytes.clone();
        restarted[usize::try_from(live.size).unwrap() - 10] ^= 0xFF;
        fs::write(&live.path, &restarted).unwrap();
        let restarted_import = import_of(&live.path_text, true);
        assert_eq!(
            matched_ids(&recovery, &token, &[&clip_import, &restarted_import]),
            [same]
        );

        // The plain video changed: its size is another, and not the size of the entry
        // `changed`. Neither its old import nor a new one matches.
        fs::write(&clip.path, vec![7u8; 4098]).unwrap();
        assert!(matched_ids(&recovery, &token, &[&clip_import]).is_empty());
        let changed_import = import_of(&clip.path_text, false);
        assert!(matched_ids(&recovery, &token, &[&changed_import]).is_empty());
        // A file that is gone holds nothing.
        fs::remove_file(&live.path).unwrap();
        assert!(matched_ids(&recovery, &token, &[&restarted_import]).is_empty());

        // A process that is not the owner gets no entry.
        let second = Arc::new(Recovery::new(Some(directory.path.join("recovery"))));
        let second_token = second.start().token;
        let answer = tauri::async_runtime::block_on(match_source_autosaves_with(
            Arc::clone(&second),
            second_token,
            imported_sources(Some(&json!([changed_import]))),
            |_path: &str| {},
        ));
        assert!(!answer.owner);
        assert_eq!(answer.status, RecoveryStatus::NotOwner);
        assert!(answer.entries.is_empty());
    }

    /// An FLV recording, at `live.flv` in `directory`, and the canonical text of that path.
    fn live_recording(directory: &TestDirectory, bytes: &[u8]) -> (PathBuf, String) {
        let live = directory.path.join("live.flv");
        fs::write(&live, bytes).unwrap();
        let media = crate::commands::media::validate_media(live.to_str().unwrap()).unwrap();
        (media.path, media.path_text)
    }

    #[test]
    fn one_open_file_answers_every_check_of_a_path() {
        use std::sync::Mutex;

        let directory = TestDirectory::new();
        let bytes = crate::flv::test_support::recording(
            &crate::flv::test_support::RecordingOptions::default(),
        )
        .bytes;
        // `older` is the start of the recording. `restarted` is the whole recording with one
        // byte changed in front of the size of `older`: a file that a recorder started again.
        // It does not hold the revision of `older`.
        let older = bytes[..bytes.len() - 1000].to_vec();
        let mut restarted = bytes.clone();
        restarted[older.len() - 10] ^= 0xFF;

        let (live, live_text) = live_recording(&directory, &older);
        let older_import = import_of(&live_text, true);
        fs::write(&live, &restarted).unwrap();
        let import = import_of(&live_text, true);

        let recovery = Arc::new(Recovery::new(Some(directory.path.join("recovery"))));
        let token = recovery.start().token;
        let older_id = "0000000000000001";
        let current_id = "0000000000000002";
        put_entry(
            &recovery,
            &token,
            older_id,
            project_of_import(&older_import),
        );
        put_entry(&recovery, &token, current_id, project_of_import(&import));
        assert_eq!(matched_ids(&recovery, &token, &[&import]), [current_id]);

        // Between the check of the import and the checks of the entries, a recorder renames
        // the open file away and puts a new file at the path: the start of the recording, which
        // holds `older`. The checks of the entries still read the open file, the file of the
        // import, so the answer does not change.
        let calls = Arc::new(Mutex::new(Vec::new()));
        let replace = {
            let calls = Arc::clone(&calls);
            let live = live.clone();
            let moved = directory.path.join("live-before.flv");
            let older = older.clone();
            move |path: &str| {
                calls.lock().unwrap().push(path.to_owned());
                fs::rename(&live, &moved).unwrap();
                fs::write(&live, &older).unwrap();
            }
        };
        assert_eq!(
            matched_ids_with(&recovery, &token, &[&import], replace),
            [current_id]
        );
        assert_eq!(*calls.lock().unwrap(), [live_text.as_str()]);
        // The new file holds `older`: a check of the entries that opened the path again would
        // have read it and answered `older`. A new import of it matches `older`, and the import
        // of the file that it replaced matches nothing.
        assert!(matched_ids(&recovery, &token, &[&import]).is_empty());
        let new_import = import_of(&live_text, true);
        assert_eq!(matched_ids(&recovery, &token, &[&new_import]), [older_id]);

        // A program writes the open file itself between the steps: it writes the start of the
        // recording into it. The checks of the entries read those bytes, which hold `older`,
        // but after them the open file is no longer the file of the import, so nothing matches.
        fs::write(&live, &restarted).unwrap();
        let import = import_of(&live_text, true);
        assert_eq!(matched_ids(&recovery, &token, &[&import]), [current_id]);
        let rewrite = {
            let live = live.clone();
            move |_path: &str| fs::write(&live, &older).unwrap()
        };
        assert!(matched_ids_with(&recovery, &token, &[&import], rewrite).is_empty());
    }

    /// Two revisions of one size of an FLV at `live.flv`: `FIRST`, a recording, and `OTHER`, the
    /// recording with one byte of its fingerprint changed. The file holds `OTHER`, and each
    /// revision has an entry of its identifier.
    struct RevisionsOfOneSize {
        directory: TestDirectory,
        recovery: Arc<Recovery>,
        token: String,
        /// The bytes of `FIRST`.
        bytes: Vec<u8>,
        /// The offset of the byte that differs between the two revisions.
        changed: usize,
        live: PathBuf,
        live_text: String,
        /// The import of `OTHER`, with its fingerprint.
        import: serde_json::Value,
    }

    const FIRST: &str = "0000000000000001";
    const OTHER: &str = "0000000000000002";

    impl RevisionsOfOneSize {
        fn new() -> Self {
            let directory = TestDirectory::new();
            let bytes = crate::flv::test_support::recording(
                &crate::flv::test_support::RecordingOptions::default(),
            )
            .bytes;
            let mut other = bytes.clone();
            let changed = other.len() - 10;
            other[changed] ^= 0xFF;

            let (live, live_text) = live_recording(&directory, &bytes);
            let first_import = import_of(&live_text, true);
            fs::write(&live, &other).unwrap();
            let import = import_of(&live_text, true);
            assert_eq!(first_import["size"], import["size"]);
            assert_ne!(first_import["fingerprint"], import["fingerprint"]);

            let recovery = Arc::new(Recovery::new(Some(directory.path.join("recovery"))));
            let token = recovery.start().token;
            put_entry(&recovery, &token, FIRST, project_of_import(&first_import));
            put_entry(&recovery, &token, OTHER, project_of_import(&import));
            assert_eq!(matched_ids(&recovery, &token, &[&import]), [OTHER]);
            Self {
                directory,
                recovery,
                token,
                bytes,
                changed,
                live,
                live_text,
                import,
            }
        }

        /// The modification time of the import.
        fn import_time(&self) -> std::time::SystemTime {
            let seconds = u64::try_from(self.import["mtime"].as_i64().unwrap()).unwrap();
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
        }

        /// Asserts that the file at the path has the size and the time of the import.
        fn assert_stat_of_import(&self) {
            let now = crate::commands::media::validate_media(&self.live_text).unwrap();
            assert_eq!(json!(now.size), self.import["size"]);
            assert_eq!(json!(now.mtime), self.import["mtime"]);
        }
    }

    #[test]
    fn a_replacement_with_the_size_and_the_time_of_the_import_matches_nothing() {
        let case = RevisionsOfOneSize::new();
        let (recovery, token) = (&case.recovery, case.token.as_str());

        // A recorder renames the bytes of `FIRST` over the path, with the size and the time of
        // the import. The new bytes hold the entry `FIRST`.
        let replacement = case.directory.path.join("replacement.flv");
        fs::write(&replacement, &case.bytes).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(case.import_time())
            .unwrap();
        fs::rename(&replacement, &case.live).unwrap();
        case.assert_stat_of_import();

        // Only the fingerprint of the import shows that the file is another: the stale import
        // matches nothing.
        assert!(matched_ids(recovery, token, &[&case.import]).is_empty());
        // A new import reads the new bytes, and matches `FIRST`.
        let new_import = import_of(&case.live_text, true);
        assert_eq!(matched_ids(recovery, token, &[&new_import]), [FIRST]);
    }

    #[test]
    fn a_write_in_place_during_the_match_with_the_size_and_the_time_of_the_import_matches_nothing()
    {
        use std::io::{Seek, SeekFrom, Write};

        let case = RevisionsOfOneSize::new();
        let (recovery, token) = (&case.recovery, case.token.as_str());

        // Between the check of the import and the checks of the entries, a program writes the
        // open file itself: it writes the byte of `FIRST` back in place, and gives the file the
        // time of the import again. The checks of the entries read `FIRST`, and only the
        // fingerprint of the import, read again after them, shows that the open file is no
        // longer the file of the import.
        let rewrite = {
            let live = case.live.clone();
            let offset = u64::try_from(case.changed).unwrap();
            let byte = case.bytes[case.changed];
            let time = case.import_time();
            move |_path: &str| {
                let mut opened = fs::OpenOptions::new().write(true).open(&live).unwrap();
                opened.seek(SeekFrom::Start(offset)).unwrap();
                opened.write_all(&[byte]).unwrap();
                opened.set_modified(time).unwrap();
            }
        };
        assert!(matched_ids_with(recovery, token, &[&case.import], rewrite).is_empty());
        case.assert_stat_of_import();
        assert_eq!(fs::read(&case.live).unwrap(), case.bytes);
        // The file now holds `FIRST`: a new import matches it.
        let new_import = import_of(&case.live_text, true);
        assert_eq!(matched_ids(recovery, token, &[&new_import]), [FIRST]);
    }

    #[test]
    fn the_sources_of_the_match_are_the_valid_imports_and_the_first_of_each_path() {
        let path = if cfg!(windows) {
            r"C:\clips\a.mp4"
        } else {
            "/clips/a.mp4"
        };
        let other = if cfg!(windows) {
            r"C:\clips\b.flv"
        } else {
            "/clips/b.flv"
        };
        let fingerprint = json!({ "start": "13", "fnv1a64": "9f3c5a7714e0b2d1" });
        let valid = json!({ "path": path, "size": 10, "mtime": -5 });
        let with_fingerprint =
            json!({ "path": other, "size": 20, "mtime": 7, "fingerprint": fingerprint });
        let argument = json!([
            // Elements that are not valid.
            5,
            null,
            "/clips/a.mp4",
            { "size": 10, "mtime": 1 },
            { "path": 5, "size": 10, "mtime": 1 },
            { "path": "", "size": 10, "mtime": 1 },
            { "path": "clips/a.mp4", "size": 10, "mtime": 1 },
            { "path": path, "size": -1, "mtime": 1 },
            { "path": path, "size": 1.5, "mtime": 1 },
            { "path": path, "size": "10", "mtime": 1 },
            { "path": path, "size": 10 },
            { "path": path, "size": 10, "mtime": "1" },
            { "path": path, "size": 10, "mtime": 1.5 },
            { "path": path, "size": 10, "mtime": 1, "fingerprint": null },
            { "path": path, "size": 10, "mtime": 1, "fingerprint": { "start": "x" } },
            // Sizes and times outside the bounds of the revision of an import.
            { "path": path, "size": 9_007_199_254_740_992_u64, "mtime": 1 },
            { "path": path, "size": 10, "mtime": 9_007_199_254_740_992_i64 },
            { "path": path, "size": 10, "mtime": -9_007_199_254_740_992_i64 },
            // Fingerprints that `project::parse_fingerprint` refuses for the size.
            {
                "path": path, "size": 10, "mtime": 1,
                "fingerprint": { "start": "10", "fnv1a64": "0000000000000000" }
            },
            {
                "path": path, "size": 70_000, "mtime": 1,
                "fingerprint": { "start": "0", "fnv1a64": "0000000000000000" }
            },
            {
                "path": path, "size": 10, "mtime": 1,
                "fingerprint": { "start": "01", "fnv1a64": "0000000000000000" }
            },
            {
                "path": path, "size": 10, "mtime": 1,
                "fingerprint": { "start": "1", "fnv1a64": "00000000000000AB" }
            },
            { "path": path, "size": 10, "mtime": 1, "extra": true },
            // The first valid element of each path counts.
            valid,
            with_fingerprint,
            { "path": path, "size": 99, "mtime": 99 },
        ]);
        let sources = imported_sources(Some(&argument));
        assert_eq!(
            sources,
            vec![
                (
                    path.to_owned(),
                    ExpectedRevision {
                        size: 10,
                        mtime: -5,
                        fingerprint: None,
                    }
                ),
                (
                    other.to_owned(),
                    ExpectedRevision {
                        size: 20,
                        mtime: 7,
                        fingerprint: Some(SourceFingerprint::from_parts(13, 0x9f3c_5a77_14e0_b2d1)),
                    }
                ),
            ]
        );
        for argument in [
            None,
            Some(json!(null)),
            Some(json!({ "path": path })),
            Some(json!([])),
        ] {
            assert!(imported_sources(argument.as_ref()).is_empty());
        }

        // An element whose fingerprint does not parse for its size, or whose size is outside
        // the bounds of an import, does not take its path: the valid element of that path after
        // it counts.
        for broken in [
            json!({
                "path": other, "size": 100, "mtime": 7,
                "fingerprint": { "start": "100", "fnv1a64": "0000000000000000" }
            }),
            json!({ "path": other, "size": 9_007_199_254_740_992_u64, "mtime": 7 }),
        ] {
            assert_eq!(
                imported_sources(Some(&json!([broken, with_fingerprint]))),
                vec![(
                    other.to_owned(),
                    ExpectedRevision {
                        size: 20,
                        mtime: 7,
                        fingerprint: Some(SourceFingerprint::from_parts(13, 0x9f3c_5a77_14e0_b2d1)),
                    }
                )]
            );
        }
    }

    #[test]
    fn the_entries_to_discard_are_the_strings_of_an_array() {
        assert!(discard_ids(None).is_empty());
        assert!(discard_ids(Some(&json!(null))).is_empty());
        assert!(discard_ids(Some(&json!("0000000000000001"))).is_empty());
        assert!(discard_ids(Some(&json!({ "id": "0000000000000001" }))).is_empty());
        assert_eq!(
            discard_ids(Some(&json!(["0000000000000001", 5, null, "x", ["y"]]))),
            ["0000000000000001", "x"]
        );
    }

    #[test]
    fn a_state_writes_the_file_and_then_removes_the_offer() {
        let directory = TestDirectory::new();
        let (recovery, token, current, offer) = written_with_offer(&directory);
        let state = json!({ "projectPath": "/cut.qcproj", "project": project_value() });
        let answer = finish_restore_with(
            &recovery,
            &token,
            ID,
            restore_argument(Some(&json!({ "token": token, "id": ID, "state": state }))),
        );
        assert_eq!(answer.status, RecoveryStatus::Done);
        assert_eq!(answer.current, CurrentFile::Written);
        assert!(current.is_file());
        assert!(!offer.exists());
    }
}
