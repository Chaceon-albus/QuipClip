/**
 * The language that the Recognize Speech dialog prefers (ADR 085, "Recognize Speech…"). The
 * module has no React, DOM or store dependency, so the admission of the dialog can use it.
 */

import type { SupportedLanguage } from "@/i18n/types";
import type { SpeechLanguage } from "./types";

/**
 * The language that the dialog prefers: the stored value, or with no stored value Chinese when
 * the interface language is Chinese, and English otherwise.
 */
export function preferredSpeechLanguage(
  stored: SpeechLanguage | null,
  interfaceLanguage: SupportedLanguage,
): SpeechLanguage {
  if (stored !== null) {
    return stored;
  }
  return interfaceLanguage === "zh-CN" ? "zh" : "en";
}
