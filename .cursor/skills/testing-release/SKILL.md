---
name: testing-release
description: Plan or verify Apollo v1 deterministic tests, Windows integration gates, provider smoke, and stable release qualification.
---

# Apollo testing and release

Use the [planned gate and exact verifiers](../../../PLAN.md). Default to synthetic data, deterministic fixtures and fake clocks where timing matters.

- Keep fixture CI independent of live accounts. Exercise CLI and the real service, including transitions and observed side effects.
- Use failure injection around admission, durable events and publication. Verify both outcome and exact reopened evidence after restart.
- Qualify live provider smoke separately and record the adapter version and limits. Enable native screens after CLI/service acceptance and verify real WebView2.
- At release, verify the portable ZIP from a clean extraction, explicit profile-root resolution, data preservation during binary replacement, and backup/restore and rollback. Verify diagnostics and keep schedules paused during restore if included. The repo workflow owns the stable squash and tag.
