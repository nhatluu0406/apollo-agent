// Home after setup. D1.2a.3 adds the goal composer, the scoped source picker and run summaries.
// Until then Home lists the read grants the owner gave in Welcome.

import { h, icon } from "../dom.js";
import { t } from "../i18n.js";
import { sourcesOf, store } from "../state.js";
import { errorNotice, loadingView, title } from "./common.js";

function lastPart(path) {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

export function homeView(actions) {
  if (store.projects === null) return loadingView(t("loading.generic"));
  return h(
    "div",
    { class: "page narrow", "data-state": "ready" },
    h("div", { class: "page-head" }, h("div", { class: "grow" }, title(t("home.title")), h("p", { class: "sub" }, t("home.sub")))),
    store.loadError
      ? errorNotice(store.loadError, { k: "load-error", actions: [h("button", { class: "btn sm", type: "button", "data-k": "load-retry", onclick: actions.reload }, t("action.retry"))] })
      : null,
    h(
      "section",
      { "aria-labelledby": "home-projects" },
      h("h2", { class: "h2", id: "home-projects" }, t("home.projects")),
      store.projects.map((project) => {
        const sources = sourcesOf(project.project_id);
        return h(
          "div",
          { class: "card mt-12", "data-project": project.project_id },
          h(
            "div",
            { class: "li" },
            icon("folder", "s"),
            h("span", { class: "stack grow" }, h("span", { class: "t ell" }, lastPart(project.scope_root)), h("span", { class: "xs faint wrap-any" }, project.scope_root)),
            h("span", { class: "small faint" }, sources.length === 1 ? t("home.note") : t("home.notes", { count: sources.length })),
            h("span", { class: "tag ok" }, icon("lock", "xs"), t("welcome.read_only")),
          ),
          sources.length
            ? h(
                "ul",
                { class: "clean list" },
                sources.map((source) =>
                  h(
                    "li",
                    { class: "li", "data-source": source.source_id },
                    icon("file", "s"),
                    h("span", { class: "grow ell" }, lastPart(source.path)),
                    h("span", { class: "xs faint" }, t("welcome.id", { id: source.source_id })),
                  ),
                ),
              )
            : null,
        );
      }),
    ),
  );
}
