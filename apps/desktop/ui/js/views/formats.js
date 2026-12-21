// Settings › Documents: the formats the built-in viewer opens and the optional Office add-on. Each format shows
// whether it is ready, previewed only, or unavailable and why. The add-on is off unless the owner turns it on, and
// its control needs the action. Gate: F1.4 (screen contract 4.11).

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { surfaceModel, surfaceOn } from "../surfaces.js";
import { canAct, frame, perform } from "./kit.js";

const TONE = { ready: "ok", preview: "warn", unavailable: "off" };

export const formatsOn = () => surfaceOn("documentFormats");

export function formatsSection() {
  const model = surfaceModel("documentFormats");
  if (!model) return null;
  return frame(model, {
    isEmpty: () => !(model.formats ?? []).length,
    empty: h("p", { class: "faint", "data-state": "empty" }, t("sf.formats.empty")),
    ready: () =>
      h(
        "div",
        { class: "stack gap-16", "data-section": "documents" },
        h("ul", { class: "clean list card", "aria-label": t("settings.documents") }, model.formats.map((format) => h("li", { class: "li", "data-format": format.id }, icon("file", "s"), h("span", { class: "stack grow" }, h("span", { class: "t" }, format.label), h("span", { class: "xs faint" }, format.extensions.join(" · ")), format.reason ? h("span", { class: "xs faint", "data-k": `fmt-why-${format.id}` }, t(`sf.formats.reason.${format.reason}`)) : null), h("span", { class: `st ${TONE[format.state] ?? "off"}` }, t(`sf.formats.state.${format.state}`))))),
        h("section", { class: "card pad stack", "data-k": "fmt-addon" }, h("h2", { class: "h3" }, t("sf.formats.addon")), h("p", { class: "small faint" }, t("sf.formats.addon_body")), h("div", { class: "row wrap" }, h("span", { class: `st ${model.addon === "on" ? "ok" : "off"}`, "data-addon": model.addon }, t(`sf.formats.addon.${model.addon}`)), h("button", { class: "btn sm", type: "button", "data-k": "fmt-toggle", disabled: !canAct(model, "addon"), onclick: () => perform(model, "addon", { on: model.addon !== "on" }, t("sf.formats.saved")) }, t(model.addon === "on" ? "sf.formats.turn_off" : "sf.formats.turn_on")))),
        !canAct(model, "addon") ? h("p", { class: "hint", "data-k": "fmt-readonly" }, t("sf.readonly")) : null,
      ),
  });
}
