/* Apollo v0 — fixtures for the calendar, the "while you were away" catch-up, and the knowledge graph. Synthetic and deterministic. */
(function () {
  "use strict";
  const F = window.APOLLO0;
  // Week of Mon 14 Dec 2026. day: 0 = Mon … 6 = Sun; negative = previous week. Times are local (Asia/Ho_Chi_Minh).
  F.events = [
    { id: "ev_audit", title: "Weekly Wiki audit", kind: "recurring", schedule: "sch_audit", agent: "manager", day: 0, start: 8.0, dur: 0.5, status: "done", policy: "run_once", project: "lame", note: "Ran at 09:29 during catch-up (laptop was off at 08:00)" },
    ...[0, 1, 2, 3, 4].map((d) => ({ id: "ev_digest_" + d, title: "Tin ngành F&B buổi sáng", kind: "recurring", schedule: "sch_digest", agent: "research", day: d, start: 7.5, dur: 0.5, status: d === 0 ? "done" : "planned", policy: "run_once", project: "lame", note: d === 0 ? "Covered Sat–Mon in one digest (catch-up)" : "" })),
    { id: "ev_quota", title: "Weekly usage report", kind: "recurring", schedule: "sch_quota", agent: "writer", day: 6, start: 20, dur: 0.5, status: "paused", policy: "skip", project: null },
    { id: "ev_deps", title: "Upgrade apollo-site dependencies in a lab", kind: "dated", agent: "coder", day: 2, start: 9.5, dur: 1.5, status: "planned", policy: "run_once", project: "site", estimate: "~8% Codex window", note: "Placed in the morning: Codex window resets at 11:40" },
    { id: "ev_comp", title: "Research 3 competitors in Thảo Điền", kind: "dated", agent: "research", day: 3, start: 14, dur: 1, status: "planned", policy: "ask", project: "lame", estimate: "~5% Antigravity window" },
    { id: "ev_report", title: "Draft weekly report for the team", kind: "dated", agent: "writer", day: 4, start: 17, dur: 1, status: "planned", policy: "run_once", project: "lame", due: "Fri 18 Dec · 18:00", estimate: "~$0.02" },
    { id: "ev_review", title: "Review landing page copy", kind: "dated", agent: "reviewer", day: 1, start: 15, dur: 0.75, status: "blocked", policy: "ask", project: "lame", note: "Reviewer not signed in — Manager will reassign to Writer at start time" },
    { id: "ev_price", title: "Daily coffee price log", kind: "recurring", agent: "research", day: 0, start: 9, dur: 0.25, status: "overdue", policy: "run_all", project: "lame", note: "Sat, Sun, Mon missed — needs your OK to replay 3 occurrences" },
    { id: "ev_menu", title: "Update Wiki: winter menu prices", kind: "dated", agent: "manager", day: 5, start: 10, dur: 0.5, status: "planned", policy: "run_once", project: "lame" },
    { id: "ev_backup", title: "Nightly backup (system)", kind: "system", agent: null, day: 1, start: 21.5, dur: 0.25, status: "planned", policy: "run_once", project: null }
  ];
  F.quotaMarks = [{ day: 0, time: 11.67, label: "Codex window resets", adapter: "cli:codex" }, { day: 0, time: 13.0, label: "Antigravity resets", adapter: "cli:antigravity" }, { day: 2, time: 11.67, label: "Codex resets", adapter: "cli:codex" }];

  F.away = {
    from: "Fri 11 Dec · 18:40", to: "Mon 14 Dec · 09:28", duration: "2 d 14 h",
    items: [
      { id: "aw1", kind: "ran", title: "Weekly Wiki audit", detail: "Ran once at 09:29 (run_once) · 3 fixes, 1 stale source", href: "#/knowledge/lame?tab=audit" },
      { id: "aw2", kind: "ran", title: "Tin ngành F&B buổi sáng", detail: "Sat, Sun and Mon combined into one digest (run_once) · Wiki r9 → r10", href: "#/knowledge/lame/menu" },
      { id: "aw3", kind: "skipped", title: "Morning greeting", detail: "Skipped by policy: past its 2 h grace window" },
      { id: "aw4", kind: "overdue", title: "Draft weekly report for the team", detail: "Was due Sun 20:00 · the Manager can still produce it now (~$0.02)", actions: [["run", "Run now"], ["resched", "Reschedule"], ["skip", "Skip"]] },
      { id: "aw5", kind: "ask", title: "Daily coffee price log", detail: "Policy run_all: replay Sat, Sun, Mon as 3 dated records (~$0.02, ~3% Antigravity)", actions: [["run", "Replay 3"], ["once", "Run once"], ["skip", "Skip"]] },
      { id: "aw6", kind: "resumed", title: "Tóm tắt chương 2 luận văn", detail: "Interrupted Fri 18:39 at step 3 of 5 · resumed from checkpoint", href: "#/activity" }
    ]
  };

  /* Knowledge graph: deterministic synthetic graph around the Lá Me project. */
  let seed = 7; const rnd = () => { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646; };
  const areas = [["menu", "Menu"], ["brand", "Brand"], ["finance", "Finance"], ["branches", "Branches"], ["decisions", "Decisions"], ["customers", "Customers"], ["marketing", "Marketing"], ["ops", "Operations"]];
  const titles = {
    menu: ["Thực đơn mùa đông", "Cà phê muối", "Bạc xỉu lá dứa", "Cold brew cam sả", "Cacao nóng quế", "Trà ổi hồng", "Giá size M/L", "Bánh ngọt", "Món theo mùa", "Công thức cold brew"],
    brand: ["Thương hiệu Lá Me", "Giọng văn quán", "Màu sắc thương hiệu", "Logo & bao bì", "Landing page mùa đông", "Ảnh món"],
    finance: ["Doanh thu 2026", "Chi phí mặt bằng", "Ngân sách marketing", "Biên lợi nhuận", "Tờ khai thuế Q4", "Dòng tiền tháng 12"],
    branches: ["Lê Lợi", "Nguyễn Trãi", "Phan Xích Long", "Thảo Điền (sắp mở)", "Giờ mở cửa", "Bãi giữ xe"],
    decisions: ["Quyết định họp tuần", "Khai trương Thảo Điền 01/03", "Ngân sách 52 triệu", "Thử khu yên tĩnh", "Chọn nhà thầu"],
    customers: ["Khách thích không gian làm việc", "Phản hồi tháng 11", "Phản hồi tháng 10", "Thời gian chờ giờ cao điểm", "Khách mang đi", "Điểm hài lòng"],
    marketing: ["Chiến dịch mùa đông", "Mạng xã hội", "Đặt hàng online", "Khuyến mãi combo", "Đối thủ Thảo Điền"],
    ops: ["Ca sáng", "Nhân sự pha chế", "Nhà cung cấp hạt", "Thiết bị pha chế", "Vệ sinh an toàn", "Thuật ngữ nội bộ"]
  };
  const nodes = [], edges = [];
  areas.forEach(([a, label], ai) => titles[a].forEach((t, i) => {
    nodes.push({ id: `t_${a}_${i}`, label: t, type: "topic", area: a, areaLabel: label, imp: i === 0 ? 3 : 1 + Math.floor(rnd() * 2), day: Math.floor(rnd() * 110) + (i === 0 ? 0 : 5), status: rnd() < 0.08 ? "stale" : rnd() < 0.04 ? "disputed" : "ok", authored: rnd() < 0.15 ? "user" : "managed" });
    if (i > 0) edges.push([`t_${a}_${i}`, `t_${a}_0`, "link"]);
    if (i > 1 && rnd() < 0.5) edges.push([`t_${a}_${i}`, `t_${a}_${1 + Math.floor(rnd() * (i - 1))}`, "link"]);
  }));
  const cross = [["t_menu_0", "t_brand_4"], ["t_brand_4", "t_marketing_0"], ["t_finance_2", "t_decisions_2"], ["t_decisions_1", "t_branches_3"], ["t_customers_0", "t_decisions_3"], ["t_customers_3", "t_branches_1"], ["t_ops_1", "t_customers_3"], ["t_menu_6", "t_finance_0"], ["t_marketing_4", "t_branches_3"], ["t_finance_4", "t_finance_0"], ["t_brand_1", "t_ops_5"], ["t_menu_9", "t_ops_2"], ["t_marketing_2", "t_customers_4"], ["t_decisions_4", "t_branches_3"], ["t_customers_1", "t_customers_0"]];
  cross.forEach(([a, b]) => edges.push([a, b, "link"]));
  edges.push(["t_customers_0", "t_customers_2", "contradicts"], ["t_finance_4", "t_finance_0", "contradicts"]);
  const srcs = ["menu-mua-dong.docx", "brand-guide.md", "doanh-thu-2026.xlsx", "ke-hoach-ra-mat.pptx", "hop-dong-thue.pdf", "phan-hoi-thang-11.md", "khao-sat-goc.csv", "bien-ban-w49.md", "bien-ban-w50.md", "google-reviews-11.md", "bao-gia-q4/", "site/index.html"];
  srcs.forEach((s, i) => { nodes.push({ id: "s_" + i, label: s, type: "source", area: null, imp: 1, day: Math.floor(rnd() * 100), status: i === 7 ? "stale" : "ok" });
    const ts = nodes.filter((n) => n.type === "topic"); for (let k = 0; k < 2 + Math.floor(rnd() * 3); k++) edges.push(["s_" + i, ts[Math.floor(rnd() * ts.length)].id, "cites"]); });
  F.agents.forEach((a) => { nodes.push({ id: "a_" + a.id, label: a.name, type: "agent", agent: a.id, area: null, imp: 2, day: 0, status: "ok" });
    const ts = nodes.filter((n) => n.type === "topic"); for (let k = 0; k < (a.id === "manager" ? 9 : 4); k++) edges.push(["a_" + a.id, ts[Math.floor(rnd() * ts.length)].id, "updated"]); });
  nodes.find((n) => n.id === "t_customers_2").status = "disputed"; nodes.find((n) => n.id === "t_decisions_0").status = "stale";
  F.graph = { areas, nodes, edges, days: 120 };
})();
