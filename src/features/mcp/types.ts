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

export interface McpStatus {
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
  /**
   * True while a server runs that also gives pictures and audio of the source files. The user allows
   * it before a start, and it stays the same until the stop. It is absent for each other server.
   */
  readonly media?: true;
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
 * `startFailed` is dropped, and the status stays readable. A malformed `media` is refused instead,
 * because the page must not hide an access that the server gives.
 */
export function parseMcpStatus(value: unknown): McpStatus | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const { revision, running, url, busy, error, detail, media } = value as Record<
    string,
    unknown
  >;
  if (
    typeof revision !== "number" ||
    !Number.isSafeInteger(revision) ||
    revision < 0 ||
    typeof running !== "boolean" ||
    typeof busy !== "boolean" ||
    (url !== null && !isMcpServerUrl(url)) ||
    running !== (url !== null) ||
    (error !== null && !isMcpErrorCode(error)) ||
    (media !== undefined && typeof media !== "boolean")
  ) {
    return null;
  }
  const status: McpStatus = {
    revision,
    running,
    url,
    busy,
    error,
    ...(running && media === true ? { media: true as const } : {}),
  };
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
