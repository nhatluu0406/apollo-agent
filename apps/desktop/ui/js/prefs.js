// Presentation preferences. Theme and language persist in WebView2 local storage, which lives in
// the user data folder beneath the profile root (`data/webview/`, screen contract G9), so each
// profile keeps its own. Sidebar width lasts for the life of the window.

import { LANGUAGES, setLanguage } from "./i18n.js";

export const THEMES = ["system", "light", "dark"];
/** Stored values: `{v: 1, theme, lang}`. Anything else is ignored. */
const KEY = "apollo.prefs";
const PERSISTED = ["theme", "lang"];

const dark = matchMedia("(prefers-color-scheme: dark)");
const prefs = {
  theme: "system",
  lang: navigator.language?.toLowerCase().startsWith("vi") ? "vi" : "en",
  /** `null` follows the window width. */
  sidebarCollapsed: null,
};
const listeners = new Set();
/** `false` after local storage refused a write: the choice then lasts until the window closes. */
let saved = true;

function restore() {
  let stored = null;
  try {
    stored = JSON.parse(localStorage.getItem(KEY) ?? "null");
  } catch {
    // Unreadable or invalid: keep the defaults.
  }
  if (!stored || typeof stored !== "object" || stored.v !== 1) return;
  if (THEMES.includes(stored.theme)) prefs.theme = stored.theme;
  if (LANGUAGES.includes(stored.lang)) prefs.lang = stored.lang;
}

function persist() {
  try {
    localStorage.setItem(KEY, JSON.stringify({ v: 1, theme: prefs.theme, lang: prefs.lang }));
    saved = true;
  } catch {
    saved = false;
  }
}

export function pref(name) {
  return prefs[name];
}

export function setPref(name, value) {
  prefs[name] = value;
  if (PERSISTED.includes(name)) persist();
  apply();
  listeners.forEach((listener) => listener());
}

/** Whether the last theme or language change was stored for this profile. */
export function prefsSaved() {
  return saved;
}

export function onPrefChange(listener) {
  listeners.add(listener);
}

/** The theme actually shown: System follows Windows. */
export function shownTheme() {
  return prefs.theme === "dark" || (prefs.theme === "system" && dark.matches) ? "dark" : "light";
}

export function apply() {
  document.documentElement.dataset.theme = shownTheme();
  setLanguage(prefs.lang);
}

dark.addEventListener("change", () => {
  apply();
  listeners.forEach((listener) => listener());
});

restore();
