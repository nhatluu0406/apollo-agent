/* Apollo v0.0.1 — fixtures added by the D2.1 workspace and document revision. Synthetic and deterministic.
   Source-folder and metadata conventions follow a read-only look at a local Markdown wiki: one folder per source type,
   front matter with source URL, pin and summary, and an index block maintained by the tool. No content was copied. */
(function () {
  "use strict";
  const F = window.APOLLO0;

  /* ---------- Workspace (FD1.1) ---------- */
  F.workspace = { root: "E:\\Apollo\\data\\workspace", kind: "portable", portableDefault: "<Apollo folder>\\data\\workspace", picked: "D:\\Documents\\Apollo workspace", size: "38 MB", docs: 31, backup: "Sun 20 Dec · 21:00", backups: 7,
    layout: [["files/wiki/", "Personal Wiki · your linked research and reference notes"], ["files/digest/", "Dated digests you asked for"], ["files/projects/<project>/reports/", "Checked reports from runs, under their project"], ["files/projects/<project>/documents/", "Project documents you keep in Apollo"], ["knowledge/", "Shared Knowledge · readable by eligible agents within each run's scope"]] };

  /* ---------- Collections in Files ---------- */
  F.collections = { wiki: { name: "Wiki", kind: "personal_files", path: "files/wiki/" }, digest: { name: "Digest", kind: "personal_files", path: "files/digest/" } };

  /* Project file zones: reports/ and documents/ live in the workspace; other paths come from the linked source folder. */
  F.projects.forEach((p) => { p.ws = "files/projects/" + p.id + "/"; });
  F.projects[0].grant = "Read all · labs allowed"; F.projects[0].source = "D:\\Work\\ca-phe-la-me";
  F.projects[1].source = "github.com/linhtran/apollo-site"; F.projects[2].source = "D:\\Study\\luan-van";

  const lame = F.files.lame;
  const fb = lame.find((x) => x.path === "reports/phan-hoi-thang-11.md");
  fb.origin = { task: "task_2975", title: "Tổng hợp phản hồi khách tháng 11", at: "Sun 13 Dec · 18:20" };
  lame.push(
    { path: "reports/so-sanh-gia-q4.md", type: "md", size: "2 KB", rev: 2, by: "Writer", at: "Fri 18 Dec", origin: { task: "task_2981", title: "So sánh giá Q4 với thực đơn mùa đông", at: "Fri 18 Dec · 16:40" },
      cites: [{ c: "lame", p: "finance/doanh-thu-2026.xlsx", rev: 7, span: "11/2026" }, { c: "lame", p: "brief/menu-mua-dong.docx", rev: 2, span: "Cold brew cam sả" }],
      content: "# So sánh giá Q4 với thực đơn mùa đông\n\nDoanh thu tháng 11 tăng ở cả ba chi nhánh, Lê Lợi dẫn đầu [1].\n\n- Giá size M mới nằm trong khoảng 39k–45k, size L 45k–52k [2].\n- Món mới **Cold brew cam sả** có giá cao nhất trong nhóm cà phê [2].\n\n## Đề xuất\n\nGiữ giá size M, theo dõi tỉ lệ chọn size L trong 2 tuần đầu." },
    { path: "documents/ke-hoach-khai-truong.md", type: "md", size: "2 KB", rev: 3, by: "Linh", at: "Thu 17 Dec", content: "# Kế hoạch khai trương Thảo Điền\n\n- Ngày dự kiến: 01/03/2027\n- Ngân sách marketing: 40 triệu\n- Việc cần làm: hoàn thiện menu, tuyển 6 nhân viên, chạy thử 2 tuần." }
  );
  F.files.site.push({ path: "reports/release-notes-12.md", type: "md", size: "1 KB", rev: 1, by: "Writer", at: "Wed 16 Dec", origin: { task: "task_2969", title: "Release notes for December", at: "Wed 16 Dec · 11:05" }, cites: [{ c: "site", p: "README.md", rev: 12, span: "Astro" }], content: "# Release notes · December\n\n- Price formatting keeps one decimal for non-round thousands.\n- Site builds with Astro and pnpm [1]." });
  F.files.thesis.push({ path: "reports/tong-quan-chuong-2.md", type: "md", size: "3 KB", rev: 1, by: "Researcher", at: "Tue 15 Dec", origin: { task: "task_2960", title: "Tóm tắt chương 2", at: "Tue 15 Dec · 21:10" }, cites: [{ c: "thesis", p: "chuong-2.md", rev: 5, span: "Khái niệm đô thị xanh" }], content: "# Tổng quan chương 2\n\nChương 2 định nghĩa đô thị xanh và đề xuất bộ chỉ số mảng xanh [1]." });

  /* Earlier revisions kept for exact-revision views (FD1 revision history). */
  F.fileHistory = {
    "lame/brief/brand-guide.md": [{ rev: 3, by: "Linh", at: "Thu 10 Dec", content: "# Brand guide — Cà phê Lá Me\n\n> Thân thiện, xưng “quán”.\n\n## Màu\n\nXanh lá me và kem." }],
    "lame/reports/so-sanh-gia-q4.md": [{ rev: 1, by: "Writer", at: "Fri 18 Dec", content: "# So sánh giá Q4\n\nBản nháp đầu: chưa có số liệu tháng 11." }]
  };

  /* ---------- Personal Wiki (K1) ---------- */
  F.files.wiki = [
    { path: "00-index.md", type: "md", size: "1 KB", rev: 9, by: "Apollo", at: "Sat 19 Dec", kind: "index", sections: [["Giới thiệu", "user"], ["Theo nguồn", "agent"]],
      content: "# Wiki — mục lục\n\nGhi chú nghiên cứu và tham khảo của mình. Báo cáo dự án nằm trong từng dự án và được liên kết từ đây.\n\n## Theo nguồn\n\n| Nguồn | Số bài |\n|---|---|\n| arxiv | 1 |\n| github | 1 |\n| wikipedia | 1 |\n| ghi chú | 1 |" },
    { path: "wikipedia/ca-phe-u-lanh.md", type: "md", size: "3 KB", rev: 3, by: "Researcher", at: "Fri 18 Dec", meta: { source: "wikipedia", url: "https://vi.wikipedia.org/wiki/Cold_brew", pin: "oldid 71834402", captured: "Thu 17 Dec · 10:12", summary: "Cà phê ủ lạnh dùng nước nguội trong 12–24 giờ, vị ít chua hơn." },
      sections: [["Ý chính", "agent"], ["Ghi chú của mình", "user"]],
      content: "# Cà phê ủ lạnh (cold brew)\n\n> Ủ bột cà phê trong nước nguội 12–24 giờ cho vị ít chua và ngọt hậu.\n\n## Ý chính\n\n- Tỉ lệ phổ biến 1:8 đến 1:10 [1].\n- Giữ lạnh được 7–10 ngày khi lọc kỹ [1].\n\n## Ghi chú của mình\n\nQuán đang bán **Cold brew cam sả**; xem [báo cáo so sánh giá Q4](files:lame/reports/so-sanh-gia-q4.md) và [bài gốc](https://vi.wikipedia.org/wiki/Cold_brew).",
      cites: [{ c: "wiki", p: "wikipedia/ca-phe-u-lanh.md", rev: 3, span: "1:8 đến 1:10", ext: "oldid 71834402" }], links: ["lame/reports/so-sanh-gia-q4.md", "notes/y-tuong-menu-tet.md"] },
    { path: "arxiv/mo-hinh-the-gioi-thich-ung.md", type: "md", size: "4 KB", rev: 2, by: "Researcher", at: "Wed 16 Dec", meta: { source: "arxiv", url: "https://arxiv.org/abs/2611.04217", pin: "v2", captured: "Wed 16 Dec · 08:40", summary: "Mô hình thế giới tự hiệu chỉnh sau mỗi bước, dùng chuyển trạng thái mới làm tín hiệu tự giám sát." },
      sections: [["Ý chính", "agent"], ["Phương pháp", "agent"], ["Câu hỏi của mình", "user"]],
      content: "# Mô hình thế giới thích ứng tại thời điểm chạy\n\n> Mỗi chuyển trạng thái mới được dùng để hiệu chỉnh mô hình trước lần lập kế hoạch kế tiếp.\n\n## Ý chính\n\n- Một bước gradient mỗi lần lập lại kế hoạch đã cải thiện rõ.\n- Chỉ cập nhật lớp cuối của bộ mã hoá.\n\n## Phương pháp\n\nVòng lặp: lập kế hoạch, hành động, quan sát, hiệu chỉnh.\n\n## Câu hỏi của mình\n\nCó áp dụng được cho dự báo nhu cầu theo giờ ở quán không?", links: ["notes/y-tuong-menu-tet.md"] },
    { path: "github/local-first-sync.md", type: "md", size: "2 KB", rev: 1, by: "Researcher", at: "Mon 14 Dec", meta: { source: "github", url: "https://github.com/example-org/local-sync", pin: "commit 9f2c1ab", captured: "Mon 14 Dec · 15:02", summary: "Thư viện đồng bộ local-first dùng CRDT, lưu thay đổi dạng append-only." },
      sections: [["Repo làm gì", "agent"]], content: "# example-org/local-sync\n\n## Repo làm gì\n\nĐồng bộ dữ liệu local-first giữa nhiều máy bằng CRDT; mọi thay đổi được ghi nối tiếp.", links: [] },
    { path: "notes/y-tuong-menu-tet.md", type: "md", size: "1 KB", rev: 4, by: "Linh", at: "Sat 19 Dec", meta: { source: "note" }, sections: [["Ý tưởng", "user"]],
      content: "# Ý tưởng menu Tết\n\n## Ý tưởng\n\n- Cold brew cam sả bản Tết với mứt gừng — xem [cà phê ủ lạnh](files:wiki/wikipedia/ca-phe-u-lanh.md).\n- Hộp quà 4 chai, giá dưới 250k.\n- Liên kết: [kế hoạch khai trương](files:lame/documents/ke-hoach-khai-truong.md).", links: ["wikipedia/ca-phe-u-lanh.md", "lame/documents/ke-hoach-khai-truong.md"] }
  ];
  F.files.digest = [
    { path: "2026-12-20-hacker-news.md", type: "md", size: "2 KB", rev: 1, by: "Researcher", at: "Sun 20 Dec", origin: { task: "task_2992", title: "Hacker News digest 20/12", at: "Sun 20 Dec · 07:35" }, meta: { source: "hacker-news", pin: "items 42001–42030 · snapshot 07:30" },
      content: "# Hacker News · 20/12/2026\n\n1. **Local-first apps in 2027** — 412 điểm, thảo luận về đồng bộ ngoại tuyến.\n2. **A tiny Markdown database** — 233 điểm.\n3. **Why cold storage still matters** — 180 điểm." },
    { path: "2026-12-19-hacker-news.md", type: "md", size: "2 KB", rev: 1, by: "Researcher", at: "Sat 19 Dec", origin: { task: "task_2988", title: "Hacker News digest 19/12", at: "Sat 19 Dec · 07:35" }, meta: { source: "hacker-news", pin: "items 41950–41979 · snapshot 07:30" }, content: "# Hacker News · 19/12/2026\n\n1. **SQLite in the browser, revisited** — 520 điểm." }
  ];

  /* URL ingestion candidates (K1.1 outbound collection authority, OD-4). */
  F.ingest = [
    { id: "arxiv", url: "https://arxiv.org/abs/2612.01733", type: "arXiv paper", ok: true, dest: "wiki/arxiv/", host: "arxiv.org", pin: "Version v1 and content digest", rate: "1 request per 3 s", template: "arxiv · v3", title: "Đánh giá agent trên tác vụ dài", slug: "danh-gia-agent-tac-vu-dai" },
    { id: "github", url: "https://github.com/example-org/md-index", type: "GitHub repository", ok: true, dest: "wiki/github/", host: "github.com", pin: "Commit SHA and content digest", rate: "1 request per 2 s", template: "github · v2", title: "example-org/md-index", slug: "example-org-md-index" },
    { id: "wiki", url: "https://vi.wikipedia.org/wiki/Cà_phê_muối", type: "Wikipedia article", ok: true, dest: "wiki/wikipedia/", host: "vi.wikipedia.org", pin: "MediaWiki oldid and content digest", rate: "1 request per 2 s", template: "wikipedia · v2", title: "Cà phê muối", slug: "ca-phe-muoi" },
    { id: "web", url: "https://example.com/blog/coffee-trends", type: "Web page", ok: false, host: "example.com", why: "Generic web pages can't be saved to the Wiki yet. This is an open product option." }
  ];

  /* ---------- Knowledge scope (W1) ---------- */
  F.wiki.lame.forEach((t) => { t.scope = "lame"; });
  F.wiki.thesis[0].hidden = "Source grant for D:\\Study\\luan-van\\refs revoked on Fri 18 Dec. Hidden from new runs and flagged for audit. History keeps its metadata.";
  F.knowledgeReaders = { lame: ["manager", "research", "writer", "coder"], site: ["manager", "coder", "reviewer"], thesis: ["research"] };
  F.audit.items = F.audit.items.map((it, i) => it.concat([{ fixed: "Merged and re-linked; old revision kept.", stale: "Cites meetings/2026-w50.md r1. The source is now r2 (changed Mon 14 Dec).", conflict: "Your page and the survey source disagree. Both are kept until you choose." }[it[0]] || "", "au" + i]));

  /* ---------- Agent Memory (AM1) ---------- */
  const kinds = { m1: ["preference", 2], m2: ["lesson", 1], m3: ["how-to", 3], m4: ["lesson", 1], m5: ["preference", 2] };
  F.agents.forEach((a) => a.memory.forEach((m) => { const k = kinds[m.id] || ["lesson", 1]; m.kind = k[0]; m.rev = k[1]; }));
  F.memoryLoads = { manager: "run_2044 loaded 2 items (m1 r2, m2 r1) · Today 09:12", coder: "run_2041 loaded 1 item (m3 r3) · Mon 14 Dec", research: "run_1988 loaded 1 item (m4 r1) · Fri 11 Dec", writer: "run_2036 loaded 1 item (m5 r2) · Sun 13 Dec" };

  /* ---------- Landing journey: cited, exact result (D1 exact links, F1.3 tabs) ---------- */
  const L = F.journeys.landing;
  L.beats = L.beats.map((b) => (b[0] === "result" ? ["result", "Xong. Landing page nằm ở site/index.html, giá lấy đúng theo thực đơn [1] và giọng văn theo brand guide [2]. Lighthouse trong lab: performance 96, accessibility 100.", b[2], b[3]] : b));
  L.cites = [{ c: "lame", p: "brief/menu-mua-dong.docx", rev: 2, span: "Cold brew cam sả" }, { c: "lame", p: "brief/brand-guide.md", rev: 4, span: "xưng “quán”" }];
  L.report = "reports/tom-tat-landing.md";
  F.reports = {
    "reports/menu-facts.md": "# Menu facts (extracted)\n\n- 5 món, 2 món mới: **Cold brew cam sả**, **Cacao nóng quế** [1]\n- Giá size M: 39k–45k; size L: 45k–52k [1]\n- Giọng văn: thân thiện, xưng “quán” [2]\n\n| Món | M | L |\n|---|---|---|\n| Cà phê muối | 39k | 45k |\n| Bạc xỉu lá dứa | 42k | 49k |\n| Cold brew cam sả ★ | 45k | 52k |",
    "reports/tom-tat-landing.md": "# Tóm tắt: landing page mùa đông\n\nQuán đã có landing page một trang cho menu mùa đông, đặt ở `site/index.html`.\n\n- **Lighthouse:** performance 96, accessibility 100, SEO 100.\n- **Nội dung:** 5 món, đánh dấu ★ cho 2 món mới, giá đúng theo file menu [1].\n- **Giọng văn:** theo brand guide [2]. Writer kiểm tra lại vì Claude Code chưa đăng nhập.\n\nViệc tiếp theo gợi ý: thêm ảnh món và nút đặt hàng."
  };

  /* ---------- Files graph (K1.4): documents, reports and digests only ---------- */
  const areas = [["wiki", "Wiki"], ["digest", "Digest"], ["reports", "Reports"], ["documents", "Documents"], ["sources", "Sources"]];
  const nodes = [], edges = []; let seed = 11; const rnd = () => { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646; };
  const add = (id, label, area, extra) => nodes.push(Object.assign({ id, label, type: area === "sources" ? "source" : "topic", area, areaLabel: areas.find((a) => a[0] === area)[1], imp: 1, day: Math.floor(rnd() * 110), status: "ok", authored: "managed" }, extra || {}));
  add("f_idx", "00-index.md", "wiki", { imp: 3, day: 1 }); add("f_cold", "ca-phe-u-lanh.md", "wiki", { imp: 3 }); add("f_arx", "mo-hinh-the-gioi-thich-ung.md", "wiki", { imp: 2 }); add("f_gh", "local-first-sync.md", "wiki", { imp: 1.6 }); add("f_tet", "y-tuong-menu-tet.md", "wiki", { imp: 2, authored: "user" });
  add("f_d20", "2026-12-20-hacker-news.md", "digest", { imp: 3 }); add("f_d19", "2026-12-19-hacker-news.md", "digest", { imp: 1.2 });
  add("f_q4", "so-sanh-gia-q4.md", "reports", { imp: 3 }); add("f_fb", "phan-hoi-thang-11.md", "reports", { imp: 1.8 }); add("f_rel", "release-notes-12.md", "reports", { imp: 1.4 }); add("f_ch2", "tong-quan-chuong-2.md", "reports", { imp: 1.4 });
  add("f_kh", "ke-hoach-khai-truong.md", "documents", { imp: 3, authored: "user" });
  add("s_xlsx", "doanh-thu-2026.xlsx", "sources"); add("s_docx", "menu-mua-dong.docx", "sources"); add("s_readme", "README.md", "sources"); add("s_ch2", "chuong-2.md", "sources");
  for (let i = 0; i < 26; i++) { const ar = ["wiki", "wiki", "digest", "reports", "documents"][i % 5]; add("f_x" + i, ["ghi-chu", "tham-khao", "digest", "bao-cao", "tai-lieu"][i % 5] + "-" + (i + 1) + ".md", ar, { imp: 0.6 + rnd() }); }
  const E = (a, b, k) => edges.push([a, b, k]);
  E("f_idx", "f_cold", "link"); E("f_idx", "f_arx", "link"); E("f_idx", "f_gh", "link"); E("f_idx", "f_tet", "link"); E("f_tet", "f_cold", "link"); E("f_tet", "f_kh", "link"); E("f_cold", "f_q4", "link");
  E("f_q4", "s_xlsx", "cites"); E("f_q4", "s_docx", "cites"); E("f_rel", "s_readme", "cites"); E("f_ch2", "s_ch2", "cites"); E("f_fb", "s_xlsx", "cites"); E("f_d20", "f_gh", "link"); E("f_d19", "f_d20", "derived");
  nodes.slice(16).forEach((n, i) => { E(n.id, nodes[(i * 7) % 16].id, i % 3 ? "link" : "cites"); if (i % 4 === 0) E(n.id, nodes[16 + ((i + 5) % 26)].id, "link"); });
  F.fgraph = { areas, nodes, edges, days: 120, open: { f_idx: "wiki/00-index.md", f_cold: "wiki/wikipedia/ca-phe-u-lanh.md", f_arx: "wiki/arxiv/mo-hinh-the-gioi-thich-ung.md", f_gh: "wiki/github/local-first-sync.md", f_tet: "wiki/notes/y-tuong-menu-tet.md", f_d20: "digest/2026-12-20-hacker-news.md", f_d19: "digest/2026-12-19-hacker-news.md", f_q4: "lame/reports/so-sanh-gia-q4.md", f_fb: "lame/reports/phan-hoi-thang-11.md", f_rel: "site/reports/release-notes-12.md", f_ch2: "thesis/reports/tong-quan-chuong-2.md", f_kh: "lame/documents/ke-hoach-khai-truong.md", s_xlsx: "lame/finance/doanh-thu-2026.xlsx", s_docx: "lame/brief/menu-mua-dong.docx", s_readme: "site/README.md", s_ch2: "thesis/chuong-2.md" } };
})();

/* ---------- Explorer (F1.2, F1.3): stable document IDs and a synthetic corpus of more than 1,000 files ---------- */
(function () {
  "use strict";
  const F = window.APOLLO0;
  const hash = (s) => { let x = 2166136261; for (const ch of s) { x ^= ch.codePointAt(0); x = Math.imul(x, 16777619) >>> 0; } return x.toString(36).padStart(7, "0").slice(-7); };
  F.docId = (c, path) => "doc_" + hash(c + "/" + path);
  const MON = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  /* Day number since 2024-01-01 for sorting. Fixture dates without a year are in Dec 2026; "Today" is Mon 21 Dec 2026. */
  const DAY0 = Date.UTC(2024, 0, 1);
  const dayOf = (y, m, d) => Math.round((Date.UTC(y, m, d) - DAY0) / 864e5);
  F.dayOfAt = (at) => { const s = String(at || ""); if (/^Today/.test(s)) return dayOf(2026, 11, 21); const m = s.match(/(\d{1,2}) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)(?: (\d{4}))?/); return m ? dayOf(m[3] ? Number(m[3]) : 2026, MON.indexOf(m[2]), Number(m[1])) : 0; };
  Object.entries(F.files).forEach(([c, list]) => list.forEach((x) => { x.id = x.id || F.docId(c, x.path); x.c = c; }));
  /* Fixture citations name the path their document had when cited, so they carry that document's ID. */
  Object.values(F.files).forEach((list) => list.forEach((x) => (x.cites || []).forEach((k) => { if (k.c && !k.id) k.id = F.docId(k.c, k.p); })));
  /* Files graph nodes open documents by ID, so a rename or move keeps them working. */
  Object.keys(F.fgraph.open).forEach((k) => { const v = F.fgraph.open[k]; const c = v.split("/")[0]; F.fgraph.open[k] = F.docId(c, v.slice(c.length + 1)); });

  let seed = 20261221; const rnd = () => { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646; };
  const pick = (a) => a[Math.floor(rnd() * a.length)];
  const bulk = []; const add = (c, path, type, y, m, d, by, extra) => bulk.push(Object.assign({ id: F.docId(c, path), c, path, type, size: Math.max(1, Math.round(rnd() * (type === "pdf" ? 900 : 18))) + " KB", rev: 1 + Math.floor(rnd() * 3), by, at: `${d} ${MON[m]} ${y}`, bulk: true }, extra || {}));
  /* Digest archive: two years of daily digests in digest/archive/<year>/<month>/ (731 files). */
  for (let t = Date.UTC(2024, 11, 1); t <= Date.UTC(2026, 10, 30); t += 864e5) { const dt = new Date(t); const y = dt.getUTCFullYear(), m = dt.getUTCMonth(), d = dt.getUTCDate();
    add("digest", `archive/${y}/${String(m + 1).padStart(2, "0")}/${y}-${String(m + 1).padStart(2, "0")}-${String(d).padStart(2, "0")}-hacker-news.md`, "md", y, m, d, "Researcher", { meta: { source: "hacker-news", pin: "snapshot 07:30" } }); }
  /* Web clippings: one flat folder with 640 files to exercise the windowed list. */
  const topics = ["ca-phe-muoi", "cold-brew", "latte-art", "rang-xay", "may-pha-espresso", "menu-mua-he", "tra-trai-cay", "banh-ngot", "khong-gian-quan", "gia-nguyen-lieu", "marketing-dia-phuong", "local-first", "markdown-db", "sync-offline", "agent-evals", "do-thi-xanh", "thoat-nuoc", "ha-tang-xanh"];
  const sources = ["vnexpress", "wikipedia", "blog", "github", "arxiv", "tuoitre", "hn"];
  for (let i = 1; i <= 640; i++) { const y = rnd() < 0.5 ? 2025 : 2026; const m = Math.floor(rnd() * (y === 2026 ? 12 : 12)); const d = 1 + Math.floor(rnd() * 28);
    add("wiki", `clippings/${pick(topics)}-${pick(sources)}-${String(i).padStart(3, "0")}.${rnd() < 0.12 ? "pdf" : "md"}`.replace(/\.pdf$/, ".pdf"), "", y, m, d, "Researcher"); }
  bulk.forEach((b) => { if (!b.type) b.type = /\.pdf$/.test(b.path) ? "pdf" : "md"; });
  /* A deep reference tree: wiki/reference/<area>/<topic>/<subtopic>/ */
  [["coffee/brewing/cold-brew", ["ti-le-u", "thoi-gian-u", "loc-va-bao-quan", "so-sanh-hat"]], ["coffee/brewing/espresso", ["ap-suat", "do-min", "nhiet-do"]], ["coffee/roasting/profiles", ["light", "medium", "dark", "omni"]], ["software/local-first/crdt", ["yjs", "automerge", "loro"]], ["urban/green-infrastructure/drainage", ["mua-lon", "be-tham", "mai-xanh"]]]
    .forEach(([dir, names]) => names.forEach((n) => add("wiki", `reference/${dir}/${n}.md`, "md", 2026, 10 + Math.floor(rnd() * 2), 1 + Math.floor(rnd() * 27), pick(["Researcher", "You"]))));
  /* Project documents: a menu archive in Cà phê Lá Me. */
  for (let i = 0; i < 36; i++) { const y = 2025 + (i >= 24 ? 1 : 0); const m = i % 12; add("lame", `documents/menu-archive/${y}/thuc-don-${String(m + 1).padStart(2, "0")}-${y}.${i % 5 === 0 ? "docx" : "md"}`, i % 5 === 0 ? "docx" : "md", y, m, 5, "Linh"); }
  bulk.forEach((b) => { b.day = F.dayOfAt(b.at); });
  F.bulk = bulk;
  /* Pinned locations on Files Overview: [collection, folder] */
  F.pins = [["wiki", "clippings"], ["lame", "reports"], ["digest", "archive/2026"], ["wiki", "reference/coffee/brewing/cold-brew"]];
  /* Files audit (FD1.3 upkeep): stale source pins and similar upkeep items, each with one action. */
  F.filesAudit = [{ k: "stale", c: "wiki", path: "wikipedia/ca-phe-u-lanh.md", txt: "Wikipedia has a newer revision than the pinned oldid 71834402", act: "refresh" }];
})();
