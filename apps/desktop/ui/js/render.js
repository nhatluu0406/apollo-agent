// The render loop hook and focus requests, shared by the views without importing app.js.

let renderer = () => {};
let pendingFocus = null;

export function setRenderer(render) {
  renderer = render;
}

export function rerender() {
  renderer();
}

/**
 * Move focus to the element with this `data-k` after the next render. `reveal` is the `data-k` of a
 * message that explains the focus: it scrolls into view too.
 */
export function focusAfterRender(key, reveal = null) {
  pendingFocus = { key, reveal };
}

/** The pending `{ key, reveal }`, or `null`. */
export function takeFocusRequest() {
  const request = pendingFocus;
  pendingFocus = null;
  return request;
}
