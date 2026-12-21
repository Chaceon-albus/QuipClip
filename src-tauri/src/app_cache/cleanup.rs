//! The cleanup of the cache directory after each start of the application (ADR 057).
//!
//! One background thread runs [`run_at_start`] once in each run of the application. It runs these
//! steps in this order:
//!
//! 1. The cleanup of the envelope cache (ADR 056).
//! 2. The sweep of the work directories (ADR 055) and the cleanup of the preset test outputs
//!    (ADR 041), in the directory `work`.
//! 3. The same two, at the top of the cache directory, where the builds before ADR 057 put those
//!    files.
//! 4. The removal of `flv-cache`, the FLV cache of the builds before ADR 057, from the application
//!    data directory.
//! 5. The sweep of the install work directories of `ffmpeg` (ADR 059), in the directory `work`.
//! 6. The sweep of the temporary files that a move of the install left in `<local_data>/bin`
//!    (ADR 059).
//! 7. The sweep of the install work directories of the speech model in the directory `work`, and
//!    of the temporary files of `fsutil` in the model directory, both only while the cleanup
//!    holds the exclusive lock of the model (ADR 085, [`crate::speech::model::cleanup`]).
//!
//! A failure in one step writes a log line and does not stop the next step. Steps 2, 3, 5, 6 and 7
//! remove only their own names, and only entries that this process does not use and whose
//! modification time is old enough. So the cleanup never touches the other names at the top of
//! the cache directory, such as the folder of WebView2, nor the programs in `bin`, nor the files
//! of the model.
//!
//! One exception: each sweep of the work directories (steps 2, 3, 5 and 7) first tries again the
//! list of failed removals of this process, whatever their kind and age. That list holds only
//! work directories of an export or of an install of `ffmpeg` whose job ended in this process and
//! whose removal failed (ADR 055). A job can add to it while the cleanup runs, so for example the
//! sweep of the speech model in step 7 can remove such an export directory at once.
//!
//! Two different rules keep an entry that another QuipClip process uses now:
//!
//! - Steps 2, 3, 5 and 6 rely on the age alone: they assume that a job of another process that
//!   still uses an entry is younger than the age of its step. Step 5 is a known case where that
//!   can fail: an install of `ffmpeg` has no total time limit (ADR 059), and its download does not
//!   change the modification time of its work directory. So a download of another process that
//!   runs for more than 24 hours can lose its work directory in step 5, and then fails.
//! - Step 7 runs only while it holds the exclusive lock of the model, which an install of any
//!   process holds for its whole run. It removes nothing when another process holds the lock, or
//!   when the lock file does not exist. Its age of 24 hours is a second guard, not the first.

use super::work::{
    remove_stale_work_directories, EXPORT_WORK_DIRECTORY, FFMPEG_INSTALL_WORK_DIRECTORY,
};
use crate::ffmpeg::capabilities::preset_test::remove_stale_outputs;
use crate::ffmpeg::install::steps::{sweep_bin, STALE_TEMPORARY_FILE_AGE};
use crate::ffmpeg::waveform;
use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

/// The FLV cache of the builds before ADR 057, in the application data directory.
const LEGACY_FLV_CACHE_DIR_NAME: &str = "flv-cache";

/// The directories of the cleanup. `None` stands for a directory that Tauri gives no path for,
/// and the steps that need it do not run.
#[derive(Debug, Clone, Copy, Default)]
pub struct Directories<'a> {
    /// The application data directory.
    pub app_data: Option<&'a Path>,
    /// The application cache directory.
    pub cache_root: Option<&'a Path>,
    /// The directory of the `ffmpeg` download, `<local_data>/bin`.
    pub download_bin: Option<&'a Path>,
    /// The local data directory, `app_local_data_dir()`, which holds the speech model.
    pub local_data: Option<&'a Path>,
}

/// Run the cleanup once.
pub fn run_at_start(directories: Directories<'_>) {
    run_at_start_with(directories, waveform::cache::sweep_once);
}

/// [`run_at_start`] with the cleanup of the envelope cache supplied, so a test does not set the
/// flag of the process that lets that cleanup run only once.
fn run_at_start_with<SweepEnvelopes>(directories: Directories<'_>, sweep_envelopes: SweepEnvelopes)
where
    SweepEnvelopes: FnOnce(&Path) -> io::Result<()>,
{
    let Directories {
        app_data,
        cache_root,
        download_bin,
        local_data,
    } = directories;
    if let Some(cache_root) = cache_root {
        if let Err(error) = sweep_envelopes(cache_root) {
            eprintln!("cache: the cleanup of the envelope cache failed: {error}");
        }
        let work = super::work_directory(cache_root);
        remove_stale_work_directories(&work, EXPORT_WORK_DIRECTORY);
        remove_stale_outputs(&work);
        // Each sweep also tries the failed removals of the process again, so a removal that
        // failed in the sweep of `work` fails once more here, with one more log line.
        remove_stale_work_directories(cache_root, EXPORT_WORK_DIRECTORY);
        remove_stale_outputs(cache_root);
    }
    if let Some(app_data) = app_data {
        let legacy = app_data.join(LEGACY_FLV_CACHE_DIR_NAME);
        if let Err(error) = remove_legacy_flv_cache(&legacy) {
            eprintln!(
                "cache: the old FLV cache {} was not removed: {error}",
                legacy.display()
            );
        }
    }
    if let Some(cache_root) = cache_root {
        remove_stale_work_directories(
            &super::work_directory(cache_root),
            FFMPEG_INSTALL_WORK_DIRECTORY,
        );
    }
    if let Some(download_bin) = download_bin {
        sweep_bin(download_bin, SystemTime::now(), STALE_TEMPORARY_FILE_AGE);
    }
    crate::speech::model::cleanup::run_at_start(local_data, cache_root);
}

/// Remove `path` and everything in it. A directory that does not exist counts as removed.
fn remove_legacy_flv_cache(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    /// Sets the modification time of the directory `path` 25 hours back, old enough for the sweep
    /// of the work directories.
    pub fn age_directory(path: &Path) {
        let mut options = fs::File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, which opening a directory
            // needs.
            options.access_mode(0x0100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        options
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::age_directory;
    use super::*;
    use crate::app_cache::work_directory;
    use crate::flv::test_support::TestDirectory;
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    /// The name of a test output of another process.
    fn other_output_name(sequence: u32) -> String {
        format!(
            "preset-test-{}-{sequence}.tmp",
            std::process::id().wrapping_add(1)
        )
    }

    /// Writes `path` with a modification time two minutes back, old enough for the cleanup of
    /// the test outputs.
    fn write_old_file(path: &Path) {
        fs::write(path, b"left by a quit").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(120))
            .unwrap();
    }

    fn no_envelope_sweep(_: &Path) -> io::Result<()> {
        Ok(())
    }

    /// The directories of a cleanup that has only a cache directory.
    fn only_cache(cache_root: &Path) -> Directories<'_> {
        Directories {
            cache_root: Some(cache_root),
            ..Directories::default()
        }
    }

    #[test]
    fn old_work_directories_go_from_work_and_from_the_top_of_the_cache_directory() {
        let cache = TestDirectory::new();
        let in_work = work_directory(&cache.path).join("export-1-0");
        let at_top = cache.path.join("export-1-1");
        for path in [&in_work, &at_top] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("encoder.graph"), b"null").unwrap();
            age_directory(path);
        }

        run_at_start_with(only_cache(&cache.path), no_envelope_sweep);

        assert!(!in_work.exists());
        assert!(!at_top.exists());
        assert!(work_directory(&cache.path).is_dir());
    }

    #[test]
    fn old_install_work_directories_and_old_temporary_files_in_bin_go() {
        let cache = TestDirectory::new();
        let local = TestDirectory::new();
        let install = work_directory(&cache.path).join("ffmpeg-install-1-0");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join("archive-0.zip"), b"PK").unwrap();
        age_directory(&install);
        let bin = local.path.join("bin");
        fs::create_dir(&bin).unwrap();
        let program = bin.join(crate::ffmpeg::locate::FFMPEG_NAME);
        fs::write(&program, b"a program").unwrap();
        let temporary = bin.join(format!(".{}.tmp-1-0", crate::ffmpeg::locate::FFMPEG_NAME));
        fs::write(&temporary, b"left by a kill").unwrap();
        fs::File::options()
            .write(true)
            .open(&temporary)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
            .unwrap();

        run_at_start_with(
            Directories {
                cache_root: Some(&cache.path),
                download_bin: Some(&bin),
                ..Directories::default()
            },
            no_envelope_sweep,
        );

        assert!(!install.exists());
        assert!(!temporary.exists());
        assert!(program.is_file(), "the programs stay");
    }

    #[test]
    fn the_old_flv_cache_goes_with_all_its_content() {
        let app_data = TestDirectory::new();
        let source = app_data
            .path
            .join(LEGACY_FLV_CACHE_DIR_NAME)
            .join("b204be642dd9f970");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("keyframes.json"), b"{}").unwrap();
        fs::write(source.join("head.flv"), b"FLV").unwrap();
        let kept = ["settings.json", "capabilities.json", "preset-tests.json"];
        for name in kept {
            fs::write(app_data.path.join(name), b"{}").unwrap();
        }
        fs::create_dir(app_data.path.join("bin")).unwrap();

        run_at_start_with(
            Directories {
                app_data: Some(&app_data.path),
                ..Directories::default()
            },
            no_envelope_sweep,
        );

        assert!(!app_data.path.join(LEGACY_FLV_CACHE_DIR_NAME).exists());
        for name in kept {
            assert!(app_data.path.join(name).is_file(), "{name}");
        }
        assert!(app_data.path.join("bin").is_dir());
    }

    #[test]
    fn old_test_outputs_go_from_work_and_from_the_top_of_the_cache_directory() {
        let cache = TestDirectory::new();
        let work = work_directory(&cache.path);
        fs::create_dir(&work).unwrap();
        let in_work = work.join(other_output_name(0));
        let at_top = cache.path.join(other_output_name(1));
        write_old_file(&in_work);
        write_old_file(&at_top);

        run_at_start_with(only_cache(&cache.path), no_envelope_sweep);

        assert!(!in_work.exists());
        assert!(!at_top.exists());
    }

    #[test]
    fn the_other_names_of_the_cache_directory_stay() {
        let cache = TestDirectory::new();
        let web_view = cache.path.join("EBWebView").join("Default");
        fs::create_dir_all(&web_view).unwrap();
        fs::write(web_view.join("Preferences"), b"{}").unwrap();
        let envelope = cache.path.join("waveform").join("1621bb8bcc014199.qcwf");
        fs::create_dir(cache.path.join("waveform")).unwrap();
        fs::write(&envelope, b"QCWF").unwrap();
        let keyframes = cache.path.join("flv").join("2d4ee298045b6b90");
        fs::create_dir_all(&keyframes).unwrap();
        fs::write(keyframes.join("keyframes.json"), b"{}").unwrap();
        // Old, but not a name of the cleanup.
        let unknown = cache.path.join("notes.tmp");
        write_old_file(&unknown);
        // Names of the cleanup, but too young.
        let young: Vec<PathBuf> = [
            cache.path.join("export-1-0"),
            work_directory(&cache.path).join("export-1-0"),
        ]
        .into();
        for path in &young {
            fs::create_dir_all(path).unwrap();
        }
        let young_output = cache.path.join(other_output_name(2));
        fs::write(&young_output, b"a test of another process").unwrap();

        run_at_start_with(only_cache(&cache.path), no_envelope_sweep);

        assert!(web_view.join("Preferences").is_file());
        assert!(envelope.is_file());
        assert!(keyframes.join("keyframes.json").is_file());
        assert!(unknown.is_file());
        assert!(young.iter().all(|path| path.is_dir()));
        assert!(young_output.is_file());
    }

    #[test]
    fn the_envelope_cleanup_gets_the_cache_directory() {
        let cache = TestDirectory::new();
        let swept = RefCell::new(Vec::new());
        run_at_start_with(only_cache(&cache.path), |root| {
            swept.borrow_mut().push(root.to_path_buf());
            Ok(())
        });
        assert_eq!(*swept.borrow(), vec![cache.path.clone()]);
    }

    #[test]
    fn a_failed_envelope_cleanup_does_not_stop_the_next_steps() {
        let app_data = TestDirectory::new();
        let cache = TestDirectory::new();
        fs::create_dir(app_data.path.join(LEGACY_FLV_CACHE_DIR_NAME)).unwrap();
        let at_top = cache.path.join(other_output_name(3));
        write_old_file(&at_top);

        run_at_start_with(
            Directories {
                app_data: Some(&app_data.path),
                cache_root: Some(&cache.path),
                ..Directories::default()
            },
            |_| Err(io::Error::other("the listing failed")),
        );

        assert!(!at_top.exists());
        assert!(!app_data.path.join(LEGACY_FLV_CACHE_DIR_NAME).exists());
    }

    #[test]
    fn missing_directories_and_no_paths_do_nothing() {
        let root = TestDirectory::new();
        let app_data = root.path.join("app-data");
        let cache = root.path.join("cache");
        let local_data = root.path.join("local");
        let swept = RefCell::new(0);
        run_at_start_with(
            Directories {
                app_data: Some(&app_data),
                cache_root: Some(&cache),
                download_bin: Some(&root.path.join("bin")),
                local_data: Some(&local_data),
            },
            |_| {
                *swept.borrow_mut() += 1;
                Ok(())
            },
        );
        run_at_start_with(Directories::default(), |_| {
            unreachable!("no cache directory")
        });
        assert_eq!(*swept.borrow(), 1);
        assert!(!app_data.exists());
        assert!(!cache.exists());
        assert!(!local_data.exists(), "the step of the model makes nothing");
    }

    #[test]
    fn the_step_of_the_speech_model_sweeps_under_the_lock() {
        let cache = TestDirectory::new();
        let local = TestDirectory::new();
        let model = crate::speech::model::manifest::fun_asr_nano().unwrap();
        let paths = crate::speech::model::ModelPaths::new(&local.path, model);
        let install = work_directory(&cache.path).join("speech-model-install-1-0");
        fs::create_dir_all(&install).unwrap();
        age_directory(&install);
        let directories = Directories {
            cache_root: Some(&cache.path),
            local_data: Some(&local.path),
            ..Directories::default()
        };

        // With no lock file, no install ever ran, and the step skips the sweep.
        run_at_start_with(directories, no_envelope_sweep);
        assert!(install.is_dir());

        // An earlier install made the lock file. Another open file holds the lock now.
        let held = crate::speech::model::lock::ModelLock::shared(&paths).unwrap();
        run_at_start_with(directories, no_envelope_sweep);
        assert!(install.is_dir());
        drop(held);

        run_at_start_with(directories, no_envelope_sweep);
        assert!(!install.exists());
    }
}
