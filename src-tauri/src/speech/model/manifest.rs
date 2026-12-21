//! The manifest of the speech models that QuipClip downloads (ADR 085, "The model download").
//!
//! `src-tauri/resources/speech-models.json` pins each file of each model: its name, its size, its
//! SHA-256 and its URLs, in the order that the download tries them. The application embeds the
//! file when it compiles. It never asks a host for a size or a SHA-256 at run time, because a
//! SHA-256 that comes from the host of a file does not check that file (ADR 059).
//!
//! The schema:
//!
//! ```json
//! {
//!   "schemaVersion": 1,
//!   "models": [{
//!     "id": "<the name of the model directory>",
//!     "name": "<the name that the user sees>",
//!     "authors": "<the authors that the user sees>",
//!     "license": { "name": "<the licence>", "url": "<the URL of its text>" },
//!     "files": {
//!       "model": { "name": "...", "size": 1, "sha256": "...", "urls": ["https://..."] },
//!       "vad": { "name": "...", "size": 1, "sha256": "...", "urls": ["https://..."] }
//!     }
//!   }]
//! }
//! ```
//!
//! A model has exactly two files, the model and the VAD, because the transcribe worker reads
//! one of each. The parse refuses an unknown field at each level, so a fault in the file never
//! reaches the install. A test checks the embedded file against the record.

use crate::download::PinnedFile;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::sync::OnceLock;

/// The text of the manifest, embedded when the application compiles.
const EMBEDDED: &str = include_str!("../../../resources/speech-models.json");

/// The schema version of the manifest that this build reads.
pub const SCHEMA_VERSION: u32 = 1;

/// The id of the Fun-ASR-Nano model of the engine `funAsrNano`, and the name of its directory.
pub const FUN_ASR_NANO_ID: &str = "fun-asr-nano-2512-q8_0";

/// The largest size of one file. It keeps the sum of the sizes of a model in a `u64`.
pub const MAX_FILE_SIZE: u64 = 1 << 40;

/// The name of the completion file of an install. No file of a model may take it.
pub const COMPLETION_FILE_NAME: &str = "installed.json";

/// The whole manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub models: Vec<Model>,
}

/// One model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Model {
    /// The name of the model directory in `<local_data>/models`, such as
    /// `fun-asr-nano-2512-q8_0`.
    pub id: String,
    /// The name that the consent dialog shows. The licence of Fun-ASR-Nano asks the user to keep
    /// the model name.
    pub name: String,
    /// The authors that the consent dialog shows.
    pub authors: String,
    pub license: License,
    pub files: Files,
}

/// The licence of a model. It also serializes with the same field names, as a part of the offer
/// of the download (`speech_model_offer`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct License {
    pub name: String,
    /// The URL of the text of the licence. The dialog shows it as text that the user can copy,
    /// because the application registers no opener (ADR 029).
    pub url: String,
}

/// The two files of a model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Files {
    /// The model that the transcribe worker loads with `--model`.
    pub model: ModelFile,
    /// The voice activity detector that the transcribe worker loads with `--vad`.
    pub vad: ModelFile,
}

/// One file of a model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelFile {
    /// The name of the file in the model directory.
    pub name: String,
    /// The size of the file in bytes.
    pub size: u64,
    /// The SHA-256 of the file, in lowercase hexadecimal.
    pub sha256: String,
    /// Each URL serves the same bytes. The download tries them in order.
    pub urls: Vec<String>,
}

impl ModelFile {
    /// The URLs, the size and the SHA-256 of the file, for the download.
    #[must_use]
    pub fn pinned(&self) -> PinnedFile<'_> {
        PinnedFile {
            urls: &self.urls,
            size: self.size,
            sha256: &self.sha256,
        }
    }
}

impl Files {
    /// Both files, in the order of the install: the VAD first and the model last (ADR 085). The
    /// download takes them in this order too, so the small file comes first.
    #[must_use]
    pub fn install_order(&self) -> [&ModelFile; 2] {
        [&self.vad, &self.model]
    }
}

impl Model {
    /// The total size of the two files, which the consent dialog shows. The size cap of the
    /// validation keeps the sum in a `u64`.
    #[must_use]
    pub fn download_size(&self) -> u64 {
        self.files
            .install_order()
            .iter()
            .map(|file| file.size)
            .sum()
    }

    /// The hosts of the URLs, each once, in the order in which the download tries them. The
    /// consent dialog names them.
    #[must_use]
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = Vec::new();
        for file in self.files.install_order() {
            for url in &file.urls {
                let host = reqwest::Url::parse(url)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned));
                if let Some(host) = host.filter(|host| !hosts.contains(host)) {
                    hosts.push(host);
                }
            }
        }
        hosts
    }
}

/// A fault of the manifest. A test checks the embedded manifest, so a release never ships one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    Parse(String),
    SchemaVersion(u32),
    Invalid { model: String, reason: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(formatter, "the speech manifest does not parse: {error}"),
            Self::SchemaVersion(version) => write!(
                formatter,
                "the speech manifest has schema version {version}, not {SCHEMA_VERSION}"
            ),
            Self::Invalid { model, reason } => {
                write!(
                    formatter,
                    "the model {model:?} of the speech manifest is invalid: {reason}"
                )
            }
        }
    }
}

impl std::error::Error for ManifestError {}

/// The schema version alone, read before the strict parse, so a later schema gives its own
/// error and not a parse error.
#[derive(Deserialize)]
struct SchemaOnly {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
}

/// Parse and validate the text of a manifest.
pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let schema: SchemaOnly =
        serde_json::from_str(text).map_err(|error| ManifestError::Parse(error.to_string()))?;
    if schema.schema_version != SCHEMA_VERSION {
        return Err(ManifestError::SchemaVersion(schema.schema_version));
    }
    let manifest: Manifest =
        serde_json::from_str(text).map_err(|error| ManifestError::Parse(error.to_string()))?;
    let mut ids = HashSet::new();
    for model in &manifest.models {
        let invalid = |reason: String| ManifestError::Invalid {
            model: model.id.clone(),
            reason,
        };
        validate_model(model).map_err(invalid)?;
        if !ids.insert(model.id.as_str()) {
            return Err(invalid("the id is there twice".to_owned()));
        }
    }
    Ok(manifest)
}

/// The embedded manifest, parsed once. A fault gives `None` and a log line, and the application
/// then offers no download.
#[must_use]
pub fn embedded() -> Option<&'static Manifest> {
    static PARSED: OnceLock<Option<Manifest>> = OnceLock::new();
    PARSED
        .get_or_init(|| match parse(EMBEDDED) {
            Ok(manifest) => Some(manifest),
            Err(error) => {
                eprintln!("speech: {error}");
                None
            }
        })
        .as_ref()
}

/// The model of the engine `funAsrNano` in the embedded manifest.
#[must_use]
pub fn fun_asr_nano() -> Option<&'static Model> {
    embedded()?
        .models
        .iter()
        .find(|model| model.id == FUN_ASR_NANO_ID)
}

/// Check one model: an id that is a safe directory name, a name, authors, a licence with an
/// HTTPS URL, and two valid files with two names and two SHA-256 values.
fn validate_model(model: &Model) -> Result<(), String> {
    if !is_id(&model.id) {
        return Err(
            "the id is not lowercase letters, digits, '.', '_' and '-' after a letter or a digit"
                .to_owned(),
        );
    }
    if model.name.trim().is_empty() {
        return Err("the name is empty".to_owned());
    }
    if model.authors.trim().is_empty() {
        return Err("the authors are empty".to_owned());
    }
    if model.license.name.trim().is_empty() {
        return Err("the licence has no name".to_owned());
    }
    validate_https(&model.license.url).map_err(|reason| format!("the licence: {reason}"))?;
    let mut urls = HashSet::new();
    for (role, file) in [("model", &model.files.model), ("vad", &model.files.vad)] {
        validate_file(file).map_err(|reason| format!("the file {role}: {reason}"))?;
        for url in &file.urls {
            if !urls.insert(url.as_str()) {
                return Err(format!("the URL {url} is there twice"));
            }
        }
    }
    // macOS names files with no regard to case by default, so two names that differ only in
    // case can be one file.
    if model
        .files
        .model
        .name
        .eq_ignore_ascii_case(&model.files.vad.name)
    {
        return Err("the two files have one name".to_owned());
    }
    if model.files.model.sha256 == model.files.vad.sha256 {
        return Err("the two files have one SHA-256".to_owned());
    }
    Ok(())
}

/// Check one file: a name that is one safe file name and not the name of the completion file, a
/// size, a SHA-256 of 64 lowercase hexadecimal digits, and HTTPS URLs that end with the name.
fn validate_file(file: &ModelFile) -> Result<(), String> {
    if !is_file_name(&file.name) {
        return Err(format!("the name {:?} is not a safe file name", file.name));
    }
    if file.name.eq_ignore_ascii_case(COMPLETION_FILE_NAME) {
        return Err(format!("the name {:?} is the completion file", file.name));
    }
    if file.size == 0 || file.size > MAX_FILE_SIZE {
        return Err(format!("the size {} is out of range", file.size));
    }
    let is_hex = file.sha256.len() == 64
        && file
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !is_hex {
        return Err(format!(
            "the SHA-256 {:?} is not 64 lowercase hexadecimal digits",
            file.sha256
        ));
    }
    if file.urls.is_empty() {
        return Err("it has no URL".to_owned());
    }
    for url in &file.urls {
        let parsed = validate_https(url)?;
        if parsed.path_segments().and_then(Iterator::last) != Some(file.name.as_str()) {
            return Err(format!(
                "the URL {url} does not end with the name of the file"
            ));
        }
    }
    Ok(())
}

/// Parse `url` and check that it is an HTTPS address with a host and no user name.
fn validate_https(url: &str) -> Result<reqwest::Url, String> {
    let parsed =
        reqwest::Url::parse(url).map_err(|error| format!("the URL {url} is invalid: {error}"))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(str::is_empty) {
        return Err(format!("the URL {url} is not an HTTPS address"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("the URL {url} holds a user name"));
    }
    Ok(parsed)
}

/// True for an id that is one directory name on each platform: lowercase ASCII letters, digits,
/// `.`, `_` and `-`, starting with a letter or a digit, at most 64 characters.
fn is_id(id: &str) -> bool {
    id.len() <= 64
        && id
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// True for a name that is one file name on each platform: ASCII letters, digits, `.`, `_` and
/// `-`, starting with a letter or a digit, at most 128 characters. So it has no separator, it is
/// not `.` or `..`, and no temporary file of `fsutil`, which starts with `.`, can take it.
fn is_file_name(name: &str) -> bool {
    name.len() <= 128
        && name
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL_HASH: &str = "ae53d84740fafc1ed5ab1703a3dde994926a2be3ea8bf0ec40588dfea44a245f";
    const VAD_HASH: &str = "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6";

    /// A valid manifest with one model, in the form of the embedded file.
    fn valid() -> String {
        r#"{ "schemaVersion": 1, "models": [{
            "id": "test-model",
            "name": "Test Model",
            "authors": "Test Authors",
            "license": { "name": "Test Licence", "url": "https://example.test/LICENSE" },
            "files": {
                "model": { "name": "model.gguf", "size": 10,
                    "sha256": "ae53d84740fafc1ed5ab1703a3dde994926a2be3ea8bf0ec40588dfea44a245f",
                    "urls": ["https://a.test/r/model.gguf", "https://b.test/r/model.gguf"] },
                "vad": { "name": "vad.gguf", "size": 4,
                    "sha256": "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
                    "urls": ["https://a.test/r/vad.gguf"] }
            }
        }] }"#
            .to_owned()
    }

    /// The reason of a manifest that is refused as invalid.
    fn invalid(text: &str) -> String {
        match parse(text) {
            Err(ManifestError::Invalid { reason, .. }) => reason,
            other => panic!("not refused as invalid: {other:?}"),
        }
    }

    /// The rules of ADR 085 for the embedded file: one model, `fun-asr-nano-2512-q8_0`, with the
    /// two files of the table in Facts, each at `hf-mirror.com` first and then at
    /// `huggingface.co`, on the same path, over HTTPS.
    #[test]
    fn the_embedded_manifest_holds_the_rules_of_the_record() {
        let manifest = parse(EMBEDDED).unwrap();
        assert_eq!(manifest.models.len(), 1);
        let model = &manifest.models[0];
        assert_eq!(model.id, FUN_ASR_NANO_ID);
        assert_eq!(model.id, "fun-asr-nano-2512-q8_0");
        assert!(model.name.contains("Fun-ASR-Nano-2512"), "{}", model.name);
        assert!(
            model.license.name.contains("FunASR"),
            "{}",
            model.license.name
        );
        assert!(model.license.name.contains("1.1"), "{}", model.license.name);
        assert!(model.license.url.starts_with("https://"));
        let expected = [
            (
                &model.files.model,
                "Fun-ASR-Nano-2512-Q8_0.gguf",
                891_271_072,
                MODEL_HASH,
                "handy-computer/Fun-ASR-Nano-2512-gguf",
            ),
            (
                &model.files.vad,
                "silero-vad-v6.2-F32.gguf",
                1_241_056,
                VAD_HASH,
                "handy-computer/silero-vad-v6.2-gguf",
            ),
        ];
        for (file, name, size, sha256, repository) in expected {
            assert_eq!(file.name, name);
            assert_eq!(file.size, size, "{name}");
            assert_eq!(file.sha256, sha256, "{name}");
            let path = format!("/{repository}/resolve/main/{name}");
            assert_eq!(
                file.urls,
                [
                    format!("https://hf-mirror.com{path}"),
                    format!("https://huggingface.co{path}"),
                ],
                "{name}"
            );
        }
        assert_eq!(model.download_size(), 891_271_072 + 1_241_056);
        assert_eq!(model.hosts(), ["hf-mirror.com", "huggingface.co"]);
        assert_eq!(fun_asr_nano(), Some(model));
    }

    #[test]
    fn a_valid_model_parses_with_its_fields() {
        let manifest = parse(&valid()).unwrap();
        let model = &manifest.models[0];
        assert_eq!(model.id, "test-model");
        assert_eq!(model.license.url, "https://example.test/LICENSE");
        assert_eq!(model.download_size(), 14);
        assert_eq!(model.hosts(), ["a.test", "b.test"]);
        let [first, last] = model.files.install_order();
        assert_eq!(first.name, "vad.gguf");
        assert_eq!(last.name, "model.gguf");
        let pinned = last.pinned();
        assert_eq!(pinned.size, 10);
        assert_eq!(pinned.sha256, MODEL_HASH);
        assert_eq!(pinned.urls.len(), 2);
    }

    #[test]
    fn an_unknown_field_at_any_level_is_refused() {
        let text = valid();
        for (from, to) in [
            ("\"schemaVersion\"", "\"extra\": 1, \"schemaVersion\""),
            ("\"id\"", "\"extra\": 1, \"id\""),
            ("\"url\"", "\"extra\": 1, \"url\""),
            ("\"model\": {", "\"punctuation\": null, \"model\": {"),
            ("\"size\": 10", "\"size\": 10, \"extra\": 1"),
        ] {
            let changed = text.replacen(from, to, 1);
            assert_ne!(changed, text, "{from}");
            assert!(
                matches!(parse(&changed), Err(ManifestError::Parse(_))),
                "{to}"
            );
        }
        // A model with one file only does not parse either.
        let one_file = text.replacen("\"vad\": {", "\"unused\": {", 1);
        assert!(matches!(parse(&one_file), Err(ManifestError::Parse(_))));
    }

    #[test]
    fn another_schema_version_gives_its_own_error() {
        let later = valid()
            .replacen("\"schemaVersion\": 1", "\"schemaVersion\": 2", 1)
            .replacen("\"id\"", "\"newField\": 1, \"id\"", 1);
        assert_eq!(parse(&later), Err(ManifestError::SchemaVersion(2)));
    }

    #[test]
    fn each_invalid_value_is_refused() {
        let base = valid();
        let cases: &[(&str, &str, &str)] = &[
            ("\"test-model\"", "\"../models\"", "the id"),
            ("\"test-model\"", "\"Test-Model\"", "the id"),
            ("\"test-model\"", "\"\"", "the id"),
            ("\"Test Model\"", "\" \"", "name is empty"),
            ("\"Test Authors\"", "\"\"", "authors are empty"),
            ("\"Test Licence\"", "\"\"", "licence has no name"),
            (
                "\"https://example.test/LICENSE\"",
                "\"http://example.test/LICENSE\"",
                "the licence: the URL",
            ),
            (
                "\"model.gguf\", \"size\"",
                "\"../model.gguf\", \"size\"",
                "safe file name",
            ),
            (
                "\"model.gguf\", \"size\"",
                "\"a/model.gguf\", \"size\"",
                "safe file name",
            ),
            (
                "\"model.gguf\", \"size\"",
                "\".model.gguf\", \"size\"",
                "safe file name",
            ),
            (
                "\"model.gguf\", \"size\"",
                "\"installed.json\", \"size\"",
                "the completion file",
            ),
            ("\"size\": 10", "\"size\": 0", "out of range"),
            ("\"size\": 10", "\"size\": 1099511627777", "out of range"),
            (MODEL_HASH, &MODEL_HASH.to_uppercase(), "SHA-256"),
            (MODEL_HASH, &MODEL_HASH[..63], "SHA-256"),
            (
                "\"https://a.test/r/model.gguf\"",
                "\"http://a.test/r/model.gguf\"",
                "not an HTTPS address",
            ),
            (
                "\"https://a.test/r/model.gguf\"",
                "\"https://user:pw@a.test/r/model.gguf\"",
                "user name",
            ),
            (
                "\"https://a.test/r/model.gguf\"",
                "\"https://a.test/r/other.gguf\"",
                "does not end with the name",
            ),
            (
                "\"https://a.test/r/model.gguf\"",
                "\"not a url\"",
                "is invalid",
            ),
            (
                "\"https://b.test/r/model.gguf\"",
                "\"https://a.test/r/model.gguf\"",
                "there twice",
            ),
            (VAD_HASH, MODEL_HASH, "one SHA-256"),
        ];
        for (from, to, reason) in cases {
            let changed = base.replacen(from, to, 1);
            assert_ne!(changed, base, "{from}");
            let refused = invalid(&changed);
            assert!(refused.contains(reason), "{to}: {refused}");
        }
        // Two files with one name, each with a URL of its own that ends with that name.
        let one_name = base
            .replacen("\"vad.gguf\", \"size\"", "\"model.gguf\", \"size\"", 1)
            .replacen(
                "\"https://a.test/r/vad.gguf\"",
                "\"https://c.test/r/model.gguf\"",
                1,
            );
        assert!(invalid(&one_name).contains("one name"), "{one_name}");
        // Two names that differ only in case, which can be one file on macOS.
        let one_name_in_two_cases = base
            .replacen("\"vad.gguf\", \"size\"", "\"MODEL.gguf\", \"size\"", 1)
            .replacen(
                "\"https://a.test/r/vad.gguf\"",
                "\"https://c.test/r/MODEL.gguf\"",
                1,
            );
        assert!(
            invalid(&one_name_in_two_cases).contains("one name"),
            "{one_name_in_two_cases}"
        );
        // A model with no URL, and a model whose id is there twice.
        let no_url = base.replacen("[\"https://a.test/r/vad.gguf\"]", "[]", 1);
        assert!(invalid(&no_url).contains("no URL"));
        let model = &base[base.find("{\n            \"id\"").unwrap()..base.rfind(']').unwrap()];
        let twice = base.replacen(model, &format!("{model}, {model}"), 1);
        assert!(invalid(&twice).contains("there twice"));
    }

    #[test]
    fn the_ids_and_the_file_names_are_safe_names() {
        for id in ["fun-asr-nano-2512-q8_0", "a", "0.1"] {
            assert!(is_id(id), "{id}");
        }
        for id in [
            "",
            ".",
            "..",
            "-a",
            "A",
            "a/b",
            "a\\b",
            "a b",
            "a".repeat(65).as_str(),
        ] {
            assert!(!is_id(id), "{id}");
        }
        for name in ["Fun-ASR-Nano-2512-Q8_0.gguf", "silero-vad-v6.2-F32.gguf"] {
            assert!(is_file_name(name), "{name}");
        }
        for name in ["", ".", "..", ".hidden", "a/b", "a\\b", "a:b", "a b"] {
            assert!(!is_file_name(name), "{name}");
        }
    }
}
