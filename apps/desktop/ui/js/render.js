// The render loop hook and focus requests, shared by the views without importing app.js.

let renderer = () => {};
let pendingFocus = null;

export function setRenderer(render) {
  renderer = render;
}

export function rerender() {
  renderer();
}

/** Move focus to the element with this `data-k` after the next render. */
export function focusAfterRender(key) {
  pendingFocus = key;
}

export function takeFocusRequest() {
  const key = pendingFocus;
  pendingFocus = null;
  return key;
}
