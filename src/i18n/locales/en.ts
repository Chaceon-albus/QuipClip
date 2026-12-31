/**
 * Source English message catalog for QuipClip.
 *
 * See ADR 011 (Localized interface with i18next).
 */

export const en = {
  app: {
    name: "QuipClip",
  },
  window: {
    minimize: "Minimize",
    maximize: "Maximize",
    restore: "Restore Down",
    close: "Close",
  },
  titleBar: {
    menu: {
      file: "File",
      // The Open action takes videos, audio files and project files (ADR 072, ADR 109). A video
      // or an audio file joins the timeline, and a project replaces it.
      openMedia: "Open…",
      // Save and Save As save the project (ADR 072). Save As has the ellipsis, because it always
      // opens the save dialog.
      save: "Save",
      saveAs: "Save As…",
      // The item after Save As that opens the Autosaves dialog (ADR 089), the list of the
      // autosaves of QuipClip. It has the ellipsis, because it always opens a dialog.
      autosaves: "Autosaves…",
      export: "Export…",
      // The item after Export that opens the Save Subtitles dialog (ADR 091). macOS and Windows
      // only. It has the ellipsis, because it always opens a dialog.
      saveSubtitles: "Save Subtitles…",
    },
    action: {
      export: "Export",
    },
    // The name of the project file in the centre of the title bar (ADR 072). A modified project
    // shows a dot in front of the name, which assistive technology does not read. This message
    // is the text that it reads in place of the name and the dot. {{name}} is the name of the
    // project file, such as "interview.qcproj".
    project: {
      modified: "{{name}}, with changes that are not saved",
    },
    // The tooltip of the Export button. openVideoFirst and markSegmentFirst are a second,
    // muted line under "Export". {{duration}} is the total duration of the segments, as a
    // timecode such as "00:01:23:04" or "00:01:23.160".
    exportTooltip: {
      openVideoFirst: "Open a file first",
      markSegmentFirst: "Mark at least one segment first",
      exportSegments_one: "Export {{count}} segment ({{duration}})",
      exportSegments_other: "Export {{count}} segments ({{duration}})",
    },
    source: {
      segmentCount_one: "{{count}} segment",
      segmentCount_other: "{{count}} segments",
    },
  },
  dialog: {
    // The file filter of the save dialog for an export with video.
    videoFilter: "Video Files",
    // The file filter of the save dialog for an export of the audio only.
    audioFilter: "Audio Files",
    // The file filter of the save dialog of Export Frame, which saves one frame as a PNG image
    // (ADR 069).
    pngFilter: "PNG Images",
    // The file filter of the save dialog of a project file (ADR 072).
    projectFilter: "QuipClip Projects",
    // The one file filter of the dialog of the Open action, which lists the video files, the audio
    // files and the project files (ADR 072, ADR 109).
    openFilter: "Videos, Audio Files, and QuipClip Projects",
    // The file filter of the two open dialogs that take no project file: Locate in the project
    // dialog, and Re-import in the export dialog.
    mediaFilter: "Video and Audio Files",
  },
  preview: {
    empty: {
      title: "Open a file to start marking segments",
      // The Open action takes videos, audio files and project files (ADR 072, ADR 109).
      openVideo: "Open…",
      // The two lines under this one list the types of the video files and of the audio files.
      dropHint: "or drop a video, audio, or project file here",
    },
    loading: "Loading media…",
    // Screen reader text only. A polite live region says it once when the buffering spinner
    // shows: during playback, the video waited for data for more than a short time.
    buffering: "Buffering",
    videoPlayerLabel: "Video preview for {{fileName}}",
    // The label of the sign that the preview shows for an audio file, which has no picture.
    audioLabel: "Audio preview for {{fileName}}",
    // The current time under the video is a button. It becomes a text field where the user
    // types a time to go to (ADR 028). `currentTime` is screen reader text before the value on
    // the button, and `openHint` describes the button. `fieldLabel` names the field, and
    // `fieldHint` describes it in the timecode format of the video. An `error` message shows
    // above the field when the typed text is not a time that QuipClip can go to. `+` and `-`
    // are the characters that the user types. After `+` or `-` the user types a time in the
    // same format: in the frame format `+10` is 10 frames, and in the millisecond format `+1.5`
    // is 1.5 seconds.
    timecodeEntry: {
      currentTime: "Current time",
      openHint: "Press Enter to type a time to go to.",
      fieldLabel: "Go to time",
      fieldHint: {
        frames:
          "Type a time as HH:MM:SS:FF. To go forward or back, type + or - and a time, for example +10 for 10 frames. Press Enter to go to the time. Press Escape to cancel.",
        milliseconds:
          "Type a time as HH:MM:SS.mmm. To go forward or back, type + or - and a time, for example +1.5 for 1.5 seconds. Press Enter to go to the time. Press Escape to cancel.",
      },
      error: {
        invalid: {
          frames:
            "This is not a time. Type a time as HH:MM:SS:FF, for example 00:01:05:12, or type + or - and a time, for example +10 for 10 frames.",
          milliseconds:
            "This is not a time. Type a time as HH:MM:SS.mmm, for example 00:01:05.500, or type + or - and a time, for example +1.5 for 1.5 seconds.",
        },
        tooManyDecimals: "Type a maximum of three digits after the decimal point.",
        tooLarge: "This time is too large.",
      },
    },
    // The badges in the corner of the picture while the frame on screen is a segment
    // boundary. `in` and `out` are the badge text, which shows in capital letters. Each other
    // message is one line of the tooltip of a badge, and a polite live region reads the lines
    // once when the badge shows. {{index}} is the segment number, as in `timeline.segment`. The
    // Out point is the first frame after the segment, so that frame is not in the segment. `audio`
    // has the messages for an audio file, which has no frames (ADR 109).
    boundaryBadge: {
      in: "In",
      out: "Out",
      inOfSegment:
        "This frame is the In point of segment {{index}}. It is the first frame of the segment.",
      inPending:
        "This frame is the pending In point. Mark an Out point to make a segment.",
      outOfSegment:
        "This frame is the Out point of segment {{index}}. It is the first frame after the segment. It is not in the segment.",
      audio: {
        inOfSegment:
          "The playhead is at the In point of segment {{index}}. The segment starts here.",
        inPending:
          "The playhead is at the pending In point. Mark an Out point to make a segment.",
        outOfSegment:
          "The playhead is at the Out point of segment {{index}}. This point is not in the segment.",
      },
    },
    // The accessible name of the preview area. The focus returns to it when a notice that
    // held the focus leaves.
    regionLabel: "Preview",
    // The panel that replaces the picture when the web view cannot play the source. The
    // `<mono>` tags wrap the technical values, which the panel shows in a monospace font.
    // {{codec}} is a codec display name such as "HEVC" or "H.264". {{profile}} is the codec
    // profile as ffprobe reports it, such as "Main 10". {{pixelFormat}} is the ffprobe pixel
    // format, such as "yuv420p10le". {{container}} is a container name such as "AVI" or
    // "MKV". The noProfile, noPixelFormat, and codecOnly variants omit a value that ffprobe
    // did not state.
    decodeFailure: {
      title: "QuipClip cannot preview this file",
      // The element plays no picture: the system player does not decode the video stream.
      unsupportedCodec: {
        full: "The system player does not support <mono>{{codec}} {{profile}}</mono> (<mono>{{pixelFormat}}</mono>).",
        noProfile:
          "The system player does not support <mono>{{codec}}</mono> (<mono>{{pixelFormat}}</mono>).",
        noPixelFormat:
          "The system player does not support <mono>{{codec}} {{profile}}</mono>.",
        codecOnly: "The system player does not support <mono>{{codec}}</mono>.",
      },
      // The element reported an error whose cause QuipClip cannot name.
      cannotPlay: {
        full: "QuipClip cannot play this file (video: <mono>{{codec}} {{profile}}</mono>, <mono>{{pixelFormat}}</mono>).",
        noProfile:
          "QuipClip cannot play this file (video: <mono>{{codec}}</mono>, <mono>{{pixelFormat}}</mono>).",
        noPixelFormat:
          "QuipClip cannot play this file (video: <mono>{{codec}} {{profile}}</mono>).",
        codecOnly: "QuipClip cannot play this file (video: <mono>{{codec}}</mono>).",
      },
      unsupportedContainer:
        "The system player cannot open <mono>{{container}}</mono> files.",
      readFailed: "QuipClip could not read the file.",
      // An audio file (ADR 109) and a video that the system player cannot open (ADR 046) play through
      // FFmpeg, which QuipClip could not find. `hint.installFfmpeg` names the Settings window and its FFmpeg
      // tab (`settings.title`, `settings.tab.ffmpeg`) and the `openAnother` button, without its
      // ellipsis. `details.show` and `details.hide` label the disclosure of the diagnostic text
      // of a failure, which is never translated. They match `importError.details`.
      ffmpegMissing:
        "QuipClip could not find FFmpeg, which the preview of this file needs.",
      hint: {
        installHevc:
          "Install the HEVC Video Extensions from the Microsoft Store, then restart QuipClip and open the file again.",
        convertH264: "Convert the video to H.264 (8-bit, 4:2:0) MP4 to preview it.",
        convertMp4: "Convert the video to MP4 to preview it.",
        installFfmpeg:
          "Install FFmpeg, or set its location in Settings > FFmpeg. Then open the file again with Open Another File.",
      },
      details: {
        show: "Show Details",
        hide: "Hide Details",
      },
      openAnother: "Open Another File…",
    },
    // The notice over the video when the web view stops in the middle of a file that it played
    // until then, because it cannot decode the next part. Play and the frame steps stay disabled
    // until the next seek, which loads the video again and removes the notice. The notice does
    // not leave by itself. {{time}} is the approximate position of the stop in the timecode
    // format of the playhead, such as "00:00:10:00" or "00:00:10.000".
    decodeStall: {
      message:
        "Preview stopped at about {{time}}. The preview cannot decode this part of the file (the picture size or the codec may change here). Move the playhead to another part to continue.",
      // A video that plays through FFmpeg (ADR 046): the preview could not read the file at
      // that position, as when a network share stops answering. A move of the playhead reads
      // it again.
      readFailed:
        "Preview stopped at about {{time}}. The preview could not read this part of the file. Move the playhead to try again.",
    },
    // The notices over an open video. An import error stays until the user dismisses it or
    // opens another file. A playback error leaves by itself after a few seconds. `dismiss`
    // is the accessible name of the close button of a notice.
    notice: {
      dismiss: "Dismiss",
    },
    // The notice of Export Frame when the image is saved (ADR 069). {{name}} is the file name of
    // the image. A failure shows its message from `frameExportError` in the same place.
    frameExport: {
      saved: "Saved the frame as “{{name}}”.",
    },
    // The notices over a video that plays through FFmpeg (ADR 046). Each stays until the user
    // dismisses it or opens another video. `timestampsDecrease`: the timestamps of the file go
    // back, as after a reconnect of a live recording, so the preview cannot name the exact
    // frame. The wording of "precise marking" matches `timeline.disabledReason`. `noSound`: the
    // preview cannot convert the audio of the file for the system player.
    mediaSource: {
      timestampsDecrease:
        "The timestamps of this video go back. The preview plays it, but precise marking is unavailable.",
      noSound:
        "The preview cannot convert the audio of this video, so it plays without sound.",
    },
    // The notices of the audio envelope of a source (ADR 056). `reading` shows while a job reads
    // the whole file, which competes with the reads of the preview, and `progress` is the
    // accessible name of its progress bar. {{name}} is the file name. `error.*` show when a job
    // fails: `busy` when another envelope job runs, `other` for every other reason. The menu
    // calls the envelope a waveform.
    waveform: {
      reading:
        "Reading “{{name}}” for its waveform. The preview can stutter until this ends.",
      progress: "Waveform of “{{name}}”",
      error: {
        ffmpegNotFound: "The waveform of “{{name}}” needs FFmpeg, which was not found.",
        sourceChanged:
          "“{{name}}” changed while its waveform was computed. Show the waveform again.",
        readFailed:
          "The waveform of “{{name}}” stopped, because the file could not be read.",
        decodeFailed: "FFmpeg could not compute the waveform of “{{name}}”.",
        busy: "Another waveform is being computed. Try again when it ends.",
        other: "The waveform of “{{name}}” could not be computed.",
      },
    },
    // An import that failed. With no file open, the error takes the place of the empty
    // state: `title`, then the `mediaError` message, then `ffmpegHint` for an error that the
    // FFmpeg settings can correct, then the actions. `ffmpegHint` names the Settings window
    // and its FFmpeg tab (`settings.title`, `settings.tab.ffmpeg`), and the button
    // `chooseAnother` with its label. Running text names a label without its ellipsis.
    // `details.show` and `details.hide` label the disclosure of the diagnostic text from the
    // operating system or ffprobe, which is never translated, while it is closed and while it
    // is open. They match `export.details`. The Copy button and its feedback use
    // `common.diagnostic`.
    importError: {
      title: "QuipClip could not open the file",
      ffmpegHint:
        "Install FFmpeg, or set its location in Settings > FFmpeg. Then choose the file again with Choose Another File.",
      chooseAnother: "Choose Another File…",
      openSettings: "Open Settings…",
      details: {
        show: "Show Details",
        hide: "Hide Details",
      },
    },
  },
  fileDrop: {
    // The drop adds each video file and each audio file as a clip: where the line shows on the
    // track, or at the end of the timeline (ADR 052, ADR 109).
    release_one: "Release to add the file",
    release_other: "Release to add {{count}} files",
    unsupported: "No supported video or audio file",
    // The second line of `release` when the drag also carries files with other extensions.
    othersIgnored: "QuipClip ignores files with unsupported extensions.",
    // A drop of one project file opens that project in place of the timeline (ADR 072).
    // `projectOthersIgnored` is the second line when the drag also carries files with unsupported
    // extensions.
    openProject: "Release to open the project",
    projectOthersIgnored: "QuipClip opens the project and ignores the other files.",
    // A project file with a video, an audio file or another project file: the drop opens nothing.
    projectNotAlone: "A project file opens alone",
  },
  // The confirmations before a quit (ADR 027) and before Clear Timeline (ADR 052). Each message
  // below `project`, `loss`, `clear.segments`, `clear.projectCloses`, `clear.undoKeepsNoFile`
  // and `clear.pendingIn` is one line of a list in the dialog, which shows only the lines that apply. Undo brings back
  // what Clear Timeline removes.
  //
  // When the project has work that a quit or an open would lose (ADR 089), and before Clear
  // Timeline when the project file has changes that are not saved, each dialog is the save prompt
  // of ADR 072: it has `saveTitle`, the lines from `project`, and the buttons `save`, `dontSave`
  // and Cancel. "Don't Save" closes the application or clears the timeline without a save. The
  // open of a project file asks with the same prompt, with the title `open.saveTitle` and the
  // lines from `project`. "Don't Save" then opens the other project without a save.
  quitGuard: {
    quit: {
      title: "Quit QuipClip?",
      saveTitle: "Save the project before you quit?",
      confirm: "Quit",
    },
    // Clear Timeline removes every clip and every segment as one edit (ADR 052).
    clear: {
      title: "Clear the timeline?",
      segments_one: "The marked segment leaves the timeline. Undo brings it back.",
      segments_other:
        "The {{count}} marked segments leave the timeline. Undo brings them back.",
      pendingIn: "The pending In point leaves the timeline too.",
      confirm: "Clear",
      saveTitle: "Save the project before you clear the timeline?",
      // Clear Timeline empties the sequence, and so it closes the project (ADR 072). Two lines
      // of the save prompt.
      projectCloses: "Clear Timeline closes the project.",
      undoKeepsNoFile:
        "Undo brings the clips and the segments back, but not the project file.",
    },
    // {{name}} is the name of the project file, such as "interview.qcproj". `noFile` is for a
    // project that was never saved. `notAutosaved` follows `noFile` in the save prompt of a quit
    // or of an open: QuipClip keeps the work of a project with no file as an autosave, and the
    // prompt shows only when that autosave failed or did not end in time (ADR 089), so QuipClip
    // cannot confirm that the autosave holds the work. In the quit prompt, `trimWaits` says that
    // QuipClip did not get the result of a released trim of a segment edge in time. It takes the
    // place of `notAutosaved` after `noFile`, and it follows `file` for a file that is modified.
    // `fileTrimWaits` says the same for a file that is not modified, and it is then the only line
    // of the project. The prompt can stay open after the trim ends, so the text is in the past.
    project: {
      file: "“{{name}}” has changes that are not saved.",
      noFile: "The project has no file, so its segments are not saved.",
      notAutosaved: "QuipClip could not confirm that the work is autosaved.",
      trimWaits: "QuipClip did not get the result of a segment edge trim in time.",
      fileTrimWaits:
        "QuipClip did not get the result of a segment edge trim in “{{name}}” in time.",
    },
    // `restoreSaveTitle` is the title of the save prompt before the restore of an autosave
    // (ADR 089). When the project has nothing to save, but subtitles have changes that no exported
    // file has, a plain prompt shows with the line `loss.subtitles` (ADR 095): `title` and `confirm`
    // before the open of a project, `restoreTitle` and `restoreConfirm` before the restore.
    open: {
      title: "Open another project?",
      confirm: "Open",
      saveTitle: "Save the project before you open another one?",
      restoreTitle: "Continue the work that QuipClip kept?",
      restoreConfirm: "Continue",
      restoreSaveTitle:
        "Save the project before you restore the work that QuipClip kept?",
    },
    save: "Save",
    dontSave: "Don’t Save",
    loss: {
      // The user corrected or deleted subtitles of {{count}} files, and no exported file has these
      // changes (ADR 095). `subtitlesNotInProject` takes the place of `subtitles` in a prompt that
      // offers Save.
      subtitles_one:
        "The subtitles of {{count}} file have changes that you did not export.",
      subtitles_other:
        "The subtitles of {{count}} files have changes that you did not export.",
      subtitlesNotInProject_one:
        "The subtitles of {{count}} file have changes that you did not export. A project file does not hold subtitles.",
      subtitlesNotInProject_other:
        "The subtitles of {{count}} files have changes that you did not export. A project file does not hold subtitles.",
      export: "The export will stop.",
      // The exports that wait in the queue. The exit drops them before they start (ADR 049).
      queued_one: "{{count}} export in the queue will not start.",
      queued_other: "{{count}} exports in the queue will not start.",
      // A speech recognition runs, also behind the editor (ADR 110).
      recognition: "The speech recognition will stop.",
      preset: "The unsaved changes to “{{name}}” will be lost.",
      presetUnnamed: "The unsaved changes to the preset will be lost.",
    },
  },
  transport: {
    action: {
      undo: "Undo",
      redo: "Redo",
      markIn: "In",
      markInAria: "Mark In Point",
      markOut: "Out",
      // The accessible name of the Mark Out button and the first line of its tooltip. The Out
      // point is the frame on screen. It is the first frame after the segment, so it is not
      // in the segment. The text does not say "not exported": after a split, the same frame
      // is the In point of the next segment.
      markOutAria: "Mark Out Point (Not in Segment)",
      split: "Split",
      splitAria: "Split Segment at Playhead",
      // Ends the segment that is being built: the current segment, or a pending In point.
      // A pending In point becomes a segment that ends at the playhead, or it is dropped when
      // the playhead is at or before it. The next Mark In then starts a new segment. The
      // English word "finish" also names the last phase of an export, when QuipClip saves the
      // output file (`export.status.publishing`, `statusBar.export.publishing`). The two are
      // different actions, so a translation can use a different word for each.
      finishSegment: "Finish",
      finishSegmentAria: "Finish Segment",
      deleteSegment: "Delete",
      // The name and tooltip of Delete while one segment or none is selected (ADR 045).
      deleteSegmentAria: "Delete Selected Segment",
      // The name and tooltip of Delete while several segments are selected (ADR 045). `count`
      // is the number of selected segments, always 2 or more.
      deleteSelectedSegmentsAria_one: "Delete {{count}} Selected Segment",
      deleteSelectedSegmentsAria_other: "Delete {{count}} Selected Segments",
      play: "Play",
      pause: "Pause",
      // The button after Play (ADR 074). It plays each segment of the export in the export
      // order, from its In to its last frame, one after another. "Program" is the list of the
      // segments that the export joins, as in the Program monitor of a video editor. It is not
      // a computer program.
      playProgram: "Play Program",
      // The second line of the tooltip of Play Program while no program play runs. Shift with a
      // click plays only the parts at each join: up to 2 seconds at the end of a segment, and
      // then up to 2 seconds at the start of the next segment. "Join" is the place where the
      // export joins two segments.
      playJoinsHint: "Shift-click plays only the joins.",
      previousStep: "Step Back One Frame",
      nextStep: "Step Forward One Frame",
      // The same two buttons for an audio file, which has no frames (ADR 109). A step is 10 ms in
      // almost all files.
      previousAudioStep: "Step Back",
      nextAudioStep: "Step Forward",
      // A toggle. The name stays the same while it is on, and the button reports the state.
      // It silences the preview and the frame step sound, not the export.
      mute: "Mute Audio",
      // The accessible name of the slider beside the mute toggle, and the first line of its
      // tooltip. The second line is the level as a percentage, such as "75%". It sets the
      // level of the preview and the frame step sound, not of the export.
      volume: "Preview Volume",
      // Saves the frame on screen as a PNG image (ADR 069). The image is the frame that Mark In
      // would mark at the playhead. The item of the macOS File menu has the same name with "…"
      // after it.
      exportFrame: "Export Frame",
      // Opens the window that lists the subtitles (ADR 091), on macOS and Windows only.
      // The title of that window is `subtitlesWindow.title`.
      subtitles: "Subtitles",
      // Opens the window that lets AI tools connect to QuipClip. The title of that window is
      // `aiWindow.title`.
      ai: "AI",
    },
    // The descriptions of Mark In, Mark Out and Finish. Each is the second line of its
    // tooltip, and assistive technology reads it on the button. `inPending` shows on Mark In
    // while an In point waits for its Out point. `finishesSegment` shows on Mark In while a
    // segment is current and the frame on screen is at or after its Out point. A press of
    // Mark In then finishes that segment and marks an In point at the frame on screen.
    // `finishesAtOut` shows on Mark Out while a segment is current and the frame on screen is
    // its Out point. A press of Mark Out then finishes that segment and changes no point.
    // `finishCompletesSegment` and `finishDiscardsIn` show on Finish while an In point is
    // pending: the first while the playhead is after the In point, where a press makes a
    // segment that ends at the playhead, and the second while it is at or before the In point,
    // where a press drops the In point.
    // `volumeMuted` is the value of the volume slider while mute is on: the second line of its
    // tooltip, and the value that assistive technology reads on the slider. {{level}} is the
    // volume that unmute gives back, as a percentage such as "75%".
    state: {
      inPending: "An In point is pending. Mark an Out point to make a segment.",
      finishesSegment: "Finishes this segment and marks an In point at the playhead.",
      finishesAtOut: "Finishes this segment at its Out point.",
      finishCompletesSegment:
        "Makes a segment from the pending In point to the playhead.",
      finishDiscardsIn:
        "Discards the pending In point. Move the playhead after it to make a segment.",
      volumeMuted: "{{level}}, muted",
      // The second line of the tooltip of Export Frame while the action runs: from the save
      // dialog to the end of the export of the image (ADR 069).
      exportingFrame: "Exporting the frame…",
      // The second line of the tooltip of Play Program while a program play runs (ADR 074).
      // `playingProgram` shows for Play Program, and `playingJoins` for Play Joins (Shift with
      // a click, or Shift+P). {{index}} is the number of the part that plays or loads, from 1.
      // {{count}} is the number of the parts of the play, always 1 or more. A segment can be
      // one part or more. The English forms for one part and for more parts are the same.
      playingProgram_one: "Playing the program: part {{index}} of {{count}}.",
      playingProgram_other: "Playing the program: part {{index}} of {{count}}.",
      playingJoins_one: "Playing the joins: part {{index}} of {{count}}.",
      playingJoins_other: "Playing the joins: part {{index}} of {{count}}.",
      // The second line of the tooltip of the AI button. It says what a dot on the button shows:
      // `aiRunning`, `aiBusy` while the server starts, stops or changes its token, or `aiError`.
      // `aiOff` shows with no dot.
      aiOff: "Connect AI tools to QuipClip.",
      aiRunning: "AI tools can connect.",
      aiBusy: "The connection for AI tools is changing.",
      aiError: "AI tools cannot connect. Click for details.",
    },
    // The label above the duration at the left end of the transport bar. `segment` names the
    // current segment. {{index}} is its number, as in `timeline.segment`. `pending` names the
    // segment from the pending In point to the frame on screen, before Mark Out makes it.
    segmentDuration: {
      segment: "Segment {{index}} duration",
      pending: "New segment duration",
    },
    disabledReason: {
      preciseMarkingUnavailable: "Precise marking is unavailable for this video.",
      // On Mark In, Mark Out and Split when a new load of the preview can help (ADR 063). The
      // quoted name is the start of `statusBar.approximatePositionRetry`.
      preciseMarkingRetry:
        "Precise marking is unavailable until the preview reads the exact frame timestamps. Click “Approximate position” in the status bar to try again.",
      markInFirst: "Mark an In point first.",
      selectSegment: "Select a segment first.",
      // Split while several segments are selected (ADR 045): Split cuts one segment only.
      selectOneSegment: "Select only one segment.",
      playheadInsideSegment: "Move the playhead between the In and Out points.",
      playheadAfterIn: "Move the playhead after the In point.",
      atInPoint: "The playhead is already at the In point.",
      noFrameRate: "The source reports no frame rate.",
      // On Play and the two frame step buttons while the preview is stopped at a part that it
      // cannot decode (`preview.decodeStall`). The next seek loads the video again.
      decodeStalled:
        "The preview stopped at a part it cannot decode. Move the playhead to another part to continue.",
      // The same buttons while the preview of a video that plays through FFmpeg is stopped at
      // a part that it could not read (`preview.decodeStall.readFailed`).
      readStalled:
        "The preview stopped at a part it could not read. Move the playhead to try again.",
    },
  },
  // The names of the keys that are words, for the key chips of the tooltips and menus. Each
  // chip is a separate element, never part of a sentence. Keep the label that is printed on
  // the key cap. The space bar has no printed label, so its name is a word of the language.
  shortcut: {
    key: {
      space: "Space",
      home: "Home",
      end: "End",
      delete: "Delete",
      backspace: "Backspace",
      escape: "Esc",
      ctrl: "Ctrl",
      shift: "Shift",
      numpad: "Num",
    },
  },
  timeline: {
    emptyHint: "Marked segments appear here.",
    durationUnknown: "Duration unknown — seeking is unavailable",
    sourceLane: "Source Media",
    playhead: "Playhead",
    seekSlider: "Timeline seek",
    // The label and the menu of one clip of the sequence (ADR 052). {{name}} is its file name.
    // The three waveform items show, cancel and hide the audio envelope of the source of the
    // clip (ADR 056): Cancel stops the read of the file that computes it.
    clip: {
      menu: "Clip “{{name}}”",
      showWaveform: "Show Waveform",
      cancelWaveform: "Cancel Waveform",
      hideWaveform: "Hide Waveform",
      // The submenu of the audio streams of the source of a clip (ADR 070). It shows only for a
      // file with two or more audio streams, and the item of the stream that the export uses has
      // a mark. {{number}} is the number of the stream among the audio streams of the file, from
      // 1. {{name}} is the title of the stream, or else its language code, such as "eng", as the
      // file gives it. {{codec}} is the codec name of FFmpeg, such as "aac", or
      // `audioTrackUnknownCodec`. {{count}} is the channel count.
      audioTrack: "Audio Track",
      audioTrackNamed_one: "Track {{number}}: {{name}} ({{codec}}, {{count}} channel)",
      audioTrackNamed_other:
        "Track {{number}}: {{name}} ({{codec}}, {{count}} channels)",
      audioTrackUnnamed_one: "Track {{number}} ({{codec}}, {{count}} channel)",
      audioTrackUnnamed_other: "Track {{number}} ({{codec}}, {{count}} channels)",
      audioTrackNamedNoChannels: "Track {{number}}: {{name}} ({{codec}})",
      audioTrackUnnamedNoChannels: "Track {{number}} ({{codec}})",
      audioTrackUnknownCodec: "unknown codec",
      // A line of text under the items of the submenu, not an item. It shows only for a file
      // that the web view opens itself: the preview then plays the audio track that the web view
      // chooses, and QuipClip cannot control it.
      audioTrackPreviewNote:
        "The preview can play a different audio track from the one that the export uses.",
      // The item after the items of the audio that opens the Recognize Speech dialog for the file
      // of the clip (ADR 091). macOS and Windows only. It has the ellipsis, because it always opens
      // a dialog.
      recognizeSpeech: "Recognize Speech…",
      moveLeft: "Move Clip Left",
      moveRight: "Move Clip Right",
      remove: "Remove Clip",
      clear: "Clear Timeline",
    },
    segmentList: "Timeline segments",
    segment: "Segment {{index}}",
    segmentLabel:
      "Segment {{index}}, In {{inTime}}, Out {{outTime}}, duration {{duration}}",
    // The forms of `segment` and `segmentLabel` for a segment with a name (ADR 065). {{name}} is
    // the name that the user gave the segment, such as "Intro". `segmentNamed` is the title of
    // the segment tooltip, and the accessible name of a segment whose times are not known.
    segmentNamed: "Segment {{index}}: {{name}}",
    segmentLabelNamed:
      "Segment {{index}}: {{name}}, In {{inTime}}, Out {{outTime}}, duration {{duration}}",
    segmentDescription:
      "Export order: {{order}} of {{total}}. The Out point is not in the segment.",
    // `notIncluded` follows the Out time in the tooltip. The Out time is the time of the first
    // frame after the segment. In an audio file, it is the time where the segment ends.
    segmentTooltip: {
      exportOrder: "Export order: {{order}} of {{total}}",
      in: "In",
      out: "Out",
      notIncluded: "(not in the segment)",
      duration: "Duration",
    },
    // The label of the hover line in the ruler. {{time}} is the time under the pointer, as a
    // timecode such as "00:01:23:04". It comes from a pixel position, so "≈" marks it as
    // approximate.
    hoverTime: "≈ {{time}}",
    // The notice of a drag trim of a segment edge that ended with no change, because the frame
    // of the target did not arrive in time or another action replaced the trim.
    trimNotApplied: "The trim was not applied.",
    // The summary in the gutter of the track row: the number of segments that the export
    // joins, and their total duration. The Export tooltip of the title bar shows the same
    // values. {{duration}} is a timecode such as "00:01:23:04". `label` is the accessible text
    // of the summary. The visible lines are short, so that they fit in the gutter. The label
    // also says what the duration is.
    segmentSummary: {
      count_one: "{{count}} segment",
      count_other: "{{count}} segments",
      label_one: "{{count}} segment, {{duration}} in total",
      label_other: "{{count}} segments, {{duration}} in total",
    },
    zoom: {
      group: "Timeline zoom",
      zoomIn: "Zoom In",
      zoomOut: "Zoom Out",
      fit: "Zoom to Fit",
    },
    // The splitter between the preview and the timeline. `label` is its accessible name.
    // `value` is the text that assistive technology reads for its value. {{height}} is the
    // height of the timeline in CSS pixels, such as "180".
    splitter: {
      label: "Timeline height",
      value: "{{height}} pixels",
    },
    // The items of the context menu of a segment on the timeline. The user opens the menu with
    // a right-click on a segment. Each item acts on that segment. `goToIn` and `goToOut` move
    // the playhead to the In point and to the Out point of the segment. The Out point is the
    // first frame after the segment. `playSegment` plays the segment and stops on its last
    // frame. While a segment plays, that item shows `transport.action.pause` instead. The
    // operating system shows the key of each item beside its label, so a label names no key.
    segmentMenu: {
      goToIn: "Go to In",
      goToOut: "Go to Out",
      playSegment: "Play Segment",
      // Opens the dialog that gives the segment a name (ADR 065). The ellipsis says that the
      // item opens a dialog.
      renameSegment: "Rename…",
      deleteSegment: "Delete Segment",
      // Delete Segment in the menu of a selection of several segments (ADR 045). `count` is the
      // number of the selected segments, always 2 or more.
      deleteSelectedSegments_one: "Delete {{count}} Segment",
      deleteSelectedSegments_other: "Delete {{count}} Segments",
      // Opens the export dialog for this segment only (ADR 067). The ellipsis says that the item
      // opens a dialog.
      exportSegment: "Export Segment…",
      // The same item in the menu of a selection of several segments (ADR 067). `count` is the
      // number of the selected segments, always 2 or more.
      exportSelectedSegments_one: "Export {{count}} Segment…",
      exportSelectedSegments_other: "Export {{count}} Segments…",
    },
    // The dialog that gives a segment a name (ADR 065). The user opens it with F2 or with the
    // Rename… item of the segment menu. `field` is the label of the one text field. `hint` is
    // under the title. `confirm` is the button that applies the name. `tooLong` shows under the
    // field while the name is too long, and the confirm button does nothing then. {{length}} is
    // the number of characters of the name, always more than {{max}}, which is 80.
    renameSegment: {
      title: "Rename Segment",
      hint: "Leave the field empty to remove the name.",
      field: "Name",
      confirm: "Rename",
      tooLong:
        "The name has {{length}} characters. A name can have no more than {{max}} characters.",
    },
    // The dialog that changes the order in which the export joins the segments (ADR 066). The
    // user opens it with the segment summary in the gutter of the track row, or with a key.
    // `title` is also the name of the action. `open` is the tooltip of the segment summary: the
    // ellipsis says that it opens a dialog. `list` is the accessible name of the list of
    // segments. `moveHintMac` and `moveHintWindows` show under the list on each platform: ⌥ is
    // the Option key of macOS, and ↑ and ↓ are the arrow keys. The keys move a row only while
    // a row of the list has the focus. `sort` puts the segments in the order of their place on
    // the timeline. `confirm` applies the order. `changed` shows when the
    // segments of the export changed while the dialog was open, and the list then shows the new
    // order. `rowDuration` and `rowDurationNamed` are the accessible name of a segment whose
    // place on the timeline is not known: {{index}} is its place in the list, {{name}} is its
    // name, and {{duration}} is a timecode such as "00:01:23:04". `moved` is read to a screen
    // reader after a segment moved: {{position}} is its new place, and {{total}} is the number
    // of segments.
    exportOrder: {
      title: "Export Order",
      open: "Export Order…",
      description: "The export joins the segments in this order.",
      list: "Segments in export order",
      moveHintMac:
        "Drag a segment to move it. With a row focused, you can also press ⌥↑ or ⌥↓.",
      moveHintWindows:
        "Drag a segment to move it. With a row focused, you can also press Alt+↑ or Alt+↓.",
      sort: "Sort by Timeline Position",
      confirm: "Apply",
      changed: "The timeline changed. The list shows the new order.",
      rowDuration: "Segment {{index}}, duration {{duration}}",
      rowDurationNamed: "Segment {{index}}: {{name}}, duration {{duration}}",
      moved: "Moved to position {{position}} of {{total}}.",
    },
  },
  mediaError: {
    invalidPath: "The selected file path is invalid.",
    pathNotFound: "The selected file was not found.",
    pathNotFile: "The selected path is not a regular file.",
    pathNotUnicode: "The file path contains invalid Unicode characters.",
    metadataFailed: "QuipClip could not read the file metadata.",
    unsafeMetadata: "The file metadata exceeds safe limits.",
    appDataUnavailable: "The application data directory is unavailable.",
    ffmpegPairMissing:
      "QuipClip could not find the required FFmpeg or ffprobe program.",
    ffprobeSpawnFailed: "QuipClip could not start the ffprobe process.",
    ffprobeProcessFailed: "ffprobe could not examine the media file.",
    ffprobeParseFailed: "QuipClip could not parse the ffprobe output.",
    ffprobeTimedOut:
      "ffprobe did not answer in time. The file might be on a drive or a share that stopped responding.",
    assetScopeDenied: "The asset protocol denied access to the media file.",
    revisionMismatch: "The file changed after the project was saved.",
    commandExecutionFailed: "QuipClip could not run the media import command.",
    dialogFailed: "QuipClip could not open the file selection dialog.",
    // The file has no length, or the timeline would have a time that QuipClip cannot count, as
    // with some mixes of unusual sample rates (ADR 052, ADR 109).
    sourceExtentUnknown:
      "QuipClip cannot place this file next to another clip on the timeline. Either QuipClip could not find the length of the file, or one timeline cannot hold these files together.",
    // A project has audio files or videos, not both (ADR 109). The other files of the same Open
    // action or drop are still added.
    audioNextToVideo:
      "This file has only audio, so QuipClip did not add it to a timeline with video clips. A project cannot have both.",
    videoNextToAudio:
      "This file has video, so QuipClip did not add it to a timeline with audio clips. A project cannot have both.",
    // The Open action got a project file together with a video, an audio file or another project
    // file (ADR 072).
    projectNotAlone:
      "A project file opens alone, so QuipClip opened none of the files.",
    unknown: "An unknown error occurred while importing media.",
  },
  playbackError: {
    playbackFailed: "QuipClip could not start playback.",
    seekFailed: "QuipClip could not seek to the requested position.",
  },
  statusBar: {
    source: {
      summary: "{{width}} × {{height}} · {{fps}} fps",
      summaryNoRate: "{{width}} × {{height}}",
      resolution: "Source resolution: {{width}} × {{height}}",
      rateAverage: "Nominal frame rate: {{fps}} fps (avg_frame_rate)",
      rateReal: "Nominal frame rate: {{fps}} fps (r_frame_rate)",
      rateUnavailable: "Nominal frame rate: not reported by the source",
      // The same item for a file with only audio (ADR 109). {{rate}} is a number in the format of
      // the language: in `summaryAudio` the sample rate in kHz, such as "44.1", and in `sampleRate`
      // the sample rate in Hz, such as "44,100". {{codec}} is the name that FFmpeg gives the codec,
      // such as "aac".
      summaryAudio: "Audio · {{rate}} kHz",
      summaryAudioNoRate: "Audio",
      audioCodec: "Audio codec: {{codec}}",
      sampleRate: "Sample rate: {{rate}} Hz",
      channels: "Channels: {{channels}}",
    },
    ffmpeg: {
      settingsHint: "Click to open FFmpeg settings.",
    },
    // The warning chip for a video that cannot calibrate. A new load of the preview does not
    // help such a video, so its tooltip, `approximatePositionDetail` then
    // `approximatePositionMarks`, gives a next step. `approximatePosition` is also the
    // accessible name of the badge beside the preview timecode, which shows the same tooltip.
    approximatePosition: "Approximate position · marking unavailable",
    approximatePositionDetail:
      "The playhead follows the system player clock, not the exact frame timestamp.",
    approximatePositionMarks:
      "Mark In, Mark Out, and Split are unavailable for this video. They can become available if you convert the video to MP4 and open the converted file.",
    // The same chip and badge when the preview never read the first frame of the video, so a new
    // load of the preview can help (ADR 063). They are buttons then, and a click loads the
    // preview again. The tooltip shows `approximatePositionDetail`, then
    // `approximatePositionRetryMarks`. `approximatePositionRetry` is also the accessible name of
    // the badge in that state.
    approximatePositionRetry: "Approximate position · click to try again",
    approximatePositionRetryMarks:
      "Mark In, Mark Out, and Split are unavailable until the preview reads the exact frame timestamps. Click to load the preview of this video again.",
    // The neutral chip while a video that was just opened calibrates. It names the preview, so
    // it cannot be read as `export.preparing`. Its tooltip shows `preparingPositionDetail`,
    // then `preparingPositionMarks`.
    preparingPosition: "Preparing the preview…",
    preparingPositionDetail:
      "The preview waits for the first frame of the video to find the exact frame timestamps.",
    preparingPositionMarks:
      "Mark In, Mark Out, and Split stay unavailable until the exact frame timestamp is known.",
    settings: "Settings",
    export: {
      preparing: "Preparing export…",
      // The part of the preparation that reads the audio of the export to find its gaps (ADR 097).
      // {{percent}} is a percent in the number format of the language, such as "40%".
      checkingAudio: "Checking the audio {{percent}}",
      running: "Exporting {{percent}}",
      runningUnknown: "Exporting…",
      runningWithRemaining: "Exporting {{percent}} · {{time}} left",
      remaining: "{{time}} left",
      publishing: "Finishing…",
      canceling: "Stopping…",
      // A Stop request failed, and the export continues (ADR 025).
      stopFailed: "Stop failed · export continues",
      finished: "Export finished",
      failed: "Export failed",
      canceled: "Export stopped",
      // The number of exports that wait in the queue, after the line of the running export
      // (ADR 049). {{count}} is that number.
      queued_one: "+{{count}} queued",
      queued_other: "+{{count}} queued",
      // The summary after the result of a batch of more than one export (ADR 049). {{count}}
      // is the number of exports that ended, and {{finished}} the number that finished.
      batchSummary_one: "{{finished}} of {{count}} export finished",
      batchSummary_other: "{{finished}} of {{count}} exports finished",
      output: "Output: {{name}}",
      showHint: "Click to show the export window.",
      dismiss: "Dismiss",
    },
    // A speech recognition behind the editor (ADR 110). It can show at the right of `export`, so
    // each line names the speech recognition.
    recognition: {
      starting: "Starting speech recognition…",
      // The first step, which reads the whole file once and keeps a copy of its audio until the
      // recognition ends (ADR 112). {{percent}} is as in `checkingAudio`.
      readingAudio: "Speech · reading audio {{percent}}",
      // The step that reads the audio to find its gaps, before the recognition starts (ADR 097).
      // {{percent}} is a percent in the number format of the language, such as "40%".
      checkingAudio: "Speech · checking audio {{percent}}",
      running: "Recognizing speech {{percent}}",
      canceling: "Stopping speech recognition…",
      // {{count}} is the number of the subtitles. It can be 0.
      finished_one: "Speech recognized · {{count}} subtitle",
      finished_other: "Speech recognized · {{count}} subtitles",
      failed: "Speech recognition failed",
      // QuipClip stopped it, for example after Clear Timeline. The tooltip shows
      // `speechRecognition.discarded` or `speechRecognition.discardedForChanges`.
      discarded: "Speech recognition stopped",
      file: "File: {{name}}",
      showHint: "Click to show the speech recognition.",
      dismiss: "Dismiss the speech recognition result",
    },
  },
  settings: {
    title: "Settings",
    tab: {
      general: "General",
      ffmpeg: "FFmpeg",
      presets: "Export Presets",
      // The tab of the speech recognition engines and of the speech model (ADR 085). macOS and
      // Windows only.
      speech: "Speech",
      about: "About",
    },
    resetDamaged: "Reset Settings",
    resetDamagedHint:
      "The settings file cannot be read. A reset renames it to settings.invalid.json and writes fresh defaults.",
    language: {
      label: "Language",
      system: "System Default",
      en: "English",
      zhCN: "简体中文",
    },
    appearance: {
      label: "Appearance",
      system: "System Default",
      light: "Light",
      dark: "Dark",
    },
    timecode: {
      label: "Timecode",
      frames: "Frames (HH:MM:SS:FF)",
      milliseconds: "Milliseconds (HH:MM:SS.mmm)",
      hint: "A source with a variable or unknown frame rate always shows milliseconds.",
    },
    // The number of autosaves that QuipClip keeps (ADR 089). The choice shows the numbers 5, 10,
    // 20, 50 and 100, with no text. The default is 20. `hint` is the line under the choice. After
    // each autosave, QuipClip deletes older autosaves when there are more than this number. It
    // keeps some older autosaves, such as one with unsaved changes of the same project file or one
    // that it cannot read, so `hint` says "older ones" and not "the oldest ones".
    autosaveCount: {
      label: "Autosaves to Keep",
      hint: "When there are more autosaves than this number, QuipClip deletes older ones after each autosave.",
    },
    // The cache of the waveforms that the clip menu shows (ADR 056). {{size}} and {{limit}} are
    // sizes such as "12.4 MB", {{count}} the number of cached waveforms. `clear` deletes them
    // all; a later Show Waveform reads the file again.
    waveformCache: {
      label: "Waveform Cache",
      usage_one: "{{count}} waveform, {{size}}",
      usage_other: "{{count}} waveforms, {{size}}",
      empty: "No waveforms are cached.",
      unavailable: "The size of the cache is not available.",
      clear: "Clear Cache",
      clearFailed: "The cache could not be cleared.",
      hint: "A waveform that was computed shows again at once. The cache holds at most {{limit}}, and a waveform that was not shown for 30 days is deleted.",
    },
    ffmpeg: {
      section: "FFmpeg Location",
      pathLabel: "FFmpeg in Use",
      pathUnset: "No path set",
      chooseFolder: "Choose Folder…",
      chooseFile: "Choose File…",
      useAutomatic: "Use Automatic Detection",
      reprobe: "Check Again",
      // Spoken once when a check starts. The visible status line gives the steps.
      checking: "Checking FFmpeg…",
      hint: "Choose a folder or a single file. If possible, choose a folder that holds both FFmpeg and ffprobe.",
      source: {
        user: "Chosen by you:",
        automatic: "Detected automatically:",
        notDetected: "QuipClip did not detect FFmpeg automatically.",
        // The check stopped before QuipClip found a program. The status block names the cause.
        unknown:
          "QuipClip could not identify which FFmpeg to use. The status below gives the reason.",
      },
      origin: {
        path: "Found in a folder in PATH.",
        pathMac: "Found in a folder in PATH or in a standard Homebrew folder.",
        // Two folders have this origin: `<app_data>/bin`, and `<local_data>/bin`, where the
        // download puts FFmpeg (ADR 059). On macOS they are one folder.
        appData: "Found in a bin folder in the QuipClip data folders.",
      },
      fallback:
        "QuipClip cannot use the path that you chose. It uses the FFmpeg that it detected automatically.",
      unusable:
        "QuipClip cannot use the path that you chose, and it did not detect FFmpeg in another location.",
      // A label. The chosen path follows it on its own line.
      chosenPath: "Chosen path:",
      // The Copy button and its result use the `common.diagnostic` messages.
      install: {
        title: "Install FFmpeg",
        macPrerequisite:
          "Homebrew must be installed first. For the Homebrew install steps, go to <mono>{{url}}</mono>.",
        macIntro: "To install FFmpeg with Homebrew, run this command in Terminal:",
        // Names the Check Again button with its exact label (`settings.ffmpeg.reprobe`).
        macAfter:
          "After the install, click Check Again. QuipClip always searches the standard Homebrew folders, so you do not have to restart QuipClip.",
        windowsIntro:
          "To install FFmpeg with winget, run this command in PowerShell or Command Prompt:",
        windowsAfter:
          "After the install, quit QuipClip and open it again from the Start menu. QuipClip gets PATH when it starts, and a terminal that was open before the install still has the old PATH.",
      },
    },
    // The download of the FFmpeg tab (ADR 059). QuipClip downloads a pinned build and checks
    // it. The keys sit outside `ffmpeg`, because a fifth level of keys makes the types of `t`
    // too deep for TypeScript.
    ffmpegDownload: {
      // Opens the consent dialog.
      button: "Download FFmpeg…",
      // With the install guide below the block.
      offer:
        "QuipClip can download FFmpeg {{version}} for you. Or install FFmpeg yourself with the steps below.",
      // Without the install guide, as when the probe of an earlier download failed.
      offerAlone: "QuipClip can download FFmpeg {{version}} for you.",
      dialog: {
        title: "Download FFmpeg",
        intro:
          "QuipClip downloads FFmpeg {{version}} and ffprobe from {{source}}. It checks the files and puts the two programs in this folder:",
        size: "Download size: {{size}}",
        license: "License: {{license}}",
        replaces:
          "This folder holds an FFmpeg that does not work. The download replaces it.",
        chosenPath:
          "The path that you chose stays set. QuipClip uses the downloaded FFmpeg while it cannot use that path.",
        close: "If you close the Settings window, the download stops.",
        confirm: "Download",
      },
      phase: {
        preparing: "Preparing the download…",
        download: "Downloading FFmpeg: {{received}} of {{total}}",
        extract: "Extracting the programs…",
        check: "Checking the programs…",
        install: "Installing the programs…",
      },
      // The accessible name of the progress bar.
      progress: "Download progress",
      cancel: "Cancel Download",
      canceling: "Canceling…",
      canceled: "You canceled the download.",
      installed: "QuipClip downloaded and installed FFmpeg.",
      failed: "QuipClip could not download FFmpeg.",
      retry: "Try Again",
      // They match `importError.details`.
      details: {
        show: "Show Details",
        hide: "Hide Details",
      },
      license: {
        gpl3: "GPL version 3 or later",
        gpl2: "GPL version 2 or later",
        lgpl3: "LGPL version 3 or later",
        lgpl2: "LGPL version 2.1 or later",
      },
    },
    // The engines of the Speech tab (ADR 085). On macOS, the tab shows one radio button for each
    // engine, with its state line under its name. Windows has only the engine Fun-ASR-Nano, so
    // the tab shows no radio button and no state line there (ADR 092).
    speech: {
      section: "Speech Recognition",
      // Under the heading on macOS.
      hint: "Select the engine that recognizes speech. When that engine is not available and the other engine is, QuipClip uses the other engine.",
      // Under the heading on Windows. A discrete graphics card is one with its own memory, not
      // the graphics unit in the processor. The processor is the CPU.
      hintWindows:
        "QuipClip recognizes speech with Fun-ASR-Nano. This engine uses a discrete graphics card when the computer has one. Otherwise, it uses the processor.",
      // The names of the two engines. "Fun-ASR-Nano" is the name of the model and stays as it is.
      engine: {
        appleSpeech: "macOS Speech Recognition",
        funAsrNano: "Fun-ASR-Nano",
      },
      // The state line of an engine that is available.
      available: "Available",
      // The state line of an engine that is not available. The first six are the reasons of
      // macOS Speech Recognition, the last two of Fun-ASR-Nano.
      reason: {
        // Rust gives it on Windows only, where the tab shows no state line (ADR 092).
        unsupportedTarget: "Not available. This engine runs only on macOS.",
        macosVersionUnknown:
          "Not available. QuipClip could not read the version of macOS.",
        macosTooOld: "Not available. This engine needs macOS 26 or later.",
        // Show Details below it gives the cause in English.
        probeFailed:
          "Not available. QuipClip could not check the speech recognition of macOS.",
        speechUnavailable:
          "Not available. macOS reports that its speech recognition is not available on this Mac.",
        noSupportedLocale:
          "Not available. On this Mac, macOS Speech Recognition does not support Chinese, English or Japanese.",
        modelMissing: "Not available. The model is not installed.",
        // The state `incomplete` of the model: see `settings.speechModel.state.incomplete`.
        modelIncomplete: "Not available. QuipClip could not verify the model.",
      },
      // While the first read of the state of the engines runs.
      loading: "Checking the speech recognition engines…",
      loadFailed:
        "QuipClip could not read the state of the speech recognition engines.",
      // Below the radio buttons, and in the Recognize Speech dialog on macOS. On Windows, the
      // dialog shows `speechRecognition.block.noModel`.
      noEngine: "No engine is available, so QuipClip cannot recognize speech.",
      // Below the radio buttons, when the engine that the user selected is not available. The
      // key is the engine that QuipClip uses in its place.
      fallback: {
        appleSpeech:
          "The engine that you selected is not available, so QuipClip uses macOS Speech Recognition.",
        funAsrNano:
          "The engine that you selected is not available, so QuipClip uses Fun-ASR-Nano.",
      },
      // They match `settings.ffmpegDownload.details`.
      details: {
        show: "Show Details",
        hide: "Hide Details",
      },
    },
    // The model of Fun-ASR-Nano on the Speech tab (ADR 085): its state, its download and its
    // removal. The download follows the download of FFmpeg, so the texts follow
    // `settings.ffmpegDownload`.
    speechModel: {
      section: "Fun-ASR-Nano Model",
      hint: "The Fun-ASR-Nano engine needs this model. QuipClip downloads it only when you ask.",
      state: {
        available: "The model is installed.",
        missing: "The model is not installed.",
        // QuipClip could not confirm that the model is available, and could not confirm that
        // the model folder is absent.
        incomplete: "QuipClip could not verify the model installation.",
      },
      // Reads the offer and opens the consent dialog.
      download: "Download Model…",
      // Opens the confirmation of the removal.
      remove: "Remove Model…",
      // The read of the offer failed. A message of `speechModelInstallError` follows.
      offerFailed: "QuipClip could not prepare the download.",
      dialog: {
        title: "Download the Model",
        // {{name}} is the name of the model, such as "Fun-ASR-Nano-2512 Q8_0". {{authors}} are
        // its authors, such as "Tongyi Lab, Alibaba Group". The folder follows on its own line.
        intro:
          "QuipClip downloads the model {{name}} by {{authors}}. It checks the files and puts them in this folder:",
        // Follows the folder, on its own line.
        replaces: "QuipClip replaces the model files that are already in that folder.",
        // The host names follow, one on each line, such as "hf-mirror.com".
        hosts: "For each file, QuipClip tries these hosts in this order:",
        size: "Download size: {{size}}",
        // {{license}} is the name of the licence, in English, such as "FunASR Model Open Source
        // License Agreement 1.1".
        license: "License: {{license}}",
        // The URL of the text of the licence follows on its own line, as text that the user can
        // select and copy.
        licenseUrl: "You can read the license at this address:",
        close: "If you close the Settings window, the download stops.",
        confirm: "Download",
      },
      phase: {
        preparing: "Preparing the download…",
        download: "Downloading the model: {{received}} of {{total}}",
        install: "Installing the model…",
      },
      // The accessible name of the progress bar.
      progress: "Download progress",
      cancel: "Cancel Download",
      canceling: "Canceling…",
      canceled: "The download was canceled.",
      installed: "QuipClip downloaded and installed the model.",
      // A message of `speechModelInstallError` follows. It does not show for
      // `alreadyInstalled`, whose message shows alone.
      failed: "QuipClip did not install the model.",
      retry: "Try Again",
      // They match `settings.ffmpegDownload.details`.
      details: {
        show: "Show Details",
        hide: "Hide Details",
      },
      removing: "Removing the model…",
      // Only a screen reader speaks it.
      removed: "QuipClip removed the model.",
      // A message of `speechModelRemoveError` follows.
      removeFailed: "QuipClip could not remove the model.",
      removeDialog: {
        title: "Remove the model?",
        body: "QuipClip will delete the model folder and everything in it. If a file or link is at that place, QuipClip deletes it. You can download the model again later.",
        confirm: "Remove",
      },
    },
    preset: {
      section: "Export Presets",
      newName: "New Preset",
      newNameNumbered: "New Preset {{n}}",
      add: "Add Preset",
      duplicate: "Duplicate Preset",
      copyName: "{{name}} Copy",
      copyNameNumbered: "{{name}} Copy {{n}}",
      duplicateBlockedUnsaved: "Save or cancel your changes to duplicate this preset.",
      delete: "Delete Preset",
      restoreBuiltIn: "Restore Built-in Presets",
      moreActions: "More Actions",
      setDefault: "Set as Default",
      defaultBadge: "Default",
      encoderMarkTitle: "Encoder: {{name}}",
      empty: "No presets yet.",
      noSelection: "No preset selected.",
      rowSummaryCrf: "{{container}} · {{encoder}} · CRF {{value}}",
      rowSummaryCq: "{{container}} · {{encoder}} · CQ {{value}}",
      rowSummaryBitrate: "{{container}} · {{encoder}} · {{value}} kbps",
      rowSummaryQualityScale: "{{container}} · {{encoder}} · Quality scale {{value}}",
      // ADR 109: the export dialog shows this line for audio files when the preset has no audio
      // bitrate. With one, it shows `rowSummaryBitrate`. The encoder is that of the audio.
      rowSummaryEncoder: "{{container}} · {{encoder}}",
      limitReached: "Limit of {{max}} presets reached.",
      unsaved: "Unsaved changes",
      saveBlocked_one: "Fix {{count}} problem to save.",
      saveBlocked_other: "Fix {{count}} problems to save.",
      saveNeedsRoom:
        "Limit of {{max}} presets reached. This preset is no longer in the list. Delete another preset before you save this one.",
      unsavedPrompt: "“{{name}}” has unsaved changes.",
      discardConfirm: "Discard Changes",
      discardCancel: "Keep Editing",
      saveAndSwitch: "Save and Switch",
      saveAndAdd: "Save and Add",
      dontSave: "Don’t Save",
      deleteDialog: {
        title: "Delete preset “{{name}}”?",
        description: "You cannot undo this action.",
        descriptionDefault:
          "You cannot undo this action. This preset is the default preset, so “{{next}}” will become the default preset.",
        descriptionLast:
          "You cannot undo this action. This is the only preset, so no preset will be the default preset.",
        confirm: "Delete",
      },
      restoreDialog: {
        title: "Restore the built-in presets?",
        description:
          "This restores the built-in presets to their original settings, including the built-in presets that you deleted. It replaces the changes that you made to them. Your own presets and the FFmpeg location stay as they are.",
      },
      groupGeneral: "General",
      groupVideo: "Video",
      groupAudio: "Audio",
      groupOptions: "Extra Parameters",
      nameLabel: "Name",
      containerLabel: "Container",
      // The default of the stream switches of the export dialog for the preset (ADR 087). The
      // two notes name "Video" and "Audio", the headings of the export summary that the
      // switches sit next to (groupVideo and groupAudio above).
      defaultStreamsLabel: "Default Streams",
      defaultStreamsVideoAndAudio: "Video and Audio",
      defaultStreamsVideoOnly: "Video Only",
      defaultStreamsAudioOnly: "Audio Only",
      defaultStreamsHint:
        "The export dialog selects these streams for this preset. You can change them in the dialog before you export.",
      videoOffByDefault:
        "This preset does not export video by default. If you turn on the switch next to “Video” in the export dialog, the export encodes the video with these settings.",
      audioOffByDefault:
        "This preset does not export audio by default. If you turn on the switch next to “Audio” in the export dialog, the export encodes the audio with these settings, unless it copies the source audio.",
      videoEncoderLabel: "Video Encoder",
      audioEncoderLabel: "Audio Encoder",
      audioBitrateLabel: "Audio Bitrate",
      audioBitrateDefault: "Encoder Default",
      audioBitrateValue: "{{value}} kbps",
      audioBitrateLossless: "A lossless encoder has no bitrate setting.",
      audioSampleRateLabel: "Sample Rate",
      audioSampleRateValue: "{{value}} kHz",
      audioChannelsLabel: "Channels",
      audioChannelsStereo: "Stereo",
      audioChannelsMono: "Mono",
      audioGainLabel: "Gain",
      audioGainHint: "Changes the volume of the exported audio. 0 dB makes no change.",
      audioGainBoostHint:
        "A value above 0 dB can raise the peaks above full scale. Then the audio can clip.",
      // The label of the switch that turns on the Adjust switch of the export dialog for the
      // preset (ADR 080). "Adjust" is the visible label of that switch (export.setup.adjust).
      adjustByDefaultLabel: "Adjust by Default",
      adjustByDefaultHint:
        "With this preset, the export dialog starts with “Adjust” on. “Adjust” measures the audio and uses its own gain in place of the gain of this preset. If the true peak is above -1 dBTP, that gain lowers the true peak to -1 dBTP or lower. Otherwise, that gain is 0 dB.",
      qualityKindLabel: "Quality Type",
      qualityValueLabel: "Quality Value",
      qualityHintCrf: "Lower is higher quality. The scale depends on the encoder.",
      qualityHintCq:
        "Passed to the encoder as -cq, together with -b:v 0. Lower is higher quality.",
      qualityHintBitrate: "Target video bitrate.",
      qualityHintQualityScale:
        "Passed to the encoder as -q:v. The scale depends on the encoder.",
      resolutionLabel: "Resolution",
      resolutionValue: "{{w}} × {{h}}",
      frameRateLabel: "Frame Rate",
      frameRateValue: "{{value}} fps",
      widthLabel: "Width",
      heightLabel: "Height",
      frameRateNumeratorLabel: "Numerator",
      frameRateDenominatorLabel: "Denominator",
      pixelFormatLabel: "Pixel Format",
      // {{name}} is an FFmpeg pixel format name, such as "yuv420p". It is never translated.
      pixelFormatValue8Bit: "{{name}} (8-bit)",
      pixelFormatValue10Bit: "{{name}} (10-bit)",
      pixelFormatValueOther: "{{name}}",
      pixelFormatHint:
        "Software encoders usually take yuv420p or yuv420p10le. Hardware encoders usually take nv12 or p010le.",
      pixelFormatCustomLabel: "Custom Pixel Format",
      pixelFormatCustomHint: "Use an FFmpeg pixel format name, such as yuv422p10le.",
      optionsLabel: "Extra Parameters",
      unitKbps: "kbps",
      unitPixels: "px",
      unitDecibels: "dB",
      sourceOption: "Same as Source",
      customOption: "Custom…",
    },
    // The extra parameters of a preset: FFmpeg options as text. {{line}} and {{column}} count
    // from 1. {{flag}} and {{other}} are flags as the user typed them, such as "-crf" or
    // "-tag:v", and {{value}} is a value as the user typed it. None of them is translated.
    options: {
      textLabel: "FFmpeg Parameters",
      hint: "Paste or type parameters as in an FFmpeg command, such as -preset slow. A parameter with :a goes to the audio encoder, and every other parameter goes to the video encoder. -c:v, -c:a, -crf, -cq, -q:v, -b:v, -b:a, -ar, -ac, and -pix_fmt go into the fields above.",
      apply: "Apply",
      pending: "Not applied yet. Save also applies it.",
      error: {
        unterminatedQuote:
          "Line {{line}}, column {{column}}: this quote has no closing quote on its line.",
        curlyQuote:
          "Line {{line}}, column {{column}}: replace this curly quote with a straight quote.",
        unexpectedValue:
          "Line {{line}}, column {{column}}: “{{value}}” is a value with no parameter in front of it.",
        missingValue: "Line {{line}}, column {{column}}: {{flag}} needs a value.",
        streamSpecifier:
          "Line {{line}}, column {{column}}: in {{flag}}, use :v, :a, or no stream specifier.",
        optionName:
          "Line {{line}}, column {{column}}: {{flag}} is not a valid parameter name. Start with a letter (A–Z). After that, use only letters (A–Z), digits, underscores, periods, or hyphens, 64 characters at most.",
        optionDenied:
          "Line {{line}}, column {{column}}: QuipClip sets {{flag}} itself, or {{flag}} would break the export. Remove it.",
        optionDuplicate:
          "Line {{line}}, column {{column}}: {{flag}} occurs more than once. Keep one of them.",
        optionValue:
          "Line {{line}}, column {{column}}: give {{flag}} a value of 1 to {{max}} characters.",
        integerValue:
          "Line {{line}}, column {{column}}: {{flag}} needs a whole number, not “{{value}}”.",
        bitrateValue:
          "Line {{line}}, column {{column}}: {{flag}} needs a bitrate in whole kilobits per second, such as 320k or 24M, not “{{value}}”.",
        channelsValue:
          "Line {{line}}, column {{column}}: {{flag}} must be 1 or 2. For another channel layout, choose Same as Source for Channels.",
        qualityConflict:
          "Line {{line}}, column {{column}}: {{flag}} and {{other}} both set the quality. Keep one of them.",
        zeroBitrate:
          "Line {{line}}, column {{column}}: {{flag}} 0 sets no bitrate. Choose a quality type other than Bitrate, or give a bitrate.",
        tooManyOptions:
          "Line {{line}}, column {{column}}: one encoder can take {{max}} parameters at most.",
        optionsTooLong:
          "Line {{line}}, column {{column}}: the parameters are too long from here on. Use {{max}} bytes or fewer for the video and audio parameters together.",
      },
      note: {
        // {{flags}} is a list of flags, such as "-c:v, -crf, and -pix_fmt".
        movedToFields: "{{flags}} went into the fields above.",
        zeroBitrateCq:
          "-b:v 0 is part of the CQ quality type, and QuipClip writes it itself.",
        zeroBitrateConstant:
          "-b:v 0 is not needed with this quality type, so QuipClip left it out.",
      },
    },
    // The test of a preset on this machine: a short encode with the encoder settings of the
    // preset. The FFmpeg line of a result shows under the message as FFmpeg wrote it, and it is
    // never translated. {{seconds}} is the timeout of one test, 10. {{code}} is an exit code of
    // FFmpeg, such as 1 or 234. `summaryLabel` names the row of the export setup step. The
    // `mark` messages name the icon of a preset list row.
    presetTest: {
      test: "Test",
      testAgain: "Test Again",
      summaryLabel: "Preset Test",
      notTested: "Not tested on this machine.",
      running: "Testing on this machine…",
      passed: "Passed on this machine.",
      passedWithWarnings: "Passed on this machine, with a warning from FFmpeg.",
      failed: "Failed on this machine.",
      timedOut: "The test did not finish in {{seconds}} seconds.",
      exitCode: "Exit code {{code}}",
      blocked: "Fix the problems of this preset to test it.",
      markPassed: "Passed the test on this machine",
      markWarning: "Passed the test on this machine, with a warning",
      markFailed: "Failed the test on this machine",
      markTimedOut: "Did not finish the test on this machine in time",
      error: {
        appDataUnavailable:
          "The test did not run, because the application data directory is unavailable.",
        invalidPreset:
          "The test did not run, because this preset has a problem. Fix it, and then test again.",
        exportRunning:
          "The test did not run, because an export is running. Test again when the export ends.",
        ffmpegPairMissing:
          "The test did not run, because QuipClip could not find FFmpeg.",
        ffmpegSpawnFailed:
          "The test did not run, because QuipClip could not start FFmpeg.",
        temporaryFileUnavailable:
          "The test did not run, because QuipClip could not make its temporary file.",
        settingsUnreadable: "QuipClip could not read the settings file.",
        commandExecutionFailed: "The test process stopped unexpectedly.",
        unknown: "The test did not complete because of an unknown error.",
      },
    },
    quality: {
      crf: "Constant Quality (CRF)",
      cq: "NVENC Constant Quality (CQ)",
      bitrate: "Bitrate (kbps)",
      qualityScale: "Quality Scale",
    },
    encoder: {
      available: "Available",
      unavailable: "Unavailable",
      unknown: "Not checked",
      optionLabelAvailable: "{{name}} (Available)",
      optionLabelUnavailable: "{{name}} (Unavailable)",
      optionLabelUnknown: "{{name}} (Not checked)",
      reasonNotListed: "This FFmpeg build does not include the encoder.",
      reasonFailed: "The encoder failed its test on this machine.",
      reasonTimedOut: "The encoder did not respond in time.",
      reasonNotTested:
        "QuipClip tests a fixed set of encoders, and this name is not in that set. QuipClip does not know whether this FFmpeg build has the encoder until an export uses it.",
      reasonNotProbed: "The capability probe has not reported on this encoder yet.",
      customLabel: "Custom Encoder Name",
      customHint:
        "Use 1 to 64 characters. Start with a letter or digit. After that, use only letters, digits, underscores, periods, or hyphens.",
    },
    field: {
      required: "This field is required.",
      tooLong: "Use {{max}} characters or fewer.",
      charset:
        "Use 1 to 64 characters. Start with a letter or digit. After that, use only letters, digits, underscores, periods, or hyphens.",
      outOfRange: "Enter a value from {{min}} to {{max}}.",
      positive: "Enter a whole number above zero.",
      notInteger: "Enter a whole number.",
      oneDecimal: "Enter a number with no more than one decimal place.",
      containerMismatch:
        "{{container}} cannot hold {{encoder}} audio. Choose MP4 or MKV, or another audio encoder.",
      pixelFormat:
        "Use 1 to {{max}} characters: lowercase letters, digits, or underscores.",
      tooManyOptions: "Use {{max}} parameters or fewer.",
      // {{name}} is the option name without its leading hyphen, as the user typed it.
      optionName:
        "“{{name}}” is not a valid parameter name. Start with a letter (A–Z). After that, use only letters (A–Z), digits, underscores, periods, or hyphens, 64 characters at most.",
      optionDenied:
        "QuipClip sets -{{name}} itself, or -{{name}} would break the export. Remove it.",
      optionDuplicate: "-{{name}} occurs more than once. Keep one of them.",
      optionValue:
        "Give -{{name}} a value of 1 to {{max}} characters, with no line break and no double quote, that does not end in a backslash.",
      optionsTooLong:
        "The extra parameters are too long. Use {{max}} bytes or fewer for the video and audio parameters together.",
    },
    // The version line of the About tab (ADR 047). {{version}} is the application version,
    // such as 0.1.1. {{commit}} is the short hash of the git commit of the build, such as
    // a1b2c3d. {{branch}} is the name of a git branch, such as feature/trim. "modified" tells
    // that the files of the build differed from that commit. The macOS About panel shows the
    // same text in English after "Version".
    about: {
      version: "Version {{version}}",
      versionCommit: "Version {{version}} ({{commit}})",
      versionBranchCommit: "Version {{version}} ({{branch}} {{commit}})",
      versionCommitModified: "Version {{version}} ({{commit}}, modified)",
      versionBranchCommitModified:
        "Version {{version}} ({{branch}} {{commit}}, modified)",
    },
  },
  common: {
    ok: "OK",
    cancel: "Cancel",
    close: "Close",
    save: "Save",
    error: "Error",
    loading: "Loading…",
    diagnostic: {
      copy: "Copy",
      copied: "Copied",
      selectedMac: "The text is selected. Press ⌘C to copy it.",
      selectedWindows: "The text is selected. Press Ctrl+C to copy it.",
    },
  },
  ffmpeg: {
    status: {
      locating: "Locating FFmpeg…",
      probing: "Probing FFmpeg ({{done}}/{{total}})…",
      ready: "FFmpeg {{version}} ({{working}} of {{tested}} encoders work)",
      readyShort: "FFmpeg {{version}}",
      missing: "FFmpeg missing",
      failed: "FFmpeg probe failed",
    },
    detail: {
      program: "Program: {{path}}",
      version: "Version: {{version}}",
      raw: "{{detail}}",
      license: {
        gpl: "License: GPL",
        nonfree: "License: Non-free",
        version3: "License: Version 3 (GPL/LGPL v3)",
        none: "License: Default / unflagged",
      },
      hardware: "Hardware acceleration: {{methods}}",
      hardwareNone: "Hardware acceleration: None",
      workingEncoders: "Working encoders: {{encoders}}",
      noWorkingEncoders: "Working encoders: None",
    },
  },
  ffmpegError: {
    appDataUnavailable: "The application data directory is unavailable.",
    ffmpegPairMissing:
      "QuipClip could not find the required FFmpeg or ffprobe program.",
    ffmpegSpawnFailed: "QuipClip could not start the FFmpeg process.",
    ffmpegProcessFailed: "The FFmpeg process failed during capability probing.",
    versionParseFailed: "QuipClip could not parse the FFmpeg version output.",
    encoderListParseFailed: "QuipClip could not parse the FFmpeg encoder list.",
    cacheUnavailable: "The FFmpeg capability cache is unavailable.",
    commandExecutionFailed:
      "QuipClip could not run the FFmpeg capability probe command.",
    unknown: "An unknown error occurred while probing FFmpeg.",
  },
  // The errors of the FFmpeg download (ADR 059). The keys are the codes of
  // `FFMPEG_INSTALL_ERROR_CODES`, and `invalidResponse`.
  ffmpegInstallError: {
    unsupportedTarget: "QuipClip cannot download FFmpeg for this system.",
    busy: "Another FFmpeg download is still running. Try again in a moment.",
    // QuipClip then checks FFmpeg again by itself.
    alreadyFound: "QuipClip found an FFmpeg program, so it did not download FFmpeg.",
    appDataUnavailable: "The application data directory is unavailable.",
    workDirectoryUnavailable:
      "QuipClip could not make a temporary folder for the download.",
    networkFailed:
      "QuipClip could not connect to the download server, or the connection stopped.",
    // The detail gives the status, such as 404 for a file that the source deleted.
    httpStatus: "The download server returned an error.",
    sizeMismatch: "The downloaded file does not have the expected size.",
    hashMismatch: "The downloaded file does not have the expected checksum.",
    archiveInvalid: "The downloaded archive is damaged.",
    entryMissing: "The downloaded archive does not contain FFmpeg or ffprobe.",
    writeFailed: "QuipClip could not write the programs to the disk.",
    versionCheckFailed: "The downloaded programs did not pass the version check.",
    canceled: "You canceled the download.",
    commandExecutionFailed: "QuipClip could not run the download.",
    invalidResponse: "QuipClip received an answer that it cannot read.",
  },
  // The errors of the offer and of the download of the speech model (ADR 085). The keys are the
  // codes of `SPEECH_MODEL_INSTALL_ERROR_CODES`, and `invalidResponse`. The texts follow
  // `ffmpegInstallError`.
  speechModelInstallError: {
    unsupportedTarget: "QuipClip cannot download the model on this system.",
    // Another task holds the lock of the model, also in another copy of QuipClip (ADR 085,
    // "The model lock").
    busy: "Another task of this or another running copy of QuipClip is using the model. Try again when that task ends.",
    alreadyInstalled:
      "The model is already installed, so QuipClip did not download it.",
    appDataUnavailable: "The application data directory is unavailable.",
    workDirectoryUnavailable:
      "QuipClip could not make a temporary folder for the download.",
    networkFailed: "QuipClip could not get the file from the server.",
    // The detail gives the status, such as 404.
    httpStatus: "The download server returned an error.",
    sizeMismatch: "The downloaded file does not have the expected size.",
    hashMismatch: "The downloaded file does not have the expected checksum.",
    writeFailed: "QuipClip could not write the model to the disk.",
    canceled: "The download was canceled.",
    // The offer can also give it, before the user agreed to a download.
    commandExecutionFailed: "QuipClip could not complete the request.",
    invalidResponse: "QuipClip received an answer that it cannot read.",
  },
  // The errors of the removal of the speech model (ADR 085). The keys are the codes of
  // `SPEECH_MODEL_REMOVE_ERROR_CODES`, and `invalidResponse`.
  speechModelRemoveError: {
    unsupportedTarget: "QuipClip cannot remove the model on this system.",
    // The same text as `speechModelInstallError.busy`.
    busy: "Another task of this or another running copy of QuipClip is using the model. Try again when that task ends.",
    appDataUnavailable: "The application data directory is unavailable.",
    // The detail names the file or the step that failed.
    removeFailed: "QuipClip could not complete the removal.",
    commandExecutionFailed: "QuipClip could not run the removal.",
    invalidResponse: "QuipClip received an answer that it cannot read.",
  },
  settingsError: {
    appDataUnavailable: "The application data directory is unavailable.",
    readFailed: "QuipClip could not read the settings file.",
    permissionDenied: "QuipClip does not have permission to access the settings file.",
    writeFailed: "QuipClip could not write the settings file.",
    invalidJson: "The settings file contains invalid JSON.",
    invalidSettings: "The settings file contains invalid settings values.",
    unsafeSettingsValue: "A settings value exceeds safe limits.",
    futureSchemaVersion: "The settings file is from a newer version of QuipClip.",
    settingsUnreadable:
      "QuipClip could not read the existing settings file, so it did not overwrite the file.",
    settingsConflict:
      "Another window or another copy of QuipClip saved the settings after this copy loaded them. QuipClip did not save your change, so that it does not replace the other change. Check the settings. If your change is not there, apply it again. If the preset that you tried to save still has unsaved changes, check them before you save it again.",
    backupFailed: "QuipClip could not back up the existing settings file.",
    invalidPath: "The configured FFmpeg path is invalid.",
    commandExecutionFailed: "QuipClip could not run the settings command.",
    dialogFailed: "QuipClip could not open the file selection dialog.",
    unknown: "An unknown error occurred while processing settings.",
  },
  export: {
    // The title of the export dialog, also for an export of only the audio, and the name of its
    // progress bar.
    title: "Export",
    setup: {
      // The first line of the setup step. {{fileName}} is the name of the open file with its
      // extension, shortened in the middle when it is long. {{duration}} is the total duration
      // of the segments, as the Export tooltip shows it: "00:01:23:04" or "00:01:23.160".
      summary_one: "Export {{count}} segment from {{fileName}} · {{duration}} in total",
      summary_other:
        "Export {{count}} segments from {{fileName}} · {{duration}} in total",
      // The first line of the setup step when the export takes selected segments of more than
      // one file (ADR 067), so the line names no file. {{duration}} is as in `summary`.
      summaryNoFile_one: "Export {{count}} segment · {{duration}} in total",
      summaryNoFile_other: "Export {{count}} segments · {{duration}} in total",
      // The line under the first line when the export takes only the selected segments
      // (ADR 067). {{count}} is the number of the selected segments, and {{total}} is the number
      // of all the segments of the export.
      selectedSegments_one: "Only the selected segment: {{count}} of {{total}}",
      selectedSegments_other: "Only the selected segments: {{count}} of {{total}}",
      presetLabel: "Preset",
      qualityLabel: "Quality",
      value: "{{value}}",
      qualityCrf: "CRF {{value}}",
      qualityCq: "CQ {{value}}",
      qualityBitrate: "{{value}} kbps",
      qualityScale: "Quality scale {{value}}",
      audioBitrateLossless: "Lossless",
      // The value of the Gain row. {{value}} is the gain with one decimal place, and with its
      // sign when it is not 0, such as "0.0", "-1.0" or "+0.5".
      audioGainValue: "{{value}} dB",
      resolutionValue: "{{width}} × {{height}}",
      frameRateValue: "{{value}} fps",
      // A "Same as Source" value with the value of the open file. {{value}} of the frame rate is
      // a number such as "29.97", and {{value}} of the sample rate is a number of kHz such as
      // "48" or "44.1".
      sourceResolution: "Same as Source ({{width}} × {{height}})",
      sourceFrameRate: "Same as Source ({{value}} fps)",
      sourceSampleRate: "Same as Source ({{value}} kHz)",
      sourceChannels_one: "Same as Source ({{count}} channel)",
      sourceChannels_other: "Same as Source ({{count}} channels)",
      noSourceAudio: "The source has no audio, so the exported file has no audio.",
      // The Video group of the preset summary shows this line for audio files.
      noSourceVideo: "The source has no video, so the exported file has no video.",
      // The switch at the end of the Video heading and of the Audio heading of the preset
      // summary chooses whether the export writes that stream. `exportVideo` and
      // `exportAudio` are the accessible names of the two switches. `notExported` replaces
      // the rows of a group whose switch is off. The last switch that is on cannot be
      // turned off, and its tooltip is `keepOneStream`. When the source has no audio, the
      // audio switch is off and cannot be turned on, and its tooltip is `sourceHasNoAudio`.
      // For an audio file, the video switch is so, with `sourceHasNoVideo`.
      exportVideo: "Export video",
      exportAudio: "Export audio",
      notExported: "Not exported",
      keepOneStream: "Export at least the video or the audio",
      sourceHasNoAudio: "The source has no audio",
      // The tooltip of the locked video switch when the source has no audio.
      videoRequired: "The source has no audio, so the video is always exported",
      sourceHasNoVideo: "The source has no video",
      // The tooltip of the locked audio switch when the source has no video.
      audioRequired: "The source has no video, so the audio is always exported",
      // The label of the switch at the end of the Encoder row of the Audio group, under the
      // audio switch. It shows only for an export of one segment whose source audio the output
      // can hold. When it is on, the export copies the audio of the source as it is, and the
      // preset does not encode it.
      copyAudio: "Copy audio",
      // The tooltip of the Copy audio switch while the Adjust switch is on (ADR 061).
      copyLockedByAdjust:
        "Adjusting the gain encodes the audio, so it cannot be copied.",
      // The visible label of the switch at the end of the Gain row. When it is on, QuipClip
      // measures the audio of the export and fills the gain (ADR 061).
      adjust: "Adjust",
      // The two lines under the Gain row while Adjust is on.
      measuredLabel: "Measured",
      afterGainLabel: "After gain",
      // The values of a line. {{loudness}} is the integrated loudness and {{peak}} the true
      // peak, each with one decimal place and its sign, or "—" when there is no value.
      loudnessValues: "I {{loudness}} LUFS · TP {{peak}} dBTP",
      // While QuipClip reads the audio of the export to find its gaps, before it measures (ADR
      // 097). {{percent}} is the part of the audio that it read, as in `measuringPercent`.
      checkingAudio:
        "Checking the audio ({{percent}}). You can export when the measurement ends.",
      measuring: "Measuring the audio. You can export when the measurement ends.",
      // {{percent}} is the part of the audio that QuipClip measured, as a percent in the
      // number format of the language, such as "40%".
      measuringPercent:
        "Measuring the audio ({{percent}}). You can export when the measurement ends.",
      // {{reason}} is the message of the failure.
      measureFailed: "The audio could not be measured. {{reason}}",
      // The value of the same Encoder row while the switch is on. {{codec}} is the codec of the
      // source audio as FFmpeg names it, such as "aac" or "ac3".
      copiedAudio: "Copied from Source ({{codec}})",
      // The Container row of an export of the audio only. {{extension}} is the extension of
      // the output file, ".m4a" or ".mka", and {{format}} is the name of its format, "MP4"
      // or "MKV".
      audioOnlyContainer: "{{extension}} ({{format}})",
      // {{size}} is a number with its unit, such as "120 MB" or "1.2 GB".
      estimatedSize: "Estimated size: about {{size}}",
      estimatedSizeBelowOneKilobyte: "Estimated size: less than 1 kB",
      noPresets: "No export presets exist. Add one in Settings.",
      settingsErrorHint: "Open Settings to repair or reset the settings file.",
      // A note under the setup step of an export that joins the queue (ADR 049).
      queueNote:
        "This export starts when the exports before it in the queue end. It uses the settings shown here, even if the preset changes later.",
    },
    status: {
      preparing: "Preparing export…",
      // The part of the preparation that reads the audio of the export to find its gaps (ADR 097).
      // The dialog shows the percent beside the first text. The second text is for a screen reader.
      checkingAudio: "Checking the audio…",
      checkingAudioPercent: "Checking the audio {{percent}}",
      running: "Exporting…",
      runningPercent: "Exporting {{percent}}",
      remaining: "About {{time}} left",
      frames: "Frame {{frame}} of {{expectedFrames}}",
      speed: "{{speed}}×",
      publishing: "Finishing…",
      canceled: "The export was stopped.",
      canceling: "Stopping…",
      cancelingNote:
        "If the export is already finishing, it can still save the output file.",
      cancelingNotePublishing:
        "The export is already finishing. It will still save the output file.",
      stopUnavailable: "The export is finishing. You cannot stop it now.",
      // A Stop request that failed while the export continues (ADR 025).
      stopFailed: "QuipClip could not stop the export. The export continues.",
    },
    // The readout of an active run in the dialog. `<num>` wraps the frame number, which the
    // dialog shows in a slot as wide as the total, so the line does not move as it counts.
    // Each combination of the frame count and the speed is one sentence (ADR 011).
    progress: {
      framesAndSpeed: "Frame <num>{{frame}}</num> of {{expectedFrames}} · {{speed}}×",
      frames: "Frame <num>{{frame}}</num> of {{expectedFrames}}",
      frameCountAndSpeed: "Frame {{frame}} · {{speed}}×",
      frameCount: "Frame {{frame}}",
      elapsed: "Elapsed {{time}}",
    },
    finished: {
      title: "Export finished",
      folder: "In {{folder}}",
      folderAndElapsed: "In {{folder}} · Took {{elapsed}}",
    },
    // The title of the export dialog while it asks for a confirmation, because the source file
    // on disk changed after it was opened. The dialog shows `exportError.sourceRevisionChanged`
    // below the title, and the buttons Re-import, Cancel, and Export Anyway.
    sourceChanged: {
      title: "Export the changed file?",
    },
    action: {
      chooseDestination: "Export…",
      // The label of chooseDestination while another export runs or waits. The new export
      // then joins the queue (ADR 049).
      addToQueue: "Add to Queue…",
      exportAnyway: "Export Anyway",
      reimport: "Re-import…",
      runInBackground: "Run in Background",
      stop: "Stop Export",
      stopConfirm: "Confirm Stop",
      hide: "Hide (export continues)",
      // The button of the finished export, the same on both platforms. It shows the file in
      // the file manager. Its tooltip is `revealMac` on macOS and `revealWindows` on
      // Windows. The icon button of the status bar uses those two as its name.
      showFile: "Show File",
      revealMac: "Show in Finder",
      revealWindows: "Show in File Explorer",
      done: "Done",
      openSettings: "Open Settings…",
      // Under the preset select of the setup step. Opens the Presets tab of Settings.
      managePresets: "Manage Presets…",
      back: "Back",
    },
    details: {
      show: "Show Details",
      hide: "Hide Details",
    },
    // The list of the runs of a batch in the run view of the dialog (ADR 049). It shows only
    // when the batch has more than one run. Each row shows one of the `status` labels. A
    // waiting row has a Remove button, and `removeNamed` is its accessible name. {{name}} is
    // the file name of the run, such as "clip.mp4".
    queue: {
      heading: "Queue",
      status: {
        waiting: "Waiting",
        current: "Exporting",
        finished: "Finished",
        failed: "Failed",
        canceled: "Stopped",
      },
      remove: "Remove",
      removeNamed: "Remove {{name}} from the queue",
    },
  },
  exportOutputError: {
    outputUnknown: "QuipClip has no record of the file from this export.",
    outputMissing:
      "The exported file is not in its saved location. It may have been moved, renamed, or deleted.",
    revealFailed: "The system could not show the file.",
    unknown: "QuipClip could not show the exported file.",
  },
  exportError: {
    appDataUnavailable: "The application data directory is unavailable.",
    invalidPreset: "The selected export preset has a setting that is not valid.",
    invalidAudioGain: "The gain set for this export is not valid.",
    presetNotFound: "The selected export preset was not found.",
    outputAlreadyQueued:
      "Another export that runs or waits writes to this file. Choose another name or folder.",
    ffmpegPairMissing:
      "QuipClip could not find the required FFmpeg or ffprobe program.",
    ffprobeSpawnFailed: "QuipClip could not start the ffprobe process.",
    ffprobeProcessFailed: "ffprobe could not examine the media file.",
    ffprobeParseFailed: "QuipClip could not parse the ffprobe output.",
    ffprobeTimedOut:
      "ffprobe did not answer in time. The file might be on a drive or a share that stopped responding.",
    preparationTimedOut:
      "QuipClip could not prepare the export in time. A drive or a network share might not be answering.",
    noSegments: "No segments are marked for export.",
    // An export of selected segments, after one of the segments changed (ADR 067).
    selectedSegmentsChanged:
      "The selected segments changed, so nothing was exported. Select the segments again.",
    tooManySegments: "Too many segments are marked for export.",
    // {{limit}} is the largest number of parts that one export joins. A segment that crosses
    // the end of a clip gives one part for each clip.
    tooManySegmentsLimit:
      "Too many segments are marked for export. One export joins at most {{limit}} parts. Export the segments in two or more exports.",
    invalidSources: "The export request does not match its source files.",
    invalidSegmentCount: "The export request gives a wrong number of segments.",
    invalidSegment: "One or more export segments have invalid In or Out points.",
    sourcePathInvalid: "The source file path is invalid.",
    sourceNotFound: "The source file was not found.",
    sourceNotFile: "The selected source path is not a regular file.",
    sourceRevisionMismatch:
      "The source file on disk changed after it was opened, so the export stopped. The marked segments may no longer name the same parts of the file.",
    // ADR 070: the audio track that the user chose in the Audio Track menu of a clip.
    audioStreamChanged:
      "The audio track that you chose for a source file is not in the file now, or it changed after the file was opened. So the export stopped. Re-import the file. If the menu of its clip then has Audio Track, choose the audio track again.",
    // ADR 109: a file with only audio replaced a video file at the same path, or the other way round. A file
    // with another name is always a new source. With the old name, it can count as the old one (ADR 052).
    sourceKindChanged:
      "A source file changed on disk after you opened it. It changed from video to audio only, or from audio only to video. So the export stopped. A project cannot have both kinds of files. Put the original file back. To use the new file, give it another name. Then choose Clear Timeline, and import the file.",
    outputPathInvalid: "The export destination path is invalid.",
    outputDirectoryMissing: "The export destination folder does not exist.",
    outputEqualsSource: "The export destination cannot be the same as the source file.",
    outputNotWritable: "QuipClip cannot write to the destination folder.",
    outputReadOnly:
      "The destination file is read-only. Unlock it, or export to a different file name.",
    sourceFrameRateUnknown:
      "QuipClip could not determine the frame rate of the source video.",
    sourceAudioRateUnknown:
      "QuipClip could not determine the sample rate of the source audio, so it cannot cut the audio exactly.",
    // The files have no audio track, or the audio tracks that the export uses have no audio.
    sourceHasNoAudio:
      "The marked segments have no audio, so QuipClip cannot export the audio.",
    // The export cuts each long gap of the audio that starts at an In point, and at most
    // MAX_AUDIO_CUTS other long gaps (the Rust export module). Rust gives the code when those cuts
    // are not enough.
    audioGapTooLong:
      "The marked segments have too many long gaps in the source audio. Remove or shorten some segments. If the source has video, you can also export only the video.",
    encoderUnavailable: "The required encoder is not available on this system.",
    ffmpegSpawnFailed: "QuipClip could not start the FFmpeg process.",
    ffmpegProcessFailed: "FFmpeg failed during the export.",
    frameCountMismatch:
      "The frame count of the exported video was incorrect, so QuipClip did not save the output file.",
    audioDurationMismatch:
      "The duration of the exported audio was incorrect, so QuipClip did not save the output file.",
    outputStreamsMismatch:
      "The exported file did not contain the expected streams, so QuipClip did not save the output file.",
    outputRenameFailed:
      "QuipClip could not save the finished file to the destination path.",
    canceled: "The export was stopped.",
    commandExecutionFailed: "QuipClip could not run the export command.",
    exportQueueClosed: "QuipClip is quitting, so it did not start the export.",
    workDirectoryUnavailable:
      "QuipClip could not create the work folder of the export in the application cache folder.",
    graphFileUnsupported:
      "This FFmpeg build cannot read a filter graph from a file. Install another FFmpeg build.",
    // The audio changes its sample rate, its channels or its sample format inside the source file.
    // 7.1 is the first FFmpeg that can run the filters that such audio needs (ADR 098).
    audioFormatChangeUnsupported:
      "The format of the audio changes in or near the marked segments. To export such audio, QuipClip needs FFmpeg 7.1 or later. Update FFmpeg in Settings. If the source has video, you can also export only the video.",
    // The pixel format, the colors or the size of the pictures change inside a video file, and the source has
    // a rotation or another size there. FFmpeg 7.0, 7.1 and 8.0 can then wait for ever for a segment
    // (ADR 102). An export of one segment in one clip does not have this fault.
    pictureFormatChangeUnsupported:
      "The format or the size of the pictures changes in a source video. This FFmpeg version could wait forever when it joins the marked segments, so QuipClip did not start the export. Try to export the segments one by one. If a segment is over several clips, mark a segment in each clip instead.",
    piecesOutOfOrder: "The segments are too far out of the order of their source.",
    // {{limit}} is the largest number of groups of parts that one export reads. In a group, each
    // part comes after the part before it in the same source file.
    piecesOutOfOrderLimit:
      "The segments are too far out of the order of their source. One export can read at most {{limit}} groups of parts that follow the order of their source. Put the segments closer to the order of their source, or export them in two or more exports.",
    tooManySources: "This export uses too many source files.",
    // {{limit}} is the largest number of source files that one export uses.
    tooManySourcesLimit:
      "This export uses too many source files. One export can use at most {{limit}} source files. Export the segments in two or more exports.",
    dialogFailed: "QuipClip could not open the export save dialog.",
    sourceRevisionChanged:
      "The source file on disk changed after it was opened. The marked segments may no longer name the same parts of the file.",
    unknown: "An unknown error occurred during export.",
  },
  // The failures of the measurement of the audio of an export that are not failures of the
  // export preparation (ADR 061). A failure of the preparation shows its message under
  // `exportError`.
  loudnessError: {
    spawnFailed:
      "QuipClip could not start FFmpeg, or a thread that reads the output of FFmpeg, to measure the audio.",
    readFailed: "QuipClip could not read the audio that FFmpeg wrote.",
    decodeFailed: "The FFmpeg process that decodes the audio did not end correctly.",
    invalidAudio:
      "The audio that FFmpeg wrote is not in a form that QuipClip can measure.",
    audioShort: "FFmpeg wrote less audio than the export holds.",
    invalidRequest: "The request of the measurement is not valid.",
    busy: "Another measurement is still running.",
    superseded: "The window loaded again before the measurement started.",
    closed: "QuipClip is closing.",
    invalidResponse: "The measurement sent an answer that QuipClip cannot read.",
    // The command did not reach Rust, Rust could not start the thread of the measurement, or
    // that thread stopped with an internal fault.
    commandExecutionFailed: "QuipClip could not run the measurement of the audio.",
    preparationTimedOut:
      "QuipClip could not prepare the measurement in time. A drive or a network share might not be answering.",
    // ADR 070: the audio track that the user chose in the Audio Track menu of a clip.
    audioStreamChanged:
      "The audio track that you chose for a source file is not in the file now, or it changed after the file was opened. Re-import the file. If the menu of its clip then has Audio Track, choose the audio track again.",
    // ADR 109. The recognition of speech and the export of subtitles show this text too.
    sourceKindChanged:
      "A source file changed on disk after you opened it. It changed from video to audio only, or from audio only to video. A project cannot have both kinds of files. Put the original file back. To use the new file, give it another name. Then choose Clear Timeline, and import the file.",
  },
  // The failures of Export Frame (ADR 069), in the notice of the preview. The image is one PNG
  // file of the frame that Mark In would mark at the playhead.
  frameExportError: {
    frameExportRunning: "Another frame is being exported. Try again when it ends.",
    appDataUnavailable: "The application data directory is unavailable.",
    workDirectoryUnavailable:
      "QuipClip could not create a work folder in the application cache folder.",
    outputNotPng: "The file name of the image must end in .png.",
    outputPathInvalid: "The path of the image is invalid.",
    outputDirectoryMissing: "The destination folder does not exist.",
    outputReadOnly:
      "The image file is read-only. Unlock it, or save the frame with a different file name.",
    outputEqualsSource:
      "The image cannot replace a source file that is open in QuipClip.",
    sourceNotFound: "The source video file was not found.",
    sourceRevisionMismatch:
      "The video file on disk changed after it was opened, so QuipClip did not export the frame.",
    ffmpegPairMissing:
      "QuipClip could not find the required FFmpeg or ffprobe program.",
    sourceProbeFailed: "ffprobe could not examine the source video file.",
    positionInvalid:
      "QuipClip could not find the position of the frame in the source video.",
    flvInputUnavailable:
      "QuipClip cannot read this FLV file from the position of the frame. It does not read the whole file, so it did not export the frame.",
    outputNotWritable: "QuipClip cannot write to the destination folder.",
    ffmpegSpawnFailed: "QuipClip could not start the FFmpeg process.",
    ffmpegProcessFailed: "FFmpeg failed while it exported the frame.",
    // 60 is FRAME_FFMPEG_LIMIT of the Rust module of Export Frame.
    ffmpegTimedOut: "FFmpeg did not export the frame within 60 seconds.",
    noFrame: "The source video has no frame at or after this position.",
    imageCheckFailed:
      "The image that FFmpeg wrote was not correct, so QuipClip did not save it.",
    outputRenameFailed: "QuipClip could not save the image to the destination path.",
    // A step before FFmpeg did not end within the time limit of the preparation of an export.
    preparationTimedOut:
      "QuipClip could not prepare the export of the frame in time. A drive or a network share might not be answering.",
    canceled: "The export of the frame was stopped.",
    commandFailed: "QuipClip could not run the command that exports the frame.",
    dialogFailed: "QuipClip could not open the save dialog.",
    invalidResponse:
      "The export of the frame gave a result that QuipClip does not recognize.",
    unknown: "An unknown error occurred while QuipClip exported the frame.",
  },
  // The dialog of a save of the project that failed (ADR 072). The keys below `title` are the
  // kinds of `ProjectSaveError`, and `clipExtentUnknown` is the one problem of the document that
  // has its own message. The keys of `write` are the codes of `ProjectCommandError` of the
  // command that writes the file. The diagnostic text of the system shows in the details of the
  // dialog, untranslated. `details.show` and `details.hide` label its disclosure. They match
  // `export.details`.
  projectSaveError: {
    title: "QuipClip could not save the project",
    details: {
      show: "Show Details",
      hide: "Hide Details",
    },
    noClip: "The timeline has no clip, so there is nothing to save.",
    dialogFailed: "QuipClip could not open the save dialog.",
    invalidName: "The name of a project file must end in .qcproj.",
    missingSource:
      "QuipClip has no information about a source file of the timeline, so it did not save the project.",
    documentRefused:
      "A project file cannot hold the timeline in its current form, so QuipClip did not save the project.",
    // {{fileName}} is the name of the video file, such as "clip.mp4". The file gave no length,
    // and a project file does not keep the length that the preview found, so it holds such a
    // video only when it is alone on the timeline (ADR 052). An audio file always has a length
    // (ADR 109).
    clipExtentUnknown:
      "QuipClip could not read the length of “{{fileName}}” from the file. A project file can hold such a video only when it is alone on the timeline, so QuipClip did not save the project.",
    write: {
      invalidPath: "The path of the project file is invalid.",
      pathNotFound: "The destination folder does not exist.",
      pathNotFile: "The selected path is not a regular file.",
      pathNotUnicode:
        "The path of the project file contains invalid Unicode characters.",
      permissionDenied: "QuipClip does not have permission to write the project file.",
      readFailed: "QuipClip could not read the project file.",
      writeFailed: "QuipClip could not write the project file.",
      invalidJson:
        "QuipClip could not write the project in the format of a project file.",
      invalidProject:
        "The project has a value that a project file cannot hold, so QuipClip did not save it.",
      unsafeProjectValue: "A value of the project exceeds safe limits.",
      futureSchemaVersion:
        "The project file format is not one that this version of QuipClip writes.",
      // 32 MiB is PROJECT_FILE_MAX_BYTES of the Rust project module.
      tooLarge:
        "The project file would be larger than 32 MiB, so QuipClip did not save it.",
      commandExecutionFailed:
        "QuipClip could not run the command that saves the project.",
      unknown: "An unknown error occurred while QuipClip saved the project.",
    },
  },
  // The project dialog of the open of a project file (ADR 072). It shows the read of the file,
  // the check of each source file, the list of the source files to locate, and the error of an
  // open that failed. {{name}} is the name of a file, such as "interview.qcproj" or "clip.mp4".
  // {{current}} counts the checked files from 1 to {{total}}. {{path}} is the full path of a
  // file. `checkingAgain` is the last check before the open, which reads each file again.
  // `details.show` and `details.hide` label the disclosure of the diagnostic text of the system,
  // which shows untranslated. They match `export.details`.
  projectOpen: {
    title: "Open Project",
    failedTitle: "QuipClip could not open the project",
    // The same dialog for the restore of an autosave (ADR 089). The restore reads the autosave,
    // not the project file. `restoreLoading` also shows while "Continue Autosave" reads the
    // autosave of a project file that the dialog already read.
    restoreTitle: "Restore Project",
    restoreFailedTitle: "QuipClip could not restore the project",
    restoreLoading: "Reading the autosave…",
    // The question when the project file has an autosave that is not saved and that a session
    // wrote after it opened or saved this version of the file (ADR 089). The autosave can have
    // the same content as the file, as after a change that the user reverted, so the message says
    // "can have". {{name}} is the name of the project file. {{time}} is the date and the time of
    // the autosave, in the format of the language. "Continue Autosave" opens the work of the
    // autosave with the project file. "Open Saved File" opens the file and removes the autosave.
    autosave: {
      title: "Continue the autosave?",
      message:
        "“{{name}}” has an autosave from {{time}} that can have changes that are not in the file.",
      continue: "Continue Autosave",
      openSaved: "Open Saved File",
    },
    loading: "Opening “{{name}}”…",
    loadingNoName: "Opening the project…",
    checking: "Checking file {{current}} of {{total}}: “{{name}}”",
    checkingAgain: "Checking file {{current}} of {{total}} again: “{{name}}”",
    // The line above the list: `locateIntro` while one or more rows are not found, and
    // `locateIntroAllFound` when each row is found.
    locateIntro:
      "QuipClip did not find some source files of the project, or cannot use them. Locate each file, then click Open.",
    locateIntroAllFound: "Each source file of the project is found. Click Open.",
    locate: "Locate…",
    open: "Open",
    details: {
      show: "Show Details",
      hide: "Hide Details",
    },
    // One row of the list. `documentPath` is the path that the project file has. `foundAt` shows
    // when the file is at another path. `locateLabel` is the accessible name of "Locate…".
    row: {
      documentPath: "Saved path: {{path}}",
      found: "Found",
      foundAt: "Found at {{path}}",
      locateLabel: "Locate “{{name}}”…",
    },
    // Why a row has no file. `unusable` is the first line when the file cannot be used. The
    // second line is then the message of its import error (`mediaError`) or one line of `fact`:
    // the fact of the file that does not agree with the project. These facts are those of the video
    // stream, or of the audio stream of an audio file (ADR 109). The project is the project file,
    // or the document of an autosave for Continue Autosave and the restore (ADR 089).
    reason: {
      absent: "The file was not found.",
      changed:
        "This is not the file that the project saved. The file changed, or it is another file.",
      unusable: "QuipClip cannot use the file.",
      fact: {
        videoStreamIndex:
          "The stream that the project uses has another index in the file.",
        videoTimeBase: "The file has another time base than the project says.",
        videoStartPts: "The file starts at another time than the project says.",
        videoEndPts: "The file ends at another time than the project says.",
        audioStream: "The file does not have the audio track that the project uses.",
      },
    },
    // The errors of an open. The keys of `load` are the codes of `ProjectCommandError` of the
    // command that reads the project file that have no fitting message in
    // `projectSaveError.write`. `document` holds the problems of the project file before the
    // check of its source files. `sequence` holds the problems of the timeline that the source
    // files give as they read now: a new read can give another length than the project has, and
    // only a read gives the kinds of the files (`mixedSourceKinds`, ADR 109).
    // `entriesDiffer` and `sequence` also show for the document of an autosave (ADR 089), so they
    // say "the project" and not "the project file".
    error: {
      load: {
        pathNotFound: "The project file was not found.",
        permissionDenied: "QuipClip does not have permission to read the project file.",
        invalidJson: "The file is not a QuipClip project file, or it is damaged.",
        invalidProject:
          "The project file has a value that QuipClip does not accept, so QuipClip did not open it.",
        futureSchemaVersion:
          "A newer version of QuipClip saved this project file, so this version cannot open it.",
        // 32 MiB is PROJECT_FILE_MAX_BYTES of the Rust project module.
        tooLarge:
          "The project file is larger than 32 MiB, so QuipClip did not open it.",
        commandExecutionFailed:
          "QuipClip could not run the command that opens the project.",
        unknown: "An unknown error occurred while QuipClip opened the project.",
      },
      document: {
        duplicateSource:
          "The project file names two source files with the same identifier.",
        duplicateClip:
          "The project file has two clips on the timeline with the same identifier.",
        unknownSource:
          "A clip on the timeline of the project file names a file that the project file does not list.",
        clipExtentUnknown:
          "The project file has a clip with no length next to another clip, so QuipClip cannot place the clips on the timeline.",
        layoutFailed:
          "QuipClip cannot place the clips of the project file on one timeline.",
        duplicateSegment: "The project file has two segments with the same identifier.",
        invalidSegmentName:
          "The project file has a segment name that QuipClip does not accept.",
        invalidSegment:
          "The project file has a segment that breaks the rules of the timeline.",
      },
      sequence: {
        // The files of the project are of both kinds (ADR 109).
        mixedSourceKinds:
          "The project has videos and files with only audio. QuipClip cannot open a project that has both.",
        clipExtentUnknown:
          "QuipClip cannot read the length of a source file of the project now, so it cannot place the clips on the timeline.",
        layoutFailed:
          "QuipClip cannot place the source files of the project on one timeline as they read now.",
        invalidSegment:
          "A segment of the project does not fit the source files as they read now.",
      },
      entriesDiffer:
        "The project lists the same source file two times with different information, so QuipClip did not open it.",
      // The errors of the read of an autosave (ADR 089): the restore of an entry, and Continue
      // Autosave of the open of a project file. The other codes of that read use the messages of
      // `load`. `notOwner`: another QuipClip process owns the autosaves, or the data folder of
      // QuipClip is not known. `staleSession`: the autosave of this window ended, as after a
      // reload of the window.
      autosave: {
        notFound: "QuipClip did not find the autosave.",
        readFailed: "QuipClip could not read the autosave.",
        renameFailed: "QuipClip could not rename a file in its autosave folder.",
        invalidFile:
          "The autosave is damaged, or it has a value that QuipClip does not accept.",
        unsupportedVersion:
          "The autosave has no version, or it has a version that this version of QuipClip does not read.",
        notOwner:
          "Another QuipClip process uses the autosaves, or QuipClip cannot find its data folder.",
        staleSession:
          "The autosave session of this window ended, so QuipClip cannot read the autosave.",
      },
    },
  },
  // The match prompt (ADR 089): after the import of files into an empty timeline, it lists the
  // autosaves that use one or more of those files, the newest first. An autosave can use other
  // files too. Each row has the name of the project file of the autosave or `noFile`, then
  // `savedAt` and `segments`. {{time}} is the date and the time of the autosave, in the format of
  // the language. `list` is the accessible name of the list. "Continue" opens the selected work.
  // "Not Now" closes the prompt and keeps each autosave.
  matchPrompt: {
    title: "Continue earlier work?",
    intro:
      "The autosaved work below uses one or more of the files that you imported. Select the work to continue.",
    list: "Autosaves",
    noFile: "Project with no file",
    savedAt: "Autosaved: {{time}}",
    segments_one: "{{count}} segment",
    segments_other: "{{count}} segments",
    continue: "Continue",
    notNow: "Not Now",
  },
  // The Autosaves dialog (ADR 089). The item "Autosaves…" of the File menu opens it. It lists the
  // autosaves of QuipClip, the newest first, but not the autosave of the open project. `title` is
  // also the accessible name of the list. The line under the title is one of these messages:
  // `intro` while the list has rows, `empty` when no autosave is left to restore, `loading` while
  // QuipClip reads the autosaves, and `unavailable` when another QuipClip process uses the
  // autosaves or when the read failed. `incomplete` is a line under the list when QuipClip read
  // only some autosaves. Each row has the name of the project file of the autosave or `noFile`,
  // then `savedAt`, `segments` and `sources`. {{time}} is the date and the time of the autosave,
  // in the format of the language. In `sources`, {{count}} is the number of source files, and
  // {{names}} is the list of their names in the list format of the language, such as "a.mp4,
  // b.mp4, and c.mp4". A row with no source file has no `sources` line. "Restore" closes the
  // dialog and restores the selected work. "Delete" asks with `deleteConfirm` first.
  autosaves: {
    title: "Autosaves",
    intro:
      "QuipClip keeps the latest work of each recent project. Select the work to restore.",
    loading: "Reading the autosaves…",
    empty: "There is no autosave to restore.",
    unavailable: "The autosaves are not available now.",
    incomplete: "QuipClip could not read some autosaves.",
    noFile: "Project with no file",
    savedAt: "Autosaved: {{time}}",
    segments_one: "{{count}} segment",
    segments_other: "{{count}} segments",
    sources_one: "{{count}} file: {{names}}",
    sources_other: "{{count}} files: {{names}}",
    restore: "Restore",
    delete: "Delete",
    // The confirm of Delete. Cancel has the default focus. {{name}} is the name of the project
    // file of the autosave, such as "interview.qcproj". `noFile` is for a project with no file;
    // "its autosave" is the autosave of that project. {{time}} is the date and the time of the
    // autosave, in the format of the language.
    deleteConfirm: {
      title: "Delete the autosave?",
      file: "QuipClip will delete the autosave of “{{name}}” from {{time}}. You cannot undo this.",
      noFile:
        "This project has no file. QuipClip will delete its autosave from {{time}}. You cannot undo this.",
      confirm: "Delete",
    },
  },
  // The Recognize Speech dialog (ADR 085, ADR 091). It recognizes the speech in the effective audio
  // track of one whole clip (ADR 070). Another audio track of the file can be longer than the clip.
  // The engine names are `settings.speech.engine`.
  speechRecognition: {
    title: "Recognize Speech",
    description:
      "QuipClip recognizes the speech on the current audio track, from the start to the end of the clip.",
    // For a recognition that runs or finished. It read the track of its start, and the user can choose
    // another track during the recognition (ADR 110).
    jobDescription:
      "QuipClip recognizes the speech from the start to the end of the clip, on the audio track that was selected at the start of the recognition.",
    // The labels of the four lines of the dialog: the name of the file, the engine, the duration of
    // the file, and the language list.
    video: "File",
    engine: "Engine",
    duration: "Duration",
    language: "Language",
    languages: {
      zh: "Chinese",
      en: "English",
      ja: "Japanese",
    },
    // Under the language list, when the last reported state of the engines marks the speech
    // assets of the selected language as not installed. That state can be old, so the note
    // says what macOS does if the assets are still missing.
    downloadNote:
      "If the speech assets of this language are still missing, macOS downloads them first. This can take some time.",
    // When the file has a result. {{count}} is the number of the subtitles of that result. It is 0
    // when a recognition found none, and when the user deleted all of them (ADR 095).
    replaceNote_zero:
      "This file has a result with no subtitles. A new recognition replaces it.",
    replaceNote_one:
      "This file already has {{count}} subtitle. A new recognition replaces it.",
    replaceNote_other:
      "This file already has {{count}} subtitles. A new recognition replaces them.",
    // After `replaceNote`, when one of these subtitles or more has a change of the user that no
    // exported file has.
    replaceChangesNote: "The current subtitles have changes that you did not export.",
    recognize: "Recognize",
    // It closes the dialog, and the recognition continues (ADR 110). It matches
    // `export.action.runInBackground`.
    runInBackground: "Run in Background",
    // The accessible name of the close button of the dialog while a recognition runs.
    hide: "Hide (recognition continues)",
    // It closes the dialog after a recognition that finished.
    done: "Done",
    // Under the progress bar while QuipClip reads the whole video once and keeps a copy of its audio
    // until the recognition ends (ADR 112). {{percent}} is as in `checkingAudio`.
    readingAudio: "Reading the audio ({{percent}})…",
    // Under the progress bar while QuipClip reads the audio of the video to find its gaps, before
    // the recognition starts (ADR 097). {{percent}} is a percent in the number format of the
    // language, such as "40%".
    checkingAudio: "Checking the audio ({{percent}})…",
    // Under the progress bar before the first progress message of the recognition, while
    // `readingAudio` and `checkingAudio` do not show.
    starting: "Starting the recognition…",
    // Under the progress bar. {{done}} and {{total}} are durations of the audio, such as "1:05"
    // and "12:30".
    progress: "Recognized {{done}} of {{total}}",
    // The accessible name of the progress bar.
    progressLabel: "Recognition progress",
    // {{count}} is the number of the subtitles, which are the cues of the result. It can be 0.
    finished_one: "The recognition finished with {{count}} subtitle.",
    finished_other: "The recognition finished with {{count}} subtitles.",
    // Under the engine and the language after Cancel, until the recognition ends.
    canceling: "Canceling the recognition…",
    // The open of a project file, the restore of an autosave or Clear Timeline came while the
    // recognition ran, and it stopped the recognition (ADR 110).
    discarded:
      "The timeline was replaced or cleared, so QuipClip stopped the recognition and kept no result.",
    // An Undo or a Redo during the recognition brought back subtitles with changes that no exported
    // file has, and the dialog did not say that the recognition replaces them (ADR 110).
    discardedForChanges:
      "Undo or Redo brought back subtitle changes that you did not export. QuipClip stopped the recognition, so it does not replace them.",
    // The first line of a failure. A message of `speechRecognitionError` or of the export
    // follows.
    failed: "The recognition did not finish.",
    // After `speechRecognitionError.modelLoadFailed`. "Speech" is `settings.tab.speech`.
    modelLoadFailedHint:
      "You can remove the model on the Speech tab of Settings, and then download it again.",
    // Opens the Speech tab of the Settings window.
    openSettings: "Open Speech Settings…",
    // After a recognition that finished. It opens the Save Subtitles dialog, as the item
    // `titleBar.menu.saveSubtitles` does.
    saveSubtitles: "Save Subtitles…",
    // They match `export.details`.
    details: {
      show: "Show Details",
      hide: "Hide Details",
    },
    // Why the dialog offers no Recognize. With no engine on macOS, the dialog shows
    // `settings.speech.noEngine`.
    block: {
      // The user removed the clips of the file while its recognition ran behind the editor (ADR 110).
      notOnTimeline: "This file is no longer on the timeline.",
      // The probe of the file gives no start or no end of the video.
      noLength:
        "QuipClip cannot find the length of this file, so it cannot recognize the speech.",
      // With no engine on Windows (ADR 092): Fun-ASR-Nano is the only engine there, and its model
      // is not installed, or QuipClip could not verify it. "Speech" is `settings.tab.speech`. The
      // dialog shows the button `openSettings`.
      noModel:
        "QuipClip needs the Fun-ASR-Nano model to recognize speech. Download the model on the Speech tab of Settings.",
    },
  },
  // The Save Subtitles dialog (ADR 091). It has one radio button for each form of the file. Its
  // Save button opens the save dialog of the system. A failure shows in the dialog with the texts
  // of `subtitleSaveError` or `pieceStartsError`.
  saveSubtitles: {
    title: "Save Subtitles",
    description: "QuipClip saves the subtitles as a SubRip (.srt) file.",
    // The accessible name of the group of the two radio buttons, "Edited video" and "Original
    // video".
    forms: "Subtitles to save",
    // The label of the name of the file, or of the list of the files that have subtitles.
    video: "File",
    // Under the forms, after a click on Save for the edited video, while QuipClip computes the
    // times of the marked segments in the exported video. The save dialog of the system opens
    // after it.
    preparing: "Preparing the subtitles…",
    // The form of the subtitle file that has the subtitles in the marked segments, with the times of
    // the video or the audio that an export of these segments gives: the edited version.
    editedVideo: {
      name: "Edited version",
      description:
        "Only the subtitles in the marked segments, with the times of the exported file.",
      // A note under the description. {{count}} is the number of the source files that the marked
      // segments use and that have no subtitles: the user did not recognize the speech in them,
      // the recognition found none, or the user deleted them.
      videosWithoutSubtitles_one:
        "{{count}} file in the marked segments has no subtitles.",
      videosWithoutSubtitles_other:
        "{{count}} files in the marked segments have no subtitles.",
      // Why the user cannot select this form. The reason is under the description.
      block: {
        noSegments: "No segments are marked for export.",
        // While the main window has no settings and reads the settings file.
        loadingSettings: "Reading the settings…",
        // The read of the settings file failed, and the main window has no settings.
        settingsFailed:
          "QuipClip could not read the settings file. Open Settings to repair or reset the settings file.",
        // The setup step of the export uses the active preset, or the first preset when no
        // active preset is in the library. "Export Presets" is `settings.tab.presets`.
        noPreset:
          "QuipClip has no export preset to use. QuipClip needs an export preset to compute the times of the edited version. Add a preset on the Export Presets tab of Settings.",
        // The page cannot build the request of the export from the timeline and the files.
        noScope: "QuipClip cannot compute the times of the edited version now.",
        noSubtitles: "The marked segments have no subtitles.",
      },
    },
    // The form of the subtitle file that has all subtitles of one source file, with the times of that
    // file.
    originalVideo: {
      name: "Original file",
      description: "All subtitles of the file, with the times of the original file.",
    },
  },
  // The text that tells a source file apart from another one with the same file name, in the list of
  // the Save Subtitles dialog (ADR 091). {{name}} is the file name, such as "interview.mp4", and
  // {{folder}} is the name of the folder that holds the file. {{number}} is the place of the first
  // clip of the file on the timeline, from 1. `clip` is for files whose folders also have the
  // same name. Each text must start with {{name}}. The closed list has one line: it shortens the
  // name first, and it also shortens a long rest of the text. The open list shows the whole text.
  videoLabel: {
    folder: "{{name}} ({{folder}})",
    clip: "{{name}} (clip {{number}}, {{folder}})",
  },
  // The subtitle window (ADR 091), a window of its own that lists the subtitles of the source files on
  // the timeline. It can be 280 pixels wide.
  subtitlesWindow: {
    // The title of the window, and the accessible name of the list and of the menu of a subtitle.
    title: "Subtitles",
    // The items of the menu of a subtitle. `goTo`: the main window goes to the start of that
    // subtitle. `editText` opens a field in the place of the text (ADR 095). `delete` asks no
    // question, because Undo brings the subtitle back.
    goTo: "Go to This Subtitle",
    editText: "Edit Text",
    delete: "Delete",
    // The accessible name of that field. {{time}} is the start of the subtitle on the timeline, such
    // as "00:01:05:12".
    textField: "Text of the subtitle at {{time}}",
    // The button at the right end of the bar above the list. It scrolls the list to the subtitle at the
    // playhead, which has a mark. The playhead stays. The button is disabled while the list already
    // follows the playhead. In a narrow window, it shows only its icon, and this text is its tooltip.
    goToCurrentTime: "Go to Current Time",
    // The three buttons at the left end of that bar (ADR 094, ADR 111). Recognize Speech… is also the button
    // of `guide`. It opens the dialog `speechRecognition` in the main window, or a menu with the names of
    // the files. It matches `timeline.clip.recognizeSpeech`. Import… opens the open dialog of the
    // system, or a menu with the names of the videos. Export opens the menu of `exportMenu`.
    recognize: "Recognize Speech…",
    import: "Import…",
    export: "Export",
    // The items of the menu of Export. The two forms are those of `saveSubtitles`: the edited version
    // is what an export of the marked segments gives. SRT and JSON are the formats of the file.
    exportMenu: {
      editedVideo: "Edited Version (SRT)…",
      originalVideoSrt: "Original File (SRT)…",
      originalVideoJson: "Original File (JSON)…",
    },
    // In place of the list, when the timeline has no clip.
    empty: {
      noVideo: "No clip on the timeline. Open a file first.",
    },
    // In place of the list, when no clip on the timeline has a subtitle (ADR 111). The title comes first,
    // then one of the two sentences. After `recognize`, the button Recognize Speech… follows. `noAudio`: no
    // file on the timeline has an audio track.
    guide: {
      title: "No subtitles",
      recognize:
        "Recognize the speech of a clip to make subtitles, or import a subtitle file that you have.",
      noAudio:
        "The files on the timeline have no audio, so QuipClip cannot recognize speech. You can import a subtitle file.",
    },
    // In place of the list, while no clip on the timeline has a subtitle and a recognition runs in the main
    // window (ADR 111). The first five are the steps of the recognition, as a title. The name of the file,
    // a progress bar and the button `show` follow. That button shows the dialog `speechRecognition` in the
    // main window.
    recognition: {
      starting: "Starting the recognition",
      readingAudio: "Reading the audio",
      checkingAudio: "Checking the audio",
      recognizing: "Recognizing speech",
      canceling: "Canceling the recognition",
      show: "Show Recognition",
    },
    // The question before an import replaces the subtitles of a source file. {{name}} is the name of
    // the source file in `current`, and the name of the subtitle file in `incoming`.
    replace: {
      title: "Replace the subtitles?",
      current_one: "“{{name}}” has {{count}} subtitle.",
      current_other: "“{{name}}” has {{count}} subtitles.",
      // After `current`, when one of these subtitles or more has a change of the user that no
      // exported file has.
      changes: "These subtitles have changes that you did not export.",
      incoming:
        "An import of “{{name}}” will replace the current subtitles. You cannot undo this.",
      confirm: "Replace",
    },
    // The notice under the bar when an import or an export ended well.
    notice: {
      imported_one: "Imported {{count}} subtitle.",
      imported_other: "Imported {{count}} subtitles.",
      // After `imported`. The times in a subtitle file can start before the first frame of the video,
      // or before the start of an audio file. A clip always starts there.
      leftOut_one:
        "Left out {{count}} subtitle that ends at or before the start of the clip.",
      leftOut_other:
        "Left out {{count}} subtitles that end at or before the start of the clip.",
      // {{name}} is the name of the file.
      saved: "Saved the subtitles as “{{name}}”.",
      dismiss: "Dismiss",
    },
    // The complete content of the window when the page could not read the list.
    readFailed:
      "QuipClip could not read the subtitles. Close this window and open it again.",
    // The line at the end of a list that is not complete. {{limit}} is the number of the subtitles
    // that the list shows, such as "100,000".
    truncated: "The list shows only the first {{limit}} subtitles.",
  },
  // The AI window, a small window of its own that lets AI tools on this computer connect to QuipClip
  // through a local MCP server. "AI tool" is a program such as a coding agent or a chat program, not
  // the model behind it. The window is about 556 pixels wide and 592 high at first. All the texts that
  // show while the server is off must fit in it with no scrolling, so keep them short.
  aiWindow: {
    // The title of the window. It matches `transport.action.ai`.
    title: "AI",
    // The label of the switch that starts and stops the server. The other texts are not beside this
    // switch, so they say "the server" and not "this".
    enable: "Let AI tools connect to QuipClip",
    // Below the switch while the server is off.
    hint: "QuipClip starts a server that only this computer can reach. The server stays on after you close this window, until you turn it off or quit QuipClip.",
    // What AI tools can do besides reading the project. The user selects one of `modes` before the start
    // of the server, and `readOnly` is selected again after each stop.
    access: {
      // The heading of the selector while the server is off.
      title: "AI tool access",
      // Below the heading, true for each mode. "HTTP client" is an AI tool that connects as in the
      // section `http`.
      scope:
        "For every paired or HTTP client until the server stops. QuipClip does not ask again.",
      // `label` is one of four buttons in a row, which has space for about 16 characters each. `detail`
      // is below the row and tells what the selected mode allows and its risk. Keep it short, because the
      // window is small. `readOnly.detail` names the main data, and `warning.privacy` at the end of the
      // window names all of it. `assist` allows `media`, `control`,
      // `edit`, `export` and `recognize` of `grants`, and `full` allows all of them. The folders of
      // `full` show below its detail, and `note` follows. `custom` shows a checkbox for each of `grants`.
      modes: {
        readOnly: {
          label: "Read only",
          detail:
            "AI tools can view the timeline, subtitles and waveforms. They cannot read pictures or audio, or change the project.",
        },
        assist: {
          label: "Assist editing",
          detail:
            "AI tools can read pictures and audio from entire source files, even unmarked parts, and send them to an AI provider. They can control playback, edit segments, and recognize speech in entire files on this computer. They can open the export dialog, but only you can choose the destination and start the export.",
        },
        full: {
          label: "Full workflow",
          detail:
            "AI tools can read pictures and audio from entire source files, even unmarked parts, and send them to an AI provider. They can control playback, edit segments, and recognize speech in entire files on this computer. Without your confirmation, they can browse and open files in the input folder, read your export presets, and save projects and exports in the output folder. Every client can read what any client opens. Saved projects contain the local paths of the source files.",
        },
        // The first checkboxes of `custom` are those of the mode before it, so all of them can be on.
        // {{selected}} is the number of `grants` that are on, from 0, and {{total}} is the number of all
        // `grants`. Neither one counts the read of the project. The four groups are `groups` below.
        custom: {
          label: "Custom",
          detail:
            "Custom keeps your previous choices. You selected {{selected}} of {{total}} extra permissions. Check all four groups before starting.",
        },
      },
      // The headings of the checkboxes of `custom`. Each one has two of `grants` below it: `media` and
      // `recognize`, `control` and `edit`, `files` and `save`, `export` and `render`.
      groups: {
        content: "Pictures and sound",
        editing: "Playback and editing",
        files: "Files and projects",
        export: "Export",
      },
      // `label` names a checkbox. It is also an item of the list below `active` and in the copied prompt.
      // `detail` is below the checkbox and tells the risk. The checkboxes are in two columns, and a detail
      // has space for about three lines of 40 characters.
      grants: {
        // "Mark" is to make a segment on the timeline.
        media: {
          label: "Read pictures and audio",
          detail:
            "Anywhere in the source files, even parts you did not mark. Clients can send this data to their AI provider.",
        },
        // A clip is a file on the timeline.
        control: {
          label: "Control playback",
          detail:
            "Play, pause, seek, step, and select clips and segments. This does not edit the project.",
        },
        edit: {
          label: "Edit segments",
          detail:
            "Create, change, rename, reorder and delete segments in the current project. The source files do not change.",
        },
        // The setup is the Export dialog.
        export: {
          label: "Open export setup",
          detail:
            "Open the dialog for all or selected segments. Only you can choose the settings and destination and start the export in this dialog.",
        },
        // The input and the output folder are in `folders` below. The access of each client goes on in a
        // project that one of them opens. It ends when the user opens a project, as `warning.privacy`
        // says.
        files: {
          label: "Open files and projects",
          detail:
            "List and import media in the input folder and its subfolders. Open projects there, if all their source files are there too. All clients keep their access and can read what any client opens. Unsaved work is never replaced.",
        },
        save: {
          label: "Save projects",
          detail:
            "Save the current project as a new file in the output folder. The file contains the locations of the source files on this computer.",
        },
        // The recognition runs on this computer and makes subtitles. It reads the whole source file of
        // the clip, and the clients can read each subtitle, also outside the marked segments.
        recognize: {
          label: "Recognize speech",
          detail:
            "Start speech recognition for a clip on this computer. It covers the whole source file, even outside marked segments, and can take a long time. Clients can read the subtitles of the entire file.",
        },
        // The clients do all that `export` leaves to the user. This choice works without that one. The
        // quoted text is `media.label`: an export has pictures and sound also while that choice is off.
        render: {
          label: "Run exports",
          detail:
            "List your export presets, choose settings, start and cancel exports, and save new files in the output folder without your confirmation. The files can contain pictures and sound even if “Read pictures and audio” is off.",
        },
      },
      // The last line of the choice, while the access has one of `files`, `save`, `recognize` and
      // `render`.
      note: "AI tools never replace existing files. Any job QuipClip has accepted can continue after the server stops.",
      // The heading of the list of the access while the server runs. The items are `project`, which is
      // always there, and the label of each grant that is on.
      active: "AI tools can",
      project: "Read the project",
      // Below that list.
      change: "To change this access, turn off the server first.",
    },
    // The folders that limit the access to files. A row shows below the mode of `access` while its access
    // needs the folder: `label`, then the path or `none`, then the button `choose`, which opens
    // the folder dialog of the system. `dialog` is the title of that dialog. `missing` shows at the top
    // of the window after the user tried to start the server with no folder. `unavailable` shows there
    // when QuipClip could not use a folder with a path, for example because the folder was deleted.
    // `failed` is below the row.
    folders: {
      input: {
        label: "Input folder",
        dialog: "Choose the input folder for AI tools",
        missing:
          "Choose an input folder before you turn on the server. AI tools can open files only from that folder.",
      },
      output: {
        label: "Output folder",
        dialog: "Choose the output folder for AI tools",
        missing:
          "Choose an output folder before you turn on the server. AI tools can save files only in that folder.",
      },
      none: "Not chosen. The server needs this folder to start.",
      choose: "Choose Folder…",
      unavailable:
        "QuipClip could not use a chosen folder, so the server did not start. Choose the folder again, or choose another one.",
      failed: "QuipClip could not open the folder dialog. Try again.",
    },
    // The state of the server, between the label `enable` and its switch. That row has space for about
    // ten characters in the narrowest window, so keep these texts short. Only `regenerated` and
    // `unreadable` are sentences, on a line of their own below the row. `busy` shows while the server
    // starts, stops or changes its token and the window does not know which one it is. `regenerated`
    // takes the place of `on` after the user pressed `regenerate`, until the next copy. A new token also
    // ends each paired connection.
    status: {
      loading: "Loading…",
      off: "Off",
      starting: "Starting…",
      on: "On",
      regenerated: "Token regenerated. Connect your AI tools again.",
      busy: "Applying…",
      stopping: "Stopping…",
      unreadable: "QuipClip could not read the status. It will try again.",
    },
    // Why the server does not run. Each start makes a new token and ends each connection, so the AI
    // tools must connect again after a start. `projectUnavailable`: the main window did not say
    // which project is open, mostly because it still loads, so the server did not start.
    error: {
      startFailed: "QuipClip could not start the server. Turn it on to try again.",
      projectUnavailable:
        "QuipClip could not read the project. Wait for the main window to finish loading, then try again.",
      stopped:
        "The server stopped unexpectedly. Turn it on again, then connect your AI tools again.",
    },
    // An action that failed with no known cause. `disconnect`: the end of the access of one client in
    // the list `connections`, which can still have its access. {{id}} is the text of `connections.id`,
    // such as "1a2b3c4d".
    failure: {
      enable: "QuipClip could not turn on the server. Try again.",
      disable:
        "QuipClip could not turn off the server. Try again, or quit QuipClip to stop it.",
      rotate: "QuipClip could not make a new token. Try again.",
      disconnect:
        "QuipClip could not disconnect the client with the ID ending in {{id}}. Try again, or turn off the server to disconnect all clients.",
    },
    // A copy that failed. `serverChanged`: the server started again or got a new token before the
    // copy, and the clipboard is as it was. `tokenChanged` and `codeChanged`: the clipboard has a
    // token or a pairing code that is not valid any more. `codeUnavailable` can also follow a press
    // on `pairing.refresh`. `setupUnavailable`: the configuration and `pairing.prompt` need the path of
    // QuipClip on this computer. The system did not give it, or it has a character that the prompt
    // cannot hold, such as a line break.
    copyFailure: {
      clipboard: "QuipClip could not copy to the clipboard. Try again.",
      tokenUnavailable: "QuipClip could not read the token. Try again.",
      serverChanged:
        "The server or its token changed during the copy, so nothing was copied. Try again.",
      tokenChanged:
        "The token changed during the copy, so the copied text does not work. Copy it again.",
      codeUnavailable: "QuipClip could not make a new pairing code. Try again.",
      codeChanged:
        "The pairing code stopped working during the copy, so the copied prompt does not work. Copy it again.",
      setupUnavailable:
        "QuipClip could not use its own location, so nothing was copied. Try again, or move QuipClip to a folder with a simpler name.",
    },
    // The pairing code, which shows in large letters while the server runs. The user gives it to an AI
    // tool, and the tool then has the access of `access`. A code works one time and for two minutes.
    pairing: {
      // The heading above the code.
      title: "Pairing code",
      // The line below the code. {{time}} is minutes and seconds, such as "1:05". `ended` shows when
      // there is no code: a tool used it, its time ended or a tool tried wrong codes. `loading` shows
      // for a moment while QuipClip makes a code.
      expires: "Expires in {{time}}",
      ended: "Used or expired",
      loading: "Getting a pairing code…",
      // The button beside that line. It makes a new code, and the old one stops working.
      refresh: "New Code",
      // The main button. It makes a new code and copies `prompt`.
      copyPrompt: "Copy connection prompt",
      // The text in Markdown that the user pastes into an AI tool. "I" is the user, and the text speaks
      // to the tool. The tool adds the MCP server only after the user agrees, and it never sends the
      // code to a server with another path.
      //
      // {{server}} is the name "quipclip", and {{args}} is the list ["--mcp-stdio"]. {{command}} is the
      // path of QuipClip on this computer. It brings its own backticks, because a path can contain
      // backticks too. {{code}} is a code such as "QC-K7MX-8256-3941". {{access}} is `promptReadOnly` or
      // `promptGrants`. `stdio`, `connect`, `get_project` and `connectionId` are names in the protocol
      // and stay as they are.
      prompt: [
        "Please connect to the QuipClip video editor that I am using.",
        "",
        "**MCP server configuration**",
        "",
        "- Name: `{{server}}`",
        "- Transport: `stdio`",
        "- Executable: {{command}}",
        "- Arguments: `{{args}}`",
        "",
        "Check whether this AI tool already has an MCP server configuration named `{{server}}`.",
        "",
        "- If there is none, first ask me whether you may add it. After I confirm, save the four items above to the personal MCP configuration of this AI tool, and keep all other existing configurations. Prefer the built-in MCP management of this AI tool.",
        "- If there is one and its executable path matches the path above, use the existing configuration as it is.",
        "- If there is one but its executable path is different from the path above, first ask me what to do. Until I confirm, do not change the existing configuration and do not submit the pairing code.",
        "",
        "If the QuipClip MCP tools are not loaded yet, try to reload MCP. If this AI tool must restart, tell me.",
        "",
        "**This connection**",
        "",
        "Pairing code: `{{code}}`",
        "",
        "The pairing code is only for this pairing. Do not write it to a configuration file. It works only once, for up to two minutes. When a new pairing code is made, the old one stops working immediately.",
        "",
        "Call the QuipClip MCP tool `connect` with this pairing code. If the code no longer works, ask me to copy the connection prompt again.",
        "",
        "**After you connect**",
        "",
        "Call the `get_project` tool with the `connectionId` that `connect` returned, briefly describe the current project, then wait for my next instruction.",
        "",
        "{{access}}",
      ].join("\n"),
      // The end of `prompt` when the server started with none of `access.grants`.
      promptReadOnly: "This connection is read-only.",
      // The end of `prompt` for the other servers. {{grants}} is a list of `promptGrant`, such as
      // "“Control playback” and “Edit segments”".
      promptGrants:
        "This connection also allows {{grants}}. Use these additional permissions only when I explicitly ask.",
      // {{name}} is a label of `access.grants`.
      promptGrant: "“{{name}}”",
      // The last paragraph of `prompt`, after `promptGrants`, when the access has one of `folders`. It
      // must not name a path. The sources of the current project can be in other folders, so the limit
      // is only for what the tool opens and saves.
      promptFolders:
        "You can open and save files only in the folders that I chose in QuipClip, and you cannot replace existing files.",
      // Below the button. A screen reader also says it as the description of `copyPrompt`. The access is
      // the list of `access.active`, which is above the code. The location is {{command}} of `prompt`.
      rules:
        "Each copy makes a new pairing code, and the previous one stops working. A code works once, for up to two minutes, and gives the access shown above without asking you again. The prompt also contains the location of QuipClip on this computer, which can include your user name. Share it only with an AI tool you trust.",
      // In the place of the code when the server runs but gives no codes. `http.title` names the
      // section below.
      unavailable:
        "Pairing codes are not available. Turn the server off and on again, or connect directly with the address and the token below.",
      // Only a screen reader says these, after a press on `refresh` and on `connections.disconnect`.
      done: {
        newCode: "New pairing code ready",
        disconnected: "Client disconnected",
      },
    },
    // The AI tools that used a pairing code and still have access. "Client" is such a tool.
    connections: {
      title: "Paired clients",
      // In the place of `title` when the list is empty.
      none: "No paired clients yet.",
      // In the place of the name of a client that gave none.
      unnamed: "Unnamed client",
      // Below the name of a client. {{id}} is the last 8 characters of its id, such as "1a2b3c4d".
      id: "ID ending in {{id}}",
      // Below `id`. {{time}} is the short date and time of the start of the connection.
      access: "Connected {{time}}",
      // The button of a client. `disconnecting` takes its place until the client is gone.
      disconnect: "Disconnect",
      disconnecting: "Disconnecting…",
      // Below the list. A client can give any name. `connectionId` is a name in the protocol, and an
      // AI tool can list its own ones.
      unverified:
        "Clients choose their own names, and QuipClip does not verify them. To tell clients apart, compare the ID with the connectionId in your AI tool.",
    },
    // The section for a user who does not use `pairing.copyPrompt`. It starts closed. In it, the user
    // selects one of two ways to connect: `setup.title` or `http.title`. Only a screen reader says
    // `method`, which names that choice.
    manual: {
      title: "Manual setup",
      method: "Connection method",
    },
    // The first way. stdio is the name of the transport, and it stays as it is. The AI tool starts
    // QuipClip as a bridge, a small process between the tool and the editor. `client`, `clients` and
    // `location` below show after `steps`, and `location` tells where to add the configuration. `copy`
    // copies a configuration that has the location of QuipClip on this computer and no secret.
    setup: {
      title: "stdio",
      steps:
        "The AI tool connects through a local bridge with a pairing code. Set up each tool once: add this configuration, then restart the tool. It has no token and works for every project. If you move QuipClip, copy it again.",
      copy: "Copy stdio config",
    },
    // The second way: the AI tool connects to the server itself, with no code. HTTP is the protocol.
    // `off` shows in the place of the rows below while the server is off.
    http: {
      title: "Direct HTTP",
      hint: "The AI tool connects directly to the server with a token, without a pairing code. The configuration changes each time you turn on the server.",
      off: "Turn on the server to get its address, token and configuration.",
    },
    // The rows of that section. The token is a secret text that an AI tool sends with each request, and
    // it never shows: dots stand in its place, and assistive technology reads `tokenHidden`. The
    // buttons of the first two rows show `common.diagnostic.copy` and `regenerate`. `copyAddress`,
    // `copyToken` and `regenerateToken` are their accessible names, so each one must contain the text
    // that its button shows.
    address: "Server address",
    copyAddress: "Copy Server Address",
    token: "Token",
    tokenHidden: "Hidden",
    copyToken: "Copy Token",
    regenerate: "Regenerate",
    regenerateToken: "Regenerate Token",
    // The label of the menu that selects the AI tool, and its items. All items but the last are names
    // of products. `generic` is for each other tool. JSON is the format of its configuration.
    client: "AI tool",
    clients: {
      codex: "Codex",
      claudeCode: "Claude Code",
      geminiCli: "Gemini CLI",
      cursor: "Cursor",
      vsCode: "VS Code",
      generic: "Generic JSON",
    },
    // Copies the text that the selected AI tool needs in its settings file.
    copyConfig: "Copy Configuration",
    // Where that text goes. {{file}} is a path, such as "~/.codex/config.toml". The quoted text in
    // `vsCode` is the name of a command of VS Code.
    location: {
      file: "Add the configuration to {{file}}.",
      vsCode:
        "In VS Code, run “MCP: Open User Configuration” and add the configuration there.",
      generic: "Add the configuration to the MCP settings of your AI tool.",
    },
    // The warning at the end of the window. `privacy` always shows, so the user reads it before the
    // server starts. It names all that an AI tool can read in the mode `access.modes.readOnly`. The access
    // is to the project that was open at the start of the server, and it ends when the user opens
    // another one. "Yourself" is important: a project that an AI tool opens keeps the access, as
    // `access.grants.files` says. "Prompt" is `pairing.prompt`, and the configuration is the one of the
    // HTTP section. `token` is at the end of that section, and a new token also ends the connections
    // with a code. Keep both short, because the window is small.
    warning: {
      privacy:
        "AI tools can read the timeline, media information, playback state, subtitles and waveform levels of the current project, and can send this data to their AI provider. Access is read-only unless you allow more before the server starts. If you open another project yourself, this access ends. To share that project, turn the server off and on again, then copy a new prompt. For HTTP, copy the new configuration.",
      token:
        "Do not share the configuration. Its token works until you regenerate it, turn off the server or quit QuipClip. A new token also disconnects all paired clients.",
    },
  },
  // The failures of Save Subtitles (ADR 085, ADR 011), in the Save Subtitles dialog and in the notice
  // of an export in the subtitle window (ADR 094). `title` is the first line. The keys below `details`
  // are the failure codes. The diagnostic text shows in the details of the dialog, untranslated.
  // `details.show` and `details.hide` label its disclosure. They match `export.details`.
  subtitleSaveError: {
    title: "QuipClip could not save the subtitles",
    details: {
      show: "Show Details",
      hide: "Hide Details",
    },
    unsupportedTarget: "QuipClip can save subtitles only on macOS and Windows.",
    // The request has the wrong form, or its subtitles or its file name break a rule of the
    // command, such as subtitles that overlap.
    invalidRequest: "The request to save the subtitles is not valid.",
    // One save runs at a time in the application (ADR 094). The other save is usually in the other
    // window, and its save dialog can still be open.
    busy: "QuipClip is already saving subtitles. Finish or cancel that save, and then try again.",
    // The file is read-only, or the system refused the access to the file or to its folder.
    permissionDenied:
      "QuipClip does not have permission to write the subtitle file at this place.",
    writeFailed: "QuipClip could not write the subtitle file.",
    // The command stopped before its end, or the save dialog gave an answer that is not a file
    // path.
    commandExecutionFailed:
      "QuipClip could not complete the command that saves the subtitles.",
    invalidResponse:
      "The command that saves the subtitles gave a result that QuipClip does not recognize.",
    unknown: "An unknown error occurred while QuipClip saved the subtitles.",
  },
  // The failures of an import of a subtitle file (ADR 094, ADR 011), in the notice of the subtitle
  // window. `title` is the first line, and the message of a code or of a `block` follows. The details
  // have the labels of `subtitleSaveError.details`.
  subtitleImportError: {
    title: "QuipClip could not import the subtitles",
    // The first line and the last line when the window got no clear answer, so the import can be
    // complete.
    unconfirmed: "QuipClip could not confirm the import",
    unconfirmedHint: "Look at the list before you try again.",
    unsupportedTarget: "QuipClip can import subtitles only on macOS and Windows.",
    readFailed: "QuipClip could not read the file.",
    // 64 MiB is the limit of the Rust command that reads the file.
    fileTooLarge: "The file is larger than 64 MiB.",
    // The file is not a text, or it has an encoding that QuipClip does not read.
    notText:
      "QuipClip can read a text file in UTF-8, or in UTF-16 with a byte order mark. Save the file in UTF-8 with a text editor, and then import it.",
    // A JSON file that is not a subtitle file of QuipClip, or a file with too many or too long
    // subtitles. The details say which.
    invalidFile: "QuipClip cannot use this file. Its content is not valid.",
    // The number `version` of the JSON file is above the one that this QuipClip writes.
    newerVersion:
      "The format of the file is newer than the format that this version of QuipClip can read.",
    noSubtitles: "The file has no subtitles.",
    commandExecutionFailed:
      "QuipClip could not complete the command that reads the subtitle file.",
    invalidResponse:
      "The command that reads the subtitle file gave a result that QuipClip does not recognize.",
    unknown: "An unknown error occurred while QuipClip read the subtitle file.",
    // Why the main window refused the import. The subtitles of the source file stay as they are.
    block: {
      recognitionRuns:
        "QuipClip is recognizing the speech of this file. Wait until it finishes, or cancel it.",
      noStartPts:
        "QuipClip does not know when the picture of this video starts, so it cannot place the subtitles.",
      // An import first makes the subtitles of the file fit together. A subtitle can end earlier then
      // than in the file.
      noCueLeft:
        "No subtitle is left to import. All of them end at or before the start of the clip.",
    },
  },
  // Why an import or an export for one source file is not possible any more (ADR 094). The subtitle
  // window offered it, and the timeline or the subtitles changed after that.
  subtitleVideoBlock: {
    notOnTimeline: "The file is no longer on the timeline.",
    noSubtitles: "The file has no subtitles now.",
  },
  // The failures of a request of the subtitle window to the main window (ADR 094, ADR 011), under
  // `subtitleImportError.unconfirmed`, `subtitleImportError.title` or `subtitleSaveError.title`.
  subtitleRequestError: {
    unsupportedTarget: "The subtitle window works only on macOS and Windows.",
    invalidRequest: "The request to the main window is not valid.",
    // The page of the main window loaded again, which removes all subtitles.
    superseded: "The main window started again before it answered.",
    closed: "QuipClip is closing.",
    windowUnavailable: "QuipClip could not reach the main window.",
    noAnswer: "The main window did not answer. Try again.",
    invalidResponse:
      "The main window gave an answer that this window does not recognize.",
    unknown: "An unknown error occurred during the request to the main window.",
    // The main window got the request, and its work failed.
    workFailed: "An error occurred in the main window.",
  },
  // The notice in the subtitle window when an edit or a deletion of a subtitle changed nothing
  // (ADR 095). After `title` and `unconfirmed`, the notice shows a message of `subtitleRequestError`.
  // Each other text is the complete notice.
  subtitleEditError: {
    title: "QuipClip could not change the subtitle",
    // The main window gave no answer that the window can read. The change can be there all the same.
    unconfirmed: "QuipClip could not confirm the change of the subtitle",
    // The list did not have the row at the time of the change, for example because the user removed the
    // video of the subtitle, or chose another audio track. An Undo can bring the row back, and another clip
    // of the same video can have the same subtitle. So the text says only what happened.
    gone: "QuipClip could not change the subtitle, because its row was removed from the list.",
    // The number is MAX_CUE_TEXT_CHARACTERS (`features/speech/subtitles/text.ts`).
    tooLong: "A subtitle can have at most 1,000 characters.",
    // The main window takes no change while one of its dialogs or menus is open. For a short time it
    // also takes none with no dialog, for example while it saves the project before a quit.
    busy: "The main window cannot change a subtitle now. Close any open dialog or menu there, and try again.",
    // A recognition of this audio runs, and its end would replace the change (ADR 110).
    recognitionRuns:
      "QuipClip did not change the subtitle, because it is recognizing the speech of this file, and the result will replace these subtitles. To change them, cancel the recognition, and then try again.",
  },
  // The notice in the subtitle window when the main window did not open the Recognize Speech dialog
  // (ADR 111). After `title` and `unconfirmed`, the notice shows a message of `subtitleRequestError`. Each
  // other text is the complete notice.
  subtitleRecognizeError: {
    title: "QuipClip could not open the speech recognition",
    // The main window gave no answer that the window can read. The dialog can be open all the same.
    unconfirmed: "QuipClip could not confirm that the speech recognition opened",
    // As `subtitleEditError.busy`.
    busy: "The main window cannot open the speech recognition now. Close any open dialog or menu there, and try again.",
    noAudio:
      "This file has no audio track that QuipClip can use, so it cannot recognize the speech.",
  },
  // The failures of the step before the save of the subtitles of the edited version (ADR 091,
  // ADR 011): QuipClip asks for the start of each marked segment in the export. They show under
  // `subtitleSaveError.title`. The failures with the same meaning in an export show their message
  // under `exportError`. The page makes the request itself. Some messages therefore tell of a fault
  // of the request that the user cannot correct.
  pieceStartsError: {
    // The request has the wrong form, or a setting of the export preset is not valid.
    invalidRequest: "The request for the times of the edited version is not valid.",
    // No marked segment has audio, or the audio streams of their videos are empty.
    noAudio:
      "The marked segments have no audio, so QuipClip cannot compute the times of the subtitles.",
    preparationTimedOut:
      "QuipClip could not compute the times of the edited version in time. A drive or a network share might not be answering.",
    // 256 is MAX_EXPORT_PIECES of the Rust export module (`MAX_EXPORT_PIECES` in
    // `sequenceRequest.ts`). A segment that crosses the end of a clip gives one part for each clip,
    // so one segment can give the code.
    tooManySegments:
      "The marked segments have more than 256 parts, and one export joins at most 256 parts. A segment over several clips has one part in each clip. Remove some of the segments, or make them shorter.",
    invalidSources:
      "The request for the times of the edited version does not match its source files.",
    invalidSegmentCount:
      "The request for the times of the edited version gives a wrong number of segments.",
    // Rust gives it when it cannot make the plan of the export: for example, when it cannot compute
    // the times of a segment.
    invalidSegment:
      "QuipClip could not compute the times of the marked segments in the edited version.",
    // The command did not reach its end.
    commandExecutionFailed:
      "QuipClip could not complete the command that computes the times of the edited version.",
    // 83 is MAX_EXPORT_INPUTS of the Rust export module (`inputs.rs`, copied in
    // `sequenceRequest.ts`). In a group, each part comes after the part before it in the same
    // source file. One segment over many clips of one file can give the code.
    piecesOutOfOrder:
      "The marked segments use the same part of a source file too many times, or in an order that is too different from the order of the file. One export can read at most 83 groups of parts that follow the order of their source. Remove some of the segments, or make them shorter.",
    tooManySources: "The marked segments use too many source files.",
    invalidResponse:
      "The command that computes the times of the edited version gave a result that QuipClip does not recognize.",
  },
  // The failures of a recognition of speech (ADR 085, ADR 011) that are not failures of the
  // export preparation with the same meaning. Those show their message under `exportError` or
  // `loudnessError`. A recognition reads one whole file (ADR 091), so no message names the marked
  // segments or an export preset. The page makes the request itself. Some messages therefore tell
  // of a fault of the request that the user cannot correct.
  speechRecognitionError: {
    // The refusals of the start.
    unsupportedTarget: "Speech recognition is available only on macOS and Windows.",
    invalidRequest: "The speech recognition request is not valid.",
    // Another recognition holds the one slot, or a task holds the model of Fun-ASR-Nano.
    busy: "Another recognition is running, or another task is using the model. Try again when it ends.",
    // Rust refuses a request whose timestamp is below the floor of the recognitions. Each load
    // of the page of the main window raises the floor to the time of that load, and the floor
    // never goes down (`cancel_all` of the job registry). So a request whose timestamp is
    // before the newest load gets it, for example after the clock of the system moved back.
    superseded:
      "QuipClip refused the speech recognition request because its timestamp is too early.",
    closed: "QuipClip is closing.",
    // A refusal of the start, and also a failure of the run when the engine reports that it
    // cannot run or that it does not support the language. The dialog then requests a new read
    // of the state of the engines. {{engine}} and {{language}} are the names of the engine and
    // of the language of the job. The page adds a space around a name where a Han character
    // meets a Latin letter or a digit, so the Chinese text has no space around a name.
    engineUnavailable:
      "{{engine}} is not available now, or it does not support {{language}}. QuipClip checks the engines again.",
    // The failures of the preparation of the audio.
    preparationTimedOut:
      "QuipClip could not prepare the recognition in time. A drive or a network share might not be answering.",
    // The file has another size or another modification time than at its import.
    sourceRevisionMismatch:
      "The source file on disk changed after it was opened, so QuipClip did not recognize it.",
    invalidSources: "The speech recognition request does not match its source file.",
    noSegments: "The speech recognition request gives no part of the file.",
    invalidSegmentCount:
      "The speech recognition request gives a wrong number of parts of the file.",
    // 256 is MAX_EXPORT_PIECES of the Rust export module (`MAX_EXPORT_PIECES` in
    // `sequenceRequest.ts`).
    tooManySegments:
      "The speech recognition request divides the file into more than 256 parts.",
    // Rust gives it when it cannot make the plan of the audio: for example, when it cannot compute
    // the times of the video, or when the size of the picture rounds to 0 (a sample aspect ratio
    // of 1:1000).
    invalidSegment:
      "QuipClip could not prepare the audio of this file for the speech recognition.",
    // The limit is that of `exportError.audioGapTooLong`: a cut in each long gap that starts at an
    // In point, and at most MAX_AUDIO_CUTS other cuts. The user cannot remove a part of the file
    // from the request, so the text offers no other action.
    audioGapTooLong:
      "The audio of this file has too many long gaps. So QuipClip cannot recognize this file.",
    // The limit is that of `exportError.audioFormatChangeUnsupported`.
    audioFormatChangeUnsupported:
      "The format of the audio of this file changes. To recognize such audio, QuipClip needs FFmpeg 7.1 or later. Update FFmpeg in Settings.",
    ffmpegProcessFailed: "FFmpeg failed while QuipClip prepared the recognition.",
    // The command did not reach Rust, or Rust could not run it.
    commandExecutionFailed: "QuipClip could not run the speech recognition.",
    // Rust gives it when it cannot create the work folder, and also when it cannot write a file
    // in it, such as the file of the filter graph.
    workDirectoryUnavailable:
      "QuipClip could not create the speech recognition work folder in the application cache, or could not write to it.",
    tooManySources: "The speech recognition request uses too many files.",
    // 83 is MAX_EXPORT_INPUTS of the Rust export module (`inputs.rs`, copied in
    // `sequenceRequest.ts`).
    piecesOutOfOrder:
      "The speech recognition request needs more than 83 FFmpeg inputs.",
    // The failures of the run.
    // The audio track that the user chose can have no audio while another one has some.
    noAudio:
      "QuipClip found no audio to recognize in the audio track that was selected at the start of the recognition.",
    workerStartFailed: "QuipClip could not start the speech recognition engine.",
    // Each failure of the process of the engine or of its messages that has no code of its own.
    // {{engine}} is the name of the engine of the job (see `engineUnavailable`).
    workerFailed: "QuipClip could not complete the speech recognition with {{engine}}.",
    modelLoadFailed:
      "The Fun-ASR-Nano engine could not load the model, or the model is not the model that the engine expects.",
    // Each failure of the FFmpeg process or of its audio: for example a status other than 0, an
    // output that stayed open, or audio that is too short.
    audioFailed:
      "FFmpeg failed, or QuipClip could not confirm that the audio for the speech recognition is correct.",
    // A message of the recognition or the reply of its start had the wrong shape.
    invalidResponse: "The recognition sent an answer that QuipClip cannot read.",
  },
} as const;
