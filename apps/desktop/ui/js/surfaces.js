// Screens that wait for their service gates (D2.7). Each one reads a small view model from a
// source registered here. Production registers none, so these screens have no entry point there:
// the sidebar, the palette and the shortcuts skip them, and a direct link opens the unavailable
// view. A fixture scene registers sources from the test target. The models are view shapes,
// not wire DTOs, and each source belongs to the integration gate named in the screen contract.

export const surfaces = { sources: Object.create(null) };

export function surfaceOn(id) {
  return typeof surfaces.sources[id] === "function";
}

/** The current model of a screen, or `null` when no source exists. */
export function surfaceModel(id) {
  return surfaceOn(id) ? surfaces.sources[id]() : null;
}
