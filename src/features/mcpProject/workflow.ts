/**
 * The file and job requests of the MCP server in the main window (ADR 121): the test of such a request at
 * the boundary, and the jobs that it starts.
 *
 * Only Rust makes these requests. It checked the permission, and it put the real path of a file in the
 * place of the name that the client sent. As for an action, it adds `owner`, the opaque name of the access,
 * and `expiresAtMs`. The tests of the project, of the revision and of the time and the start of a job run
 * with no wait between them.
 *
 * - A request that changes something starts a job and answers at once. The client asks for the state of the
 *   job later. A job goes on when the revision changes, when the server stops and when its client leaves.
 * - Only the access that started a job can read or cancel it, for the same project and the same start of the
 *   server.
 * - A job tells a short code for a failure. No path and no message of an error leaves this module.
 * - Only the list of the presets waits, because the page can have no settings yet. The tests of the request
 *   and of the start of the server run again after that wait.
 *
 * The module knows no store and no component. The shell gives the functions that do the work.
 */

import type { McpProjectReader } from "./reader";
import type { McpProjectVersion } from "./types";

/** The `tool` of each request of this module. No client can send it. */
export const MCP_WORKFLOW_TOOL = "workflow";

/** The most jobs that run at the same time. */
export const MCP_MAX_RUNNING_JOBS = 32;
/** The most ended jobs that the bridge keeps for `get_job`. */
export const MCP_MAX_ENDED_JOBS = 64;

/** The limit of an identifier in UTF-16 units, as in the other requests. */
export const MAX_ID_TEXT = 200;
/** The longest path of Windows, in UTF-16 units. */
const MAX_PATH_TEXT = 32_768;
/** The longest file name of the supported systems. */
const MAX_NAME_TEXT = 255;

/** The form of an owner of Rust: 16 random bytes. */
const OWNER = /^[0-9a-f]{32}$/;

/** The form of a failure that a client can see. */
const FAILURE_CODE = /^[a-z][0-9A-Za-z]{0,47}$/;
/** The code of each failure that has no such form. */
const UNKNOWN_FAILURE = "operationFailed";
/** The codes of a run that somebody stopped. */
const CANCEL_CODES: readonly string[] = ["canceled", "cancelled"];

/** What a job of a client can ask, tell and change while it runs. */
export interface WorkflowTask {
  /**
   * True while the project and the revision are those of the request and the page is active. A job tests it
   * again after each wait, before it changes something. For `import_media` it is also false after a new
   * start of the server, because the project of the new access can be the same one.
   */
  readonly current: () => boolean;
  /** Tells the part that is done, from 0 to 1. It does nothing after the end of the job. */
  readonly progress: (fraction: number) => void;
  /**
   * Registers what stops the work. Only an export and a recognition can stop, so it does nothing for
   * another job. A cancel that came before the registration runs `cancel` at once.
   *
   * `cancel` can return a promise. When it gives false, the work goes on, and the next cancel of the
   * client runs `cancel` again. It never runs while an earlier call of it waits.
   */
  readonly onCancel: (cancel: () => unknown) => void;
  /** Aborts when the client cancels the job. */
  readonly signal: AbortSignal;
  /**
   * Runs `commit`, the last step of the open of a project, and lets the client keep its access to the
   * project that this step opens. `commit` must make all its changes before it returns.
   *
   * It gives false, and does not run `commit`, for another job than `open_project`, when the project or its
   * revision changed after the request, and after a new start of the server.
   */
  readonly keepProject: (commit: () => void) => boolean;
}

/** The export of a request. The page knows the rules between the fields and the preset. */
export interface McpWorkflowExport {
  readonly outputPath: string;
  readonly scope?: "all" | "selected";
  readonly presetId?: string;
  readonly streams?: "videoAndAudio" | "audioOnly" | "videoOnly";
  readonly audioMode?: "encode" | "copy";
  readonly audioGainTenthsDb?: number;
  /** Both `width` and `height`, or neither. */
  readonly width?: number;
  readonly height?: number;
  readonly fps?: number;
  readonly audioBitrate?: number;
}

/** The requests that start a job. `name` is the file name that the client gave. */
type McpJobCommand =
  | { readonly operation: "import_media"; readonly path: string }
  | {
      readonly operation: "open_project";
      readonly path: string;
      /** The folder that the user gave access to. The files of the project must be in it. */
      readonly inputRoot: string;
    }
  | { readonly operation: "save_project"; readonly path: string; readonly name: string }
  | { readonly operation: "start_transcription"; readonly clipId: string }
  | {
      readonly operation: "start_export";
      readonly options: McpWorkflowExport;
      readonly name: string;
    };

type McpWorkflowCommand =
  | McpJobCommand
  | { readonly operation: "list_files" | "list_export_presets" }
  | { readonly operation: "get_job" | "cancel_job"; readonly jobId: string };

export type McpJobOperation = McpJobCommand["operation"];

export interface McpWorkflowRequest {
  readonly projectId: string;
  /** Null for `get_job` and `cancel_job`, because the end of a job can change the revision. */
  readonly revision: number | null;
  readonly owner: string;
  /** Unix time in milliseconds. */
  readonly expiresAtMs: number;
  readonly command: McpWorkflowCommand;
}

/**
 * `cancelling` is a job that got a cancel and has not ended. It can still succeed, and it is `running`
 * again when its work refused the cancel.
 */
export type McpJobState =
  "running" | "succeeded" | "failed" | "cancelling" | "cancelled";

/** A job, as its client sees it. */
export interface McpWorkflowJob {
  readonly jobId: string;
  readonly operation: McpJobOperation;
  readonly state: McpJobState;
  readonly progress?: number;
  /** The code of a failure. */
  readonly error?: string;
  /** The name of the file that the job writes, with no folder. */
  readonly name?: string;
  readonly cancellable: boolean;
}

export interface McpWorkflowPresets {
  readonly activePresetId: string | null;
  readonly presets: readonly {
    readonly id: string;
    readonly name: string;
    readonly container: string;
    readonly defaultStreams: string;
    readonly videoEncoder: string;
    readonly audioEncoder: string;
  }[];
}

export type McpWorkflowErrorCode =
  | "staleProject"
  | "timeout"
  | "busy"
  | "invalidRequest"
  | "actionUnavailable"
  | "jobNotFound"
  | "notCancellable";

export type McpWorkflowResult =
  | {
      readonly ok: true;
      readonly value:
        McpWorkflowJob | McpWorkflowPresets | Readonly<Record<string, never>>;
    }
  | { readonly ok: false; readonly error: McpWorkflowErrorCode };

/** The end of the work of a job: null for a success, or the short code of the failure. */
type JobEnd = Promise<string | null>;

/** The functions of the main window that do the work. */
export interface McpWorkflowRunners {
  /** True while the user or another task of the page holds the editor. No job starts then. */
  readonly isBlocked: () => boolean;
  /** Throws or rejects when the page cannot read the settings. */
  readonly listExportPresets: () => McpWorkflowPresets | Promise<McpWorkflowPresets>;
  readonly importMedia: (path: string, task: WorkflowTask) => JobEnd;
  readonly openProject: (path: string, inputRoot: string, task: WorkflowTask) => JobEnd;
  readonly saveProject: (path: string, task: WorkflowTask) => JobEnd;
  readonly transcribe: (clipId: string, task: WorkflowTask) => JobEnd;
  readonly exportProject: (options: McpWorkflowExport, task: WorkflowTask) => JobEnd;
}

type Fields = Readonly<Record<string, unknown>>;

const NO_FIELDS: Fields = {};

function isId(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= MAX_ID_TEXT;
}

function isPath(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_PATH_TEXT &&
    !value.includes("\0")
  );
}

/** True for a file name alone. A client gets it back, so it must not hold a folder. */
function isFileName(value: unknown): value is string {
  return (
    isPath(value) &&
    value.length <= MAX_NAME_TEXT &&
    !value.includes("/") &&
    !value.includes("\\")
  );
}

function isWholeNumber(
  value: unknown,
  min: number,
  max: number = Number.MAX_SAFE_INTEGER,
): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= min &&
    value <= max
  );
}

function between(min: number, max: number): (value: unknown) => boolean {
  return (value) => isWholeNumber(value, min, max);
}

function oneOf(...names: readonly unknown[]): (value: unknown) => boolean {
  return (value) => names.includes(value);
}

/** The test of each field of an export. */
const EXPORT_FIELDS: Readonly<
  Record<keyof McpWorkflowExport, (value: unknown) => boolean>
> = {
  outputPath: isPath,
  scope: oneOf("all", "selected"),
  presetId: isId,
  streams: oneOf("videoAndAudio", "audioOnly", "videoOnly"),
  audioMode: oneOf("encode", "copy"),
  audioGainTenthsDb: between(-200, 200),
  width: between(2, 16_384),
  height: between(2, 16_384),
  fps: between(1, 240),
  audioBitrate: between(8, 1536),
};

/**
 * The fields of an object with a value. A Rust `None` arrives as null, so a field that is null counts as
 * absent. Null for another value than an object, a missing field and an unknown field.
 */
function fieldsOf(
  value: unknown,
  required: readonly string[],
  optional: readonly string[] = [],
): Fields | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return null;
  }
  const fields = Object.entries(value).filter(
    ([, field]) => field !== null && field !== undefined,
  );
  const names = fields.map(([name]) => name);
  return required.every((name) => names.includes(name)) &&
    Object.keys(value).every(
      (name) => required.includes(name) || optional.includes(name),
    )
    ? Object.fromEntries(fields)
    : null;
}

/** True when each field of `fields`, which are all fields of an export, has a valid value. */
function isExport(fields: Fields): fields is Fields & McpWorkflowExport {
  return (
    Object.entries(fields).every(([name, value]) =>
      EXPORT_FIELDS[name as keyof McpWorkflowExport](value),
    ) && (fields.width === undefined) === (fields.height === undefined)
  );
}

function parseExport(args: unknown): McpWorkflowCommand | null {
  const fields = fieldsOf(args, ["outputPath", "name"], Object.keys(EXPORT_FIELDS));
  if (fields === null) {
    return null;
  }
  const { name, ...options } = fields;
  return isFileName(name) && isExport(options)
    ? { operation: "start_export", options, name }
    : null;
}

function parseCommand(operation: unknown, args: unknown): McpWorkflowCommand | null {
  switch (operation) {
    case "list_files":
    case "list_export_presets":
      return fieldsOf(args, []) === null ? null : { operation };
    case "get_job":
    case "cancel_job": {
      const { jobId } = fieldsOf(args, ["jobId"]) ?? NO_FIELDS;
      return isId(jobId) ? { operation, jobId } : null;
    }
    case "import_media": {
      const { path } = fieldsOf(args, ["path"]) ?? NO_FIELDS;
      return isPath(path) ? { operation, path } : null;
    }
    case "open_project": {
      const { path, inputRoot } = fieldsOf(args, ["path", "inputRoot"]) ?? NO_FIELDS;
      return isPath(path) && isPath(inputRoot) ? { operation, path, inputRoot } : null;
    }
    case "save_project": {
      const { path, name } = fieldsOf(args, ["path", "name"]) ?? NO_FIELDS;
      return isPath(path) && isFileName(name) ? { operation, path, name } : null;
    }
    case "start_transcription": {
      const { clipId } = fieldsOf(args, ["clipId"]) ?? NO_FIELDS;
      return isId(clipId) ? { operation, clipId } : null;
    }
    case "start_export":
      return parseExport(args);
    default:
      return null;
  }
}

/**
 * Reads a request of Rust. Null for an unknown operation, a missing or unknown field, and a value of the
 * wrong type or outside its limits. `get_job` and `cancel_job` have no revision, and each other operation
 * needs one.
 */
export function parseMcpWorkflowRequest(value: unknown): McpWorkflowRequest | null {
  const fields = fieldsOf(
    value,
    ["tool", "operation", "projectId", "owner", "expiresAtMs", "args"],
    ["revision"],
  );
  if (fields === null) {
    return null;
  }
  const { tool, operation, projectId, revision, owner, expiresAtMs, args } = fields;
  const isAboutJob = operation === "get_job" || operation === "cancel_job";
  if (
    tool !== MCP_WORKFLOW_TOOL ||
    !isId(projectId) ||
    typeof owner !== "string" ||
    !OWNER.test(owner) ||
    !isWholeNumber(expiresAtMs, 0) ||
    isAboutJob !== (revision === undefined) ||
    (revision !== undefined && !isWholeNumber(revision, 1))
  ) {
    return null;
  }
  const command = parseCommand(operation, args);
  return command === null
    ? null
    : { projectId, revision: revision ?? null, owner, expiresAtMs, command };
}

/** The jobs that a client can cancel. */
const CANCELLABLE: readonly McpJobOperation[] = ["start_export", "start_transcription"];

/** The jobs that read or write the project as a whole. One of them runs at a time. */
const PROJECT_JOBS: readonly McpJobOperation[] = [
  "import_media",
  "open_project",
  "save_project",
];

interface Job {
  readonly id: string;
  readonly operation: McpJobOperation;
  readonly name: string | null;
  readonly owner: string;
  readonly projectId: string;
  /** The start of the server that the job belongs to. */
  readonly session: number;
  readonly controller: AbortController;
  /** What the next cancel runs. A call that waits, or that the work accepted, is not in it. */
  cancels: (() => unknown)[];
  state: McpJobState;
  progress: number | null;
  error: string | null;
}

function isLive({ state }: Job): boolean {
  return state === "running" || state === "cancelling";
}

function refused(error: McpWorkflowErrorCode): McpWorkflowResult {
  return { ok: false, error };
}

function resultOf(job: Job): McpWorkflowResult {
  const { id, operation, state, progress, error, name } = job;
  return {
    ok: true,
    value: {
      jobId: id,
      operation,
      state,
      ...(progress === null ? {} : { progress }),
      ...(error === null ? {} : { error }),
      ...(name === null ? {} : { name }),
      cancellable: state === "running" && CANCELLABLE.includes(operation),
    },
  };
}

function runCommand(
  runners: McpWorkflowRunners,
  command: McpJobCommand,
  task: WorkflowTask,
): JobEnd {
  switch (command.operation) {
    case "import_media":
      return runners.importMedia(command.path, task);
    case "open_project":
      return runners.openProject(command.path, command.inputRoot, task);
    case "save_project":
      return runners.saveProject(command.path, task);
    case "start_transcription":
      return runners.transcribe(command.clipId, task);
    case "start_export":
      return runners.exportProject(command.options, task);
  }
}

type WorkflowProject = Pick<McpProjectReader, "current" | "isCurrent" | "keepProject">;

export interface McpWorkflowOptions {
  /** Does the work. Null: no operation is available. */
  readonly runners: McpWorkflowRunners | null;
  /** The reader of the bridge, or null before the first start of the server on this page. */
  readonly project: () => WorkflowProject | null;
  /** The clock of `expiresAtMs`. */
  readonly now: () => number;
  /** Makes the ID of a job. Defaults to a random UUID. */
  readonly generateId?: () => string;
}

export interface McpWorkflow {
  /**
   * Answers a request of any shape (`parseMcpWorkflowRequest`), and starts its job at once. Only the answer
   * of `list_export_presets` can be a promise, which never rejects.
   */
  readonly answer: (request: unknown) => McpWorkflowResult | Promise<McpWorkflowResult>;
  /**
   * Notes a new start of the server. No client can reach an earlier job after it, and an open or an import
   * that still waits cannot change the project of the new access. The jobs themselves go on.
   */
  readonly startSession: () => void;
}

/** Creates the jobs of one bridge. */
export function createMcpWorkflow({
  runners,
  project,
  now,
  generateId = () => crypto.randomUUID(),
}: McpWorkflowOptions): McpWorkflow {
  /** The live jobs, and the ended jobs in the order of their ends. */
  const jobs = new Map<string, Job>();
  let session = 0;

  const end = (job: Job, code: string | null): void => {
    job.cancels = [];
    if (code === null) {
      // Also after a cancel that came too late.
      job.state = "succeeded";
      job.progress = 1;
    } else if (CANCEL_CODES.includes(code)) {
      // The user can stop the work in the editor too.
      job.state = "cancelled";
    } else {
      job.state = "failed";
      job.error = FAILURE_CODE.test(code) ? code : UNKNOWN_FAILURE;
    }
    jobs.delete(job.id);
    if (job.session === session) {
      jobs.set(job.id, job);
    }
    const ended = [...jobs.values()].filter((item) => !isLive(item));
    for (const { id } of ended.slice(0, -MCP_MAX_ENDED_JOBS)) {
      jobs.delete(id);
    }
  };

  const follow = async (job: Job, run: () => JobEnd): Promise<void> => {
    let code: string | null;
    try {
      code = await run();
    } catch {
      // The message of an error can hold a path.
      code = UNKNOWN_FAILURE;
    }
    end(job, code);
  };

  /** Runs `stop` for a job that is `cancelling`. After a clear refusal, the client can cancel again. */
  const askToStop = async (job: Job, stop: () => unknown): Promise<void> => {
    let answer: unknown;
    try {
      answer = await stop();
    } catch {
      // The job tells its own end.
    }
    if (answer === false && job.state === "cancelling") {
      job.cancels.push(stop);
      job.state = "running";
    }
  };

  const taskOf = (
    job: Job,
    reader: WorkflowProject,
    version: McpProjectVersion,
  ): WorkflowTask => ({
    current: () =>
      (job.operation !== "import_media" || job.session === session) &&
      reader.isCurrent(version),
    progress: (fraction) => {
      if (isLive(job) && Number.isFinite(fraction)) {
        job.progress = Math.min(1, Math.max(0, fraction));
      }
    },
    onCancel: (cancel) => {
      if (job.state === "cancelling") {
        void askToStop(job, cancel);
      } else if (job.state === "running" && CANCELLABLE.includes(job.operation)) {
        job.cancels.push(cancel);
      }
    },
    signal: job.controller.signal,
    keepProject: (commit) =>
      job.operation === "open_project" &&
      isLive(job) &&
      job.session === session &&
      reader.keepProject(version, commit),
  });

  const start = (
    actions: McpWorkflowRunners,
    reader: WorkflowProject,
    owner: string,
    command: McpJobCommand,
  ): McpWorkflowResult => {
    const live = [...jobs.values()].filter(isLive);
    const { operation } = command;
    if (
      actions.isBlocked() ||
      live.length >= MCP_MAX_RUNNING_JOBS ||
      (PROJECT_JOBS.includes(operation) &&
        live.some((job) => PROJECT_JOBS.includes(job.operation)))
    ) {
      return refused("busy");
    }
    const version = reader.current();
    const job: Job = {
      id: generateId(),
      operation,
      name: "name" in command ? command.name : null,
      owner,
      projectId: version.projectId,
      session,
      controller: new AbortController(),
      cancels: [],
      state: "running",
      progress: null,
      error: null,
    };
    jobs.set(job.id, job);
    const task = taskOf(job, reader, version);
    // The work starts before this call returns. Its end always comes later.
    void follow(job, () => runCommand(actions, command, task));
    return resultOf(job);
  };

  const cancel = (job: Job): McpWorkflowResult => {
    // A client that lost the first answer can ask again. The work gets no second request.
    if (job.state === "cancelling") {
      return resultOf(job);
    }
    if (job.state !== "running" || !CANCELLABLE.includes(job.operation)) {
      return refused("notCancellable");
    }
    job.state = "cancelling";
    const { cancels } = job;
    job.cancels = [];
    job.controller.abort();
    for (const stop of cancels) {
      void askToStop(job, stop);
    }
    return resultOf(job);
  };

  /** The reason why a request cannot act now, or null. */
  const refusalOf = (
    reader: WorkflowProject,
    { projectId, revision, expiresAtMs }: McpWorkflowRequest,
  ): McpWorkflowErrorCode | null => {
    const isCurrent =
      revision === null
        ? reader.current().projectId === projectId
        : reader.isCurrent({ projectId, revision });
    if (!isCurrent) {
      return "staleProject";
    }
    return now() >= expiresAtMs ? "timeout" : null;
  };

  const listPresets = async (
    actions: McpWorkflowRunners,
    reader: WorkflowProject,
    request: McpWorkflowRequest,
  ): Promise<McpWorkflowResult> => {
    const startedIn = session;
    try {
      const value = await actions.listExportPresets();
      // The access, the project or the time can end during the wait.
      const error = startedIn === session ? refusalOf(reader, request) : "staleProject";
      return error === null ? { ok: true, value } : refused(error);
    } catch {
      return refused("actionUnavailable");
    }
  };

  const run = (
    actions: McpWorkflowRunners,
    reader: WorkflowProject,
    request: McpWorkflowRequest,
  ): McpWorkflowResult | Promise<McpWorkflowResult> => {
    const { owner, projectId, command } = request;
    switch (command.operation) {
      case "list_files":
        // Rust lists the files. It needs only the tests of the project and of the time.
        return { ok: true, value: {} };
      case "list_export_presets":
        return listPresets(actions, reader, request);
      case "get_job":
      case "cancel_job": {
        const job = jobs.get(command.jobId);
        if (
          job === undefined ||
          job.owner !== owner ||
          job.projectId !== projectId ||
          job.session !== session
        ) {
          return refused("jobNotFound");
        }
        return command.operation === "get_job" ? resultOf(job) : cancel(job);
      }
      default:
        return start(actions, reader, owner, command);
    }
  };

  return {
    answer: (value) => {
      const request = parseMcpWorkflowRequest(value);
      if (request === null) {
        return refused("invalidRequest");
      }
      try {
        const reader = project();
        // With no reader, the access is from before a reload of the page, as for a read.
        if (reader === null) {
          return refused("staleProject");
        }
        const error = refusalOf(reader, request);
        if (error !== null) {
          return refused(error);
        }
        return runners === null
          ? refused("actionUnavailable")
          : run(runners, reader, request);
      } catch {
        return refused("actionUnavailable");
      }
    },
    startSession: () => {
      session += 1;
      for (const job of [...jobs.values()]) {
        if (!isLive(job)) {
          jobs.delete(job.id);
        }
      }
    },
  };
}
