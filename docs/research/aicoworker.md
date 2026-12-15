# AICoworker research decision

Reviewed 2026-12-15. This is a public-source comparison. Gemini's longer research report covers the ecosystem, proposed journeys and hands-on test designs. The hands-on tests remain unexecuted.

## Findings checked against primary sources

- AICoworker documents a Linux headless edition using systemd, a dedicated user and restart after failure or reboot. Gemini could not open the product site, and desktop installer size and dependencies alone cannot establish runtime ownership. Scheduling with the UI closed, sleep/wake behavior and restart recovery on Windows remain open questions. [Official product site](https://aicoworker.net/)
- The public Store lists skills, agents, plugins and apps. The vendor advertises package signing and human review. The public material inspected does not establish signature enforcement, revocation, sandboxing or the authority a package receives at runtime. [Product site](https://aicoworker.net/) · [Store catalog](https://store.aicoworker.net/)
- The App Store has an iPhone listing while the landing page says iPhone availability is coming soon. Record the listing as a distribution signal and keep successful server pairing and regional availability unverified. Mobile chat, messaging integrations and remote device operation have distinct trust boundaries. [App Store listing](https://apps.apple.com/us/app/aicoworker/id6843353363) · [Product site](https://aicoworker.net/)
- The main project identifies its license as PolyForm Perimeter 1.0.0. Use the product as a reference and add no AICoworker repository or package as an Apollo dependency. [Repository and license statement](https://github.com/Neurons-AI/aicoworker#license)

## Apollo follow-up

| Area | Verification worth carrying forward |
| --- | --- |
| Provider context and evidence | When qualifying a real provider, put a synthetic marker in an ungranted source and inspect the request at the provider boundary. Check that neither the marker nor the source enters the request. Keep sensitive request content out of routine activity logs. The current core slice can use its existing deterministic fixtures and evidence links. |
| Stop and one necessary decision | With a controlled long-running tool, exercise Stop and confirm further effects cease and the final run records any effects that already occurred. Exercise a missing-input handoff once and verify resumption follows the same durable run. Use the existing Core and desktop gates. |
| Scheduling and restart | Use a synthetic scheduled job and verify execution with the UI closed and the runner active. Treat sleep/wake, runner restart and OS startup as distinct acceptance cases. Compare AICoworker's Windows behavior in an isolated environment if an authorized hands-on evaluation is scheduled. |

Keep the current GUI-free comparison milestone. Remote relay, mobile access and marketplace distribution remain research topics. Public listings describe the intended surface; they give insufficient evidence for Apollo to adopt its implementation or change its delivery order.
