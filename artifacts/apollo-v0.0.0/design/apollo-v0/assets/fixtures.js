/* Apollo v0 design fixtures. Everything is synthetic. No provider, CLI, Docker or file system is contacted. */
(function () {
  "use strict";
  const agents = [
    { id: "manager", name: "Manager", av: "M", cls: "manager", role: "Plans, routes, decides and verifies", adapter: "api:deepseek", model: "deepseek-chat", note: "Planned default. Antigravity plans today's implementation work.",
      instructions: "Split goals into the fewest steps. Prefer agents with free quota. Decide inside the project; ask only for outside-project or impossible cases. Verify before reporting.",
      skills: { assigned: ["report-writer", "plan-dag"], auto: ["vi-summary", "excel-cleanup"], blocked: ["git-pr"] }, mcp: ["fs-readonly"], tier: "T2", concurrency: 2,
      budget: { type: "money", cap: 5, spent: 1.12 },
      memory: [{ id: "m1", text: "Linh prefers Vietnamese summaries with English technical terms kept.", src: "Conversation · 2 Dec" }, { id: "m2", text: "Codex 5-hour window usually runs out around 15:00 on weekdays; schedule heavy coding in the morning.", src: "Usage history" }] },
    { id: "coder", name: "Coder", av: "C", cls: "coder", role: "Code, tests and refactors in labs", adapter: "cli:codex", model: "Codex default",
      instructions: "Work only inside the lab. Run tests before reporting. Keep diffs small.", skills: { assigned: ["lighthouse-audit"], auto: ["git-pr"], blocked: [] }, mcp: ["github", "playwright"], tier: "T2", concurrency: 1,
      budget: { type: "quota", share: 80 }, memory: [{ id: "m3", text: "apollo-site uses pnpm and Vitest; run `pnpm test -- --run`.", src: "run_2041 · lab_site" }] },
    { id: "research", name: "Researcher", av: "R", cls: "research", role: "Reading, research, long documents", adapter: "cli:antigravity", model: "Gemini default",
      instructions: "Cite every fact with file and line. Summarise long documents once and reuse the summary.", skills: { assigned: ["source-cite"], auto: ["excel-cleanup", "vi-summary"], blocked: [] }, mcp: ["fs-readonly", "playwright"], tier: "T1", concurrency: 1,
      budget: { type: "quota", share: 100 }, memory: [{ id: "m4", text: "Menu prices in Lá Me files are in nghìn đồng (k).", src: "run_1988" }] },
    { id: "reviewer", name: "Reviewer", av: "V", cls: "review", role: "Code and document review", adapter: "cli:claude-code", model: "Claude default",
      instructions: "Review diffs and documents. Report blocking issues first.", skills: { assigned: [], auto: ["report-writer"], blocked: [] }, mcp: ["github"], tier: "T1", concurrency: 1,
      budget: { type: "quota", share: 100 }, memory: [] },
    { id: "writer", name: "Writer", av: "W", cls: "writer", role: "Reports and bilingual writing", adapter: "api:deepseek", model: "deepseek-chat",
      instructions: "Write clearly. Vietnamese by default for Lá Me, English for code projects.", skills: { assigned: ["vi-summary", "report-writer"], auto: ["docx-builder"], blocked: [] }, mcp: [], tier: "T2", concurrency: 2,
      budget: { type: "money", cap: 3, spent: 0.86 }, memory: [{ id: "m5", text: "Brand voice for Lá Me: thân thiện, xưng “quán”, gọi khách là “bạn”.", src: "Wiki · Thương hiệu Lá Me r2" }] }
  ];

  const adapters = [
    { id: "cli:codex", name: "Codex CLI", plan: "ChatGPT Plus · $20/mo", kind: "subscription", status: "ready", via: "stdio JSON (ACP adapter to qualify)", estimated: true,
      windows: [{ id: "5h", name: "5-hour window", used: 41, reset: 130 }, { id: "wk", name: "Weekly", used: 28, reset: 9000 }] },
    { id: "cli:antigravity", name: "Antigravity", plan: "Google AI Pro", kind: "subscription", status: "ready", via: "CLI (to qualify)", estimated: true,
      windows: [{ id: "5h", name: "5-hour window", used: 18, reset: 210 }] },
    { id: "cli:gemini", name: "Gemini CLI", plan: "Google AI Pro", kind: "subscription", status: "ready", via: "ACP", estimated: true, windows: [{ id: "day", name: "Daily requests", used: 9, reset: 870 }] },
    { id: "cli:claude-code", name: "Claude Code", plan: "Claude Pro", kind: "subscription", status: "signin", via: "ACP adapter", estimated: true, windows: [] },
    { id: "api:deepseek", name: "DeepSeek API", plan: "Prepaid balance", kind: "prepaid", status: "ready", via: "OpenAI-compatible API", estimated: false, balance: 8.42, month: 1.98 }
  ];

  const projects = [
    { id: "lame", name: "Cà phê Lá Me", kind: "Folder", path: "D:\\Work\\ca-phe-la-me", grant: "Read all · write reports/, site/ · labs allowed", color: "#1E8E5A" },
    { id: "site", name: "apollo-site", kind: "GitHub repo", path: "github.com/linhtran/apollo-site", grant: "Read all · write in labs only · push asks you", color: "#2F6FEB" },
    { id: "thesis", name: "Luận văn — Đô thị xanh", kind: "Folder", path: "D:\\Study\\luan-van", grant: "Read only", color: "#8B4BD8" }
  ];

  const docx = {
    title: "Thực đơn mùa đông 2026", blocks: [["h1", "Thực đơn mùa đông 2026 — Cà phê Lá Me"], ["p", "Áp dụng từ 01/12/2026 tại 3 chi nhánh. Giá tính theo nghìn đồng."], ["h2", "Cà phê"],
      ["table", [["Món", "Size M", "Size L"], ["Cà phê muối", "39", "45"], ["Bạc xỉu lá dứa", "42", "49"], ["Cold brew cam sả", "45", "52"]]], ["h2", "Trà & khác"],
      ["table", [["Món", "Size M", "Size L"], ["Trà ổi hồng", "39", "45"], ["Cacao nóng quế", "45", "52"]]], ["p", "Ghi chú: món mới đánh dấu ★ — Cold brew cam sả, Cacao nóng quế."]] };
  const xlsx = [["Tháng", "Lê Lợi", "Nguyễn Trãi", "Phan Xích Long", "Tổng (triệu đ)"], ["09/2026", "182", "146", "121", "449"], ["10/2026", "190", "151", "118", "459"], ["11/2026", "204", "149", "126", "479"], ["12/2026*", "96", "71", "60", "227"]];
  const pptx = [{ h: "Lá Me · Mùa đông 2026", p: "Kế hoạch ra mắt menu và landing page", dark: true }, { h: "3 món mới", p: "Cold brew cam sả · Cacao nóng quế · Trà ổi hồng" }, { h: "Mục tiêu tháng 12", p: "+8% doanh thu · 500 lượt đặt online" }];

  const files = {
    lame: [
      { path: "brief/menu-mua-dong.docx", type: "docx", size: "48 KB", rev: 2, by: "Linh", at: "Fri 11 Dec", content: docx },
      { path: "brief/brand-guide.md", type: "md", size: "3 KB", rev: 4, by: "Manager", at: "Sat 12 Dec", content: "# Brand guide — Cà phê Lá Me\n\n> Thân thiện, gần gũi, xưng “quán”, gọi khách là “bạn”.\n\n## Màu sắc\n- Nâu cà phê `#5A3A22`\n- Kem `#FBF7F1`\n- Lá dứa `#4F8A3C`\n\n## Giọng văn\n- Câu ngắn, chủ động.\n- Không dùng emoji trong tài liệu nội bộ.\n\n## Chi nhánh\n| Chi nhánh | Mở cửa |\n|---|---|\n| Lê Lợi | 6:30–22:30 |\n| Nguyễn Trãi | 6:30–22:00 |\n| Phan Xích Long | 7:00–22:00 |" },
      { path: "finance/doanh-thu-2026.xlsx", type: "xlsx", size: "22 KB", rev: 7, by: "Linh", at: "Mon 14 Dec", content: xlsx },
      { path: "brief/ke-hoach-ra-mat.pptx", type: "pptx", size: "1.2 MB", rev: 1, by: "Linh", at: "Thu 10 Dec", content: pptx },
      { path: "legal/hop-dong-thue.pdf", type: "pdf", size: "640 KB", rev: 1, by: "Linh", at: "Wed 2 Dec", content: ["HỢP ĐỒNG THUÊ MẶT BẰNG", "Bên A: Công ty TNHH Thảo Điền Land", "Bên B: Cà phê Lá Me", "Điều 1. Diện tích 140 m², thời hạn 5 năm từ 01/02/2027.", "Điều 2. Giá thuê 62 triệu đồng/tháng, điều chỉnh 5%/năm."] },
      { path: "reports/phan-hoi-thang-11.md", type: "md", size: "2 KB", rev: 1, by: "Writer", at: "Sun 13 Dec", content: "# Phản hồi khách hàng tháng 11\n\nĐiểm hài lòng **4,3/5** (+0,2). Khách khen không gian làm việc [1] và cà phê muối [2].\n\n## Cần xử lý\n- Thời gian chờ 7:00–8:30 ở Nguyễn Trãi.\n- Giá bánh ngọt bị chê cao." }
    ],
    site: [
      { path: "README.md", type: "md", size: "1 KB", rev: 12, by: "git", at: "a41c9e2", content: "# apollo-site\n\nMarketing site built with Astro.\n\n```\npnpm install\npnpm test -- --run\n```" },
      { path: "src/lib/price.ts", type: "code", size: "1 KB", rev: 5, by: "git", at: "a41c9e2", content: "export function formatPrice(vnd: number): string {\n  // 39000 -> \"39k\"\n  if (vnd >= 1000) return Math.round(vnd / 1000) + \"k\";\n  return String(vnd);\n}\n" },
      { path: "src/lib/price.test.ts", type: "code", size: "1 KB", rev: 3, by: "git", at: "a41c9e2", content: "import { formatPrice } from \"./price\";\nimport { test, expect } from \"vitest\";\n\ntest(\"rounds to nearest thousand\", () => {\n  expect(formatPrice(39500)).toBe(\"39,5k\");\n});\n" }
    ],
    thesis: [{ path: "chuong-2.md", type: "md", size: "34 KB", rev: 5, by: "Linh", at: "Tue 9 Dec", content: "# Chương 2 — Cơ sở lý thuyết\n\n2.1 Khái niệm đô thị xanh (Nguyễn, 2021).\n\n2.2 Hạ tầng xanh và thoát nước (Trần & Lê, 2023)." }]
  };

  const skills = [
    { id: "report-writer", name: "report-writer", source: "registry", scope: "Bundled", tier: "T0", caps: ["writing", "report"], desc: "Short reports: summary, findings with counts, recommendations. Every number cites its file.", uses: 41, success: 0.97 },
    { id: "vi-summary", name: "vi-summary", source: "registry", scope: "User", tier: "T0", caps: ["writing", "vietnamese"], desc: "Tóm tắt tiếng Việt ngắn gọn, giữ thuật ngữ tiếng Anh khi cần.", uses: 63, success: 0.98 },
    { id: "source-cite", name: "source-cite", source: "registry", scope: "Bundled", tier: "T0", caps: ["citations"], desc: "Cite file, revision and line for every fact.", uses: 88, success: 0.99 },
    { id: "plan-dag", name: "plan-dag", source: "registry", scope: "Bundled", tier: "T0", caps: ["planning"], desc: "Turn a goal into the smallest DAG of steps with agent, inputs, outputs and checks.", uses: 120, success: 0.95 },
    { id: "excel-cleanup", name: "excel-cleanup", source: "registry", scope: "User", tier: "T1", caps: ["spreadsheet"], desc: "Normalise headers, dates and number formats in xlsx/csv before analysis.", uses: 9, success: 1 },
    { id: "docx-builder", name: "docx-builder", source: "registry", scope: "Bundled", tier: "T2", caps: ["office", "docx"], desc: "Create or edit .docx files with styles, tables and tracked changes.", uses: 4, success: 0.75 },
    { id: "lighthouse-audit", name: "lighthouse-audit", source: "registry", scope: "Project · apollo-site", tier: "T2", caps: ["web", "testing"], desc: "Run Lighthouse in the lab and report performance, accessibility and SEO.", uses: 6, success: 1 },
    { id: "git-pr", name: "git-pr", source: "registry", scope: "Bundled", tier: "T3", caps: ["git", "remote"], desc: "Push a branch and open a pull request on the remote. Always asks you.", uses: 2, success: 1 },
    { id: "lame-voice", name: "lame-brand-voice", source: "registry", scope: "Project · Cà phê Lá Me", tier: "T0", caps: ["writing", "brand"], desc: "Giọng văn thân thiện của quán Lá Me, tên món và chi nhánh chuẩn.", uses: 17, success: 1 },
    { id: "codex-patch", name: "apply_patch", source: "native", adapter: "cli:codex", tier: "T2", caps: ["code", "edit"], desc: "Codex native file editing.", uses: 0 },
    { id: "codex-shell", name: "shell (sandboxed)", source: "native", adapter: "cli:codex", tier: "T2", caps: ["code", "shell"], desc: "Codex native command runner. Apollo runs it inside the lab.", uses: 0 },
    { id: "codex-agents", name: "AGENTS.md conventions", source: "native", adapter: "cli:codex", tier: "T0", caps: ["conventions"], desc: "Repository instructions read by Codex.", uses: 0 },
    { id: "agy-search", name: "web search", source: "native", adapter: "cli:antigravity", tier: "T1", caps: ["web", "research"], desc: "Antigravity native web search.", uses: 0 },
    { id: "gem-fetch", name: "web_fetch", source: "native", adapter: "cli:gemini", tier: "T1", caps: ["web"], desc: "Gemini CLI native page fetch.", uses: 0 },
    { id: "cc-docx", name: "docx / pdf skills", source: "native", adapter: "cli:claude-code", tier: "T2", caps: ["office", "docx"], desc: "Claude Code native document skills. Duplicates docx-builder, so docx-builder is hidden for this agent.", uses: 0 }
  ];

  const mcp = [
    { id: "fs-readonly", name: "Filesystem (read-only)", transport: "stdio · bundled", status: "ready", verified: "Today 08:02", tools: [["read_file", "read", "T1"], ["list_dir", "read", "T1"], ["search", "read", "T1"]] },
    { id: "github", name: "GitHub", transport: "remote · OAuth", status: "ready", verified: "Today 08:02", tools: [["list_issues", "read", "T1"], ["get_pr", "read", "T1"], ["create_pull_request", "write", "T3"], ["merge_pull_request", "write", "T3"]] },
    { id: "playwright", name: "Playwright", transport: "stdio · in lab", status: "ready", verified: "Yesterday", tools: [["navigate", "read", "T1"], ["screenshot", "read", "T1"], ["click", "write", "T2"]] },
    { id: "postgres", name: "Postgres (local)", transport: "stdio", status: "off", verified: "—", tools: [["query", "read", "T1"], ["execute", "write", "T3"]] }
  ];

  const labs = [
    { id: "lab_site", name: "apollo-site · fix-price-test", project: "site", image: "node:22-bookworm", source: "git clone github.com/linhtran/apollo-site@main", status: "idle", cpu: 0, ram: 0.4, ramMax: 4, net: "registry.npmjs.org, github.com", created: "Today 08:40", agent: "coder" },
    { id: "lab_old", name: "thesis · pdf-export", project: "thesis", image: "python:3.12-slim", source: "copy of D:\\Study\\luan-van", status: "stopped", cpu: 0, ram: 0, ramMax: 2, net: "none", created: "Tue 9 Dec", agent: "research" }
  ];

  const wiki = {
    lame: [
      { id: "brand", title: "Thương hiệu Lá Me", authored: "managed", rev: 2, by: "Manager", at: "Sat 12 Dec", body: "Lá Me có giọng văn thân thiện, xưng “quán”, gọi khách là “bạn” [1].\n\nMàu chủ đạo: nâu cà phê và kem [1].", sources: ["brief/brand-guide.md@r4#L3-L8"] },
      { id: "menu", title: "Thực đơn mùa đông", authored: "managed", rev: 3, by: "Researcher", at: "Fri 11 Dec", body: "Menu mùa đông có 5 món, 2 món mới là Cold brew cam sả và Cacao nóng quế [1].\n\nGiá size M từ 39k đến 45k [1].", sources: ["brief/menu-mua-dong.docx@r2"] },
      { id: "decisions", title: "Quyết định họp tuần", authored: "managed", rev: 4, by: "Manager", at: "Fri 11 Dec", body: "Khai trương Thảo Điền 01/03/2027 [1].\n\nNgân sách marketing 52 triệu [1].", sources: ["meetings/2026-w50.md@r1"], stale: true },
      { id: "glossary", title: "Thuật ngữ nội bộ", authored: "user", rev: 1, by: "Linh", at: "Tue 8 Dec", body: "“Khách làm việc”: khách ngồi trên 2 giờ.\n\n“Ca sáng”: 6:30–11:00.", sources: [] }
    ],
    site: [{ id: "stack", title: "Tech stack apollo-site", authored: "managed", rev: 2, by: "Coder", at: "Today 08:52", body: "Astro + pnpm, tests với Vitest [1].", sources: ["README.md@a41c9e2"] }],
    thesis: [{ id: "framework", title: "Khung đánh giá đô thị xanh", authored: "managed", rev: 1, by: "Researcher", at: "Tue 9 Dec", body: "Chỉ số mảng xanh theo WHO (2016) [1].", sources: ["chuong-2.md@r5"] }]
  };
  const audit = { at: "Mon 14 Dec · 08:00", fixed: 3, stale: 1, conflicts: 1, orphans: 0, items: [
    ["fixed", "Merged duplicate topic “Menu winter” into “Thực đơn mùa đông”", "menu"], ["fixed", "Updated 2 broken links after brief/ was renamed", "brand"], ["fixed", "Re-indexed 12 topics", null],
    ["stale", "Quyết định họp tuần cites meetings/2026-w50.md r1; source is now r2", "decisions"], ["conflict", "Glossary (your page) defines “khách làm việc” differently from the survey. Your text is kept.", "glossary"]] };

  const schedules = [
    { id: "sch_audit", name: "Weekly Wiki audit", cadence: "Mondays 08:00", next: "Mon 21 Dec · 08:00", agent: "manager", status: "active", last: "ok", project: "lame" },
    { id: "sch_digest", name: "Tin ngành F&B buổi sáng", cadence: "Weekdays 07:30", next: "Tue 15 Dec · 07:30", agent: "research", status: "active", last: "ok", project: "lame" },
    { id: "sch_quota", name: "Weekly usage report", cadence: "Sundays 20:00", next: "Sun 20 Dec · 20:00", agent: "writer", status: "paused", last: "ok", project: null }
  ];

  const spend = [ // last 14 days, USD by agent (manager, writer) + subscription runs count
    [0.05, 0.02], [0.08, 0.04], [0.02, 0.01], [0.11, 0.06], [0.07, 0.09], [0.03, 0.00], [0.01, 0.00], [0.09, 0.05], [0.12, 0.07], [0.06, 0.08], [0.10, 0.03], [0.14, 0.11], [0.04, 0.02], [0.08, 0.06]];

  /* Scripted journeys. Beats run one per tick; "wait" pauses; "decision" blocks until answered. */
  const journeys = {
    landing: {
      id: "task_3001", project: "lame", mode: "manager", title: "Landing page mùa đông cho Lá Me",
      prompt: "Làm landing page một trang cho menu mùa đông từ file menu-mua-dong.docx, test trong lab, rồi viết tóm tắt tiếng Việt cho mình.",
      attach: ["brief/menu-mua-dong.docx"],
      plan: [
        { id: "s1", title: "Extract menu and brand facts", agent: "research", deps: [] },
        { id: "s2", title: "Build landing page and run Lighthouse in a lab", agent: "coder", deps: ["s1"], lab: "lab_lame" },
        { id: "s3", title: "Review page and copy", agent: "reviewer", deps: ["s2"] },
        { id: "s4", title: "Write Vietnamese summary", agent: "writer", deps: ["s2", "s3"] }
      ],
      beats: [
        ["say", "manager", "Mình chia việc thành 4 bước. Researcher đọc menu và brand guide, Coder dựng trang trong lab và chạy Lighthouse, Reviewer kiểm tra, Writer viết tóm tắt. Ước tính ~$0.05 và ~6% quota 5 giờ của Codex."],
        ["plan"],
        ["skill", "research", "excel-cleanup", "Not needed", false],
        ["start", "s1"], ["progress", "s1", 40, "Reading menu-mua-dong.docx (5 items, 2 tables)"], ["progress", "s1", 80, "Cross-checking brand-guide.md r4"],
        ["art", "s1", { name: "menu-facts.md", type: "md", path: "reports/menu-facts.md" }], ["usage", "cli:antigravity", 2], ["done", "s1"],
        ["lab", "lab_lame", "starting"], ["start", "s2"], ["lab", "lab_lame", "running"], ["progress", "s2", 30, "Scaffolding site/ with HTML + CSS"], ["skill", "coder", "lighthouse-audit", "assigned skill", true],
        ["progress", "s2", 65, "Running Lighthouse: performance 96, accessibility 100"], ["art", "s2", { name: "index.html", type: "html", path: "site/index.html" }], ["art", "s2", { name: "lighthouse.json", type: "log", path: "site/lighthouse.json" }],
        ["usage", "cli:codex", 6], ["done", "s2"],
        ["receipt", "Reviewer (Claude Code) is not signed in. Review given to Writer, with the review checklist. No quota impact."], ["reassign", "s3", "writer"],
        ["start", "s3"], ["progress", "s3", 60, "Checking copy against brand voice and prices"], ["usage", "api:deepseek", 0.01], ["done", "s3"],
        ["start", "s4"], ["progress", "s4", 50, "Drafting summary"], ["art", "s4", { name: "tom-tat-landing.md", type: "md", path: "reports/tom-tat-landing.md" }], ["usage", "api:deepseek", 0.02], ["done", "s4"],
        ["wiki", "lame", "menu", "Thực đơn mùa đông r3 → r4: added landing page link and new-item flags"],
        ["result", "Xong. Landing page nằm ở site/index.html và đã chạy trong lab: Lighthouse performance 96, accessibility 100. Giá và tên món khớp với menu. Mình đã gửi phần review cho Writer vì Claude Code chưa đăng nhập.", [["Tests in lab", "pass", "Lighthouse ≥ 90 on all categories"], ["Prices match menu-mua-dong.docx r2", "pass", "10 of 10"], ["Brand voice review", "pass", "Writer (reassigned)"]], 0.05]
      ]
    },
    fix: {
      id: "task_3002", project: "site", mode: "direct", agent: "coder", title: "Fix failing price test",
      prompt: "!coder Fix the failing test in apollo-site and open a pull request.",
      plan: [{ id: "s1", title: "Reproduce, fix and test in lab", agent: "coder", deps: [], lab: "lab_site" }, { id: "s2", title: "Push branch and open pull request", agent: "coder", deps: ["s1"] }],
      beats: [
        ["plan"], ["lab", "lab_site", "running"], ["start", "s1"], ["progress", "s1", 30, "pnpm test: 1 failed (price.test.ts)"],
        ["progress", "s1", 70, "formatPrice: keep one decimal for non-round thousands"], ["art", "s1", { name: "price.ts.diff", type: "code", path: "src/lib/price.ts" }], ["art", "s1", { name: "test-report.txt", type: "log", path: "lab/test-report.txt" }],
        ["usage", "cli:codex", 4], ["done", "s1"],
        ["decision", { id: "dec_3002", title: "Push a branch to GitHub and open a pull request?", why: "Pushing to the remote is outside the lab and can't be undone silently, so the Manager asks you.",
          scope: "github.com/linhtran/apollo-site · branch fix/price-decimal · 1 file changed", options: [["push", "Push and open PR", "Creates branch fix/price-decimal and a draft PR with the test report.", true], ["promote", "Only apply the diff to my local copy", "No remote change."], ["skip", "Don't push", "Keep the fix in the lab."]] }],
        ["branch"]
      ],
      branches: {
        push: [["start", "s2"], ["progress", "s2", 60, "git push origin fix/price-decimal"], ["art", "s2", { name: "PR #48 (draft)", type: "html", path: "github.com/linhtran/apollo-site/pull/48" }], ["done", "s2"], ["result", "Test fixed and passing in the lab (12/12). Draft PR #48 is open with the test report attached.", [["pnpm test in lab", "pass", "12 of 12"], ["Diff size", "pass", "1 file, +3 −1"]], 0]],
        promote: [["skipstep", "s2"], ["result", "Test fixed and passing in the lab. The diff is applied to your local copy; nothing was pushed.", [["pnpm test in lab", "pass", "12 of 12"]], 0]],
        skip: [["skipstep", "s2"], ["result", "Test fixed in the lab. Nothing pushed or applied. Open the lab to review the diff.", [["pnpm test in lab", "pass", "12 of 12"]], 0]]
      }
    },
    quota: {
      id: "task_3003", project: "site", mode: "manager", title: "Add dark mode to apollo-site",
      prompt: "Thêm dark mode cho apollo-site, có test.",
      plan: [{ id: "s1", title: "Implement dark mode with tests", agent: "coder", deps: [], lab: "lab_site" }],
      beats: [
        ["plan"], ["waitquota", "s1", "Codex 5-hour window is at 100%. Resets in 2 h 10 min."],
        ["receipt", "Codex quota exhausted. Policy allows fallback: reassigned to Researcher on Antigravity (4% of its window). If you prefer to wait for Codex, stop and retry later."], ["reassign", "s1", "research"],
        ["lab", "lab_site", "running"], ["start", "s1"], ["progress", "s1", 50, "Adding prefers-color-scheme tokens"], ["usage", "cli:antigravity", 4], ["done", "s1"],
        ["result", "Dark mode added with 3 new tests (all passing in the lab). Done by Researcher because Codex was out of quota.", [["pnpm test in lab", "pass", "15 of 15"]], 0]
      ]
    },
    outside: {
      id: "task_3004", project: "lame", mode: "manager", title: "Đối chiếu tờ khai thuế",
      prompt: "Đối chiếu doanh thu 2026 với file D:\\Tài liệu\\Thuế 2025\\to-khai-q4.xlsx",
      plan: [{ id: "s1", title: "Compare revenue with the tax return", agent: "research", deps: [] }],
      beats: [
        ["plan"], ["decision", { id: "dec_3004", title: "Read a file outside Cà phê Lá Me?", why: "D:\\Tài liệu\\Thuế 2025 is not part of this project, so the Manager asks once.",
          scope: "Read D:\\Tài liệu\\Thuế 2025\\to-khai-q4.xlsx · this task only · read-only", options: [["allow", "Allow this one file, read-only", "The Researcher reads it once; the project grant does not change.", true], ["deny", "Don't read it", "The comparison uses project files only and states the limitation."]] }],
        ["branch"]
      ],
      branches: {
        allow: [["start", "s1"], ["progress", "s1", 60, "Comparing 4 quarters"], ["usage", "cli:antigravity", 1], ["done", "s1"], ["result", "Doanh thu khớp tờ khai Q4 trong phạm vi 0,4%. Chênh lệch nhỏ ở tháng 12 do số liệu tạm tính.", [["Totals match within 1%", "pass", "0.4%"]], 0]],
        deny: [["skipstep", "s1"], ["result", "Không đọc file ngoài dự án. Không thể đối chiếu; bạn có thể chép file vào finance/ rồi yêu cầu lại.", [], 0]]
      }
    },
    quick: { id: "task_3005", project: null, mode: "manager", title: "Quick question", prompt: "", plan: [{ id: "s1", title: "Answer", agent: "writer", deps: [] }],
      beats: [["start", "s1"], ["progress", "s1", 60, "Thinking"], ["usage", "api:deepseek", 0.001], ["done", "s1"], ["result", "This is a fixture answer from the Writer agent. In the real app the Manager routes a quick question to one agent without a visible plan.", [], 0.001]] }
  };

  const history = [
    { id: "task_2990", title: "Tóm tắt phản hồi khách tháng 11", project: "lame", status: "succeeded", agents: ["research", "writer"], at: "Sun 13 Dec · 16:20", cost: 0.03, result: "reports/phan-hoi-thang-11.md" },
    { id: "task_2985", title: "Tin ngành F&B buổi sáng", project: "lame", status: "succeeded", agents: ["research"], at: "Mon 14 Dec · 07:34", cost: 0, result: "Wiki · Tin ngành F&B r9", schedule: "sch_digest" },
    { id: "task_2978", title: "Dịch hợp đồng thuê sang tiếng Anh", project: "lame", status: "failed", agents: ["writer"], at: "Sat 12 Dec · 14:05", cost: 0.02, result: "Budget cap reached at page 9 of 12" },
    { id: "task_2970", title: "Kiểm tra Lighthouse apollo-site", project: "site", status: "succeeded", agents: ["coder"], at: "Fri 11 Dec · 10:12", cost: 0, result: "Performance 91" }
  ];

  window.APOLLO0 = { agents, adapters, projects, files, skills, mcp, labs, wiki, audit, schedules, spend, journeys, history, now: "Mon 14 Dec 2026 · 09:30" };
})();
