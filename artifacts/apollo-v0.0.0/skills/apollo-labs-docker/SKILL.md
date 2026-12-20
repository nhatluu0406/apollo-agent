---
name: apollo-labs-docker
description: Build Apollo labs — isolated sandboxes on Docker Desktop (WSL2) controlled through the Docker Engine API (bollard), git worktrees per step, the lab.exec MCP tool used by CLI agents, network allow lists, resource limits, logs/tests/preview artifacts, promote-diff, and the isolation qualification check. Use this whenever the request involves running code, tests or builds for a repo or small project, Docker, sandboxes, GitHub clones, or "run it safely".
---

# Apollo labs

Spec: `docs/apollo-v0/ORCHESTRATION.md` §7 and `docs/apollo-v0/SCENARIOS.md` §3, §10.

## Shape (why: CLI agents keep their logins on the host; untrusted code must not)

- The CLI agent runs **on the host**, with `cwd` = a git worktree under `%LOCALAPPDATA%\Apollo\profiles\<p>\labs\<lab>\wt-<step>`.
- Code execution (install, build, test, serve) runs **in the container** through the `lab.exec` tool, which Apollo exposes to the agent as an MCP tool via the Apollo MCP proxy. The worktree is synced into the lab volume (bind-mount the worktree folder only, read-write; nothing else from the host).
- No CLI tokens and no user secrets in the container. Only secrets explicitly granted to the lab, passed as env.

## Controls

- Image allow list (e.g. `node:22-bookworm`, `python:3.12-slim`), pre-pulled and with a warm pool of 1.
- Limits: CPU 2, RAM 4 GB, PIDs 512, wall clock 60 min by default.
- Network: deny by default, with an allow list (package registries + git remote) enforced by a proxy container on an internal network.
- Artifacts: logs (streamed), test reports (JUnit/JSON parsed), diffs, a preview URL on a random loopback port.
- **Promote** applies a reviewed diff to the project as file revisions (T2, the Manager decides). **Push** to a remote is T3 and always asks.

## Isolation qualification (runs on first use and after Docker updates)

From inside a probe container, try to: write outside the volume, read the host user profile, reach a non-allowed host, exceed limits. All must fail. If any succeeds, labs are disabled with the reason shown. The old prototype recorded exactly such a failure, so treat this check as a release gate.

## Done when

Clone → test → fix → passing report → promote works end to end. The qualification test passes on a clean Windows + Docker Desktop. Killing the core mid-run leaves no orphan containers (label every container with `apollo.lab=<id>` and reap on start).
