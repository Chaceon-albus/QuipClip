import {
  Fragment,
  useEffect,
  useId,
  useMemo,
  useRef,
  type ReactNode,
  type Ref,
} from "react";
import { useTranslation } from "react-i18next";
import { CheckIcon } from "lucide-react";
import { Select as SelectPrimitive } from "radix-ui";
import { useShallow } from "zustand/react/shallow";
import { Notice } from "@/components/common/Notice";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { withOutputSize, type OutputSize } from "@/features/export/outputSize";
import { useExportStore } from "@/features/export/store";
import { canCopyAudio, resolveExportAudioMode } from "@/features/export/audioCopy";
import {
  resolveExportStreams,
  type ExportStreamChoice,
  type ExportStreamKind,
} from "@/features/export/streamChoice";
import { useFfmpegStore } from "@/features/ffmpeg";
import { resolveTimecodeDisplay } from "@/features/playback";
import { useSettingsStore, type SettingsSection } from "@/features/settings";
import { presetTestFingerprint } from "@/features/settings/presetTest";
import {
  presetTestStore,
  selectPresetTestView,
  usePresetTestStore,
} from "@/features/settings/presetTestStore";
import { useTimecodePreference } from "@/features/settings/timecodePreference";
import {
  narrowToExportScope,
  resolveExportScope,
  type ExportScope,
} from "@/features/export/scope";
import { useMediaStore, type MediaStoreState } from "@/features/media";
import {
  selectExportSegmentCount,
  totalExportSegments,
  useTimelineStore,
  type TimelineStoreState,
} from "@/features/timeline";
import { getResolvedLanguage } from "@/i18n";
import { cn } from "@/lib/utils";
import { DefaultBadge } from "@/components/settings/DefaultBadge";
import { joinDescribedBy } from "@/components/settings/presetPresenter";
import {
  PresetTestAnnouncement,
  PresetTestStatus,
} from "@/components/settings/PresetTestStatus";
import { usePresetTestSync } from "@/components/settings/presetTestSync";
import { usePresetTestAction } from "@/components/settings/usePresetTestAction";
import { presentSettingsError } from "@/components/settings/settingsErrorPresenter";
import type { Preset } from "@/features/settings/types";
import {
  decideSetupAutoTest,
  presentExportSummarySentence,
  presentScopeSourceFile,
  presentSelectedSegmentsLine,
  scopeDurationTicks,
  presentPresetOptions,
  presentPresetSummary,
  presentSetupEncoderMark,
  presentSetupPresetTest,
  presentSetupSettingsSection,
  presentSizeEstimate,
  resolveExportSetupStepState,
  type ExportSummarySentenceView,
  type PresetOptionView,
  type PresetSummaryGroupView,
  type PresetSummaryRowView,
  type SetupBlockerView,
} from "./exportSetupPresenter";
import {
  presentCopyAudioSwitch,
  presentStreamSummary,
  presentStreamSwitches,
  type CopyAudioSwitchView,
  type StreamSwitchView,
} from "./exportStreamsPresenter";
import { useExportSourceFacts } from "./useExportSourceFacts";
import { ExportErrorDetails } from "./ExportErrorDetails";
import {
  presentAdjustSwitch,
  presentGainField,
  presentLoudnessLines,
  type AdjustSwitchView,
  type GainFieldView,
  type LoudnessLinesView,
} from "./loudnessAdjustPresenter";
import type { LoudnessMeasurement } from "@/features/loudness/store";
import { useSequenceMediaStore } from "@/features/sequence";

const selectClips = (state: TimelineStoreState) => state.clips;
const selectSequenceSegments = (state: TimelineStoreState) => state.sequenceSegments;
const selectSequenceSources = (state: TimelineStoreState) => state.sequenceSources;
const selectSegments = (state: TimelineStoreState) => state.segments;
const selectSourceId = (state: TimelineStoreState) => state.sourceId;
const selectImportedSources = (state: MediaStoreState) => state.sources;

type Translate = (key: string, options?: Record<string, string | number>) => string;

/**
 * The first line of the step: what the export writes, and how long it is.
 *
 * A shortened file name shows the whole name in its tooltip. The tooltip reaches only a
 * mouse, so assistive technology reads a second, visually hidden copy of the whole sentence
 * with the whole name, and not the shortened copy. Both copies are the one catalog message.
 */
function SummarySentence({
  view,
  translate,
}: {
  view: ExportSummarySentenceView;
  translate: Translate;
}) {
  const sentence = (fileName: string) =>
    translate(view.key, { count: view.count, fileName, duration: view.duration });
  if (!view.shortened) {
    return <p className="text-sm text-foreground">{sentence(view.fileName)}</p>;
  }
  return (
    <p className="text-sm text-foreground">
      <span aria-hidden="true" title={view.title}>
        {sentence(view.fileName)}
      </span>
      <span className="sr-only">{sentence(view.fullFileName)}</span>
    </p>
  );
}

/** What a row of the summary can carry besides its value. */
type RowSlot = {
  /** A control in place of the value text, such as the Gain field. */
  readonly value?: ReactNode;
  /** A control at the end of the row, on the first line of its value. */
  readonly trailing?: ReactNode;
  /** Rows of their own after the row, in the same grid, such as the lines of a measurement. */
  readonly after?: ReactNode;
};

/**
 * The rows of one part of the preset summary. Every list has the same label column, so the
 * values of the container row and of both groups start at one edge.
 *
 * `slots` can give a row a control in place of its value, a control at its end, and rows after
 * it. A control at the end sits on the first line of the value, so it needs no row of its own and
 * does not move when the value wraps. The value keeps the rest of the line and wraps in front of
 * the control.
 */
function SummaryRows({
  rows,
  slots = {},
  translate,
}: {
  rows: readonly PresetSummaryRowView[];
  slots?: Readonly<Record<string, RowSlot>>;
  translate: Translate;
}) {
  return (
    <dl className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1">
      {rows.map((row) => {
        const slot = slots[row.id];
        // An encoder name is free text of up to 64 characters with no space in it.
        const value = slot?.value ?? translate(row.valueKey, row.valueValues);
        return (
          <Fragment key={row.id}>
            <dt className="text-muted-foreground">{translate(row.labelKey)}</dt>
            {slot?.trailing ? (
              <dd className="flex items-start justify-between gap-3">
                <span className="min-w-0 wrap-anywhere text-foreground">{value}</span>
                {slot.trailing}
              </dd>
            ) : (
              <dd className="wrap-anywhere text-foreground">{value}</dd>
            )}
            {slot?.after}
          </Fragment>
        );
      })}
    </dl>
  );
}

/**
 * The test of the selected preset on this machine: one summary row with the status line, the
 * FFmpeg line of a result that did not pass cleanly, and "Test" or "Test Again".
 *
 * When the step opens, it reads the stored results, and it tests the selected preset once in
 * the background when that read finds no stored result for it (`decideSetupAutoTest`). It
 * decides only on a read that started after it opened, not on a read that was in flight
 * before. It decides once for each fingerprint of a preset on each binary, so a preset that the
 * user selects later is tested once as well. It waits while a read of the stored results is in
 * flight, such as the read that a new revision of the settings document starts (ADR 090). A
 * background test is not announced; "Test Again" is. A result is information: no state of it
 * disables "Export…" (ADR 006).
 */
function PresetTestRow({
  preset,
  translate,
}: {
  preset: Preset;
  translate: Translate;
}) {
  usePresetTestSync();
  const testState = usePresetTestStore(
    useShallow((state) => ({
      stored: state.stored,
      runs: state.runs,
      storedStatus: state.storedStatus,
      storedReadPublished: state.storedReadPublished,
      storedReading: state.storedReading,
      generation: state.generation,
    })),
  );
  const exportStatus = useExportStore((state) => state.status);
  const view = selectPresetTestView(testState, preset, preset);
  const row = presentSetupPresetTest(view, exportStatus);
  const statusId = useId();
  const { announcement, start } = usePresetTestAction();

  // The number of the newest read that had started when the step opened. The read that the
  // sync above starts gets a higher number. A read that was in flight before the step opened
  // has this number or a lower one, so its result does not decide (ADR 090).
  const readAtOpenRef = useRef<number | null>(null);
  if (readAtOpenRef.current === null) {
    readAtOpenRef.current = presetTestStore.getState().storedReadStarted;
  }
  // The presets that this opening decided about, by binary generation and fingerprint.
  const decidedRef = useRef(new Set<string>());
  const decisionKey = `${testState.generation}:${presetTestFingerprint(preset)}`;
  useEffect(() => {
    if (decidedRef.current.has(decisionKey)) {
      return;
    }
    const decision = decideSetupAutoTest({
      readAtOpen: readAtOpenRef.current ?? 0,
      readPublished: testState.storedReadPublished,
      storedStatus: testState.storedStatus,
      storedReading: testState.storedReading,
      view,
      exportStatus,
    });
    if (decision === "wait") {
      return;
    }
    decidedRef.current.add(decisionKey);
    if (decision === "run") {
      void presetTestStore.getState().runTest(preset);
    }
  }, [
    decisionKey,
    exportStatus,
    preset,
    testState.storedReadPublished,
    testState.storedReading,
    testState.storedStatus,
    view,
  ]);

  return (
    <dl className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1">
      <dt className="text-muted-foreground">
        {translate("settings.presetTest.summaryLabel")}
      </dt>
      <dd className="min-w-0 space-y-1">
        <PresetTestStatus id={statusId} view={row.status} />
        {/* The negative margin keeps the text on the left edge of the column, as Manage
            Presets does under the select. */}
        <Button
          variant="link"
          size="xs"
          className="-mx-1 h-auto px-1 py-0.5"
          disabled={row.actionDisabled}
          aria-describedby={statusId}
          onClick={() => {
            start(preset);
          }}
        >
          {translate(row.actionKey)}
        </Button>
        <PresetTestAnnouncement text={announcement} />
      </dd>
    </dl>
  );
}

/**
 * The switch at the end of a group heading. It chooses whether the export writes the stream
 * of the group (ADR 036).
 *
 * A locked switch carries `aria-disabled` and not `disabled`, so it keeps the focus and shows
 * its tooltip, and it ignores a toggle. Its description (`aria-describedby`) is a hidden copy
 * of the reason. The tooltip describes only its trigger, the span, and only while it shows. A
 * hidden element still gives a description, and a reading of the page does not read it twice.
 *
 * The tooltip trigger is a span around the switch. Radix writes the state of the tooltip to
 * `data-state` of its trigger, and on the switch it would replace the checked state that the
 * switch styles read. The span and the tooltip stay mounted when the lock changes, so the
 * switch keeps the focus. The tooltip shows only for a locked switch.
 */
function StreamSwitch({
  view,
  frozen,
  onCheckedChange,
  translate,
}: {
  view: StreamSwitchView;
  /** True while the save panel is open: the request already holds the choice. */
  frozen: boolean;
  onCheckedChange: (kind: ExportStreamKind, on: boolean) => void;
  translate: Translate;
}) {
  const reasonId = useId();
  const reason = view.lockKey !== null ? translate(view.lockKey) : null;
  const locked = reason !== null || frozen;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="inline-flex">
          <Switch
            size="sm"
            checked={view.checked}
            onCheckedChange={(checked) => {
              if (!locked) {
                onCheckedChange(view.kind, checked);
              }
            }}
            aria-label={translate(view.labelKey)}
            aria-disabled={locked ? true : undefined}
            aria-describedby={reason !== null ? reasonId : undefined}
            // 70 % keeps the on state of a locked switch readable: a source without audio
            // shows a locked video switch on every export.
            className="aria-disabled:opacity-70"
          />
          {reason !== null ? (
            <span id={reasonId} hidden>
              {reason}
            </span>
          ) : null}
        </span>
      </TooltipTrigger>
      {reason !== null ? <TooltipContent>{reason}</TooltipContent> : null}
    </Tooltip>
  );
}

/**
 * A switch with its visible label at the end of a row of the Audio group: the copy of the audio
 * at the end of the Encoder row (ADR 048), and Adjust at the end of the Gain row (ADR 061).
 * While the save panel is open it is frozen as the stream switches are: it carries
 * `aria-disabled`, keeps the focus, and ignores a toggle.
 *
 * A switch with a lock reason is off and locked in the same way. Its reason shows only in a
 * tooltip, on hover and on focus, and a hidden copy of it describes the switch, as for the stream
 * switches. The copy is locked so while Adjust is on.
 *
 * The switch is 6 px under the switch of the heading. Its click area reaches 4 px above and
 * below it, not the 8 px of a switch, so it stops in the space between the two switches and
 * does not cover the track of the switch above it.
 */
function LabeledSwitch({
  labelKey,
  checked,
  lockKey = null,
  frozen,
  onCheckedChange,
  translate,
}: {
  labelKey: string;
  checked: boolean;
  /** The reason of a locked switch, or null. */
  lockKey?: string | null;
  frozen: boolean;
  onCheckedChange: (on: boolean) => void;
  translate: Translate;
}) {
  const switchId = useId();
  const reasonId = useId();
  const reason = lockKey !== null ? translate(lockKey) : null;
  const locked = reason !== null || frozen;
  return (
    <span className="inline-flex items-center gap-1.5">
      <label
        htmlFor={switchId}
        className={cn(
          "whitespace-nowrap text-muted-foreground select-none",
          locked && "opacity-70",
        )}
      >
        {translate(labelKey)}
      </label>
      <Tooltip>
        <TooltipTrigger asChild>
          <span className="inline-flex">
            <Switch
              id={switchId}
              size="sm"
              checked={checked}
              onCheckedChange={(next) => {
                if (!locked) {
                  onCheckedChange(next);
                }
              }}
              aria-disabled={locked ? true : undefined}
              aria-describedby={reason !== null ? reasonId : undefined}
              className="after:-inset-y-1 aria-disabled:opacity-70"
            />
            {reason !== null ? (
              <span id={reasonId} hidden>
                {reason}
              </span>
            ) : null}
          </span>
        </TooltipTrigger>
        {reason !== null ? <TooltipContent>{reason}</TooltipContent> : null}
      </Tooltip>
    </span>
  );
}

/** The Gain field of the Gain row while Adjust is on, with its unit and the message of a value
 * that is not valid. */
function GainField({
  view,
  label,
  issueId,
  onTextChange,
  translate,
}: {
  view: GainFieldView;
  label: string;
  /** The id of the message of a value that is not valid, which the Export button also names. */
  issueId: string;
  onTextChange: (text: string) => void;
  translate: Translate;
}) {
  return (
    <span className="flex flex-col gap-0.5">
      <span className="inline-flex items-center gap-1.5">
        <Input
          type="number"
          inputMode="decimal"
          value={view.text}
          min={view.min}
          max={view.max}
          step={view.step}
          disabled={view.disabled}
          aria-label={label}
          aria-invalid={view.issue !== null ? true : undefined}
          aria-describedby={view.issue !== null ? issueId : undefined}
          onChange={(event) => {
            onTextChange(event.target.value);
          }}
          className="h-6 w-20 px-1.5 text-xs md:text-xs"
        />
        <span className="text-muted-foreground">
          {translate("settings.preset.unitDecibels")}
        </span>
      </span>
      {view.issue !== null ? (
        <span id={issueId} className="text-destructive-text">
          {translate(view.issue.key, view.issue.values)}
        </span>
      ) : null}
    </span>
  );
}

const AFTER_TONE_CLASS = {
  normal: "text-foreground",
  warning: "text-warning-text",
  destructive: "text-destructive-text",
} as const;

/**
 * The Measured and After gain lines under the Gain row (ADR 061), as rows of the summary list.
 * The Measured line shows the progress, the values, or the failure with its diagnostic. The After
 * gain line shows the values after the gain, in the tone of its true peak.
 */
function LoudnessLines({
  view,
  measuredId,
  translate,
}: {
  view: LoudnessLinesView;
  /** The id of the Measured line, which the Export button names while it waits. */
  measuredId: string;
  translate: Translate;
}) {
  const { measured, after } = view;
  return (
    <>
      <dt className="text-muted-foreground">
        {translate("export.setup.measuredLabel")}
      </dt>
      <dd id={measuredId} className="min-w-0 wrap-anywhere text-foreground">
        {measured.kind === "failed" ? (
          <span className="flex flex-col gap-1">
            <span className="text-destructive-text">
              {translate(measured.text.key, { reason: translate(measured.reasonKey) })}
            </span>
            {measured.detail !== null ? (
              <ExportErrorDetails detail={measured.detail} />
            ) : null}
          </span>
        ) : (
          translate(measured.text.key, measured.text.values)
        )}
      </dd>
      {after !== null ? (
        <>
          <dt className="text-muted-foreground">
            {translate("export.setup.afterGainLabel")}
          </dt>
          <dd className={cn("min-w-0 wrap-anywhere", AFTER_TONE_CLASS[after.tone])}>
            {translate(after.text.key, after.text.values)}
          </dd>
        </>
      ) : null}
    </>
  );
}

/** What the Audio group shows for the Adjust switch of its Gain row (ADR 061). */
type AdjustGroupView = {
  readonly switchView: AdjustSwitchView;
  /** The Gain field, while Adjust is on. */
  readonly field: GainFieldView | null;
  /** The two lines, while Adjust is on and a measurement started. */
  readonly lines: LoudnessLinesView | null;
  readonly ids: AdjustDescriptionIds;
};

/** The ids of the two reasons that the Export button names while Adjust holds the export. */
export type AdjustDescriptionIds = {
  /** The Measured line, while the measurement runs. */
  readonly measured: string;
  /** The message of a gain that is not valid. */
  readonly issue: string;
};

/**
 * One group of the preset summary, named by its heading, with the switch of its stream at the
 * end of the heading. The Audio group can also carry the switch that asks for a copy of the
 * audio, at the end of its Encoder row, and the Adjust switch at the end of its Gain row with the
 * Gain field and the two lines of the measurement (ADR 061). The Encoder row names the encoder of
 * the preset, or the codec of the source while the copy is on, so the switch keeps its place and
 * its focus when it changes. Each switch is on the row that it changes.
 */
function SummaryGroup({
  group,
  streamSwitch,
  copyAudioSwitch,
  adjust,
  streamsFrozen,
  onStreamChange,
  onCopyAudioChange,
  onAdjustChange,
  onGainTextChange,
  translate,
}: {
  group: PresetSummaryGroupView;
  streamSwitch: StreamSwitchView;
  copyAudioSwitch: CopyAudioSwitchView | null;
  adjust: AdjustGroupView | null;
  streamsFrozen: boolean;
  onStreamChange: (kind: ExportStreamKind, on: boolean) => void;
  onCopyAudioChange: (on: boolean) => void;
  onAdjustChange: (on: boolean) => void;
  onGainTextChange: (text: string) => void;
  translate: Translate;
}) {
  const headingId = useId();
  const slots: Record<string, RowSlot> = {};
  if (copyAudioSwitch) {
    slots.audioEncoder = {
      trailing: (
        <LabeledSwitch
          labelKey={copyAudioSwitch.labelKey}
          checked={copyAudioSwitch.checked}
          lockKey={copyAudioSwitch.lockKey}
          frozen={streamsFrozen}
          onCheckedChange={onCopyAudioChange}
          translate={translate}
        />
      ),
    };
  }
  if (adjust !== null && group.rows.some((row) => row.id === "audioGain")) {
    slots.audioGain = {
      trailing: (
        <LabeledSwitch
          labelKey={adjust.switchView.labelKey}
          checked={adjust.switchView.checked}
          frozen={streamsFrozen}
          onCheckedChange={onAdjustChange}
          translate={translate}
        />
      ),
      value:
        adjust.field !== null ? (
          <GainField
            view={adjust.field}
            label={translate("settings.preset.audioGainLabel")}
            issueId={adjust.ids.issue}
            onTextChange={onGainTextChange}
            translate={translate}
          />
        ) : undefined,
      after:
        adjust.lines !== null ? (
          <LoudnessLines
            view={adjust.lines}
            measuredId={adjust.ids.measured}
            translate={translate}
          />
        ) : undefined,
    };
  }
  return (
    <div role="group" aria-labelledby={headingId} className="space-y-1">
      <div className="flex items-center justify-between gap-3">
        <h3 id={headingId} className="font-medium text-foreground">
          {translate(group.headingKey)}
        </h3>
        <StreamSwitch
          view={streamSwitch}
          frozen={streamsFrozen}
          onCheckedChange={onStreamChange}
          translate={translate}
        />
      </div>
      {group.rows.length > 0 ? (
        <SummaryRows rows={group.rows} slots={slots} translate={translate} />
      ) : null}
      {group.noteKey ? (
        <p className="text-muted-foreground">{translate(group.noteKey)}</p>
      ) : null}
    </div>
  );
}

/**
 * One item of the preset select. The first line is the name and, for the default preset, the
 * Default badge. The second line is the summary line of the preset list row and its encoder
 * mark. For an audio source, it is the summary of the audio instead (`presentPresetOptions`).
 *
 * The item is built from the Radix parts and not from `SelectItem` of `ui/select.tsx`. That
 * component puts all of its children in `ItemText`, and Radix copies the children of the
 * selected `ItemText` into the trigger (`SelectValue`). Here `ItemText` holds only the name,
 * so the closed select never shows the second line. `ItemText` also names the option
 * (`aria-labelledby`) and gives the text that typeahead matches, so both use the name only. The
 * badge and the second line describe the option (`aria-describedby`). The item keeps the
 * padding, the corners and the highlight of `SelectItem`. The second line keeps its muted colour
 * on the highlighted item, as on the selected row of the preset list.
 *
 * Measured with the WCAG 2 formula against the palette in `globals.css`, the text of the second
 * line against the popover and against the accent of the highlighted item. The warning badge is
 * over its /10 warning fill, and the neutral badge is on its own `muted` fill:
 * | Text             | Item, light | Highlighted, light | Item, dark | Highlighted, dark |
 * | ---------------- | ----------- | ------------------ | ---------- | ----------------- |
 * | Summary line     | 5.88:1      | 4.61:1             | 6.49:1     | 5.03:1            |
 * | Warning badge    | 5.74:1      | 4.57:1             | 7.80:1     | 5.92:1            |
 * | Neutral badge    | 5.16:1      | 5.16:1             | 6.10:1     | 6.10:1            |
 * `DefaultBadge` holds the ratios of the Default badge.
 *
 * The first line is a grid with a `minmax(0,1fr)` column, because Radix drops a `className` on
 * `ItemText`: the grid gives the unstyled `ItemText` span a minimum width of zero, so a long
 * name shortens with an ellipsis and does not push the badge out of the item.
 */
function PresetOption({
  option,
  translate,
}: {
  option: PresetOptionView;
  translate: Translate;
}) {
  const badgeId = useId();
  const detailId = useId();
  const summaryText = translate(option.summary.key, option.summary.values);
  const mark = option.encoderMark;
  return (
    <SelectPrimitive.Item
      value={option.id}
      aria-describedby={joinDescribedBy(option.isDefault && badgeId, detailId)}
      className="relative flex w-full cursor-default flex-col gap-0.5 rounded-md py-1 pr-8 pl-1.5 text-sm outline-hidden select-none focus:bg-accent focus:text-accent-foreground data-disabled:pointer-events-none data-disabled:opacity-50"
    >
      {/* The check sits on the line of the name. */}
      <span className="pointer-events-none absolute top-1.5 right-2 flex size-4 items-center justify-center">
        <SelectPrimitive.ItemIndicator>
          <CheckIcon className="pointer-events-none size-4" />
        </SelectPrimitive.ItemIndicator>
      </span>
      <span className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-1.5">
        <SelectPrimitive.ItemText>
          {/* A block, so it shortens here and in the trigger, where it is a flex item of the
              value span. The title shows the whole name. */}
          <span className="block truncate" title={option.name}>
            {option.name}
          </span>
        </SelectPrimitive.ItemText>
        {option.isDefault ? <DefaultBadge id={badgeId} /> : null}
      </span>
      <span id={detailId} className="flex min-w-0 items-center gap-1.5">
        <span className="truncate text-2xs text-muted-foreground" title={summaryText}>
          {summaryText}
        </span>
        {mark ? (
          <span
            className={cn(
              "ml-auto shrink-0 rounded px-1.5 py-0.5 text-2xs leading-none font-semibold whitespace-nowrap",
              mark.tone === "warning"
                ? "bg-warning/10 text-warning-text"
                : "bg-muted text-muted-foreground",
            )}
          >
            {translate(mark.badgeKey)}
            {/* The encoder and the reason, for a screen reader. The setup step shows both
                under the select for the selected preset. */}
            <span className="sr-only">
              {` ${translate(mark.titleKey, mark.titleValues)} ${translate(mark.reasonKey)}`}
            </span>
          </span>
        ) : null}
      </span>
    </SelectPrimitive.Item>
  );
}

export interface ExportSetupProps {
  /**
   * The scope of the setup step (ADR 067). Each fact of the step reads the segments of the scope:
   * the count, the total duration, the sources, the streams, the summary and the size estimate.
   */
  scope: ExportScope;
  /** The picture size of the export, when Rust gave one (ADR 104). */
  outputSize: OutputSize | null;
  /** Identifier of the currently chosen preset, or null if no preset is available. */
  selectedPresetId: string | null;
  /** Currently selected preset, or null if absent. */
  selectedPreset: Preset | null;
  /** Active setup blocker, or null if export can proceed. */
  blocker: SetupBlockerView | null;
  /** Callback fired when the user selects a different preset from the dropdown. */
  onSelect: (presetId: string) => void;
  /**
   * The effective stream switches (ADR 036, ADR 087): the choice of the session for the selected
   * preset, or the default streams of that preset until the store takes them. Every part of the
   * step that reads the streams reads this choice.
   */
  streamChoice: ExportStreamChoice;
  /**
   * Callback fired when the user turns a stream on or off. A locked switch does not call it,
   * so it never asks to turn off the last stream.
   */
  onStreamChange: (kind: ExportStreamKind, on: boolean) => void;
  /**
   * True when the user asked for a copy of the audio for this session (ADR 048). The switch
   * shows only where the step offers the copy.
   */
  copyAudio: boolean;
  /** Callback fired when the user turns the copy of the audio on or off. */
  onCopyAudioChange: (on: boolean) => void;
  /**
   * True when the Adjust switch of the Gain row is on for this session (ADR 061). The step then
   * resolves the audio mode to `encode`, because a copy applies no gain.
   */
  adjustGain: boolean;
  /** Callback fired when the user turns the Adjust switch on or off (ADR 061). */
  onAdjustGainChange: (on: boolean) => void;
  /**
   * True while the step measures for the Adjust switch. While the switch is on and the step does
   * not measure, because the preset cannot export or no request can be built, the field shows
   * the gain of the preset and cannot change.
   */
  adjustAvailable: boolean;
  /** The ids of the reasons that the Export button names while Adjust holds the export. */
  adjustDescriptionIds: AdjustDescriptionIds;
  /** The text of the Gain field while Adjust is on. */
  gainText: string;
  /** Callback fired when the user changes the text of the Gain field. */
  onGainTextChange: (text: string) => void;
  /** The measurement of the audio while Adjust is on (ADR 061). */
  measurement: LoudnessMeasurement;
  /**
   * True while the save panel is open. The request already holds the stream choice and the
   * copy of the audio, so the switches do not change until the panel closes.
   */
  streamsFrozen?: boolean;
  /**
   * Opens the Settings window at `section`: from Open Settings when no preset can be listed,
   * and from Manage Presets under the preset select. The Settings window is a window of its
   * own, so the export dialog stays open on this step with the preset choice kept, and the
   * step lists each change that Settings saves.
   */
  onOpenSettings: (section: SettingsSection) => void;
  /**
   * Takes the first control of the step: the preset select, or Open Settings when no preset
   * can be listed. The dialog gives it the focus after Back.
   */
  firstControlRef?: Ref<HTMLButtonElement>;
}

/**
 * Presentational component for the export dialog setup step.
 *
 * Implements ADR 024:
 * - Allows choosing the preset before triggering the native save dialog.
 * - Displays non-blocking capability warnings for unavailable encoders.
 * - Shows a container-audio encoder mismatch as an alert.
 * - Shows an empty library as a neutral notice, because it is not an error, and a settings
 *   file that did not load as an alert. Both offer Open Settings.
 * - Shows each preset in the select as the preset list shows it: the name, the Default badge,
 *   and the summary line with its encoder mark. The closed select shows the name and the
 *   badge only.
 * - Offers Manage Presets under the select, which opens the Presets tab of Settings on the
 *   selected preset. The step stays, with the choice kept, while Settings is open. The step
 *   shows only while the export store is idle (`resolveExportDialogStep`), so the action never
 *   shows while an export runs. A test in `exportDialogFrame.test.ts` holds that rule.
 * - States the export in one sentence at the top: the segment count, the file name, and the
 *   total duration that the Export tooltip of the title bar also shows (ADR 028).
 * - Summarizes the preset under Video and Audio. A "Same as Source" value names the value of
 *   the open source.
 * - Puts a switch at the end of the Video and the Audio heading, which chooses the streams
 *   that the export writes (ADR 036). A group that the export does not write shows one line in
 *   place of its rows, and the Container row names the file of an audio-only export. The size
 *   estimate, the encoder marks and the blocker follow the choice.
 * - Puts a Copy Audio switch at the end of the Encoder row of the Audio group, where the step
 *   offers a copy of the audio of one segment (ADR 048). While the copy is on, the Audio group
 *   names the codec, the sample rate and the channels of the source, and the step has no size
 *   estimate. The blocker and the mark of the audio encoder stay, because the backend encodes
 *   the audio with the preset when it cannot copy it.
 * - Estimates the output size when the bitrate of each stream that the export writes is
 *   known.
 * - Shows the test of the selected preset on this machine at the top of the summary, and
 *   tests each preset that the step shows once in the background when no stored result
 *   exists for it. The result does not block the export.
 */
export function ExportSetup({
  scope,
  outputSize,
  selectedPresetId,
  selectedPreset,
  blocker,
  onSelect,
  streamChoice,
  onStreamChange,
  copyAudio,
  onCopyAudioChange,
  adjustGain,
  onAdjustGainChange,
  adjustAvailable,
  adjustDescriptionIds,
  gainText,
  onGainTextChange,
  measurement,
  streamsFrozen = false,
  onOpenSettings,
  firstControlRef,
}: ExportSetupProps) {
  const { t, i18n } = useTranslation();
  const translate = t as Translate;

  const resolvedLanguage = getResolvedLanguage(i18n);
  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(resolvedLanguage),
    [resolvedLanguage],
  );

  // The open source and its segments, read as the title bar reads them, so the sentence shows
  // the duration of the Export tooltip in the same timecode format (ADR 028).
  const media = useSequenceMediaStore((state) => state.media);
  const probe = media?.probe ?? null;
  const timecodePreference = useTimecodePreference((state) => state.format);
  const timecodeDisplay = useMemo(
    () => resolveTimecodeDisplay(timecodePreference, probe),
    [timecodePreference, probe],
  );
  // The number of the segments of the export, which the line of a list names (ADR 067).
  const exportSegmentCount = useTimelineStore(selectExportSegmentCount);
  // The timeline, from which each fact below reads the segments of the scope of the step
  // (ADR 067). Nothing changes the timeline while the modal dialog shows, except an import that
  // ends, so the memo below rarely runs again.
  const clips = useTimelineStore(selectClips);
  const sequenceSegments = useTimelineStore(selectSequenceSegments);
  const sequenceSources = useTimelineStore(selectSequenceSources);
  const segments = useTimelineStore(selectSegments);
  const sourceId = useTimelineStore(selectSourceId);
  const imported = useMediaStore(selectImportedSources);
  const scoped = useMemo(() => {
    const whole = { clips, sequenceSegments, sequenceSources, segments, sourceId };
    return {
      whole,
      timeline: narrowToExportScope(whole, scope),
      segments: resolveExportScope(whole, scope).segments,
    };
  }, [clips, sequenceSegments, sequenceSources, segments, sourceId, scope]);
  const segmentCount = scoped.segments.length;
  // What the export writes with the preset value `source`, and the facts of the copy of the
  // audio (ADR 053): with one clip, its probe; with several, the canvas, the highest frame rate
  // and the widest audio of the sources of the pieces, by the rules that the plan applies.
  const sourceFacts = useExportSourceFacts(probe, scope);
  const outputSource = sourceFacts.output;
  // The total of the Export tooltip, for the sentence only, of the segments that the count
  // counts (ADR 066). For a list, it adds the segments of the scope (ADR 067).
  const segmentTotal = useMemo(
    () => totalExportSegments(scoped.timeline, probe, timecodeDisplay),
    [scoped, probe, timecodeDisplay],
  );
  // The size estimate reads the exact duration in ticks, never the display total.
  const durationTicks = useMemo(
    () => scopeDurationTicks(scoped.whole, scope),
    [scoped, scope],
  );
  // The sentence names the file of the segments of the scope, or no file when they read several
  // (ADR 067).
  const sourceFile = presentScopeSourceFile({
    scope,
    segments: scoped.segments,
    wholeExportFileName: media?.fileName ?? null,
    // With one clip, the media of the sequence is the media of that clip, the one source.
    fileOf: (id) =>
      imported[id] ?? (clips.length <= 1 ? (media ?? undefined) : undefined),
  });
  const summarySentence = presentExportSummarySentence({
    fileName: sourceFile.kind === "file" ? sourceFile.fileName : null,
    severalFiles: sourceFile.kind === "several",
    segmentCount,
    segmentTotal,
    display: timecodeDisplay,
  });
  const selectedLine = presentSelectedSegmentsLine(
    scope,
    segmentCount,
    exportSegmentCount,
  );
  const sentenceNode = summarySentence ? (
    <SummarySentence view={summarySentence} translate={translate} />
  ) : null;
  // A list shows one more line under the sentence (ADR 067).
  const sentence =
    selectedLine === null ? (
      sentenceNode
    ) : (
      <div className="space-y-1">
        {sentenceNode}
        <p className="text-xs text-muted-foreground">
          {translate(selectedLine.key, selectedLine.values)}
        </p>
      </div>
    );

  // Read capability status with the same shallow selector as PresetLibrarySection
  const ffmpegState = useFfmpegStore(
    useShallow((state) => ({ status: state.status, results: state.results })),
  );

  const settings = useSettingsStore((state) => state.settings);
  const status = useSettingsStore((state) => state.status);
  const error = useSettingsStore((state) => state.error);

  const stepState = resolveExportSetupStepState({ settings, status, error });
  const settingsSection = presentSetupSettingsSection(stepState);
  const openSettingsButton =
    settingsSection !== null ? (
      <Button
        ref={firstControlRef}
        variant="outline"
        size="sm"
        onClick={() => {
          onOpenSettings(settingsSection);
        }}
      >
        {t("export.action.openSettings")}
      </Button>
    ) : null;

  // The sentence states the segments, which do not depend on the settings, so every state of
  // the step shows it first.
  if (stepState === "loading") {
    return (
      <div className="space-y-3 py-2">
        {sentence}
        <p className="text-sm text-muted-foreground">{t("common.loading")}</p>
      </div>
    );
  }

  if (stepState === "error") {
    const errorView = presentSettingsError(error);
    return (
      <div className="space-y-3 py-2">
        {sentence}
        {errorView ? (
          <Notice tone="destructive" role="alert">
            {translate(errorView.key, errorView.values)}
          </Notice>
        ) : null}
        <p className="text-xs text-muted-foreground">
          {t("export.setup.settingsErrorHint")}
        </p>
        {openSettingsButton}
      </div>
    );
  }

  // An empty library is a state the user can change, not an error, so the notice is
  // neutral. The button stays outside the notice, because the notice is a live region.
  if (stepState === "empty") {
    return (
      <div className="space-y-3 py-2">
        {sentence}
        <Notice tone="neutral" role="status">
          <p>{t("export.setup.noPresets")}</p>
        </Notice>
        {openSettingsButton}
      </div>
    );
  }

  // The streams that the export writes, as the dialog resolves them for the blocker and the
  // request.
  const streams = resolveExportStreams(streamChoice, outputSource);
  const streamSwitches = presentStreamSwitches(streamChoice, outputSource);
  // The copy of the audio (ADR 048), as the dialog resolves it for the request. The encoder
  // mark and the blocker do not read it: the backend encodes the audio with the preset when it
  // cannot copy it.
  const copyOffered =
    selectedPreset !== null &&
    canCopyAudio({
      probe: sourceFacts.copyProbe,
      container: selectedPreset.container,
      streams,
      segmentCount: sourceFacts.copySegmentCount,
    });
  const copyAudioSwitch = presentCopyAudioSwitch(copyAudio, copyOffered, adjustGain);
  // The Adjust switch of the Gain row, with the field and the two lines while it is on (ADR 061).
  const locale = numberFormatter.resolvedOptions().locale;
  const gainField = adjustGain
    ? presentGainField(
        gainText,
        measurement.status === "measuring" || !adjustAvailable,
        streamsFrozen,
      )
    : null;
  const adjust = {
    switchView: presentAdjustSwitch(adjustGain),
    field: gainField,
    lines:
      gainField !== null
        ? presentLoudnessLines(measurement, gainField.tenthsDb, locale)
        : null,
    ids: adjustDescriptionIds,
  };
  const audioMode = resolveExportAudioMode(copyAudio, copyOffered, adjustGain);
  // The mark of the shown preset weighs the effective streams, and the mark of each other preset
  // weighs its own default streams, which the step applies when the user selects it (ADR 087).
  const options = settings
    ? presentPresetOptions(settings, ffmpegState, numberFormatter, {
        shownPresetId: selectedPreset?.id ?? null,
        shownStreams: streams,
        source: outputSource,
      })
    : [];
  const selectedOption =
    options.find((option) => option.id === selectedPresetId) ?? null;
  const encoderMark = selectedPreset
    ? presentSetupEncoderMark(ffmpegState, selectedPreset, streams)
    : null;
  const summary = selectedPreset
    ? presentStreamSummary(
        presentPresetSummary(
          selectedPreset,
          numberFormatter,
          withOutputSize(outputSource, outputSize),
          audioMode,
        ),
        selectedPreset.container,
        streams,
      )
    : null;
  const sizeEstimate =
    selectedPreset && probe
      ? presentSizeEstimate(
          {
            preset: selectedPreset,
            streams,
            durationTicks,
            videoTimeBase: probe.videoTimeBase,
            audioMode,
          },
          numberFormatter,
        )
      : null;

  return (
    <div className="space-y-4 py-2">
      {sentence}

      {/* Preset Selector */}
      <div className="space-y-1.5">
        <label
          htmlFor="export-preset-select"
          className="text-xs font-medium text-muted-foreground"
        >
          {t("export.setup.presetLabel")}
        </label>
        <Select value={selectedPresetId ?? undefined} onValueChange={onSelect}>
          <SelectTrigger
            ref={firstControlRef}
            id="export-preset-select"
            className="w-full"
          >
            {/* The value span shrinks, because it clips its overflow, and the name in it
                shortens. The badge then keeps its place beside the chevron. */}
            <SelectValue />
            {selectedOption?.isDefault ? <DefaultBadge className="ml-auto" /> : null}
          </SelectTrigger>
          {/* The list opens under the trigger, at the width of the trigger. The other
              selects align the selected item with the trigger, and this two-line item would
              then open with its name above the name in the trigger. A long name shortens and
              does not widen the list past the dialog. Near the bottom edge of the window, the
              list opens above the trigger, or scrolls. */}
          <SelectContent position="popper" className="w-(--radix-select-trigger-width)">
            {options.map((option) => (
              <PresetOption key={option.id} option={option} translate={translate} />
            ))}
          </SelectContent>
        </Select>
        {/* The negative margin keeps the text on the left edge of the select and gives the
            focus ring room around the text. */}
        <Button
          variant="link"
          size="xs"
          className="-mx-1 h-auto px-1 py-0.5"
          onClick={() => {
            onOpenSettings("presets");
          }}
        >
          {t("export.action.managePresets")}
        </Button>
      </div>

      {/* Non-blocking encoder availability mark */}
      {encoderMark ? (
        <div className="flex items-start gap-2 text-xs">
          <span
            className={cn(
              "mt-0.5 shrink-0 rounded px-1.5 py-0.5 text-2xs leading-none font-semibold",
              encoderMark.tone === "warning"
                ? "bg-warning/10 text-warning-text"
                : "bg-muted text-muted-foreground",
            )}
          >
            {translate(encoderMark.badgeKey)}
          </span>
          <div className="space-y-0.5">
            <p className="font-semibold">
              {translate(encoderMark.titleKey, encoderMark.titleValues)}
            </p>
            <p className="text-muted-foreground">{translate(encoderMark.reasonKey)}</p>
          </div>
        </div>
      ) : null}

      {/* Blocker alert if compatibility issue */}
      {blocker ? (
        <Notice tone="destructive" role="alert">
          <p>{translate(blocker.key, blocker.values)}</p>
        </Notice>
      ) : null}

      {/* Preset summary: the container, then the Video and the Audio groups */}
      {summary ? (
        <div className="space-y-3 rounded-md border border-border bg-muted/20 p-3 text-xs">
          {selectedPreset ? (
            <PresetTestRow preset={selectedPreset} translate={translate} />
          ) : null}
          <SummaryRows rows={[summary.container]} translate={translate} />
          {summary.groups.map((group) => (
            <SummaryGroup
              key={group.id}
              group={group}
              streamSwitch={streamSwitches[group.id]}
              copyAudioSwitch={group.id === "audio" ? copyAudioSwitch : null}
              adjust={group.id === "audio" ? adjust : null}
              streamsFrozen={streamsFrozen}
              onStreamChange={onStreamChange}
              onCopyAudioChange={onCopyAudioChange}
              onAdjustChange={onAdjustGainChange}
              onGainTextChange={onGainTextChange}
              translate={translate}
            />
          ))}
        </div>
      ) : null}

      {sizeEstimate ? (
        <p className="text-xs text-muted-foreground">
          {translate(sizeEstimate.key, sizeEstimate.values)}
        </p>
      ) : null}
    </div>
  );
}
