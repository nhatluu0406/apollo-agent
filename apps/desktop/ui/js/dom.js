// DOM construction without HTML strings: text from the runner or the owner is always a text node.

const SVG = "http://www.w3.org/2000/svg";

/**
 * Create an element. `props` sets attributes, except `class`, `text` and `on*` handlers.
 * `false`, `null` and `undefined` props and children are skipped.
 */
export function h(tag, props = {}, ...children) {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(props ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (name === "class") element.className = value;
    else if (name === "text") element.textContent = value;
    // The page policy blocks style attributes; the style object goes through CSSOM, which it allows.
    else if (name === "style" && typeof value === "object") for (const [property, text] of Object.entries(value)) element.style.setProperty(property, String(text));
    else if (name.startsWith("on") && typeof value === "function") element.addEventListener(name.slice(2), value);
    else element.setAttribute(name, value === true ? "" : String(value));
  }
  append(element, children);
  return element;
}

export function append(element, children) {
  for (const child of children.flat(Infinity)) {
    if (child === null || child === undefined || child === false) continue;
    element.append(child instanceof Node ? child : String(child));
  }
  return element;
}

/** An icon from the sprite in index.html. Decorative: the adjacent text names the meaning. */
export function icon(name, size = "") {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", size ? `i ${size}` : "i");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  const use = document.createElementNS(SVG, "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

/** The Apollo mark: the sun rising over the horizon. `icons/render_icon.py` draws the app icon from it. */
export function mark(large = false) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", large ? "mark lg" : "mark");
  svg.setAttribute("viewBox", "0 0 32 32");
  svg.setAttribute("aria-hidden", "true");
  const parts = [
    ["rect", { width: "32", height: "32", rx: "9" }],
    ["path", { class: "horizon", d: "M6.5 22h19" }],
    ["path", { class: "sun", d: "M9.5 22a6.5 6.5 0 0 1 13 0z" }],
    ["path", { class: "ray", d: "M16 10.2v2.3M9.6 13l1.5 1.5M22.4 13l-1.5 1.5" }],
  ];
  for (const [tag, attrs] of parts) {
    const part = document.createElementNS(SVG, tag);
    for (const [name, value] of Object.entries(attrs)) part.setAttribute(name, value);
    svg.append(part);
  }
  return svg;
}

/** Announce a short status in the polite live region. */
export function announce(text) {
  const region = document.getElementById("announce");
  region.textContent = "";
  // A separate task makes screen readers read a repeated message again.
  setTimeout(() => {
    region.textContent = text;
  }, 30);
}
