import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentProps,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { DialogActions } from "@/components/common/DialogActions";
import { toPromptFocusTarget } from "@/components/common/focusTarget";
import { Notice } from "@/components/common/Notice";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ExportStreams } from "@/features/export/types";
import { useFfmpegStore } from "@/features/ffmpeg";
import type { FfmpegState } from "@/features/ffmpeg/types";
import { PRESET_NAME_SLOT } from "@/features/settings/presetNaming";
import {
  selectPresetTestView,
  usePresetTestStore,
} from "@/features/settings/presetTestStore";
import { settingsStore } from "@/features/settings/store";
import {
  PRESET_CONTAINERS,
  QUALITY_KINDS,
  type Preset,
  type PresetAudioChannels,
  type PresetContainer,
  type QualityKind,
} from "@/features/settings/types";
import { OUTPUT_CUSTOM_VALUE } from "@/features/settings/videoOutputChoices";
import { getResolvedLanguage } from "@/i18n";
import { cn } from "@/lib/utils";
import {
  isDeleteConfirmDisabled,
  presentDeletePresetConfirm,
  presentRestoreDefaultsConfirm,
  type DeletePresetConfirmView,
} from "./presetConfirmPresenter";
import {
  CLEAN_PRESET_DRAFT_GUARD,
  decideLeavePromptKey,
  decideLeaveRequest,
  pickCreateFailureFocus,
  pickPromptCancelFocus,
  pickPromptOpenFocus,
  pickPromptReturnFocus,
  presentPresetDraftStatus,
  presentSaveAndLeaveLabel,
  presentUnsavedDraftPrompt,
  type PendingLeave,
  type PresetDraftGuard,
} from "./presetDraftGuard";
import {
  createPresetLibraryController,
  subscribeControllerToStore,
  type PresetLibraryController,
  type PresetLibraryView,
} from "./presetLibraryController";
import { PresetList, PresetListToolbar } from "./PresetList";
import { PresetTestAnnouncement, PresetTestStatus } from "./PresetTestStatus";
import {
  presentEditorTestAction,
  presentPresetTestStatus,
} from "./presetTestPresenter";
import { usePresetTestSync } from "./presetTestSync";
import { usePresetTestAction } from "./usePresetTestAction";
import {
  findListFocusRow,
  findPresetRow,
  pickDefaultPresetId,
  pickRequestedSelection,
  pickSessionSelection,
  pickSelectionAfterDelete,
  presentAddPresetAction,
  presentDeletePresetAction,
  presentDuplicateSelectedAction,
  presentRestoreBuiltInAction,
} from "./presetListPresenter";
import {
  CUSTOM_ENCODER_VALUE,
  MAX_PRESETS,
  canSetDraftAsDefault,
  groupIssuesByField,
  joinDescribedBy,
  parseAudioBitrateValue,
  parseAudioSampleRateValue,
  presentAudioBitrateSelect,
  presentAudioBitrateValue,
  presentAudioChannelsSelect,
  presentAudioGainInput,
  presentAudioSampleRateSelect,
  presentAudioSampleRateValue,
  presentContainer,
  presentDefaultStreamsSelect,
  presentEncoderSelect,
  presentFrameRateInvalid,
  presentFrameRateSelect,
  presentFrameRateTermInput,
  presentNumericField,
  presentOptionSyntaxError,
  presentOptionSyntaxNote,
  presentPixelFormatSelect,
  presentQualityKind,
  presentQualityValueInput,
  presentResolutionInput,
  presentResolutionInvalid,
  presentResolutionSelect,
  presentSaveBlockedSummary,
  presentStreamOffByDefaultNote,
  type MessageView,
  type NumberInputView,
} from "./presetPresenter";

/**
 * One group of the preset editor: a fieldset that its legend names, around a two-column form.
 * Each row is a label in the first column and its control in the second. A message or a hint
 * under a control starts in the second column (`col-start-2`), so it stays under the control.
 *
 * The grid is a child of the fieldset, not the fieldset itself. The rendered legend of a
 * fieldset is never a grid item, and older web views do not lay out a fieldset as a grid.
 *
 * Two rules keep a long value inside the editor, such as a stored custom encoder name of 64
 * characters:
 * - The control column is `minmax(0,1fr)`, not `1fr`. A `1fr` track has the minimum `auto`, so
 *   it never becomes narrower than its widest control, and a long Select label then pushes the
 *   column past the editor border.
 * - The fieldset has `min-w-0`. By default a fieldset is never narrower than its `min-content`
 *   width. This rule limits the fieldset only. The column rule above limits the grid inside it.
 *
 * The legend has the style of the section headings of the Settings window, so it reads as the
 * heading of its group and not as one more row label.
 */
function FormGroup({ legend, children }: { legend: string; children: ReactNode }) {
  return (
    <fieldset className="min-w-0">
      <legend className="font-heading text-sm font-medium text-foreground">
        {legend}
      </legend>
      <div className="mt-2 grid grid-cols-[7.5rem_minmax(0,1fr)] items-center gap-x-3 gap-y-2">
        {children}
      </div>
    </fieldset>
  );
}

/** The label of one form row. It is right-aligned against its control, as in a macOS form. */
function FieldLabel({ htmlFor, children }: { htmlFor: string; children: ReactNode }) {
  return (
    <label
      htmlFor={htmlFor}
      className="text-right text-xs font-medium text-muted-foreground"
    >
      {children}
    </label>
  );
}

/**
 * The label of one encoder option. An encoder name is free text of up to 64 characters, so the
 * label must shorten with an ellipsis when the trigger is too narrow.
 *
 * Radix shows the children of the selected item inside the trigger's value span, and the
 * trigger makes that span a flex container. This span is then a flex item, which is a block,
 * so `truncate` can clip it and add the ellipsis.
 *
 * In the open list the span is a flex item too, because `SelectItem` makes the text span of
 * each item a flex container. The list shows the full label only because it grows to the width
 * of its widest item. In a window too narrow for the list, the label in the list gets an
 * ellipsis as well.
 */
function EncoderOptionLabel({ children }: { children: ReactNode }) {
  return <span className="truncate">{children}</span>;
}

/**
 * A number input with the `min`, `max`, and `step` of `field`, and an optional unit inside
 * the field on the right. The unit carries `unitId`, so the input can name it in
 * `aria-describedby`. The right padding keeps the typed value and the spin buttons clear of
 * the unit.
 */
function NumberInput({
  field,
  unit,
  unitId,
  className,
  ...props
}: {
  field: NumberInputView;
  unit?: string;
  unitId?: string;
} & Omit<ComponentProps<typeof Input>, "type" | "min" | "max" | "step">) {
  return (
    <div className="relative min-w-0">
      <Input
        {...props}
        type="number"
        min={field.min}
        max={field.max}
        step={field.step}
        className={cn(unit !== undefined && "pr-12", className)}
      />
      {unit !== undefined ? (
        <span
          id={unitId}
          className="pointer-events-none absolute inset-y-0 right-0 flex items-center pr-2.5 text-xs text-muted-foreground"
        >
          {unit}
        </span>
      ) : null}
    </div>
  );
}

/**
 * The text field of the extra parameters: a multi-line field with the look of `Input`, in the
 * monospaced face, because its text is FFmpeg syntax.
 */
function OptionsTextArea({ className, ...props }: ComponentProps<"textarea">) {
  return (
    <textarea
      {...props}
      className={cn(
        "min-h-24 w-full min-w-0 resize-y rounded-lg border border-border-strong bg-surface-2 px-2.5 py-1.5 font-mono text-xs focus-ring transition-colors outline-none placeholder:text-muted-foreground disabled:pointer-events-none disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40",
        className,
      )}
    />
  );
}

/**
 * The validation messages under one field. `id` is the target of the field's
 * `aria-describedby`. Renders nothing when the field has no message. It sits in the control
 * column of the `FormGroup` grid. A message can hold a custom encoder name with no space in
 * it, so a long word breaks instead of running past the column.
 */
function FieldError({
  id,
  messages,
  translate,
}: {
  id: string;
  messages: readonly MessageView[];
  translate: (key: string, options?: Record<string, string | number>) => string;
}) {
  if (messages.length === 0) {
    return null;
  }
  return (
    <div
      id={id}
      className="col-start-2 min-w-0 space-y-0.5 text-xs wrap-break-word text-destructive-text"
    >
      {messages.map((message, index) => (
        <p key={index}>{translate(message.key, message.values)}</p>
      ))}
    </div>
  );
}

/**
 * The fields of the selected preset: the scrolling body of the editor pane on the right of the
 * tab. `PresetEditorFooter` sits under it.
 */
function PresetEditor({
  draft,
  view,
  controller,
  ffmpegState,
  numberFormatter,
  listFormatter,
  focusName,
  onNameFocused,
}: {
  draft: Preset;
  view: PresetLibraryView;
  controller: PresetLibraryController;
  ffmpegState: Pick<FfmpegState, "status" | "results">;
  numberFormatter: Intl.NumberFormat;
  /** Joins the flags of an import note in the interface language. */
  listFormatter: Intl.ListFormat;
  /**
   * True when Add or Duplicate just created this preset, or when Enter or F2 on its list row
   * asked for the name. The name field then takes the focus once, with its text selected, and
   * the editor calls `onNameFocused`.
   */
  focusName: boolean;
  /** Reports that the name field took the focus, so the section clears `focusName`. */
  onNameFocused: () => void;
}) {
  const { t } = useTranslation();
  const translate = t as (
    key: string,
    options?: Record<string, string | number>,
  ) => string;

  const videoSelect = presentEncoderSelect(ffmpegState, "video", draft.videoEncoder);
  const audioSelect = presentEncoderSelect(ffmpegState, "audio", draft.audioEncoder);
  const bitrateSelect = presentAudioBitrateSelect(
    draft.audioEncoder,
    draft.audioBitrate,
    numberFormatter,
  );
  const sampleRateSelect = presentAudioSampleRateSelect(
    draft.audioSampleRate,
    numberFormatter,
  );
  const channelsSelect = presentAudioChannelsSelect();
  // The default streams of the export dialog, and the note of a group whose stream the default
  // leaves off (ADR 087). The group stays editable with the note.
  const defaultStreamsSelect = presentDefaultStreamsSelect();
  const videoOffNoteKey = presentStreamOffByDefaultNote(draft.defaultStreams, "video");
  const audioOffNoteKey = presentStreamOffByDefaultNote(draft.defaultStreams, "audio");
  const gainInput = presentAudioGainInput(view.audioGainText);
  const resolutionSelect = presentResolutionSelect();
  const frameRateSelect = presentFrameRateSelect(numberFormatter);
  // While the custom field is open, it holds the name, and the list gets no option for the
  // text the user types.
  const pixelFormatSelect = presentPixelFormatSelect(
    view.pixelFormatIsCustom ? "" : draft.pixelFormat,
  );
  const qualityInput = presentQualityValueInput(draft.quality.kind);
  const resolutionInput = presentResolutionInput();
  const frameRateTermInput = presentFrameRateTermInput();
  const pixelUnit = resolutionInput.unitKey
    ? translate(resolutionInput.unitKey)
    : undefined;

  const issueGroups = groupIssuesByField(view.issues);
  const resolutionInvalid = presentResolutionInvalid(draft, view.issues);
  const frameRateInvalid = presentFrameRateInvalid(draft, view.issues);

  // The section keys this editor by the preset id, so the editor mounts again for each
  // selected preset. A row press also mounts it, with `focusName` false, and the focus stays
  // on the list. The section clears `focusName` in `onNameFocused`, so a later render does not
  // take the focus again.
  const nameInputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!focusName) {
      return;
    }
    const input = nameInputRef.current;
    if (input !== null) {
      input.focus();
      input.select();
    }
    onNameFocused();
  }, [focusName, onNameFocused]);

  // One id base for the editor. Each label names its control through `htmlFor`, and each
  // control names its message and its hint through `aria-describedby`.
  const idBase = useId();
  const ids = {
    name: `${idBase}-name`,
    nameError: `${idBase}-name-error`,
    container: `${idBase}-container`,
    containerError: `${idBase}-container-error`,
    defaultStreams: `${idBase}-default-streams`,
    defaultStreamsHint: `${idBase}-default-streams-hint`,
    videoEncoder: `${idBase}-video-encoder`,
    videoEncoderReason: `${idBase}-video-encoder-reason`,
    videoEncoderCustom: `${idBase}-video-encoder-custom`,
    videoEncoderCustomHint: `${idBase}-video-encoder-custom-hint`,
    videoEncoderError: `${idBase}-video-encoder-error`,
    audioEncoder: `${idBase}-audio-encoder`,
    audioEncoderReason: `${idBase}-audio-encoder-reason`,
    audioEncoderCustom: `${idBase}-audio-encoder-custom`,
    audioEncoderCustomHint: `${idBase}-audio-encoder-custom-hint`,
    audioEncoderError: `${idBase}-audio-encoder-error`,
    audioBitrate: `${idBase}-audio-bitrate`,
    audioBitrateHint: `${idBase}-audio-bitrate-hint`,
    audioBitrateError: `${idBase}-audio-bitrate-error`,
    audioSampleRate: `${idBase}-audio-sample-rate`,
    audioSampleRateError: `${idBase}-audio-sample-rate-error`,
    audioChannels: `${idBase}-audio-channels`,
    audioGain: `${idBase}-audio-gain`,
    audioGainUnit: `${idBase}-audio-gain-unit`,
    audioGainHint: `${idBase}-audio-gain-hint`,
    audioGainError: `${idBase}-audio-gain-error`,
    adjustByDefault: `${idBase}-adjust-by-default`,
    adjustByDefaultHint: `${idBase}-adjust-by-default-hint`,
    qualityKind: `${idBase}-quality-kind`,
    qualityValue: `${idBase}-quality-value`,
    qualityValueUnit: `${idBase}-quality-value-unit`,
    qualityHint: `${idBase}-quality-hint`,
    qualityError: `${idBase}-quality-error`,
    pixelFormat: `${idBase}-pixel-format`,
    pixelFormatHint: `${idBase}-pixel-format-hint`,
    pixelFormatCustom: `${idBase}-pixel-format-custom`,
    pixelFormatCustomHint: `${idBase}-pixel-format-custom-hint`,
    pixelFormatError: `${idBase}-pixel-format-error`,
    resolution: `${idBase}-resolution`,
    resolutionW: `${idBase}-resolution-w`,
    resolutionWUnit: `${idBase}-resolution-w-unit`,
    resolutionH: `${idBase}-resolution-h`,
    resolutionHUnit: `${idBase}-resolution-h-unit`,
    resolutionError: `${idBase}-resolution-error`,
    frameRate: `${idBase}-frame-rate`,
    frameRateN: `${idBase}-frame-rate-n`,
    frameRateD: `${idBase}-frame-rate-d`,
    frameRateError: `${idBase}-frame-rate-error`,
    optionsText: `${idBase}-options-text`,
    optionsHint: `${idBase}-options-hint`,
    optionsError: `${idBase}-options-error`,
    optionsNotes: `${idBase}-options-notes`,
  };

  const nameInvalid = issueGroups.name.length > 0;
  const containerInvalid = issueGroups.container.length > 0;
  const videoEncoderInvalid = issueGroups.videoEncoder.length > 0;
  const audioEncoderInvalid = issueGroups.audioEncoder.length > 0;
  const audioBitrateInvalid = issueGroups.audioBitrate.length > 0;
  const audioSampleRateInvalid = issueGroups.audioSampleRate.length > 0;
  const audioGainInvalid = issueGroups.audioGainTenthsDb.length > 0;
  const qualityInvalid = issueGroups.quality.length > 0;
  const pixelFormatInvalid = issueGroups.pixelFormat.length > 0;

  // An encoder issue belongs to the control that holds the name. With the custom field open,
  // that is the text input and not the list.
  const videoListInvalid = videoEncoderInvalid && !view.videoEncoderIsCustom;
  const videoCustomInvalid = videoEncoderInvalid && view.videoEncoderIsCustom;
  const audioListInvalid = audioEncoderInvalid && !view.audioEncoderIsCustom;
  const audioCustomInvalid = audioEncoderInvalid && view.audioEncoderIsCustom;
  // The same rule for the pixel format: the text field holds the name while it is open.
  const pixelFormatListInvalid = pixelFormatInvalid && !view.pixelFormatIsCustom;
  const pixelFormatCustomInvalid = pixelFormatInvalid && view.pixelFormatIsCustom;

  // The extra parameters field shows the errors of its last import, then the issues of the two
  // option lists of the draft, which it holds as text.
  const optionsMessages = [
    ...view.optionsErrors.map(presentOptionSyntaxError),
    ...issueGroups.videoOptions,
    ...issueGroups.audioOptions,
  ];
  const optionsInvalid = optionsMessages.length > 0;
  const optionsNotes = view.optionsNotes.map((note) =>
    presentOptionSyntaxNote(note, listFormatter),
  );

  return (
    <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-3">
      <FormGroup legend={t("settings.preset.groupGeneral")}>
        {/* Preset Name */}
        <FieldLabel htmlFor={ids.name}>{t("settings.preset.nameLabel")}</FieldLabel>
        <Input
          ref={nameInputRef}
          id={ids.name}
          aria-invalid={nameInvalid}
          aria-describedby={joinDescribedBy(nameInvalid && ids.nameError)}
          value={draft.name}
          onChange={(e) => controller.setName(e.target.value)}
        />
        <FieldError
          id={ids.nameError}
          messages={issueGroups.name}
          translate={translate}
        />

        {/* Container */}
        <FieldLabel htmlFor={ids.container}>
          {t("settings.preset.containerLabel")}
        </FieldLabel>
        <Select
          value={draft.container}
          onValueChange={(val) => controller.setContainer(val as PresetContainer)}
        >
          <SelectTrigger
            id={ids.container}
            aria-invalid={containerInvalid}
            aria-describedby={joinDescribedBy(containerInvalid && ids.containerError)}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {PRESET_CONTAINERS.map((container) => (
              <SelectItem key={container} value={container}>
                {presentContainer(container)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <FieldError
          id={ids.containerError}
          messages={issueGroups.container}
          translate={translate}
        />

        {/* The default of the stream switches of the export dialog (ADR 087). */}
        <FieldLabel htmlFor={ids.defaultStreams}>
          {t("settings.preset.defaultStreamsLabel")}
        </FieldLabel>
        <Select
          value={draft.defaultStreams}
          onValueChange={(val) => controller.setDefaultStreams(val as ExportStreams)}
        >
          <SelectTrigger
            id={ids.defaultStreams}
            aria-describedby={ids.defaultStreamsHint}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {defaultStreamsSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <p
          id={ids.defaultStreamsHint}
          className="col-start-2 text-xs text-muted-foreground"
        >
          {translate(defaultStreamsSelect.hintKey)}
        </p>
      </FormGroup>

      <FormGroup legend={t("settings.preset.groupVideo")}>
        {videoOffNoteKey !== null ? (
          <p className="col-span-2 text-xs text-muted-foreground">
            {translate(videoOffNoteKey)}
          </p>
        ) : null}
        {/* Video Encoder */}
        <FieldLabel htmlFor={ids.videoEncoder}>
          {t("settings.preset.videoEncoderLabel")}
        </FieldLabel>
        <Select
          value={view.videoEncoderIsCustom ? CUSTOM_ENCODER_VALUE : draft.videoEncoder}
          onValueChange={(val) => controller.chooseEncoder("video", val)}
        >
          <SelectTrigger
            id={ids.videoEncoder}
            aria-invalid={videoListInvalid}
            aria-describedby={joinDescribedBy(
              videoListInvalid && ids.videoEncoderError,
              videoSelect.currentReasonKey !== undefined && ids.videoEncoderReason,
            )}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {videoSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                <EncoderOptionLabel>
                  {translate(option.labelKey, option.labelValues)}
                </EncoderOptionLabel>
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {videoListInvalid ? (
          <FieldError
            id={ids.videoEncoderError}
            messages={issueGroups.videoEncoder}
            translate={translate}
          />
        ) : null}
        {videoSelect.currentReasonKey ? (
          <p
            id={ids.videoEncoderReason}
            className={cn(
              "col-start-2 text-xs",
              videoSelect.currentReasonTone === "warning"
                ? "text-warning-text"
                : "text-muted-foreground",
            )}
          >
            {translate(videoSelect.currentReasonKey)}
          </p>
        ) : null}
        {view.videoEncoderIsCustom ? (
          <>
            <FieldLabel htmlFor={ids.videoEncoderCustom}>
              {t("settings.encoder.customLabel")}
            </FieldLabel>
            <Input
              id={ids.videoEncoderCustom}
              aria-invalid={videoCustomInvalid}
              aria-describedby={joinDescribedBy(
                videoCustomInvalid && ids.videoEncoderError,
                ids.videoEncoderCustomHint,
              )}
              value={draft.videoEncoder}
              onChange={(e) => controller.setEncoderName("video", e.target.value)}
            />
            {videoCustomInvalid ? (
              <FieldError
                id={ids.videoEncoderError}
                messages={issueGroups.videoEncoder}
                translate={translate}
              />
            ) : null}
            <p
              id={ids.videoEncoderCustomHint}
              className="col-start-2 text-xs text-muted-foreground"
            >
              {t("settings.encoder.customHint")}
            </p>
          </>
        ) : null}

        {/* Quality Kind and Value */}
        <FieldLabel htmlFor={ids.qualityKind}>
          {t("settings.preset.qualityKindLabel")}
        </FieldLabel>
        <Select
          value={draft.quality.kind}
          onValueChange={(val) => controller.setQualityKind(val as QualityKind)}
        >
          <SelectTrigger id={ids.qualityKind} className="w-full min-w-0">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {QUALITY_KINDS.map((kind) => (
              <SelectItem key={kind} value={kind}>
                {translate(presentQualityKind(kind))}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        <FieldLabel htmlFor={ids.qualityValue}>
          {t("settings.preset.qualityValueLabel")}
        </FieldLabel>
        <NumberInput
          id={ids.qualityValue}
          field={qualityInput}
          unit={qualityInput.unitKey ? translate(qualityInput.unitKey) : undefined}
          unitId={ids.qualityValueUnit}
          aria-invalid={qualityInvalid}
          aria-describedby={joinDescribedBy(
            qualityInvalid && ids.qualityError,
            qualityInput.unitKey !== undefined && ids.qualityValueUnit,
            ids.qualityHint,
          )}
          value={presentNumericField(draft.quality.value)}
          onChange={(e) => controller.updateQualityValue(e.target.value)}
        />
        <FieldError
          id={ids.qualityError}
          messages={issueGroups.quality}
          translate={translate}
        />
        <p id={ids.qualityHint} className="col-start-2 text-xs text-muted-foreground">
          {translate(qualityInput.hintKey)}
        </p>

        {/* Pixel Format */}
        <FieldLabel htmlFor={ids.pixelFormat}>
          {t("settings.preset.pixelFormatLabel")}
        </FieldLabel>
        <Select
          value={view.pixelFormatChoice}
          onValueChange={(val) => controller.choosePixelFormat(val)}
        >
          <SelectTrigger
            id={ids.pixelFormat}
            aria-invalid={pixelFormatListInvalid}
            aria-describedby={joinDescribedBy(
              pixelFormatListInvalid && ids.pixelFormatError,
              ids.pixelFormatHint,
            )}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {pixelFormatSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {/* A stored custom format is free text of up to 32 characters. */}
                <EncoderOptionLabel>
                  {translate(option.labelKey, option.labelValues)}
                </EncoderOptionLabel>
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {pixelFormatListInvalid ? (
          <FieldError
            id={ids.pixelFormatError}
            messages={issueGroups.pixelFormat}
            translate={translate}
          />
        ) : null}
        <p
          id={ids.pixelFormatHint}
          className="col-start-2 text-xs text-muted-foreground"
        >
          {t("settings.preset.pixelFormatHint")}
        </p>
        {view.pixelFormatIsCustom ? (
          <>
            <FieldLabel htmlFor={ids.pixelFormatCustom}>
              {t("settings.preset.pixelFormatCustomLabel")}
            </FieldLabel>
            <Input
              id={ids.pixelFormatCustom}
              aria-invalid={pixelFormatCustomInvalid}
              aria-describedby={joinDescribedBy(
                pixelFormatCustomInvalid && ids.pixelFormatError,
                ids.pixelFormatCustomHint,
              )}
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
              value={draft.pixelFormat}
              onChange={(e) => controller.setPixelFormatName(e.target.value)}
            />
            {pixelFormatCustomInvalid ? (
              <FieldError
                id={ids.pixelFormatError}
                messages={issueGroups.pixelFormat}
                translate={translate}
              />
            ) : null}
            <p
              id={ids.pixelFormatCustomHint}
              className="col-start-2 text-xs text-muted-foreground"
            >
              {t("settings.preset.pixelFormatCustomHint")}
            </p>
          </>
        ) : null}

        {/* Resolution */}
        <FieldLabel htmlFor={ids.resolution}>
          {t("settings.preset.resolutionLabel")}
        </FieldLabel>
        <Select
          value={view.resolutionChoice}
          onValueChange={(val) => controller.chooseResolution(val)}
        >
          <SelectTrigger id={ids.resolution} className="w-full min-w-0">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {resolutionSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey, option.labelValues)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        {view.resolutionChoice === OUTPUT_CUSTOM_VALUE &&
        draft.resolution !== "source" ? (
          <>
            <FieldLabel htmlFor={ids.resolutionW}>
              {t("settings.preset.widthLabel")}
            </FieldLabel>
            <NumberInput
              id={ids.resolutionW}
              field={resolutionInput}
              unit={pixelUnit}
              unitId={ids.resolutionWUnit}
              aria-invalid={resolutionInvalid.w}
              aria-describedby={joinDescribedBy(
                resolutionInvalid.w && ids.resolutionError,
                ids.resolutionWUnit,
              )}
              value={presentNumericField(draft.resolution.w)}
              onChange={(e) => controller.updateResolutionField("w", e.target.value)}
            />
            <FieldLabel htmlFor={ids.resolutionH}>
              {t("settings.preset.heightLabel")}
            </FieldLabel>
            <NumberInput
              id={ids.resolutionH}
              field={resolutionInput}
              unit={pixelUnit}
              unitId={ids.resolutionHUnit}
              aria-invalid={resolutionInvalid.h}
              aria-describedby={joinDescribedBy(
                resolutionInvalid.h && ids.resolutionError,
                ids.resolutionHUnit,
              )}
              value={presentNumericField(draft.resolution.h)}
              onChange={(e) => controller.updateResolutionField("h", e.target.value)}
            />
            {/* One message for the pair: `validatePresetFields` reports the width and the
                height as one field. Only the input with the bad value is marked. */}
            <FieldError
              id={ids.resolutionError}
              messages={issueGroups.resolution}
              translate={translate}
            />
          </>
        ) : null}

        {/* Frame Rate */}
        <FieldLabel htmlFor={ids.frameRate}>
          {t("settings.preset.frameRateLabel")}
        </FieldLabel>
        <Select
          value={view.frameRateChoice}
          onValueChange={(val) => controller.chooseFrameRate(val)}
        >
          <SelectTrigger id={ids.frameRate} className="w-full min-w-0">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {frameRateSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey, option.labelValues)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        {view.frameRateChoice === OUTPUT_CUSTOM_VALUE &&
        draft.frameRate !== "source" ? (
          <>
            <FieldLabel htmlFor={ids.frameRateN}>
              {t("settings.preset.frameRateNumeratorLabel")}
            </FieldLabel>
            <NumberInput
              id={ids.frameRateN}
              field={frameRateTermInput}
              aria-invalid={frameRateInvalid.n}
              aria-describedby={joinDescribedBy(
                frameRateInvalid.n && ids.frameRateError,
              )}
              value={presentNumericField(draft.frameRate.n)}
              onChange={(e) => controller.updateFrameRateField("n", e.target.value)}
            />
            <FieldLabel htmlFor={ids.frameRateD}>
              {t("settings.preset.frameRateDenominatorLabel")}
            </FieldLabel>
            <NumberInput
              id={ids.frameRateD}
              field={frameRateTermInput}
              aria-invalid={frameRateInvalid.d}
              aria-describedby={joinDescribedBy(
                frameRateInvalid.d && ids.frameRateError,
              )}
              value={presentNumericField(draft.frameRate.d)}
              onChange={(e) => controller.updateFrameRateField("d", e.target.value)}
            />
            {/* One message for the pair, as for the resolution above. */}
            <FieldError
              id={ids.frameRateError}
              messages={issueGroups.frameRate}
              translate={translate}
            />
          </>
        ) : null}
      </FormGroup>

      <FormGroup legend={t("settings.preset.groupAudio")}>
        {audioOffNoteKey !== null ? (
          <p className="col-span-2 text-xs text-muted-foreground">
            {translate(audioOffNoteKey)}
          </p>
        ) : null}
        {/* Audio Encoder */}
        <FieldLabel htmlFor={ids.audioEncoder}>
          {t("settings.preset.audioEncoderLabel")}
        </FieldLabel>
        <Select
          value={view.audioEncoderIsCustom ? CUSTOM_ENCODER_VALUE : draft.audioEncoder}
          onValueChange={(val) => controller.chooseEncoder("audio", val)}
        >
          <SelectTrigger
            id={ids.audioEncoder}
            aria-invalid={audioListInvalid}
            aria-describedby={joinDescribedBy(
              audioListInvalid && ids.audioEncoderError,
              audioSelect.currentReasonKey !== undefined && ids.audioEncoderReason,
            )}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {audioSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                <EncoderOptionLabel>
                  {translate(option.labelKey, option.labelValues)}
                </EncoderOptionLabel>
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {audioListInvalid ? (
          <FieldError
            id={ids.audioEncoderError}
            messages={issueGroups.audioEncoder}
            translate={translate}
          />
        ) : null}
        {audioSelect.currentReasonKey ? (
          <p
            id={ids.audioEncoderReason}
            className={cn(
              "col-start-2 text-xs",
              audioSelect.currentReasonTone === "warning"
                ? "text-warning-text"
                : "text-muted-foreground",
            )}
          >
            {translate(audioSelect.currentReasonKey)}
          </p>
        ) : null}
        {view.audioEncoderIsCustom ? (
          <>
            <FieldLabel htmlFor={ids.audioEncoderCustom}>
              {t("settings.encoder.customLabel")}
            </FieldLabel>
            <Input
              id={ids.audioEncoderCustom}
              aria-invalid={audioCustomInvalid}
              aria-describedby={joinDescribedBy(
                audioCustomInvalid && ids.audioEncoderError,
                ids.audioEncoderCustomHint,
              )}
              value={draft.audioEncoder}
              onChange={(e) => controller.setEncoderName("audio", e.target.value)}
            />
            {audioCustomInvalid ? (
              <FieldError
                id={ids.audioEncoderError}
                messages={issueGroups.audioEncoder}
                translate={translate}
              />
            ) : null}
            <p
              id={ids.audioEncoderCustomHint}
              className="col-start-2 text-xs text-muted-foreground"
            >
              {t("settings.encoder.customHint")}
            </p>
          </>
        ) : null}

        {/* Audio Bitrate */}
        <FieldLabel htmlFor={ids.audioBitrate}>
          {t("settings.preset.audioBitrateLabel")}
        </FieldLabel>
        <Select
          disabled={bitrateSelect.disabled}
          value={presentAudioBitrateValue(draft.audioBitrate)}
          onValueChange={(val) =>
            controller.setAudioBitrate(parseAudioBitrateValue(val))
          }
        >
          <SelectTrigger
            id={ids.audioBitrate}
            aria-invalid={audioBitrateInvalid}
            aria-describedby={joinDescribedBy(
              audioBitrateInvalid && ids.audioBitrateError,
              bitrateSelect.hintKey !== undefined && ids.audioBitrateHint,
            )}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {bitrateSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey, option.labelValues)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <FieldError
          id={ids.audioBitrateError}
          messages={issueGroups.audioBitrate}
          translate={translate}
        />
        {bitrateSelect.hintKey ? (
          <p
            id={ids.audioBitrateHint}
            className="col-start-2 text-xs text-muted-foreground"
          >
            {translate(bitrateSelect.hintKey)}
          </p>
        ) : null}

        {/* Audio Sample Rate */}
        <FieldLabel htmlFor={ids.audioSampleRate}>
          {t("settings.preset.audioSampleRateLabel")}
        </FieldLabel>
        <Select
          value={presentAudioSampleRateValue(draft.audioSampleRate)}
          onValueChange={(val) =>
            controller.setAudioSampleRate(parseAudioSampleRateValue(val))
          }
        >
          <SelectTrigger
            id={ids.audioSampleRate}
            aria-invalid={audioSampleRateInvalid}
            aria-describedby={joinDescribedBy(
              audioSampleRateInvalid && ids.audioSampleRateError,
            )}
            className="w-full min-w-0"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {sampleRateSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey, option.labelValues)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <FieldError
          id={ids.audioSampleRateError}
          messages={issueGroups.audioSampleRate}
          translate={translate}
        />

        {/* Audio Channels */}
        <FieldLabel htmlFor={ids.audioChannels}>
          {t("settings.preset.audioChannelsLabel")}
        </FieldLabel>
        <Select
          value={draft.audioChannels}
          onValueChange={(val) =>
            controller.setAudioChannels(val as PresetAudioChannels)
          }
        >
          <SelectTrigger id={ids.audioChannels} className="w-full min-w-0">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {channelsSelect.options.map((option) => (
              <SelectItem key={option.value} value={option.value}>
                {translate(option.labelKey)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        {/* Audio Gain (ADR 054): decibels in the field, tenths of a decibel in the preset. */}
        <FieldLabel htmlFor={ids.audioGain}>
          {t("settings.preset.audioGainLabel")}
        </FieldLabel>
        <NumberInput
          id={ids.audioGain}
          field={gainInput}
          unit={gainInput.unitKey ? translate(gainInput.unitKey) : undefined}
          unitId={ids.audioGainUnit}
          aria-invalid={audioGainInvalid}
          aria-describedby={joinDescribedBy(
            audioGainInvalid && ids.audioGainError,
            gainInput.unitKey !== undefined && ids.audioGainUnit,
            ids.audioGainHint,
          )}
          value={view.audioGainText}
          onChange={(e) => controller.updateAudioGain(e.target.value)}
        />
        <FieldError
          id={ids.audioGainError}
          messages={issueGroups.audioGainTenthsDb}
          translate={translate}
        />
        <p id={ids.audioGainHint} className="col-start-2 text-xs text-muted-foreground">
          {translate(gainInput.hintKey)}
        </p>

        {/* The default of the Adjust switch of the export setup step (ADR 080). */}
        <FieldLabel htmlFor={ids.adjustByDefault}>
          {t("settings.preset.adjustByDefaultLabel")}
        </FieldLabel>
        <div className="flex items-center">
          <Switch
            id={ids.adjustByDefault}
            checked={draft.adjustAudioGainByDefault}
            onCheckedChange={(on) => controller.setAdjustAudioGainByDefault(on)}
            aria-describedby={ids.adjustByDefaultHint}
          />
        </div>
        <p
          id={ids.adjustByDefaultHint}
          className="col-start-2 text-xs text-muted-foreground"
        >
          {t("settings.preset.adjustByDefaultHint")}
        </p>
      </FormGroup>

      <FormGroup legend={t("settings.preset.groupOptions")}>
        {/* Extra Parameters: the two option lists as FFmpeg syntax. */}
        <FieldLabel htmlFor={ids.optionsText}>
          {t("settings.options.textLabel")}
        </FieldLabel>
        <OptionsTextArea
          id={ids.optionsText}
          rows={6}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          aria-invalid={optionsInvalid}
          aria-describedby={joinDescribedBy(
            optionsInvalid && ids.optionsError,
            optionsNotes.length > 0 && ids.optionsNotes,
            ids.optionsHint,
          )}
          value={view.optionsText}
          onChange={(e) => controller.setOptionsText(e.target.value)}
        />
        <div className="col-start-2 flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={!view.optionsTextPending || view.pending}
            onClick={() => {
              controller.applyOptionsText();
            }}
          >
            {t("settings.options.apply")}
          </Button>
          {view.optionsTextPending ? (
            <span className="text-xs text-muted-foreground">
              {t("settings.options.pending")}
            </span>
          ) : null}
        </div>
        <FieldError
          id={ids.optionsError}
          messages={optionsMessages}
          translate={translate}
        />
        {optionsNotes.length > 0 ? (
          <div
            id={ids.optionsNotes}
            className="col-start-2 min-w-0 space-y-0.5 text-xs wrap-break-word text-muted-foreground"
          >
            {optionsNotes.map((note, index) => (
              <p key={index}>{translate(note.key, note.values)}</p>
            ))}
          </div>
        ) : null}
        <p id={ids.optionsHint} className="col-start-2 text-xs text-muted-foreground">
          {t("settings.options.hint")}
        </p>
      </FormGroup>

      {/* An issue that names no field of this editor. Each other issue shows at its field. */}
      {issueGroups.other.length > 0 ? (
        <Notice tone="destructive">
          <div className="space-y-1">
            {issueGroups.other.map((message, index) => (
              <p key={index}>{translate(message.key, message.values)}</p>
            ))}
          </div>
        </Notice>
      ) : null}
    </div>
  );
}

/**
 * The test of the draft on this machine: Test, and the status line of the newest test of the
 * draft. The section puts it between `PresetEditor` and `PresetEditorFooter`, outside the
 * scrolling fields, so the result stays in view.
 *
 * Test runs the draft as it is on screen, saved or not. A text of the extra parameters that is
 * not applied yet is applied first, as Save applies it, so the test holds what the field shows.
 * The status line shows the result of the stored preset while the fields of the draft that
 * reach the test equal the stored ones (`selectPresetTestView`).
 */
function PresetTestBar({
  draft,
  view,
  controller,
}: {
  draft: Preset;
  view: PresetLibraryView;
  controller: PresetLibraryController;
}) {
  const { t } = useTranslation();
  const translate = t as (
    key: string,
    options?: Record<string, string | number>,
  ) => string;
  const testState = usePresetTestStore(
    useShallow((state) => ({
      stored: state.stored,
      runs: state.runs,
      generation: state.generation,
    })),
  );
  const { announcement, start } = usePresetTestAction();
  const saved = view.presets.find((preset) => preset.id === draft.id) ?? null;
  const testView = selectPresetTestView(testState, draft, saved);
  const action = presentEditorTestAction({
    issueCount: view.issues.length,
    optionsErrorCount: view.optionsErrors.length,
    running: testView.kind === "running",
  });
  const statusId = useId();

  return (
    <div className="flex shrink-0 items-start gap-3 border-t border-border px-3 py-2">
      <Button
        variant="outline"
        size="sm"
        disabled={action.disabled}
        aria-describedby={statusId}
        onClick={() => {
          // The import of a pending text can fail, and its errors then show at the field.
          if (!controller.applyOptionsText()) {
            return;
          }
          const current = controller.getView();
          if (current.draft === null || current.issues.length > 0) {
            return;
          }
          start(current.draft);
        }}
      >
        {t("settings.presetTest.test")}
      </Button>
      {action.blocked !== null ? (
        <p id={statusId} className="min-w-0 pt-1.5 text-xs text-muted-foreground">
          {translate(action.blocked.key)}
        </p>
      ) : (
        <PresetTestStatus
          id={statusId}
          view={presentPresetTestStatus(testView)}
          className="pt-1.5"
        />
      )}
      <PresetTestAnnouncement text={announcement} />
    </div>
  );
}

/**
 * The footer of the editor pane: Save and Cancel, the lines that say the draft is unsaved or
 * why Save is off, and Set as Default. The section puts it under `PresetEditor`, outside the
 * scrolling fields, so it stays at the bottom of the pane at every scroll position. Duplicate
 * and Delete are in the toolbar under the list.
 */
function PresetEditorFooter({
  draft,
  view,
  controller,
}: {
  draft: Preset;
  view: PresetLibraryView;
  controller: PresetLibraryController;
}) {
  const { t } = useTranslation();
  const translate = t as (
    key: string,
    options?: Record<string, string | number>,
  ) => string;
  const saveBlocked = presentSaveBlockedSummary(
    view.issues,
    view.optionsErrors,
    view.saveNeedsRoom,
  );
  const idBase = useId();
  const saveBlockedId = `${idBase}-save-blocked`;

  return (
    <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="default"
          size="sm"
          disabled={!view.canSave || view.pending}
          aria-describedby={joinDescribedBy(saveBlocked !== null && saveBlockedId)}
          onClick={() => {
            void controller.saveDraft();
          }}
        >
          {t("common.save")}
        </Button>
        <Button
          variant="outline"
          size="sm"
          disabled={view.pending}
          onClick={() => {
            controller.cancelDraft();
          }}
        >
          {t("common.cancel")}
        </Button>
        {view.dirty ? (
          <span className="text-xs text-muted-foreground">
            {t("settings.preset.unsaved")}
          </span>
        ) : null}
        {/* Says why Save is off: the count of problems, or the limit of presets with the
            preset gone from the list (ADR 090). Save names this line through
            `aria-describedby`. */}
        {saveBlocked ? (
          <span id={saveBlockedId} className="text-xs text-destructive-text">
            {translate(saveBlocked.key, saveBlocked.values)}
          </span>
        ) : null}
      </div>

      {/* Off also while the document does not hold the preset of the draft (ADR 088). */}
      <Button
        variant="outline"
        size="sm"
        disabled={!canSetDraftAsDefault(view)}
        onClick={() => {
          void controller.setActive(draft.id);
        }}
      >
        {t("settings.preset.setDefault")}
      </Button>
    </div>
  );
}

/**
 * The control that takes the focus after a write:
 * - `add`: the Add button, after an Add that did not select a new preset, when the write
 *   dropped the focus (see `pickCreateFailureFocus`).
 * - `more`: the menu button of the toolbar, after a Duplicate that did not select a copy, on
 *   the same condition.
 * - `list`: the Tab stop of the preset list, or Add when the list is empty, after every delete
 *   that succeeded. One rule, whatever opened the confirmation: a list row or the Delete
 *   button, and whatever the speed of the write.
 */
type FocusReturnTarget = "add" | "more" | "list";

/**
 * A request to select a preset, from an opening of the Settings window that named one. Each
 * request is a new object, and the section handles each object once.
 */
export interface PresetSelectionRequest {
  readonly presetId: string;
}

export interface PresetLibrarySectionProps {
  /**
   * Receives the state of the draft and the actions that settle it, each time the state
   * changes, and `CLEAN_PRESET_DRAFT_GUARD` when the section unmounts. The Settings window
   * reads it to keep a close request from dropping an unsaved draft. Pass a stable function,
   * such as a state setter.
   */
  onDraftChange?: (guard: PresetDraftGuard) => void;
  /**
   * True while the Settings window shows its own unsaved-changes prompt. A switch to another
   * preset, or Add, then opens no second prompt, and calls `onFocusClosePrompt` instead.
   */
  closePromptOpen?: boolean;
  /** Moves the focus to the unsaved-changes prompt of the Settings window. */
  onFocusClosePrompt?: () => void;
  /**
   * True while the Export Presets tab is the visible tab. The panels stay mounted when they
   * are hidden, and a hidden list cannot scroll its selected row into view. Default true.
   */
  visible?: boolean;
  /**
   * The newest request to select a preset, or null. The section selects that preset once the
   * library is ready, unless the draft holds an unsaved edit (`pickRequestedSelection`), so a
   * request never discards a draft.
   */
  selectionRequest?: PresetSelectionRequest | null;
}

/**
 * The Export Presets tab. It has two panes: the preset list with its toolbar on the left, and
 * the editor of the selected preset on the right. The section fills the height that the
 * Settings window gives the tab, and each pane scrolls on its own, so the window keeps its
 * layout when the selection changes.
 */
export function PresetLibrarySection({
  onDraftChange,
  closePromptOpen = false,
  onFocusClosePrompt,
  visible = true,
  selectionRequest = null,
}: PresetLibrarySectionProps) {
  const { t, i18n } = useTranslation();
  const translate = t as (
    key: string,
    options?: Record<string, string | number>,
  ) => string;
  // The stored test results of the list rows and of the editor, read when the tab mounts and
  // again for each change that can change them.
  usePresetTestSync();

  const resolvedLanguage = getResolvedLanguage(i18n);
  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(resolvedLanguage),
    [resolvedLanguage],
  );
  const listFormatter = useMemo(
    () => new Intl.ListFormat(resolvedLanguage, { type: "conjunction" }),
    [resolvedLanguage],
  );

  // Only `status` and `results` reach `presentEncoderSelect` and `presentPresetEncoderMark`.
  // Selecting the two fields with a shallow comparison keeps a capability-probe write that
  // touches neither from re-rendering the whole preset library.
  const ffmpegState = useFfmpegStore(
    useShallow((state) => ({ status: state.status, results: state.results })),
  );
  // What the user asked for while an edit is unsaved. The controller documents that `select`
  // discards a dirty draft without warning, and `addPreset` refuses to add over one, so both
  // leave the confirmation to the view; this holds the pending request until the user answers.
  const [pendingLeave, setPendingLeave] = useState<PendingLeave | null>(null);
  // The element that held the focus when the prompt opened. "Keep Editing" gives it back: the
  // row the user was on for a request from the list, or the field the user was editing.
  const promptReturnFocusRef = useRef<HTMLElement | null>(null);
  const promptCancelRef = useRef<HTMLButtonElement>(null);
  const promptMessageRef = useRef<HTMLSpanElement>(null);
  // Counts the requests of the Settings window to move the focus to the prompt. See
  // `PresetDraftGuard.focusLeavePrompt`.
  const [leavePromptFocusRequests, setLeavePromptFocusRequests] = useState(0);

  // The preset whose name field takes the focus once: after Add or Duplicate created it, or
  // after Enter or F2 on its row. The editor of that preset clears it when the field has the
  // focus.
  const [focusNameId, setFocusNameId] = useState<string | null>(null);
  const handleNameFocused = useCallback(() => {
    setFocusNameId(null);
  }, []);

  // The control that takes the focus back after a write that dropped it. Each request is a new
  // object, and the effect below handles each object once, when the write is over.
  const listRef = useRef<HTMLDivElement>(null);
  const addButtonRef = useRef<HTMLButtonElement>(null);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const [focusReturn, setFocusReturn] = useState<{
    readonly target: FocusReturnTarget;
  } | null>(null);
  const handledFocusReturnRef = useRef<typeof focusReturn>(null);

  // The delete confirmation. `prompt` is presented when the dialog opens and is kept after it
  // closes, so the title and the description stay on screen while the dialog animates out,
  // even after the delete has removed the preset they name. The dialog is modal, so this
  // window cannot change the preset library while it is open. Another window or another copy
  // of QuipClip can still save, so the text can be out of date. The delete stays safe: it
  // removes the preset by id, not by position, and the revision check of ADR 013 refuses a save
  // that is based on a library another process has changed.
  const [deleteConfirm, setDeleteConfirm] = useState<{
    open: boolean;
    prompt: DeletePresetConfirmView | null;
  }>({ open: false, prompt: null });
  const [restoreConfirmOpen, setRestoreConfirmOpen] = useState(false);
  const restorePrompt = presentRestoreDefaultsConfirm();

  const controller = useMemo(() => createPresetLibraryController(), []);

  // An external store, not state that a callback sets: a change of the controller then renders
  // before the next input event, also when an IPC continuation made it, such as a merge of the
  // draft after a save of another copy (ADR 088). An input handler that combines a field on
  // screen with the draft, such as one term of a custom frame rate or the extra parameters
  // text, therefore never reads a field that still shows the value from before the change.
  //
  // The screen renders the snapshot of the last notification, which holds the confirmed
  // library while a write is in flight. An event handler reads `controller.getView()`, which
  // holds the document that the store holds now.
  const view = useSyncExternalStore(controller.subscribe, controller.getSnapshot);

  // Drop the pending request as soon as the draft is clean, derived during render the way
  // `PreviewPane` clears its decode error. A Save or a Cancel elsewhere in the editor clears
  // `dirty` only, so without this the prompt would merely hide while still holding the old
  // request: a later edit would bring it back aimed at a request the user never answered for,
  // and its Discard button would throw away an edit nobody offered to discard.
  if (pendingLeave !== null && !view.dirty) {
    setPendingLeave(null);
  }

  // The tab opens on the default (active) preset, or on the first preset when no preset has
  // the active id (see `pickSessionSelection`). This runs once, when the library is first
  // ready. The Settings window mounts this section with the window, so the session is the life
  // of the window. The rule of the unsaved draft applies, so the selection never discards an
  // unsaved edit. It does not run again when a later change clears the selection: a delete
  // selects the neighbour itself, and a restore of the built-in presets selects the default
  // (active) preset itself (see `confirmDelete` and `restoreDefaults`).
  const sessionSelectionDoneRef = useRef(false);
  useEffect(() => {
    if (sessionSelectionDoneRef.current || !view.ready) {
      return;
    }
    sessionSelectionDoneRef.current = true;
    const id = pickSessionSelection(view);
    if (id !== null) {
      controller.select(id);
    }
  }, [controller, view]);

  // An opening of the window that named a preset, such as "Manage Presets…" of the export
  // setup step, selects that preset. It runs after the session selection above, so on a new
  // window the named preset wins over the default. It reads the live view of the controller,
  // because the session selection can have changed it in the same commit. A request that
  // finds an unsaved edit keeps the selection, and is not tried again later
  // (`pickRequestedSelection`).
  const handledSelectionRequestRef = useRef<PresetSelectionRequest | null>(null);
  useEffect(() => {
    if (
      selectionRequest === null ||
      handledSelectionRequestRef.current === selectionRequest ||
      !view.ready
    ) {
      return;
    }
    handledSelectionRequestRef.current = selectionRequest;
    const id = pickRequestedSelection(controller.getView(), selectionRequest.presetId);
    if (id !== null) {
      controller.select(id);
    }
  }, [controller, selectionRequest, view.ready]);

  // The row that takes the selection after the delete in flight, or null. See
  // `findListFocusRow`.
  const deleteNeighbourIdRef = useRef<string | null>(null);

  // The element that the list gives the focus to: the neighbour of a delete in flight while it
  // is on screen, else the row that holds the Tab stop, else the Add button when the list is
  // empty. It reads the rendered rows, not the controller. The store publishes a write before
  // it reaches the disk, so while a delete is in flight the controller already reads a library
  // without the deleted row, and the rows on screen still show it.
  const findListFocusTarget = useCallback(
    (): HTMLElement | null =>
      findListFocusRow(listRef.current, deleteNeighbourIdRef.current) ??
      addButtonRef.current,
    [],
  );

  // Each button is disabled while the write is in flight, so the effect waits until `pending`
  // is false and the target can take the focus. See `FocusReturnTarget` for which control
  // takes it.
  useEffect(() => {
    if (
      focusReturn === null ||
      view.pending ||
      handledFocusReturnRef.current === focusReturn
    ) {
      return;
    }
    handledFocusReturnRef.current = focusReturn;
    switch (focusReturn.target) {
      case "add":
      case "more":
        pickCreateFailureFocus(
          toPromptFocusTarget(
            focusReturn.target === "add" ? addButtonRef.current : moreButtonRef.current,
          ),
          document.activeElement,
        )?.focus();
        return;
      case "list":
        // The confirmation gives the focus to the same element when it closes after the
        // write (`confirmFocus`). This call covers a write that ends after the confirmation
        // closed, when the deleted row that held the focus leaves the list.
        findListFocusTarget()?.focus();
        deleteNeighbourIdRef.current = null;
        return;
    }
  }, [findListFocusTarget, focusReturn, view.pending]);

  // Report the draft upward. The guard is rebuilt only when one of its values changes, so the
  // window renders again only then. The actions call the controller, which owns the draft.
  const { dirty, presetName, canSave, pending } = presentPresetDraftStatus(view);
  // The prompt shows while a request waits and the draft holds an unsaved edit, which is when
  // `presentUnsavedDraftPrompt` presents one.
  const leavePromptShown = pendingLeave !== null && dirty;
  const draftGuard = useMemo<PresetDraftGuard>(
    () => ({
      dirty,
      presetName,
      canSave,
      pending,
      save: () => controller.saveDraftBeforeLeaving(),
      discard: () => {
        controller.cancelDraft();
      },
      leavePromptOpen: leavePromptShown,
      focusLeavePrompt: () => {
        setLeavePromptFocusRequests((count) => count + 1);
      },
    }),
    [controller, dirty, presetName, canSave, pending, leavePromptShown],
  );
  const unsavedPrompt = presentUnsavedDraftPrompt(draftGuard);

  // The prompt takes the focus when it opens, as the prompt of the Settings window does: "Keep
  // Editing", so Enter picks the choice that changes nothing. A request from the list thus
  // takes a keyboard user from the row to the prompt. A new request while the prompt is open
  // only changes its target, and the focus stays where it is. A close request of the Settings
  // window while the prompt is open brings the focus back to it (`focusLeavePrompt`). That
  // request can also switch to this tab, and the effect runs after the tab is visible.
  useEffect(() => {
    if (leavePromptShown) {
      pickPromptOpenFocus(
        toPromptFocusTarget(promptCancelRef.current),
        toPromptFocusTarget(promptMessageRef.current),
      )?.focus();
    }
  }, [leavePromptShown, leavePromptFocusRequests]);

  // A layout effect, so the window holds the new guard before the browser runs another task,
  // such as a close request of the window. An edit of the draft renders synchronously, through
  // `useSyncExternalStore`. This effect runs in that commit, and the state update of the window
  // that it makes is flushed in the same commit, before the window's own layout effect gives the
  // close handler the new decision (`SettingsWindow`). A passive effect could run after a queued
  // close request, which would then read a clean guard for a draft that is dirty again.
  useLayoutEffect(() => {
    onDraftChange?.(draftGuard);
  }, [onDraftChange, draftGuard]);

  // The draft ends with this section, which unmounts with the Settings window.
  useEffect(() => {
    if (onDraftChange === undefined) {
      return undefined;
    }
    return () => {
      onDraftChange(CLEAN_PRESET_DRAFT_GUARD);
    };
  }, [onDraftChange]);

  useEffect(() => subscribeControllerToStore(controller, settingsStore), [controller]);

  const focusRow = (id: string) => {
    findPresetRow(listRef.current, id)?.focus();
  };

  // Opens the prompt for `request`, or changes the target of the prompt that is open.
  const raiseLeavePrompt = (request: PendingLeave) => {
    if (pendingLeave === null) {
      const active = document.activeElement;
      promptReturnFocusRef.current = pickPromptReturnFocus(
        active instanceof HTMLElement ? active : null,
        document.body,
      );
    }
    setPendingLeave(request);
  };

  // Selects the row `id` from the list, through the unsaved-draft guard, and moves the focus to
  // it. The selection follows the focus, so the focus moves only with the selection: while a
  // prompt asks about the draft, the selection and the focus stay on the old row. See
  // `decideLeaveRequest`.
  const handleSelectRow = (id: string) => {
    if (id === view.selectedPresetId) {
      focusRow(id);
      return;
    }
    switch (decideLeaveRequest(view, closePromptOpen)) {
      case "ignore":
        return;
      case "defer":
        onFocusClosePrompt?.();
        return;
      case "raise":
        raiseLeavePrompt({ kind: "select", id });
        return;
      case "leave":
        controller.select(id);
        focusRow(id);
        return;
    }
  };

  // Enter or F2 on a row. A row that holds the focus is the selected row, except the first row
  // while no preset is selected, and then there is no draft to guard.
  const handleEditName = (id: string) => {
    if (id !== view.selectedPresetId) {
      if (decideLeaveRequest(view, closePromptOpen) !== "leave") {
        return;
      }
      controller.select(id);
    }
    setFocusNameId(id);
  };

  // The controller picks the first free name from these forms, in the document it writes.
  // The name is then user data and is never translated again (ADR 013).
  const addNewPreset = async () => {
    const id = await controller.addPreset({
      base: t("settings.preset.newName"),
      numbered: (n) => translate("settings.preset.newNameNumbered", { n }),
    });
    if (id !== null) {
      setFocusNameId(id);
    } else {
      setFocusReturn({ target: "add" });
    }
  };

  const handleRequestAdd = () => {
    switch (decideLeaveRequest(view, closePromptOpen)) {
      case "ignore":
        return;
      case "defer":
        onFocusClosePrompt?.();
        return;
      case "raise":
        raiseLeavePrompt({ kind: "add" });
        return;
      case "leave":
        void addNewPreset();
        return;
    }
  };

  // Duplicate is off while the draft is dirty, so this never runs over an unsaved edit. See
  // `presentDuplicatePresetAction`. The forms carry the name slot and not the source name:
  // the source name must not go through i18next (see `PRESET_NAME_SLOT`).
  const handleDuplicate = async (id: string) => {
    const copyId = await controller.duplicatePreset(id, {
      base: translate("settings.preset.copyName", { name: PRESET_NAME_SLOT }),
      numbered: (n) =>
        translate("settings.preset.copyNameNumbered", { name: PRESET_NAME_SLOT, n }),
    });
    if (copyId !== null) {
      setFocusNameId(copyId);
    } else {
      setFocusReturn({ target: "more" });
    }
  };

  // Carries out a pending request. The caller first makes the draft clean. The prompt that held
  // the focus closes, so a switch gives the focus to the row it selects, and the list stays
  // where the keyboard user left it.
  const leave = (request: PendingLeave) => {
    if (request.kind === "select") {
      controller.select(request.id);
      focusRow(request.id);
    } else {
      void addNewPreset();
    }
  };

  // The request is a parameter and is not read from state after the save: a save that leaves
  // the draft clean also clears `pendingLeave`, as described above.
  const handleSaveAndLeave = async (request: PendingLeave) => {
    // The save disables every choice while it runs, and a disabled button drops the focus to
    // the document body. The message keeps the focus inside the prompt, as in the prompt of the
    // Settings window.
    promptMessageRef.current?.focus();
    if (await controller.saveDraftBeforeLeaving()) {
      leave(request);
    }
  };

  const handleKeepEditing = () => {
    const returnFocus = promptReturnFocusRef.current;
    promptReturnFocusRef.current = null;
    setPendingLeave(null);
    pickPromptCancelFocus(
      toPromptFocusTarget(returnFocus),
      toPromptFocusTarget(findPresetRow(listRef.current, view.selectedPresetId)),
    )?.focus();
  };

  const handleRequestDelete = (id: string) => {
    const prompt = presentDeletePresetConfirm(view.presets, view.activePresetId, id);
    if (prompt !== null) {
      setDeleteConfirm({ open: true, prompt });
    }
  };

  // The selection moves to the row that takes the place of the deleted row, so the editor pane
  // is empty only when the library is. The controller clears the selection when it deletes the
  // selected preset, and it cannot know the neighbour after the write, because the deleted row
  // is gone by then.
  const confirmDelete = async (id: string) => {
    const next = pickSelectionAfterDelete(
      view.presets.map((preset) => preset.id),
      id,
    );
    // The confirmation calls `findListFocusTarget` when it closes, which can be while the
    // write is in flight. The neighbour then takes the focus at once, and keeps it.
    deleteNeighbourIdRef.current = next;
    if (!(await controller.deletePreset(id))) {
      // The preset stays, and so does the selection. The focus goes back to the selected row,
      // away from the neighbour that the confirmation may have focused.
      deleteNeighbourIdRef.current = null;
      setFocusReturn({ target: "list" });
      return;
    }
    if (controller.getView().selectedPresetId === null && next !== null) {
      controller.select(next);
    }
    setFocusReturn({ target: "list" });
  };

  // A restore keeps every preset and the selection, so it selects a preset only when none was
  // selected, such as after a delete of the last preset. The editor pane then shows the
  // default preset, as when the tab opens.
  const restoreDefaults = async () => {
    if (!(await controller.restoreDefaults())) {
      return;
    }
    const current = controller.getView();
    if (current.selectedPresetId !== null) {
      return;
    }
    const id = pickDefaultPresetId(current.presets, current.activePresetId);
    if (id !== null) {
      controller.select(id);
    }
  };

  const addAction = presentAddPresetAction(view);
  const deleteAction = presentDeletePresetAction(view);
  const duplicateAction = presentDuplicateSelectedAction(view);
  const restoreAction = presentRestoreBuiltInAction(view);

  return (
    <section className="flex min-h-0 flex-1 flex-col gap-3">
      {!view.canAdd ? (
        <p className="text-xs text-muted-foreground">
          {translate("settings.preset.limitReached", { max: MAX_PRESETS })}
        </p>
      ) : null}

      {/* The request above is cleared once the draft is clean, so a Save or a Cancel elsewhere
          in the editor leaves no stale prompt behind. */}
      {pendingLeave !== null && unsavedPrompt !== null ? (
        <Notice
          tone="warning"
          role="alert"
          onKeyDown={(event) => {
            // Escape inside this prompt answers it. See `decideLeavePromptKey`.
            switch (decideLeavePromptKey(event.key, unsavedPrompt)) {
              case "keepEditing":
                event.preventDefault();
                handleKeepEditing();
                return;
              case "hold":
                event.preventDefault();
                return;
              case "ignore":
                return;
            }
          }}
        >
          {/* The order, the layout, and the styles match the unsaved-changes prompt in the
              Settings window footer. Discard Changes is a discard: at the far left of the
              buttons on macOS, and after the save on Windows. Discard Changes takes its red
              label from the destructive variant. The outline Keep Editing inherits the text
              color, so it resets it and does not take the warning color of the box. */}
          <DialogActions
            leading={
              // `tabIndex={-1}` lets the message take the focus while a save disables every
              // button, without adding a stop to the Tab order.
              <span
                ref={promptMessageRef}
                tabIndex={-1}
                className="min-w-0 wrap-break-word outline-none"
              >
                {translate(unsavedPrompt.message.key, unsavedPrompt.message.values)}
              </span>
            }
            extras={[
              {
                key: "discard",
                role: "discard",
                node: (
                  <Button
                    variant="destructive"
                    size="sm"
                    disabled={unsavedPrompt.choicesDisabled}
                    onClick={() => {
                      // `addPreset` refuses to add over an unsaved edit, so the edit goes
                      // first.
                      controller.cancelDraft();
                      leave(pendingLeave);
                      setPendingLeave(null);
                    }}
                  >
                    {t("settings.preset.discardConfirm")}
                  </Button>
                ),
              },
            ]}
            cancel={
              <Button
                ref={promptCancelRef}
                variant="outline"
                size="sm"
                className="text-foreground"
                disabled={unsavedPrompt.choicesDisabled}
                onClick={handleKeepEditing}
              >
                {t("settings.preset.discardCancel")}
              </Button>
            }
            primary={
              <Button
                variant="default"
                size="sm"
                disabled={unsavedPrompt.saveDisabled}
                onClick={() => {
                  void handleSaveAndLeave(pendingLeave);
                }}
              >
                {translate(presentSaveAndLeaveLabel(pendingLeave))}
              </Button>
            }
          />
        </Notice>
      ) : null}

      {/* One row that is exactly the free height (`minmax(0,1fr)`), so a long list or a long
          editor scrolls inside its pane and never makes the grid taller than the tab. The list
          pane is `relative`, so the `sr-only` marks of a row below its visible area stay inside
          the list (see the body of `SettingsWindow`). */}
      <div className="grid min-h-0 flex-1 grid-cols-[13rem_minmax(0,1fr)] grid-rows-[minmax(0,1fr)] gap-3">
        <div className="flex min-h-0 flex-col overflow-hidden rounded-lg border border-border">
          <div className="relative min-h-0 flex-1 overflow-y-auto">
            <PresetList
              view={view}
              ffmpegState={ffmpegState}
              numberFormatter={numberFormatter}
              listRef={listRef}
              visible={visible}
              onSelectRow={handleSelectRow}
              onEditName={handleEditName}
              onDeleteRow={handleRequestDelete}
            />
          </div>
          <PresetListToolbar
            add={addAction}
            remove={deleteAction}
            duplicate={duplicateAction}
            restore={restoreAction}
            menuDisabled={!view.ready}
            addButtonRef={addButtonRef}
            moreButtonRef={moreButtonRef}
            onAdd={handleRequestAdd}
            onDelete={() => {
              if (view.selectedPresetId !== null) {
                handleRequestDelete(view.selectedPresetId);
              }
            }}
            onDuplicate={() => {
              if (view.selectedPresetId !== null) {
                void handleDuplicate(view.selectedPresetId);
              }
            }}
            onRestore={() => {
              setRestoreConfirmOpen(true);
            }}
          />
        </div>

        <div className="flex min-h-0 flex-col overflow-hidden rounded-lg border border-border bg-muted/20">
          {view.draft ? (
            <>
              <PresetEditor
                key={view.draft.id}
                draft={view.draft}
                view={view}
                controller={controller}
                ffmpegState={ffmpegState}
                numberFormatter={numberFormatter}
                listFormatter={listFormatter}
                focusName={focusNameId === view.draft.id}
                onNameFocused={handleNameFocused}
              />
              <PresetTestBar draft={view.draft} view={view} controller={controller} />
              <PresetEditorFooter
                draft={view.draft}
                view={view}
                controller={controller}
              />
            </>
          ) : view.ready ? (
            <p className="m-auto p-3 text-xs text-muted-foreground">
              {t("settings.preset.noSelection")}
            </p>
          ) : null}
        </div>
      </div>

      {/* Each confirm button keeps the gate of the button that opened its dialog: the
          controller requires every write to wait while `view.pending` is true. The delete
          confirmation is also off while another copy deleted its preset. */}
      <ConfirmDialog
        open={deleteConfirm.open}
        onOpenChange={(open) => setDeleteConfirm((previous) => ({ ...previous, open }))}
        title={
          deleteConfirm.prompt
            ? translate(
                deleteConfirm.prompt.title.key,
                deleteConfirm.prompt.title.values,
              )
            : null
        }
        description={
          deleteConfirm.prompt
            ? translate(
                deleteConfirm.prompt.description.key,
                deleteConfirm.prompt.description.values,
              )
            : null
        }
        confirmLabel={t("settings.preset.deleteDialog.confirm")}
        cancelLabel={t("common.cancel")}
        destructive
        confirmDisabled={isDeleteConfirmDisabled(
          view,
          deleteConfirm.open,
          deleteConfirm.prompt?.presetId ?? null,
        )}
        onConfirm={() => {
          if (deleteConfirm.prompt) {
            void confirmDelete(deleteConfirm.prompt.presetId);
          }
        }}
        // After a confirm, the list takes the focus, on the row that takes the selection, or
        // Add when the list is empty, whatever opened the dialog. A cancel gives the focus back
        // to the opener, or to the list when nothing held the focus when the dialog opened.
        confirmFocus={findListFocusTarget}
        fallbackFocus={findListFocusTarget}
      />
      <ConfirmDialog
        open={restoreConfirmOpen}
        onOpenChange={setRestoreConfirmOpen}
        title={translate(restorePrompt.title.key)}
        description={translate(restorePrompt.description.key)}
        confirmLabel={t("settings.preset.restoreBuiltIn")}
        cancelLabel={t("common.cancel")}
        destructive
        confirmDisabled={view.ready ? view.pending : true}
        onConfirm={() => {
          void restoreDefaults();
        }}
      />
    </section>
  );
}
