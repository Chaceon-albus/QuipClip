import {
  memo,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useSyncExternalStore,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import type { SubtitleRow } from "@/features/speech/subtitlesWindow";
import { cn } from "@/lib/utils";
import { itemOfRow, type SubtitleListGroup } from "./subtitleListModel";
import type { SubtitleListPort } from "./subtitleListViewport";
import type {
  SubtitleField,
  SubtitlesWindowController,
} from "./subtitlesWindowController";
import { isScrollKey, subtitlesKeyFocusOf } from "./subtitlesWindowKeys";
import { SubtitleTextField } from "./SubtitleTextField";

/** The attribute with the number of an item. The scroll view measures each element that has it. */
const ITEM_ATTRIBUTE = "data-item";
/** The attribute with the number of a row. */
const ROW_ATTRIBUTE = "data-row";

/** The scroll view of `list` on the elements of the page. */
function portOf(list: HTMLElement): SubtitleListPort {
  return {
    size: () => ({ width: list.clientWidth, height: list.clientHeight }),
    scrollTop: () => list.scrollTop,
    setScrollTop: (top) => {
      list.scrollTop = top;
    },
    itemHeights: () =>
      Array.from(
        list.querySelectorAll<HTMLElement>(`[${ITEM_ATTRIBUTE}]`),
        (element) =>
          [Number(element.getAttribute(ITEM_ATTRIBUTE)), element.offsetHeight] as const,
      ),
  };
}

/**
 * The number of the row at the target of a mouse event, or null outside a row. The field in a row is not
 * a part of it: a double click there selects a word, and a right click opens the menu of the web view.
 */
function rowOfEvent({
  target,
}: {
  readonly target: EventTarget | null;
}): number | null {
  if (!(target instanceof Element) || subtitlesKeyFocusOf(target) === "field") {
    return null;
  }
  const element = target.closest(`[${ROW_ATTRIBUTE}]`);
  return element === null ? null : Number(element.getAttribute(ROW_ATTRIBUTE));
}

/** What a row of the list and a row with a field have. */
interface RowProps {
  readonly id: string;
  readonly item: number;
  readonly number: number;
  readonly count: number;
  readonly row: SubtitleRow;
  readonly selected: boolean;
  readonly current: boolean;
}

/** The attributes of the element of a row. */
function rowAttributes({ item, number }: Pick<RowProps, "item" | "number">) {
  return { [ITEM_ATTRIBUTE]: item, [ROW_ATTRIBUTE]: number };
}

/** The attributes of the option of a row, for assistive technology. */
function optionAttributes({ id, number, count, selected, current }: RowProps) {
  return {
    id,
    role: "option",
    "aria-selected": selected,
    "aria-current": current ? ("true" as const) : undefined,
    // Most rows are not in the document, so the row states its place and the number of the rows.
    "aria-posinset": number + 1,
    "aria-setsize": count,
  };
}

function rowClassName({ selected, current }: RowProps): string {
  return cn(
    "flex cursor-default gap-3 px-3 py-1.5 text-sm leading-5",
    selected ? "bg-accent text-accent-foreground" : "hover:bg-muted/50",
    current && "shadow-[inset_3px_0_0_var(--timeline-playhead)]",
    current && !selected && "text-timeline-playhead",
  );
}

function labelClassName({ selected, current }: RowProps): string {
  return cn(
    "w-(--subtitle-label-width) shrink-0 font-mono text-xs leading-5 whitespace-nowrap tabular-nums",
    !selected && !current && "text-muted-foreground",
  );
}

/**
 * One subtitle. The heights of its classes are also in `subtitleItemLayout.ts`, for the estimate of
 * a row that is not in the document. Each height is a whole number of pixels, because WebKit keeps
 * the scroll position in whole pixels.
 *
 * The current subtitle has a bar at the left edge and a text in the colour of the playhead. The bar
 * is an inset shadow, so it takes no room. The colour keeps 5.07:1 on the hover fill in the light
 * theme and 9.45:1 in the dark theme. On the fill of the selection it keeps only 4.37:1 in the
 * light theme, so a selected row keeps the text of the selection (8.89:1 and 12.12:1), and the bar
 * alone marks it.
 */
const SubtitleRowItem = memo(function SubtitleRowItem(props: RowProps) {
  const { row } = props;
  return (
    <div
      {...optionAttributes(props)}
      {...rowAttributes(props)}
      className={rowClassName(props)}
    >
      <span className={labelClassName(props)}>{row.label}</span>
      {/* The field shows each space of the text (`SubtitleTextField`), so the row does the same. */}
      <span className="min-w-0 flex-1 wrap-anywhere whitespace-pre-wrap">
        {row.text}
      </span>
    </div>
  );
});

/**
 * A subtitle with an open field in the place of its text (ADR 095, "The field").
 *
 * The content of an `option` is only a text for assistive technology, so a field in it would not be
 * there. The option of this row is therefore the time alone, and the field is beside it. The field is
 * then a text field with a name of its own, and the list keeps its option and its number of options.
 */
function SubtitleFieldRow({
  controller,
  field,
  listRef,
  fieldRef,
  ...props
}: RowProps & {
  controller: SubtitlesWindowController;
  field: SubtitleField;
  listRef: RefObject<HTMLDivElement | null>;
  fieldRef: RefObject<HTMLTextAreaElement | null>;
}) {
  const { t } = useTranslation();
  const { row } = props;
  return (
    <div role="presentation" {...rowAttributes(props)} className={rowClassName(props)}>
      <span {...optionAttributes(props)} className={labelClassName(props)}>
        {row.label}
      </span>
      <SubtitleTextField
        controller={controller}
        field={field}
        label={t("subtitlesWindow.textField", { time: row.label })}
        listRef={listRef}
        fieldRef={fieldRef}
      />
    </div>
  );
}

/**
 * The button Show Current Subtitle, centred over the lower edge of the list. It is there only while
 * there is a current subtitle and the list does not follow it, so a click makes it go away. It is not
 * there while a field is open: it would cover a field in the last row, and no scroll can move that row
 * up.
 *
 * The list has the focus after that. A press of the pointer leaves the focus where it is, and when
 * the button has the focus at its end, the list takes it.
 */
function ShowCurrentButton({
  onClick,
  listRef,
}: {
  onClick: () => void;
  listRef: RefObject<HTMLDivElement | null>;
}) {
  const { t } = useTranslation();
  const buttonRef = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const button = buttonRef.current;
    const list = listRef.current;
    return () => {
      if (button !== null && document.activeElement === button) {
        list?.focus({ preventScroll: true });
      }
    };
  }, [listRef]);
  return (
    // The layer lets the pointer through beside the button.
    <div className="pointer-events-none absolute inset-x-0 bottom-3 flex justify-center">
      <Button
        ref={buttonRef}
        variant="tool"
        size="sm"
        className="pointer-events-auto shadow-floating"
        onMouseDown={(event) => {
          event.preventDefault();
        }}
        onClick={onClick}
      >
        {t("subtitlesWindow.showCurrent")}
      </Button>
    </div>
  );
}

/**
 * The list of the subtitles: a `listbox` that is one Tab stop and keeps the focus.
 *
 * Only the items near the visible part are in the document (`subtitleListViewport.ts`). The rows of
 * one clip are in a group, which has the name of the video. The selected row is the active
 * descendant while it is in the document. A key that moves the selection scrolls to the row, so the
 * row is there then.
 *
 * A press selects a row and does not scroll. A scroll would put another row under the pointer
 * before the second click of a double click. The scroll to the current subtitle waits for the
 * pointer for the same reason (`subtitleFollow.ts`).
 *
 * An answer or a new list can move the rows between the press and the release (ADR 095). So the controller
 * keeps the subtitle of the press for the menu of a right click and for a double click. The events of the
 * mouse give the press, and not those of the pointer: a finger that scrolls the list gives no `mousedown`.
 */
export function SubtitleList({
  controller,
  listRef,
  fieldRef,
}: {
  controller: SubtitlesWindowController;
  listRef: RefObject<HTMLDivElement | null>;
  /** Gets the open field while its row is in the document. */
  fieldRef: RefObject<HTMLTextAreaElement | null>;
}) {
  const { t, i18n } = useTranslation();
  const { store, viewport } = controller;
  const view = useSyncExternalStore(viewport.subscribe, viewport.getView);
  const selected = useStore(store, (state) => state.selected);
  const current = useStore(store, (state) => state.current);
  const follows = useStore(store, (state) => state.follows);
  const field = useStore(store, (state) => state.field);
  const blockRef = useRef<HTMLDivElement>(null);
  const idBase = useId();
  const noteId = `${idBase}-note`;
  const rowId = (row: number) => `${idBase}-row-${row}`;

  useLayoutEffect(() => {
    const list = listRef.current;
    const block = blockRef.current;
    if (list === null || block === null) {
      return undefined;
    }
    const detach = viewport.attach(portOf(list));
    // The list changes its size with the window. The block changes its height when a text wraps in
    // another way, for example after the font loaded. Two texts can change by opposite amounts, and
    // the block then keeps its height. So the scroll view also measures the rows for each key.
    const observer = new ResizeObserver(() => {
      viewport.resized();
    });
    observer.observe(list);
    observer.observe(block);
    return () => {
      observer.disconnect();
      detach();
    };
  }, [viewport, listRef]);

  // After the effect above, which connects the elements.
  useLayoutEffect(() => {
    viewport.committed(view);
  }, [viewport, view]);

  useEffect(() => {
    listRef.current?.focus({ preventScroll: true });
  }, [listRef]);

  // The controller must know of each press. The list does not hear the one that closes a menu, and that right
  // click can still open the next menu on a row. The menu and the double click of a press on a row can have
  // their events beside the list, for example on a notice that came in the meantime. The controller already has
  // the place of the pointer from `pointerdown`, so a field that closes here does not make the list scroll.
  useEffect(() => {
    const onMouseDown = (event: globalThis.MouseEvent) => {
      const row = rowOfEvent(event);
      const fieldRow = controller.store.getState().field?.row;
      controller.press(row, event);
      if (row !== null && row === fieldRow) {
        // The press is on the time beside the field. This element can go away with the field, and the web view
        // would then give the focus to the body.
        event.preventDefault();
        listRef.current?.focus({ preventScroll: true });
      }
    };
    const onContextMenu = (event: globalThis.MouseEvent) => {
      if (controller.openMenu(rowOfEvent(event), event.clientX, event.clientY, event)) {
        event.preventDefault();
      }
    };
    const onDoubleClick = ({ target }: globalThis.MouseEvent) => {
      // A double click in the field selects a word.
      if (target instanceof Element && subtitlesKeyFocusOf(target) !== "field") {
        controller.doubleClick();
      }
    };
    window.addEventListener("mousedown", onMouseDown, { capture: true });
    window.addEventListener("contextmenu", onContextMenu, { capture: true });
    window.addEventListener("dblclick", onDoubleClick, { capture: true });
    return () => {
      window.removeEventListener("mousedown", onMouseDown, { capture: true });
      window.removeEventListener("contextmenu", onContextMenu, { capture: true });
      window.removeEventListener("dblclick", onDoubleClick, { capture: true });
    };
  }, [controller, listRef]);

  const { model, first, end } = view;
  const selectedItem =
    selected !== null && selected < model.rowCount ? itemOfRow(model, selected) : -1;
  const activeId =
    selected !== null && selectedItem >= first && selectedItem < end
      ? rowId(selected)
      : undefined;
  const note = model.truncated
    ? t("subtitlesWindow.truncated", {
        limit: new Intl.NumberFormat(i18n.resolvedLanguage).format(model.rowCount),
      })
    : null;

  const itemsOfGroup = (group: SubtitleListGroup): ReactNode => {
    const { clipId, videoName, rows, firstRow, firstItem } = group;
    const firstRowItem = firstItem + (videoName === null ? 0 : 1);
    const from = Math.max(first, firstRowItem);
    const to = Math.min(end, firstRowItem + rows.length);
    const showsName = videoName !== null && firstItem >= first && firstItem < end;
    if (from >= to && !showsName) {
      return null;
    }
    const items: ReactNode[] = [];
    for (let item = from; item < to; item += 1) {
      const row = firstRow + (item - firstRowItem);
      const props: RowProps = {
        id: rowId(row),
        item,
        number: row,
        count: model.rowCount,
        row: rows[row - firstRow],
        selected: row === selected,
        current: row === current,
      };
      items.push(
        field?.row === row ? (
          <SubtitleFieldRow
            // Not the row, whose number changes when a subtitle above it goes. The element of the field
            // must stay then, because it has the focus, the cursor and the text of an input method.
            key={`field-${field.opening}`}
            controller={controller}
            field={field}
            listRef={listRef}
            fieldRef={fieldRef}
            {...props}
          />
        ) : (
          <SubtitleRowItem key={row} {...props} />
        ),
      );
    }
    return (
      <div
        // The clip has one group, and its element stays when the groups above it change.
        key={clipId}
        role={videoName === null ? "presentation" : "group"}
        aria-label={videoName ?? undefined}
      >
        {showsName ? (
          <div
            // The group has the name for assistive technology.
            aria-hidden="true"
            title={videoName}
            {...{ [ITEM_ATTRIBUTE]: firstItem }}
            className="truncate px-3 pt-3 pb-1 text-xs font-medium text-muted-foreground"
          >
            {videoName}
          </div>
        ) : null}
        {items}
      </div>
    );
  };

  // The rows fill a list that scrolls, so only its scroll bar gives a press on the list itself.
  const handlePointerDown = (event: PointerEvent) => {
    viewport.pressed(event.target === event.currentTarget);
    controller.pointerAt(event.clientX, event.clientY, true);
  };

  const handlePointerMove = (event: PointerEvent) => {
    controller.pointerAt(event.clientX, event.clientY, false);
  };

  // The page stops the keys that it takes, so they do not come here.
  const handleKeyDown = (event: KeyboardEvent) => {
    if (isScrollKey(event.key)) {
      viewport.pressed(false);
    }
  };

  const handleClick = (event: MouseEvent) => {
    const row = rowOfEvent(event);
    // The press selected the row already. Assistive technology can click with no press.
    if (event.detail === 0 && row !== null) {
      controller.select(row);
    }
  };

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <div
        ref={listRef}
        role="listbox"
        tabIndex={0}
        aria-label={t("subtitlesWindow.title")}
        aria-describedby={note === null ? undefined : noteId}
        aria-activedescendant={activeId}
        onScroll={viewport.scrolled}
        onWheel={viewport.wheeled}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onKeyDown={handleKeyDown}
        onClick={handleClick}
        className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto outline-none [overflow-anchor:none]"
      >
        <div
          role="presentation"
          className="relative overflow-hidden"
          style={{ height: view.height }}
        >
          <div
            ref={blockRef}
            role="presentation"
            className="absolute inset-x-0"
            style={
              {
                top: view.top,
                "--subtitle-label-width": `${model.labelLength}ch`,
              } as CSSProperties
            }
          >
            {model.groups.map(itemsOfGroup)}
            {note !== null && end === model.itemCount ? (
              <div
                // The list has this text as its description.
                aria-hidden="true"
                {...{ [ITEM_ATTRIBUTE]: model.itemCount - 1 }}
                className="px-3 py-3 text-xs text-muted-foreground"
              >
                {note}
              </div>
            ) : null}
          </div>
        </div>
      </div>
      {current !== null && !follows && field === null ? (
        <ShowCurrentButton onClick={controller.goToCurrent} listRef={listRef} />
      ) : null}
      {note === null ? null : (
        <p id={noteId} hidden>
          {note}
        </p>
      )}
    </div>
  );
}
