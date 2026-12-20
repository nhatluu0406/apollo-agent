---
name: frontend
description: Build Apollo v1 Tauri/WebView2 screens using the delivered HTML as a UX reference and the qualified local API as the behavior source.
---

# Apollo frontend

Use [Claude's HTML](../../../artifacts/apollo-v0.0.0/design/apollo-v0/index.html) (the active baseline until D2.1 acceptance; the [v0.0.1 revision](../../../artifacts/apollo-v0.0.1/README.md) is the candidate), its [component map](../../../artifacts/apollo-v0.0.0/skills/apollo-frontend/references/components.md), and the [independent UX review](../../../docs/v0-design-review.md). Enable a screen after the corresponding CLI/service gate.

- Render service state through a typed native bridge. Keep policy and recovery in the runtime, and never pass the service credential to the WebView.
- Carry forward the shell, semantic tokens, shared decision and result components, exact links, and compact focus patterns when they support the reviewed workflow.
- Render Markdown with sanitization and scoped links. Verify service attach/version mismatch, direct entry, reload, Back, target-specific focus return, Light/Dark, compact widths and native WebView2 Telex/VNI. Record accepted screen behavior in `docs/` and implement the matching production routes in `apps/desktop/`.
