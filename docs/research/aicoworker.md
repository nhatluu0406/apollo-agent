# E1.2. AICoworker product and architecture evaluation

Reviewed 2026-12-19 from Gemini's second research draft and a coordinator check of public primary sources. This evaluation informs Apollo's roadmap. No installer, account, Windows journey or mobile pairing was exercised.

## Verified public evidence

| Area | Evidence | Limit |
| --- | --- | --- |
| Setup and delivery | The vendor documents a guided setup for locale, model connection and skill selection. It advertises installers for Windows, macOS and Linux. | The setup flow, footprint and Windows signing or background registration have no hands-on evidence here. |
| Daily use | The vendor shows Dashboard, Agents, Schedules, Skills and Usage views. It describes local and cloud model choice, context inspection and editable conversation history. | The screenshots show presentation. Permission enforcement, recovery, exact evidence reopening and outbound data handling require runtime evidence. |
| Linux headless | The vendor documents systemd operation, a dedicated account, restart after failure or reboot, and LAN and public relay access. | This establishes the documented Linux lifecycle. Windows behavior with the UI closed and remote transport guarantees remain unverified. |
| Marketplace and remote access | The vendor describes package signing and human review, remote access and device pairing. The landing page still uses coming-soon text for mobile. | Store listings and vendor descriptions do not establish signing enforcement, runtime grants, revocation, availability in a specific region or successful mobile pairing. |
| Source and license | The public repository exposes documentation, images and the license. Its README identifies PolyForm Perimeter 1.0.0. | Use public product behavior as a reference. No AICoworker code, artwork or packages are selected as Apollo dependencies. |

Sources: [Official product page](https://aicoworker.net/), [vendor repository and setup guide](https://github.com/Neurons-AI/aicoworker), [published license](https://github.com/Neurons-AI/aicoworker/blob/main/LICENSE).

The draft attributes OKDB indexing, deferred MCP discovery and Store installer details to individual releases. The coordinator could not independently verify those exact release entries from the cited sources. Those details and installer-size comparisons do not support any decision below. The app's internal storage, credential custody and installer behavior remain unverified.

## Apollo decisions

| Candidate | Decision and Apollo fit | Evidence needed before implementation or acceptance |
| --- | --- | --- |
| Grounded Wiki results | Adopt a verification case in existing W1.2. Show citations at the exact topic revision and state when available evidence is insufficient. | A synthetic query mixes supported, absent and revoked claims. Supported claims resolve to the exact allowed revisions. The rest are withheld or explicitly marked unverified. This is an Apollo acceptance case. |
| Deferred MCP discovery | Defer to a scoped Skills/MCP design. The user benefit is lower tool context and fewer irrelevant tools on each run. | Compare request context size using a synthetic catalog. Only tools allowed for the current run are discoverable or invokable. Record maintenance cost and isolate provider differences before adding a milestone. |
| Prospective context controls | Defer until a follow-up journey demonstrates user demand. A compact notice or optional context view could explain why a note is excluded and support an explicit next-run selection. | Confirm that a changed selection affects only the new attempt and leaves previous results and receipts reproducible. Compare against the existing source picker first. |
| External local model endpoint | Defer to the cloud and adapter follow-ons. A separately installed runtime could serve an offline use case with an explicit destination. | Demonstrate request and output parity using a synthetic endpoint, qualified readiness and Stop, and a clear indication of where data goes. Confirm a real offline use case before defining a package or provider slot. |
| Browser supervision | Defer until Labs has a bounded browser workflow and isolated profile. A visible active state, Stop and handoff are the ideas worth evaluating. | Demonstrate one synthetic journey on approved origins, scope visibility and Stop, without using a personal browser profile. |
| Remote or mobile decisions | Defer until S1 is qualified and a user need is established. Scope any later design to status and individual Inbox decisions first. | Qualify independent device identity, consent, revocation and lifecycle on synthetic runs. Verify that the transport exposes only intended data. |
| Marketplace and packaging | Defer declarative distribution until provenance, updates and grants have an owner. Decline self-patching, bundled runtimes for parity and unrestricted OS control for Apollo's current scope. | Require a concrete distribution demand and a fixture proving package identity, reviewable capabilities and revocation before design approval. |

Apollo already owns read scope, one necessary decision, Stop, exact evidence and runner-active scheduling through Core, Desktop and S1. If a product comparison is later needed, use a disposable standard-user Windows environment with synthetic files. Compare first-run steps, visible authority, Stop, reopening and results after UI closure. No external feature is required for v1.0.0.
