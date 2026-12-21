/**
 * The key table of the window keyboard layer (ADR 026).
 *
 * `SHORTCUT_BINDINGS` is the only source of the key bindings. The keyboard layer matches each
 * key press against it. `shortcutLabels.ts` formats the key names of the tooltips, the menu
 * items and the `aria-keyshortcuts` attributes from this table, so no control spells a key on
 * its own. Each binding names a key, an exact set of modifiers, an action, and what a repeated
 * key press does.
 *
 * The module has no React, DOM or store dependency, so the tests need no document.
 */

import { isMacOS } from "@/lib/platform";

/**
 * The platform that decides what `primary` means: `Cmd` on macOS, `Ctrl` on Windows.
 *
 * Everything that is not macOS takes the Windows branch, as the title bar does, so Linux gets
 * the Windows keys.
 */
export type ShortcutPlatform = "macos" | "windows";

/** Reads the platform of the current environment. */
export function getShortcutPlatform(): ShortcutPlatform {
  return isMacOS() ? "macos" : "windows";
}

/** Every action that a binding of the table can name. */
export const SHORTCUT_ACTIONS = [
  "togglePlayback",
  "playSegment",
  "playProgram",
  "playJoins",
  "stepOrJumpBack",
  "stepOrJumpForward",
  "jumpBackOneSecond",
  "jumpForwardOneSecond",
  "jumpBackThirtySeconds",
  "jumpForwardThirtySeconds",
  "goToPreviousEditPoint",
  "goToNextEditPoint",
  "stepBackOneFrame",
  "stepForwardOneFrame",
  "stepBackTenFrames",
  "stepForwardTenFrames",
  "goToStart",
  "goToEnd",
  "markIn",
  "markOut",
  "goToSegmentIn",
  "goToSegmentOut",
  "renameSegment",
  "exportOrder",
  "deleteSegment",
  "selectAllSegments",
  "finishSegment",
  "undo",
  "redo",
  "openMedia",
  "saveProject",
  "saveProjectAs",
  "openAutosaves",
  "export",
  "exportSelectedSegments",
  "exportFrame",
  "recognizeSpeech",
  "saveSubtitles",
  "openSettings",
  "zoomIn",
  "zoomOut",
  "zoomToFit",
] as const;

export type ShortcutAction = (typeof SHORTCUT_ACTIONS)[number];

/**
 * The actions with no binding (ADR 067). No key runs such an action, and it has no accelerator,
 * no key in a label and no `aria-keyshortcuts` value. Its plan and its run are those of the key
 * table, as for every other action. Every action that this list does not name has a binding on
 * each platform.
 *
 * - `saveProjectAs`: Save As…, an item of the File menus (ADR 072). `primary` with Shift and S
 *   is Export Frame (ADR 069).
 * - `openAutosaves`: Autosaves…, an item of the File menus that opens the Autosaves dialog
 *   (ADR 089).
 * - `exportSelectedSegments`: Export Selected Segments, an item of the menu of a segment.
 * - `recognizeSpeech`: Recognize Speech…, an item of the File menus on macOS that opens the
 *   Recognize Speech dialog (ADR 085).
 * - `saveSubtitles`: Save Subtitles…, an item of the File menus on macOS that saves the result of
 *   the page as a SubRip file (ADR 085).
 */
export const UNBOUND_SHORTCUT_ACTIONS = [
  "saveProjectAs",
  "openAutosaves",
  "exportSelectedSegments",
  "recognizeSpeech",
  "saveSubtitles",
] as const satisfies readonly ShortcutAction[];

/** A key that `event.key` names with a word, and `" "` for the space bar (ADR 021). */
export type ShortcutNamedKey =
  | " "
  | "ArrowLeft"
  | "ArrowRight"
  | "ArrowUp"
  | "ArrowDown"
  | "Home"
  | "End"
  | "Delete"
  | "Backspace"
  | "Escape"
  | "F2";

export type ShortcutLetter =
  | "A"
  | "B"
  | "C"
  | "D"
  | "E"
  | "F"
  | "G"
  | "H"
  | "I"
  | "J"
  | "K"
  | "L"
  | "M"
  | "N"
  | "O"
  | "P"
  | "Q"
  | "R"
  | "S"
  | "T"
  | "U"
  | "V"
  | "W"
  | "X"
  | "Y"
  | "Z";

/**
 * The identity of a key, and the rule that matches it (ADR 026).
 *
 * - `named`: matches `event.key`.
 * - `letter`: matches `event.key` when that value is one ASCII letter, compared without case.
 *   It matches `event.code` (`KeyA` to `KeyZ`) only when `event.key` is not one printable
 *   ASCII character. A printable ASCII character that is not the letter does not match, so
 *   the `.` that the physical E key types on Dvorak is not E. The first rule follows the
 *   layout the user selected, so a Dvorak user presses the key that shows the letter. The
 *   second rule covers a Cyrillic or Greek layout, a dead key, and the character that
 *   `Option` makes on macOS. `Caps Lock` does not change a match.
 * - `character`: a punctuation key. It matches `event.key` when that value is one printable
 *   ASCII character. Otherwise it matches `event.code` when the row names a position in
 *   `code`, and nothing when `code` is null. The comma of primary+`,` names its position,
 *   because a Cyrillic layout types a letter there and its users press that key. The zoom
 *   rows name none: on other layouts the US positions of `=`, `-` and `\` show other
 *   symbols, such as the German `´` and `ß` and the Spanish `ç`, and those must not zoom.
 *   A position in `excludedCodes` never matches, whatever it types: the frame steps refuse
 *   the decimal key of the numpad, which types `,` on a German layout.
 * - `characterAt`: a punctuation key on one position. It matches only when `event.key` is the
 *   character and `event.code` is the position, both together. A layout row of the frame steps
 *   uses it where one symbol means the step only on one key: a German layout types `:` with
 *   Shift on the Period position, and a US layout types `:` with Shift on the Semicolon
 *   position, which must not step. With `fallback`, the position also matches when `event.key`
 *   is not one printable ASCII character, as `character` does. `keyCap` is the symbol that a
 *   label names for the row: the ten-frame step back types `<` with Shift on the Comma
 *   position, and its chip shows Shift with `,`, the key that the user presses.
 * - `numpad`: a key of the numeric keypad. It matches `event.code` only, so the position names
 *   it on every layout and in both Num Lock states. `character` is the symbol on its key cap,
 *   which the labels show. ADR 026 names the numpad `+` and `-` this way.
 */
export type ShortcutKey =
  | { readonly kind: "named"; readonly key: ShortcutNamedKey }
  | { readonly kind: "letter"; readonly letter: ShortcutLetter }
  | {
      readonly kind: "character";
      readonly character: string;
      /** The position to match when `event.key` is not ASCII, or null for none. */
      readonly code: string | null;
      /** The positions that never match, whatever they type. Absent means none. */
      readonly excludedCodes?: readonly string[];
    }
  | {
      readonly kind: "characterAt";
      readonly character: string;
      /** The position that must also match. */
      readonly code: string;
      /** True when the position also matches while `event.key` is not ASCII. */
      readonly fallback: boolean;
      /**
       * The unshifted symbol of the US key at `code`, which a label names instead of
       * `character`. Absent for a row of another layout, whose label names `character`.
       */
      readonly keyCap?: string;
    }
  | {
      readonly kind: "numpad";
      readonly character: string;
      readonly code: `Numpad${string}`;
    };

/**
 * A modifier a binding can hold. `primary` is `Cmd` on macOS and `Ctrl` on Windows.
 *
 * `Alt` is not a member: no binding uses it, so a key press with `Alt` held never matches.
 */
export type ShortcutModifier = "primary" | "shift";

/**
 * What a repeated key press of a held key does.
 *
 * - `acts`: every repeat performs the action again.
 * - `taken`: the layer owns the repeat and performs nothing, as ADR 021 does for a held
 *   `Space`.
 */
export type ShortcutRepeatPolicy = "acts" | "taken";

export interface ShortcutBinding {
  readonly key: ShortcutKey;
  /** The exact set of held modifiers. A key press with any other modifier held does not match. */
  readonly modifiers: readonly ShortcutModifier[];
  /** The platforms the binding exists on. Absent means every platform. */
  readonly platforms?: readonly ShortcutPlatform[];
  readonly action: ShortcutAction;
  readonly repeat: ShortcutRepeatPolicy;
  /**
   * True when an open tooltip takes this key first. Radix closes an open tooltip on `Escape`,
   * so while a tooltip is open the layer does not own the key press, and the innermost layer
   * closes first. The next press reaches the binding (ADR 026).
   */
  readonly yieldsToOpenTooltip?: boolean;
  /**
   * True for a second binding of a symbol that some layouts type with `Shift` and others
   * without, such as `=` on JIS, `+` on a German keyboard, or `/` on German and French AZERTY,
   * and for a binding that gives a frame step to a layout whose step key types another symbol,
   * such as `;` with Shift on a German keyboard. The layer matches it like any other binding.
   * `aria-keyshortcuts` leaves it out, because it names a key that the attribute already lists
   * for a US layout, and the chip never names it, because it is never the first binding of its
   * action.
   */
  readonly layoutVariant?: boolean;
}

/** The part of a key press that the table reads. */
export interface ShortcutKeyPress {
  readonly key: string;
  readonly code: string;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
}

const named = (key: ShortcutNamedKey): ShortcutKey => ({ kind: "named", key });

const letter = (value: ShortcutLetter): ShortcutKey => ({
  kind: "letter",
  letter: value,
});

const character = (
  value: string,
  code: string | null,
  excludedCodes?: readonly string[],
): ShortcutKey =>
  excludedCodes === undefined
    ? { kind: "character", character: value, code }
    : { kind: "character", character: value, code, excludedCodes };

const characterAt = (
  value: string,
  code: string,
  {
    fallback = false,
    keyCap,
  }: { readonly fallback?: boolean; readonly keyCap?: string } = {},
): ShortcutKey =>
  keyCap === undefined
    ? { kind: "characterAt", character: value, code, fallback }
    : { kind: "characterAt", character: value, code, fallback, keyCap };

/**
 * The positions of the numeric keypad that type a decimal separator. The decimal key types `,`
 * on a German layout and `.` on a US layout, and the comma key of a JIS or Brazilian keypad
 * types `,` or `.`. A frame step names a key of the main block, so it refuses both.
 */
const NUMPAD_SEPARATOR_CODES: readonly string[] = ["NumpadDecimal", "NumpadComma"];

const numpad = (value: string, code: `Numpad${string}`): ShortcutKey => ({
  kind: "numpad",
  character: value,
  code,
});

/**
 * The key table of ADR 026.
 *
 * The order decides two things. `findShortcutBinding` returns the first binding that matches,
 * and a label names the first binding of an action (`shortcutFor`). So `=` and `-` come before
 * the numpad keys, and the chip of Zoom In shows `=`.
 */
export const SHORTCUT_BINDINGS: readonly ShortcutBinding[] = [
  { key: named(" "), modifiers: [], action: "togglePlayback", repeat: "taken" },
  // Final Cut Pro's Play Selection: play the selected segment, or the segment under the frame on
  // screen, and stop on its last frame (ADR 026). The row matches the `/` that the layout types,
  // and the Slash position when that key types no ASCII character, as the comma of primary+`,`
  // does. On German, Spanish, Italian and Nordic layouts the Slash position types `-`, an ASCII
  // character that is not `/`, so that key is not this row and still zooms out. The numpad `/`
  // types `/`, so it matches too. A layout that types `/` with Shift has a variant row below.
  {
    key: character("/", "Slash"),
    modifiers: [],
    action: "playSegment",
    repeat: "taken",
  },
  // ADR 074: Play Program plays each segment of the export in the export order, and Play Joins
  // plays only the parts at each join of two segments. A held key starts one run: the repeats
  // are taken and do nothing. The letter follows the layout (ADR 026).
  { key: letter("P"), modifiers: [], action: "playProgram", repeat: "taken" },
  { key: letter("P"), modifiers: ["shift"], action: "playJoins", repeat: "taken" },
  // The arrows of a media player, such as PotPlayer and mpv. The arrow alone jumps 5 s while
  // the video plays, and steps one frame while it is paused, because a user who adjusts a
  // frame pauses first (`stepOrJumpBack`, `shortcutCommands.ts`). Shift jumps 1 s and primary
  // jumps 30 s in both states (`timeJump.ts`). A held arrow acts on every repeat, and each jump
  // counts from the target of the jump before it.
  {
    key: named("ArrowLeft"),
    modifiers: [],
    action: "stepOrJumpBack",
    repeat: "acts",
  },
  {
    key: named("ArrowRight"),
    modifiers: [],
    action: "stepOrJumpForward",
    repeat: "acts",
  },
  {
    key: named("ArrowLeft"),
    modifiers: ["shift"],
    action: "jumpBackOneSecond",
    repeat: "acts",
  },
  {
    key: named("ArrowRight"),
    modifiers: ["shift"],
    action: "jumpForwardOneSecond",
    repeat: "acts",
  },
  {
    key: named("ArrowLeft"),
    modifiers: ["primary"],
    action: "jumpBackThirtySeconds",
    repeat: "acts",
  },
  {
    key: named("ArrowRight"),
    modifiers: ["primary"],
    action: "jumpForwardThirtySeconds",
    repeat: "acts",
  },
  // The previous and the next edit point: an In or an Out of a segment, or the pending In
  // (`editPointJump.ts`). A container that scrolls, a menu trigger, a list box and the focused
  // splitter keep these two keys (`keyboardShortcutController.ts`).
  {
    key: named("ArrowUp"),
    modifiers: [],
    action: "goToPreviousEditPoint",
    repeat: "acts",
  },
  {
    key: named("ArrowDown"),
    modifiers: [],
    action: "goToNextEditPoint",
    repeat: "acts",
  },
  // The frame steps of mpv: `,` and `.` step one frame, and Shift with the same key steps ten.
  // A held key steps on every repeat (ADR 021), with the cue of ADR 019.
  //
  // `,` and `.` match the symbol that the layout types (ADR 026), and the Comma and Period
  // positions only when that key types no ASCII character, as the comma of primary+`,` does. So
  // the French AZERTY `,` on the M position, the Turkish Q `,` and `.` on the Backslash and Slash
  // positions, and the Russian `.` on the Slash position step. The Russian `б` and `ю` and the
  // Turkish Q `ö` and `ç` on the Comma and Period positions step from those positions. Neither
  // row matches the decimal key of the numpad, which types `,` on a German layout
  // (NUMPAD_SEPARATOR_CODES).
  //
  // The ten-frame rows match the symbol and the position together, because one symbol is the
  // shifted step key only on some keys. `<` and `>` are the symbols of US, UK, JIS, Brazilian,
  // Greek, Korean and Colemak layouts on the Comma and Period positions. With `fallback`, a
  // Cyrillic, Thai or Turkish Q layout steps ten frames from the same positions. `<` and `>` on any other
  // key do not step: on a German, French, Spanish, Italian, Nordic, Swiss or Portuguese ISO
  // keyboard they share the key beside the left Shift, unshifted and shifted, and that key is
  // not a step key. The layout variants below serve the other layouts. The chip of the two rows
  // names the key cap, `⇧,` and `⇧.` on macOS and `Shift+,` and `Shift+.` on Windows.
  {
    key: character(",", "Comma", NUMPAD_SEPARATOR_CODES),
    modifiers: [],
    action: "stepBackOneFrame",
    repeat: "acts",
  },
  {
    key: character(".", "Period", NUMPAD_SEPARATOR_CODES),
    modifiers: [],
    action: "stepForwardOneFrame",
    repeat: "acts",
  },
  // The frame steps of PotPlayer: D steps one frame back and F one frame forward. Shift with the
  // same key steps ten, as Shift with `,` and `.` does. The letters follow the layout (ADR 026),
  // so a Dvorak user presses the keys that show D and F. The rows come after `,` and `.`, so the
  // first chip of a step stays `,` or `.`, and the tooltip names D or F as its second chip.
  {
    key: letter("D"),
    modifiers: [],
    action: "stepBackOneFrame",
    repeat: "acts",
  },
  {
    key: letter("F"),
    modifiers: [],
    action: "stepForwardOneFrame",
    repeat: "acts",
  },
  {
    key: characterAt("<", "Comma", { fallback: true, keyCap: "," }),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
  },
  {
    key: characterAt(">", "Period", { fallback: true, keyCap: "." }),
    modifiers: ["shift"],
    action: "stepForwardTenFrames",
    repeat: "acts",
  },
  {
    key: letter("D"),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
  },
  {
    key: letter("F"),
    modifiers: ["shift"],
    action: "stepForwardTenFrames",
    repeat: "acts",
  },
  { key: named("Home"), modifiers: [], action: "goToStart", repeat: "taken" },
  { key: named("End"), modifiers: [], action: "goToEnd", repeat: "taken" },
  { key: letter("I"), modifiers: [], action: "markIn", repeat: "taken" },
  { key: letter("O"), modifiers: [], action: "markOut", repeat: "taken" },
  { key: letter("I"), modifiers: ["shift"], action: "goToSegmentIn", repeat: "taken" },
  { key: letter("O"), modifiers: ["shift"], action: "goToSegmentOut", repeat: "taken" },
  // ADR 065. F2 is the rename key of Windows Explorer and of many editors. On a Mac keyboard whose
  // function keys control the hardware, the user presses fn with it. The layer does nothing
  // inside a text field or a dialog, so F2 never acts in the rename dialog itself.
  { key: named("F2"), modifiers: [], action: "renameSegment", repeat: "taken" },
  { key: named("Delete"), modifiers: [], action: "deleteSegment", repeat: "taken" },
  { key: named("Backspace"), modifiers: [], action: "deleteSegment", repeat: "taken" },
  // ADR 045. The layer does nothing inside a text field, so there the key still selects the
  // text, and on macOS the Select All item of the Edit menu still gets it.
  {
    key: letter("A"),
    modifiers: ["primary"],
    action: "selectAllSegments",
    repeat: "taken",
  },
  {
    key: named("Escape"),
    modifiers: [],
    action: "finishSegment",
    repeat: "taken",
    yieldsToOpenTooltip: true,
  },
  { key: letter("Z"), modifiers: ["primary"], action: "undo", repeat: "acts" },
  { key: letter("Z"), modifiers: ["primary", "shift"], action: "redo", repeat: "acts" },
  // ADR 026 writes this row as `Ctrl (Windows)`. On Windows `primary` is `Ctrl`, so the row is
  // `primary` limited to Windows. On macOS `Cmd+Y` stays with the system.
  {
    key: letter("Y"),
    modifiers: ["primary"],
    platforms: ["windows"],
    action: "redo",
    repeat: "acts",
  },
  { key: letter("O"), modifiers: ["primary"], action: "openMedia", repeat: "taken" },
  // ADR 072. A held key saves once: the repeats are taken and do nothing.
  { key: letter("S"), modifiers: ["primary"], action: "saveProject", repeat: "taken" },
  { key: letter("E"), modifiers: ["primary"], action: "export", repeat: "taken" },
  // ADR 066. The modifier match is exact, so this row and primary+E (export) never match the same
  // key press. The layer does nothing while a dialog is open, so the key does not act in the
  // Export Order dialog itself.
  {
    key: letter("E"),
    modifiers: ["primary", "shift"],
    action: "exportOrder",
    repeat: "taken",
  },
  // ADR 069. The modifier match is exact, so this row and primary+S (saveProject, ADR 072) never
  // match the same key press.
  {
    key: letter("S"),
    modifiers: ["primary", "shift"],
    action: "exportFrame",
    repeat: "taken",
  },
  {
    key: character(",", "Comma"),
    modifiers: ["primary"],
    action: "openSettings",
    repeat: "taken",
  },
  // The zoom of the timeline (ADR 007). A held zoom key zooms on every repeat, as a wheel does.
  //
  // Every zoom punctuation row matches only the symbol that the layout types, and names no
  // position (`code` null). The US positions show other symbols on other layouts: Equal is the
  // German `´` dead key, Minus is the German `ß`, and Backslash is the Spanish `ç`, the
  // Italian `ù` and the Portuguese `~` dead key. A fallback to those positions would zoom from
  // keys whose caps show no zoom symbol. The numpad keys are the zoom keys that a position
  // names, and they have rows of their own.
  { key: character("=", null), modifiers: [], action: "zoomIn", repeat: "acts" },
  { key: character("-", null), modifiers: [], action: "zoomOut", repeat: "acts" },
  // The numpad keys match by position (ADR 026). The numpad plus types `+`, which the `=` row
  // does not match. The numpad minus types `-`, so the `-` row above already matches it first.
  // Its row states the numpad key of the ADR table all the same, and it does not change what a
  // key press does.
  { key: numpad("+", "NumpadAdd"), modifiers: [], action: "zoomIn", repeat: "acts" },
  {
    key: numpad("-", "NumpadSubtract"),
    modifiers: [],
    action: "zoomOut",
    repeat: "acts",
  },
  { key: character("\\", null), modifiers: [], action: "zoomToFit", repeat: "taken" },
  // The layout variants of the zoom keys. The modifier match is exact, so a layout that types
  // `=` or `+` with Shift needs a row that holds Shift:
  //
  // - `=` with Shift: JIS types it on Shift+Minus, and German on Shift+Digit0. On US,
  //   Shift+Equal types `+`, so this row never matches there, and the `+` row below takes it.
  // - `+` without Shift: German has an unshifted `+` key (BracketRight).
  // - `+` with Shift: US types it on Shift+Equal, and JIS on Shift+Semicolon.
  //
  // The numpad `+` row above comes first and still takes the numpad plus, so both rows are
  // reachable: the numpad row takes the numpad key, and the `+` row takes a main-row `+`.
  {
    key: character("=", null),
    modifiers: ["shift"],
    action: "zoomIn",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: character("+", null),
    modifiers: [],
    action: "zoomIn",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: character("+", null),
    modifiers: ["shift"],
    action: "zoomIn",
    repeat: "acts",
    layoutVariant: true,
  },
  // The layout variant of Play Segment: German, Spanish and Nordic layouts type `/` with
  // Shift+7, and French AZERTY with Shift and the `:` key. The row matches the `/` that the layout
  // types and names no position (`code` null): on US, Shift+Slash types `?`, which is no binding.
  // No other row holds Shift with `/`, so the row takes no key press from another binding.
  {
    key: character("/", null),
    modifiers: ["shift"],
    action: "playSegment",
    repeat: "taken",
    layoutVariant: true,
  },
  // The layout variants of the frame steps. Each matches one symbol on one position with Shift,
  // so it takes no key press from another layout. On a US layout none of these presses exists:
  // Shift with Comma and Period types `<` and `>`, Shift with M types `M`, and Shift with W and
  // E types `W` and `E`. Shift with Semicolon types `:`, and no row names that position.
  //
  // - Dvorak types `,` and `.` on the W and E positions, and `<` and `>` there with Shift.
  // - German, Swiss, Spanish, Italian, Portuguese and Nordic layouts type `;` and `:` with Shift
  //   on Comma and Period.
  // - Czech, Slovak and Hungarian type `?` and `:` there. `:` is the row of the German layouts.
  // - French and Belgian AZERTY type `,` on the M position, and `?` there with Shift, which steps
  //   ten frames back. They type `.` with Shift on the Comma position, so that press steps one
  //   frame forward, the frame step of the `.` that the user typed.
  //
  // Some layouts lose a binding:
  //
  // - French and Belgian AZERTY: ten frames forward. Their `.` needs Shift already, and Shift
  //   with the next key, the Period position, types `/`, which is Play Segment.
  // - A layout that types another ASCII symbol with Shift on Comma or Period, such as `'` and
  //   `"` on Canadian Multilingual Standard, loses the ten-frame steps.
  {
    key: characterAt("<", "KeyW"),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt(">", "KeyE"),
    modifiers: ["shift"],
    action: "stepForwardTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt(";", "Comma"),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt(":", "Period"),
    modifiers: ["shift"],
    action: "stepForwardTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt("?", "Comma"),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt("?", "KeyM"),
    modifiers: ["shift"],
    action: "stepBackTenFrames",
    repeat: "acts",
    layoutVariant: true,
  },
  {
    key: characterAt(".", "Comma"),
    modifiers: ["shift"],
    action: "stepForwardOneFrame",
    repeat: "acts",
    layoutVariant: true,
  },
  // Final Cut Pro's Zoom to Fit, for a layout where `\` needs AltGr or Option, which no
  // binding holds. The modifier match is exact, so this row and primary+Z (undo) and
  // primary+Shift+Z (redo) never match the same key press.
  { key: letter("Z"), modifiers: ["shift"], action: "zoomToFit", repeat: "taken" },
];

/** True when the binding exists on the platform. */
export function bindingAppliesToPlatform(
  binding: ShortcutBinding,
  platform: ShortcutPlatform,
): boolean {
  return binding.platforms === undefined || binding.platforms.includes(platform);
}

const ASCII_LETTER = /^[A-Za-z]$/;
// The space to `~` is every printable ASCII character.
const PRINTABLE_ASCII = /^[ -~]$/;

/** True when the key press names the key, by the rule of the key's kind. */
export function matchesShortcutKey(
  key: ShortcutKey,
  press: Pick<ShortcutKeyPress, "key" | "code">,
): boolean {
  switch (key.kind) {
    case "named":
      return press.key === key.key;
    case "letter":
      // `toUpperCase` does not depend on the locale, so a Turkish locale still maps `i` to `I`.
      if (ASCII_LETTER.test(press.key)) {
        return press.key.toUpperCase() === key.letter;
      }
      // The layout typed another ASCII character on this key, so the key is not this letter,
      // whatever its position.
      if (PRINTABLE_ASCII.test(press.key)) {
        return false;
      }
      return press.code === `Key${key.letter}`;
    case "character":
      if (key.excludedCodes?.includes(press.code) === true) {
        return false;
      }
      if (PRINTABLE_ASCII.test(press.key)) {
        return press.key === key.character;
      }
      // A row with no position matches the typed symbol only.
      return key.code !== null && press.code === key.code;
    case "characterAt":
      if (press.code !== key.code) {
        return false;
      }
      return PRINTABLE_ASCII.test(press.key)
        ? press.key === key.character
        : key.fallback;
    case "numpad":
      return press.code === key.code;
  }
}

/**
 * True when the held modifiers equal the set exactly (ADR 026). `Shift+Ctrl+I` does not match
 * `I`, and `Alt` held never matches, because no binding holds it.
 */
export function matchesShortcutModifiers(
  modifiers: readonly ShortcutModifier[],
  press: Pick<ShortcutKeyPress, "ctrlKey" | "metaKey" | "altKey" | "shiftKey">,
  platform: ShortcutPlatform,
): boolean {
  const primary = modifiers.includes("primary");
  const shift = modifiers.includes("shift");
  return (
    press.metaKey === (primary && platform === "macos") &&
    press.ctrlKey === (primary && platform === "windows") &&
    !press.altKey &&
    press.shiftKey === shift
  );
}

/**
 * Returns the binding that the key press matches on the platform, or null when it matches
 * none. A key press that matches no binding is not owned, so the system and the web view keep
 * every combination that the table does not name.
 */
export function findShortcutBinding(
  press: ShortcutKeyPress,
  platform: ShortcutPlatform,
): ShortcutBinding | null {
  for (const binding of SHORTCUT_BINDINGS) {
    if (
      bindingAppliesToPlatform(binding, platform) &&
      matchesShortcutModifiers(binding.modifiers, press, platform) &&
      matchesShortcutKey(binding.key, press)
    ) {
      return binding;
    }
  }
  return null;
}
