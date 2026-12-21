//! The probe line of the Apple worker (ADR 085, "The engines").
//!
//! `quipclip-speech-apple --probe` writes one line and exits with 0 (see the header of
//! `src-tauri/speech-apple/Worker.swift`):
//!
//! ```text
//! {"kind":"probe","available":true,"locales":[{"locale":"zh-CN","supported":true,"installed":true},{"locale":"en-US","supported":true,"installed":false},{"locale":"ja-JP","supported":false,"installed":false}]}
//! ```
//!
//! `available` is `SpeechTranscriber.isAvailable`. `locales` always holds the three locales of
//! ADR 085 in the order of [`LOCALES`]. A locale that is not supported is not installed.
//!
//! [`parse_probe_output`] reads the whole stdout of a probe. It accepts exactly one such line with
//! its line feed, and refuses each other output: a second line, a missing line feed, a field that
//! the line does not have, a missing or a duplicated field, a line or a locale that is a JSON
//! array and not an object, another locale or another order, and a locale that is installed and
//! not supported. A refused output is a failed probe.

use serde::de::{value::MapAccessDeserializer, Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use std::fmt;
use std::marker::PhantomData;

/// The locales of the probe line, in their order: Chinese, English and Japanese (ADR 085, "The
/// engines"). `workerLocales` of the worker holds the same list.
pub const LOCALES: [&str; 3] = ["zh-CN", "en-US", "ja-JP"];

/// The largest stdout of a probe that [`parse_probe_output`] accepts. The service reads at most
/// one byte more, so that the parse refuses a longer output. A real probe line has some 200
/// bytes.
pub const MAX_PROBE_OUTPUT: usize = 4096;

/// What the probe line says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeReport {
    /// `SpeechTranscriber.isAvailable`.
    pub available: bool,
    /// The state of each locale, in the order of [`LOCALES`].
    pub locales: [LocaleState; 3],
}

/// The state of one locale of the probe line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocaleState {
    /// `SpeechTranscriber.supportedLocale(equivalentTo:)` gives a locale.
    pub supported: bool,
    /// `SpeechTranscriber.installedLocales` holds that locale. When it is false and `supported`
    /// is true, macOS downloads the assets of the locale before a recognition.
    pub installed: bool,
}

impl ProbeReport {
    /// True when at least one locale is supported, the third condition of ADR 085.
    #[must_use]
    pub fn supports_a_locale(&self) -> bool {
        self.locales.iter().any(|locale| locale.supported)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeLine {
    kind: String,
    available: bool,
    locales: Vec<Object<LocaleLine>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocaleLine {
    locale: String,
    supported: bool,
    installed: bool,
}

/// A struct that is read from a JSON object only. The derived reader of serde also takes the
/// fields in their order as a JSON array (`["probe",true,[...]]`), as
/// `crate::project::SourceFingerprint` notes, and the worker never writes one.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ObjectOnly<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectOnly<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        deserializer.deserialize_map(ObjectOnly(PhantomData))
    }
}

/// Reads the whole stdout of a probe. The error says why the output is not one probe line.
pub fn parse_probe_output(bytes: &[u8]) -> Result<ProbeReport, String> {
    if bytes.len() > MAX_PROBE_OUTPUT {
        return Err(format!(
            "the output is longer than {MAX_PROBE_OUTPUT} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the output is not UTF-8".to_owned())?;
    let Some(line) = text.strip_suffix('\n') else {
        return Err(if text.is_empty() {
            "the output is empty".to_owned()
        } else {
            "the output does not end with a line feed".to_owned()
        });
    };
    if line.contains('\n') {
        return Err("the output has more than one line".to_owned());
    }
    let Object(parsed): Object<ProbeLine> = serde_json::from_str(line)
        .map_err(|error| format!("the line is not a probe line: {error}"))?;
    if parsed.kind != "probe" {
        return Err(format!("the kind is {:?}, not \"probe\"", parsed.kind));
    }
    if parsed.locales.len() != LOCALES.len() {
        return Err(format!(
            "the line has {} locales, not {}",
            parsed.locales.len(),
            LOCALES.len()
        ));
    }
    let mut locales = [LocaleState {
        supported: false,
        installed: false,
    }; 3];
    for ((state, Object(line)), expected) in locales.iter_mut().zip(&parsed.locales).zip(LOCALES) {
        if line.locale != expected {
            return Err(format!(
                "the locale {:?} is where {expected} must be",
                line.locale
            ));
        }
        if line.installed && !line.supported {
            return Err(format!(
                "the locale {expected} is installed and not supported"
            ));
        }
        *state = LocaleState {
            supported: line.supported,
            installed: line.installed,
        };
    }
    Ok(ProbeReport {
        available: parsed.available,
        locales,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = concat!(
        r#"{"kind":"probe","available":true,"locales":["#,
        r#"{"locale":"zh-CN","supported":true,"installed":true},"#,
        r#"{"locale":"en-US","supported":true,"installed":false},"#,
        r#"{"locale":"ja-JP","supported":false,"installed":false}]}"#
    );

    fn output(line: &str) -> Vec<u8> {
        format!("{line}\n").into_bytes()
    }

    #[test]
    fn the_line_of_the_worker_header_parses() {
        let report = parse_probe_output(&output(LINE)).unwrap();
        assert_eq!(
            report,
            ProbeReport {
                available: true,
                locales: [
                    LocaleState {
                        supported: true,
                        installed: true
                    },
                    LocaleState {
                        supported: true,
                        installed: false
                    },
                    LocaleState {
                        supported: false,
                        installed: false
                    },
                ],
            }
        );
        assert!(report.supports_a_locale());
    }

    #[test]
    fn a_line_with_no_supported_locale_parses_and_supports_none() {
        let line = LINE
            .replace(
                r#""supported":true,"installed":true"#,
                r#""supported":false,"installed":false"#,
            )
            .replace(
                r#""supported":true,"installed":false"#,
                r#""supported":false,"installed":false"#,
            )
            .replace(r#""available":true"#, r#""available":false"#);
        let report = parse_probe_output(&output(&line)).unwrap();
        assert!(!report.available);
        assert!(!report.supports_a_locale());
    }

    #[test]
    fn the_output_must_be_exactly_one_line() {
        for (bytes, reason) in [
            (Vec::new(), "the output is empty"),
            (
                LINE.as_bytes().to_vec(),
                "the output does not end with a line feed",
            ),
            (
                format!("{LINE}\n{LINE}\n").into_bytes(),
                "the output has more than one line",
            ),
            (
                format!("{LINE}\n\n").into_bytes(),
                "the output has more than one line",
            ),
            (
                format!("\n{LINE}\n").into_bytes(),
                "the output has more than one line",
            ),
            (b"\n".to_vec(), "the line is not a probe line"),
            (vec![0xff, b'\n'], "the output is not UTF-8"),
            (
                vec![b' '; MAX_PROBE_OUTPUT + 1],
                "the output is longer than 4096 bytes",
            ),
        ] {
            let error = parse_probe_output(&bytes).unwrap_err();
            assert!(error.starts_with(reason), "{error:?} for {bytes:?}");
        }
    }

    #[test]
    fn a_line_with_a_wrong_field_is_refused() {
        for line in [
            // Another kind of line of the protocol.
            r#"{"kind":"finished"}"#.to_owned(),
            r#"{"kind":"failed","code":"stdoutSetupFailed","detail":"x"}"#.to_owned(),
            LINE.replace(r#""kind":"probe""#, r#""kind":"Probe""#),
            // A field that the line does not have.
            LINE.replace(r#""available":true"#, r#""available":true,"extra":1"#),
            LINE.replace(r#""installed":true}"#, r#""installed":true,"extra":1}"#),
            // A missing field.
            LINE.replace(r#""available":true,"#, ""),
            LINE.replace(r#","installed":true"#, ""),
            LINE.replace(r#""kind":"probe","#, ""),
            // A duplicated field.
            LINE.replace(
                r#""available":true"#,
                r#""available":true,"available":false"#,
            ),
            // A field of another type.
            LINE.replace(r#""available":true"#, r#""available":"true""#),
            LINE.replace(r#""supported":false"#, r#""supported":0"#),
            // Not an object.
            r#"["probe"]"#.to_owned(),
            "null".to_owned(),
        ] {
            assert!(parse_probe_output(&output(&line)).is_err(), "{line}");
        }
    }

    #[test]
    fn a_line_or_a_locale_in_the_form_of_an_array_is_refused() {
        // The derived reader of serde takes the fields of a struct in their order as an array.
        for line in [
            r#"["probe",true,[["zh-CN",true,true],["en-US",true,false],["ja-JP",false,false]]]"#,
            concat!(
                r#"["probe",true,[{"locale":"zh-CN","supported":true,"installed":true},"#,
                r#"{"locale":"en-US","supported":true,"installed":false},"#,
                r#"{"locale":"ja-JP","supported":false,"installed":false}]]"#
            ),
            concat!(
                r#"{"kind":"probe","available":true,"locales":[["zh-CN",true,true],"#,
                r#"{"locale":"en-US","supported":true,"installed":false},"#,
                r#"{"locale":"ja-JP","supported":false,"installed":false}]}"#
            ),
        ] {
            let error = parse_probe_output(&output(line)).unwrap_err();
            assert!(error.starts_with("the line is not a probe line"), "{error}");
        }
    }

    #[test]
    fn the_three_locales_must_come_in_their_order() {
        let missing = LINE.replace(
            r#",{"locale":"ja-JP","supported":false,"installed":false}"#,
            "",
        );
        let fourth = LINE.replace(
            r#"]}"#,
            r#",{"locale":"fr-FR","supported":true,"installed":true}]}"#,
        );
        let swapped = LINE
            .replace("zh-CN", "SWAP")
            .replace("en-US", "zh-CN")
            .replace("SWAP", "en-US");
        let other = LINE.replace("ja-JP", "ja");
        let case = LINE.replace("zh-CN", "zh-cn");
        for line in [missing, fourth, swapped, other, case] {
            assert!(parse_probe_output(&output(&line)).is_err(), "{line}");
        }
    }

    #[test]
    fn an_installed_locale_must_be_supported() {
        let line = LINE.replace(
            r#""locale":"ja-JP","supported":false,"installed":false"#,
            r#""locale":"ja-JP","supported":false,"installed":true"#,
        );
        assert_eq!(
            parse_probe_output(&output(&line)).unwrap_err(),
            "the locale ja-JP is installed and not supported"
        );
    }
}
