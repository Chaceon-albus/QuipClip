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
import type { SubtitlesWindowController } from "./subtitlesWindowController";
import { isScrollKey } from "./subtitlesWindowKeys";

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

/** The number of the row at the target of a mouse event, or null outside a row. */
function rowOfEvent(event: MouseEvent): number | null {
  const element =
    event.target instanceof Element ? event.target.closest(`[${ROW_ATTRIBUTE}]`) : null;
  return element === null ? null : Number(element.getAttribute(ROW_ATTRIBUTE));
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
const SubtitleRowItem = memo(function SubtitleRowItem({
  id,
  item,
  number,
  count,
  row,
  selected,
  current,
}: {
  id: string;
  item: number;
  number: number;
  count: number;
  row: SubtitleRow;
  selected: boolean;
  current: boolean;
}) {
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      aria-current={current ? "true" : undefined}
      // Most rows are not in the document, so the row states its place and the number of the rows.
      aria-posinset={number + 1}
      aria-setsize={count}
      {...{ [ITEM_ATTRIBUTE]: item, [ROW_ATTRIBUTE]: number }}
      className={cn(
        "flex cursor-default gap-3 px-3 py-1.5 text-sm leading-5",
        selected ? "bg-accent text-accent-foreground" : "hover:bg-muted/50",
        current && "shadow-[inset_3px_0_0_var(--timeline-playhead)]",
        current && !selected && "text-timeline-playhead",
      )}
    >
      <span
        className={cn(
          "w-(--subtitle-label-width) shrink-0 font-mono text-xs leading-5 whitespace-nowrap tabular-nums",
          !selected && !current && "text-muted-foreground",
        )}
      >
        {row.label}
      </span>
      <span className="min-w-0 flex-1 wrap-anywhere whitespace-pre-line">
        {row.text}
      </span>
    </div>
  );
});

/**
 * The button Show Current Subtitle, centred over the lower edge of the list. It is there only while
 * there is a current subtitle and the list does not follow it, so a click makes it go away.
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
 * A click selects a row and does not scroll. A scroll would put another row under the pointer
 * before the second click of a double click. The scroll to the current subtitle waits for the
 * pointer for the same reason (`subtitleFollow.ts`).
 */
export function SubtitleList({
  controller,
  listRef,
}: {
  controller: SubtitlesWindowController;
  listRef: RefObject<HTMLDivElement | null>;
}) {
  const { t, i18n } = useTranslation();
  const { store, viewport } = controller;
  const view = useSyncExternalStore(viewport.subscribe, viewport.getView);
  const selected = useStore(store, (state) => state.selected);
  const current = useStore(store, (state) => state.current);
  const follows = useStore(store, (state) => state.follows);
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
    const { videoName, rows, firstRow, firstItem } = group;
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
      items.push(
        <SubtitleRowItem
          key={row}
          id={rowId(row)}
          item={item}
          number={row}
          count={model.rowCount}
          row={rows[row - firstRow]}
          selected={row === selected}
          current={row === current}
        />,
      );
    }
    return (
      <div
        key={firstItem}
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
    if (row !== null) {
      controller.select(row);
    }
  };

  const handleDoubleClick = (event: MouseEvent) => {
    const row = rowOfEvent(event);
    if (row !== null) {
      controller.jump(row);
    }
  };

  const handleContextMenu = (event: MouseEvent) => {
    const row = rowOfEvent(event);
    if (row !== null) {
      event.preventDefault();
      controller.openMenu(row, event.clientX, event.clientY);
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
        onDoubleClick={handleDoubleClick}
        onContextMenu={handleContextMenu}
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
      {current !== null && !follows ? (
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
