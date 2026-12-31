/**
 * The identity and the revision of the project for the MCP tools.
 *
 * The identity follows `identity` of the project store, which changes when the project closes and when
 * an open or a restore changes the session (ADR 072).
 *
 * The revision goes up with each change of the clips, of the segments, of the facts of the sources, of
 * the chosen audio streams and of the subtitles. An Undo gives the old objects back, so a comparison at
 * the time of a read would miss an edit with its Undo. For this reason the module subscribes to the
 * stores. The clock of the playback, the clip that the preview attached, the selection and the pending
 * In are not in the revision.
 */

import { keepsClipPlaces, type VirtualTimeline } from "@/features/timeline/virtualTime";
import type { McpProjectStores } from "./stores";
import type { McpProjectVersion } from "./types";

export interface ProjectRevision {
  readonly current: () => McpProjectVersion;
  readonly dispose: () => void;
}

/**
 * True when each clip has the same place and the same length on both axes. The store makes a new axis
 * when the web view reports the length of a file, also when that length changes nothing.
 */
function sameLayout(before: VirtualTimeline | null, now: VirtualTimeline | null) {
  if (before === null || now === null) {
    return before === now;
  }
  return (
    before === now ||
    (before.clips.length === now.clips.length &&
      before.totalTicks === now.totalTicks &&
      before.exact === now.exact &&
      keepsClipPlaces(before, now))
  );
}

function contentOf({ timeline, audioOverrides, results }: McpProjectStores) {
  const { clips, sequenceSegments, sequenceSources, virtual } = timeline.getState();
  return {
    clips,
    sequenceSegments,
    sequenceSources,
    virtual,
    overrides: audioOverrides.getState().overrides,
    results: results.getState().results,
  };
}

type ProjectContentRefs = ReturnType<typeof contentOf>;

function sameContent(before: ProjectContentRefs, now: ProjectContentRefs): boolean {
  return (
    before.clips === now.clips &&
    before.sequenceSegments === now.sequenceSegments &&
    before.sequenceSources === now.sequenceSources &&
    before.overrides === now.overrides &&
    before.results === now.results &&
    sameLayout(before.virtual, now.virtual)
  );
}

/** Starts to follow the stores. `generateId` makes the identifier of each project. */
export function createProjectRevision(
  stores: McpProjectStores,
  generateId: () => string,
): ProjectRevision {
  let content = contentOf(stores);
  let identity = stores.project.getState().identity;
  let version: McpProjectVersion = { projectId: generateId(), revision: 1 };

  const update = (): void => {
    const nextContent = contentOf(stores);
    const nextIdentity = stores.project.getState().identity;
    const sameProject = nextIdentity === identity;
    if (!sameProject || !sameContent(content, nextContent)) {
      version = {
        projectId: sameProject ? version.projectId : generateId(),
        revision: version.revision + 1,
      };
    }
    content = nextContent;
    identity = nextIdentity;
  };

  const unsubscribe = [
    stores.timeline.subscribe(update),
    stores.audioOverrides.subscribe(update),
    stores.results.subscribe(update),
    stores.project.subscribe(update),
  ];

  return {
    current: () => {
      // A read from a listener of a store can come before the listener of this module.
      update();
      return version;
    },
    dispose: () => {
      for (const stop of unsubscribe) {
        stop();
      }
    },
  };
}
