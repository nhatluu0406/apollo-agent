// Presentation preferences. D1.2a.2b owns persistence in WebView2 storage beneath the profile
// `webview/` root (screen contract G9). Until then they last for the life of the window.

import { setLanguage } from "./i18n.js";

export const THEMES = ["system", "light", "dark"];

const dark = matchMedia("(prefers-color-scheme: dark)");
const prefs = {
  theme: "system",
  lang: navigator.language?.toLowerCase().startsWith("vi") ? "vi" : "en",
  /** `null` follows the window width. */
  sidebarCollapsed: null,
};
const listeners = new Set();

export function pref(name) {
  return prefs[name];
}

export function setPref(name, value) {
  prefs[name] = value;
  apply();
  listeners.forEach((listener) => listener());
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
