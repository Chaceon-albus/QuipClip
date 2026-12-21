//! The command line of the transcribe worker, after `--speech-worker` (ADR 085, "The workers").
//!
//! Two forms exist:
//!
//! - `--version`: write the version of the library on one line, and load no model.
//! - `--model <file> --vad <file> --language <zh|en|ja>`: recognize the audio of stdin. The three
//!   options come in any order, each one time, each with a value that is not empty.
//!
//! Each other form is refused, so a parent that passes a wrong command line learns it at once
//! rather than after a recognition of the whole audio.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// What the worker does.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command {
    Version,
    Recognize(Request),
}

/// A recognition.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request {
    /// The GGUF file of Fun-ASR-Nano.
    pub(super) model: PathBuf,
    /// The GGUF file of the Silero VAD.
    pub(super) vad: PathBuf,
    pub(super) language: Language,
}

/// The languages of a recognition with `funAsrNano` (ADR 085, "The engines").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    Chinese,
    English,
    Japanese,
}

impl Language {
    /// The language code that transcribe.cpp takes.
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Chinese => "zh",
            Self::English => "en",
            Self::Japanese => "ja",
        }
    }

    fn from_code(code: &OsStr) -> Option<Self> {
        [Self::Chinese, Self::English, Self::Japanese]
            .into_iter()
            .find(|language| code == language.code())
    }
}

/// Reads the arguments after `--speech-worker`. The error is the detail of the `failed` line.
pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let args: Vec<OsString> = args.into_iter().collect();
    match args.as_slice() {
        [] => return Err("no argument after --speech-worker".to_owned()),
        [only] if only == "--version" => return Ok(Command::Version),
        _ => {}
    }

    let mut model = None;
    let mut vad = None;
    let mut language = None;
    let mut args = args.into_iter();
    while let Some(name) = args.next() {
        let name = match name.to_str() {
            Some(name @ ("--model" | "--vad" | "--language")) => name,
            Some("--version") => return Err("--version takes no other argument".to_owned()),
            _ => return Err(format!("unknown argument {}", name.to_string_lossy())),
        };
        let value = match args.next() {
            Some(value) if !value.is_empty() => value,
            Some(_) => return Err(format!("{name} has an empty value")),
            None => return Err(format!("{name} has no value")),
        };
        let duplicate = match name {
            "--model" => model.replace(PathBuf::from(value)).is_some(),
            "--vad" => vad.replace(PathBuf::from(value)).is_some(),
            _ => {
                let code = Language::from_code(&value).ok_or_else(|| {
                    format!(
                        "the language {} is not zh, en or ja",
                        value.to_string_lossy()
                    )
                })?;
                language.replace(code).is_some()
            }
        };
        if duplicate {
            return Err(format!("{name} is given more than once"));
        }
    }

    match (model, vad, language) {
        (Some(model), Some(vad), Some(language)) => Ok(Command::Recognize(Request {
            model,
            vad,
            language,
        })),
        (None, _, _) => Err("--model is missing".to_owned()),
        (_, None, _) => Err("--vad is missing".to_owned()),
        (_, _, None) => Err("--language is missing".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    fn request(args: &[&str]) -> Request {
        match parse_strs(args) {
            Ok(Command::Recognize(request)) => request,
            other => panic!("expected a recognition, got {other:?}"),
        }
    }

    #[test]
    fn version_alone_is_the_version() {
        assert_eq!(parse_strs(&["--version"]), Ok(Command::Version));
    }

    #[test]
    fn a_recognition_takes_the_three_options_in_any_order() {
        let found = request(&[
            "--model",
            "/m/asr.gguf",
            "--vad",
            "/m/vad.gguf",
            "--language",
            "zh",
        ]);
        assert_eq!(found.model, PathBuf::from("/m/asr.gguf"));
        assert_eq!(found.vad, PathBuf::from("/m/vad.gguf"));
        assert_eq!(found.language, Language::Chinese);

        let found = request(&["--language", "ja", "--vad", "v", "--model", "m m"]);
        assert_eq!(found.model, PathBuf::from("m m"));
        assert_eq!(found.vad, PathBuf::from("v"));
        assert_eq!(found.language, Language::Japanese);
        assert_eq!(
            request(&["--language", "en", "--model", "m", "--vad", "v"]).language,
            Language::English
        );
    }

    #[test]
    fn the_language_codes_are_those_of_transcribe_cpp() {
        assert_eq!(Language::Chinese.code(), "zh");
        assert_eq!(Language::English.code(), "en");
        assert_eq!(Language::Japanese.code(), "ja");
    }

    #[test]
    fn every_other_form_is_refused() {
        let refused: &[&[&str]] = &[
            &[],
            &["--version", "--model", "m"],
            &["--model", "m", "--version"],
            &["--model", "m", "--vad", "v"],
            &["--model", "m", "--language", "zh"],
            &["--vad", "v", "--language", "zh"],
            &["--model", "m", "--vad", "v", "--language"],
            &["--model", "", "--vad", "v", "--language", "zh"],
            &["--model", "m", "--vad", "v", "--language", "de"],
            &["--model", "m", "--vad", "v", "--language", "ZH"],
            &[
                "--model",
                "m",
                "--vad",
                "v",
                "--language",
                "zh",
                "--model",
                "n",
            ],
            &["--model", "m", "--vad", "v", "--language", "zh", "extra"],
            &["--model=m", "--vad", "v", "--language", "zh"],
            &["-version"],
            &["--probe"],
        ];
        for args in refused {
            assert!(parse_strs(args).is_err(), "{args:?} was accepted");
        }
        assert_eq!(
            parse_strs(&[
                "--model",
                "m",
                "--model",
                "n",
                "--vad",
                "v",
                "--language",
                "zh"
            ]),
            Err("--model is given more than once".to_owned())
        );
        assert_eq!(
            parse_strs(&["--model", "m", "--language", "zh"]),
            Err("--vad is missing".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_is_kept_as_it_is() {
        use std::os::unix::ffi::OsStringExt;
        let model = OsString::from_vec(vec![b'/', 0xff, b'm']);
        let args = vec![
            OsString::from("--model"),
            model.clone(),
            OsString::from("--vad"),
            OsString::from("v"),
            OsString::from("--language"),
            OsString::from("en"),
        ];
        match parse(args) {
            Ok(Command::Recognize(found)) => assert_eq!(found.model, PathBuf::from(model)),
            other => panic!("expected a recognition, got {other:?}"),
        }
    }
}
