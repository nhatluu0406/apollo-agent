// Modal confirmation dialog. Focus moves into the dialog, stays there while it is open and returns
// to the opener when it closes by Escape, the scrim or a button (screen contract section 6).

import { h } from "./dom.js";

const FOCUSABLE = "button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex='-1'])";

/**
 * Show a dialog and resolve with the chosen action id, or `null` when dismissed.
 * `actions` is `[{id, label, kind, autofocus}]`. Focus starts on the `autofocus` action, else the last.
 * `restore` finds the element that should receive focus afterwards, because the view may have
 * re-rendered while the dialog was open.
 */
export function confirmDialog({ title, body, actions, restore }) {
  const layer = document.getElementById("layer");
  const opener = document.activeElement;
  return new Promise((resolve) => {
    const close = (choice) => {
      layer.replaceChildren();
      document.removeEventListener("keydown", onKey, true);
      const target = (restore && restore()) || (opener?.isConnected ? opener : null);
      target?.focus();
      resolve(choice);
    };
    const buttons = actions.map((action) =>
      h("button", { class: `btn ${action.kind ?? ""}`.trim(), type: "button", "data-k": `dialog-${action.id}`, onclick: () => close(action.id) }, action.label),
    );
    const dialog = h(
      "div",
      { class: "dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "dialog-title", "aria-describedby": "dialog-body" },
      h("h2", { id: "dialog-title" }, title),
      h("div", { class: "db", id: "dialog-body" }, (Array.isArray(body) ? body : [body]).map((text) => h("p", {}, text))),
      h("div", { class: "df" }, buttons),
    );
    const overlay = h("div", { class: "overlay", "data-state": "dialog" }, dialog);
    overlay.addEventListener("mousedown", (event) => {
      if (event.target === overlay) close(null);
    });
    const onKey = (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        close(null);
      } else if (event.key === "Tab") {
        const items = [...dialog.querySelectorAll(FOCUSABLE)];
        const first = items[0];
        const last = items[items.length - 1];
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first.focus();
        } else if (!dialog.contains(document.activeElement)) {
          event.preventDefault();
          first.focus();
        }
      }
    };
    document.addEventListener("keydown", onKey, true);
    layer.replaceChildren(overlay);
    const initial = actions.findIndex((action) => action.autofocus);
    buttons[initial >= 0 ? initial : buttons.length - 1].focus();
  });
}

export function dialogOpen() {
  return document.getElementById("layer").childElementCount > 0;
}
