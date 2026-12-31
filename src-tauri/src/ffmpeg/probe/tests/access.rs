//! The limit of the runs for a source that an MCP client chose (ADR 121).

use super::*;

/// The command line of each run that the import probe makes for a source with the first answer `answer`.
#[cfg(unix)]
fn runs(answer: &Value, access: ProbeAccess) -> Vec<String> {
    let script = r#"#!/bin/sh
printf '%s\n' "$*" >> "$0.log"
case "$*" in
*'packet=pts,pos'*) echo '{"packets":[{"pts":0}],"streams":[{"time_base":"1/14112000"}]}' ;;
*'frame=pts'*) echo 'pts=282240000|nb_samples=441' ;;
*'compact=p=0'*) echo 'pts=282240000|duration=368640' ;;
*) echo 'ANSWER' ;;
esac
"#;
    let (directory, program) = fake_ffprobe(&script.replace("ANSWER", &answer.to_string()));
    probe_import(&program, Path::new("/media/source"), u64::MAX, access).unwrap();
    let log = std::fs::read_to_string(directory.path.join("fake-ffprobe.log")).unwrap();
    log.lines().map(str::to_owned).collect()
}

#[cfg(unix)]
#[test]
fn each_run_for_a_client_has_the_limit_and_no_run_for_the_user_has_it() {
    let limit = format!(" -protocol_whitelist file -format_whitelist {ONE_FILE_FORMATS} -i ");
    // A video has the first run and the read of its end. An audio source has the first run and the reads
    // of its first packet, its last packets and its last frames.
    for (answer, count) in [(base_probe(), 2), (audio_source(), 4)] {
        let limited = runs(&answer, ProbeAccess::OneFile);
        assert_eq!(limited.len(), count, "{limited:?}");
        assert!(
            limited.iter().all(|run| run.contains(&limit)),
            "{limited:?}"
        );
        let without: Vec<String> = limited
            .iter()
            .map(|run| run.replace(&limit, " -i "))
            .collect();
        assert_eq!(runs(&answer, ProbeAccess::Any), without);
    }
}

#[test]
fn a_real_media_file_has_the_same_probe_with_the_limit() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let dir = crate::flv::test_support::TestDirectory::new();
    let video = "testsrc2=s=160x120:r=10:d=1";
    let sound = "anoisesrc=r=48000:d=1:a=0.5:seed=1";
    // Each file has the default encoder of its container.
    for (name, source) in [
        ("clip.mp4", video),
        ("clip.mkv", video),
        ("clip.ts", video),
        ("clip.flv", video),
        ("clip.wmv", video),
        ("sound.m4a", sound),
        ("sound.wav", sound),
        ("sound.flac", sound),
    ] {
        let path = dir.path.join(name);
        run_real_ffmpeg(&ffmpeg, &["-f", "lavfi", "-i", source], &path);
        let probe = |access| probe_import(&ffprobe, &path, u64::MAX, access).unwrap();
        assert_eq!(
            probe(ProbeAccess::OneFile),
            probe(ProbeAccess::Any),
            "{name}"
        );
    }
}

#[test]
fn a_real_list_of_files_with_the_name_of_a_video_is_refused_with_the_limit() {
    let Some((ffmpeg, ffprobe)) = real_tools() else {
        return;
    };
    let dir = crate::flv::test_support::TestDirectory::new();
    let video = ["-f", "lavfi", "-i", "testsrc2=s=160x120:r=10:d=1"];
    run_real_ffmpeg(&ffmpeg, &video, &dir.path.join("other.mkv"));
    let list = dir.path.join("list.mp4");
    std::fs::write(&list, "ffconcat version 1.0\nfile 'other.mkv'\n").unwrap();
    let playlist = dir.path.join("playlist.mp4");
    std::fs::write(
        &playlist,
        "#EXTM3U\n#EXT-X-TARGETDURATION:9\n#EXTINF:9,\nother.mkv\n#EXT-X-ENDLIST\n",
    )
    .unwrap();

    // Without the limit, ffprobe opens the file that the list names.
    let followed = probe_import(&ffprobe, &list, u64::MAX, ProbeAccess::Any).unwrap();
    assert_eq!(followed.format_names, ["concat"]);
    assert_eq!(followed.width, 160);
    for path in [&list, &playlist] {
        let refused = probe_import(&ffprobe, path, u64::MAX, ProbeAccess::OneFile);
        assert!(
            matches!(refused, Err(ProbeError::ProcessFailed { .. })),
            "{refused:?}"
        );
    }
}
