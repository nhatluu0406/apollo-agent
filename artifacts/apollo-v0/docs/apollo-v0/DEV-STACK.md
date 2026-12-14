# Apollo v0 — development stack and GitHub repositories to reuse

Reuse proven open-source projects instead of writing them. Pin exact versions in `Cargo.lock` and `bun.lock`, and re-check licenses before each release. Versions move fast (ACP adapters especially), so the **"check"** column says what to verify before adopting.

## Backend (Rust core, CLI, Tauri shell)

| Need | Repository | Notes / check |
| --- | --- | --- |
| Desktop shell, sidecars, tray, auto-start, notifications | `tauri-apps/tauri`, `tauri-apps/plugins-workspace` | Use the official plugins: shell (sidecars), notification, autostart, single-instance, updater |
| Typed IPC Rust ↔ TypeScript | `specta-rs/tauri-specta` (+ `specta`) | Tauri 2 uses the 2.0 release-candidate line. Pin the RC you test. |
| Async runtime / HTTP + WebSocket API | `tokio-rs/tokio`, `tokio-rs/axum` | Loopback only, token auth middleware |
| SQLite | `rusqlite/rusqlite` (or `launchbadge/sqlx`) | WAL mode; migrations per module (`refinery` or `sqlx migrate`) |
| Full-text search | `quickwit-oss/tantivy` | Vietnamese accent folding via a custom tokenizer filter |
| Vector search (optional, at scale) | `asg017/sqlite-vec`, `Anush008/fastembed-rs` | Local embeddings. Enable above about 2 k topics. |
| Docker control for labs | `fussybeaver/bollard` | Docker Engine API over the Windows named pipe |
| File watching (external Wiki edits) | `notify-rs/notify` | Debounce with `notify-debouncer-full` |
| Git (Wiki repo, worktrees, merges) | `rust-lang/git2-rs` (libgit2) or `GitoxideLabs/gitoxide` | Worktrees per step; 3-way merge |
| Cron / time zones | `zslayton/cron` or `hexagon/croner-rust`, `chronotope/chrono-tz` | DST rules covered by tests with a fake clock |
| JSON Schema from Rust types | `GREsau/schemars`, `oxidecomputer/typify` | One contract source → TS types for workers and UI |
| MCP (Rust side, proxy for CLI agents) | `modelcontextprotocol/rust-sdk` (`rmcp`) | Official SDK. Stdio + streamable HTTP. |
| ACP (Rust side, optional) | `agentclientprotocol/agent-client-protocol` | The crate `agent-client-protocol` exists. Check the current org and repo. |
| Windows APIs (Credential Manager, Task Scheduler wake, keep-awake) | `microsoft/windows-rs` | `WakeToRun` task, `SetThreadExecutionState` |
| Logging / tracing | `tokio-rs/tracing` | JSON logs with redaction layer |

## Workers (TypeScript, compiled with Bun)

| Need | Repository | Notes / check |
| --- | --- | --- |
| Runtime and single-file exe | `oven-sh/bun` | `bun build --compile` → Tauri sidecar |
| MCP host | `modelcontextprotocol/typescript-sdk` | Official SDK |
| ACP client + adapters | `agentclientprotocol/typescript-sdk`, `agentclientprotocol/codex-acp`, `agentclientprotocol/claude-agent-acp` | Adapters moved from `zed-industries/*` to the `agentclientprotocol` org. Check license (one registry entry lists claude-agent-acp as proprietary) and the current version. |
| CLI agents themselves | `openai/codex`, `google-gemini/gemini-cli` | Gemini CLI supports ACP natively. Antigravity's CLI interface must be qualified separately. |
| LLM API client (DeepSeek, OpenAI-compatible) | `openai/openai-node` | Point `baseURL` at DeepSeek |
| Office read/write | `dolanmiu/docx`, `exceljs/exceljs`, `gitbrent/PptxGenJS`, `mwilliamson/mammoth.js` (docx→HTML) | Previews: docx via mammoth, xlsx via exceljs, pptx thumbnails via LibreOffice headless (optional) |
| PDF preview / text | `mozilla/pdf.js` | Render in the UI; extract text in doc-host |
| Hand-editing Office (optional add-on) | `ONLYOFFICE/DocumentServer` | Separate Docker container, AGPL kept in its own process |
| Speech-to-text (later) | `ggml-org/whisper.cpp` (+ `tazz4843/whisper-rs` if run from Rust) | Vietnamese accuracy test before choosing the model |
| Telegram / Discord gateway (later) | `grammyjs/grammY`, `discordjs/discord.js` | Gateway calls the same conversations API |

## Frontend (production React app)

| Need | Repository | Notes |
| --- | --- | --- |
| UI framework and build | `facebook/react`, `vitejs/vite`, `microsoft/TypeScript` | Port views from `design/apollo-v0` one screen at a time |
| Data fetching / routing / virtual lists | `TanStack/query`, `TanStack/router`, `TanStack/virtual` | Events from WebSocket update the query cache |
| Accessible primitives | `radix-ui/primitives` (optionally `shadcn-ui/ui` as copy-in components) | Style with the existing design tokens (`tokens.css`) |
| Command palette | `pacocoursey/cmdk` | Replaces the prototype palette |
| Markdown/code editor | `codemirror/dev` (CodeMirror 6) | Markdown with live preview, Vietnamese IME-safe |
| Rich Markdown (optional) | `Milkdown/milkdown` or `ueberdosis/tiptap` | Only if WYSIWYG is wanted |
| Markdown render | `remarkjs/react-markdown` + `rehype` plugins | Citations as custom nodes |
| Terminal view for labs | `xtermjs/xterm.js` | Read-only stream |
| Knowledge graph | `cosmosgl/graph` (GPU force layout, very large graphs), `jacomyal/sigma.js` + `graphology/graphology` (fallback) | Level-of-detail loading |
| Calendar | `fullcalendar/fullcalendar` (MIT core) or a custom grid with `date-fns` | Month/Week/Agenda + drag to reschedule |
| Charts | `airbnb/visx` or `recharts/recharts` | Usage charts |
| Drag and drop | `clauderic/dnd-kit` | Calendar and plan editing |
| Tests | `vitest-dev/vitest`, `microsoft/playwright`, `testing-library/react-testing-library` | Playwright drives WebView2-equivalent Chromium; real WebView2 checks are separate |

## Reference projects to study (not dependencies)

| Project | What to learn |
| --- | --- |
| `NousResearch/hermes-agent` | Cron sessions start fresh and can't create new cron jobs (anti-loop); MEMORY.md / USER.md memory; gateway setup for Telegram/Discord/Slack |
| `openclaw/openclaw` | Gateway as a background service (LaunchAgent/systemd), WebSocket protocol for channels, nodes and sessions; pnpm workspace layout |
| Andrej Karpathy's "LLM Wiki" gist | Ingest / query / lint loop, `index.md` + `log.md` conventions |
| Zed's ACP integration | How an editor brokers permission requests from agents |

## Repository tooling

- **Monorepo:** Cargo workspace + Bun workspace in one repo (`crates/`, `workers/`, `apps/desktop`, `apps/cli`, `contracts/`, `design/`, `docs/`, `skills/`).
- **CI (GitHub Actions, Windows runners):** `cargo fmt/clippy/test`, `bun test`, contract compatibility check, Playwright on the clickable design and the app, `tauri build` with signing on tags.
- **Quality:** `cargo-deny` (licenses and advisories), `cargo-nextest`, Renovate or Dependabot for pinned updates, `release-please` for changelogs.
- **Agent instructions in repo:** `AGENTS.md` (read by Codex, Gemini, Claude Code via import) and `skills/` (see [skills/README.md](../../skills/README.md)).
