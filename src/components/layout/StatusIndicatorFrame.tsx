import {
  Fragment,
  useLayoutEffect,
  useRef,
  type FocusEvent,
  type ReactElement,
  type ReactNode,
} from "react";
import { CircleAlert, CircleCheck, CircleSlash, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import {
  decideFocusRestore,
  focusInsideAfterBlur,
  type IndicatorMessagePart,
  type IndicatorSlot,
} from "./exportIndicatorPresenter";

/**
 * The parts that the two task indicators of the status bar share: the export (ADR 025) and the
 * speech recognition (ADR 110).
 */

/**
 * The entry of an indicator and of each new state: a short fade and a 4px rise. Under
 * `prefers-reduced-motion`, the reduced-motion rule in globals.css removes the rise and keeps
 * the fade.
 */
const ENTRY_CLASS =
  "animate-in duration-(--motion-base) ease-enter fade-in-0 slide-in-from-bottom-1";

/**
 * The quieter colour of a chrome icon button of an indicator while the window does not have the
 * focus, as every other icon of the status bar takes it. An icon needs 3:1, and the inactive
 * colour keeps 3.98:1 also on the success flash.
 */
const INACTIVE_ICON_BUTTON_CLASS = "window-inactive:text-muted-foreground-inactive";

/**
 * The box of one indicator, and the separator at its right. `viewKind` null shows nothing.
 *
 * The box is keyed on `viewKind`, so a task that ends gives its result its own entry. When the
 * kind changes while the focus is inside the box, the first button of the new content takes the
 * focus, so a keyboard user keeps the place.
 *
 * The separator is 16px tall, the height of a 16px glyph. `data-vertical:self-center` replaces the
 * Separator's own `self-stretch`, which puts an item with a fixed height at the top of the row
 * instead of at its centre.
 */
export function StatusIndicatorFrame({
  viewKind,
  children,
}: {
  viewKind: string | null;
  children: ReactNode;
}) {
  // The keyed wrapper remounts when the view kind changes, and the focused button goes with
  // it. The browser then puts the focus on the body, and a keyboard user loses the place.
  // These refs note whether the focus is inside the wrapper, so the first button of the new
  // content can take it back.
  const wrapperRef = useRef<HTMLDivElement>(null);
  const focusInsideRef = useRef(false);

  const handleFocusCapture = () => {
    focusInsideRef.current = true;
  };

  // `focusInsideAfterBlur` holds the rule. Chromium also fires a blur when React removes the
  // focused button. That blur does not reach this handler, because React does not dispatch
  // events during its commit.
  const handleBlurCapture = (event: FocusEvent<HTMLDivElement>) => {
    const next = event.relatedTarget;
    focusInsideRef.current = focusInsideAfterBlur({
      nextTarget:
        next instanceof Node
          ? event.currentTarget.contains(next)
            ? "inside"
            : "outside"
          : "none",
      documentHasFocus: document.hasFocus(),
    });
  };

  useLayoutEffect(() => {
    const wrapper = wrapperRef.current;
    const active = document.activeElement;
    const decision = decideFocusRestore({
      focusWasInside: focusInsideRef.current,
      wrapperExists: wrapper !== null,
      activeElement:
        active === null || active === document.body
          ? "none"
          : wrapper?.contains(active)
            ? "inside"
            : "outside",
    });
    if (!decision.restore) {
      focusInsideRef.current = decision.focusInside;
      return;
    }
    const target = wrapper?.querySelector<HTMLElement>("button") ?? null;
    if (target === null) {
      focusInsideRef.current = false;
      return;
    }
    target.focus();
  }, [viewKind]);

  if (viewKind === null) {
    return null;
  }
  return (
    <>
      <div
        key={viewKind}
        ref={wrapperRef}
        className={cn("flex items-center", ENTRY_CLASS)}
        onFocusCapture={handleFocusCapture}
        onBlurCapture={handleBlurCapture}
      >
        {children}
      </div>
      <Separator
        orientation="vertical"
        className={cn("mx-1.5 h-4 bg-border data-vertical:self-center", ENTRY_CLASS)}
      />
    </>
  );
}

/**
 * The fixed-width slots of the percent and the time estimate. The digits are tabular, so a
 * slot that fits its widest value keeps the progress bar and the separators still while the
 * numbers change. The values are right-aligned, like a column of numbers.
 *
 * `1ch` is the advance of the proportional Geist "0". A tabular Geist digit is 0.91ch, a
 * colon 0.45ch, and the percent sign 1.21ch. The digits, the colon and the percent sign are
 * Latin in both catalogs, so Geist draws them in `zh-CN` too.
 *
 * - The percent stops at 99 while a task runs (ADR 025, ADR 110) and during the check of the
 *   audio (ADR 097), so "99%" is the widest value. `Intl.NumberFormat` gives "99%" in `en` and
 *   in `zh-CN`. It is 3.02ch.
 * - The time estimate is "m:ss" below one hour (`formatRemaining`), so "59:59" is the widest
 *   value below one hour. It is 4.07ch. An estimate of one hour or more is wider and widens
 *   the slot. The line then moves once, when the estimate falls below one hour.
 *
 * Each width adds about 0.2ch to the measured value, so rounding does not decide the width.
 */
const SLOT_CLASS: Record<IndicatorSlot, string> = {
  percent: "inline-block min-w-[3.25ch] text-right",
  time: "inline-block min-w-[4.25ch] text-right",
};

/** The line of a task that runs, with its values in slots of a fixed width. */
export function StatusIndicatorLine({
  parts,
  slotText,
}: {
  parts: readonly IndicatorMessagePart[];
  slotText: Readonly<Partial<Record<IndicatorSlot, string>>>;
}) {
  return (
    <span className="whitespace-nowrap tabular-nums">
      {parts.map((part, index) =>
        part.kind === "text" ? (
          <Fragment key={index}>{part.text}</Fragment>
        ) : (
          <span key={index} className={SLOT_CLASS[part.slot]}>
            {slotText[part.slot]}
          </span>
        ),
      )}
    </span>
  );
}

/** The tone of the result of a task: it finished, it failed, or it stopped. */
export type StatusResultTone = "finished" | "failed" | "stopped";

const RESULT_ICON: Record<StatusResultTone, ReactElement> = {
  finished: <CircleCheck aria-hidden="true" className="size-3.5 text-success" />,
  failed: <CircleAlert aria-hidden="true" className="size-3.5 text-destructive" />,
  stopped: (
    <CircleSlash
      aria-hidden="true"
      className="size-3.5 text-muted-foreground transition-colors window-inactive:text-muted-foreground-inactive"
    />
  ),
};

/** The icon of a result, 14px. */
export function StatusResultIcon({ tone }: { tone: StatusResultTone }) {
  return RESULT_ICON[tone];
}

/** An icon button of a result: a 24px box with a 14px glyph, because it sits next to text. */
export function StatusResultButton({
  label,
  busy = false,
  onClick,
  children,
}: {
  label: string;
  busy?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          variant="chrome"
          size="icon-xs"
          className={INACTIVE_ICON_BUTTON_CLASS}
          aria-label={label}
          aria-busy={busy || undefined}
          onClick={onClick}
        >
          {children}
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  );
}

/** The dismiss control of a result. */
export function StatusDismissButton({
  label,
  onDismiss,
}: {
  label: string;
  onDismiss: () => void;
}) {
  return (
    <StatusResultButton label={label} onClick={onDismiss}>
      <X className="size-3.5" />
    </StatusResultButton>
  );
}
