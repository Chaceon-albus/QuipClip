/** The read side of the MCP tools on the project of the main window. */

export * from "./types";
export { startMcpReadBridge, type McpReadBridgeOptions } from "./bridge";
export {
  createMcpProjectReader,
  type McpProjectReader,
  type McpProjectReaderDependencies,
} from "./reader";
