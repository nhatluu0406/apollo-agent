---
name: apollo-frontend
description: Build Apollo's production frontend (Tauri 2 + React + TypeScript) from the clickable reference in design/apollo-v0 — design tokens, shell (sidebar, top bar, palette), Chat with Cowork-style side panel, composer with ! @ / # triggers and voice, viewers/editors for Markdown and Office files, calendar, knowledge graph, i18n (English default, Vietnamese), Light/Dark, accessibility and performance. Use this whenever the request touches UI, screens, components, styling, i18n, the desktop app, or porting a screen from the HTML design, even if it only says "make the page look like the design".
---

# Apollo frontend

The HTML prototype in `design/apollo-v0/` is the **visual and behavioural spec**. Open `index.html` and `#/states` to see every screen and state. Port it screen by screen. Don't redesign while porting: changes go through `design/apollo-v0/DESIGN-REVIEW.md` first.

## Stack

React 18 + TypeScript + Vite, TanStack Query/Router/Virtual, Radix primitives, cmdk (palette), CodeMirror 6 (Markdown/code), react-markdown, xterm.js (lab logs), pdf.js, cosmos.gl (graph, sigma.js fallback), dnd-kit (calendar). Typed backend calls via tauri-specta bindings generated from Rust (see the `apollo-contracts` skill). Repository links: `docs/apollo-v0/DEV-STACK.md`.

## Rules (and why)

- **Tokens, not colours.** Copy `design/apollo-v0/assets/tokens.css` verbatim as the single theme source. Components use semantic variables only, so Light/Dark and future themes stay free.
- **Server state lives in TanStack Query**, fed by the event WebSocket (`?after=<seq>`); events patch the cache. No business logic in the renderer: policy, routing and quotas are decided by the core. The UI just shows them.
- **One component per pattern** (see `references/components.md` for the prototype → React map). Reuse the decision card, result block, plan block, meter, status pill and agent chip everywhere, which is what keeps Chat, Inbox and phone channels consistent.
- **Composer:** Enter sends, Shift+Enter adds a new line, and nothing sends while `isComposing` or `keyCode 229` (Vietnamese Telex/VNI). Keep the draft per conversation. Triggers: `!` agent, `@` file (adds an attachment chip), `/` skill, `#` workflow, as an ARIA listbox with arrow keys.
- **Accessibility:** every control has a name, focus is visible (2 px `--focus`), Esc closes overlays and returns focus to the opener, route changes focus the page title, Back restores focus to the control you left from. The graph has a list alternative. Respect reduced motion.
- **i18n:** English strings are keys. Vietnamese lives in `locales/vi.json`. User content is never translated. A CI check fails on missing keys (port the check from `verify-node.js`).
- **Responsive:** 720 / 1024 / 1180 / 1280 breakpoints exactly as in the prototype: sidebar auto-mini below 1180, side panel overlay below 1280, list/detail split below 1024.
- **Performance:** route-level code splitting, virtualized long lists, graph level-of-detail, no re-render of the whole tree on stream deltas (subscribe per run). Target ≤ 1.5 s to an interactive Home.
- **Simple mode:** elements marked technical (runs, events, ledgers, tiers) hide when `simple=on`.

## Porting a screen

1. Find the route in `docs/apollo-v0/SCREENS.md` and its view function in `design/apollo-v0/assets/views-*.js`.
2. Build components from `references/components.md`, wired to generated API types.
3. Recreate the screen's states from `#/states` (loading, empty, offline, error, not found).
4. Port the matching checks from `design/apollo-v0/verify.html` to Playwright: no horizontal overflow at four widths × two themes, accessible names, keyboard paths.

## Done when

Pixel-level parity with the prototype at 1280 Light/Dark (screenshot diff within tolerance), the Playwright checks pass, i18n coverage is 100 %, and the IME/WebView2 manual checks are recorded.
