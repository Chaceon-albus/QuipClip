/**
 * The status of the local MCP server, as Rust sends it to the main window and to the AI window.
 *
 * The status holds no secret. The token of the server has a command of its own, which only the AI
 * window can call (`client.ts`).
 */

/**
 * The address of a server in the one form that Rust writes. It is on the loopback interface, so no
 * other computer reaches it. The system gives the port at each start, so two running copies of
 * QuipClip have two addresses.
 */
const SERVER_URL_PATTERN = /^http:\/\/127\.0\.0\.1:([1-9][0-9]{0,4})\/mcp$/;

const MAX_PORT = 65_535;

/**
 * Why the server does not run, although the user turned it on.
 *
 * - `startFailed`: the system gave no port or no token.
 * - `projectUnavailable`: the main window gave no access to its project, so no server started.
 * - `stopped`: the server ended by itself after a start.
 */
export const MCP_ERROR_CODES = [
  "startFailed",
  "projectUnavailable",
  "stopped",
] as const;

export type McpErrorCode = (typeof MCP_ERROR_CODES)[number];

/**
 * The access to the project that is open (ADR 119).
 *
 * - `media`: pictures and audio of the source files.
 * - `control`: the playback and the selection.
 * - `edit`: changes of the segments.
 * - `export`: opens the export setup. The user still starts the export.
 */
export const MCP_PROJECT_GRANTS = ["media", "control", "edit", "export"] as const;

/**
 * The access to files, and the work that runs without the user (ADR 121).
 *
 * - `files`: lists and imports media and opens projects, all in the input folder. It never replaces
 *   unsaved work.
 * - `save`: saves the project to a new file in the output folder.
 * - `recognize`: starts the local speech recognition of a clip.
 * - `render`: runs exports to new files in the output folder. It does not need `export`.
 */
export const MCP_AUTOMATION_GRANTS = ["files", "save", "recognize", "render"] as const;

/**
 * What the user can allow besides the read of the project. Each one is independent, off at first, and
 * the same from the start of a server until its stop. The names are the arguments of `set_mcp_enabled`
 * and the fields of the status.
 */
export const MCP_GRANTS = [...MCP_PROJECT_GRANTS, ...MCP_AUTOMATION_GRANTS] as const;

export type McpGrant = (typeof MCP_GRANTS)[number];

export type McpGrants = Readonly<Record<McpGrant, boolean>>;

export const NO_MCP_GRANTS: McpGrants = {
  media: false,
  control: false,
  edit: false,
  export: false,
  files: false,
  save: false,
  recognize: false,
  render: false,
};

/** The folders that limit the access to files. The user chooses each one before the start. */
export const MCP_FOLDERS = ["input", "output"] as const;

export type McpFolder = (typeof MCP_FOLDERS)[number];

/** The absolute path of each folder, or null before the choice. The status never holds a path. */
export type McpFolders = Readonly<Record<McpFolder, string | null>>;

export const NO_MCP_FOLDERS: McpFolders = { input: null, output: null };

/** The folders that a server with `grants` needs. */
export function mcpFoldersFor(grants: McpGrants): readonly McpFolder[] {
  const isNeeded: Readonly<Record<McpFolder, boolean>> = {
    input: grants.files,
    output: grants.save || grants.render,
  };
  return MCP_FOLDERS.filter((folder) => isNeeded[folder]);
}

/** The folders that `grants` needs and that the user did not choose yet. */
export function missingMcpFolders(
  grants: McpGrants,
  folders: McpFolders,
): readonly McpFolder[] {
  return mcpFoldersFor(grants).filter((folder) => folders[folder] === null);
}

/** Each grant is true while a server runs that gives it, and absent for each other server. */
export interface McpStatus extends Readonly<Partial<Record<McpGrant, true>>> {
  /** Grows with each change, also with a change of `busy`. A lower number is an older status. */
  readonly revision: number;
  readonly running: boolean;
  /** The address of the server while it runs (`mcpServerPort` accepts it), and null while it is off. */
  readonly url: string | null;
  /**
   * True while a start, a stop or a change of the token is in progress. It says nothing about the
   * requests of a client.
   */
  readonly busy: boolean;
  readonly error: McpErrorCode | null;
  /**
   * The unchanged text of the system for a `startFailed`, for a bug report (ADR 011). It is absent
   * when Rust has none.
   */
  readonly detail?: string;
}

/** The grants of the server that runs, and none for a server that is off or unknown. */
export function mcpGrantsOf(status: McpStatus | null): McpGrants {
  const has = (grant: McpGrant) => status?.running === true && status[grant] === true;
  return {
    media: has("media"),
    control: has("control"),
    edit: has("edit"),
    export: has("export"),
    files: has("files"),
    save: has("save"),
    recognize: has("recognize"),
    render: has("render"),
  };
}

/** The port in the address of a server, or null when `url` is not exactly such an address. */
export function mcpServerPort(url: unknown): number | null {
  const digits =
    typeof url === "string" ? SERVER_URL_PATTERN.exec(url)?.[1] : undefined;
  const port = Number(digits);
  return digits !== undefined && port <= MAX_PORT ? port : null;
}

function isMcpServerUrl(value: unknown): value is string {
  return mcpServerPort(value) !== null;
}

function isMcpErrorCode(value: unknown): value is McpErrorCode {
  return (MCP_ERROR_CODES as readonly unknown[]).includes(value);
}

/**
 * The status of an answer of Rust, or null when the answer has another shape. The result has only
 * the known fields.
 *
 * The page puts the token into a configuration beside the address, so each other form of an address
 * is refused. A server that runs has an address, and a server that is off has none.
 *
 * The diagnostic only adds to an error, so a `detail` that is malformed or that belongs to no
 * `startFailed` is dropped, and the status stays readable. A malformed grant is refused instead,
 * because the page must not hide an access that the server gives.
 */
export function parseMcpStatus(value: unknown): McpStatus | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const fields = value as Record<string, unknown>;
  const { revision, running, url, busy, error, detail } = fields;
  if (
    typeof revision !== "number" ||
    !Number.isSafeInteger(revision) ||
    revision < 0 ||
    typeof running !== "boolean" ||
    typeof busy !== "boolean" ||
    (url !== null && !isMcpServerUrl(url)) ||
    running !== (url !== null) ||
    (error !== null && !isMcpErrorCode(error)) ||
    MCP_GRANTS.some(
      (grant) => fields[grant] !== undefined && typeof fields[grant] !== "boolean",
    )
  ) {
    return null;
  }
  const grants: Partial<Record<McpGrant, true>> = {};
  for (const grant of MCP_GRANTS) {
    if (running && fields[grant] === true) {
      grants[grant] = true;
    }
  }
  const status: McpStatus = { revision, running, url, busy, error, ...grants };
  return error === "startFailed" && typeof detail === "string" && detail !== ""
    ? { ...status, detail }
    : status;
}

/** An AI client that has access through a pairing code. */
export interface McpConnection {
  readonly id: string;
  /** The name that the client gave itself. It proves nothing, and it can be empty. */
  readonly client: string;
  /** The start of the access, in milliseconds of the Unix epoch. */
  readonly connectedAtMs: number;
}

/** The pairing code of the server that runs, and the clients that used one. */
export interface McpPairing {
  /** The code that a client can use now, or null after its use and after its end. */
  readonly code: string | null;
  /** The rest of the time of the code, in milliseconds, or 0 with no code. */
  readonly remainingMs: number;
  readonly connections: readonly McpConnection[];
}

/** The longest time of a code, in milliseconds. */
const MAX_CODE_TIME_MS = 120_000;

/** The one form of a code. The first group names the editor, and it has no I, O, 0 or 1. */
const CODE_PATTERN = /^QC-[A-HJ-NP-Z2-9]{4}-[0-9]{4}-[0-9]{4}$/;

function parseMcpConnection(value: unknown): McpConnection | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const { id, client, connectedAtMs } = value as Record<string, unknown>;
  // A `Date` holds no time outside 8.64e15 milliseconds, and its format would throw.
  return typeof id === "string" &&
    id !== "" &&
    typeof client === "string" &&
    typeof connectedAtMs === "number" &&
    Number.isSafeInteger(connectedAtMs) &&
    connectedAtMs >= 0 &&
    connectedAtMs <= 8.64e15
    ? { id, client, connectedAtMs }
    : null;
}

/**
 * The pairing of an answer of Rust, or null when the answer is null or has another shape. The result
 * has only the known fields.
 *
 * The code goes into a text for an AI tool, so each other form of a code is refused. A code with no
 * time left is no code.
 */
export function parseMcpPairing(value: unknown): McpPairing | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const { code, remainingMs, connections } = value as Record<string, unknown>;
  if (
    (code !== null && !(typeof code === "string" && CODE_PATTERN.test(code))) ||
    typeof remainingMs !== "number" ||
    !(remainingMs >= 0 && remainingMs <= MAX_CODE_TIME_MS) ||
    !Array.isArray(connections)
  ) {
    return null;
  }
  const clients = connections.map(parseMcpConnection);
  if (!clients.every((client) => client !== null)) {
    return null;
  }
  return code === null || remainingMs === 0
    ? { code: null, remainingMs: 0, connections: clients }
    : { code, remainingMs, connections: clients };
}

/**
 * True for a token that an `Authorization` header can carry: the `token68` form of a bearer token.
 * Such a text needs no escape in JSON or in TOML.
 */
export function isMcpToken(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9\-._~+/]+=*$/.test(value);
}
