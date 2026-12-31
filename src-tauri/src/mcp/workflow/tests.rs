//! Tests of the tools for files and jobs. The test plays the page of the main window.

use super::*;
use crate::flv::test_support::TestDirectory;
use crate::mcp::project::tests::{broker, reply};
use crate::mcp::tests::TEST_LIMIT;
use std::fs;
use std::path::PathBuf;
use tauri::async_runtime::block_on;

const TOOLS: [WorkflowTool; 9] = [
    WorkflowTool::ListFiles,
    WorkflowTool::ImportMedia,
    WorkflowTool::OpenProject,
    WorkflowTool::SaveProject,
    WorkflowTool::StartTranscription,
    WorkflowTool::ListExportPresets,
    WorkflowTool::StartExport,
    WorkflowTool::GetJob,
    WorkflowTool::CancelJob,
];

/// The canonical path of a test directory, which is the form that `paths` gives.
fn root_of(directory: &TestDirectory) -> PathBuf {
    fs::canonicalize(&directory.path).expect("a folder")
}

fn text_of(path: &Path) -> &str {
    path.to_str().expect("a path in Unicode")
}

fn with(mut base: Value, own: &Value) -> Value {
    for (name, value) in own.as_object().expect("an object") {
        base[name] = value.clone();
    }
    base
}

fn map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => panic!("no object"),
    }
}

/// The project `one`, in revision 3 for a tool that takes a revision.
fn version(tool: WorkflowTool) -> Value {
    if tool.needs_revision() {
        json!({ "projectId": "one", "revision": 3 })
    } else {
        json!({ "projectId": "one" })
    }
}

fn call(tool: WorkflowTool, own: &Value) -> Option<Call> {
    Call::parse(tool, map(with(version(tool), own)))
}

/// Valid arguments of each tool beside the project and the revision. No test looks for these files.
fn own_of(tool: WorkflowTool) -> Value {
    match tool {
        WorkflowTool::ListFiles => json!({ "directory": "/films/day" }),
        WorkflowTool::ListExportPresets => json!({}),
        WorkflowTool::ImportMedia => json!({ "path": "/films/day/talk.mp4" }),
        WorkflowTool::OpenProject => json!({ "path": "/films/day/talk.qcproj" }),
        WorkflowTool::SaveProject => json!({ "path": "/films/new.qcproj" }),
        WorkflowTool::StartTranscription => json!({ "clipId": "clip" }),
        WorkflowTool::StartExport => json!({ "path": "/films/new.mp4" }),
        WorkflowTool::GetJob | WorkflowTool::CancelJob => json!({ "jobId": "job-1" }),
    }
}

fn job(tool: WorkflowTool, own: &Value) -> Value {
    let base = json!({
        "jobId": "job-1", "operation": tool, "state": "running", "cancellable": false,
    });
    with(base, own)
}

#[test]
fn the_schemas_have_the_arguments_of_the_protocol() {
    let export = [
        "path",
        "scope",
        "presetId",
        "streams",
        "audioMode",
        "audioGainTenthsDb",
        "width",
        "height",
        "fps",
        "audioBitrate",
    ];
    let tools: [(WorkflowTool, &[&str], &[&str]); 9] = [
        (
            WorkflowTool::ListFiles,
            &["directory", "offset", "limit"],
            &["directory"],
        ),
        (WorkflowTool::ImportMedia, &["path"], &["path"]),
        (WorkflowTool::OpenProject, &["path"], &["path"]),
        (WorkflowTool::SaveProject, &["path"], &["path"]),
        (WorkflowTool::StartTranscription, &["clipId"], &["clipId"]),
        (WorkflowTool::ListExportPresets, &[], &[]),
        (WorkflowTool::StartExport, &export, &["path"]),
        (WorkflowTool::GetJob, &["jobId"], &["jobId"]),
        (WorkflowTool::CancelJob, &["jobId"], &["jobId"]),
    ];
    for (tool, own, required) in tools {
        let schema = Value::Object(tool.input_schema());
        assert_eq!(schema["type"], "object", "{tool:?}");
        assert_eq!(schema["additionalProperties"], false, "{tool:?}");
        assert!(!schema.to_string().contains("$ref"), "{tool:?}");

        let common = if tool.needs_revision() {
            &["projectId", "revision"][..]
        } else {
            &["projectId"]
        };
        assert_eq!(schema["required"], json!([common, required].concat()));
        let mut expected = [common, own].concat();
        expected.sort_unstable();
        let properties = schema["properties"].as_object().expect("the arguments");
        let mut fields: Vec<&str> = properties.keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(fields, expected, "{tool:?}");
        for (name, property) in properties {
            let description = property["description"].as_str();
            let description = description.expect("each argument has a description");
            // A client hears the form of each path, and that no path is empty.
            if matches!(name.as_str(), "path" | "directory") {
                assert!(description.contains("absolute path"), "{tool:?} {name}");
                assert_eq!(property["minLength"], 1, "{tool:?} {name}");
            }
        }
    }

    let schema = Value::Object(WorkflowTool::StartExport.input_schema());
    for (field, minimum, maximum) in [
        ("revision", 1, MAX_SAFE_INTEGER),
        ("audioGainTenthsDb", -200, 200),
        ("width", 2, 16_384),
        ("height", 2, 16_384),
        ("fps", 1, 240),
        ("audioBitrate", 8, 1536),
    ] {
        let property = &schema["properties"][field];
        assert_eq!(property["type"], "integer", "{field}");
        assert_eq!(property["minimum"], minimum, "{field}");
        assert_eq!(property["maximum"], maximum, "{field}");
    }
    assert!(WORD_PATTERN.contains(&format!("{{1,{MAX_WORD_CHARS}}}")));
}

#[test]
fn arguments_outside_the_contract_make_no_call() {
    for tool in TOOLS {
        let own = own_of(tool);
        assert!(call(tool, &own).is_some(), "{tool:?}");
        for other in [
            json!({ "owner": "ab".repeat(16) }),
            json!({ "expiresAtMs": 7 }),
            json!({ "connectionId": "ab".repeat(16) }),
            json!({ "args": {} }),
            json!({ "projectId": "" }),
            json!({ "projectId": null }),
            // The tools for one job take no revision, and the other ones need a valid one.
            json!({ "revision": 0 }),
            json!({ "revision": null }),
            json!({ "revision": 1.5 }),
            json!({ "revision": "3" }),
            json!({ "revision": MAX_SAFE_INTEGER + 1 }),
        ] {
            assert!(
                call(tool, &with(own.clone(), &other)).is_none(),
                "{tool:?} {other}"
            );
        }
        assert!(Call::parse(tool, map(own.clone())).is_none(), "{tool:?}");
        if tool.needs_revision() {
            let unversioned = with(json!({ "projectId": "one" }), &own);
            assert!(Call::parse(tool, map(unversioned)).is_none(), "{tool:?}");
        } else {
            let versioned = with(own, &json!({ "revision": 3 }));
            assert!(call(tool, &versioned).is_none(), "{tool:?}");
        }
    }

    let list = |own: Value| {
        let own = with(own_of(WorkflowTool::ListFiles), &own);
        call(WorkflowTool::ListFiles, &own).is_some()
    };
    assert!(list(json!({ "offset": 0, "limit": 50 })));
    for invalid in [
        json!({ "directory": null }),
        json!({ "directory": "" }),
        json!({ "directory": "a".repeat(4097) }),
        json!({ "offset": -1 }),
        json!({ "limit": 0 }),
        json!({ "limit": 51 }),
        json!({ "inputFolder": "/films" }),
    ] {
        assert!(!list(invalid.clone()), "{invalid}");
    }

    for (tool, own) in [
        // No folder takes the place of a missing one.
        (WorkflowTool::ListFiles, json!({})),
        (WorkflowTool::ListFiles, json!({ "offset": 0, "limit": 1 })),
        (WorkflowTool::ImportMedia, json!({})),
        (WorkflowTool::ImportMedia, json!({ "path": "" })),
        (WorkflowTool::ImportMedia, json!({ "path": ["a.mp4"] })),
        (WorkflowTool::StartTranscription, json!({ "clipId": 1 })),
        (WorkflowTool::GetJob, json!({ "jobId": "" })),
        (WorkflowTool::GetJob, json!({ "jobId": "../job" })),
        (WorkflowTool::GetJob, json!({ "jobId": "a".repeat(65) })),
    ] {
        assert!(call(tool, &own).is_none(), "{tool:?} {own}");
    }

    let export = |own: Value| {
        let own = with(own_of(WorkflowTool::StartExport), &own);
        call(WorkflowTool::StartExport, &own).is_some()
    };
    for valid in [
        json!({ "scope": "selected", "presetId": "web", "audioMode": "copy" }),
        json!({ "streams": "audioOnly", "audioGainTenthsDb": -200, "audioBitrate": 8 }),
        json!({ "width": 2, "height": 16_384, "fps": 240 }),
    ] {
        assert!(export(valid.clone()), "{valid}");
    }
    for invalid in [
        json!({ "scope": "none" }),
        json!({ "scope": { "all": null } }),
        json!({ "presetId": null }),
        json!({ "streams": "none" }),
        json!({ "audioMode": "mute" }),
        json!({ "audioGainTenthsDb": 201 }),
        json!({ "width": 1280 }),
        json!({ "height": 720 }),
        json!({ "width": 1, "height": 720 }),
        json!({ "width": 1280, "height": 16_385 }),
        json!({ "fps": 0 }),
        json!({ "fps": 29.97 }),
        json!({ "audioBitrate": 1537 }),
        json!({ "outputPath": "/private/new.mp4" }),
        json!({ "name": "new.mp4" }),
    ] {
        assert!(!export(invalid.clone()), "{invalid}");
    }
}

#[test]
fn each_permission_opens_its_own_tools_alone() {
    let none = McpPermissions::default();
    let files = Some(WorkflowError::FileAccessDisabled);
    let save = Some(WorkflowError::ProjectSaveDisabled);
    let speech = Some(WorkflowError::TranscriptionDisabled);
    let export = Some(WorkflowError::DirectExportDisabled);
    let jobs = Some(WorkflowError::JobsDisabled);
    for (permissions, expected) in [
        (
            none,
            [
                files, files, files, save, speech, export, export, jobs, jobs,
            ],
        ),
        (
            McpPermissions {
                media: true,
                control: true,
                edit: true,
                ..none
            },
            [
                files, files, files, save, speech, export, export, jobs, jobs,
            ],
        ),
        // The export panel opens neither the presets nor the direct export.
        (
            McpPermissions {
                export: true,
                ..none
            },
            [
                files, files, files, save, speech, export, export, jobs, jobs,
            ],
        ),
        (
            McpPermissions {
                files: true,
                ..none
            },
            [None, None, None, save, speech, export, export, None, None],
        ),
        (
            McpPermissions { save: true, ..none },
            [
                files, files, files, None, speech, export, export, None, None,
            ],
        ),
        (
            McpPermissions {
                recognize: true,
                ..none
            },
            [files, files, files, save, None, export, export, None, None],
        ),
        (
            McpPermissions {
                render: true,
                ..none
            },
            [files, files, files, save, speech, None, None, None, None],
        ),
    ] {
        let refusals = TOOLS.map(|tool| tool.check(permissions).err());
        assert_eq!(refusals, expected, "{permissions:?}");
    }
}

#[test]
fn the_page_gets_the_checked_path_and_the_name_of_a_new_file() {
    // Two folders, and no start named one of them.
    let directories = (TestDirectory::new(), TestDirectory::new());
    let (input, output) = (root_of(&directories.0), root_of(&directories.1));
    let day = input.join("day");
    fs::create_dir(&day).expect("a subfolder");
    let (media, project) = (day.join("talk.mp4"), day.join("talk.qcproj"));
    for file in [&media, &project] {
        fs::write(file, "content").expect("a file");
    }
    let (saved, exported) = (output.join("new.qcproj"), output.join("new.mp4"));
    let (media, project) = (text_of(&media), text_of(&project));
    let (saved, exported) = (text_of(&saved), text_of(&exported));
    let asked = |tool: WorkflowTool, own: &Value| {
        let call = call(tool, own).expect("a valid call");
        call.page_arguments()
    };

    let settings = json!({
        "scope": "all", "presetId": "web", "streams": "videoAndAudio", "audioMode": "encode",
        "audioGainTenthsDb": -30, "width": 1280, "height": 720, "fps": 30, "audioBitrate": 192,
    });
    for (tool, own, expected) in [
        (
            WorkflowTool::ImportMedia,
            json!({ "path": media }),
            json!({ "path": media }),
        ),
        (
            WorkflowTool::OpenProject,
            json!({ "path": project }),
            json!({ "path": project }),
        ),
        (
            WorkflowTool::SaveProject,
            json!({ "path": saved }),
            json!({ "path": saved, "name": "new.qcproj" }),
        ),
        (
            WorkflowTool::StartExport,
            json!({ "path": exported }),
            json!({ "outputPath": exported, "name": "new.mp4" }),
        ),
        (
            WorkflowTool::StartExport,
            with(settings.clone(), &json!({ "path": exported })),
            with(
                settings,
                &json!({ "outputPath": exported, "name": "new.mp4" }),
            ),
        ),
        // The page gets nothing of a list.
        (
            WorkflowTool::ListFiles,
            json!({ "directory": text_of(&day) }),
            json!({}),
        ),
    ] {
        assert_eq!(asked(tool, &own), Ok(expected), "{tool:?}");
    }

    fs::write(exported, "content").expect("a file");
    let missing = day.join("missing.mp4");
    let homeless = output.join("missing").join("new.qcproj");
    for (tool, path, error) in [
        (
            WorkflowTool::ImportMedia,
            text_of(&missing),
            WorkflowError::InputUnavailable,
        ),
        (
            WorkflowTool::ImportMedia,
            project,
            WorkflowError::InputUnavailable,
        ),
        (
            WorkflowTool::OpenProject,
            media,
            WorkflowError::InputUnavailable,
        ),
        // No tool makes a folder.
        (
            WorkflowTool::SaveProject,
            text_of(&homeless),
            WorkflowError::OutputUnavailable,
        ),
        // It exists now.
        (
            WorkflowTool::StartExport,
            exported,
            WorkflowError::OutputUnavailable,
        ),
    ] {
        let own = json!({ "path": path });
        assert_eq!(asked(tool, &own), Err(error), "{tool:?}");
    }
}

#[test]
fn a_path_of_a_list_goes_into_the_next_call_as_it_is() {
    let directory = TestDirectory::new();
    let root = root_of(&directory);
    let day = root.join("day");
    fs::create_dir(&day).expect("a subfolder");
    for name in ["talk.mp4", "talk.qcproj"] {
        fs::write(day.join(name), "content").expect("a file");
    }
    let list = |own: Value| entries(&read_exact(&own).expect("valid arguments"));

    let found = list(json!({ "directory": text_of(&root) })).expect("the folder is there");
    assert_eq!(
        found,
        json!({ "entries": [{ "path": text_of(&day), "kind": "folder" }], "nextOffset": null })
    );
    let folder = &found["entries"][0]["path"];
    for (offset, kind, tool, next) in [
        (0, "media", WorkflowTool::ImportMedia, json!(1)),
        (1, "project", WorkflowTool::OpenProject, json!(null)),
    ] {
        let found = list(json!({ "directory": folder, "offset": offset, "limit": 1 }));
        let found = found.expect("the subfolder is there");
        assert_eq!(found["entries"].as_array().map(Vec::len), Some(1));
        assert_eq!(found["nextOffset"], next, "{kind}");
        let entry = &found["entries"][0];
        assert_eq!(entry["kind"], kind);
        let own = json!({ "path": entry["path"] });
        let call = call(tool, &own).expect("a valid call");
        assert_eq!(call.page_arguments(), Ok(own), "{kind}");
    }
    assert_eq!(
        list(json!({ "directory": text_of(&root.join("missing")) })),
        Err(WorkflowError::InputUnavailable)
    );
}

#[test]
fn a_path_that_is_not_absolute_reaches_no_file() {
    // The tests run in the folder of the crate, which has `src`. So most of these outputs could be made
    // if a relative path counted from the current folder.
    assert!(Path::new("src").is_dir());
    for path in ["new", "./new", "src/new", "src/../new", "~/new", "C:new"] {
        for (tool, extension, error) in [
            (
                WorkflowTool::ImportMedia,
                "mp4",
                WorkflowError::InputUnavailable,
            ),
            (
                WorkflowTool::OpenProject,
                "qcproj",
                WorkflowError::InputUnavailable,
            ),
            (
                WorkflowTool::SaveProject,
                "qcproj",
                WorkflowError::OutputUnavailable,
            ),
            (
                WorkflowTool::StartExport,
                "mp4",
                WorkflowError::OutputUnavailable,
            ),
        ] {
            let own = json!({ "path": format!("{path}.{extension}") });
            let call = call(tool, &own).expect("a valid call");
            assert_eq!(call.page_arguments(), Err(error), "{tool:?} {path}");
        }
    }
    for directory in [".", "src", "./src", "~", " "] {
        let list = read_exact(&json!({ "directory": directory })).expect("valid arguments");
        let found = entries(&list);
        assert_eq!(found, Err(WorkflowError::InputUnavailable), "{directory}");
    }
}

#[test]
fn only_a_strict_job_of_the_call_comes_to_the_client() {
    let export = WorkflowTool::StartExport;
    let get = WorkflowTool::GetJob;
    let value_of = |tool: WorkflowTool, value: &Value| {
        let call = call(tool, &own_of(tool)).expect("a valid call");
        call.value_of(&json!({ "ok": true, "value": value }))
    };
    for tool in TOOLS.into_iter().filter(|tool| tool.starts_job()) {
        for asked in [tool, get, WorkflowTool::CancelJob] {
            let value = job(tool, &json!({}));
            assert_eq!(value_of(asked, &value), Ok(value), "{tool:?} {asked:?}");
        }
    }
    for own in [
        // The page writes a whole number as an integer.
        json!({ "progress": 0, "cancellable": true }),
        json!({ "progress": 0.25, "state": "cancelling" }),
        json!({ "progress": 1, "state": "succeeded", "name": "new film.mp4" }),
        json!({ "state": "failed", "error": "encodeFailed" }),
        json!({ "state": "cancelled" }),
    ] {
        let value = job(export, &own);
        for tool in [export, get] {
            assert_eq!(value_of(tool, &value), Ok(value.clone()), "{own}");
        }
    }

    let mut incomplete = job(export, &json!({}));
    incomplete
        .as_object_mut()
        .expect("an object")
        .remove("cancellable");
    for (tool, value) in [
        (export, job(WorkflowTool::ImportMedia, &json!({}))),
        (get, job(export, &json!({ "jobId": "job-2" }))),
        (get, job(WorkflowTool::ListFiles, &json!({}))),
        (get, job(export, &json!({ "path": "/private/new.mp4" }))),
        (get, job(export, &json!({ "owner": "ab".repeat(16) }))),
        (get, job(export, &json!({ "name": "/private/new.mp4" }))),
        (get, job(export, &json!({ "name": null }))),
        (
            get,
            job(export, &json!({ "error": "cannot open /private/new.mp4" })),
        ),
        (get, job(export, &json!({ "error": "a".repeat(65) }))),
        (get, job(export, &json!({ "state": "done" }))),
        (get, job(export, &json!({ "progress": 1.5 }))),
        (get, job(export, &json!({ "progress": -1 }))),
        (get, job(export, &json!({ "progress": "1" }))),
        (get, incomplete),
        (get, json!([])),
        (get, json!({})),
    ] {
        assert_eq!(
            value_of(tool, &value),
            Err(WorkflowError::InvalidResponse),
            "{value}"
        );
    }
}

#[test]
fn only_strict_presets_come_to_the_client() {
    let call = call(WorkflowTool::ListExportPresets, &json!({})).expect("a valid call");
    let value_of = |value: &Value| call.value_of(&json!({ "ok": true, "value": value }));
    let preset = json!({
        "id": "web", "name": "\u{1f3ac}".repeat(MAX_PRESET_NAME_CHARS), "container": "mp4",
        "defaultStreams": "videoAndAudio", "videoEncoder": "libx264", "audioEncoder": "aac",
    });
    for value in [
        json!({ "activePresetId": "web", "presets": [preset] }),
        json!({ "activePresetId": null, "presets": [] }),
        json!({ "activePresetId": null, "presets": vec![preset.clone(); MAX_PRESETS] }),
    ] {
        assert_eq!(value_of(&value), Ok(value.clone()));
    }
    for value in [
        json!({ "presets": [] }),
        json!({ "activePresetId": null }),
        json!({ "activePresetId": null, "presets": [], "ffmpegPath": "/private/ffmpeg" }),
        json!({ "activePresetId": null, "presets": vec![preset.clone(); MAX_PRESETS + 1] }),
        json!({
            "activePresetId": null,
            "presets": [with(preset.clone(), &json!({ "quality": {} }))],
        }),
        json!({
            "activePresetId": null,
            "presets": [with(preset, &json!({ "container": "/private" }))],
        }),
    ] {
        assert_eq!(value_of(&value), Err(WorkflowError::InvalidResponse));
    }
}

#[test]
fn only_a_known_refusal_comes_to_the_client() {
    let call = call(WorkflowTool::GetJob, &json!({ "jobId": "job-1" })).expect("a valid call");
    for (code, error) in [
        ("staleProject", WorkflowError::StaleProject),
        ("timeout", WorkflowError::Timeout),
        ("busy", WorkflowError::Busy),
        ("invalidRequest", WorkflowError::InvalidRequest),
        ("actionUnavailable", WorkflowError::ActionUnavailable),
        ("jobNotFound", WorkflowError::JobNotFound),
        ("notCancellable", WorkflowError::NotCancellable),
        // The codes of this file and an unknown text tell nothing.
        ("directExportDisabled", WorkflowError::InvalidResponse),
        ("cannot open /private/film", WorkflowError::InvalidResponse),
    ] {
        let answer = json!({ "ok": false, "error": code });
        assert_eq!(call.value_of(&answer), Err(error), "{code}");
        assert!(!error.message().is_empty());
    }
    let value = job(WorkflowTool::StartExport, &json!({}));
    for answer in [
        json!(null),
        json!({ "ok": true }),
        json!({ "ok": true, "value": null }),
        json!({ "ok": false }),
        json!({ "ok": false, "value": value }),
        json!({ "ok": false, "error": "busy", "detail": "secret" }),
        json!({ "ok": true, "value": value, "error": "busy" }),
        json!({ "ok": true, "value": value, "error": null }),
        json!([true, value, null]),
    ] {
        assert_eq!(
            call.value_of(&answer),
            Err(WorkflowError::InvalidResponse),
            "{answer}"
        );
    }
}

#[test]
fn the_page_checks_the_version_before_a_path_comes_to_the_disk_and_again_with_the_job() {
    block_on(async {
        let (input, output) = (TestDirectory::new(), TestDirectory::new());
        for (directory, name) in [
            (&input, "talk.mp4"),
            (&input, "talk.qcproj"),
            (&output, "old.mp4"),
            (&output, "old.qcproj"),
        ] {
            fs::write(directory.path.join(name), "content").expect("a file");
        }
        let (input, output) = (root_of(&input), root_of(&output));

        let (requests, mut heard) = broker();
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let (grant, _) = tokio::join!(requests.grant(), reply(&requests, &mut heard, project));
        let grant = grant.expect("the main window names a project");
        let access = Arc::new(Access::new().expect("the system gives random bytes"));
        let closed = CancellationToken::new();

        let none = McpPermissions::default();
        let files = McpPermissions {
            files: true,
            ..none
        };
        // These two have no permission for files, and the check needs none.
        let save = McpPermissions { save: true, ..none };
        let render = McpPermissions {
            render: true,
            ..none
        };
        let (no_input, no_output) = (
            WorkflowError::InputUnavailable,
            WorkflowError::OutputUnavailable,
        );
        let current = json!({ "ok": true, "value": {} });
        let stale = json!({ "ok": false, "error": "staleProject" });
        for (tool, permissions, usable, unusable, error) in [
            (
                WorkflowTool::ImportMedia,
                files,
                input.join("talk.mp4"),
                input.join("missing.mp4"),
                no_input,
            ),
            (
                WorkflowTool::OpenProject,
                files,
                input.join("talk.qcproj"),
                input.join("missing.qcproj"),
                no_input,
            ),
            (
                WorkflowTool::SaveProject,
                save,
                output.join("new.qcproj"),
                output.join("old.qcproj"),
                no_output,
            ),
            (
                WorkflowTool::StartExport,
                render,
                output.join("new.mp4"),
                output.join("old.mp4"),
                no_output,
            ),
        ] {
            let (usable, unusable) = (text_of(&usable), text_of(&unusable));
            let grant = grant.clone().with_permissions(permissions);
            let started = job(tool, &json!({}));
            let accepted = json!({ "ok": true, "value": started });
            for (path, answers, expected) in [
                // A stale call gets one answer for each path, so it learns nothing about the disk.
                (usable, vec![&stale], Err(WorkflowError::StaleProject)),
                (unusable, vec![&stale], Err(WorkflowError::StaleProject)),
                // Only the empty value passes the check.
                (
                    unusable,
                    vec![&accepted],
                    Err(WorkflowError::InvalidResponse),
                ),
                (unusable, vec![&current], Err(error)),
                // The project can change after the check.
                (
                    usable,
                    vec![&current, &stale],
                    Err(WorkflowError::StaleProject),
                ),
                (usable, vec![&current, &accepted], Ok(started.clone())),
            ] {
                let arguments = map(with(version(tool), &json!({ "path": path })));
                let (done, asked) =
                    tokio::join!(run(tool, arguments, &grant, &access, &closed), async {
                        let mut asked = Vec::new();
                        for answer in answers {
                            asked.push(reply(&requests, &mut heard, answer.clone()).await);
                        }
                        asked
                    });
                assert_eq!(done, expected, "{tool:?} {path}");
                assert!(heard.try_recv().is_err(), "{tool:?} {path}");

                // The check names no path.
                assert_eq!(asked[0]["args"], json!({}), "{tool:?}");
                for (request, operation) in asked.iter().zip([WorkflowTool::ListFiles, tool]) {
                    assert_eq!(request["operation"], json!(operation), "{tool:?}");
                    assert_eq!(request["projectId"], "one", "{tool:?}");
                    assert_eq!(request["revision"], 3, "{tool:?}");
                }
            }
        }
    });
}

#[test]
fn a_list_tells_nothing_about_the_disk_before_the_page_checked_the_version() {
    block_on(async {
        let directory = TestDirectory::new();
        let root = root_of(&directory);
        let film = root.join("talk.mp4");
        fs::write(&film, "content").expect("a file");
        let missing = root.join("missing");

        let (requests, mut heard) = broker();
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let (grant, _) = tokio::join!(requests.grant(), reply(&requests, &mut heard, project));
        let grant = grant.expect("the main window names a project");
        let access = Arc::new(Access::new().expect("the system gives random bytes"));
        let closed = CancellationToken::new();
        let tool = WorkflowTool::ListFiles;
        let arguments = |directory: &Path| {
            let own = json!({ "directory": text_of(directory) });
            map(with(version(tool), &own))
        };

        // The permissions for new files open no list.
        let refused = grant.clone().with_permissions(McpPermissions {
            save: true,
            render: true,
            ..McpPermissions::default()
        });
        let done = run(tool, arguments(&root), &refused, &access, &closed).await;
        assert_eq!(done, Err(WorkflowError::FileAccessDisabled));
        assert!(heard.try_recv().is_err());

        let grant = grant.with_permissions(McpPermissions {
            files: true,
            ..McpPermissions::default()
        });
        let current = json!({ "ok": true, "value": {} });
        let stale = json!({ "ok": false, "error": "staleProject" });
        let found = json!({
            "entries": [{ "path": text_of(&film), "kind": "media" }], "nextOffset": null,
        });
        for (directory, answer, expected) in [
            (&root, &stale, Err(WorkflowError::StaleProject)),
            (&missing, &stale, Err(WorkflowError::StaleProject)),
            (&root, &current, Ok(found)),
            (&missing, &current, Err(WorkflowError::InputUnavailable)),
        ] {
            let (done, asked) = tokio::join!(
                run(tool, arguments(directory), &grant, &access, &closed),
                reply(&requests, &mut heard, answer.clone())
            );
            assert_eq!(done, expected);
            // The page hears of no folder.
            assert_eq!(asked["args"], json!({}));
            assert!(heard.try_recv().is_err());
        }
    });
}

#[test]
fn only_a_call_that_reads_the_disk_needs_a_place_for_it() {
    static NO_PLACE: Semaphore = Semaphore::const_new(0);
    block_on(async {
        let (requests, mut heard) = broker();
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let (grant, _) = tokio::join!(requests.grant(), reply(&requests, &mut heard, project));
        let grant = grant.expect("the main window names a project");
        let grant = grant.with_permissions(McpPermissions {
            files: true,
            save: true,
            recognize: true,
            render: true,
            ..McpPermissions::default()
        });
        let access = Arc::new(Access::new().expect("the system gives random bytes"));
        let closed = CancellationToken::new();

        let speech = job(WorkflowTool::StartTranscription, &json!({}));
        let presets = json!({ "activePresetId": null, "presets": [] });
        for (tool, value, expected) in [
            (WorkflowTool::StartTranscription, &speech, Ok(&speech)),
            (WorkflowTool::GetJob, &speech, Ok(&speech)),
            (WorkflowTool::CancelJob, &speech, Ok(&speech)),
            (WorkflowTool::ListExportPresets, &presets, Ok(&presets)),
            // The page only checks the version of these, and no job starts.
            (WorkflowTool::ListFiles, &json!({}), Err(())),
            (WorkflowTool::ImportMedia, &json!({}), Err(())),
            (WorkflowTool::OpenProject, &json!({}), Err(())),
            (WorkflowTool::SaveProject, &json!({}), Err(())),
            (WorkflowTool::StartExport, &json!({}), Err(())),
        ] {
            let arguments = map(with(version(tool), &own_of(tool)));
            let answer = json!({ "ok": true, "value": value });
            let (done, asked) = tokio::join!(
                run_with(&NO_PLACE, tool, arguments, &grant, &access, &closed),
                reply(&requests, &mut heard, answer)
            );
            let expected = expected.cloned().map_err(|()| WorkflowError::Busy);
            let operation = if expected.is_ok() {
                tool
            } else {
                WorkflowTool::ListFiles
            };
            assert_eq!(done, expected, "{tool:?}");
            assert_eq!(asked["operation"], json!(operation), "{tool:?}");
            assert!(heard.try_recv().is_err(), "{tool:?}");
        }
    });
}

#[test]
fn work_on_the_disk_keeps_its_place_when_its_client_is_gone() {
    static PLACE: Semaphore = Semaphore::const_new(1);
    block_on(async {
        let (start, started) = tokio::sync::oneshot::channel();
        // The drop of `release` ends the work too, so a test that fails leaves no thread behind.
        let (release, released) = std::sync::mpsc::channel::<()>();
        let call = tokio::spawn(on_disk(&PLACE, move || {
            let _ = start.send(());
            let _ = released.recv();
        }));
        started.await.expect("the work starts");
        assert_eq!(on_disk(&PLACE, || ()).await, Err(WorkflowError::Busy));

        call.abort();
        assert!(call.await.expect_err("nobody waits").is_cancelled());
        assert_eq!(on_disk(&PLACE, || ()).await, Err(WorkflowError::Busy));

        drop(release);
        let place = tokio::time::timeout(TEST_LIMIT, PLACE.acquire()).await;
        drop(place.expect("the work ends in time").expect("it is open"));
        assert_eq!(on_disk(&PLACE, || 7).await, Ok(7));
    });
}

#[test]
fn a_call_comes_to_the_page_only_with_its_permission_and_for_its_project() {
    block_on(async {
        let (requests, mut heard) = broker();
        let project = json!({ "ok": true, "value": { "projectId": "one", "revision": 1 } });
        let (grant, _) = tokio::join!(requests.grant(), reply(&requests, &mut heard, project));
        let grant = grant.expect("the main window names a project");
        let access = Arc::new(Access::new().expect("the system gives random bytes"));
        let closed = CancellationToken::new();
        let tool = WorkflowTool::StartTranscription;
        let arguments = || map(with(version(tool), &own_of(tool)));

        // The permission comes first, so a client hears of it also with other arguments.
        for arguments in [arguments(), Map::new()] {
            let done = run(tool, arguments, &grant, &access, &closed).await;
            assert_eq!(done, Err(WorkflowError::TranscriptionDisabled));
        }
        let grant = grant.with_permissions(McpPermissions {
            recognize: true,
            ..McpPermissions::default()
        });
        let mut other = arguments();
        other.insert("projectId".to_owned(), json!("two"));
        for (arguments, error) in [
            (Map::new(), WorkflowError::InvalidRequest),
            (other, WorkflowError::StaleProject),
        ] {
            let done = run(tool, arguments, &grant, &access, &closed).await;
            assert_eq!(done, Err(error));
        }
        assert!(heard.try_recv().is_err());

        let started = job(tool, &json!({ "cancellable": true }));
        for (tool, revision) in [(tool, Some(3)), (WorkflowTool::GetJob, None)] {
            let own = own_of(tool);
            let answer = json!({ "ok": true, "value": started });
            let (done, mut asked) = tokio::join!(
                run(
                    tool,
                    map(with(version(tool), &own)),
                    &grant,
                    &access,
                    &closed
                ),
                reply(&requests, &mut heard, answer)
            );
            assert_eq!(done, Ok(started.clone()));
            assert!(asked["expiresAtMs"].take().is_u64());
            let mut expected = json!({
                "tool": "workflow", "operation": tool, "projectId": "one", "args": own,
                "owner": access.owner(), "expiresAtMs": null,
            });
            if let Some(revision) = revision {
                expected["revision"] = json!(revision);
            }
            assert_eq!(asked, expected);
        }
    });
}
