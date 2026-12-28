/**
 * The classifier of the files of one Open action (ADR 072, "One Open action").
 *
 * The action first gets the files, from the file dialog of the system or from a drop. Only then
 * does it decide what it does. A file whose name ends in `.qcproj` is a project file
 * (`hasProjectExtension`).
 *
 * The function is pure, so a test can run it in node.
 */

import { hasMediaFileExtension } from "@/features/media/dialog";
import { hasProjectExtension } from "./paths";

/** What one Open action does with its files. */
export type OpenPathsRequest =
  /**
   * No project file: the action imports the files as clips, as before (ADR 052). The paths are
   * all the paths of the request, in their order.
   */
  | { readonly kind: "media"; readonly paths: readonly string[] }
  /**
   * One project file, no other project file, and no file with an extension of a video or an audio
   * file (`hasMediaFileExtension`): the action opens that project. `othersIgnored` is true when the
   * request also has other files. The action leaves them out.
   */
  | { readonly kind: "project"; readonly path: string; readonly othersIgnored: boolean }
  /** Each other set with a project file: the action opens nothing, and a message says why. */
  | { readonly kind: "projectNotAlone" };

/**
 * Classifies the paths of one Open action. A blank path counts as no file.
 *
 * @param paths The paths of the request, in their order.
 */
export function classifyOpenPaths(paths: readonly string[]): OpenPathsRequest {
  const files = paths.filter((path) => path.trim().length > 0);
  const projects = files.filter(hasProjectExtension);
  if (projects.length === 0) {
    return { kind: "media", paths };
  }
  const [project] = projects;
  if (
    projects.length > 1 ||
    files.some(hasMediaFileExtension) ||
    project === undefined
  ) {
    return { kind: "projectNotAlone" };
  }
  return { kind: "project", path: project, othersIgnored: files.length > 1 };
}
