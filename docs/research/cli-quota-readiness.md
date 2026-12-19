# CLI quota readiness

## Apollo decisions

- **X1.5:** Show observed quota and observation time in Agents and Usage, with readable labels in English and Vietnamese at 720 CSS px. Distinguish signed out, unknown, stale and a provider-reported limit. Display each applicable window or model group. A moving reset estimate is advisory. Quota observations do not change dispatch, grants or budgets.
- **O1.4:** Qualify a one-shot dev helper for Antigravity, then Codex after its local integration is qualified. Use documented read paths and a bounded subprocess lifetime. Verify normalized, redacted output with fixtures for unsupported versions, missing fields, multiple windows, signed-out responses and timeouts. The helper makes zero model calls.
- **S1 follow-on:** Defer reset notifications and continuation of authorized work. A later contract must define the durable wait state, wake and deduplication, and recheck Stop, authority, destination and budget before dispatch.
- **Decline scheduled early activation.** It consumes usage for a narrow potential timing gain. A longer limit can still block work after a short window resets, and eligible requests can use paid credits. [Codex credits](https://help.openai.com/en/articles/12642688-chatgpt-rate-card-for-plus-pro-and-business) · [Antigravity credits](https://antigravity.google/docs/cli/credits/)

## Provider evidence and qualification

| Provider | Supported read and Apollo behavior |
| --- | --- |
| Antigravity CLI | `agy usage --json` is documented for supported signed-in CLI versions and is unavailable with Gemini API-key auth. A local 1.6.1 probe reported zero turns and tokens. Show model-group windows independently. A moving timestamp or a rounded percentage does not establish that a window started or that a request is blocked. [Usage docs](https://antigravity.google/docs/cli/commands/usage/) |
| Codex CLI | `account/rateLimits/read` returned quota via local App Server stdio on 0.172.0 without starting a model turn. Qualify the installed version's response schema. Use the provider's ordinary-usage signal only where supported. A reset clock and percentage alone do not establish recovery. [App Server rate limits](https://learn.chatgpt.com/docs/app-server#6-rate-limits-chatgpt) |
| Claude Code | `claude auth status` documented and observed on 2.1.348 supplies sign-in status with no quota. In X1.5 show quota as unknown when no suitable observation exists. The documented status line receives subscription quota after an API response. X1.4a verifies the current CLI and bounded print-mode settlement at quota exhaustion. [CLI reference](https://code.claude.com/docs/en/cli-reference) · [Status line](https://code.claude.com/docs/en/statusline) |

The local probes establish feasibility on those versions. Requalify without persisting raw account output. Before shipping the Codex read, confirm Apollo's supported local integration and distribution model against OpenAI's authentication guidance. The App Server docs distinguish existing local or open-source use from commercial or hosted authentication. The MCP removal notice also describes App Server as experimental in its migration guidance. [Authentication guidance](https://learn.chatgpt.com/docs/app-server#auth-endpoints) · [MCP migration notice](https://learn.chatgpt.com/docs/mcp-server)
