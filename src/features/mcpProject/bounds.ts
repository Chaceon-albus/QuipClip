/** The limits of the lists, the texts and the numbers of a result. */

import type { Rational } from "@/types/project";
import type { McpList, McpPageRequest } from "./types";

/** `value` with its two known fields only. */
export const copyRational = ({ n, d }: Rational): Rational => ({ n, d });

/** The part of `all` that `page` names. `toItem` gets the place in the whole list. */
export function pageOf<T, Item>(
  all: readonly T[],
  { offset, limit }: McpPageRequest,
  toItem: (value: T, index: number) => Item,
): McpList<Item> {
  return {
    total: all.length,
    items: all
      .slice(offset, offset + limit)
      .map((value, index) => toItem(value, offset + index)),
  };
}

/** The offset of the page after `page` of a list of `total` items, or null on the last page. */
export function nextOffsetOf(
  total: number,
  { offset, limit }: McpPageRequest,
): number | null {
  return offset + limit < total ? offset + limit : null;
}

/** The first `max` UTF-16 units of `text`. It does not divide a surrogate pair. */
export function boundedText(text: string, max: number): string {
  if (text.length <= max) {
    return text;
  }
  const last = text.charCodeAt(max - 1);
  return text.slice(0, last >= 0xd800 && last <= 0xdbff ? max - 1 : max);
}

/** `value` as a number, or null when a number cannot hold it exactly. */
export function safeNumber(value: bigint | null): number | null {
  const number = Number(value);
  return value !== null && Number.isSafeInteger(number) ? number : null;
}
