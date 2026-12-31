//! What the runs of one probe can open ([`ProbeAccess`]), and their input ([`ProbeInput`]).

use std::ffi::OsStr;
use std::path::Path;

/// The formats of a source that an MCP client reads (ADR 118, ADR 121). All of them hold their media in
/// the one file. A playlist, a list of files or a numbered picture would let FFmpeg open a file that the
/// user did not import.
///
/// FFmpeg compares each name of a demuxer with this list, so `mov` also stands for `mp4` and `m4a`.
pub const ONE_FILE_FORMATS: &str =
    "mov,matroska,webm,avi,mpegts,mpeg,asf,flv,mp3,wav,w64,flac,aac,ogg,aiff,ac3,\
     eac3,caf,nut,mxf";

/// What ffprobe can open for one source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeAccess {
    /// Each format and each protocol of ffprobe. The user chose the file.
    Any,
    /// Only the file itself, in one of [`ONE_FILE_FORMATS`]. An MCP client chose the file (ADR 121).
    ///
    /// FFmpeg finds the format from the first bytes of the file, and it refuses another format before it
    /// reads the file as one. So the text of a playlist opens nothing.
    OneFile,
}

impl ProbeAccess {
    /// The options of the input. They stand in front of `-i`.
    fn options(self) -> &'static [&'static str] {
        match self {
            Self::Any => &[],
            Self::OneFile => &[
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                ONE_FILE_FORMATS,
            ],
        }
    }
}

/// The program and the source of the runs of one probe.
#[derive(Debug, Clone, Copy)]
pub(in crate::ffmpeg) struct ProbeInput<'a> {
    pub(in crate::ffmpeg) ffprobe: &'a Path,
    pub(in crate::ffmpeg) media: &'a Path,
    pub(in crate::ffmpeg) access: ProbeAccess,
}

impl<'a> ProbeInput<'a> {
    /// The source `media` with [`ProbeAccess::Any`].
    pub(in crate::ffmpeg) fn any(ffprobe: &'a Path, media: &'a Path) -> Self {
        Self {
            ffprobe,
            media,
            access: ProbeAccess::Any,
        }
    }

    /// The arguments of one run: `options`, and then the input.
    pub(in crate::ffmpeg) fn arguments(self, options: &[&'a OsStr]) -> Vec<&'a OsStr> {
        let mut arguments = options.to_vec();
        arguments.extend(self.access.options().iter().map(OsStr::new));
        arguments.extend([OsStr::new("-i"), self.media.as_os_str()]);
        arguments
    }
}
