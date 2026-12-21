// The Project control of the goal composer (screen contract 4.2): a select-only combobox whose
// closed and open states use the design's own tokens in both themes. A native `<select>` draws its
// list with the operating system, which shows a light list over the Dark theme.
//
// Pointer: press the button, then an option. Keyboard: Enter, Space or the arrows open it, the
// arrows and Home/End move, Enter or Space chooses, Escape closes and keeps the focus on the button.

import { h, icon } from "../dom.js";
import { rerender } from "../render.js";

/** Whether the list is open, and which option is active in it. It outlives a render. */
const menu = { open: false, active: 0, typed: "", typedAt: 0 };

export function pickerOpen() {
  return menu.open;
}

export function closePicker() {
  if (!menu.open) return;
  menu.open = false;
  rerender();
}

// A press outside the control closes the list. The press itself goes on to what it hit.
document.addEventListener(
  "pointerdown",
  (event) => {
    if (menu.open && !event.target.closest?.(".pick")) closePicker();
  },
  true,
);
// Another route never leaves a list open behind.
window.addEventListener("hashchange", () => {
  menu.open = false;
});

/** One name when the label and the ID are the same, else the label with its ID. */
export function projectText({ name, id }) {
  return name === id ? { name, id: null } : { name, id };
}

function open(index) {
  menu.open = true;
  menu.active = index;
  rerender();
}

/** Put the list above the button when it would run out of the window below. */
function place(list) {
  requestAnimationFrame(() => {
    if (!list.isConnected) return;
    list.classList.remove("up");
    const box = list.getBoundingClientRect();
    if (box.bottom > window.innerHeight - 8 && list.parentElement.getBoundingClientRect().top - box.height > 8) list.classList.add("up");
    const active = list.querySelector('[aria-selected="true"], .active');
    active?.scrollIntoView?.({ block: "nearest" });
  });
}

/**
 * `items` is `[{value, name, id}]`. `onChoose(value)` runs for a chosen option that differs from
 * `selected`. A disabled control stays closed.
 */
export function projectPicker({ items, selected, disabled, labelId, onChoose }) {
  const current = Math.max(0, items.findIndex((item) => item.value === selected));
  if (menu.active >= items.length) menu.active = current;
  const shown = projectText(items[current] ?? { name: "—", id: "—" });
  const isOpen = menu.open && !disabled;
  const optionId = (index) => `composer-project-opt-${index}`;

  const choose = (index) => {
    menu.open = false;
    const item = items[index];
    if (item && item.value !== selected) onChoose(item.value);
    rerender();
  };

  const onKey = (event) => {
    if (event.isComposing || event.ctrlKey || event.altKey || event.metaKey) return;
    const last = items.length - 1;
    const move = (index) => {
      event.preventDefault();
      menu.active = Math.min(last, Math.max(0, index));
      rerender();
    };
    if (!isOpen) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(event.key)) {
        event.preventDefault();
        open(event.key === "ArrowUp" ? last : current);
      }
      return;
    }
    switch (event.key) {
      case "Escape":
        // The list closes and nothing else reacts to this key.
        event.preventDefault();
        event.stopPropagation();
        menu.open = false;
        rerender();
        break;
      case "ArrowDown":
        move(menu.active + 1);
        break;
      case "ArrowUp":
        move(menu.active - 1);
        break;
      case "Home":
        move(0);
        break;
      case "End":
        move(last);
        break;
      case "Enter":
      case " ":
        event.preventDefault();
        choose(menu.active);
        break;
      case "Tab":
        // Focus leaves the control: the list closes without a choice.
        menu.open = false;
        rerender();
        break;
      default:
        if (event.key.length === 1) {
          // Typing jumps to the next name that starts with the typed text.
          const now = Date.now();
          menu.typed = now - menu.typedAt > 700 ? event.key.toLowerCase() : menu.typed + event.key.toLowerCase();
          menu.typedAt = now;
          const from = menu.typed.length === 1 ? menu.active + 1 : menu.active;
          const order = [...items.keys()].map((i) => (i + from) % items.length);
          const hit = order.find((i) => items[i].name.toLowerCase().startsWith(menu.typed));
          if (hit !== undefined) move(hit);
        }
    }
  };

  const list = h(
    "ul",
    { class: "pick-list", id: "composer-project-list", role: "listbox", "aria-labelledby": labelId, "data-open": "true" },
    items.map((item, index) => {
      const text = projectText(item);
      return h(
        "li",
        {
          class: `pick-opt${index === menu.active ? " active" : ""}`,
          id: optionId(index),
          role: "option",
          "aria-selected": String(item.value === selected),
          "data-k": `composer-project-opt-${item.value}`,
          "data-value": item.value,
          title: text.id ? `${text.name} (${text.id})` : text.name,
          // The press must not take the focus from the button.
          onpointerdown: (event) => event.preventDefault(),
          onmousedown: (event) => event.preventDefault(),
          onclick: () => choose(index),
          onpointermove: () => {
            if (menu.active !== index) {
              menu.active = index;
              list.querySelectorAll(".pick-opt").forEach((node, at) => node.classList.toggle("active", at === index));
              button.setAttribute("aria-activedescendant", optionId(index));
            }
          },
        },
        h("span", { class: "pick-name ell" }, text.name),
        text.id ? h("span", { class: "pick-id ell" }, text.id) : null,
        item.value === selected ? icon("check", "s") : null,
      );
    }),
  );

  const button = h(
    "button",
    {
      class: "pick-btn",
      type: "button",
      id: "composer-project",
      "data-k": "composer-project",
      role: "combobox",
      "aria-haspopup": "listbox",
      "aria-expanded": String(isOpen),
      "aria-controls": "composer-project-list",
      "aria-labelledby": `${labelId} composer-project-value`,
      "aria-activedescendant": isOpen ? optionId(menu.active) : false,
      disabled,
      onkeydown: onKey,
      onclick: () => (isOpen ? closePicker() : open(current)),
    },
    h("span", { class: "pick-value", id: "composer-project-value" }, h("span", { class: "pick-name ell" }, shown.name), shown.id ? h("span", { class: "pick-id ell" }, shown.id) : null),
    h("span", { class: `pick-chev${isOpen ? " open" : ""}`, "aria-hidden": "true" }, icon("chev-r", "xs")),
  );
  button.title = shown.id ? `${shown.name} (${shown.id})` : shown.name;

  const wrap = h("div", { class: `pick${isOpen ? " is-open" : ""}`, "data-pick": isOpen ? "open" : "closed" }, button, isOpen ? list : null);
  if (isOpen) place(list);
  return wrap;
}

export function projectItems(projects, nameOf) {
  return projects.map((project) => ({ value: project.project_id, name: nameOf(project) || project.project_id, id: project.project_id }));
}
