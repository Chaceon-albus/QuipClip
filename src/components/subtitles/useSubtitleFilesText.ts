import { useTranslation } from "react-i18next";
import { countOptions } from "@/i18n/countOptions";
import type { SubtitleFilesText } from "./subtitleFilesPresenter";

/** Gives the function that translates a text of `subtitleFilesPresenter.ts`. */
export function useSubtitleFilesText(): (text: SubtitleFilesText) => string {
  const { t, i18n } = useTranslation();
  // TypeScript does not know the keys that a presenter gives.
  const translate = t as (key: string, options?: object) => string;
  return ({ key, values }) =>
    translate(
      key,
      values === undefined ? undefined : countOptions(values, i18n.resolvedLanguage),
    );
}
