import { useSyncExternalStore } from "react";
import type { MessageKey } from "../../../shared/i18n/i18n";

const UI_FONT_KEY = "natsu.uiFont";
const UI_FONT_CHANGE_EVENT = "natsu:uifontchange";

export const UI_FONT_OPTIONS = [
  { value: "system", labelKey: "settings.appearance.uiFont.system" },
  { value: "sans", labelKey: "settings.appearance.uiFont.sans" },
  { value: "serif", labelKey: "settings.appearance.uiFont.serif" },
] as const satisfies ReadonlyArray<{ value: string; labelKey: MessageKey }>;

export type UiFont = (typeof UI_FONT_OPTIONS)[number]["value"];
export const DEFAULT_UI_FONT: UiFont = "system";

let unsavedFont: UiFont | undefined;

function normalizeUiFont(value: unknown): UiFont {
  return (
    UI_FONT_OPTIONS.find((option) => option.value === value)?.value ??
    DEFAULT_UI_FONT
  );
}

export function loadUiFont(): UiFont {
  if (unsavedFont) return unsavedFont;
  try {
    return normalizeUiFont(localStorage.getItem(UI_FONT_KEY));
  } catch {
    return DEFAULT_UI_FONT;
  }
}

function applyUiFont(font: UiFont) {
  const root = document.documentElement;
  if (font === DEFAULT_UI_FONT) {
    delete root.dataset.uiFont;
  } else {
    root.dataset.uiFont = font;
  }
}

export function saveUiFont(value: UiFont): UiFont {
  const font = normalizeUiFont(value);
  try {
    localStorage.setItem(UI_FONT_KEY, font);
    unsavedFont = undefined;
  } catch {
    unsavedFont = font;
  }
  applyUiFont(font);
  window.dispatchEvent(new Event(UI_FONT_CHANGE_EVENT));
  return font;
}

function refreshUiFontOnStorage(event: StorageEvent) {
  if (event.key !== UI_FONT_KEY && event.key !== null) return;
  unsavedFont = undefined;
  applyUiFont(loadUiFont());
  window.dispatchEvent(new Event(UI_FONT_CHANGE_EVENT));
}

export function initUiFont() {
  applyUiFont(loadUiFont());
  window.addEventListener("storage", refreshUiFontOnStorage);
}

function subscribeUiFont(onStoreChange: () => void) {
  window.addEventListener(UI_FONT_CHANGE_EVENT, onStoreChange);
  return () => window.removeEventListener(UI_FONT_CHANGE_EVENT, onStoreChange);
}

export function useUiFont(): UiFont {
  return useSyncExternalStore(
    subscribeUiFont,
    loadUiFont,
    () => DEFAULT_UI_FONT,
  );
}
