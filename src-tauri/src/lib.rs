pub mod app_cache;
mod asset_protocol;
pub mod build_info;
pub mod commands;
pub mod cue_trace;
pub mod download;
pub mod ffmpeg;
pub mod flv;
pub mod fsutil;
mod main_window;
pub mod mcp;
#[cfg(target_os = "macos")]
mod menu;
pub mod procutil;
pub mod project;
pub mod recovery;
pub mod settings;
pub mod speech;
pub mod time;
#[cfg(target_os = "macos")]
mod traffic_lights;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

/// The label of the main window, as the configuration files and `capabilities/default.json`
/// name it. `main_window` builds this window, and on macOS the command items of `menu` send
/// their events to it. The exit handler sends the quit request to it alone, because only its
/// frontend runs the quit decision (ADR 027).
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";

/// The label of the Settings window, which Rust builds on request. See
/// `commands::settings_window`.
pub(crate) const SETTINGS_WINDOW_LABEL: &str = commands::settings_window::SETTINGS_WINDOW_LABEL;

/// The label of the subtitle window, which Rust builds on request on macOS and on Windows (ADR 091,
/// ADR 092). See `commands::subtitles_window`.
pub(crate) const SUBTITLES_WINDOW_LABEL: &str = commands::subtitles_window::SUBTITLES_WINDOW_LABEL;

/// The label of the AI window, which Rust builds on request. See `commands::ai_window`.
pub(crate) const AI_WINDOW_LABEL: &str = commands::ai_window::AI_WINDOW_LABEL;

/// How long an application exit waits for a running export to stop.
///
/// The wait covers one poll of the cancel flag by the export supervisor
/// (`commands::export::run::PROGRESS_POLL_INTERVAL`, a tenth of a second), the kill and reap of the
/// `ffmpeg` child, the join of its two pipe reader threads, the deletion of the reserved
/// temporary file, and the removal of the work directory (ADR 055), which waits at most
/// `WORK_DIRECTORY_REMOVAL_BUDGET` on Windows. Five seconds is far above that sum and short
/// enough that a quit still feels like a quit.
///
/// A run whose preparation is blocked in the file system frees the slot after
/// `commands::export::PREPARATION_CANCEL_GRACE` and one `PREPARATION_POLL`, which a test below
/// holds below this budget.
///
/// It is a bound and not a wait for the slot: an exit that could be delayed indefinitely is
/// worse than an orphaned process, because only the user can end it. Whatever has not
/// finished by then is left to the operating system, exactly as it was before this handler
/// existed. Windows ends the child processes with the application (ADR 093). macOS and Linux let
/// them run on.
const EXIT_CANCEL_BUDGET: Duration = Duration::from_secs(5);

/// How often the exit handler looks at the export slot while it waits.
const EXIT_CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long the exit waits at least for the start of a child process that is under way (ADR 093).
///
/// An export that never stops uses the whole [`EXIT_CANCEL_BUDGET`]. This wait comes after it, and
/// a start needs a few milliseconds. With no time left for it, the exit would leave a process behind
/// that nothing ends.
#[cfg(windows)]
const EXIT_START_WAIT: Duration = Duration::from_millis(500);

/// The one exit wait of the process (ADR 017, ADR 027).
///
/// An exit can pass through two handlers: a confirmed `ExitRequested`, and then `Exit`. Each
/// one stops the export and waits. Without a shared deadline, an export that never stops
/// would hold the exit for the budget twice.
static EXIT_WAIT: ExitWait = ExitWait::new();

/// One deadline for every exit wait, and one log line for each kind of wait that ran out: the
/// export, and the Export Frame command (ADR 069).
struct ExitWait {
    deadline: OnceLock<Instant>,
    /// The milliseconds that [`Self::spend`] takes from the budget.
    spent: AtomicU64,
    reported: AtomicBool,
    frame_reported: AtomicBool,
}

impl ExitWait {
    const fn new() -> Self {
        Self {
            deadline: OnceLock::new(),
            spent: AtomicU64::new(0),
            reported: AtomicBool::new(false),
            frame_reported: AtomicBool::new(false),
        }
    }

    /// Runs a stop that can wait before the deadline is set, and takes its time from the budget.
    ///
    /// This does not set the deadline, because the close of the main window runs such a stop too. The
    /// exit follows that close, but a window that fails to close can hold it back for any time. A
    /// deadline from the close could then have passed, and the exit would not wait for the export.
    fn spend(&self, stop: impl FnOnce()) {
        let started = Instant::now();
        stop();
        let spent = started.elapsed().as_millis() as u64;
        self.spent.fetch_add(spent, Ordering::SeqCst);
    }

    /// The deadline of the exit. The first call sets it to `now + budget`, less the time of
    /// [`Self::spend`], and every later call returns that same deadline, so a later wait gets only
    /// what remains of the budget.
    fn deadline(&self, now: Instant, budget: Duration) -> Instant {
        *self.deadline.get_or_init(|| {
            let spent = Duration::from_millis(self.spent.load(Ordering::SeqCst));
            now + budget.saturating_sub(spent)
        })
    }

    /// The deadline of the wait for the start of a child process: [`Self::deadline`], but at least
    /// [`EXIT_START_WAIT`] from `now`.
    #[cfg(windows)]
    fn start_deadline(&self, now: Instant, budget: Duration) -> Instant {
        self.deadline(now, budget).max(now + EXIT_START_WAIT)
    }

    /// True for the first caller only, so a wait that ran out is logged once.
    fn take_report(&self) -> bool {
        !self.reported.swap(true, Ordering::SeqCst)
    }

    /// [`Self::take_report`] for the wait for the Export Frame command.
    fn take_frame_report(&self) -> bool {
        !self.frame_reported.swap(true, Ordering::SeqCst)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // The handler of the `asset` protocol of the preview (ADR 075). Tauri does not register
        // its own handler for a scheme that the application registers. The scope stays the
        // asset scope of Tauri (ADR 003).
        .register_asynchronous_uri_scheme_protocol(asset_protocol::SCHEME, asset_protocol::handle)
        // The one export slot for the whole application (ADR 016). `ExportRegistry::begin`
        // takes `self: &Arc<Self>`, because the `ExportSlot` it hands out owns a reference to
        // the registry and outlives the command that claimed it, so the managed value is the
        // `Arc` itself rather than the registry.
        .manage(Arc::new(ffmpeg::export::ExportRegistry::default()))
        // The one slot of the Export Frame command (ADR 069), apart from the export queue. The
        // blocking thread of the command owns its slot, so the managed value is the `Arc`.
        .manage(Arc::new(ffmpeg::export::frame::FrameExports::default()))
        // The remux windows of the preview, one for each lane (ADR 046). The commands share it
        // with the threads of each window, so the managed value is the `Arc`.
        .manage(Arc::new(ffmpeg::preview::PreviewWindows::default()))
        // The one slot of the audio envelope jobs (ADR 056). The job threads share it with the
        // commands, so the managed value is the `Arc`.
        .manage(Arc::new(ffmpeg::waveform::registry::WaveformJobs::default()))
        // The one slot of the measurements of loudness (ADR 061), apart from the slot of the
        // envelope. The job threads share it with the commands, so the managed value is the `Arc`.
        .manage(Arc::new(ffmpeg::loudness::registry::LoudnessJobs::default()))
        // The reads of the output size for the export dialog (ADR 104). One counts at a time.
        .manage(Arc::new(commands::output_size::OutputSizeReads::default()))
        // The one slot of the install of ffmpeg (ADR 059). The job thread shares it with the
        // commands, so the managed value is the `Arc`.
        .manage(Arc::new(ffmpeg::install::registry::InstallJobs::default()))
        // The one slot of the install of the speech model (ADR 085), apart from the slot of
        // ffmpeg, so both installs can run at the same time. The job thread shares it with the
        // commands, so the managed value is the `Arc`.
        .manage(Arc::new(speech::model::install::ModelInstallJobs::default()))
        // The probe service of the Apple worker (ADR 085): one probe at a time, and the last
        // result for the life of the process. The probe thread shares it with the command, so the
        // managed value is the `Arc`.
        .manage(Arc::new(speech::apple::service::ProbeService::for_worker()))
        // The one slot of the recognitions of speech (ADR 085), apart from the other slots. The
        // job threads share it with the commands, so the managed value is the `Arc`.
        .manage(Arc::new(
            speech::recognition::registry::RecognitionJobs::default(),
        ))
        // The destination of the last published export. The show command reads the path from
        // here, so the web view names a run and never a path.
        .manage(commands::export_output::PublishedExports::default())
        // The journal of the export runs. Every export event goes through it and gets its
        // sequence number there.
        .manage(commands::export_journal::ExportJournal::default())
        // Whether the user confirmed the quit (ADR 027). The exit handler below reads it.
        .manage(commands::quit::QuitGate::default())
        // The request that the page of the Settings window takes when it loads or navigates.
        .manage(commands::settings_window::SettingsWindowState::default())
        // The newest list of the subtitle window, and the order of its messages (ADR 091).
        .manage(commands::subtitles_window::state::SubtitlesWindowState::default())
        // The requests of the subtitle window that wait for the main window (ADR 094).
        .manage(commands::subtitles_window::requests::SubtitlesRequests::default())
        // The one save of subtitles that can run at a time (ADR 094).
        .manage(commands::subtitles::SaveSlot::default())
        // The openings of the AI window. The setup hook below makes the MCP service that it shows.
        .manage(commands::ai_window::AiWindowState::default())
        // The Settings window does not outlive the main window. A main window closes only
        // through `confirm_quit`, which ends the application, or with no frontend to cancel
        // the close, for example because its page never loaded. In the second case the
        // Settings window would stay open alone, and the application would keep running
        // behind a window that cannot open a video or export one. The destroy closes the window
        // with no close request, so an unsaved preset draft asks nothing: the window that
        // runs the quit decision is gone.
        //
        // When the Settings window is destroyed, its page cannot report that its preset draft
        // is gone, so Rust does it for the quit guard of the main window (ADR 027).
        // A new page in the main window, as after a reload or a crash of its content process, no
        // longer reads the remux windows of the page before it, and Tauri still delivers to a
        // channel of that page. The windows stop (ADR 046).
        .on_page_load(|webview, payload| {
            // A new page of the Settings window no longer reads the channel of the install of
            // the page before it, and the install belongs to that page (ADR 059). It stops, and
            // the late requests of the old page are refused. So does the install of the speech
            // model (ADR 085).
            if webview.label() == SETTINGS_WINDOW_LABEL
                && payload.event() == tauri::webview::PageLoadEvent::Started
            {
                cancel_settings_page_install(webview.app_handle());
            }
            if webview.label() == MAIN_WINDOW_LABEL
                && payload.event() == tauri::webview::PageLoadEvent::Started
            {
                // The page numbers its requests in microseconds since the Unix epoch, so every
                // request of the new page lies above this floor and every late one of the old
                // page below it.
                let floor = page_floor();
                if let Some(windows) = webview
                    .app_handle()
                    .try_state::<Arc<ffmpeg::preview::PreviewWindows>>()
                {
                    windows.cancel_all(floor);
                }
                // The envelope job of the old page stops too, and its late requests are refused
                // (ADR 056).
                if let Some(jobs) = webview
                    .app_handle()
                    .try_state::<Arc<ffmpeg::waveform::registry::WaveformJobs>>()
                {
                    jobs.cancel_all(floor);
                }
                // So does the measurement of loudness of the old page (ADR 061).
                if let Some(jobs) = webview
                    .app_handle()
                    .try_state::<Arc<ffmpeg::loudness::registry::LoudnessJobs>>()
                {
                    jobs.cancel_all(floor);
                }
                // And its read of the output size (ADR 104).
                if let Some(reads) = webview
                    .app_handle()
                    .try_state::<Arc<commands::output_size::OutputSizeReads>>()
                {
                    reads.stop_below(floor);
                }
                // And the recognition of speech of the old page (ADR 085).
                if let Some(jobs) = webview
                    .app_handle()
                    .try_state::<Arc<speech::recognition::registry::RecognitionJobs>>()
                {
                    jobs.cancel_all(floor);
                }
                // The new page has a new recovery session, so each late command of the old page
                // changes nothing (ADR 073). This only changes the token: it does not wait for a
                // command that runs.
                if let Some(recovery) = webview.app_handle().try_state::<Arc<recovery::Recovery>>()
                {
                    recovery.start_session();
                }
                // The subtitle window shows the list of the old page, and only that page could
                // answer its jumps. The window goes, and so do the late lists of the old page
                // (ADR 091).
                commands::subtitles_window::main_page_loaded(webview.app_handle(), floor);
            }
        })
        .on_window_event(|window, event| {
            // On macOS, the level of the subtitle window follows the focus of every window
            // (ADR 091). On Windows, this does nothing (ADR 092).
            if matches!(
                event,
                tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Destroyed
            ) {
                commands::subtitles_window::update_level(window.app_handle());
            }
            if window.label() == SUBTITLES_WINDOW_LABEL
                && matches!(event, tauri::WindowEvent::Destroyed)
            {
                commands::subtitles_window::window_closed(window.app_handle());
            }
            if window.label() == SETTINGS_WINDOW_LABEL
                && matches!(event, tauri::WindowEvent::Destroyed)
            {
                commands::settings_window::report_draft_cleared(window.app_handle());
                // The installs belong to the Settings window, so its close cancels them, with no
                // question (ADR 059, ADR 085).
                cancel_settings_page_install(window.app_handle());
            }
            if window.label() == MAIN_WINDOW_LABEL && matches!(event, tauri::WindowEvent::Destroyed)
            {
                // The page that read the remux windows is gone with its window (ADR 046), and so
                // is the page of the envelope job (ADR 056).
                stop_preview_windows(window.app_handle());
                stop_waveform_jobs(window.app_handle());
                stop_loudness_jobs(window.app_handle());
                stop_output_size_reads(window.app_handle());
                stop_speech_recognition(window.app_handle());
                // The MCP service and its window end with the main window. A close of the AI window
                // alone leaves the service on.
                stop_mcp_service(window.app_handle());
                commands::ai_window::main_window_ended(window.app_handle());
                if let Some(settings) = window
                    .app_handle()
                    .get_webview_window(SETTINGS_WINDOW_LABEL)
                {
                    if let Err(error) = settings.destroy() {
                        eprintln!("window: the settings window was not closed: {error}");
                    }
                }
                // The subtitle window goes with the page that owns its list, and it does not open
                // again (ADR 091). On Windows, the main window owns it, so the system destroyed it
                // already (ADR 092).
                commands::subtitles_window::main_window_ended(window.app_handle());
            }
        });

    // The default macOS menu with a Quit item that raises `ExitRequested` (ADR 027). The
    // default Quit item raises only `Exit`, which cannot be prevented. The menu also holds the
    // Open and Export items, which send their action to the frontend, and the Settings
    // item, which opens the Settings window. See `menu`.
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(menu::build_app_menu)
        .on_menu_event(menu::handle_menu_event);

    let builder = builder.setup(|app| {
        // Tauri runs this hook on the main thread before the event loop handles any IPC
        // request, and the hook builds the main window as its last step. So the first
        // discovery already searches the download directory of ADR 059.
        if let Ok(directory) = app.path().app_local_data_dir() {
            ffmpeg::locate::set_local_data_directory(directory);
        }
        // The trace of the frame step cue goes to the log directory of the application
        // (ADR 077). With no such directory, the trace writes nothing.
        if let Ok(directory) = app.path().app_log_dir() {
            cue_trace::set_directory(directory);
        }
        // The recovery of ADR 073 and its autosave entries (ADR 089), in the directory
        // `recovery` of the data directory that holds the settings file (ADR 013). With no data
        // directory, the process is never the owner. The commands and the page load share it,
        // so the managed value is the `Arc`.
        let recovery_directory = app
            .path()
            .app_data_dir()
            .ok()
            .map(|directory| directory.join("recovery"));
        app.manage(Arc::new(recovery::Recovery::new(recovery_directory)));
        // The reads of the project for the tools of the MCP service. The main window of this
        // process gets them with `take_mcp_read`, and `answer_mcp_read` brings the answers back. So
        // the service and the commands share them.
        let project_requests = mcp::ProjectRequests::for_app(app.handle());
        app.manage(project_requests.clone());
        // The MCP service, which is off until the user turns it on in the AI window. The task of
        // its server shares it with the commands, so the managed value is the `Arc`.
        let windows = app.handle().clone();
        app.manage(Arc::new(mcp::McpService::new(
            project_requests,
            move || {
                commands::mcp::announce_change(&windows);
            },
        )));
        // No configuration file creates the main window. This hook builds it at the size that
        // lets a 16:9 picture fill the preview on this screen (ADR 081), and on macOS with the
        // position of the window buttons that centres them on this macOS version (ADR 020).
        // See `main_window` and `traffic_lights`. The build comes after the state above, which
        // the page of the window reads when it loads.
        main_window::create(app)?;
        Ok(())
    });

    let application = builder
        .invoke_handler(tauri::generate_handler![
            commands::capabilities::start_capability_probe,
            commands::preset_test::test_preset,
            commands::preset_test::preset_test_results,
            commands::export::start_export,
            commands::export::cancel_export,
            commands::frame_export::export_frame,
            commands::export_journal::export_queue_snapshot,
            commands::export_output::reveal_export_output,
            commands::media::import_media,
            commands::media::read_source_revision,
            commands::project::load_project,
            commands::project::save_project,
            commands::quit::confirm_quit,
            commands::recovery::start_recovery,
            commands::recovery::list_autosaves,
            commands::recovery::write_autosave,
            commands::recovery::remove_autosave,
            commands::recovery::read_autosave,
            commands::recovery::match_source_autosaves,
            commands::recovery::find_project_autosave,
            commands::window_border::set_window_border_theme,
            commands::settings::load_settings,
            commands::settings::save_settings,
            commands::settings::restore_default_presets,
            commands::settings::reset_settings,
            commands::settings_window::open_settings_window,
            commands::settings_window::take_settings_window_request,
            commands::settings_window::close_settings_window,
            commands::settings_window::report_settings_draft,
            commands::preferences::broadcast_preference,
            commands::preview::open_preview_window,
            commands::preview::ack_preview_window,
            commands::preview::close_preview_window,
            commands::cue_trace::record_cue_trace,
            commands::waveform::start_waveform,
            commands::waveform::cancel_waveform,
            commands::waveform::waveform_cache_usage,
            commands::waveform::clear_waveform_cache,
            commands::loudness::start_loudness_measurement,
            commands::loudness::cancel_loudness_measurement,
            commands::build_info::build_info,
            commands::ffmpeg_install::ffmpeg_download_offer,
            commands::ffmpeg_install::start_ffmpeg_install,
            commands::ffmpeg_install::cancel_ffmpeg_install,
            commands::speech_model::speech_model_offer,
            commands::speech_model::start_speech_model_install,
            commands::speech_model::cancel_speech_model_install,
            commands::speech_model::remove_speech_model,
            commands::speech_status::speech_engine_status,
            commands::speech_recognition::start_speech_recognition,
            commands::speech_recognition::cancel_speech_recognition,
            commands::subtitles::save_subtitles,
            commands::subtitles::open::open_subtitle_file,
            commands::export_piece_starts::export_piece_starts,
            commands::output_size::read_output_size,
            commands::output_size::stop_output_size,
            commands::subtitles_window::open_subtitles_window,
            commands::subtitles_window::update_subtitles_window,
            commands::subtitles_window::set_current_subtitle,
            commands::subtitles_window::read_subtitle_list,
            commands::subtitles_window::read_current_subtitle,
            commands::subtitles_window::jump_to_subtitle,
            commands::subtitles_window::run_subtitles_shortcut,
            commands::subtitles_window::ask_main_window,
            commands::subtitles_window::take_subtitles_request,
            commands::subtitles_window::answer_subtitles_request,
            commands::subtitles_window::close_subtitles_window,
            commands::ai_window::open_ai_window,
            commands::ai_window::fit_ai_window,
            commands::ai_window::close_ai_window,
            commands::mcp::read_mcp_status,
            commands::mcp::set_mcp_enabled,
            commands::mcp::choose_mcp_folder,
            commands::mcp::rotate_mcp_token,
            commands::mcp::read_mcp_token,
            commands::mcp::read_mcp_pairing,
            commands::mcp::refresh_mcp_code,
            commands::mcp::revoke_mcp_connection,
            commands::mcp::mcp_bridge_command,
            commands::mcp::take_mcp_read,
            commands::mcp::answer_mcp_read
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    // Built rather than run, for the exit events alone. The export worker is a detached
    // thread, so when `main` returns nothing unwinds it: neither the guard that kills and
    // reaps `ffmpeg` nor the guard that deletes the reserved temporary file runs. The file is
    // then never renamed and never removed. On macOS and Linux, the child is reparented and
    // keeps encoding gigabytes into it. Windows ends the child with the application (ADR 093).
    //
    // `ExitRequested` is the event to act on: it comes while the windows are still open, and
    // it can be prevented. `Exit` is the fallback for the exits that raise nothing else: the
    // Dock Quit and a logout on macOS, which send `terminate:`, and the end of a Windows
    // session. No dialog can run there, so it only stops the export.
    application.run(|handle, event| match event {
        tauri::RunEvent::ExitRequested { code, api, .. } => {
            // ADR 027: a quit that the user has not confirmed goes to the frontend first,
            // because only the frontend knows whether the quit loses work. The export keeps
            // running while the frontend asks. A missing gate counts as confirmed, because
            // `confirm_quit` could then never set it and every quit would be refused. A
            // restart counts as confirmed too: Tauri ignores `prevent_exit` for it, so a
            // prevented restart would skip the export cancel below and still exit.
            let confirmed = code == Some(tauri::RESTART_EXIT_CODE)
                || handle
                    .try_state::<commands::quit::QuitGate>()
                    .is_none_or(|gate| gate.is_confirmed());
            // Only the main window runs the decision, so only an open main window can answer,
            // and the request goes to it alone. The Settings window neither holds the exit nor
            // answers it.
            let main_window_open = handle.get_webview_window(MAIN_WINDOW_LABEL).is_some();
            if commands::quit::should_prevent_exit(confirmed, main_window_open) {
                match handle.emit_to(MAIN_WINDOW_LABEL, commands::quit::QUIT_REQUESTED_EVENT, ()) {
                    Ok(()) => {
                        api.prevent_exit();
                        return;
                    }
                    // An exit that nobody was asked about would never continue, so an event
                    // that cannot be sent lets the exit continue as ADR 017 describes.
                    Err(error) => eprintln!("quit: the quit request was not sent: {error}"),
                }
            }
            stop_preview_windows(handle);
            stop_waveform_jobs(handle);
            stop_loudness_jobs(handle);
            stop_output_size_reads(handle);
            stop_speech_recognition(handle);
            stop_mcp_service(handle);
            stop_ffmpeg_install(handle);
            stop_speech_model_install(handle);
            stop_apple_speech_probe(handle);
            stop_export_before_exit(handle);
        }
        // After an `ExitRequested` that was not prevented, the export was already asked to
        // stop and the deadline is already set, so this call waits only for what remains of
        // the budget. An exit that passes through both handlers waits at most
        // `EXIT_CANCEL_BUDGET` in total, with the wait of the first `stop_mcp_service`. On
        // Windows, the last step can add `EXIT_START_WAIT`.
        tauri::RunEvent::Exit => {
            stop_preview_windows(handle);
            stop_waveform_jobs(handle);
            stop_loudness_jobs(handle);
            stop_output_size_reads(handle);
            stop_speech_recognition(handle);
            stop_mcp_service(handle);
            stop_ffmpeg_install(handle);
            stop_speech_model_install(handle);
            stop_apple_speech_probe(handle);
            stop_export_before_exit(handle);
            // Last, because a thread that one of the calls above stops can still start a process.
            #[cfg(windows)]
            stop_child_starts_before_exit();
        }
        // The cleanup at start of the cache directory and of the old FLV cache runs once in each
        // run of the application, off the main thread, also when the user never shows an
        // envelope or exports (ADR 056, ADR 057).
        tauri::RunEvent::Ready => {
            let app_data = handle.path().app_data_dir().ok();
            let cache_root = handle.path().app_cache_dir().ok();
            let download_bin = ffmpeg::locate::download_directory();
            let local_data = handle.path().app_local_data_dir().ok();
            let spawned = std::thread::Builder::new()
                .name("cache-cleanup".to_owned())
                .spawn(move || {
                    app_cache::cleanup::run_at_start(app_cache::cleanup::Directories {
                        app_data: app_data.as_deref(),
                        cache_root: cache_root.as_deref(),
                        download_bin: download_bin.as_deref(),
                        local_data: local_data.as_deref(),
                    });
                });
            if let Err(error) = spawned {
                eprintln!("cache: the cleanup did not start: {error}");
            }
        }
        _ => {}
    });
}

/// Kill the FFmpeg processes of the preview remux windows and refuse new ones (ADR 046, ADR 017
/// amendment). A window writes no file, so the exit waits for nothing more.
fn stop_preview_windows(handle: &tauri::AppHandle) {
    if let Some(windows) = handle.try_state::<Arc<ffmpeg::preview::PreviewWindows>>() {
        windows.close_for_exit();
    }
}

/// Kill the process of the envelope job and refuse new jobs (ADR 056, ADR 017 amendment). The
/// job writes its cache file only at its end, so the exit waits for nothing more.
fn stop_waveform_jobs(handle: &tauri::AppHandle) {
    if let Some(jobs) = handle.try_state::<Arc<ffmpeg::waveform::registry::WaveformJobs>>() {
        jobs.close_for_exit();
    }
}

/// Kill the process of the measurement of loudness and refuse new ones (ADR 061, ADR 017
/// amendment). The measurement reserves no output file. It writes its work directory, and for an
/// FLV source the shared keyframe cache (ADR 057), which it replaces in one atomic step. So the
/// exit waits for nothing more and gives it no part of its budget. A work directory that a kill
/// leaves is removed by the sweep of the export kind after 24 h.
fn stop_loudness_jobs(handle: &tauri::AppHandle) {
    if let Some(jobs) = handle.try_state::<Arc<ffmpeg::loudness::registry::LoudnessJobs>>() {
        jobs.close_for_exit();
    }
}

/// Stop the read of the output size and refuse new ones (ADR 104). It writes what a measurement of
/// loudness writes, so the exit waits for nothing more here either.
fn stop_output_size_reads(handle: &tauri::AppHandle) {
    if let Some(reads) = handle.try_state::<Arc<commands::output_size::OutputSizeReads>>() {
        reads.close_for_exit();
    }
}

/// Cancel the recognition of speech and refuse new ones (ADR 085, ADR 017 amendment). The cancel
/// sends the kill to the audio process of FFmpeg and to the worker that the job holds, and does
/// not wait for their end. A process that the job starts after the cancel gets the kill when the
/// job takes it. A recognition writes no output file: it writes its work directory, and for an FLV
/// source the shared keyframe cache (ADR 057), which it replaces in one atomic step. So the exit
/// waits for nothing more and gives it no part of its budget. The system frees the shared lock of
/// the model when the process of QuipClip ends.
fn stop_speech_recognition(handle: &tauri::AppHandle) {
    if let Some(jobs) = handle.try_state::<Arc<speech::recognition::registry::RecognitionJobs>>() {
        jobs.close_for_exit();
    }
}

/// End the access to the MCP service and refuse a later start. The service writes nothing, so the
/// exit does not wait for its connections, which the system closes with the process at the latest.
///
/// The first call can wait for a short time for a start of the decoder that is under way, so that its
/// process gets the kill. That time comes out of [`EXIT_CANCEL_BUDGET`], also when the close of the
/// main window makes the call. A later call does not wait.
fn stop_mcp_service(handle: &tauri::AppHandle) {
    if let Some(service) = handle.try_state::<Arc<mcp::McpService>>() {
        EXIT_WAIT.spend(|| service.close_for_exit());
    }
}

/// Cancel the install of ffmpeg and refuse new ones (ADR 059, ADR 017 amendment). The install
/// writes into its `bin` directory only by a rename, so the exit waits for nothing more.
fn stop_ffmpeg_install(handle: &tauri::AppHandle) {
    if let Some(jobs) = handle.try_state::<Arc<ffmpeg::install::registry::InstallJobs>>() {
        jobs.close_for_exit();
    }
}

/// Cancel the install of the speech model and refuse new ones (ADR 085, ADR 017 amendment). The
/// exit does not wait for the install, so the process can end at any point of it. A cancel stops
/// the download, but the end steps do not see a cancel.
///
/// The guarantee is about the two files of the model and the completion file `installed.json`,
/// not about the model directory. The model is available only with a valid completion file. An
/// install starts only when the model is not available, and its end steps:
///
/// 1. make the model directory when it is missing,
/// 2. delete the completion file,
/// 3. move the two files in: a rename, or across two volumes a copy into a temporary file of
///    `fsutil` in the model directory and then a rename,
/// 4. write the completion file last, atomically.
///
/// So an exit before the end of step 4 leaves a model that is not available, and an exit after it
/// leaves a model that is available with both files complete. An exit can change the directory
/// while the model stays not available: a first install that ends after step 1 leaves an empty
/// directory, so the state goes from `Missing` to `Incomplete`, and the preparation can remove old
/// temporary files of `fsutil` from the directory. A model that is not available can be installed
/// again, and an incomplete one can also be removed. A temporary file that a copy leaves goes in
/// the cleanup at start after 24 hours, under the lock of the model. The system frees the lock
/// when the process ends.
fn stop_speech_model_install(handle: &tauri::AppHandle) {
    if let Some(jobs) = handle.try_state::<Arc<speech::model::install::ModelInstallJobs>>() {
        jobs.close_for_exit();
    }
}

/// Kill the process of the Apple worker that the probe service knows, and reserve no probe after
/// this (ADR 085, ADR 017 amendment). A probe writes nothing, so the exit does not wait for its
/// end and gives it no part of its budget. It does not wait for a start of the worker that is
/// under way either: the service knows a process only after its publish, after the start, and
/// the probe thread kills a process that it publishes after the exit. QuipClip can end before
/// that publish, and the process then outlives QuipClip. It ends by itself only when it comes to
/// its write of the probe line: the write to the closed pipe fails with EPIPE, and it exits with
/// 2. A process that hangs before that write outlives QuipClip with no limit. A request that
/// waits for a killed probe gets a failure. A worker that exited with 0 before the exit can still
/// give its report.
fn stop_apple_speech_probe(handle: &tauri::AppHandle) {
    if let Some(probes) = handle.try_state::<Arc<speech::apple::service::ProbeService>>() {
        probes.close_for_exit();
    }
}

/// Cancel the install of ffmpeg and the install of the speech model of the page of the Settings
/// window, at a reload or a close of that window, and refuse the late requests of that page
/// (ADR 059, ADR 085).
fn cancel_settings_page_install(handle: &tauri::AppHandle) {
    let floor = page_floor();
    if let Some(jobs) = handle.try_state::<Arc<ffmpeg::install::registry::InstallJobs>>() {
        jobs.cancel_all(floor);
    }
    if let Some(jobs) = handle.try_state::<Arc<speech::model::install::ModelInstallJobs>>() {
        jobs.cancel_all(floor);
    }
}

/// The time now in microseconds since the Unix epoch. A page numbers its requests on the same
/// clock, so every request of a page that loads after this lies above it, and every late one of
/// the page before lies below it.
fn page_floor() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_micros() as u64)
        .unwrap_or(0)
}

/// Stops a running export before the process ends, and waits until the exit deadline
/// (ADR 017).
///
/// This runs on the event loop thread and blocks it. The export never needs that thread to
/// stop: the worker is a thread of its own, it kills and reaps `ffmpeg` and deletes the
/// reserved file with plain system calls, and its progress events only queue a message for
/// the event loop, which does not wait for an answer. A run that is still preparing runs on a
/// helper thread that the export thread watches. The export thread reports the cancel within
/// `commands::export::PREPARATION_CANCEL_GRACE`, also when the helper is blocked, and drops its
/// slot there.
///
/// Every call shares the deadline of [`EXIT_WAIT`], which the first call sets to
/// `EXIT_CANCEL_BUDGET` from then, less the time that [`stop_mcp_service`] took. A second call
/// therefore returns at once when the slot is free, and otherwise waits only for what remains.
fn stop_export_before_exit(handle: &tauri::AppHandle) {
    // ADR 069: the Export Frame command is asked to stop first, so it stops while the wait for
    // the export runs, and then its own wait takes what remains of the same deadline.
    let frames = handle.try_state::<Arc<ffmpeg::export::frame::FrameExports>>();
    if let Some(frames) = &frames {
        frames.close_for_exit();
    }
    let frame_running = frames.as_ref().is_some_and(|frames| frames.is_running());
    let Some(registry) = handle.try_state::<Arc<ffmpeg::export::ExportRegistry>>() else {
        stop_frame_export_before_exit(frames.as_deref());
        return;
    };
    if registry.active_run_id().is_some() || frame_running {
        // The blocked event loop cannot draw, so a window left on screen would sit frozen for
        // up to the whole budget (ADR 027). The call runs on this thread, so the window hides
        // before the wait starts. A window that fails to hide changes nothing else.
        for window in handle.webview_windows().values() {
            let _ = window.hide();
        }
    }
    // The answer is not discarded. A wait that ran out leaves a reserved temporary file behind,
    // and on macOS and Linux an `ffmpeg` child too (ADR 093). That is the one outcome of this
    // handler worth a line in the log a user can send back with a report of an orphaned process
    // or a stray file.
    if stop_export_within_deadline(&registry, &EXIT_WAIT, Instant::now(), EXIT_CANCEL_BUDGET) {
        eprintln!("quit: the export slot was still held after {EXIT_CANCEL_BUDGET:?}");
    }
    stop_frame_export_before_exit(frames.as_deref());
}

/// Refuses every later start of a child process, and waits for the start that is under way
/// (ADR 093, ADR 017 amendment).
///
/// Windows ends each child process with the application, but only when the process is in its job
/// object. An exit during a start would leave a process that never runs and that nothing ends. A
/// start takes a few milliseconds. The wait takes at most what remains of the budget, or
/// [`EXIT_START_WAIT`] when that is longer.
#[cfg(windows)]
fn stop_child_starts_before_exit() {
    let deadline = EXIT_WAIT.start_deadline(Instant::now(), EXIT_CANCEL_BUDGET);
    if !procutil::close_for_exit(deadline) {
        eprintln!("quit: a child process was still starting when the wait for it ran out");
    }
}

/// Waits for the Export Frame command until the exit deadline, and logs a wait that ran out
/// (ADR 017, ADR 069). [`stop_export_before_exit`] asked it to stop already.
fn stop_frame_export_before_exit(frames: Option<&Arc<ffmpeg::export::frame::FrameExports>>) {
    let Some(frames) = frames else {
        return;
    };
    if stop_frame_export_within_deadline(frames, &EXIT_WAIT, Instant::now(), EXIT_CANCEL_BUDGET) {
        eprintln!("quit: the export frame slot was still held after {EXIT_CANCEL_BUDGET:?}");
    }
}

/// Cancels the Export Frame command, and waits until the shared deadline of `wait` for its slot
/// to go free.
///
/// The slot drops after the process guard, the guard of the temporary file and the work
/// directory of the command, so a free slot means that the process ended and the temporary file
/// is gone, as for an export. The deadline is the one of the export wait, so the two waits
/// together take at most [`EXIT_CANCEL_BUDGET`]. Returns true when the wait ran out with the slot
/// still held and no earlier call has reported that.
#[must_use]
fn stop_frame_export_within_deadline(
    frames: &ffmpeg::export::frame::FrameExports,
    wait: &ExitWait,
    now: Instant,
    budget: Duration,
) -> bool {
    let deadline = wait.deadline(now, budget);
    frames.close_for_exit();
    loop {
        if !frames.is_running() {
            return false;
        }
        if Instant::now() >= deadline {
            return wait.take_frame_report();
        }
        std::thread::sleep(EXIT_CANCEL_POLL_INTERVAL);
    }
}

/// Asks a running export to stop, and waits until the shared deadline of `wait`.
///
/// The first call sets the deadline ([`ExitWait::deadline`]). A later call waits only for what
/// remains of it. Returns true when the wait ran out with the slot still held and no earlier
/// call has reported that, so the caller writes the log line once. It takes the registry and
/// the wait rather than a [`tauri::AppHandle`], so a test can call the same steps that
/// [`stop_export_before_exit`] runs.
#[must_use]
fn stop_export_within_deadline(
    registry: &ffmpeg::export::ExportRegistry,
    wait: &ExitWait,
    now: Instant,
    budget: Duration,
) -> bool {
    let deadline = wait.deadline(now, budget);
    !cancel_active_export(registry, deadline) && wait.take_report()
}

/// Close the export queue, ask a running export to stop, and wait, bounded, for it to release
/// the export slot.
///
/// The close comes first: it refuses every later export and drops the exports that wait
/// (ADR 049). Without it, the release that this waits for would hand the slot to the next
/// waiting export, and the exit would wait for an export that had just started.
///
/// The slot going free is the signal that the worker has run its guards to completion: the
/// `ffmpeg` child has been killed and reaped and the reserved temporary file has been
/// deleted, because `ExportSlot` is dropped after both. Waiting on it is therefore waiting
/// for the cleanup, not merely for an acknowledgement.
///
/// This does not prevent the exit. It delays it until `deadline` at most, and reports whether
/// the slot was free by then. A deadline that has passed still asks the run to stop, and
/// looks at the slot once. It takes the registry rather than a [`tauri::AppHandle`] so it can
/// be tested at all: this crate does not enable tauri's `test` feature, and nothing that
/// takes an application handle is reachable from a test.
#[must_use]
fn cancel_active_export(registry: &ffmpeg::export::ExportRegistry, deadline: Instant) -> bool {
    registry.close_for_exit();
    let Some(run_id) = registry.active_run_id() else {
        return true;
    };
    registry.cancel(&run_id);

    loop {
        // The slot, not this run id: a worker that is already unwinding releases the slot,
        // and no export can claim it after this point, because `close_for_exit` refused every
        // later export.
        if registry.active_run_id().is_none() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(EXIT_CANCEL_POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::export::ExportRegistry;

    /// A waiting export that records whether it started or left the queue.
    struct RecordingRun {
        log: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl ffmpeg::export::WaitingRun for RecordingRun {
        fn start(self: Box<Self>, _slot: ffmpeg::export::ExportSlot) {
            self.log.lock().unwrap().push("start");
        }

        fn withdraw(self: Box<Self>) {
            self.log.lock().unwrap().push("withdraw");
        }
    }

    #[test]
    fn an_exit_drops_the_waiting_exports_and_starts_none_of_them() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("run-1").expect("the slot starts free");
        let log = Arc::default();
        registry.submit(
            "run-2",
            Box::new(RecordingRun {
                log: Arc::clone(&log),
            }),
        );
        let flag = slot.cancel_flag();

        // Stands for the export worker, which releases its slot after the cancel.
        let worker = std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(slot);
        });

        assert!(cancel_active_export(
            &registry,
            Instant::now() + Duration::from_secs(5)
        ));
        worker.join().expect("the worker thread must not panic");

        assert!(log.lock().unwrap().is_empty());
        assert!(registry.active_run_id().is_none());
        assert!(registry.queued_run_ids().is_empty());
    }

    #[test]
    fn an_exit_with_no_export_running_waits_for_nothing() {
        let registry = Arc::new(ExportRegistry::default());
        let started = Instant::now();

        assert!(cancel_active_export(
            &registry,
            Instant::now() + Duration::from_secs(5)
        ));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn an_exit_cancels_the_running_export_and_returns_when_the_slot_is_released() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("run-1").expect("the slot starts free");
        let flag = slot.cancel_flag();

        // Stands for the export worker: it notices the flag on a poll and then drops its
        // slot, which is what releases the slot for this wait to observe.
        let worker = std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(slot);
        });

        assert!(cancel_active_export(
            &registry,
            Instant::now() + Duration::from_secs(5)
        ));
        assert!(registry.active_run_id().is_none());
        worker.join().expect("the worker thread must not panic");
    }

    #[test]
    fn an_export_that_never_stops_does_not_hold_the_exit_past_the_budget() {
        let registry = Arc::new(ExportRegistry::default());
        // Held for the whole test: this stands for a worker that is wedged and never notices
        // the cancel, which is the case the budget exists for.
        let _slot = registry.begin("run-1").expect("the slot starts free");
        let started = Instant::now();

        assert!(!cancel_active_export(
            &registry,
            started + Duration::from_millis(200)
        ));

        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(200),
            "the wait must spend its budget before it gives up, took {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "the wait must not exceed its budget by much, took {elapsed:?}"
        );
    }

    /// A quit during a preparation that a share holds: the export thread sees the cancel within
    /// a poll, waits the grace for the helper thread, reports, and releases the slot. That must
    /// fit in the budget of the exit with a margin for the report, or the quit gives up on a
    /// slot that was about to go free.
    #[test]
    fn a_quit_during_a_blocked_preparation_finds_the_slot_free_within_the_budget() {
        const REPORT_MARGIN: Duration = Duration::from_millis(500);
        assert!(
            commands::export::PREPARATION_CANCEL_GRACE
                + commands::export::PREPARATION_POLL
                + REPORT_MARGIN
                < EXIT_CANCEL_BUDGET
        );
    }

    /// A quit that lands as preparation ends: the export thread waits the grace for the helper
    /// thread, and the removal of the work directory (ADR 055) then runs on the slot path, in
    /// the helper or in the drop of the prepared export. On Windows it can wait its whole budget
    /// for a file that another program holds. All of that must fit in the budget of the exit,
    /// with a margin for the report.
    #[test]
    fn a_quit_that_removes_the_work_directory_finds_the_slot_free_within_the_budget() {
        const REPORT_MARGIN: Duration = Duration::from_millis(500);
        assert!(
            commands::export::PREPARATION_CANCEL_GRACE
                + commands::export::PREPARATION_POLL
                + app_cache::work::WORK_DIRECTORY_REMOVAL_BUDGET
                + REPORT_MARGIN
                < EXIT_CANCEL_BUDGET
        );
    }

    #[test]
    fn a_deadline_that_has_passed_still_asks_the_run_to_stop_and_does_not_wait() {
        let registry = Arc::new(ExportRegistry::default());
        let slot = registry.begin("run-1").expect("the slot starts free");
        let started = Instant::now();

        assert!(!cancel_active_export(&registry, started));

        assert!(slot.is_canceled(), "the run must still be asked to stop");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(200),
            "a passed deadline must not wait, took {elapsed:?}"
        );
    }

    #[test]
    fn the_exit_deadline_is_set_once_and_shared_by_every_later_wait() {
        let wait = ExitWait::new();
        let first = Instant::now();
        let budget = Duration::from_secs(5);

        let deadline = wait.deadline(first, budget);
        assert_eq!(deadline, first + budget);

        // A later handler, a whole budget later, gets the same deadline and not a new one.
        assert_eq!(wait.deadline(first + budget, budget), deadline);
    }

    /// A decoder that starts slowly and an export that never stops, in one exit.
    #[test]
    fn a_stop_that_waits_before_the_export_shares_the_budget_of_the_export_wait() {
        let registry = Arc::new(ExportRegistry::default());
        let _slot = registry.begin("run-1").expect("the slot starts free");
        let wait = ExitWait::new();
        let budget = Duration::from_millis(600);
        let started = Instant::now();

        wait.spend(|| std::thread::sleep(Duration::from_millis(400)));
        assert!(stop_export_within_deadline(
            &registry,
            &wait,
            Instant::now(),
            budget
        ));

        let elapsed = started.elapsed();
        assert!(elapsed >= budget, "took {elapsed:?}");
        assert!(
            elapsed < budget + Duration::from_millis(250),
            "the two waits must share one budget, took {elapsed:?}"
        );
    }

    /// The main window closed, and another window held the exit back for longer than the budget.
    #[test]
    fn a_stop_long_before_the_exit_takes_only_its_own_time_from_the_budget() {
        const STOP: Duration = Duration::from_millis(20);
        let wait = ExitWait::new();
        wait.spend(|| std::thread::sleep(STOP));

        let exit = Instant::now() + 10 * EXIT_CANCEL_BUDGET;
        let deadline = wait.deadline(exit, EXIT_CANCEL_BUDGET);
        assert!(deadline > exit, "the exit must still wait for an export");
        assert!(deadline <= exit + EXIT_CANCEL_BUDGET - STOP);

        // The second handler of the exit stops the service again, which moves no deadline.
        wait.spend(|| std::thread::sleep(STOP));
        assert_eq!(wait.deadline(exit, EXIT_CANCEL_BUDGET), deadline);
    }

    /// An exit that has no time left for a start leaves a process behind for good (ADR 093).
    #[cfg(windows)]
    #[test]
    fn an_exit_that_used_its_budget_still_waits_for_the_start_of_a_child() {
        let wait = ExitWait::new();
        let first = Instant::now();
        let deadline = wait.deadline(first, EXIT_CANCEL_BUDGET);

        assert_eq!(wait.start_deadline(first, EXIT_CANCEL_BUDGET), deadline);
        assert_eq!(
            wait.start_deadline(deadline, EXIT_CANCEL_BUDGET),
            deadline + EXIT_START_WAIT
        );
    }

    #[test]
    fn a_wait_that_ran_out_is_reported_once() {
        let wait = ExitWait::new();

        assert!(wait.take_report());
        assert!(!wait.take_report());
        assert!(!wait.take_report());
    }

    #[test]
    fn two_waits_on_a_wedged_export_spend_the_budget_once_and_log_once() {
        let registry = Arc::new(ExportRegistry::default());
        // Stands for a worker that never notices the cancel.
        let _slot = registry.begin("run-1").expect("the slot starts free");
        let wait = ExitWait::new();
        let budget = Duration::from_millis(400);

        // The confirmed `ExitRequested`: it spends the budget and reports the stuck slot.
        let first_started = Instant::now();
        assert!(stop_export_within_deadline(
            &registry,
            &wait,
            Instant::now(),
            budget
        ));
        let first = first_started.elapsed();
        assert!(
            first >= budget,
            "the first wait must spend the budget, took {first:?}"
        );

        // Then `Exit`: the deadline has passed, so it returns at once and does not log again.
        // Timed by itself, so a slow first wait on a loaded machine cannot fail this bound.
        let second_started = Instant::now();
        assert!(!stop_export_within_deadline(
            &registry,
            &wait,
            Instant::now(),
            budget
        ));
        let second = second_started.elapsed();
        assert!(
            second < budget / 2,
            "the second wait must not start a new budget, took {second:?}"
        );
    }

    #[test]
    fn a_wait_with_no_export_running_returns_at_once_and_logs_nothing() {
        let registry = Arc::new(ExportRegistry::default());
        let wait = ExitWait::new();
        let started = Instant::now();

        assert!(!stop_export_within_deadline(
            &registry,
            &wait,
            Instant::now(),
            Duration::from_secs(5)
        ));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn an_exit_cancels_the_export_frame_command_and_returns_when_its_slot_is_released() {
        let frames = Arc::new(ffmpeg::export::frame::FrameExports::default());
        let slot = frames.begin().expect("the slot starts free");
        let wait = ExitWait::new();

        // Stands for the blocking thread of the command: it notices the flag, drops its guards
        // and then its slot.
        let worker = std::thread::spawn(move || {
            while !slot.is_canceled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(slot);
        });

        assert!(!stop_frame_export_within_deadline(
            &frames,
            &wait,
            Instant::now(),
            Duration::from_secs(5)
        ));
        assert!(!frames.is_running());
        assert!(frames.begin().is_err(), "the exit refuses a later command");
        worker.join().expect("the worker thread must not panic");
    }

    #[test]
    fn an_export_frame_command_that_never_stops_shares_the_budget_of_the_export_wait() {
        let registry = Arc::new(ExportRegistry::default());
        let _export = registry.begin("run-1").expect("the slot starts free");
        let frames = Arc::new(ffmpeg::export::frame::FrameExports::default());
        let _frame = frames.begin().expect("the slot starts free");
        let wait = ExitWait::new();
        let budget = Duration::from_millis(300);
        let started = Instant::now();

        // Both are wedged. The export wait spends the budget, and the frame wait then finds the
        // shared deadline passed and returns at once.
        assert!(stop_export_within_deadline(
            &registry,
            &wait,
            Instant::now(),
            budget
        ));
        assert!(stop_frame_export_within_deadline(
            &frames,
            &wait,
            Instant::now(),
            budget
        ));
        let elapsed = started.elapsed();
        assert!(elapsed >= budget, "took {elapsed:?}");
        assert!(
            elapsed < budget + Duration::from_millis(250),
            "the two waits must share one budget, took {elapsed:?}"
        );
        // A later wait logs nothing again.
        assert!(!stop_frame_export_within_deadline(
            &frames,
            &wait,
            Instant::now(),
            budget
        ));
    }

    #[test]
    fn an_exit_with_no_export_frame_command_waits_for_nothing() {
        let frames = Arc::new(ffmpeg::export::frame::FrameExports::default());
        let wait = ExitWait::new();
        let started = Instant::now();
        assert!(!stop_frame_export_within_deadline(
            &frames,
            &wait,
            Instant::now(),
            Duration::from_secs(5)
        ));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    /// A rename of an image that another process holds on Windows waits at most
    /// `FRAME_PUBLISH_BUDGET` (ADR 069). With the removal of the work directory, which comes
    /// before it, and a margin for the report, it must fit in the exit wait, which cannot end a
    /// rename.
    #[test]
    fn the_rename_of_an_image_fits_in_the_exit_budget() {
        const REPORT_MARGIN: Duration = Duration::from_millis(500);
        assert!(
            ffmpeg::export::frame::FRAME_PUBLISH_BUDGET
                + app_cache::work::WORK_DIRECTORY_REMOVAL_BUDGET
                + REPORT_MARGIN
                < EXIT_CANCEL_BUDGET
        );
    }

    /// A queued export that keeps the slot it receives, and records its start.
    struct HoldingRun {
        name: &'static str,
        log: Arc<std::sync::Mutex<Vec<String>>>,
        slots: Arc<std::sync::Mutex<Vec<ffmpeg::export::ExportSlot>>>,
    }

    impl ffmpeg::export::WaitingRun for HoldingRun {
        fn start(self: Box<Self>, slot: ffmpeg::export::ExportSlot) {
            self.log
                .lock()
                .unwrap()
                .push(format!("start {}", self.name));
            self.slots.lock().unwrap().push(slot);
        }

        fn withdraw(self: Box<Self>) {
            self.log
                .lock()
                .unwrap()
                .push(format!("withdraw {}", self.name));
        }
    }

    /// Two exports: the first starts, the second waits, the first ends, the second starts and
    /// ends. Answers what the queue did at each step. With `frames`, an Export Frame command
    /// holds its slot for the whole time, and must keep it.
    fn queue_of_two(frames: Option<&Arc<ffmpeg::export::frame::FrameExports>>) -> Vec<String> {
        let registry = Arc::new(ExportRegistry::default());
        let log: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let slots: Arc<std::sync::Mutex<Vec<ffmpeg::export::ExportSlot>>> = Arc::default();
        let run = |name: &'static str| {
            Box::new(HoldingRun {
                name,
                log: Arc::clone(&log),
                slots: Arc::clone(&slots),
            })
        };
        let state = |log: &Arc<std::sync::Mutex<Vec<String>>>| {
            let line = format!(
                "active {:?} queued {:?}",
                registry.active_run_id(),
                registry.queued_run_ids()
            );
            log.lock().unwrap().push(line);
            if let Some(frames) = frames {
                assert!(frames.is_running(), "the frame command keeps its slot");
            }
        };
        let first = registry.submit("run-1", run("run-1"));
        let second = registry.submit("run-2", run("run-2"));
        log.lock()
            .unwrap()
            .push(format!("submitted {first:?} {second:?}"));
        state(&log);
        // The first export ends: its slot drops, and the second starts.
        let ended = slots.lock().unwrap().remove(0);
        drop(ended);
        state(&log);
        let ended = slots.lock().unwrap().remove(0);
        drop(ended);
        state(&log);
        let lines = log.lock().unwrap().clone();
        lines
    }

    #[test]
    fn an_export_frame_command_leaves_the_export_queue_as_it_is() {
        // ADR 069: the command is not a run of the queue, and the queue does not see it.
        let alone = queue_of_two(None);
        let frames = Arc::new(ffmpeg::export::frame::FrameExports::default());
        let held = frames.begin().expect("the slot starts free");
        let beside = queue_of_two(Some(&frames));
        assert_eq!(beside, alone);
        assert_eq!(
            alone,
            [
                "start run-1",
                "submitted Started Queued",
                "active Some(\"run-1\") queued [\"run-2\"]",
                "start run-2",
                "active Some(\"run-2\") queued []",
                "active None queued []",
            ]
        );
        // The frame command still holds its slot, and a second one is refused.
        assert!(frames.is_running());
        assert!(frames.begin().is_err());
        drop(held);
        assert!(!frames.is_running());
    }

    #[test]
    fn an_export_and_its_queue_leave_the_export_frame_command_as_it_is() {
        let registry = Arc::new(ExportRegistry::default());
        let running = registry.begin("run-1").expect("the slot starts free");
        let log: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let slots: Arc<std::sync::Mutex<Vec<ffmpeg::export::ExportSlot>>> = Arc::default();
        registry.submit(
            "run-2",
            Box::new(HoldingRun {
                name: "run-2",
                log: Arc::clone(&log),
                slots: Arc::clone(&slots),
            }),
        );
        let frames = Arc::new(ffmpeg::export::frame::FrameExports::default());
        // A frame command starts and ends while an export runs and another waits.
        let frame = frames
            .begin()
            .expect("an export does not hold the frame slot");
        assert_eq!(registry.active_run_id().as_deref(), Some("run-1"));
        assert_eq!(registry.queued_run_ids(), ["run-2"]);
        drop(frame);
        assert_eq!(registry.active_run_id().as_deref(), Some("run-1"));
        assert_eq!(registry.queued_run_ids(), ["run-2"]);
        assert!(
            log.lock().unwrap().is_empty(),
            "the end of a frame starts no export"
        );
        // The export ends, the next one starts, and a frame command can start again.
        drop(running);
        assert_eq!(*log.lock().unwrap(), ["start run-2"]);
        let frame = frames
            .begin()
            .expect("the queue does not hold the frame slot");
        assert!(!frame.is_canceled());
        drop(slots.lock().unwrap().remove(0));
        assert!(registry.active_run_id().is_none());
        assert!(frames.is_running());
    }

    /// The labels of the windows that a configuration file builds.
    fn configured_labels(source: &str) -> Vec<String> {
        let config: serde_json::Value =
            serde_json::from_str(source).expect("the configuration is JSON");
        config["app"]["windows"]
            .as_array()
            .expect("the configuration lists windows")
            .iter()
            .map(|window| window["label"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// The `windows` list of a capability file.
    fn capability_windows(source: &str) -> serde_json::Value {
        let capability: serde_json::Value =
            serde_json::from_str(source).expect("the capability is JSON");
        capability["windows"].clone()
    }

    const CONFIGURATIONS: [&str; 3] = [
        include_str!("../tauri.conf.json"),
        include_str!("../tauri.macos.conf.json"),
        include_str!("../tauri.windows.conf.json"),
    ];

    #[test]
    fn every_configuration_names_the_main_window_with_one_label() {
        // `main_window` finds the configuration of the window by this label, `menu` and the
        // exit handler send their events to the window with this label, and the capability
        // must grant its permissions to the same window.
        for source in CONFIGURATIONS {
            assert_eq!(configured_labels(source), [MAIN_WINDOW_LABEL]);
        }
        assert_eq!(
            capability_windows(include_str!("../capabilities/default.json")),
            serde_json::json!([MAIN_WINDOW_LABEL])
        );
    }

    #[test]
    fn the_settings_window_has_a_capability_of_its_own_and_no_configuration() {
        // Rust builds the Settings window on request, so no configuration file may build it
        // at start as well: the second build would fail on the label.
        assert_ne!(SETTINGS_WINDOW_LABEL, MAIN_WINDOW_LABEL);
        for source in CONFIGURATIONS {
            assert!(!configured_labels(source)
                .iter()
                .any(|label| label == SETTINGS_WINDOW_LABEL));
        }
        // Its permissions are its own. The main window capability must not reach it, and its
        // capability must not reach the main window.
        assert_eq!(
            capability_windows(include_str!("../capabilities/settings.json")),
            serde_json::json!([SETTINGS_WINDOW_LABEL])
        );
    }

    #[test]
    fn the_subtitle_window_has_a_capability_of_its_own_and_no_configuration() {
        // As for the Settings window: Rust builds it on request, and its permissions are its own.
        assert_ne!(SUBTITLES_WINDOW_LABEL, MAIN_WINDOW_LABEL);
        assert_ne!(SUBTITLES_WINDOW_LABEL, SETTINGS_WINDOW_LABEL);
        for source in CONFIGURATIONS {
            assert!(!configured_labels(source)
                .iter()
                .any(|label| label == SUBTITLES_WINDOW_LABEL));
        }
        assert_eq!(
            capability_windows(include_str!("../capabilities/subtitles.json")),
            serde_json::json!([SUBTITLES_WINDOW_LABEL])
        );
    }

    #[test]
    fn the_ai_window_has_a_capability_of_its_own_and_no_configuration() {
        // As for the Settings window: Rust builds it on request, and its permissions are its own.
        for label in [
            MAIN_WINDOW_LABEL,
            SETTINGS_WINDOW_LABEL,
            SUBTITLES_WINDOW_LABEL,
        ] {
            assert_ne!(AI_WINDOW_LABEL, label);
        }
        for source in CONFIGURATIONS {
            assert!(!configured_labels(source)
                .iter()
                .any(|label| label == AI_WINDOW_LABEL));
        }
        assert_eq!(
            capability_windows(include_str!("../capabilities/ai.json")),
            serde_json::json!([AI_WINDOW_LABEL])
        );
    }

    /// The `permissions` of a capability file.
    fn capability_permissions(source: &str) -> Vec<String> {
        let capability: serde_json::Value =
            serde_json::from_str(source).expect("the capability is JSON");
        capability["permissions"]
            .as_array()
            .expect("the capability lists permissions")
            .iter()
            .map(|permission| permission.as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// The commands that `tauri::generate_handler!` registers in `run`, by their last path
    /// segment.
    fn registered_commands() -> Vec<String> {
        let source = include_str!("lib.rs");
        let start = source
            .find(".invoke_handler(tauri::generate_handler![")
            .expect("run registers its commands");
        let list = &source[start..];
        let list = &list[list.find('[').expect("the list opens") + 1..];
        let list = &list[..list.find(']').expect("the list closes")];
        list.split(',')
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(|path| path.rsplit("::").next().unwrap_or(path).to_owned())
            .collect()
    }

    /// The names of `APP_COMMANDS` in `build.rs`, the commands that get a permission.
    fn manifest_commands() -> Vec<String> {
        let source = include_str!("../build.rs");
        let start = source
            .find("const APP_COMMANDS: &[&str] = &[")
            .expect("build.rs lists the app commands");
        let list = &source[start..];
        let list = &list[..list.find("];").expect("the list closes")];
        list.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    /// The permission that `tauri-build` generates for an app command.
    fn allow(command: &str) -> String {
        format!("allow-{}", command.replace('_', "-"))
    }

    /// The commands that the page of the main window calls. Each has its caller in `src/`:
    /// the ffmpeg status (`features/ffmpeg/client.ts`), the export and its Show File button
    /// (`features/export/client.ts`, `output.ts`), the import and the source check
    /// (`features/media/client.ts`), the quit guard (`quitGuardController.ts`), the border
    /// colour of the window (`lib/theme.ts`), the settings file that the export setup reads and
    /// the default preset that an export writes (`features/settings/client.ts`), and the openers
    /// of Settings (`settingsWindowClient.ts`).
    const MAIN_WINDOW_COMMANDS: &[&str] = &[
        "start_capability_probe",
        // The preset test of the export setup (`features/settings/presetTest.ts`).
        "test_preset",
        "preset_test_results",
        "start_export",
        "cancel_export",
        // The Export Frame action (`features/frameExport/client.ts`, ADR 069).
        "export_frame",
        // The list of the export queue for a page that loaded again (ADR 049).
        "export_queue_snapshot",
        "reveal_export_output",
        "import_media",
        "read_source_revision",
        // The project file (`features/project/client.ts`, ADR 072). No other window holds
        // them.
        "load_project",
        "save_project",
        "confirm_quit",
        // The session of the recovery (ADR 073, `features/recovery/client.ts`) and the autosave
        // entries (ADR 089, `features/recovery/autosaveClient.ts`). No other window holds them.
        "start_recovery",
        "list_autosaves",
        "write_autosave",
        "remove_autosave",
        "read_autosave",
        "match_source_autosaves",
        "find_project_autosave",
        "set_window_border_theme",
        "load_settings",
        "save_settings",
        "open_settings_window",
        // The remux windows of the MediaSource preview (ADR 046).
        "open_preview_window",
        "ack_preview_window",
        "close_preview_window",
        // The trace of the frame step cue (`features/playback/cueTrace.ts`, ADR 077).
        "record_cue_trace",
        // The audio envelope of a source (`features/waveform/client.ts`, ADR 056).
        "start_waveform",
        "cancel_waveform",
        // The measurement of loudness of the export setup (`features/loudness/client.ts`, ADR
        // 061).
        "start_loudness_measurement",
        "cancel_loudness_measurement",
        // The state of the speech engines, for the Recognize Speech dialog (ADR 085,
        // `features/speech/client.ts`).
        "speech_engine_status",
        // The recognition of speech of the export (`features/speech/recognition/client.ts`,
        // ADR 085).
        "start_speech_recognition",
        "cancel_speech_recognition",
        // The save of the result of a recognition as a file (`features/speech/subtitles/client.ts`,
        // ADR 085). The subtitle window holds it too (ADR 094).
        "save_subtitles",
        // The starts of the pieces for the times of the edited video
        // (`features/speech/pieceStarts/client.ts`, ADR 091). No other window holds it.
        "export_piece_starts",
        // The output size in the export setup (`features/export/outputSize.ts`, ADR 104).
        "read_output_size",
        "stop_output_size",
        // The open of the subtitle window, its later lists and its current row
        // (`features/speech/subtitlesWindow/client.ts`, ADR 091). No other window holds them.
        "open_subtitles_window",
        "update_subtitles_window",
        "set_current_subtitle",
        // The requests of the subtitle window that the main window takes and answers
        // (`features/speech/subtitlesWindow/client.ts`, ADR 094). No other window holds them.
        "take_subtitles_request",
        "answer_subtitles_request",
        // The open of the AI window, which no other window holds, and the status of the MCP
        // service. The main window cannot turn the service on and cannot read its token.
        "open_ai_window",
        "read_mcp_status",
        // The reads of the project by the tools of the MCP service, which the main window takes and
        // answers. No other window holds them, because the project is in the page of the main
        // window.
        "take_mcp_read",
        "answer_mcp_read",
    ];

    /// The commands that the page of the Settings window calls: the settings file, its
    /// restore and its reset (`features/settings/client.ts`), the probe of the FFmpeg tab
    /// (`features/ffmpeg/client.ts`), its own request and close (`settingsWindowClient.ts`,
    /// `SettingsWindow.tsx`), and the two reports that Rust sends on as events: the unsaved
    /// draft for the quit guard (`settingsWindowDraft.ts`) and a changed preference
    /// (`preferenceSync.ts`). It also reads the build info of the About tab
    /// (`lib/buildInfo.ts`). It cannot quit, export, import, or open a window.
    const SETTINGS_WINDOW_COMMANDS: &[&str] = &[
        "load_settings",
        "save_settings",
        "restore_default_presets",
        "reset_settings",
        "start_capability_probe",
        // The preset test of the editor (`features/settings/presetTest.ts`).
        "test_preset",
        "preset_test_results",
        "take_settings_window_request",
        "close_settings_window",
        "report_settings_draft",
        "broadcast_preference",
        // The version and the source of the build (ADR 047).
        "build_info",
        // The size of the envelope cache and its clear, on the General tab (ADR 056).
        "waveform_cache_usage",
        "clear_waveform_cache",
        // The download of ffmpeg, on the FFmpeg tab (ADR 059).
        "ffmpeg_download_offer",
        "start_ffmpeg_install",
        "cancel_ffmpeg_install",
        // The offer, the download and the removal of the speech model, on the Speech tab (ADR
        // 085, `features/speech/model/client.ts`).
        "speech_model_offer",
        "start_speech_model_install",
        "cancel_speech_model_install",
        "remove_speech_model",
        // The state of the speech engines, on the Speech tab (ADR 085,
        // `features/speech/client.ts`).
        "speech_engine_status",
    ];

    /// The commands that the page of the subtitle window calls (ADR 091, ADR 094,
    /// `features/speech/subtitlesWindow/client.ts` and `features/speech/subtitles/client.ts`): the
    /// reads of its list and of its current row, the two messages that Rust sends on to the main
    /// window, the request that the main window answers, the open and the save of a subtitle file,
    /// and its own close. It cannot send a list or a current row, export a video, or open a window.
    const SUBTITLES_WINDOW_COMMANDS: &[&str] = &[
        "read_subtitle_list",
        "read_current_subtitle",
        "jump_to_subtitle",
        "run_subtitles_shortcut",
        "ask_main_window",
        "open_subtitle_file",
        "save_subtitles",
        "close_subtitles_window",
    ];

    /// The commands that the page of the AI window calls: the status, the switch, the folders (ADR
    /// 121) and the token of the MCP service, the code and the clients of its pairing, the program
    /// that a client starts to pair, its own height (ADR 120), and its own close. Only this window
    /// can give a program access to QuipClip.
    const AI_WINDOW_COMMANDS: &[&str] = &[
        "read_mcp_status",
        "set_mcp_enabled",
        "choose_mcp_folder",
        "rotate_mcp_token",
        "read_mcp_token",
        "read_mcp_pairing",
        "refresh_mcp_code",
        "revoke_mcp_connection",
        "mcp_bridge_command",
        "fit_ai_window",
        "close_ai_window",
    ];

    /// Registered commands that no window may call, because no frontend code calls them. None
    /// exists now: ADR 072 gave `load_project` and `save_project` to the main window.
    const UNGRANTED_COMMANDS: &[&str] = &[];

    #[test]
    fn every_registered_command_is_in_the_app_manifest() {
        // A command that is registered but not in the manifest gets no permission. With an
        // app manifest, Tauri then refuses it in every window.
        let mut registered = registered_commands();
        let mut manifest = manifest_commands();
        // Guards the two parses: a reformatted list would otherwise read as empty.
        assert!(registered.len() > 10, "{registered:?}");
        registered.sort();
        manifest.sort();
        assert_eq!(registered, manifest);
    }

    #[test]
    fn every_registered_command_has_a_permission_decision() {
        // A new command must be granted to the window that calls it, or listed as granted to
        // none, here. Without the decision it is refused at run time with no failing test.
        let mut decided: Vec<String> = MAIN_WINDOW_COMMANDS
            .iter()
            .chain(SETTINGS_WINDOW_COMMANDS)
            .chain(SUBTITLES_WINDOW_COMMANDS)
            .chain(AI_WINDOW_COMMANDS)
            .chain(UNGRANTED_COMMANDS)
            .map(|command| (*command).to_owned())
            .collect();
        decided.sort();
        decided.dedup();
        let mut registered = registered_commands();
        registered.sort();
        assert_eq!(registered, decided);
        for command in UNGRANTED_COMMANDS {
            assert!(!MAIN_WINDOW_COMMANDS.contains(command), "{command}");
            assert!(!SETTINGS_WINDOW_COMMANDS.contains(command), "{command}");
            assert!(!SUBTITLES_WINDOW_COMMANDS.contains(command), "{command}");
            assert!(!AI_WINDOW_COMMANDS.contains(command), "{command}");
        }
        // Only the main window reads and writes a project file (ADR 072), only the main window
        // has the recovery (ADR 073) and its autosave entries (ADR 089), and only the main window
        // reads the starts of the pieces for subtitles, sends the lists and the current row of the
        // subtitle window (ADR 091), and takes and answers its requests (ADR 094). Only it takes
        // and answers the reads of the MCP tools (ADR 116).
        for command in [
            "load_project",
            "save_project",
            "start_recovery",
            "list_autosaves",
            "write_autosave",
            "remove_autosave",
            "read_autosave",
            "match_source_autosaves",
            "find_project_autosave",
            "export_piece_starts",
            "open_subtitles_window",
            "update_subtitles_window",
            "set_current_subtitle",
            "take_subtitles_request",
            "answer_subtitles_request",
            "take_mcp_read",
            "answer_mcp_read",
        ] {
            assert!(MAIN_WINDOW_COMMANDS.contains(&command), "{command}");
            assert!(!SETTINGS_WINDOW_COMMANDS.contains(&command), "{command}");
            assert!(!SUBTITLES_WINDOW_COMMANDS.contains(&command), "{command}");
            assert!(!AI_WINDOW_COMMANDS.contains(&command), "{command}");
        }
        // The commands of the subtitle window belong to it alone (ADR 091), but for the save, which
        // the main window has too (ADR 094). A jump or an action from another window would not come
        // from the list that the user sees.
        for command in SUBTITLES_WINDOW_COMMANDS {
            let shared = *command == "save_subtitles";
            assert_eq!(MAIN_WINDOW_COMMANDS.contains(command), shared, "{command}");
            assert!(!SETTINGS_WINDOW_COMMANDS.contains(command), "{command}");
        }
        // The commands of the AI window belong to it alone, but for the status, which the main
        // window has too. No other window can turn the MCP service on, read its token or its code, or
        // end the access of a client.
        for command in AI_WINDOW_COMMANDS {
            let shared = *command == "read_mcp_status";
            assert_eq!(MAIN_WINDOW_COMMANDS.contains(command), shared, "{command}");
            assert!(!SETTINGS_WINDOW_COMMANDS.contains(command), "{command}");
            assert!(!SUBTITLES_WINDOW_COMMANDS.contains(command), "{command}");
        }
    }

    #[test]
    fn the_main_window_holds_the_permissions_that_its_page_uses() {
        let mut expected: Vec<String> = [
            "core:default",
            "core:window:allow-start-dragging",
            "core:window:allow-minimize",
            "core:window:allow-unminimize",
            "core:window:allow-toggle-maximize",
            "core:window:allow-close",
            "core:window:allow-set-progress-bar",
            "core:window:allow-request-user-attention",
            "core:window:allow-set-title",
            "core:window:allow-set-theme",
            "core:window:allow-set-focus",
            "dialog:allow-open",
            "dialog:allow-save",
        ]
        .iter()
        .map(|permission| (*permission).to_owned())
        .collect();
        expected.extend(MAIN_WINDOW_COMMANDS.iter().map(|command| allow(command)));
        assert_eq!(
            capability_permissions(include_str!("../capabilities/default.json")),
            expected
        );
        // The capability that holds the project file permissions applies to the main window
        // only (ADR 072).
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert_eq!(capability["windows"], serde_json::json!(["main"]));
        for permission in ["allow-load-project", "allow-save-project"] {
            assert!(
                expected.iter().any(|held| held == permission),
                "{permission}"
            );
        }
    }

    #[test]
    fn the_settings_window_holds_only_the_permissions_that_its_page_uses() {
        // Each one has a caller in the page: the listeners of the window sync, the localized
        // title, the theme of the system title bar, the show and the focus after the first
        // render, and the ffmpeg path picker. The page holds no `core:default`: that set
        // includes the menu commands, which could replace the macOS menu that holds the Quit
        // item of ADR 027. It holds no window destroy either: the window commands act on any
        // label that the caller names, so the page closes its window through
        // `close_settings_window`. And it holds no emit: an emit can send any event to the
        // main window, such as the quit request, so the page reports through commands and
        // Rust sends the events.
        let mut expected: Vec<String> = [
            "core:event:allow-listen",
            "core:event:allow-unlisten",
            "core:window:allow-set-title",
            "core:window:allow-set-theme",
            "core:window:allow-show",
            "core:window:allow-set-focus",
            "dialog:allow-open",
        ]
        .iter()
        .map(|permission| (*permission).to_owned())
        .collect();
        expected.extend(
            SETTINGS_WINDOW_COMMANDS
                .iter()
                .map(|command| allow(command)),
        );
        assert_eq!(
            capability_permissions(include_str!("../capabilities/settings.json")),
            expected
        );
    }

    #[test]
    fn the_subtitle_window_holds_only_the_permissions_that_its_page_uses() {
        // The list of ADR 091 and ADR 094: the listeners, the localized title, the theme of the
        // system title bar, the show and the focus after the first render, and its commands. It
        // holds no `core:default`, no destroy and no emit, for the reasons of the Settings window.
        // It holds no permission of the dialog plugin either: Rust opens its two file dialogs.
        let mut expected: Vec<String> = [
            "core:event:allow-listen",
            "core:event:allow-unlisten",
            "core:window:allow-set-title",
            "core:window:allow-set-theme",
            "core:window:allow-show",
            "core:window:allow-set-focus",
        ]
        .iter()
        .map(|permission| (*permission).to_owned())
        .collect();
        expected.extend(
            SUBTITLES_WINDOW_COMMANDS
                .iter()
                .map(|command| allow(command)),
        );
        assert_eq!(
            capability_permissions(include_str!("../capabilities/subtitles.json")),
            expected
        );
    }

    #[test]
    fn the_ai_window_holds_only_the_permissions_that_its_page_uses() {
        // The listeners, the localized title, the theme of the system title bar, the show and the
        // focus after the first render, and its commands. It holds no `core:default`, no destroy
        // and no emit, for the reasons of the Settings window. It holds no permission of the dialog
        // plugin either: `open` of the plugin would add each folder of ADR 121 to the asset scope,
        // against ADR 003, so Rust opens that dialog (`choose_mcp_folder`).
        let mut expected: Vec<String> = [
            "core:event:allow-listen",
            "core:event:allow-unlisten",
            "core:window:allow-set-title",
            "core:window:allow-set-theme",
            "core:window:allow-show",
            "core:window:allow-set-focus",
        ]
        .iter()
        .map(|permission| (*permission).to_owned())
        .collect();
        expected.extend(AI_WINDOW_COMMANDS.iter().map(|command| allow(command)));
        assert_eq!(
            capability_permissions(include_str!("../capabilities/ai.json")),
            expected
        );
    }
}
