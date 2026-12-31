//! The actions of a client on the editor: their permissions, their arguments and their results.
//!
//! The page of the main window does an action. It tests the request again, with the project that is
//! open then (`src/features/mcpProject/action.ts`). `project` passes the request on, one time at most.
//!
//! The error of a parser can quote what it read, so none leaves this file. The types that hold a text
//! of a client or of the page have no `Debug`.

use super::project::{McpPermissions, ProjectError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

/// The largest integer that a number of the page holds exactly.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The most UTF-16 units of an ID, which is how the page counts them.
const MAX_ID_UNITS: usize = 200;

/// The most characters of the name of a segment (ADR 065).
const MAX_NAME_CHARS: usize = 80;

/// The most segments of one reorder.
const MAX_REORDER: usize = 250;

/// The text of a refused value. Nobody sees it, because each parse drops its error.
const REFUSED: &str = "not valid";

/// Why an action did not run, or why nobody knows whether it ran. No code carries a text of the client
/// or of the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ActionError {
    InvalidRequest,
    /// The request names a project or a revision that is not the current one.
    StaleProject,
    ClipNotFound,
    ReaderDisposed,
    /// The user or another task holds the editor, or too many requests wait.
    Busy,
    InvalidEdit,
    SegmentNotFound,
    HistoryUnavailable,
    ActionUnavailable,
    /// No answer came in time. When the main window had the request already, it can still act.
    Timeout,
    RangeOutOfBounds,
    // The main window cannot send the codes from here on.
    #[serde(skip_deserializing)]
    ControlDisabled,
    #[serde(skip_deserializing)]
    EditDisabled,
    #[serde(skip_deserializing)]
    ExportDisabled,
    /// The request could not go to the main window.
    #[serde(skip_deserializing)]
    Unavailable,
    /// The main window answered, but not with a result of this action.
    #[serde(skip_deserializing)]
    InvalidResponse,
}

impl ActionError {
    /// The text for a client, which can show it to its model.
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => {
                "The arguments are not valid. Compare them with the input schema of the tool, and \
                 give only the fields that this action needs."
            }
            Self::StaleProject => ProjectError::StaleProject.message(),
            Self::ClipNotFound => ProjectError::ClipNotFound.message(),
            Self::ReaderDisposed | Self::Unavailable => "QuipClip cannot do this now.",
            Self::Busy => {
                "QuipClip is busy, for example because the user has marked a start with no end yet. \
                 Nothing ran. Try again later, or ask the user to finish."
            }
            Self::InvalidEdit => {
                "The timeline does not allow this edit. The end of a segment must come after its \
                 start, and both must be inside the media of their clips. A name must be a short \
                 visible text. A reorder needs each segment of the export exactly once."
            }
            Self::SegmentNotFound => {
                "The project has no segment with this ID. Call get_project to read the segments."
            }
            Self::HistoryUnavailable => {
                "The last step is not an edit of this access. You cannot undo or redo a step of the \
                 user or of another client."
            }
            Self::ActionUnavailable => {
                "QuipClip cannot do this in its present state. Call get_project to see the state."
            }
            Self::Timeout => {
                "QuipClip did not answer in time, and the action can still have run. Call \
                 get_project to see the state before you ask for it again."
            }
            Self::RangeOutOfBounds => "The time is at or after the end of the clip.",
            Self::ControlDisabled => {
                "The user did not allow playback control. If you need it, ask the user to turn the \
                 access off and on again in the AI window of QuipClip with playback control allowed."
            }
            Self::EditDisabled => {
                "The user did not allow edits. If you need them, ask the user to turn the access off \
                 and on again in the AI window of QuipClip with edits allowed."
            }
            Self::ExportDisabled => {
                "The user did not allow the export panel. If you need it, ask the user to turn the \
                 access off and on again in the AI window of QuipClip with the export allowed."
            }
            Self::InvalidResponse => {
                "QuipClip gave no valid result, and the action can still have run. Call get_project \
                 to see the state before you ask for it again."
            }
        }
    }
}

/// A tool that acts on the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionTool {
    ControlPlayback,
    SelectSegment,
    EditSegment,
    OpenExport,
}

impl ActionTool {
    /// Refuses the tool when the user did not allow it at the start.
    pub(super) fn check(self, permissions: McpPermissions) -> Result<(), ActionError> {
        let (is_allowed, error) = match self {
            Self::ControlPlayback | Self::SelectSegment => {
                (permissions.control, ActionError::ControlDisabled)
            }
            Self::EditSegment => (permissions.edit, ActionError::EditDisabled),
            Self::OpenExport => (permissions.export, ActionError::ExportDisabled),
        };
        if is_allowed {
            Ok(())
        } else {
            Err(error)
        }
    }

    /// The arguments of the tool for a client. The schema has no reference and no alternative at its
    /// top, because some clients cannot read them. So it lists the fields of all actions together, and
    /// the text of `action` tells which ones an action needs. [`ActionCall::parse`] is the real check.
    pub(super) fn input_schema(self) -> Map<String, Value> {
        let clip_id = json!({
            "type": "string",
            "description": "The ID of a clip from get_project.",
        });
        let point = |description: &str| {
            json!({
                "type": "object",
                "description": description,
                "properties": {
                    "clipId": clip_id,
                    "pts": {
                        "type": "string",
                        "pattern": "^(0|-?[1-9][0-9]*)$",
                        "description": "An exact source PTS: an integer in a decimal string, in \
                                        ticks of the timeBase of the media of this clip. It is not \
                                        a number and not a time in milliseconds.",
                    },
                },
                "required": ["clipId", "pts"],
                "additionalProperties": false,
            })
        };
        let (mut properties, needed) = match self {
            Self::ControlPlayback => (
                json!({
                    "action": {
                        "type": "string",
                        "enum": [
                            "play", "pause", "seek", "selectClip", "stepForward", "stepBackward",
                        ],
                        "description": "seek needs clipId and atMs. selectClip needs clipId alone. \
                                        The other actions take no other field.",
                    },
                    "clipId": clip_id,
                    "atMs": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": MAX_SAFE_INTEGER,
                        "description": "Only for seek: the time in milliseconds from the startPts \
                                        of the media of the clip.",
                    },
                }),
                "action",
            ),
            Self::SelectSegment => (
                json!({
                    "segmentId": {
                        "type": "string",
                        "description": "The ID of a segment from get_project.",
                    },
                }),
                "segmentId",
            ),
            Self::EditSegment => (
                json!({
                    "action": {
                        "type": "string",
                        "enum": ["create", "update", "delete", "reorder", "undo", "redo"],
                        "description": "create needs start and end, and can have a name. update \
                                        needs segmentId and at least one of start, end and name. \
                                        delete needs segmentId alone. reorder needs segmentIds \
                                        alone. undo and redo take no other field.",
                    },
                    "segmentId": {
                        "type": "string",
                        "description": "Only for update and delete: the ID of a segment from \
                                        get_project.",
                    },
                    "start": point("The first point of the segment, which is part of it."),
                    "end": point("The end of the segment, which is not part of it."),
                    "name": {
                        "type": "string",
                        "maxLength": MAX_NAME_CHARS,
                        "description": "The name of the segment. In an update, an empty text \
                                        removes the name.",
                    },
                    "segmentIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": MAX_REORDER,
                        "uniqueItems": true,
                        "description": "Only for reorder: the IDs of all segments of the export, \
                                        each one once, in the new order.",
                    },
                }),
                "action",
            ),
            Self::OpenExport => (
                json!({
                    "scope": {
                        "type": "string",
                        "enum": ["all", "selected"],
                        "description": "all is each segment of the export. selected is only the \
                                        ones that are selected in QuipClip.",
                    },
                }),
                "scope",
            ),
        };
        properties["projectId"] = json!({
            "type": "string",
            "description": "The projectId from get_project.",
        });
        properties["revision"] = json!({
            "type": "integer",
            "minimum": 0,
            "maximum": MAX_SAFE_INTEGER,
            "description": "The revision from get_project, or from the answer of the last edit.",
        });
        Map::from_iter([
            ("type".to_owned(), json!("object")),
            ("properties".to_owned(), properties),
            (
                "required".to_owned(),
                json!(["projectId", "revision", needed]),
            ),
            ("additionalProperties".to_owned(), json!(false)),
        ])
    }
}

/// Reads `raw` only when it has the one form that `T` writes. Serde alone also takes a list for an
/// object, an object for the name of a variant, and a null for an absent field.
fn read_exact<T: DeserializeOwned + Serialize>(raw: &Value) -> Option<T> {
    let value = T::deserialize(raw).ok()?;
    let is_exact = serde_json::to_value(&value).is_ok_and(|written| written == *raw);
    is_exact.then_some(value)
}

/// The ID of a project, a clip or a segment.
#[derive(PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Id(String);

impl TryFrom<String> for Id {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = (1..=MAX_ID_UNITS).contains(&text.encode_utf16().count());
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

/// An integer from 0 that the page can hold exactly.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64")]
struct SafeInteger(u64);

impl TryFrom<u64> for SafeInteger {
    type Error = &'static str;

    fn try_from(number: u64) -> Result<Self, Self::Error> {
        let is_valid = number <= MAX_SAFE_INTEGER;
        is_valid.then_some(Self(number)).ok_or(REFUSED)
    }
}

/// A PTS as the page writes it: the one decimal form of a signed integer of 64 bits.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "String")]
struct PtsText(String);

impl TryFrom<String> for PtsText {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = text
            .parse::<i64>()
            .is_ok_and(|ticks| ticks.to_string() == text);
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

/// A name of a segment, or an empty text. The timeline applies the whole rule of a name.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "String")]
struct Name(String);

impl TryFrom<String> for Name {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let is_valid = text.chars().count() <= MAX_NAME_CHARS;
        is_valid.then_some(Self(text)).ok_or(REFUSED)
    }
}

/// The segments of a reorder, each one once.
#[derive(Serialize, Deserialize)]
#[serde(try_from = "Vec<Id>")]
struct Order(Vec<Id>);

impl TryFrom<Vec<Id>> for Order {
    type Error = &'static str;

    fn try_from(ids: Vec<Id>) -> Result<Self, Self::Error> {
        let is_valid = (1..=MAX_REORDER).contains(&ids.len())
            && ids.iter().collect::<HashSet<_>>().len() == ids.len();
        is_valid.then_some(Self(ids)).ok_or(REFUSED)
    }
}

/// One edge of a segment.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EditPoint {
    clip_id: Id,
    pts: PtsText,
}

// The braces of an action with no field are necessary: without them, serde does not refuse the fields
// of another action beside it.

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Playback {
    Play {},
    Pause {},
    Seek { clip_id: Id, at_ms: SafeInteger },
    SelectClip { clip_id: Id },
    StepForward {},
    StepBackward {},
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    segment_id: Id,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Edit {
    Create {
        start: EditPoint,
        end: EditPoint,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<Name>,
    },
    Update {
        segment_id: Id,
        #[serde(skip_serializing_if = "Option::is_none")]
        start: Option<EditPoint>,
        #[serde(skip_serializing_if = "Option::is_none")]
        end: Option<EditPoint>,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<Name>,
    },
    Delete {
        segment_id: Id,
    },
    Reorder {
        segment_ids: Order,
    },
    Undo {},
    Redo {},
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Scope {
    All,
    Selected,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    scope: Scope,
}

/// An action as the page takes it: its fields, with the name of the tool beside them.
#[derive(Serialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
enum Action {
    ControlPlayback(Playback),
    SelectSegment(Selection),
    EditSegment(Edit),
    OpenExport(Export),
}

/// One valid call of an [`ActionTool`].
pub(super) struct ActionCall {
    project_id: Id,
    revision: SafeInteger,
    action: Action,
}

impl ActionCall {
    /// Reads the arguments of a client. It gives none for a missing field, for a field that the action
    /// does not have, and for a value of another form or outside its limits.
    pub(super) fn parse(tool: ActionTool, mut arguments: Map<String, Value>) -> Option<Self> {
        // The schema has no null. Serde would take one for a field that is absent, although a client
        // can mean the end of a name with it.
        if arguments.values().any(Value::is_null) {
            return None;
        }
        let project_id = serde_json::from_value(arguments.remove("projectId")?).ok()?;
        let revision = serde_json::from_value(arguments.remove("revision")?).ok()?;
        let own = Value::Object(arguments);
        let action = match tool {
            ActionTool::ControlPlayback => read_exact(&own).map(Action::ControlPlayback),
            ActionTool::SelectSegment => read_exact(&own).map(Action::SelectSegment),
            ActionTool::EditSegment => read_exact(&own).map(Action::EditSegment),
            ActionTool::OpenExport => read_exact(&own).map(Action::OpenExport),
        }?;
        let changes_nothing = matches!(
            action,
            Action::EditSegment(Edit::Update {
                start: None,
                end: None,
                name: None,
                ..
            })
        );
        (!changes_nothing).then_some(Self {
            project_id,
            revision,
            action,
        })
    }

    pub(super) fn is_for(&self, project_id: &str) -> bool {
        self.project_id.0 == project_id
    }

    /// The flat request for the page. A field that the client left out is absent. `owner` and
    /// `expires_at_ms` come from this process alone: the arguments cannot have them.
    pub(super) fn request(&self, owner: &str, expires_at_ms: u64) -> Value {
        // These types always serialize. The page refuses the request that a failure would leave.
        let mut request = serde_json::to_value(&self.action).unwrap_or_default();
        request["projectId"] = json!(self.project_id);
        request["revision"] = json!(self.revision);
        request["owner"] = json!(owner);
        request["expiresAtMs"] = json!(expires_at_ms);
        request
    }

    /// The result of the page, when it has exactly the form of a result of this action. Everything else
    /// is an error with no text of the page.
    pub(super) fn outcome_of(&self, answer: &Value) -> Result<Outcome, ActionError> {
        match read_exact(answer) {
            Some(Answer {
                ok: true,
                value: Some(outcome),
                error: None,
            }) if self.can_give(&outcome) => Ok(outcome),
            Some(Answer {
                ok: false,
                value: None,
                error: Some(error),
            }) => Err(error),
            _ => Err(ActionError::InvalidResponse),
        }
    }

    /// Only an edit gives a later revision and tells whether it changed something. The ID of a segment
    /// is the one of the request, or the new one of a create.
    fn can_give(&self, outcome: &Outcome) -> bool {
        let is_edit = matches!(self.action, Action::EditSegment(_));
        let has_its_revision = if is_edit {
            outcome.revision >= self.revision
        } else {
            outcome.revision == self.revision
        };
        let has_its_segment = match (&outcome.segment_id, &self.action) {
            (None, _) | (Some(_), Action::EditSegment(Edit::Create { .. })) => true,
            (
                Some(id),
                Action::SelectSegment(Selection { segment_id })
                | Action::EditSegment(Edit::Update { segment_id, .. } | Edit::Delete { segment_id }),
            ) => id == segment_id,
            (Some(_), _) => false,
        };
        outcome.accepted
            && outcome.project_id == self.project_id
            && has_its_revision
            && has_its_segment
            && (is_edit || outcome.changed.is_none())
    }
}

/// The result of the page for a request that it took.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ActionError>,
}

/// What a client learns about an action that the page accepted.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Outcome {
    project_id: Id,
    revision: SafeInteger,
    accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    segment_id: Option<Id>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same contract in the main window.
    const PAGE: &str = include_str!("../../../src/features/mcpProject/action.ts");

    const TOOLS: [(ActionTool, &str); 4] = [
        (ActionTool::ControlPlayback, "control_playback"),
        (ActionTool::SelectSegment, "select_segment"),
        (ActionTool::EditSegment, "edit_segment"),
        (ActionTool::OpenExport, "open_export"),
    ];

    fn with(mut base: Value, own: &Value) -> Value {
        for (name, value) in own.as_object().expect("an object") {
            base[name] = value.clone();
        }
        base
    }

    fn parse(tool: ActionTool, arguments: Value) -> Option<ActionCall> {
        match arguments {
            Value::Object(arguments) => ActionCall::parse(tool, arguments),
            _ => panic!("no object"),
        }
    }

    /// A call for revision 3 of the project `one`.
    fn call(tool: ActionTool, own: &Value) -> Option<ActionCall> {
        parse(
            tool,
            with(json!({ "projectId": "one", "revision": 3 }), own),
        )
    }

    fn point(pts: &str) -> Value {
        json!({ "clipId": "clip", "pts": pts })
    }

    #[test]
    fn the_page_gets_exactly_the_fields_of_the_action() {
        let [control, select, edit, export] = TOOLS;
        let owner = "ab".repeat(16);
        let ids: Vec<String> = (0..MAX_REORDER).map(|index| index.to_string()).collect();
        for ((tool, name), own) in [
            (control, json!({ "action": "play" })),
            (control, json!({ "action": "pause" })),
            (
                control,
                json!({ "action": "seek", "clipId": "clip", "atMs": MAX_SAFE_INTEGER }),
            ),
            (control, json!({ "action": "selectClip", "clipId": "clip" })),
            (control, json!({ "action": "stepForward" })),
            (control, json!({ "action": "stepBackward" })),
            (select, json!({ "segmentId": "a".repeat(MAX_ID_UNITS) })),
            (
                edit,
                json!({ "action": "create", "start": point("-5"), "end": point("0") }),
            ),
            (
                edit,
                json!({
                    "action": "create", "name": "\u{1f3ac}".repeat(MAX_NAME_CHARS),
                    "start": point("9007199254740993"), "end": point("9223372036854775807"),
                }),
            ),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "start": point("5") }),
            ),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "end": point("5") }),
            ),
            // The page makes the end of the name out of the empty text.
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "name": "" }),
            ),
            (edit, json!({ "action": "delete", "segmentId": "s" })),
            (edit, json!({ "action": "reorder", "segmentIds": ids })),
            (edit, json!({ "action": "undo" })),
            (edit, json!({ "action": "redo" })),
            (export, json!({ "scope": "all" })),
            (export, json!({ "scope": "selected" })),
        ] {
            let call = call(tool, &own).unwrap_or_else(|| panic!("{own} is valid"));
            assert!(call.is_for("one") && !call.is_for("two"));
            let common = json!({
                "tool": name, "projectId": "one", "revision": 3,
                "owner": owner, "expiresAtMs": 7,
            });
            assert_eq!(call.request(&owner, 7), with(common, &own));
        }
    }

    #[test]
    fn arguments_outside_the_contract_make_no_call() {
        let [(control, _), (select, _), (edit, _), (export, _)] = TOOLS;
        let create = |own: Value| {
            let base = json!({ "action": "create", "start": point("0"), "end": point("5") });
            with(base, &own)
        };
        let ids = |count: usize| -> Vec<String> { (0..count).map(|id| id.to_string()).collect() };
        for (tool, own) in [
            (control, json!({})),
            (control, json!({ "action": "toggle" })),
            (control, json!({ "action": "play", "clipId": "clip" })),
            (control, json!({ "action": "play", "clipId": null })),
            (control, json!({ "action": "pause", "atMs": 5 })),
            (control, json!({ "action": "seek", "clipId": "clip" })),
            (control, json!({ "action": "seek", "atMs": 5 })),
            (
                control,
                json!({ "action": "seek", "clipId": "clip", "atMs": -1 }),
            ),
            (
                control,
                json!({ "action": "seek", "clipId": "clip", "atMs": 1.5 }),
            ),
            (
                control,
                json!({ "action": "seek", "clipId": "clip", "atMs": "5" }),
            ),
            (
                control,
                json!({ "action": "seek", "clipId": "clip", "atMs": MAX_SAFE_INTEGER + 1 }),
            ),
            (
                control,
                json!({ "action": "selectClip", "clipId": "clip", "atMs": 0 }),
            ),
            (control, json!({ "action": "selectClip", "clipId": "" })),
            (select, json!({})),
            (select, json!({ "segmentId": 1 })),
            (select, json!({ "segmentId": "s", "clipId": "clip" })),
            (
                select,
                json!({ "segmentId": "\u{1f3ac}".repeat(MAX_ID_UNITS / 2 + 1) }),
            ),
            (edit, json!({ "action": "create", "start": point("0") })),
            (edit, create(json!({ "segmentId": "s" }))),
            (
                edit,
                create(json!({ "name": "a".repeat(MAX_NAME_CHARS + 1) })),
            ),
            (
                edit,
                create(json!({ "end": { "clipId": "clip", "pts": 5 } })),
            ),
            (
                edit,
                create(json!({ "end": { "clipId": "clip", "pts": "5", "ms": 5 } })),
            ),
            (edit, create(json!({ "end": { "pts": "5" } }))),
            (edit, create(json!({ "end": point("") }))),
            (edit, create(json!({ "end": point("+5") }))),
            (edit, create(json!({ "end": point("05") }))),
            (edit, create(json!({ "start": point("-0") }))),
            (edit, create(json!({ "end": point("5.0") }))),
            (edit, create(json!({ "end": point("9223372036854775808") }))),
            (edit, json!({ "action": "update", "segmentId": "s" })),
            (edit, json!({ "action": "update", "name": "Name" })),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "name": null }),
            ),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "start": point("5"), "name": null }),
            ),
            (
                edit,
                json!({ "action": "delete", "segmentId": "s", "name": "Name" }),
            ),
            (edit, json!({ "action": "delete", "segmentIds": ["s"] })),
            (edit, json!({ "action": "reorder", "segmentIds": [] })),
            (
                edit,
                json!({ "action": "reorder", "segmentIds": ["s", "s"] }),
            ),
            (edit, json!({ "action": "reorder", "segmentIds": [""] })),
            (
                edit,
                json!({ "action": "reorder", "segmentIds": ids(MAX_REORDER + 1) }),
            ),
            (edit, json!({ "action": "undo", "segmentId": "s" })),
            (export, json!({})),
            (export, json!({ "scope": "none" })),
            (
                export,
                json!({ "scope": "all", "path": "/private/film.mp4" }),
            ),
            // Serde alone takes a list for a point and an object for the name of a variant.
            (edit, create(json!({ "start": ["clip", "0"] }))),
            (edit, create(json!({ "end": ["clip", "5"] }))),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "start": ["clip", "5"] }),
            ),
            (
                edit,
                json!({ "action": "update", "segmentId": "s", "end": ["clip", "5"] }),
            ),
            (edit, json!({ "action": { "undo": null } })),
            (control, json!({ "action": { "play": null } })),
            (export, json!({ "scope": { "all": null } })),
            (export, json!({ "scope": { "selected": null } })),
            (export, json!({ "scope": ["all"] })),
        ] {
            assert!(call(tool, &own).is_none(), "{own}");
        }

        // The fields that only this process adds, the one of the bridge, and the version.
        for (tool, own) in [
            (control, json!({ "action": "play" })),
            (select, json!({ "segmentId": "s" })),
            (edit, json!({ "action": "undo" })),
            (export, json!({ "scope": "all" })),
        ] {
            for other in [
                json!({ "owner": "ab".repeat(16) }),
                json!({ "expiresAtMs": 7 }),
                json!({ "tool": "open_export" }),
                json!({ "connectionId": "ab".repeat(16) }),
                json!({ "projectId": "" }),
                json!({ "projectId": null }),
                json!({ "projectId": 1 }),
                json!({ "revision": null }),
                json!({ "revision": -1 }),
                json!({ "revision": 1.5 }),
                json!({ "revision": "3" }),
                json!({ "revision": MAX_SAFE_INTEGER + 1 }),
            ] {
                assert!(call(tool, &with(own.clone(), &other)).is_none(), "{other}");
            }
            for version in [json!({ "projectId": "one" }), json!({ "revision": 3 })] {
                assert!(parse(tool, with(version, &own)).is_none(), "{own}");
            }
        }
    }

    #[test]
    fn only_a_strict_result_of_the_action_confirms_it() {
        let [(control, _), (select, _), (edit, _), (export, _)] = TOOLS;
        let seek = json!({ "action": "seek", "clipId": "clip", "atMs": 5 });
        let segment = json!({ "segmentId": "s" });
        let create = json!({ "action": "create", "start": point("0"), "end": point("5") });
        let delete = json!({ "action": "delete", "segmentId": "s" });
        let undo = json!({ "action": "undo" });
        let all = json!({ "scope": "all" });
        let accepted = |own: Value| {
            let base = json!({ "projectId": "one", "revision": 3, "accepted": true });
            with(base, &own)
        };
        for (tool, own, value) in [
            (control, &seek, accepted(json!({}))),
            (select, &segment, accepted(json!({ "segmentId": "s" }))),
            (
                edit,
                &create,
                accepted(json!({ "revision": 4, "changed": true, "segmentId": "new" })),
            ),
            (
                edit,
                &delete,
                accepted(json!({ "changed": false, "segmentId": "s" })),
            ),
            (
                edit,
                &undo,
                accepted(json!({ "revision": 9, "changed": true })),
            ),
            (export, &all, accepted(json!({}))),
        ] {
            let call = call(tool, own).expect("a valid call");
            let outcome = call.outcome_of(&json!({ "ok": true, "value": value }));
            assert_eq!(json!(outcome.expect("it is confirmed")), value);
        }

        for (tool, own, value) in [
            (control, &seek, accepted(json!({ "accepted": false }))),
            (control, &seek, accepted(json!({ "projectId": "two" }))),
            (control, &seek, accepted(json!({ "revision": 2 }))),
            // Only an edit changes the revision.
            (control, &seek, accepted(json!({ "revision": 4 }))),
            (control, &seek, accepted(json!({ "changed": true }))),
            (control, &seek, accepted(json!({ "segmentId": "s" }))),
            (control, &seek, accepted(json!({ "path": "secret" }))),
            (
                control,
                &seek,
                json!({ "projectId": "one", "accepted": true }),
            ),
            (select, &segment, accepted(json!({ "segmentId": "other" }))),
            (edit, &create, accepted(json!({ "revision": 2 }))),
            (edit, &create, accepted(json!({ "segmentId": "" }))),
            (
                edit,
                &create,
                accepted(json!({ "segmentId": "a".repeat(MAX_ID_UNITS + 1) })),
            ),
            (edit, &create, accepted(json!({ "changed": "yes" }))),
            (edit, &create, accepted(json!({ "changed": null }))),
            (edit, &create, accepted(json!({ "segmentId": null }))),
            // The values of the fields in their order.
            (edit, &create, json!(["one", 4, true, true, "new"])),
            (control, &seek, json!(["one", 3, true, null, null])),
            (
                edit,
                &create,
                accepted(json!({ "revision": MAX_SAFE_INTEGER + 1 })),
            ),
            (edit, &delete, accepted(json!({ "segmentId": "other" }))),
            (edit, &undo, accepted(json!({ "segmentId": "s" }))),
            (export, &all, accepted(json!({ "jobId": "secret" }))),
        ] {
            let call = call(tool, own).expect("a valid call");
            let outcome = call.outcome_of(&json!({ "ok": true, "value": value }));
            assert_eq!(outcome.err(), Some(ActionError::InvalidResponse), "{value}");
        }

        let call = call(control, &seek).expect("a valid call");
        let value = accepted(json!({}));
        for (answer, error) in [
            (json!({ "ok": false, "error": "busy" }), ActionError::Busy),
            // The codes of this file and an unknown text tell nothing.
            (
                json!({ "ok": false, "error": "editDisabled" }),
                ActionError::InvalidResponse,
            ),
            (
                json!({ "ok": false, "error": "cannot open /private/film.mp4" }),
                ActionError::InvalidResponse,
            ),
            (
                json!({ "ok": false, "error": "busy", "detail": "secret" }),
                ActionError::InvalidResponse,
            ),
            (json!({ "ok": false }), ActionError::InvalidResponse),
            (
                json!({ "ok": false, "value": value }),
                ActionError::InvalidResponse,
            ),
            (
                json!({ "ok": true, "value": value, "error": "busy" }),
                ActionError::InvalidResponse,
            ),
            (json!({ "ok": true }), ActionError::InvalidResponse),
            (json!({ "value": value }), ActionError::InvalidResponse),
            (json!(null), ActionError::InvalidResponse),
            // Another form of the answer or of the code, which serde alone takes.
            (json!([true, value, null]), ActionError::InvalidResponse),
            (json!([false, null, "busy"]), ActionError::InvalidResponse),
            (
                json!({ "ok": false, "error": { "busy": null } }),
                ActionError::InvalidResponse,
            ),
            (
                json!({ "ok": true, "value": value, "error": null }),
                ActionError::InvalidResponse,
            ),
            (
                json!({ "ok": false, "value": null, "error": "busy" }),
                ActionError::InvalidResponse,
            ),
        ] {
            assert_eq!(call.outcome_of(&answer).err(), Some(error), "{answer}");
        }
    }

    #[test]
    fn each_permission_opens_its_own_tools_alone() {
        let refusals = |permissions| TOOLS.map(|(tool, _)| tool.check(permissions).err());
        let control = Some(ActionError::ControlDisabled);
        let edit = Some(ActionError::EditDisabled);
        let export = Some(ActionError::ExportDisabled);
        let none = McpPermissions::default();
        for (permissions, expected) in [
            (none, [control, control, edit, export]),
            (
                McpPermissions {
                    media: true,
                    ..none
                },
                [control, control, edit, export],
            ),
            (
                McpPermissions {
                    control: true,
                    ..none
                },
                [None, None, edit, export],
            ),
            (
                McpPermissions { edit: true, ..none },
                [control, control, None, export],
            ),
            (
                McpPermissions {
                    export: true,
                    ..none
                },
                [control, control, edit, None],
            ),
        ] {
            assert_eq!(refusals(permissions), expected, "{permissions:?}");
        }
    }

    /// The texts in quotes in the part of [`PAGE`] between `start` and `end`, in order of the alphabet.
    fn page_list(start: &str, end: char) -> Vec<&'static str> {
        let (_, list) = PAGE.split_once(start).expect("the page has the list");
        let (list, _) = list.split_once(end).expect("the list ends");
        let mut texts: Vec<_> = list.split('"').skip(1).step_by(2).collect();
        texts.sort_unstable();
        texts
    }

    #[test]
    fn the_schemas_have_the_fields_and_the_limits_that_the_page_reads() {
        for (tool, name) in TOOLS {
            let schema = Value::Object(tool.input_schema());
            assert_eq!(schema["type"], "object", "{name}");
            assert_eq!(schema["additionalProperties"], false, "{name}");
            let mut fields = page_list(&format!("  {name}: ["), ']');
            fields.extend(["projectId", "revision"]);
            fields.sort_unstable();
            let properties = schema["properties"].as_object().expect("the arguments");
            let mut arguments: Vec<&str> = properties.keys().map(String::as_str).collect();
            arguments.sort_unstable();
            assert_eq!(arguments, fields, "{name}");
            for field in schema["required"].as_array().expect("a list") {
                let field = field.as_str().expect("a name");
                assert!(properties.contains_key(field), "{name} {field}");
            }
            // A client that cannot follow a reference would lose the type of an edit point.
            assert!(!schema.to_string().contains("$ref"), "{name}");
        }
        assert!(PAGE.contains(&format!("MCP_MAX_REORDER_SEGMENTS = {MAX_REORDER};")));
        assert!(PAGE.contains(&format!("MAX_ID_TEXT = {MAX_ID_UNITS};")));
    }

    #[test]
    fn the_refusals_of_the_page_are_the_only_ones_that_it_can_send() {
        let codes = page_list("export type McpActionErrorCode =", ';');
        assert_eq!(codes.len(), 11);
        for code in codes {
            let error: ActionError = serde_json::from_value(json!(code)).expect("a known code");
            assert_eq!(json!(error), json!(code));
        }
        for (error, code) in [
            (ActionError::ControlDisabled, "controlDisabled"),
            (ActionError::EditDisabled, "editDisabled"),
            (ActionError::ExportDisabled, "exportDisabled"),
            (ActionError::Unavailable, "unavailable"),
            (ActionError::InvalidResponse, "invalidResponse"),
        ] {
            assert_eq!(json!(error), json!(code));
            assert!(serde_json::from_value::<ActionError>(json!(code)).is_err());
        }
    }
}
