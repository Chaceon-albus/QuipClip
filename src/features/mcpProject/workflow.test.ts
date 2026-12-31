import { describe, expect, it, vi } from "vitest";
import { EMPTY_PROJECT_CONTENT } from "@/features/project/document";
import { createFixture, mediaFile, segment } from "./testSupport";
import {
  createMcpWorkflow,
  MCP_MAX_ENDED_JOBS,
  MCP_MAX_RUNNING_JOBS,
  parseMcpWorkflowRequest,
  type McpWorkflowJob,
  type McpWorkflowPresets,
  type McpWorkflowResult,
  type McpWorkflowRunners,
  type WorkflowTask,
} from "./workflow";

const OWNER = "0123456789abcdef0123456789abcdef";
const OTHER_OWNER = "f".repeat(32);
const EXPIRES = 5000;
const PRIVATE = "/Users/someone/Private/Secret.mp4";

const NOT_FOUND = { ok: false, error: "jobNotFound" };
const STALE = { ok: false, error: "staleProject" };
const BUSY = { ok: false, error: "busy" };
const NOT_CANCELLABLE = { ok: false, error: "notCancellable" };

/** Valid arguments of each operation, as Rust sends them. */
const ARGS = {
  list_files: {},
  list_export_presets: {},
  import_media: { path: PRIVATE },
  open_project: { path: "/Users/someone/Private/a.qcproj" },
  save_project: { path: "/Users/someone/Out/b.qcproj", name: "b.qcproj" },
  start_transcription: { clipId: "c1" },
  start_export: { outputPath: "/Users/someone/Out/c.mp4", name: "c.mp4" },
  get_job: { jobId: "job-1" },
  cancel_job: { jobId: "job-1" },
} as const;

type Operation = keyof typeof ARGS;

const isAboutJob = (operation: Operation) =>
  operation === "get_job" || operation === "cancel_job";

/** Lets the end of a job arrive. */
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** The work of one job, which ends when the test says. */
interface Work {
  readonly args: readonly unknown[];
  readonly task: WorkflowTask;
  readonly end: (code: string | null) => void;
  readonly fail: (error: unknown) => void;
}

/** The jobs over the reader of a real project, with work that the test ends. */
function createHarness() {
  const { stores, reader } = createFixture({
    files: { "source-a": mediaFile("Secret.mp4") },
    clips: [["c1", "source-a"]],
    segments: [segment("s1", ["c1", 0], ["c1", 90_000])],
  });
  const facts = { blocked: false, now: 0, hasReader: true };
  const works: Work[] = [];
  const work = (...given: readonly unknown[]): Promise<string | null> =>
    new Promise((end, fail) => {
      const task = given[given.length - 1] as WorkflowTask;
      works.push({ args: given.slice(0, -1), task, end, fail });
    });
  const presets: McpWorkflowPresets = { activePresetId: null, presets: [] };
  const runners = {
    isBlocked: () => facts.blocked,
    listExportPresets: vi.fn(() => Promise.resolve(presets)),
    importMedia: vi.fn(work),
    openProject: vi.fn(work),
    saveProject: vi.fn(work),
    transcribe: vi.fn(work),
    exportProject: vi.fn(work),
  } satisfies McpWorkflowRunners;
  let ids = 0;
  const workflow = createMcpWorkflow({
    runners,
    project: () => (facts.hasReader ? reader : null),
    now: () => facts.now,
    generateId: () => `job-${++ids}`,
  });
  workflow.startSession();

  /** Sends a request for the project and the revision of this moment. */
  const send = (operation: Operation, args: object = ARGS[operation], fields = {}) => {
    const { projectId, revision } = reader.current();
    return workflow.answer({
      tool: "workflow",
      operation,
      projectId,
      ...(isAboutJob(operation) ? {} : { revision }),
      owner: OWNER,
      expiresAtMs: EXPIRES,
      args,
      ...fields,
    });
  };
  /** Sends a request whose answer must come at once. */
  const ask = (operation: Operation, args?: object, fields = {}): McpWorkflowResult => {
    const answer = send(operation, args, fields);
    if (answer instanceof Promise) {
      throw new Error("The answer is late.");
    }
    return answer;
  };
  /** Asks for the presets, whose answer can come later. */
  const askPresets = () => Promise.resolve(send("list_export_presets"));
  /** Starts a job, and gives its ID and its work. */
  const begin = (operation: Operation, args?: object) => {
    const answer = ask(operation, args);
    if (!answer.ok) {
      throw new Error(answer.error);
    }
    const { jobId } = answer.value as McpWorkflowJob;
    return { jobId, ...works[works.length - 1] };
  };
  const read = (jobId: string, fields = {}) => ask("get_job", { jobId }, fields);
  const cancel = (jobId: string, fields = {}) => ask("cancel_job", { jobId }, fields);
  /** Changes the project, as an edit of the user. */
  const edit = (name: string) => stores.timeline.getState().renameSegment("s1", name);
  /** The last step of an open: the sequence goes, and the project gets a new identity. */
  const replaceProject = () => {
    stores.timeline.getState().clearTimeline();
    stores.project.getState().completeOpen({
      file: null,
      savedContent: EMPTY_PROJECT_CONTENT,
      located: false,
    });
  };
  return {
    ask,
    askPresets,
    begin,
    cancel,
    edit,
    facts,
    presets,
    read,
    reader,
    replaceProject,
    runners,
    stores,
    workflow,
    works,
  };
}

describe("parseMcpWorkflowRequest", () => {
  const request = (operation: Operation, args: unknown = ARGS[operation]) => ({
    tool: "workflow",
    operation,
    projectId: "p",
    ...(isAboutJob(operation) ? {} : { revision: 1 }),
    owner: OWNER,
    expiresAtMs: EXPIRES,
    args,
  });

  it("reads each operation", () => {
    for (const operation of Object.keys(ARGS) as Operation[]) {
      expect(parseMcpWorkflowRequest(request(operation))).toMatchObject({
        projectId: "p",
        revision: isAboutJob(operation) ? null : 1,
        command: { operation },
      });
    }
  });

  it("reads the options of an export, and counts null as absent", () => {
    const options = {
      outputPath: "/out/c.mp4",
      scope: "selected",
      presetId: "preset",
      streams: "videoOnly",
      audioMode: "copy",
      audioGainTenthsDb: -200,
      width: 2,
      height: 16_384,
      fps: 240,
      audioBitrate: 8,
    };
    const full = request("start_export", { ...options, name: "c.mp4" });
    expect(parseMcpWorkflowRequest(full)?.command).toEqual({
      operation: "start_export",
      name: "c.mp4",
      options,
    });

    const sparse = { ...ARGS.start_export, scope: null, width: null, height: null };
    expect(parseMcpWorkflowRequest(request("start_export", sparse))?.command).toEqual({
      operation: "start_export",
      name: "c.mp4",
      options: { outputPath: ARGS.start_export.outputPath },
    });
  });

  it("refuses a head that is not valid", () => {
    const valid = request("import_media");
    for (const value of [
      null,
      "workflow",
      [valid],
      { ...valid, tool: "import_media" },
      { ...valid, operation: "remove_file" },
      { ...valid, operation: "constructor" },
      { ...valid, projectId: "" },
      { ...valid, revision: undefined },
      { ...valid, revision: 0 },
      { ...valid, revision: 1.5 },
      { ...valid, owner: "somebody" },
      { ...valid, expiresAtMs: null },
      { ...valid, args: null },
      { ...valid, args: [] },
      { ...valid, path: PRIVATE },
      { ...request("get_job"), revision: 1 },
    ]) {
      expect(parseMcpWorkflowRequest(value)).toBeNull();
    }
  });

  it("refuses arguments that are not valid", () => {
    const output = ARGS.start_export;
    const cases: readonly (readonly [Operation, object])[] = [
      ["list_files", { directory: "" }],
      ["list_export_presets", { limit: 1 }],
      ["import_media", {}],
      ["import_media", { path: "" }],
      ["import_media", { path: "/a\0b" }],
      ["import_media", { path: PRIVATE, mcp: true }],
      ["open_project", {}],
      ["open_project", { path: "" }],
      ["open_project", { path: "/a\0b" }],
      // A request names no folder that limits the project (ADR 122).
      ["open_project", { ...ARGS.open_project, inputRoot: "/Users/someone" }],
      ["save_project", { path: PRIVATE }],
      // The client gets the name back, so it has no folder.
      ["save_project", { path: PRIVATE, name: PRIVATE }],
      ["save_project", { path: PRIVATE, name: "a\\b.qcproj" }],
      ["start_transcription", { clipId: 1 }],
      ["get_job", {}],
      ["cancel_job", { jobId: "" }],
      ["start_export", { name: "c.mp4" }],
      ["start_export", { ...output, path: PRIVATE }],
      ["start_export", { ...output, scope: "none" }],
      ["start_export", { ...output, streams: "none" }],
      ["start_export", { ...output, audioMode: "mix" }],
      ["start_export", { ...output, audioGainTenthsDb: 201 }],
      ["start_export", { ...output, audioGainTenthsDb: 0.5 }],
      ["start_export", { ...output, width: 640 }],
      ["start_export", { ...output, width: 1, height: 2 }],
      ["start_export", { ...output, fps: 241 }],
      ["start_export", { ...output, audioBitrate: "128" }],
    ];
    for (const [operation, args] of cases) {
      expect(parseMcpWorkflowRequest(request(operation, args))).toBeNull();
    }
  });
});

describe("the jobs of the clients", () => {
  it("starts each job at once with the arguments of its request", () => {
    const { ask, works } = createHarness();
    const cases = [
      ["start_transcription", ["c1"], { cancellable: true }],
      [
        "start_export",
        [{ outputPath: ARGS.start_export.outputPath }],
        { cancellable: true, name: "c.mp4" },
      ],
      ["save_project", [ARGS.save_project.path], { name: "b.qcproj" }],
    ] as const;
    for (const [index, [operation, args, fields]] of cases.entries()) {
      const answer = ask(operation);
      expect(answer).toEqual({
        ok: true,
        value: {
          jobId: `job-${index + 1}`,
          operation,
          state: "running",
          cancellable: false,
          ...fields,
        },
      });
      expect(works[index].args).toEqual(args);
      expect(JSON.stringify(answer)).not.toContain("Users");
    }

    const open = createHarness();
    open.begin("open_project");
    expect(open.works[0].args).toEqual([ARGS.open_project.path]);
    const media = createHarness();
    media.begin("import_media");
    expect(media.works[0].args).toEqual([PRIVATE]);
  });

  it("tells the progress and the success of a job, also after new revisions", async () => {
    const { begin, edit, read, reader } = createHarness();
    const { end, jobId, task } = begin("start_export");
    task.progress(0.25);
    expect(task.current()).toBe(true);
    edit("Intro");
    // The job must not change the project any more, but it goes on.
    expect(task.current()).toBe(false);
    expect(read(jobId)).toMatchObject({
      ok: true,
      value: { state: "running", progress: 0.25 },
    });
    task.progress(Number.NaN);
    expect(read(jobId)).toMatchObject({ value: { progress: 0.25 } });
    task.progress(7);
    expect(read(jobId)).toMatchObject({ value: { progress: 1 } });

    task.progress(0.5);
    end(null);
    await settle();
    task.progress(0.1);
    expect(read(jobId)).toEqual({
      ok: true,
      value: {
        jobId,
        operation: "start_export",
        state: "succeeded",
        progress: 1,
        name: "c.mp4",
        cancellable: false,
      },
    });
    expect(reader.current().revision).toBe(2);
  });

  it("gives a short code for each failure, and never a path", async () => {
    const { begin, read, runners } = createHarness();
    const failureOf = async (jobId: string) => {
      await settle();
      const answer = read(jobId);
      expect(answer).toMatchObject({ ok: true, value: { state: "failed" } });
      expect(JSON.stringify(answer)).not.toContain("Users");
      return answer.ok ? (answer.value as McpWorkflowJob).error : null;
    };
    for (const [code, error] of [
      ["unsupportedMedia", "unsupportedMedia"],
      [`Cannot read ${PRIVATE}`, "operationFailed"],
      ["", "operationFailed"],
      ["a".repeat(49), "operationFailed"],
    ]) {
      const { end, jobId } = begin("import_media");
      end(code);
      expect(await failureOf(jobId)).toBe(error);
    }
    const { fail, jobId } = begin("import_media");
    fail(new Error(PRIVATE));
    expect(await failureOf(jobId)).toBe("operationFailed");

    runners.importMedia.mockImplementationOnce(() => {
      throw new Error(PRIVATE);
    });
    begin("import_media");
    expect(await failureOf("job-6")).toBe("operationFailed");
  });

  it("starts nothing for an old project, an old revision or a late request", () => {
    const { ask, edit, facts, reader, works } = createHarness();
    const old = reader.current();
    edit("Intro");
    const { revision } = old;
    expect(ask("import_media", undefined, { revision })).toEqual(STALE);
    for (const operation of Object.keys(ARGS) as Operation[]) {
      expect(ask(operation, undefined, { projectId: "another" })).toEqual(STALE);
      facts.now = EXPIRES;
      expect(ask(operation)).toEqual({ ok: false, error: "timeout" });
      facts.now = 0;
      facts.hasReader = false;
      expect(ask(operation)).toEqual(STALE);
      facts.hasReader = true;
    }
    expect(works).toHaveLength(0);
  });

  it("answers the two lists while the editor is busy", async () => {
    const { ask, askPresets, facts, presets, runners } = createHarness();
    facts.blocked = true;
    expect(ask("list_files")).toEqual({ ok: true, value: {} });
    expect(await askPresets()).toEqual({ ok: true, value: presets });

    const unavailable = { ok: false, error: "actionUnavailable" };
    runners.listExportPresets.mockRejectedValueOnce(new Error(PRIVATE));
    expect(await askPresets()).toEqual(unavailable);
    runners.listExportPresets.mockImplementationOnce(() => {
      throw new Error(PRIVATE);
    });
    expect(await askPresets()).toEqual(unavailable);
  });

  it("tests the request for the presets again after the wait", async () => {
    const cases: readonly (readonly [
      (harness: ReturnType<typeof createHarness>) => void,
      object,
    ])[] = [
      [() => {}, { ok: true }],
      [({ edit }) => edit("Intro"), STALE],
      [({ replaceProject }) => replaceProject(), STALE],
      // The project stays the same, but the access is a new one.
      [({ workflow }) => workflow.startSession(), STALE],
      [({ reader }) => reader.dispose(), STALE],
      [
        ({ facts }) => {
          facts.now = EXPIRES;
        },
        { ok: false, error: "timeout" },
      ],
    ];
    for (const [change, expected] of cases) {
      const harness = createHarness();
      let give = (_presets: McpWorkflowPresets): void => {};
      harness.runners.listExportPresets.mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            give = resolve;
          }),
      );
      const answer = harness.askPresets();
      change(harness);
      give(harness.presets);
      expect(await answer).toMatchObject(expected);
    }
  });

  it("starts no job while the editor is busy, but reads and cancels one", () => {
    const { ask, begin, cancel, facts, read, works } = createHarness();
    const { jobId } = begin("start_export");
    facts.blocked = true;
    for (const operation of [
      "import_media",
      "open_project",
      "save_project",
      "start_transcription",
      "start_export",
    ] as const) {
      expect(ask(operation)).toEqual(BUSY);
    }
    expect(works).toHaveLength(1);
    expect(read(jobId)).toMatchObject({ value: { state: "running" } });
    expect(cancel(jobId)).toMatchObject({ value: { state: "cancelling" } });
  });

  it("runs one import, open or save at a time, beside the other jobs", async () => {
    const { ask, begin } = createHarness();
    const { end } = begin("import_media");
    for (const operation of ["import_media", "open_project", "save_project"] as const) {
      expect(ask(operation)).toEqual(BUSY);
      // Another client has no other files.
      expect(ask(operation, undefined, { owner: OTHER_OWNER })).toEqual(BUSY);
    }
    begin("start_export");
    end(null);
    await settle();
    expect(ask("open_project")).toMatchObject({ ok: true });
  });

  it("shows a job only to its owner, in its project and its start of the server", async () => {
    const { begin, cancel, read, replaceProject, workflow } = createHarness();
    const { end, jobId, task } = begin("start_export");
    const stop = vi.fn();
    task.onCancel(stop);
    const other = { owner: OTHER_OWNER };
    expect(read(jobId, other)).toEqual(NOT_FOUND);
    expect(cancel(jobId, other)).toEqual(NOT_FOUND);
    expect(read("job-9")).toEqual(NOT_FOUND);

    workflow.startSession();
    expect(read(jobId)).toEqual(NOT_FOUND);
    expect(cancel(jobId)).toEqual(NOT_FOUND);
    end(null);
    await settle();
    expect(read(jobId)).toEqual(NOT_FOUND);
    expect(stop).not.toHaveBeenCalled();
    expect(task.signal.aborted).toBe(false);

    const next = begin("start_export");
    replaceProject();
    expect(read(next.jobId)).toEqual(NOT_FOUND);
  });

  it("lets an old import add nothing after a new start of the server", async () => {
    const { begin, reader, workflow } = createHarness();
    const version = reader.current();
    const media = begin("import_media");
    const others = [begin("start_transcription"), begin("start_export")];
    expect(media.task.current()).toBe(true);

    workflow.startSession();
    // The new access is for the same project and the same revision.
    expect(reader.current()).toEqual(version);
    expect(media.task.current()).toBe(false);
    // The other jobs go on, as after a stop of the server.
    for (const { task } of others) {
      expect(task.current()).toBe(true);
    }

    media.end("staleProject");
    await settle();
    expect(begin("import_media").task.current()).toBe(true);
    expect(media.task.current()).toBe(false);
  });

  it("keeps the last ended jobs and limits the running ones", async () => {
    const { ask, begin, read } = createHarness();
    const live = begin("start_export");
    for (let count = 0; count <= MCP_MAX_ENDED_JOBS; count += 1) {
      begin("start_transcription").end("noAudio");
      await settle();
    }
    expect(read(live.jobId)).toMatchObject({ value: { state: "running" } });
    expect(read("job-2")).toEqual(NOT_FOUND);
    expect(read("job-3")).toMatchObject({ value: { error: "noAudio" } });

    for (let count = 1; count < MCP_MAX_RUNNING_JOBS; count += 1) {
      begin("start_export");
    }
    expect(ask("start_export")).toEqual(BUSY);
    live.end(null);
    await settle();
    expect(ask("start_export")).toMatchObject({ ok: true });
  });

  it("has no job without runners", () => {
    const { reader } = createHarness();
    const workflow = createMcpWorkflow({
      runners: null,
      project: () => reader,
      now: () => 0,
    });
    expect(
      workflow.answer({
        tool: "workflow",
        operation: "import_media",
        ...reader.current(),
        owner: OWNER,
        expiresAtMs: EXPIRES,
        args: ARGS.import_media,
      }),
    ).toEqual({ ok: false, error: "actionUnavailable" });
  });
});

describe("the cancel of a job", () => {
  it("stops the work of this job one time, and waits for its end", async () => {
    const { begin, cancel, read } = createHarness();
    const other = begin("start_transcription");
    const { end, jobId, task } = begin("start_export");
    const stop = vi.fn();
    const broken = vi.fn(() => {
      throw new Error(PRIVATE);
    });
    const stopOther = vi.fn();
    task.onCancel(broken);
    task.onCancel(stop);
    other.task.onCancel(stopOther);

    const cancelling = {
      ok: true,
      value: {
        jobId,
        operation: "start_export",
        state: "cancelling",
        name: "c.mp4",
        cancellable: false,
      },
    };
    expect(cancel(jobId)).toEqual(cancelling);
    // The client lost the first answer.
    expect(cancel(jobId)).toEqual(cancelling);
    expect(task.signal.aborted).toBe(true);
    expect(broken).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledTimes(1);

    end("canceled");
    await settle();
    const ended = read(jobId);
    expect(ended).toMatchObject({ value: { state: "cancelled", cancellable: false } });
    expect(JSON.stringify(ended)).not.toContain("error");
    expect(cancel(jobId)).toEqual(NOT_CANCELLABLE);
    expect(stopOther).not.toHaveBeenCalled();
    expect(other.task.signal.aborted).toBe(false);
  });

  it("tells the true end when the cancel came too late", async () => {
    const { begin, cancel, read } = createHarness();
    for (const [code, value] of [
      [null, { state: "succeeded", progress: 1 }],
      ["diskFull", { state: "failed", error: "diskFull" }],
    ] as const) {
      const { end, jobId } = begin("start_export");
      cancel(jobId);
      end(code);
      await settle();
      expect(read(jobId)).toMatchObject({ value });
    }
  });

  it("asks the work again only after a refusal and a new request", async () => {
    const { begin, cancel, read } = createHarness();
    const { end, jobId, task } = begin("start_export");
    const answers: ((stops: boolean) => void)[] = [];
    const stop = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          answers.push(resolve);
        }),
    );
    task.onCancel(stop);
    const cancelling = { value: { state: "cancelling", cancellable: false } };
    const running = { value: { state: "running", cancellable: true } };

    cancel(jobId);
    await settle();
    // The first request still waits.
    expect(cancel(jobId)).toMatchObject(cancelling);
    expect(stop).toHaveBeenCalledTimes(1);

    answers[0]?.(false);
    await settle();
    expect(read(jobId)).toMatchObject(running);
    expect(stop).toHaveBeenCalledTimes(1);

    expect(cancel(jobId)).toMatchObject(cancelling);
    expect(stop).toHaveBeenCalledTimes(2);
    answers[1]?.(true);
    await settle();
    expect(cancel(jobId)).toMatchObject(cancelling);
    expect(stop).toHaveBeenCalledTimes(2);

    end("canceled");
    await settle();
    expect(read(jobId)).toMatchObject({ value: { state: "cancelled" } });
  });

  it("keeps the end of a job when a refusal of the cancel comes later", async () => {
    const { begin, cancel, read } = createHarness();
    const { end, jobId, task } = begin("start_export");
    let refuse = (): void => {};
    task.onCancel(
      () =>
        new Promise<boolean>((resolve) => {
          refuse = () => resolve(false);
        }),
    );
    cancel(jobId);
    end(null);
    await settle();
    refuse();
    await settle();
    expect(read(jobId)).toMatchObject({
      value: { state: "succeeded", cancellable: false },
    });
    expect(cancel(jobId)).toEqual(NOT_CANCELLABLE);
  });

  it("runs what the work registers after the cancel at once", async () => {
    const { begin, cancel, read } = createHarness();
    const { jobId, task } = begin("start_export");
    cancel(jobId);
    expect(task.signal.aborted).toBe(true);
    const late = vi.fn(() => Promise.resolve(false));
    task.onCancel(late);
    cancel(jobId);
    expect(late).toHaveBeenCalledTimes(1);

    await settle();
    expect(read(jobId)).toMatchObject({ value: { state: "running" } });
    cancel(jobId);
    expect(late).toHaveBeenCalledTimes(2);
  });

  it("shows a run that the user stopped in the editor as cancelled", async () => {
    const { begin, read } = createHarness();
    const { end, jobId } = begin("start_transcription");
    end("canceled");
    await settle();
    expect(read(jobId)).toMatchObject({ value: { state: "cancelled" } });
  });

  it("does not stop the work on the files of the project", () => {
    const { begin, cancel, read } = createHarness();
    const { jobId, task } = begin("open_project");
    const stop = vi.fn();
    task.onCancel(stop);
    expect(cancel(jobId)).toEqual(NOT_CANCELLABLE);
    expect(stop).not.toHaveBeenCalled();
    expect(task.signal.aborted).toBe(false);
    expect(read(jobId)).toMatchObject({ value: { state: "running" } });
  });
});

describe("the open of a project by a client", () => {
  it("keeps the access to the project that it opens", async () => {
    const { begin, read, reader, replaceProject, stores } = createHarness();
    const before = reader.current();
    const { identity } = stores.project.getState();
    const { end, jobId, task } = begin("open_project");
    expect(task.keepProject(replaceProject)).toBe(true);
    const after = reader.current();
    expect(stores.project.getState().identity).toBeGreaterThan(identity);
    expect(after.projectId).toBe(before.projectId);
    expect(after.revision).toBeGreaterThan(before.revision);

    // The request was for the revision before, so it opens nothing more.
    const again = vi.fn();
    expect(task.current()).toBe(false);
    expect(task.keepProject(again)).toBe(false);
    expect(again).not.toHaveBeenCalled();
    end(null);
    await settle();
    expect(read(jobId)).toMatchObject({ value: { state: "succeeded" } });

    // An open by the user ends the access, as before.
    replaceProject();
    expect(reader.current().projectId).not.toBe(before.projectId);
  });

  it("opens nothing after an edit, another project or a new start of the server", () => {
    const changes: readonly ((harness: ReturnType<typeof createHarness>) => void)[] = [
      ({ edit }) => edit("Intro"),
      ({ replaceProject }) => replaceProject(),
      ({ workflow }) => workflow.startSession(),
      ({ reader }) => reader.dispose(),
    ];
    for (const change of changes) {
      const harness = createHarness();
      const { task } = harness.begin("open_project");
      change(harness);
      const commit = vi.fn();
      expect(task.keepProject(commit)).toBe(false);
      expect(commit).not.toHaveBeenCalled();
    }
  });

  it("opens nothing after its end, and for no other job", async () => {
    const { begin } = createHarness();
    const commit = vi.fn();
    const open = begin("open_project");
    open.end("canceled");
    await settle();
    expect(open.task.keepProject(commit)).toBe(false);
    for (const operation of [
      "import_media",
      "start_transcription",
      "start_export",
    ] as const) {
      expect(begin(operation).task.keepProject(commit)).toBe(false);
    }
    expect(commit).not.toHaveBeenCalled();
  });
});
