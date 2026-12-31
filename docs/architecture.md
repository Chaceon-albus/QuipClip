# QuipClip architecture

QuipClip is a video editor for Windows and macOS. The user opens one or more videos, marks
several In and Out pairs on one timeline, and exports those segments joined in order. A
command-line `ffmpeg` does the export.

Two requirements shape everything below.

1. **Edit boundaries preserve source presentation timing.** The project stores source
   video PTS values instead of positions on a generated frame grid.
2. **The application does not bundle `ffmpeg`.** It finds the programs that the user
   installed. When it finds none, it can download a pinned build after the user agrees
   (ADR 005, ADR 059).

The timeline holds one sequence of clips. Each clip places one source, and the clips play
one after another (ADR 052). Multi-track is out of scope and stays out of scope. A project can
also have audio files in place of videos (ADR 109). The section "Audio sources" describes them.

## Decision records

Each record states context, decision, and consequences. They are the source of truth. This
document summarizes them and shows how the parts fit together.

| Record                                                                                                                                                                  | Subject                                                                                    |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| [`001-tauri-react-typescript-shell.md`](../.agents/decisions/001-tauri-react-typescript-shell.md)                                                                       | Tauri v2, React 19, TypeScript, Vite, Tailwind 4, shadcn/ui                                |
| [`002-rational-time-model.md`](../.agents/decisions/002-rational-time-model.md)                                                                                         | Source video PTS, exact time bases, half-open segments                                     |
| [`003-hybrid-preview-decoding.md`](../.agents/decisions/003-hybrid-preview-decoding.md)                                                                                 | Native preview, proxy fallback, calibrated PTS inference                                   |
| [`004-single-pass-filter-complex-export.md`](../.agents/decisions/004-single-pass-filter-complex-export.md)                                                             | Accurate source seek, timestamp resolution, normalization                                  |
| [`005-ffmpeg-acquisition.md`](../.agents/decisions/005-ffmpeg-acquisition.md)                                                                                           | PATH, then app data, then a download the user agreed to                                    |
| [`006-encoder-capability-probing.md`](../.agents/decisions/006-encoder-capability-probing.md)                                                                           | List the encoders, then smoke-test them, then cache                                        |
| [`007-single-track-source-time-timeline.md`](../.agents/decisions/007-single-track-source-time-timeline.md)                                                             | One source-PTS timeline with ordered half-open segments                                    |
| [`008-multi-agent-development-workflow.md`](../.agents/decisions/008-multi-agent-development-workflow.md)                                                               | Superseded by ADR 033                                                                      |
| [`009-incremental-commit-policy.md`](../.agents/decisions/009-incremental-commit-policy.md)                                                                             | One logical change per commit, no push                                                     |
| [`010-project-file-format.md`](../.agents/decisions/010-project-file-format.md)                                                                                         | Version 1 JSON with exact source-PTS boundaries                                            |
| [`011-localized-interface.md`](../.agents/decisions/011-localized-interface.md)                                                                                         | English and Simplified Chinese interface with a saved setting                              |
| [`012-macos-homebrew-path-discovery.md`](../.agents/decisions/012-macos-homebrew-path-discovery.md)                                                                     | Homebrew path fallback for macOS GUI applications                                          |
| [`013-application-settings-file.md`](../.agents/decisions/013-application-settings-file.md)                                                                             | One settings file for the ffmpeg path and the export presets                               |
| [`014-export-cut-with-trim-after-seek.md`](../.agents/decisions/014-export-cut-with-trim-after-seek.md)                                                                 | Seeked input, trim on raw source PTS, one process, one output                              |
| [`015-windows-atomic-replace-retry.md`](../.agents/decisions/015-windows-atomic-replace-retry.md)                                                                       | Layered Windows rename with a bounded retry                                                |
| [`016-export-orchestration.md`](../.agents/decisions/016-export-orchestration.md)                                                                                       | One export at a time, one event, a 30-second publication wait                              |
| [`017-export-lifetime-across-application-exit.md`](../.agents/decisions/017-export-lifetime-across-application-exit.md)                                                 | A quit cancels a running export and waits a bounded time                                   |
| [`018-windows-child-processes-without-a-console.md`](../.agents/decisions/018-windows-child-processes-without-a-console.md)                                             | Every child process starts with no Windows console window                                  |
| [`019-scrub-audio-on-frame-step.md`](../.agents/decisions/019-scrub-audio-on-frame-step.md)                                                                             | A frame step plays a short audio burst at the new position                                 |
| [`020-platform-title-bar-and-export-action.md`](../.agents/decisions/020-platform-title-bar-and-export-action.md)                                                       | One title bar per platform, with the export action inside it                               |
| [`021-window-level-keyboard-shortcuts.md`](../.agents/decisions/021-window-level-keyboard-shortcuts.md)                                                                 | One window keyboard layer for play and the frame step                                      |
| [`022-playhead-scrub-display-target-and-coalesced-seeks.md`](../.agents/decisions/022-playhead-scrub-display-target-and-coalesced-seeks.md)                             | The playhead draws the seek target, and one seek runs at a time                            |
| [`023-audio-output-controls-in-presets.md`](../.agents/decisions/023-audio-output-controls-in-presets.md)                                                               | Audio bitrate, sample rate, and channels in each preset                                    |
| [`024-export-setup-step.md`](../.agents/decisions/024-export-setup-step.md)                                                                                             | The export dialog selects the preset before the save dialog                                |
| [`025-background-export-and-progress-display.md`](../.agents/decisions/025-background-export-and-progress-display.md)                                                   | A hidden export continues, and three places show its progress                              |
| [`026-editing-keys-in-the-window-keyboard-layer.md`](../.agents/decisions/026-editing-keys-in-the-window-keyboard-layer.md)                                             | The window keyboard layer takes the editing keys                                           |
| [`027-confirm-a-quit-that-loses-work.md`](../.agents/decisions/027-confirm-a-quit-that-loses-work.md)                                                                   | A close or a quit that would lose work asks first                                          |
| [`028-frame-timecode-display.md`](../.agents/decisions/028-frame-timecode-display.md)                                                                                   | Elapsed time shows as HH:MM:SS:FF by default                                               |
| [`029-show-and-open-the-export-output.md`](../.agents/decisions/029-show-and-open-the-export-output.md)                                                                 | Show and open the export output through its run                                            |
| [`030-trim-a-segment-edge-by-dragging.md`](../.agents/decisions/030-trim-a-segment-edge-by-dragging.md)                                                                 | Trim a segment edge by dragging it                                                         |
| [`031-order-dialog-buttons-by-platform.md`](../.agents/decisions/031-order-dialog-buttons-by-platform.md)                                                               | Order dialog buttons by platform                                                           |
| [`032-one-frontend-chunk-and-its-size-limit.md`](../.agents/decisions/032-one-frontend-chunk-and-its-size-limit.md)                                                     | One JavaScript entry chunk for all windows                                                 |
| [`033-main-agent-writes-the-code.md`](../.agents/decisions/033-main-agent-writes-the-code.md)                                                                           | The main agent writes, and another tool runs only on request                               |
| [`034-one-application-version-and-its-release-tag.md`](../.agents/decisions/034-one-application-version-and-its-release-tag.md)                                         | One version in `Cargo.toml`, and one `v` tag for each release                              |
| [`035-keep-playback-across-a-pointer-seek.md`](../.agents/decisions/035-keep-playback-across-a-pointer-seek.md)                                                         | A click or a drag on the timeline during playback keeps playing                            |
| [`036-choose-the-output-streams-at-export.md`](../.agents/decisions/036-choose-the-output-streams-at-export.md)                                                         | Export the video and the audio, the video only, or the audio only                          |
| [`037-player-first-navigation-keys.md`](../.agents/decisions/037-player-first-navigation-keys.md)                                                                       | The arrows jump in time, `,` and `.` step frames, ↑ and ↓ find edit points                 |
| [`038-settings-in-its-own-window.md`](../.agents/decisions/038-settings-in-its-own-window.md)                                                                           | Settings opens in its own window, with a grant for each command                            |
| [`039-recover-the-preview-after-a-decode-error.md`](../.agents/decisions/039-recover-the-preview-after-a-decode-error.md)                                               | A decode error mid-file stalls the preview, and the next seek reloads it                   |
| [`040-preset-schema-2-encoder-options.md`](../.agents/decisions/040-preset-schema-2-encoder-options.md)                                                                 | Encoder options, constant quality and a pixel format in each preset                        |
| [`041-test-a-preset-on-this-machine.md`](../.agents/decisions/041-test-a-preset-on-this-machine.md)                                                                     | A preset can be tested on this machine with its own arguments                              |
| [`042-mark-a-release-as-a-pre-release.md`](../.agents/decisions/042-mark-a-release-as-a-pre-release.md)                                                                 | The maintainer marks a published release as a pre-release                                  |
| [`043-write-the-audio-in-a-second-process.md`](../.agents/decisions/043-write-the-audio-in-a-second-process.md)                                                         | The audio of an export with video comes from a second `ffmpeg`, by a pipe                  |
| [`044-arrow-keys-step-a-frame-while-paused.md`](../.agents/decisions/044-arrow-keys-step-a-frame-while-paused.md)                                                       | Paused arrows step a frame, playing arrows jump 5 s, D and F step frames                   |
| [`045-select-several-segments-and-delete-them.md`](../.agents/decisions/045-select-several-segments-and-delete-them.md)                                                 | `Cmd`/`Ctrl` with a click or `A` selects segments, Delete removes them all                 |
| [`046-preview-through-mediasource-windows.md`](../.agents/decisions/046-preview-through-mediasource-windows.md)                                                         | A container the web view cannot open plays from fMP4 windows                               |
| [`047-show-the-source-of-each-build.md`](../.agents/decisions/047-show-the-source-of-each-build.md)                                                                     | The version shows with the commit and the branch of the build                              |
| [`048-copy-the-audio-of-one-segment.md`](../.agents/decisions/048-copy-the-audio-of-one-segment.md)                                                                     | An export of one segment can copy the packets of the source audio                          |
| [`049-queue-exports-in-the-backend.md`](../.agents/decisions/049-queue-exports-in-the-backend.md)                                                                       | Exports wait in a backend queue and start one after another                                |
| [`050-bound-the-preparation-of-an-export.md`](../.agents/decisions/050-bound-the-preparation-of-an-export.md)                                                           | Preparation of an export ends after a time limit or a Stop                                 |
| [`051-list-the-export-queue-for-a-new-page.md`](../.agents/decisions/051-list-the-export-queue-for-a-new-page.md)                                                       | A page that loaded again restores the export queue from the backend                        |
| [`052-several-sources-on-one-sequence.md`](../.agents/decisions/052-several-sources-on-one-sequence.md)                                                                 | Clips place sources on one sequence, and edit points name a clip                           |
| [`053-conform-several-sources-at-export.md`](../.agents/decisions/053-conform-several-sources-at-export.md)                                                             | One canvas, the highest frame rate and one audio format for several sources                |
| [`054-give-each-preset-an-audio-gain.md`](../.agents/decisions/054-give-each-preset-an-audio-gain.md)                                                                   | A preset can change the level of the exported audio by a gain in dB                        |
| [`055-run-an-export-in-a-work-directory.md`](../.agents/decisions/055-run-an-export-in-a-work-directory.md)                                                             | Each export runs in a work directory and reads its filter graph from a file                |
| [`056-show-the-audio-envelope-of-a-source.md`](../.agents/decisions/056-show-the-audio-envelope-of-a-source.md)                                                         | The menu of a clip label shows a cached audio envelope of a source on the timeline         |
| [`057-keep-rebuildable-files-in-the-cache-directory.md`](../.agents/decisions/057-keep-rebuildable-files-in-the-cache-directory.md)                                     | Files that QuipClip can make again go in subdirectories of the cache directory             |
| [`058-read-a-growing-flv-as-the-revision-of-its-import.md`](../.agents/decisions/058-read-a-growing-flv-as-the-revision-of-its-import.md)                               | An FLV that a recorder still writes reads as the bytes that its import read                |
| [`059-download-ffmpeg-from-pinned-release-builds.md`](../.agents/decisions/059-download-ffmpeg-from-pinned-release-builds.md)                                           | QuipClip downloads a pinned ffmpeg into the local data directory after consent             |
| [`060-search-the-homebrew-ffmpeg-full-keg-on-macos.md`](../.agents/decisions/060-search-the-homebrew-ffmpeg-full-keg-on-macos.md)                                       | macOS discovery also searches the keg of the Homebrew `ffmpeg-full` formula                |
| [`061-adjust-the-gain-of-an-export-by-its-true-peak.md`](../.agents/decisions/061-adjust-the-gain-of-an-export-by-its-true-peak.md)                                     | The Adjust switch measures an export and fills a gain for a true peak of -1 dBTP           |
| [`062-play-the-step-cue-of-a-native-source-on-macos-through-web-audio.md`](../.agents/decisions/062-play-the-step-cue-of-a-native-source-on-macos-through-web-audio.md) | On macOS a native source plays its frame step cue through the PCM cue of ADR 046           |
| [`063-calibrate-the-preview-again-after-a-calibration-that-failed.md`](../.agents/decisions/063-calibrate-the-preview-again-after-a-calibration-that-failed.md)         | An element that showed no first frame is replaced one time, and again on request           |
| [`064-keep-the-frame-step-cue-after-a-failure.md`](../.agents/decisions/064-keep-the-frame-step-cue-after-a-failure.md)                                                 | The PCM cue turns on again 3 s after a failure, except after a changed file                |
| [`065-give-a-segment-a-name.md`](../.agents/decisions/065-give-a-segment-a-name.md)                                                                                     | A segment can have a name of one line, set in a dialog with `F2`                           |
| [`066-change-the-export-order-in-a-dialog.md`](../.agents/decisions/066-change-the-export-order-in-a-dialog.md)                                                         | A dialog lists the segments of the export, and the user puts them in a new order           |
| [`067-export-the-selected-segments.md`](../.agents/decisions/067-export-the-selected-segments.md)                                                                       | The menu of a segment exports only the selected segments, as one ordinary export           |
| [`068-write-no-chapter-of-a-source-into-an-export.md`](../.agents/decisions/068-write-no-chapter-of-a-source-into-an-export.md)                                         | Each command that writes the output file has `-map_chapters -1`                            |
| [`069-export-one-frame-as-an-image.md`](../.agents/decisions/069-export-one-frame-as-an-image.md)                                                                       | Export Frame saves the frame that Mark In would mark as a PNG file                         |
| [`070-choose-the-audio-stream-of-a-source.md`](../.agents/decisions/070-choose-the-audio-stream-of-a-source.md)                                                         | The user can choose which audio stream of a source QuipClip reads                          |
| [`071-release-no-msi-package-for-windows.md`](../.agents/decisions/071-release-no-msi-package-for-windows.md)                                                           | The Windows build makes only the NSIS installer, and no MSI package                        |
| [`072-save-a-project-and-open-it-again.md`](../.agents/decisions/072-save-a-project-and-open-it-again.md)                                                               | The user saves a project file, and one Open action opens it and checks each source         |
| [`073-recover-the-work-after-an-exit-that-did-not-ask.md`](../.agents/decisions/073-recover-the-work-after-an-exit-that-did-not-ask.md)                                 | A recovery file keeps the work of a session (ADR 089 makes it autosaves)                   |
| [`074-play-the-program-in-the-preview.md`](../.agents/decisions/074-play-the-program-in-the-preview.md)                                                                 | Play Program and Play Joins play the segments of the export in the preview                 |
| [`075-send-the-whole-range-that-the-preview-asks-for.md`](../.agents/decisions/075-send-the-whole-range-that-the-preview-asks-for.md)                                   | The asset handler of the application sends a whole range, up to 64 MiB                     |
| [`076-set-the-videotoolbox-seed-to-quality-60.md`](../.agents/decisions/076-set-the-videotoolbox-seed-to-quality-60.md)                                                 | The macOS hardware seed writes HEVC at `-q:v 60`, not 80                                   |
| [`077-write-a-trace-of-the-frame-step-cue.md`](../.agents/decisions/077-write-a-trace-of-the-frame-step-cue.md)                                                         | The PCM cue writes its turn-offs, PCM ends and misses to a small file in the log directory |
| [`078-carry-the-step-cue-to-the-frame-that-the-step-shows.md`](../.agents/decisions/078-carry-the-step-cue-to-the-frame-that-the-step-shows.md)                         | A step across a join and a step that the calibration released play their cue               |
| [`079-place-the-cue-pcm-after-a-jump-of-the-audio-timestamps.md`](../.agents/decisions/079-place-the-cue-pcm-after-a-jump-of-the-audio-timestamps.md)                   | The PCM of the step cue follows a jump of the audio timestamps of more than 5 ms           |
| [`080-let-a-preset-turn-on-adjust-and-seed-h264-with-flac.md`](../.agents/decisions/080-let-a-preset-turn-on-adjust-and-seed-h264-with-flac.md)                         | A preset can turn on Adjust, and a seed writes H.264 and 24-bit FLAC into MKV              |
| [`081-open-the-main-window-at-a-size-that-a-16-9-picture-fills.md`](../.agents/decisions/081-open-the-main-window-at-a-size-that-a-16-9-picture-fills.md)               | The main window opens at a size where a 16:9 picture fills the preview area                |
| [`082-open-the-main-window-at-the-width-of-the-transport-bar.md`](../.agents/decisions/082-open-the-main-window-at-the-width-of-the-transport-bar.md)                   | The main window opens at the narrowest 16:9 size that shows the whole transport bar        |
| [`083-let-the-duplicate-pts-rule-skip-callbacks-within-0-1-ms.md`](../.agents/decisions/083-let-the-duplicate-pts-rule-skip-callbacks-within-0-1-ms.md)                 | Two frame callbacks within 0.1 ms are not two frames for the duplicate PTS rule            |
| [`084-keep-play-in-the-middle-of-the-transport-bar.md`](../.agents/decisions/084-keep-play-in-the-middle-of-the-transport-bar.md)                                       | Play stays in the middle of the transport bar, and the minimum width becomes 1235          |
| [`085-recognize-the-speech-of-the-export-as-subtitles.md`](../.agents/decisions/085-recognize-the-speech-of-the-export-as-subtitles.md)                                 | On macOS, QuipClip recognizes the speech of the export, shows it, and saves it as SubRip   |
| [`086-style-the-scroll-bar-of-the-timeline-on-macos.md`](../.agents/decisions/086-style-the-scroll-bar-of-the-timeline-on-macos.md)                                     | On macOS, the timeline takes the thin scroll bar, with a thumb while the view overflows    |
| [`087-let-a-preset-choose-the-streams-that-the-export-starts-with.md`](../.agents/decisions/087-let-a-preset-choose-the-streams-that-the-export-starts-with.md)         | A preset chooses the streams that the switches of the export dialog start with             |
| [`088-merge-the-changed-fields-of-a-preset-draft-after-a-conflict.md`](../.agents/decisions/088-merge-the-changed-fields-of-a-preset-draft-after-a-conflict.md)         | After a conflict, the preset editor keeps the changed fields and takes the rest from disk  |
| [`089-keep-the-latest-work-of-each-project-as-an-autosave.md`](../.agents/decisions/089-keep-the-latest-work-of-each-project-as-an-autosave.md)                         | Each project keeps its latest work as an autosave, and an import or an open offers it      |
| [`090-handle-three-cases-of-a-newer-settings-document.md`](../.agents/decisions/090-handle-three-cases-of-a-newer-settings-document.md)                                 | Stale saves behind a Restore fail, re-adding a preset needs room, results match fields     |
| [`091-recognize-a-whole-video-and-list-its-subtitles.md`](../.agents/decisions/091-recognize-a-whole-video-and-list-its-subtitles.md)                                   | A recognition reads one whole video, and a window lists its subtitles                      |
| [`092-recognize-speech-on-windows-with-vulkan.md`](../.agents/decisions/092-recognize-speech-on-windows-with-vulkan.md)                                                 | On Windows, Fun-ASR-Nano runs on a discrete GPU with Vulkan, or on the CPU                 |
| [`093-end-each-child-process-on-windows-with-a-job-object.md`](../.agents/decisions/093-end-each-child-process-on-windows-with-a-job-object.md)                         | On Windows, a kill ends a child process and each process that it started                   |
| [`094-import-and-export-subtitles-in-the-subtitle-window.md`](../.agents/decisions/094-import-and-export-subtitles-in-the-subtitle-window.md)                           | The subtitle window imports SRT and JSON files, and exports to both formats                |
| [`095-edit-the-subtitles-in-the-subtitle-window.md`](../.agents/decisions/095-edit-the-subtitles-in-the-subtitle-window.md)                                             | The user edits and deletes subtitles in the list, with the Undo of the timeline            |
| [`096-cut-a-piece-at-its-long-audio-gaps.md`](../.agents/decisions/096-cut-a-piece-at-its-long-audio-gaps.md)                                                           | The plan cuts the audio of a piece at long gaps, so silence does not fill the memory       |
| [`097-show-the-check-of-the-audio-while-a-job-prepares.md`](../.agents/decisions/097-show-the-check-of-the-audio-while-a-job-prepares.md)                               | A job that prepares shows how far the check of its audio is                                |
| [`098-keep-the-place-of-the-audio-when-its-format-changes.md`](../.agents/decisions/098-keep-the-place-of-the-audio-when-its-format-changes.md)                         | Audio that changes its format in the middle keeps its place in an export                   |
| [`099-give-flac-a-block-size-when-it-reads-the-graph.md`](../.agents/decisions/099-give-flac-a-block-size-when-it-reads-the-graph.md)                                   | The command names the block size of `flac` and `wavpack` when they read the graph          |
| [`100-give-each-piece-its-planned-pictures.md`](../.agents/decisions/100-give-each-piece-its-planned-pictures.md)                                                       | Each piece has its planned number of pictures, so the audio of later pieces stays in place |
| [`101-export-a-source-whose-picture-size-changes.md`](../.agents/decisions/101-export-a-source-whose-picture-size-changes.md)                                           | A source can change its picture size, and an export fits each picture                      |
| [`102-end-each-export-with-an-older-ffmpeg.md`](../.agents/decisions/102-end-each-export-with-an-older-ffmpeg.md)                                                       | An export ends also with the FFmpeg versions that wait for ever at two kinds of pieces     |
| [`103-go-on-with-the-preview-across-a-change-of-the-picture-size.md`](../.agents/decisions/103-go-on-with-the-preview-across-a-change-of-the-picture-size.md)           | On macOS, the preview goes on where the picture size changes in the middle of a window     |
| [`104-use-the-picture-size-of-the-marked-place.md`](../.agents/decisions/104-use-the-picture-size-of-the-marked-place.md)                                               | Export Frame and the export dialog use the picture size of the marked place                |
| [`105-export-a-piece-across-a-change-of-the-colors.md`](../.agents/decisions/105-export-a-piece-across-a-change-of-the-colors.md)                                       | With FFmpeg 9.1, a piece across a change of only the colors has all its pictures           |
| [`106-keep-an-flv-playing-where-its-audio-or-both-tracks-are-missing.md`](../.agents/decisions/106-keep-an-flv-playing-where-its-audio-or-both-tracks-are-missing.md)   | The preview of an FLV goes on where the recording has no audio, or no audio and no video   |
| [`107-show-the-right-picture-in-a-cut-mp4-and-after-each-seek.md`](../.agents/decisions/107-show-the-right-picture-in-a-cut-mp4-and-after-each-seek.md)                 | A cut MP4 has the right marks, and a seek to a PTS shows the picture of that PTS           |
| [`108-show-the-right-pts-at-the-first-seek-behind-a-playback.md`](../.agents/decisions/108-show-the-right-pts-at-the-first-seek-behind-a-playback.md)                   | On macOS, the first seek behind a playback of an MP4 gives the right mark                  |
| [`109-open-audio-files-in-projects-of-their-own.md`](../.agents/decisions/109-open-audio-files-in-projects-of-their-own.md)                                             | A project can have audio files in place of videos, with steps of 10 ms and its own player  |
| [`110-let-a-recognition-run-behind-the-editor.md`](../.agents/decisions/110-let-a-recognition-run-behind-the-editor.md)                                                 | A recognition of speech continues while its dialog is closed, and the status bar shows it  |
| [`111-offer-a-recognition-in-the-subtitle-window.md`](../.agents/decisions/111-offer-a-recognition-in-the-subtitle-window.md)                                           | The subtitle window opens the Recognize Speech dialog, and shows a recognition that runs   |
| [`112-read-the-source-of-a-recognition-once.md`](../.agents/decisions/112-read-the-source-of-a-recognition-once.md)                                                     | A recognition copies the audio of a video once, and makes the envelope from the copy       |
| [`113-load-agent-instructions-by-task.md`](../.agents/decisions/113-load-agent-instructions-by-task.md)                                                                 | Load agent instructions by task and select local checks by impact                          |
| [`114-fix-the-chunk-warning-threshold.md`](../.agents/decisions/114-fix-the-chunk-warning-threshold.md)                                                                 | A fixed Vite warning threshold of 4096 kB                                                  |
| [`115-connect-ai-tools-to-the-running-editor.md`](../.agents/decisions/115-connect-ai-tools-to-the-running-editor.md)                                                   | An AI window controls the local MCP server in the running editor                           |
| [`116-give-an-mcp-client-read-access-to-one-project.md`](../.agents/decisions/116-give-an-mcp-client-read-access-to-one-project.md)                                     | An MCP client reads one project from the main window                                       |
| [`117-pair-an-ai-client-with-one-editor.md`](../.agents/decisions/117-pair-an-ai-client-with-one-editor.md)                                                             | A local bridge pairs an AI client with one or more editors                                 |
| [`118-read-pictures-and-sound-with-mcp.md`](../.agents/decisions/118-read-pictures-and-sound-with-mcp.md)                                                               | An optional permission lets a client read pictures and sound from a clip                   |
| [`119-let-an-mcp-client-control-the-editor.md`](../.agents/decisions/119-let-an-mcp-client-control-the-editor.md)                                                       | The user can allow playback control, segment edits and export setup separately             |
| [`120-set-up-the-bridge-from-the-connection-prompt.md`](../.agents/decisions/120-set-up-the-bridge-from-the-connection-prompt.md)                                       | The prompt includes bridge settings and the AI window fits its content                     |
| [`121-let-an-mcp-client-use-selected-folders-and-run-jobs.md`](../.agents/decisions/121-let-an-mcp-client-use-selected-folders-and-run-jobs.md)                         | A client can use selected folders, recognize speech and export to new files                |
| [`122-use-local-absolute-paths-for-mcp-files.md`](../.agents/decisions/122-use-local-absolute-paths-for-mcp-files.md)                                                   | A client with file permissions supplies absolute local paths                               |

## Shape

```
+-------------------------------------------------------------+
|  React frontend                                             |
|                                                             |
|  AppShell -> TitleBar | Preview | Transport | Timeline | Bar |
|                  |          |                    |          |
|  Zustand stores: media, timeline, playback, ffmpeg,         |
|                  settings, export, timeline viewport        |
|                  |                                          |
|  lib/time.ts  (Rational, PTS, checked browser conversions) |
+------------------|------------------------------------------+
                   |  Tauri commands and events
+------------------|------------------------------------------+
|  Rust backend    v                                          |
|                                                             |
|  commands/   the IPC surface                                |
|  app_cache/  the cache layout, and its cleanup at start     |
|  ffmpeg/     locate, probe, capabilities, export, preview,  |
|              envelope, install                              |
|  speech/     engines, model, workers, recognition           |
|  download.rs the download of a pinned file                  |
|  flv/        FLV tags, keyframe locator, keyframe cache     |
|  settings/   the settings file                              |
|  fsutil.rs   atomic file replacement                        |
|  procutil.rs the start and the end of child processes       |
|  project/    the .qcproj file                               |
|  time.rs     Rational and decimal-string timestamp types    |
+------------------|------------------------------------------+
                   |  process
                   v
              ffmpeg / ffprobe, and the speech workers
```

Rust owns every operation that touches the file system, starts a process, or downloads a
file. One download is not in Rust: the Apple speech worker asks macOS to install the assets of a
language (ADR 085). The frontend owns presentation and the edit state.

Rust also builds the main window. No configuration file creates it. The setup hook builds it
at the narrowest size that shows the whole transport bar with Play in the middle. A 16:9
picture fills the preview area at that size. The work area of the primary monitor can make the
window smaller, but not narrower than that bar, which is also the minimum width.
`src-tauri/src/main_window.rs` computes the size from the fixed heights of the shell and a
measured width of the transport bar. A frontend test compares the heights with their sources.
See ADR 081, ADR 082 and ADR 084.

## AI tools

The AI button after the volume slider opens a separate window (ADR 115). The
window controls a local Model Context Protocol (MCP) server in Rust. The
server uses Streamable HTTP on the loopback interface. Each instance starts
with its server off. When the user enables the server, the operating system
assigns a free port and QuipClip generates a new bearer token.
Only the AI window can read this token. The main window reads the status.
Closing the AI window leaves the server running until the user stops it
or exits QuipClip.

The same executable can run as an MCP bridge over stdio (ADR 117).
The client starts it with `--mcp-stdio`, even when no editor is open.
`connect` uses a one-time code from the AI window to select an instance.
The bridge and the editor keep a local channel open and a separate token
in memory for each connection. The bridge uses the connection ID in a
tool call to select the editor and the bearer token for its HTTP request.
Closing the channel revokes that token. A direct HTTP client can still
use the server address and token from the AI window.

The connection prompt includes the bridge settings and a separate
one-time code (ADR 120). It asks the client to get permission before
adding the bridge. Manual setup offers both stdio and direct HTTP.
Only the AI window can call `fit_ai_window` to adjust its height
within the work area of its display.

The service in `src-tauri/src/mcp/` asks the main window for the ID of
the current project when it starts (ADR 116). It keeps this ID until it
stops. Each request has a separate ID and a time limit. The `mcp:read`
event carries only the request ID. Only the main window can call
`take_mcp_read` and `answer_mcp_read`.

The reader in `src/features/mcpProject/` uses the live stores. It reports
the clips and export segments, the playback state, existing subtitles
and the levels of an existing audio envelope. The project ID and revision
let a client check that successive reads refer to the same edits. A new
main page or a project that the user opens has a new ID. A project
that the client opens with permission keeps the shared ID and advances
the revision (ADR 121).

The AI window can enable media reads for one start of the server
(ADR 118). For these calls the main window identifies the source
of the clip in a private answer to Rust. Rust decodes bounded samples
with external FFmpeg and checks the project again. The MCP client
gets JPEG or WAV content. It cannot choose a file path or change the
playhead with these tools.

For one FLV recording, the server can keep the index and the ranges
already checked for configuration changes (ADR 098). A later read of
the same source revision can continue this check after a timeout.
The index belongs to the project grant. It holds no open file or
decoded media.

The user can also enable playback control, segment edits and export
setup independently (ADR 119). Rust checks the permission and the
access at the handoff. The main window checks the project, revision
and time limit before it runs an action. A client can undo or redo
only its own next step. The editor keeps that information in memory.
Opening export settings leaves the destination and the start to the user.

ADR 121 adds independent permissions for input files, saving projects,
recognition and direct export. With ADR 122 the client supplies absolute
local paths. The server starts without a folder selection. Rust checks
each path, including the sources of a project in other directories.
Only `list_files` returns absolute paths to the client. Automated writes
can publish only a new file.
The main window runs the work through the existing editor services.
It tracks jobs by access and project. Only the same access can query a
job or request cancellation of its recognition or export. The editor
retains its own controls.

## Localization

See ADR 011.

ADR 011 requires the localization feature to support English and Simplified Chinese. The
feature must bundle `en` and `zh-CN` message catalogs with the application. It must use
`i18next` for message lookup and formatting, and `react-i18next` for React integration.

The feature must persist an application setting with the value `system`, `en`, or
`zh-CN`. The setting must not be part of a `.qcproj` file. The default value is `system`.
When the setting is `system`, the frontend must examine `navigator.languages` in order. It
must select `zh-CN` when the first supported primary subtag is `zh`. It must select `en`
when that subtag is `en`. It must use `en` when no entry matches. A change to the language
setting must update the interface without an application restart.

React must translate application text from stable semantic keys. Rust and Tauri commands
must return stable error codes and named values instead of user-facing sentences. The
frontend must translate these application errors. It may append unchanged operating-system
or `ffmpeg` diagnostic text to a localized error.

Number, date, and list formatting must use `Intl` with the resolved locale. Media elapsed
time, file paths, technical identifiers, and raw `ffmpeg` output keep their defined format.

English must be the source and fallback language. New messages must use named placeholders.
Components must not assemble sentences from translated fragments. The independent review
that ADR 033 requires must also check new or changed English and Simplified Chinese text.

## Time

See ADR 002. This is the foundation. Everything else depends on it.

`Rational { num, den }` is the canonical Rust rational type. It crosses the IPC boundary
as `{"n": ..., "d": ...}`. A video time base gives seconds per stream tick.

Rust defines distinct `Pts`, `TickCount`, and `FrameCount` types. TypeScript defines the
corresponding branded types. These integer values cross JSON as canonical decimal strings.
This rule preserves the full signed `i64` PTS range.

Each segment stores `[inPts, outPts)` as two edit points. An edit point is a clip and a PTS
in the video stream of the source of that clip (ADR 052). `inPts` is inclusive. `outPts` is
the PTS of the first excluded presented frame, or the end of its clip. When both edit points
are on one clip, the exact duration is `(outPts - inPts) * videoTimeBase`.

`videoDurationTicks` is source-extent metadata. It is not the end boundary of the final
presented frame. `approximateDurationSeconds` can support UI layout, browser seek requests,
the range that a recognition of speech reads (ADR 091), and the place where the probe starts
to read the end of the video. Neither duration value can create an edit boundary. When the
probe finds it, `videoEndPts` is the end boundary of the final presented frame (ADR 052).

TypeScript uses `BigInt` and exact rationals for canonical calculations. It converts to a
JavaScript number only for browser APIs, pixel layout, and the times of subtitles (ADR 085,
ADR 091), which no edit reads. Checked conversion helpers reject non-finite values, unsafe
integer conversions, and invalid media times.

Raw PTS values from different sources are unrelated. Multi-source cumulative output
positions use exact rational durations or exact rescaling to a runtime common time base.
QuipClip does not persist a project timeline time base or segment timeline starts.

The output frame rate is `renderSettings.frameRate`. It is a future render setting. It
does not define edit positions. The UI shows sequence time, the elapsed time from the start
of the sequence (ADR 052). It shows `HH:MM:SS:FF` by default, with frames from the nominal
rate for display and for typed timecode navigation only. It shows `HH:MM:SS.mmm` when the
user chooses it, or when the sequence does not meet the frame rules of ADR 028 and ADR 052.
Two clips with two nominal rates are an example.

## Preview

See ADR 003.

An HTML5 `<video>` element plays the file over the Tauri asset protocol. The element
supplies audio and keeps sound and picture together.

The asset protocol is off by default. It needs an entry in `tauri.conf.json`, a `media-src`
entry in the CSP, and a scope that Rust extends for each file the user opens, and for that
file only. A file drop is the exception: Tauri itself adds every dropped file and
folder to the scope. ADR 003 records why the application accepts that.

The application has its own handler for the `asset` scheme (`src-tauri/src/asset_protocol.rs`,
ADR 075). The handler of Tauri sends at most 1000 KiB for each range. WKWebView fails an MP4
when it gets less than a whole sample table. A long recording has tables of several MB. The
handler of the application sends all of a single bounded range, up to 64 MiB. An open-ended
range still gets at most 1000 KiB. The handler asks the asset scope of Tauri.

The two target web views decode different codec sets. A source whose container the web view
cannot open plays through a `MediaSource` (ADR 046). This applies to FLV, MPEG-TS, and MKV on
macOS, when `MediaSource.isTypeSupported` accepts the video codec. On macOS, it also applies to most
H.264 MP4 files whose picture size changes. The import looks for the change in the tables and the
keyframes of the file (ADR 103). FFmpeg remuxes one window of
the source at a time into fMP4 with `-c copy`. Rust sends the bytes to the page through a
channel. For FLV, Rust finds the keyframe itself and writes the window to the stdin of FFmpeg.
Where the AAC audio of a recording is missing beside its video, Rust adds silent audio frames
(ADR 106).
FFmpeg cannot seek in an FLV without a keyframe index: it reads the file from its start. For
MPEG-TS, MKV and MP4, FFmpeg seeks with `-ss`. When the picture size changes inside a window, Rust puts a
second header into it (ADR 103). The preview reads only the windows that it plays. It
writes only a keyframe sidecar to the application cache directory (ADR 057). AVI,
ASF (WMV) and a video codec that the web view cannot decode keep the decode failure panel.

The windows keep the absolute source timestamps, and the page sets `timestampOffset` so that
media time 0 is `videoStartPts`. The calibration of such a source is therefore known before its
first frame. A self-check compares the first frame callback with the first frame of the window. The page acknowledges each chunk, so FFmpeg and the reads of a network share stop while
the page has 8 MiB that it did not append. A seek outside the buffered data requests a new window
at the keyframe at or before the target. `src/features/playback/mse/` holds the page side: the
fMP4 parser, the window client, the MediaSource controller, and the Web Audio cue.
`src/components/preview/previewPath.ts` chooses the path of a source.

For every other source, the first `requestVideoFrameCallback` after source load supplies a
browser `mediaTime` anchor. QuipClip associates that value with `videoStartPts`. Later callbacks confirm the
browser-presented frame and its `mediaTime`. QuipClip infers source PTS through the
calibrated mapping. RVFC does not report raw FFmpeg PTS. WKWebView presents no frame of a
paused element before a seek or a play, so on macOS the store plays the element muted, at a
quarter of the normal rate, until its first frame callback, and pauses it there
(`primeFirstFrame`, ADR 003). An MP4 that was cut without a new encode can hide frames in
front of its first one. The import on macOS then reads the media time of the first frame from the
file. The store takes this time as the anchor, and it sends one seek in place of the play (ADR 107).
WebKit can lose the frame callback of the first paused seek behind a playback. So on macOS, the store
lets this seek wait in its queue. The page waits for two animation frames and requests the callback
again, and then the seek starts (ADR 108).

Version 1 precise editing assumes a continuous, linear, slope-one mapping between the
browser timeline and source PTS. It also assumes that separately editable presented frames
have distinguishable timestamps. A detected duplicate inferred PTS disables precise
editing for that source.

Media without `start_pts` can still play. Missing `start_pts`, missing RVFC support, or an
invalid conversion disables precise edit actions. Browser `currentTime` then supplies an
explicitly approximate display and seek fallback, for the preview timecode and for the timeline
playhead alike. The status bar and a badge beside the preview timecode name the position as
approximate. Their tooltips, and the tooltips of the disabled mark buttons, explain why the
mark actions are unavailable.

An element that showed no first frame can be replaced (ADR 063). When the wait of a deferred
navigation for the first frame runs out, the store replaces the element one time, through the
reload of ADR 039, and the new element calibrates as a new attachment. When that wait runs out
again, the calibration is `unavailable`, and the store reports `canRecalibrate` under the
conditions of ADR 063. The approximate-position item of the status bar and the badge beside the
preview timecode are then buttons that start the same reload, and the new element goes back to
the position of the playhead. From the start of such a reload until the new element is ready,
the store reports `isRecalibrating` and handles the old element as a stalled one. Every other
cause of `unavailable` stays for the element, and a denial of a source stays for the session.

Two questions look like one, and one predicate must not answer both. Which clock supplies
the number is answered by `isPlaybackPositionApproximate`, which is also true for the one
frame interval between a seek and the callback that answers it, because the store never
updates the inferred PTS optimistically. Whether the interface marks the position for the
user is answered by the calibration status alone. The preview badge and the status bar both
take the second answer. A mark that took the first appeared and disappeared on every frame
step, at the rate of the key repeat, and reported a condition that was over before the user
could read it. Only `unavailable` shows the approximate warning. While the calibration is
still open, the status bar shows a neutral "Preparing the preview…" chip after a short
delay, and a navigation in that time is deferred until the first frame (ADR 022).

The browser clock is a position on the browser media timeline, which does not always start at
zero, while every other value on the ruler is elapsed time from the start of the source. The
playback store therefore subtracts the timeline origin it reads at `loadedmetadata` before it
publishes the value, and adds it back for an approximate seek, so both axes agree. That origin
is the same reading the calibration anchor guard already trusts. QuipClip does not use
`seekable.start(0)` as the source timestamp origin.

V1 navigation buttons step by a nominal frame interval. They use `avg_frame_rate`, then
`r_frame_rate`. On a calibrated source with a constant rate and a fine time base, a step aims
at the middle of the next nominal frame, because a container can round the real frame start
past its nominal start (ADR 022). RVFC reports the frame that the browser actually presented.
Exact adjacent frame stepping needs future frame-boundary discovery or another decoder.

A frame step also plays a short piece of the sound at the new position, because the picture
alone frequently does not identify the correct frame. A second, hidden `<audio>` element
carries the same asset URL as the preview element. One controller in
`src/features/playback/scrubAudio.ts` seeks that element and plays 50 milliseconds of its
media. `seekNominal` starts a burst, and so does a scrub seek during a drag of the playhead
(ADR 022). Every other playback action stops one, so a cue and the real playback never
sound together. A `MediaSource` source has no such element: its cue plays PCM that FFmpeg decodes
from each window, through Web Audio, with the same rules (ADR 046). A failure of its audio
lane or of its output turns it off for 3 seconds. The cue keeps its PCM through that time. A
failed PCM process of an FLV video window ends the PCM of that window only. Only a file that
changed after its import keeps the cue off (ADR 064). The cue and the backend write each
turn-off, each PCM end, and at most one request in 2 seconds that found no PCM to
`cue-trace.jsonl` in the log directory of the application (ADR 077).

The controller stops the element when its media clock reaches one burst past the latest
target. A timer is not correct, because the clock of Chrome can stand almost still for 300
to 455 milliseconds after a seek. The controller reads the clock only after the `seeked`
event of the burst and the `playing` event, in either order. A held key that steps forward
extends the current burst instead of a restart, while the element plays no more than 0.75
seconds behind the target, so a hold near real time sounds continuous. A drag keeps the
sound within 0.1 seconds of the pointer.

The element is mounted only for a source that has an audio stream, only while the playback
store reports that it is attached to that same source revision, and only after the
calibration status leaves `calibrating`. The identity test is what makes the gate correct:
the render that first carries a new source still holds the store state of the previous one,
so a boolean is stale exactly when it decides. The element therefore cannot delay the
calibration anchor. See ADR 019.

The playhead draws the target of the last seek request at once, before the video presents
the frame. That target is for display only. The edit actions still wait for RVFC, so a mark
always writes the PTS of the presented frame. The playback store runs one element seek at a
time: a request that arrives while the element seeks replaces the queued request, and the
`seeked` event starts it. Each seek therefore completes, and the picture changes during a
drag. A drag uses `fastSeek` where the web view has it, and the release always ends with an
exact seek. See ADR 022.

The _Source_ preview plays the sequence, one clip at a time (ADR 052). ADR 074 adds the
_Program_ preview. Play Program plays the segments of the export one after another, and Play
Joins plays only the parts at each join, so the user can watch what the export will contain.
Each part is on one clip, and the preview pauses for a seek between two parts.
`src/features/sequence/programParts.ts` makes the list of the parts. The playback of the
sequence (`src/features/sequence/playback.ts`) runs the list. It asks the playback store for
one segment playback for each part. The store sets a stop point for the part, and it reports
when the playback reached that stop or the end of the media. The run then first tests that
the program did not change and that the playback has no fault, and it goes to the next part.
A seek or a change of the playback by the user, an edit of the program, a fault of the
playback, and a part that makes no progress for 10 seconds end the run.

The timeline can show the audio envelope of a source, so the user can find where a person
sings or speaks in a long recording. For a video, it is off by default, and the menu of a clip
label starts it. For an audio file, it starts by itself (`src/features/waveform/autoStart.ts`,
ADR 109). One job at a time reads the whole file through FFmpeg. Rust folds the audio into
buckets of 10 ms, each with a peak and an RMS level. It sends the buckets through a channel, so
the envelope fills from left to right. An FLV goes to FFmpeg as runs of its audio tags. A direct
read puts the audio at the wrong time after a changed AAC configuration, and it drops the
recording after a restart of the timestamps. The result goes into a cache of at most 256 MiB in the application cache
directory, and the Settings window can clear it. One canvas above the segments draws the
envelope of each clip. See ADR 056. A recognition of speech normally also writes the envelope of its
video into the cache (ADR 112).

## Audio sources

See ADR 109.

A project can have audio files in place of videos. All clips of a sequence have sources of one
kind. The import and the open of a project refuse a mix. The probe decides the kind, and not the
extension: a file with an audio stream and no pictures is an audio source (`audioOnly`). Its
preferred audio stream gives the times. The fields with `video` in their names hold the facts of
that stream, so the edit model and the project file stay as they are.

An audio source has no frames. The page gives it steps of 10 ms
(`src/features/media/audioSource.ts`). The keys, the marks and the trim use these steps, and the
timecode shows milliseconds. Several audio clips have no common grid, because each clip starts its
own steps. `src/features/sequence/audioSteps.ts` finds the steps of such a sequence.

No media element plays an audio source, because the players of the web views go to a wrong place
in some formats. FFmpeg decodes windows of 20 s to PCM, as preview windows of ADR 046. The page
plays the PCM with Web Audio (`src/features/playback/audio/`). The player has the interface of a
media element that the playback store reads. The step cue is the PCM cue of ADR 062, on macOS and
on Windows.

An export of audio sources has the streams `audioOnly`. The loudness measurement, the recognition
of speech and `export_piece_starts` use the plan of such an export. The envelope of an audio
source starts by itself (`src/features/waveform/autoStart.ts`).

## Export

See ADR 004 and ADR 014.

ADR 004 gives the semantic steps. ADR 014 selects the command shape from measurements on
ffmpeg 9.0.1. ADR 016 adds the orchestration. The renderer is written, and `start_export` and
`cancel_export` are registered commands. `start_export` answers with the run id before the run
prepares, and a failure of preparation is a `failed` event of the run. Preparation runs on a
helper thread. The export thread waits for it at most 180 seconds times the number of sources, or
about 2 seconds after a Stop (ADR 050). This time leaves out each read of the audio gaps, up to the
limit of that read. That limit grows with the size of the file (ADR 096). This time also leaves out
the scan of an FLV for its configurations (ADR 098) and the read of the pictures (ADR 101). Their limits
follow the same rule. After a run finishes, `reveal_export_output` shows the file that the run wrote in
the file manager. It takes the run identifier, never a path (ADR 029).

ADR 053 extends the export to pieces of several sources (ADR 052). The request names the
sources and the pieces, and preparation runs once for each source. With the preset value
`source`, the plan picks one canvas, the display size with the largest area, and fits each
other piece into it with Lanczos and black bars. It also picks the highest frame rate, the
highest sample rate and the layout with the most channels. An export without video in `libmp3lame`
can take stereo in place of that layout, because this encoder takes no more channels (ADR 098). A
piece without audio gets silence. Each export runs in its own work directory, and `ffmpeg` reads each
filter graph from a file there (ADR 055). An export joins at most 256 pieces and at most 83 sources.
The plan gives each source at least one input. Pieces too far out of source order fail before the save
dialog.

One export writes one output. One `-copyts`, placed once before the first input,
keeps the raw source PTS visible to the filter graph on every input. The renderer seeks each
input to `inPts * videoTimeBase - formatStartTime - SEEK_MARGIN_SECONDS`, clamps that value
at zero, and omits `-ss` when the result is zero. Each segment chain cuts with `trim` and
`atrim` on those raw PTS values. When an input has no graph in front (below), an `aformat` before
`atrim` pins its link to the source sample rate. The pieces of a run share one input link, so the
renderer writes this `aformat` once for them, in front of `asplit`. Each chain then resets the
timestamps to its In point, fills a late start or a gap of the audio with silence, and
normalizes the streams (ADR 014 measurement 20). The fill holds its silence in memory (measurement
21). So the plan **cuts** a long gap. In front of the fill, the chain takes the middle of the gap out
of the timeline. Behind the fill, it splits the audio at that point. `apad` then puts the silence
back and streams it (ADR 096). Before the plan, an export that reads source audio decodes the audio
of the segments with ffprobe to find the gaps inside the stream (measurement 28). The plan looks only
at **long gaps**: 1.25 s or more inside a piece, in front of audio of that piece. In a source with the
option of ADR 098 (below), a gap of exactly 1.25 s does not count. The plan cuts each long gap that
starts at an In point. Each piece then counts its longest long gap with no cut. While these counts are
more than 60 s in total, the plan cuts the longest gap that is left. When 256 more cuts are not
enough, it refuses the segments (`audioGapTooLong`). Each video chain names the pixel format of the
preset in front of `fps`. So FFmpeg converts a picture before `fps` repeats it through a gap of the
video (ADR 096). Behind `fps`, the chain cuts the piece at its planned number of frames. The audio
process uses the same number for the stand-in of that video, so both processes place the next piece at
the same time (ADR 100). The chains with these cuts stand directly behind the `concat` in the text of the
graph, so FFmpeg also converts the color matrix of a picture before `fps`. Every audio chain that reads the stream pads its audio with silence to the length of
the segment. In the audio process below, each chain also cuts its audio to that length. A segment that
the audio of the source does not reach then gets silence (measurement 23). The chains end in `concat`,
in project array order.

Some versions of FFmpeg never end at two kinds of pieces (ADR 102). The first kind has no output frame, and
`concat` must write silence at the end of the piece in front of it. The stand-ins of these two pieces (see the
audio process below) then have other lengths, so that `concat` does not wait. In the second kind, the input of a
later piece passes a change of the pixel format or the colors. The input of the first piece can have the same
effect when another input has only a few pictures. For each kind, QuipClip asks the installed `ffmpeg` with a
small command whether it has the fault (`src-tauri/src/ffmpeg/export/faults.rs`). The encoder of an `ffmpeg`
without the fault stays as it is. For the second kind, QuipClip also asks an `ffmpeg` with the fault at which
inputs it builds a new graph. The encoder then keeps its graph at a change in these inputs. For a
source with a display matrix, or for another size, it cannot do this. The export then fails with
`pictureFormatChangeUnsupported` before it starts, but only when it can wait without an end. An input
that ends with its file, and not at its Out point, does not cause the fault. When only such inputs are in
front of the change, the export stays as it is.

The audio of a recording can change its sample rate, its channels or its sample format. FFmpeg then
builds the filter graph again, and each filter starts at zero. When FFmpeg wrote audio before that, the
audio behind the change can come too late. So the read of the gaps also looks for such a change
(ADR 098). When it finds one, the process that filters the audio gets a small graph for each input of
that source. It is the file `n<n>` in the work directory. This graph converts the audio to one format
in front of the main graph, so the main graph never sees the change. It also pins the sample rate, in
place of the leading `aformat` of the chains. When the plan can name one layout, the graph also mixes
the channels to it. Each part of the audio then has the same level as in an export of that part alone
with the same rate and layout. When an encoder takes fewer channels, FFmpeg mixes again for it, and the
level can still change.

Three other kinds of sources get these graphs too:

- The read finds less than 1 s of audio with a known rate behind the last Out point of an input. The
  audio can go on behind the read, in another format.
- A part of the audio beside a gap, or beside a jump back of the timestamps, is too short to show its
  sample rate.
- The audio is in AC-3, E-AC-3 or DTS. Their frames can hold data for a downmix. A newer FFmpeg also
  builds the graph again when only these data change.

A source whose read failed gets no such graph. A copy of the audio has none either.

One audio packet of an MPEG-TS can hold several frames with one timestamp. FFmpeg calculates the times
of the others with the rate at the start of the stream. Behind a change of the rate, these times are
wrong. An option of the input then removes them (ADR 098).

One graph in front of another needs FFmpeg 7.1 or later. An older FFmpeg gives a wrong output when it
reads a change after it wrote audio. When the plan expects this, the job fails with
`audioFormatChangeUnsupported`. Each other job runs without these graphs and without the option. The
read does not know the place of each change exactly, and the plan ignores a short part in another rate.
So some jobs fail that would be right, and a few others give a wrong output (ADR 098).

The picture size of a recording can change too, for example after a reconnect. So an export with video
decodes the keyframes near its pieces with ffprobe, and it reads the size and the SAR of each one (ADR
101). An FLV mostly needs no decode, because its tags prove that nothing changes. An MP4 or a Matroska
file needs no decode when its header holds one parameter set and its packets hold none. When the size or
the SAR of a source changes, each of its inputs in the encoder gets `-reinit_filter:<index> 0`, so FFmpeg
keeps the graph. The fit step of the chains then has `eval=frame`, and expressions in place of numbers. So
each picture gets the fit for its own size. With the preset value `source`, the canvas has the largest
size in the pieces. The slices of an FLV then also need a proof of their heads, from a walk of all tags in
front of them. When the read or the proof fails, the export runs as for a source without a change. The
read also gives the pixel format, the color range and the color matrix. When only these change inside a
piece, and `ffmpeg` is 9.1, the input of the piece keeps its graph too. A scale step then converts each
picture to the colors of the output (ADR 105). With another version, such an export can still fail. A
source with a rotation and an FLV without slices have no such read. The setup step of the export dialog
shows the size of the canvas. The command `read_output_size` runs the same preparation for it in the
background, and the start of an export stops that read (ADR 104).

Each command that writes the output file has `-map_chapters -1` (ADR 068). Without it, FFmpeg
copies the chapters of a source into the output. From the encoder command they keep their
source times, and an MP4 or MOV file then has a wrong duration in its movie header.

An export with video and with audio from the stream runs two `ffmpeg` processes (ADR 043). The
audio process cuts the audio of each segment and writes it as WAV to its stdout. The encoder cuts
the video, reads that WAV stream as `pipe:0`, and maps it past its graph. Each main graph has a stand-in
for the half of the other process, so that `concat` places each segment as one process would. The
graph of the encoder has no audio input, so FFmpeg never keeps decoded video while it waits for
audio that comes late, never, or after a gap. An export without video, an export without audio, and
an export whose audio stream holds no packets stay one process. The last kind has two processes when
the installed `ffmpeg` would never end with the graph of one process (ADR 102).

An export of one segment in one clip can copy the packets of the source audio in place of the audio
chain (ADR 048). The setup step shows a Copy audio switch where the import probe allows a copy. The plan
copies only when the read of the frames shows audio that covers the segment, and the segment lasts
three audio frames or more. The format of the audio must not change in the segment, or so near to it
that the change can lie inside. The read must also show no other sample rate, no other count of
channels and no other layout than the probe (ADR 098). Otherwise the plan encodes the audio. A refused
copy alone does not fail the export. With video, a second `ffmpeg` cuts the packets with an output
`-ss` and `-to` under `-copyts` and writes them as NUT to the encoder. Without video, one `ffmpeg`
writes the file and has no graph. Each end of the copied audio lies within one packet of its point, or
2 ms more at the In point. The audio keeps its place against the video.

The export probes the source again before it plans. The probe analyzes about the first 5 s of the
file, so it misses a later audio start in MKV, MPEG-TS and MPEG-PS. An export that writes audio
therefore also reads the first packet of the audio stream, and corrects the start with it. When that
read fails, the start of the probe stays, and the export continues (ADR 014 measurement 24). The plan
uses this start for the first gap only when the read of the gaps fails or counts no frame for them
(ADR 096). With the length of the stream, this start also tells where the audio can end (ADR 098). In
MPEG-TS and MPEG-PS, the probe also reports no sample rate for such audio. The export then reads the
rate again from the position of that packet (measurement 25).
When that read lists no packet and reports no error, and the container records no audio, the
stream holds no packets. An export with video then generates the silence of each segment with
`anullsrc` and reads no input for the audio. The plan refuses an audio-only export with
`sourceHasNoAudio` (measurement 26).

The plan chooses the inputs from the pieces (ADR 055). Up to 83 pieces get one input each.
More pieces form runs in source order, and the plan gives each run one input and at most one seek. When
several pieces read one input, `split` or `asplit` divides it. One assignment serves both processes.

The final `aformat` of each audio chain takes its sample rate and its channel layout from the
preset (ADR 023). For the sample rate, the value `source` selects the highest rate that the probes
report. For the channels, it normally omits the layout option. When the chains need one layout, the
option names the one that the plan picked (ADR 053, ADR 098). The leading `aformat`, or the graph in
front of the input, still pins the source rate. When an encoder cannot accept the requested format,
ffmpeg converts the samples in front of it.

When `flac` or `wavpack` reads the audio from the graph, and not from the pipe of the audio process,
the command also names the size of the audio blocks, with `-frame_size:a 4608` (ADR 099). Without this
option, FFmpeg 9.0 and later take that size from the first audio frame. The In point can cut this
frame to a few samples, and both encoders refuse a size outside of their limits. An export whose audio
is all silence has this option also when it has the two processes (ADR 102).

A preset with a gain (ADR 054) adds one `volume` chain behind `concat`, in the process that filters
the audio: the audio process of ADR 043, or the one process of an export without video. `concat`
writes `[ac]`, and `[ac]volume=-1.0dB[a]` writes the label that the command maps. The encoder of
ADR 043 and a plan of silence get no gain, and a copy of the audio applies none.

The setup step can replace that gain for one export (ADR 061). The Adjust switch at the end of the
Gain row measures the audio that the export writes, with a gain of 0. When FFmpeg mixes the channels
for the encoder, the measurement reads the audio before that mix. A Rust meter of BS.1770-4 reads the
WAV output of the audio process and gives the integrated loudness and the true peak. The step then
fills the field with the gain that brings the true peak to -1 dBTP or lower. That gain only cuts. The
request carries it in `adjustedAudioGainTenthsDb`. An export with that field
encodes its audio, so the Copy audio switch is locked while Adjust is on. A preset can turn the
Adjust switch on by default (ADR 080). The switch takes that default for another preset, for a
changed default of the same preset, and for the first preset after the media changes. A turn by
the user lasts until then.

The export action opens the export dialog at a setup step (ADR 024). The flow controller
first examines the running export, the media, the segments, and the source revision. The
setup step then shows the presets, with the active preset selected, and a summary of the
selected preset. "Export…" opens the native save dialog with the extension of that preset's
container. A cancel there returns to the setup step. An export with a preset that is not
active saves that preset as the active preset, and a failed save does not stop the export.
The request carries the whole selected preset, and the run reads no preset from the settings
file (ADR 024).

The summary of the setup step has a switch for the video and a switch for the audio (ADR 036).
The request carries the streams of the two switches in `streams`. A preset gives the default of
the switches (ADR 087). The switches take that default for another preset, for a changed default
of the same preset, and for the first preset after the media changes. A turn by the user lasts
until then. A preset always holds the settings of both streams, and a stream that the user turns
on encodes with the settings of the preset. A copy of the source audio (ADR 048) uses none of
them.

One export runs at a time. A second request waits in the queue of `ExportRegistry`, and the
registry starts it when the exports before it end (ADR 049). An export journal gives each export
event a sequence number. A page that loaded again reads the batch with `export_queue_snapshot`,
and it restores the batch while a run of the batch has not ended (ADR 051). A cancel that
arrives during the encode kills the child at the next poll. A cancel is also tested twice where
it decides publication: once before `ffmpeg` starts, and once after the process exits and
before the rename. See ADR 016.

An application exit cancels a running export and waits a bounded time for it to end, so a quit
does not leave `ffmpeg` encoding into a temporary file that nothing will remove. See ADR 017.
Before that, the exit closes the export queue: it refuses every later export and drops the
exports that wait, so no export starts during the wait (ADR 049). On Windows, each child process is
in a job object, so the exit ends all of them (ADR 093).

The window close and the custom macOS Quit item both reach one frontend decision (ADR 027). It
checks for work of the project that a quit would lose (ADR 089), and for subtitles with changes that
no file has (ADR 095). It also checks for an active or queued export, for a speech recognition that
runs (ADR 110), and for an unsaved preset draft. When it finds one of them, it asks. Else it calls the `confirm_quit` command with no prompt. A
quit drops a pending In point and all other subtitles, and does not ask about them (ADR 089, ADR
091). An import of videos adds clips and replaces nothing, so it does not ask to save. Clear
Timeline asks when segments exist (ADR 052). Exits that cannot be prevented, such as the Dock Quit
or a logout, still cancel the export and wait.

A dismissal of the export dialog during an active run hides the dialog. It does not cancel the run
(ADR 025). Only the Stop Export button cancels, and a run of 30 seconds or more needs a second click
to confirm. While the dialog is hidden, the status bar shows the progress of the run, and then its
result until the user dismisses it. The Dock on macOS and the task bar on Windows also show the
progress. While the run prepares, these two stay indeterminate. They show a speech recognition while
they have no export to show (ADR 110). The main window sets `backgroundThrottling` to `throttle` (ADR
049). So on macOS 14 and later, the web view keeps the Dock progress running while the window is
minimized. During an encode with video, the percent and the time estimate come from the frame count
and the `fps` value of `-progress`. An encode without video shows neither of them. One presenter
computes them for every display. The dialog smooths the frame count between two `-progress` blocks,
and one clock changes its remaining time and its elapsed time together. The dialog and the status bar
draw their bars with the `ProgressBar` component in `src/components/common/`.

The read of the audio gaps can take minutes. After 1 second of these reads, the export sends
`preparationProgress` events, with 250 ms or more between two of them. Only the last event of a
preparation that succeeds can come earlier. After the first event, the dialog shows the percent of the
check until the check ends. While the dialog is hidden, the status bar normally shows it (ADR 097). The
percent is the part of the time ranges that the check passed. The loudness measurement and the
recognition send the progress of the check through their channels. A recognition normally copies the
audio before the check, and its channel also gives the progress of the copy (ADR 112).

An FLV input normally does not use `-ss` (ADR 046). It opens a `concat` of a head and a `subfile`
slice. The slice normally starts at the keyframe at or before the seek. For a seek at or before the
first keyframe, it starts at the first frame of the file. FFmpeg does not read the part of the file in
front of the slice. The head holds the last configurations of the audio and the video that the reader
knows for the first frames of the slice. So FFmpeg can decode a segment behind a change of a
configuration (ADR 098). The heads are the files `h<k>.flv` in the work directory of the export
(ADR 055). Slices of one source with the same configurations share one file.

ffprobe checks the start of each slice, except a slice that starts at the first frame of the file. When
the check refuses a slice and there is time for a second check, the reader scans the tag headers in
front of the slices. It looks for a configuration that it does not know, and this scan can read most of
the file. After a complete scan, QuipClip writes the heads again. The second check looks at the refused
slice, at the later ones, and at the earlier ones whose heads changed. When the slices do not pass in
this way, the source keeps the input seek.

The seek supplies the speed. The trim supplies the exactness. An input seek alone is not
frame-exact: on MPEG-TS a seek lands only on key frames, and it can land after the target.
A seek that lands before the target lets `trim` cut the selected frames.

Boundaries stay integer ticks. `trim` takes `start_pts` and `end_pts`, which match the
half-open interval of ADR 002 exactly. The `start` and `end` options are not used, because
FFmpeg truncates them to microseconds.

During an encode with video, the progress comes from the `frame` field of `-progress pipe:1`.
`out_time_us` is wrong when the command sets `-copyts`. The renderer compares the final frame count
against an exact expected count, and it reports a mismatch instead of writing an incorrect cut. It
compares the frames that the graph gave to the encoder, without those that FFmpeg wrote again to fill
the output. A larger count and a frame that FFmpeg dropped are a mismatch too (ADR 100).

Version 1 writes constant-frame-rate output. Output frame-rate conversion, scaling, codec
conversion, and audio resampling belong only to this render layer. They never change stored
source edit points.

The Export Frame action saves one frame of the source as a PNG file (ADR 069). Its key is
`Cmd+Shift+S` or `Ctrl+Shift+S`. The frame is the picture that a Mark In at that moment would mark,
at the display size of that picture. The action is not a run of the export queue. A command of its own
decodes the frame with one FFmpeg process, and ffprobe looks for a change of the picture size. When the
picture has another size than the start of the file, a second process writes the image. For an FLV, the
command knows the size first, so one process is enough (ADR 104). The command renames the result onto
the destination only when the result is one complete PNG picture of the planned size. An exit of the
application cancels that command and waits for it within the budget of ADR 017.

A file can hold several audio streams (ADR 070). The probe lists them. For a source with two or
more, the menu of a clip label has the submenu "Audio Track", and the choice of the user is the
effective audio stream of that source. Without a choice, it is the stream that the probe
prefers. The export, the loudness measurement, the audio envelope, the recognition of speech, the
windows of a `MediaSource` preview and the PCM cue read the effective stream. On macOS the native `<video>`
element plays the effective stream when its audio tracks match the streams of the probe
(`src/components/preview/nativeAudioTrack.ts`). The preview records for each source whether it
confirmed that stream (`src/features/media/nativeAudioTrackStore.ts`). Otherwise, and on
Windows, the element plays the stream that the web view chooses, and a note in the submenu says
so. A source with one audio stream looks and behaves as before. An FLV has no such submenu, because each reader
of an FLV reads its one audio stream.

## ffmpeg lifecycle

See ADR 005, ADR 006, ADR 012, ADR 059, and ADR 060.

Resolution order: the configured path, then `PATH`, then `<app_data>/bin`, then
`<local_data>/bin`. The last directory holds the programs that the download installs. On
macOS the two `bin` directories are one directory. Both have the origin `appData`.
`app_data_dir()` and `app_local_data_dir()` from the Tauri path API already follow the
Windows and the macOS convention, so no code builds those paths by hand.

On macOS, the `PATH` lookup appends `/opt/homebrew/bin` and `/usr/local/bin` after the
directories from the process `PATH`. This rule lets GUI applications find a standard
Homebrew installation without starting a login shell. After those two directories, it
appends `/opt/homebrew/opt/ffmpeg-full/bin` and `/usr/local/opt/ffmpeg-full/bin`, because
Homebrew does not link the keg-only `ffmpeg-full` formula (ADR 060).

The download is the fourth step of ADR 005 (ADR 059). The manifest
`src-tauri/resources/ffmpeg-manifest.json` pins one FFmpeg release for each release target.
Windows x86-64 gets the full build of Gyan. macOS arm64 gets the build of martin-riedl.de. For
each archive the manifest gives the URLs, the size, the SHA-256, and the path of each program
in the zip. The binary embeds the manifest. `pnpm ffmpeg:manifest` writes it again before a
release (`docs/releasing.md`).

Only Rust decides when the FFmpeg tab of the Settings window offers the download. It offers
the download when discovery finds no pair, or when the only pair is in `<local_data>/bin` and
fails its version check. The install never replaces a pair that works. The install takes the
one slot, and then it does these steps:

1. It downloads each archive into `<cache>/work/ffmpeg-install-<pid>-<n>/`, and compares the
   size and the SHA-256 with the manifest.
2. It extracts the two programs.
3. It runs `-version` of each program, and compares the version and the licence flags with
   the manifest.
4. It moves `ffprobe` and then `ffmpeg` into `<local_data>/bin`.

The install sends its progress and its end through a channel. A close or a reload of the
Settings window cancels it, and the exit cancels it with no wait. After the install, the
Settings window starts a forced probe, and the main window also gets its result (ADR 038).

After the programs resolve, a background job finds out which encoders work. It lists them,
then runs a fraction-of-a-second encode with each candidate, because a listed hardware
encoder fails on a machine without that hardware. The tests run one after another, because
two hardware tests that run together compete for the same encoder hardware. One lock holds
one test at a time for the whole application, so two runs never test an encoder at the same
time. The lock is not a phase lock: two runs interleave their tests, and each test still runs
alone.

The job reports through one Tauri event named `ffmpeg:capability-probe`. Each payload
carries the `runId` that the starting command returned. The backend does not cancel a
superseded run. The frontend discards each event that carries a stale `runId`.

The result caches in `<app_data>/capabilities.json`. That file holds a list of entries, and
each entry holds one cache key, one probe time, and one report. The key is the binary path,
version, size, and mtime. The list holds at most eight entries. The application removes the
oldest by probe time. Each writer merges its own entry into the current file under a lock,
then renames a temporary file into place, so a late write keeps the entries that another
run wrote.

Discovery reads the configured path from the settings file first, and then it falls back to
`PATH` and the two `bin` directories. The failure payload names each inspected `ffmpeg` and
`ffprobe` candidate with its origin class. The Settings window does not show these candidates
(ADR 006). Discovery tries one pair in each `PATH` directory, so a long `PATH` gives dozens of
them. The job runs two of the four listings. `-decoders` and `-filters` have parsers and
tests, and they gain their command when the preview proxy and the export renderer need them.

## Speech recognition

See ADR 085, ADR 091, ADR 092, ADR 094 and ADR 095. The feature is on macOS and on Windows. On another
target, the menus, the transport bar and the Settings window have no item for it, and each command
gives `unsupportedTarget`.

A recognition reads the speech of one whole video and gives subtitles. The item Recognize
Speech… of the menu of a video on the timeline opens the dialog that starts it. Two engines can
do it:

| Id            | Engine                         | Platform          | Needs                 |
| ------------- | ------------------------------ | ----------------- | --------------------- |
| `appleSpeech` | SpeechTranscriber of macOS     | macOS             | macOS 26 or later     |
| `funAsrNano`  | Fun-ASR-Nano in transcribe.cpp | macOS and Windows | the model, a download |

QuipClip uses `funAsrNano` by default. On macOS, the user can change the engine on the Speech tab
of Settings. When the chosen engine is not available and the other one is, QuipClip uses the
other one. On Windows, `appleSpeech` is never available.

Each engine runs in a worker, a child process. So a failure of Metal, of a Vulkan driver or of
the Speech framework does not stop QuipClip. The transcribe worker is the QuipClip executable
with the argument `--speech-worker`. The Apple worker is the Swift program
`quipclip-speech-apple`, from `src-tauri/speech-apple/`. `build.rs` compiles it, and the bundle
holds it beside the executable.

transcribe.cpp has a different form on each platform:

- On macOS, it runs the model with Metal. It is linked statically, so the bundle has no library
  of it.
- On Windows, it is a set of DLLs in the folder `speech` beside the executable. The executable
  imports `transcribe.dll` with a delayed load, so only the worker loads the DLLs. The worker runs
  the model on the discrete GPU with the most free memory, through Vulkan, or else on the CPU.

On Windows, the worker recognizes up to 16 segments in one batch. After an out-of-memory error
with two or more segments, it tries the same segments again in batches of half the size. After
each other failure on the GPU, it continues on the CPU.

The user downloads the model on the Speech tab. The manifest
`src-tauri/resources/speech-models.json` pins each file with its URLs, its size and its SHA-256.
The install uses `src-tauri/src/download.rs`, as the install of ffmpeg does, and puts the files
into a directory of the model in `<local_data>/models/`. A lock of the system on a file beside
that directory keeps an install and a removal apart from a recognition with `funAsrNano`, also
between two processes of QuipClip.

A recognition takes the request of the loudness measurement (ADR 061), with one source and one
piece from the start to the end of the video. The preset is a fixed one in the code, so the
export presets and the segments do not change a recognition:

1. The preparation copies the audio stream of the video into the work directory, without a decode
   (`src-tauri/src/ffmpeg/audio_copy.rs`, ADR 112). So it reads the source once, and the later steps
   read the copy. The copy goes with the work directory. When QuipClip cannot make a copy with surely
   the same audio, and for an audio file, the later steps read the source.
2. FFmpeg writes the audio of the piece at 16000 Hz. The job mixes the channels to mono and
   writes the samples to the worker.
3. The worker writes one JSON object on each line. A line is a segment of text with its times, a
   report of the progress, or the end.
4. The job makes the cues from the segments. The time of a cue counts from the start PTS of the
   video.

While the worker runs, the job makes the audio envelope of ADR 056 from the copy, and writes it into
the cache of the envelopes (`speech_recognition/envelopes.rs`). A failure of the envelope does not
change the recognition.

A close of the Recognize Speech dialog hides it, and the recognition continues (ADR 110). The
status bar then shows its progress and its outcome, next to those of an export. One recognition runs
at a time, and there is no queue. The store of the dialog holds the open state and the phase of the
recognition apart. While a recognition runs, the main window refuses an import and an edit of the
subtitles of the same audio. The page cancels the recognition when an event removes all results, and
when Undo or Redo brings changes back that the dialog did not name.

The main window keeps one result for each recognized audio, for the session. An import of a
subtitle file also gives such a result (ADR 094). The key of a result is the file with its revision,
and the effective audio stream. So an edit of the segments needs no new recognition, and a change of
the audio track gives the result of the new track, or none. The open of a project, the restore of an
autosave and Clear Timeline remove all results. Undo of Clear Timeline restores them, but a newer
result of the same audio stays (ADR 095). A project file and an autosave do not hold them.

The results have three uses:

- **The subtitle on the preview.** The preview takes the result of the source of the frame on
  screen, and shows the cue at the time of that frame.
- **Save Subtitles.** The dialog of Save Subtitles… offers two forms. Edited version has the cues
  inside the segments, with the times of the export. The command `export_piece_starts` gives the
  start of each piece in that export, and the page moves the cues (`editedVideo/`). Original
  file has all cues of one source file, with the times of that file. The command `save_subtitles`
  then opens the save dialog from Rust and writes one SubRip file.
- **The subtitle window.** The Subtitles button of the transport bar opens a native window that
  lists the subtitles of the timeline. A row goes to its time in the preview. The list marks the
  subtitle at the playhead and follows it. The user can change the text of a subtitle there, and delete
  a subtitle. The window also imports a subtitle file for a video, and exports the two forms of Save
  Subtitles. It can export Original file as JSON. It can also open the Recognize Speech dialog of the
  main window. While the timeline has a clip and no subtitle, it shows the recognition that runs (ADR 111).

The subtitle window follows the rules of the Settings window (ADR 038), and ADR 091 lists the
differences. It stays above the main window. On macOS, Rust sets its level from the focus. On
Windows, the main window owns it, and Windows keeps it there (ADR 092).

Only the main window holds the results. It sends the complete list with a revision, and sends a
new list after a change. Rust keeps the newest list, and the page of the subtitle window reads it.
The main window also decides which row is current, and sends its number with the revision of the
list. Rust keeps that beside the list. The same message has the recognition that runs, with its step
and its percent (ADR 111). A timer sends a message again after its failure, and the page also looks for
a new value every 5 seconds.

A jump sends the revision and the number of a row back, and the main window accepts it only for its
last list. The page of the subtitle window takes the keys of the list itself, and a button takes
Enter and Space while it has the focus. A text field takes each key press while the user types in it
(ADR 095). The page matches each other key press against the key table, and sends the actions that ADR
091 names to the main window.

An import and an export need an answer from the main window (ADR 094). The page asks with the command
`ask_main_window`, and Rust sends the number of the request to the main window. The main window takes
the request, does the work and answers it. Rust then returns the answer to the page. The page itself
calls the two commands that read and write the files:

- For an import, `open_subtitle_file` opens the open dialog and reads the file. The main window then
  stores the cues, answers that the video has subtitles, or refuses the import with a reason.
- For an export, the main window makes the cues. `save_subtitles` then opens the save dialog on the
  subtitle window and writes the file. The page then reports the file to the main window.

The edit and the deletion of a subtitle are requests too (ADR 095). The main window stores a new
result in the place of the old one, as one step of the undo history of the timeline. So Undo and Redo
go through the edits of the segments and of the subtitles in their order. While an edit runs, each
later request of the page waits for its answer.

The open of the Recognize Speech dialog is a request too (ADR 111). The main window opens the dialog and
comes forward, or it refuses the request with a reason, for example while another dialog is open.

The main window also keeps the state of each subtitle that an export covered: its text, or that the
user deleted it. It compares a result with these states, and with the texts that the recognition or
the import gave. So it knows the changes that no file has. It names them before a quit, the open of a
project, the restore of an autosave, a new recognition or an import drops them.

The Rust code is in `src-tauri/src/speech/`: `apple/` holds the probe of the Apple worker,
`model/` the model, `worker/` the transcribe worker, `recognition/` the job and the cues,
`subtitle_file/` the two formats of a subtitle file, and `status.rs` the state of the engines. The
commands are `src-tauri/src/commands/speech_model.rs`, `speech_status.rs`, `speech_recognition.rs`,
`export_piece_starts.rs`, `subtitles.rs` and `subtitles_window.rs`. `subtitles/open.rs` holds the
open of a subtitle file, and `subtitles_window/requests.rs` the requests to the main window.
`page_window.rs` holds the code that the subtitle window and the Settings window share.

The page code is in `src/features/speech/`. The folder itself holds the state and the choice of
the engines, and the names of the videos. Its folders are:

- `model/`: the download of the model.
- `recognition/`: the request and the client of a recognition.
- `result/`: the results, the edit of a subtitle, and the changes that no file has.
- `pieceStarts/`: the client of `export_piece_starts`.
- `editedVideo/`: the cues with the times of the export.
- `subtitles/`: the rule for the text of a subtitle, and the clients of the open and the save of a
  subtitle file.
- `subtitlesWindow/`: the clients, the messages and the requests of the subtitle window.

The dialogs Recognize Speech and Save Subtitles are in `src/components/speech/`. That folder also
holds the side of the main window of the subtitle window: the list, the messages, the jump and the
answers to the requests (`subtitlesWindowRequests.ts`). The page of the subtitle window is in
`src/components/subtitles/`. There, `subtitleFollow.ts` decides when the list scrolls to the current
subtitle, and `subtitleFilesController.ts` has the steps of an import and of an export.
`subtitlesContentModel.ts` decides what the window shows in the place of an empty list, and
`SubtitlesGuide.tsx` draws it.
`subtitleRequestOrder.ts` keeps the order of the requests, and `SubtitleTextField.tsx` is the field
for the text of a subtitle.

The Speech tab is `src/components/settings/SpeechSection.tsx`. The subtitle on the preview is
`src/components/preview/SubtitleOverlay.tsx`. `subtitleTextStore.ts` beside it gives its text and
the current cue, with the rules in `subtitleTextStep.ts` and `subtitleCueModel.ts`.
`subtitlePlate.ts` measures the text for the width of the plate behind it.

## Settings

See ADR 013.

`<app_data>/settings.json` holds the configured ffmpeg path, the export preset library, and
the identifier of the active preset. Rust owns the file, because Rust reads the path during
discovery and ADR 001 gives Rust the file system.

A preset names a container, a video encoder, an audio encoder, one quality control, and an
output resolution and frame rate. Each output setting is the word `source` or an explicit
value. The container set is closed. The encoder names are free text, because the capability
probe discovers what the installed build offers, but each name must read as a name and not
as an ffmpeg flag.

ADR 023 adds three audio settings to a preset: a bitrate in kilobits per second, a sample
rate, and a channel setting. The bitrate is optional, and without it the encoder uses its own
default. The sample rate is `source` or a value in hertz. The channel setting is `source`,
`stereo`, or `mono`. A file from before ADR 023 reads as 48000 Hz stereo with no bitrate,
which is the output that export wrote before. The editor disables the bitrate for the
lossless encoders `flac` and `alac`. It refuses a preset that pairs `mov` with `flac` or
`libopus`, because the `mov` muxer refuses both.

ADR 040 adds three fields at schema version 2: ordered encoder options for the video and the
audio, rendered as `-name:v value` and `-name:a value` after the managed flags and checked
against a list of names that would break the export; the quality kind `cq`, rendered as
`-cq N -b:v 0`; and the pixel format of the output video, which the first chain of the graph
uses. A version 1 file loads with the defaults.

ADR 054 adds an audio gain at schema version 3: a whole number of tenths of a decibel, from -200
to 200, where 0 means no change. The editor shows it in decibels. A version 1 or version 2 file
loads with the gain 0.

ADR 080 adds, at schema version 4, a flag that turns on the Adjust switch of the export setup
step for the preset. No command reads it. A version 1, version 2 or version 3 file loads with the
flag off. The seed `default-h264-flac-mkv` has the flag on.

ADR 087 adds, at schema version 5, the default streams of the preset: `videoAndAudio`,
`videoOnly` or `audioOnly`. No command reads it. A file of version 1 to 4 loads with
`videoAndAudio`, and each seed has that value.

A missing file seeds presets in memory and writes them on the first save. The seeded
identifiers are constants. The restore action replaces a seeded preset by identifier and
keeps everything else, including the ffmpeg path.

The settings are edited in their own window, labelled `settings`, with the title bar of the
system (ADR 038). Each window loads the one chunk and renders a root of its own. Each write of the
file sends `settings:changed`, and a window takes only a newer revision, so the main window and
the Settings window never overwrite each other. Tauri checks each command against the
capability of the window that calls it. The Settings window may call the commands that its tabs
need. Examples are the settings commands, the probe, and the build info of the About tab (ADR
047). It may also start the installs of ffmpeg and of the speech model.

Two copies of QuipClip can edit the same preset. A save that is built on an older revision gets
`settingsConflict`, and the store reads the file again (ADR 013). The preset editor then merges
its unsaved draft onto the preset from the disk (ADR 088). A field that the user changed keeps
the value of the user, and every other field takes the value from the disk. The audio encoder
and the audio bitrate count as one field. The draft stays unsaved, so the user checks the result
and saves again. When the merged draft is equal to the preset on the disk and the extra
parameters field holds no text that is not applied, no unsaved change remains.

When a Restore or a Reset of a window succeeds, a save of that window that waits behind it in the
queue and was built on the document from before it goes out with its old revision, and Rust
refuses it (ADR 090). Save stays off for a draft whose preset is no longer in a full library,
because the save must add the preset again. Each stored test result carries the
preset that Rust read for it, and it shows only for a preset with the same tested fields.

A damaged file fails the read, and a save refuses to write over a file it could not read.
Losing a preset library is not the same as losing a cache entry. A separate permissive
reader takes only the ffmpeg path, so one damaged preset never makes the application report
a missing ffmpeg.

The language preference stays in the web view store that ADR 011 defines. It is interface
state, and Rust never reads it.

## Edit model

See ADR 007.

The types below show the runtime source and the persisted project document. ADR 010 omits
the proxy state from the persisted source. A proxy is a machine-specific cache.

```ts
type Rational = { n: number; d: number };
type Pts = string & { readonly __brand: "Pts" };
type TickCount = string & { readonly __brand: "TickCount" };
type FrameCount = string & { readonly __brand: "FrameCount" };

type PersistedSource = {
  id: string;
  path: string;
  relPath: string;
  size: number;
  mtime: number;
  videoStreamIndex: number;
  videoTimeBase: Rational;
  videoStartPts: Pts | null;
  videoEndPts: Pts | null; // the PTS after the last presented frame
  videoDurationTicks: TickCount | null;
  approximateDurationSeconds: number | null;
  avgFrameRate: Rational | null;
  rFrameRate: Rational | null;
  reportedFrameCount: FrameCount | null;
  proxy?: never;
};

type Source = Omit<PersistedSource, "proxy"> & {
  proxy?: { path: string; state: "none" | "building" | "ready" | "failed" };
};

type Clip = {
  id: string;
  sourceId: string;
};

type SequenceSegment = {
  id: string;
  inClipId: string;
  inPts: Pts; // inclusive, in the video time base of the source of inClipId
  outClipId: string;
  outPts: Pts; // exclusive, in the video time base of the source of outClipId
  name?: string; // one line of 1 to 80 characters (ADR 065)
};

type Project = {
  schemaVersion: 1;
  renderSettings: {
    frameRate: Rational;
    resolution: { w: number; h: number };
  };
  sources: PersistedSource[];
  clips: Clip[]; // sequence order is array order
  segments: SequenceSegment[]; // export order is array order
};
```

The timeline shows one sequence (ADR 052). A clip places one source on the sequence, and
the clips play in array order. Two imports of one unchanged file give one source and two
clips. A segment names a clip and a source PTS for its In and for its Out, so it can cross
from one clip into the next.

Only `clipRange` reads the range of a clip, and only `layoutSequence` computes where a clip
starts on the sequence. The project stores no sequence time. An operation on clips never
changes the frames of a segment, except the removal of a clip. The segment array is the
export order, and the export request carries each segment as one or more pieces. A piece is
an interval of one source.

On a sequence of several clips, the ruler spans the sum of the clip extents. The extent of a
clip is its range, from `videoStartPts` to `videoEndPts`, when both exist. Otherwise the
extent comes from `videoDurationTicks`, then from a valid approximate probe duration, then
from a finite browser duration. An extent from one of these fallbacks is approximate. Each
later clip then has an approximate start. A source with no extent cannot share the sequence
with another clip.

A sequence of one clip keeps the ruler of ADR 007. The ruler uses `videoDurationTicks`
first. It then uses a valid approximate probe duration, then a finite browser duration. If
none exists, the ruler is indeterminate and disables absolute click seeking. Approximate
seeking never creates project state.

Mark In stores the clip and the inferred PTS of the displayed frame. Mark Out stores the
clip and the current PTS as the first excluded frame. Split creates adjacent half-open
segments.

A segment can have a name of one line (ADR 065). Rename Segment (`F2`, or "Rename…" in the
context menu of the segment) opens a dialog for it. The confirm adds one edit when the name
changes. A split gives the name to its two halves. The tooltip and the accessible name of the
segment show the name after the number, and the bar shows it when it has room.

The user changes the export order in the Export Order dialog (ADR 066). It opens from the
segment summary in the gutter of the track row, and from `Cmd+Shift+E` or `Ctrl+Shift+E`. The
dialog lists the segments of the export: the segments that a request for an export would take
at that moment, from one function that the request, the dialog, the summary and the numbers of
the bars all use. The user drags a row, moves it with `Alt` and an arrow key, or sorts the rows
by their place on the timeline. The confirm writes the new order into the segment array as one
edit.

An export has a scope: the whole export, or a list of segments (ADR 067). The context menu of
a segment has an item that opens the export dialog for the segment, or for the selection of
several segments that the segment is part of. The export flow and the setup step read the
segments of the scope from one function. The request is an ordinary request, so the backend
and the queue do not change. Each part outside the dialog reads the segments of the export.

On the first frame of a clip, Mark Out stores the end of the clip before it, so each
boundary has one form. When that clip has no `videoEndPts`, or when no clip comes before,
Mark Out and Finish Segment with a pending In are disabled there. So a segment can include
the last frame of a clip only when that clip has a `videoEndPts`. An edit action writes such
an Out only when another clip follows that clip. A Remove or a Move can leave an Out at the
end of the clip that becomes the last clip, and that Out is valid.

One segment is current, and every edit action names it rather than inferring a target from the
playhead. Segments may therefore overlap without ambiguity. Mark In and Mark Out adjust its
boundaries. Finish Segment ends it, so the next Mark In starts a fresh one. Mark In at or after
its Out finishes it and marks the next In in one step. Mark Out on its Out finishes it too.
Clicking a segment makes it current. While a current segment resolves, there is no pending In
mark. Finish Segment with a pending In makes a segment that ends at the frame on screen, when
that frame is after the In. See ADR 007.

A click with `Cmd` on macOS or `Ctrl` on Windows adds a segment to the selection, and the same
key with `A` selects every segment. A selection of one segment makes it current. A selection of several leaves nothing
current. Delete Segment removes every selected segment as one edit, and leaves nothing selected.
See ADR 045.

`Source.id` is stable project identity. A separate revision key of path, size, and
modification time drives runtime invalidation and the replacement warning. The generated
source id is keyed by that revision key, so a file changed in place becomes a new source. A
source or revision change does not erase segments. The import of a changed file adds a new
source and a new clip. The segments marked on the clip of the old source stay on that clip.

Before an export, the frontend re-reads the file's size and modification time through a
stat-only command that runs no `ffprobe`, and compares them against the revision the segments
were marked against. A mismatch raises a confirmation the user can override, because a change
that altered no frame timing is possible and only the user knows. A read that fails is not a
mismatch: a deleted file, a path that is no longer a regular file, and a share that stopped
answering are each already reported by the export preflight with their own codes.

The export request also carries that revision. Preparation compares it with the file once
more, just before the re-probe, and refuses a file whose size or whole-second modification
time differs with `sourceRevisionMismatch`. This catches a file that was replaced while the
export waited in a queue. It does not catch a replacement of the same size inside the same
second, a copy that keeps the modification time, or a change after that read. After "Export
Anyway", the request carries no revision, and the backend checks nothing (ADR 024).

An FLV that a recorder still writes holds the revision of its import while its first `size`
bytes do not change (ADR 058). The import keeps a fingerprint of the last bytes in front of that
size. Each reader of an FLV source stops at that size, so the preview, the envelope and the export
read the file as the import read it. Step 1 accepts an FLV that is not smaller and not older.
Preparation and the preview compare the fingerprint.

The frontend explicitly projects each runtime `Source` into `PersistedSource`. The
projection lists each persisted field. It does not use object spread as a serialization
filter.

The project file is `.qcproj`, which is versioned JSON. See ADR 010. The document stores
absolute and relative source paths, and it stores the clips of the sequence. Runtime proxy
and browser state do not enter the file.

A save is an action of the user (ADR 072). Save is on `Cmd+S` or `Ctrl+S`. Save As… has no
key. The export presets are in the settings file, and not in the project. One Open action takes
videos, audio files and project files. The open of a project checks each source that a clip names. It
compares each candidate file with the revision that the project saved, and it then imports the
file again. An FLV that grew passes when its saved part did not change (ADR 058), and it opens
as that part. For each other file that changed, or that QuipClip does not find, the user
locates the file, or the open stops. A project has a file only while the sequence has a clip.
Clear Timeline asks before it drops the changes to save that ADR 072 defines. Before a quit
or an open of a project, QuipClip tests for work to lose (ADR 089). It asks to save a project
file that is modified. For a project with no file, it asks when the timeline has segments and
the autosave test fails. A quit also asks when a released trim gets no result within 2
seconds. Both also ask when subtitles have changes that no file has (ADR 095). A save of the
project does not keep those changes. An exit that cannot ask (ADR 027) keeps only what the
autosave wrote.

The page parts of the project are in `src/features/project/`: the document builder and the
content value (`document.ts`), the project of the session (`store.ts`), the save step
(`saveStep.ts`) and the open step (`openStep.ts`). The quit guard
(`src/components/layout/quitGuardController.ts`) runs the save prompt for a quit, for Clear
Timeline and for an open. It also owns the open step of the page and the restore of an
autosave.

ADR 073 adds the recovery, and ADR 089 makes it a set of autosaves. The page keeps the latest
work of each project as an entry in the recovery directory of the application data directory.
While the project has work to keep, the page usually writes the entry 1 second after a
change. The autosave test and the end of an open or a restore do not wait. One process
owns the recovery directory, so a second process of QuipClip that runs at the same time has no
autosave until the owner ends.

A quit that the user confirmed keeps the entries, except the entries to remove. It also
removes the entry of the project when that entry is stale, or when the user chose not to save
the project. The backend has 1 second for these removals.

There is no prompt at the start. After an import into an empty timeline, the match prompt
offers the entries that have segments and at least one source that matches an imported file. The open of a project file
offers the newest entry with changes to that version of the file that are not saved. The File
menu item Autosaves… lists the entries, with Restore and Delete. Each of these excludes the
entry of the project and the discarded entries.

A restore is an open that reads its document from the entry, and it leaves the project with no
file. The General tab of Settings sets the number of entries to keep.

The backend of the autosave is in `src-tauri/src/recovery/`. It holds the owner lock, the
token of the page and the migration of the files of ADR 073. Its folder `autosave/` holds the
entries. The page parts are in `src/features/recovery/`, with the clients of the commands. The
controller (`autosaveController.ts`) writes the entry of the project from the state of the
session when its sync runs. The functions of `autosaveDecisions.ts` choose the entries of an
open and of a match. The match prompt is
`src/components/layout/MatchPromptDialog.tsx`, and the Autosaves dialog is
`src/components/layout/AutosavesDialog.tsx`, each with its controller. The quit guard passes
the token of the page and the entries to remove to `confirm_quit`.

The unreleased schema remains version 1 after this direct replacement. Old frame-grid
version 1 files fail normal structural validation. QuipClip has no migration or legacy
shape detector for them.

## Repository layout

```
AGENTS.md              rules an agent follows here
docs/architecture.md   this file
docs/releasing.md      the steps of a release
.agents/decisions/     one record per decision
.agents/skills/        dev-workflow, architecture-decisions and two language submodules
.claude/skills/        symlinks into .agents/skills, so Claude Code finds them
scripts/               the version, the release assets, the FFmpeg manifest, the Vulkan SDK
.cargo/                config.toml, which gives CMake the toolchain file (Windows)
src/                   React frontend
src-tauri/             Rust backend
```

Assets live in fixed places. The icon master is `src/assets/brand/app-icon.svg`. The
`pnpm icons` command regenerates the desktop icon files in `src-tauri/icons/` from that
SVG. The palette is `src/styles/globals.css`.

The theme preference (System Default, Light, Dark) lives in the web view store beside the
language. `public/theme-init.js` is a plain script in the `<head>` that applies it before the
first paint, so a dark theme never flashes light. It must stay a same-origin file loaded
before the stylesheet: the CSP allows no inline script. It repeats the resolve rule of
`src/lib/theme.ts`, and a test runs both and compares them.

The shadcn output in `src/components/ui/` is generated code, but some of its files carry
hand edits. Each edit has a `QuipClip: hand-edited` comment that gives the reason. A
regeneration overwrites these edits, so merge them back by hand after one. The shadcn
registry now emits an import of an extra npm package, so a new primitive is built on the
`radix-ui` package in `src/components/common/` and is not generated.

## Build and check

```bash
pnpm install
pnpm tauri dev
```

The [verification reference](../.agents/skills/dev-workflow/references/verification.md)
in `dev-workflow` defines the local checks for each change (ADR 113).
CI runs the full checks on `windows-latest` and `macos-latest` for pushes to `main`,
pull requests and manual runs. The release workflow runs the same checks on each
release tag.

All windows load one JavaScript entry chunk (ADR 032). Vite warns if a minified
chunk exceeds 4096 kB before gzip compression (ADR 114).

TypeScript is held at 6.0, because `typescript-eslint` caps its peer range below 6.1.

A build also needs CMake, because the first build compiles transcribe.cpp and ggml. This takes
some minutes. The other tools are different for each platform:

- **macOS** (ADR 085) needs CMake 3.16 or later, and Xcode or the Command Line Tools with the SDK
  of macOS 26 or later. `build.rs` compiles the Apple worker, and it fails with a message when
  the SDK is older.
- **Windows** (ADR 092) needs CMake 3.19 or later, and the Vulkan SDK in the folder that the
  variable `VULKAN_SDK` names. The workflows install the SDK with `scripts/install-vulkan-sdk.ps1`,
  which pins its version. `.cargo/config.toml` gives CMake the toolchain file
  `src-tauri/cmake/windows-msvc.cmake`.

cargo does not build transcribe.cpp again after a change of the Vulkan SDK or of the toolchain
file. After such a change, run `cargo clean -p transcribe-cpp-sys` in `src-tauri/`, and again with
`--release` for a release build.

## Version and release

See ADR 034, ADR 042, ADR 047, and ADR 071.

`src-tauri/Cargo.toml` holds the only copy of the application version. `tauri.conf.json`
and `package.json` have no `version` field, so Tauri reads the version from `Cargo.toml`.
`scripts/version.mjs` shows, checks, and bumps the version, and a Vitest test runs its check
on the repository. The release tag is `v` and the version.

Each build also records its source: the abbreviated commit hash, the branch when it is not
`main`, and a modified flag. `build.rs` reads them from git at compile time. The macOS
About panel and the About tab of Settings show them after the version, for example
`0.1.1 (feature/trim a1b2c3d, modified)`. The version itself does not change.

The push of a release tag starts `.github/workflows/release.yml`. It checks the tag, runs
`ci.yml` on the tagged commit, and builds the macOS and Windows bundles with a token that
can only read. The Windows build makes only the NSIS installer, and no MSI package
(ADR 071). A second job attaches the bundles to a draft release. It checks the asset
names and their SHA-256 digests against `scripts/release-assets.mjs`. The last job runs
in the `release` environment. It checks the draft and the tag again, and publishes the
draft as an immutable release. `tauri.macos.conf.json` gives the macOS bundle an ad-hoc
signature. `docs/releasing.md` gives the setup, the steps of a release, and what to do
when a job fails. After the publish, the maintainer can mark a release with the GitHub
pre-release flag. Its version does not change (ADR 042).
