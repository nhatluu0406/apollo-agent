---
name: apollo-agent-adapter
description: Implement or fix an Apollo agent adapter in the TypeScript agent-host worker — CLI agents (Codex CLI, Gemini CLI, Antigravity, Claude Code) over ACP or stdio JSON, and API agents (DeepSeek, OpenAI-compatible). Covers detection, sign-in state, native skill discovery, permission brokering, streaming events, cancellation, usage/quota reporting, limit-message detection and the adapter self-test. Use this whenever the request mentions connecting a model or CLI, quota tracking per vendor, an agent hanging on a prompt, or "add support for a new agent".
---

# Apollo agent adapter

Adapters live in `workers/agent-host/src/adapters/<id>.ts` and implement one interface (see `docs/apollo-v0/ORCHESTRATION.md` §2). The core decides *what* runs; the adapter only knows *how* to talk to one agent.

```ts
interface Adapter {
  id: string;                                  // "cli:codex", "api:deepseek"
  detect(): Promise<Detection>;                // installed, version, signedIn, reason
  capabilities(): Capabilities;                // acp, streaming, images, maxContext, nativeSkillsDir
  nativeSkills(): Promise<SkillRef[]>;
  start(spec: RunSpec): AsyncIterable<AgentEvent>; // delta | tool_call | permission_request | file_edit | usage | limit | done | error
  cancel(runId: string): Promise<void>;
  usage(): Promise<UsageSnapshot | null>;
  selfTest(): Promise<SelfTestResult>;         // ≤10 s, fixture prompt, no real spend where possible
}
```

## Rules and the reasons behind them

- **Prefer ACP; fall back to the CLI's non-interactive JSON mode.** ACP gives structured permission requests and tool calls. Current adapters live in the `agentclientprotocol` GitHub org (codex-acp, claude-agent-acp), and Gemini CLI speaks ACP natively. Check each one's license and version before pinning (see `docs/apollo-v0/DEV-STACK.md`).
- **Never let a prompt hang.** Every `permission_request` becomes an `AgentEvent` that the core answers through its policy engine. If no answer arrives in 60 s, emit `error{code:"permission_timeout"}`. A hidden interactive prompt is the most common way agent orchestration silently stalls.
- **Run CLIs on the host, in the worktree the core gives you** (`spec.cwd`), never in the user's real folder. Untrusted execution goes through the `lab.exec` MCP tool, never by running shell in the adapter. CLI tokens never enter Docker.
- **Run-scoped skills and MCP.** Write injected skills and a generated MCP config into `spec.scratchDir`, and point the CLI at them with flags or env. Never modify `~/.codex`, `~/.claude` or `~/.gemini`. The user also uses these CLIs directly.
- **Usage after every turn.** Emit `usage{tokensIn, tokensOut, requests, costUsd?, window?}`. If the vendor exposes no numbers, count locally and mark `estimated:true`.
- **Detect limits from text, too.** Maintain a small table of known limit messages per vendor ("usage limit", "rate limit", "quota exceeded", reset time). Emit `limit{resetAt?}` so the orchestrator can wait or reassign instead of failing.
- **Cancellation is real.** `cancel()` sends the ACP cancel, or SIGINT then kill after 5 s, and still emits a final `done{cancelled:true}`.
- **Secrets:** read only from env vars the core passes at spawn. Redact them from every emitted string.

## Adding an adapter

1. Copy `adapters/_template.ts` and fill in `detect` (version command + auth check) and `capabilities`.
2. Implement `start` with a translator from vendor events to `AgentEvent`.
3. Add fixture transcripts under `workers/agent-host/fixtures/<id>/` and a replay test. Tests must not spend quota.
4. Add `selfTest`. The core runs it on start and marks the agent *Degraded* on failure.
5. Pin the tested CLI version range in `adapters/<id>.meta.json`.

## Done when

Replay tests pass, `selfTest` passes against the real CLI on a developer machine, cancellation and permission timeout are covered, and the Usage screen shows the adapter's window or balance.
