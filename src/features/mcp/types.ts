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
 * `startFailed` is dropped, and the status stays readable.
 */
export function parseMcpStatus(value: unknown): McpStatus | null {
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const { revision, running, url, busy, error, detail } = value as Record<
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
    (error !== null && !isMcpErrorCode(error))
  ) {
    return null;
  }
  const status: McpStatus = { revision, running, url, busy, error };
  return error === "startFailed" && typeof detail === "string" && detail !== ""
    ? { ...status, detail }
    : status;
}

/**
 * True for a token that an `Authorization` header can carry: the `token68` form of a bearer token.
 * Such a text needs no escape in JSON or in TOML.
 */
export function isMcpToken(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9\-._~+/]+=*$/.test(value);
}
