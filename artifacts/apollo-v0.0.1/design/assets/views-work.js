/* Apollo v0.0.1 — Home, Chat (with workspace panel), Task plan and Inbox. */
"use strict";
const SUGGEST = [
  ["landing", "layout", "Landing page from menu.docx, tested in a lab"],
  ["fix", "git", "!coder Fix the failing test and open a PR"],
  ["quota", "gauge", "Add dark mode (Codex out of quota)"],
  ["outside", "shield", "Compare revenue with a tax file outside the project"]
];
const liveTasks = () => A.tasks().filter((t) => ["planning", "running", "waiting"].includes(t.status));
function suggestions(where) {
  return `<div class="suggest" role="group" aria-label="${T("Try a journey")}">${SUGGEST.map(([k, i, l]) => `<button class="chip" data-act="suggest" data-j="${k}" data-where="${where}" data-k="sg-${where}-${k}">${ic(i, "xs")}${esc(T(l))}${A.S.used[k] ? `<span class="faint"> · ${T("done")}</span>` : ""}</button>`).join("")}</div>`;
}

/* ---------- Home ---------- */
function vHome() {
  const pend = Object.values(A.S.decisions).filter((d) => d.status === "pending");
  const live = liveTasks(); const done = A.tasks().filter((t) => t.status === "succeeded").slice(0, 4);
  const hist = A.S.history.slice(0, 4 - Math.min(4, done.length));
  const ds = A.adapter("api:deepseek");
  return `<div class="page-scroll" data-scroll="home"><div class="page">
    ${typeof awayPanel === "function" ? awayPanel() : ""}
    <div class="hero"><p class="small faint">${esc(D.now)}</p><h1 data-title tabindex="-1">${T("Good morning,")} <em>Nhat</em></h1>
      <p class="sub">${(() => { const n = pend.length + (A.S.awayDismissed ? 0 : A.S.away.items.filter((x) => x.actions && !A.S.awayDone[x.id]).length); return n ? `${n} ${T(n === 1 ? "item needs you" : "items need you")}` : T("Nothing needs you"); })()} · ${live.length} ${T("running")} · ${A.S.agents.filter((a) => A.agentState(a) === "ready").length}/${A.S.agents.length} ${T("agents ready")}</p>
      ${composer("home", { placeholder: T("What should the team do? Attach files, talk, or @mention.") })}
      ${suggestions("home")}</div>
    <div class="home-grid"><div>
      <section aria-labelledby="h-need"><h2 class="h2" id="h-need">${ic("inbox", "s")}${T("Needs you")} <span class="count">${pend.length}</span><a class="more" href="#/inbox">${T("Inbox")}</a></h2>
        <div class="card list">${pend.length ? pend.map((d) => `<a class="li" href="#/chat/${d.task}" data-k="h-dec-${d.id}">${ic("alert", "s")}<span class="stack"><span class="t">${esc(d.title)}</span><span class="small faint">${esc(d.scope)}</span></span><span class="btn sm primary">${T("Review")}</span></a>`).join("") : `<div class="li">${ic("check", "s")}<span class="stack"><span class="t">${T("Nothing to decide")}</span><span class="small faint">${T("The Manager handles choices inside your projects. You're asked only for outside-project or impossible cases.")}</span></span></div>`}</div></section>
      <section aria-labelledby="h-run"><h2 class="h2" id="h-run">${ic("pulse", "s")}${T("Running")} <span class="count">${live.length}</span></h2>
        <div class="card list">${live.length ? live.map(taskRow).join("") : `<div class="li faint">${T("Nothing running. Give the team a goal above.")}</div>`}</div></section>
      <section aria-labelledby="h-res"><h2 class="h2" id="h-res">${ic("check", "s")}${T("Recent results")}<a class="more" href="#/activity">${T("Activity")}</a></h2>
        <div class="grid c2">${done.map((t) => `<a class="card hover result-card" href="#/chat/${t.id}" data-k="h-res-${t.id}"><span class="row small faint">${t.plan.map((s) => s.agent).filter((v, i, a) => a.indexOf(v) === i).map((id) => av(A.agent(id), "sm")).join("")}<span>${esc(pname(t.project))}</span></span><span class="t" style="font-weight:600">${esc(t.title)}</span><span class="small muted ell">${esc(t.result.text)}</span><span class="row small">${st("succeeded")}<span class="faint">${money(t.cost)}</span></span></a>`).join("")}
          ${hist.map((h) => `<a class="card hover result-card" href="#/activity" data-k="h-hist-${h.id}"><span class="row small faint">${h.agents.map((id) => av(A.agent(id), "sm")).join("")}<span>${esc(pname(h.project))}</span></span><span class="t" style="font-weight:600">${esc(h.title)}</span><span class="small muted ell">${esc(h.result)}</span><span class="row small">${st(h.status)}<span class="faint">${esc(h.at)}</span></span></a>`).join("")}</div></section>
    </div><div>
      <section aria-labelledby="h-team"><h2 class="h2" id="h-team">${ic("users", "s")}${T("Team")}<a class="more" href="#/agents">${T("Manage")}</a></h2>
        <div class="card list">${A.S.agents.map((a) => { const s = A.agentState(a); const ad = A.adapter(a.adapter); const w = ad.windows && ad.windows[0];
          return `<a class="li" href="#/agents/${a.id}" data-k="h-ag-${a.id}">${av(a)}<span class="stack"><span class="row"><span class="t">${esc(a.name)}</span>${st(s)}</span><span class="xs faint ell">${esc(ad.name)}${w ? ` · ${w.used}% ${T(w.name)}` : a.budget.type === "money" ? ` · ${money(a.budget.spent)} / ${money(a.budget.cap)}` : ""}</span></span></a>`; }).join("")}</div></section>
      <section aria-labelledby="h-use"><h2 class="h2" id="h-use">${ic("gauge", "s")}${T("Usage")}<a class="more" href="#/usage">${T("Details")}</a></h2>
        <div class="card pad" style="display:grid;gap:10px">${A.S.adapters.filter((a) => a.windows && a.windows.length).map((a) => meter(a.name, a.windows[0].used)).join("")}${meter("DeepSeek", (ds.month / (ds.month + ds.balance)) * 100, money(ds.balance))}
          <p class="xs faint">${T("Subscription numbers are estimated locally; calibrate them in Usage.")}</p></div></section>
    </div></div>
  </div></div>`;
}
function taskRow(t) {
  const n = t.plan.length, d = t.plan.filter((s) => ["done", "skipped"].includes(s.status)).length; const cur = t.plan.find((s) => ["running", "waiting"].includes(s.status));
  return `<div class="li"><span class="stack"><span class="row"><a class="t ell" href="#/chat/${t.id}" data-k="row-${t.id}" style="color:var(--text);text-decoration:none">${esc(t.title)}</a>${st(t.status)}</span>
    <div class="bar thin mt-8" role="progressbar" aria-label="${esc(t.title)}" aria-valuemin="0" aria-valuemax="${n}" aria-valuenow="${d}"><i style="width:${Math.max(5, (d / n) * 100)}%"></i></div>
    <span class="xs faint row mt-8">${cur ? av(A.agent(cur.agent), "sm") + esc(cur.note || cur.title) : T("Planning")}<span class="grow"></span>${d}/${n}</span></span>
    <button class="btn sm" data-act="stop" data-id="${t.id}" data-k="row-stop-${t.id}" aria-label="${T("Stop")} ${esc(t.title)}">${ic("stop", "xs")}${T("Stop")}</button></div>`;
}

/* ---------- Chat ---------- */
function vChat(r) {
  const t = r.a ? A.task(r.a) : null;
  if (r.a && !t) return notFound(T("No task with ID") + " " + r.a);
  if (!t) { const panelN = G.panelNew === true; const dockN = W() >= 1280; return `<div class="chat"><section class="convo"><div class="convo-h"><h1 data-title tabindex="-1">${T("New task")}</h1><span class="grow"></span><button class="ibtn" data-act="panel-new" aria-label="${T("Toggle side panel")}" aria-pressed="${panelN}" data-k="panel-toggle" title="${T("Toggle side panel")} · Ctrl+.">${ic("sidebar-r")}</button></div>
    <div class="timeline" data-scroll="new"><div class="tl"><div class="empty" style="padding-top:8vh">${mark(48)}<p class="t" style="font-size:20px">${T("One message. The team does the rest.")}</p><p class="small" style="max-width:520px">${T("The Manager plans, splits the work across agents, runs code in labs and returns one verified result. Address an agent directly with ! to skip planning.")}</p>${suggestions("new")}</div></div></div>
    <div class="composer-wrap">${composer("new")}</div></section>${panelN ? `${!dockN ? `<div class="scrim" data-act="panel-new"></div>` : ""}<aside class="wpanel ${dockN ? "" : "dock"} ${W() < 1024 ? "full" : ""}" id="wpanel" aria-label="${T("Workspace panel")}">${newPanel()}</aside>` : ""}</div>`; }
  const live = ["planning", "running", "waiting"].includes(t.status) ? t.id : null;
  const tq = r.q.get("tab"); if (tq && ui.tabFrom !== r.hash) { ui.tabFrom = r.hash; const m = tq.match(/^([^:]+):(.+)@(\d*)$/); if (m) openDoc(t, { c: m[1], p: m[2], rev: m[3] ? Number(m[3]) : null, id: r.q.get("doc") || undefined }, true); }
  const panel = G.panel !== false; const dock = W() >= 1280;
  return `<div class="chat">
    <section class="convo"><div class="convo-h"><h1 class="ell" data-title tabindex="-1">${esc(t.title)}</h1>${st(t.status)}<span class="grow"></span>
      <span class="hide-1180" title="${t.mode === "direct" ? T("Direct to") : T("Managed by")}">${achip(t.mode === "direct" ? t.agent : "manager")}</span>
      <a class="btn sm ghost tech" href="#/tasks/${t.id}" data-k="to-plan">${ic("layers", "xs")}<span class="hide-800">${T("Plan & runs")}</span></a>
      <button class="ibtn" data-act="panel" aria-label="${T("Toggle side panel")}" aria-pressed="${panel}" data-k="panel-toggle" title="${T("Toggle side panel")} · Ctrl+.">${ic("sidebar-r")}</button></div>
      <div class="timeline" data-scroll="tl-${t.id}" aria-live="polite"><div class="tl">${t.feed.map((f) => feedItem(t, f)).join("")}${live && t.status !== "waiting" ? `<div class="who"><span class="spin" aria-hidden="true"></span>${T("Working…")}</div>` : ""}</div></div>
      <div class="composer-wrap">${composer("task:" + t.id, { live, projectFixed: true, agentFixed: true, hints: false, placeholder: T("Follow up, redirect, or ask about the result…") })}</div></section>
    ${panel ? `${!dock ? `<div class="scrim" data-act="panel"></div>` : ""}<aside class="wpanel ${dock ? "" : "dock"} ${W() < 1024 ? "full" : ""}" id="wpanel" aria-label="${T("Workspace panel")}">${workPanel(t)}</aside>` : ""}
  </div>`;
}
function feedItem(t, f) {
  if (f.k === "user") return `<div class="msg-u"><div class="bubble" lang="vi">${esc(f.text)}</div>${f.attach.length ? `<div class="row wrap">${f.attach.map((p) => `<button class="chip file" data-act="open-art" data-id="${t.id}" data-path="${esc(p)}" data-k="ua-${esc(p)}">${fi(ftype(p))}${esc(p.split("/").pop())}</button>`).join("")}</div>` : ""}<span class="xs faint">${esc(f.at)}</span></div>`;
  if (f.k === "say") { const a = A.agent(f.agent); return `<div class="msg-a"><div class="who">${av(a, "sm")}<b>${esc(a.name)}</b><span>${esc(f.at)}</span></div><div class="prose" lang="vi">${esc(f.text)}</div></div>`; }
  if (f.k === "plan") return planBlock(t);
  if (f.k === "receipt") return `<div class="receipt">${ic("spark", "s")}<span><b>${T("Manager decided")}</b> · ${esc(f.text)}</span></div>`;
  if (f.k === "skill") { const a = A.agent(f.agent); return f.on ? `<div class="receipt">${ic("bolt", "s")}<span><b>${esc(a.name)}</b> ${T("enabled skill")} <code>${esc(f.skill)}</code> · ${esc(T(f.why))}</span></div>` : ""; }
  if (f.k === "wiki") return `<div class="receipt">${ic("book", "s")}<span><b>${T("Wiki updated")}</b> · ${esc(f.text)} · <a href="#/knowledge/${f.project}/${f.topic}" data-k="wk-${t.id}">${T("View")}</a></span></div>`;
  if (f.k === "event") return `<div class="small faint row" style="justify-content:center">${ic("info", "xs")}${esc(f.text)} · ${esc(f.at)}</div>`;
  if (f.k === "decision") return decisionBlock(A.S.decisions[f.id], "Chat");
  if (f.k === "result") return resultBlock(t);
  return "";
}
function stepIcon(s) { return s.status === "running" ? '<span class="spin" aria-hidden="true"></span>' : ic({ done: "check", waiting: "pause", todo: "clock", skipped: "skip", stopped: "stop", failed: "x" }[s.status] || "clock", "s"); }
function planBlock(t) {
  const d = t.plan.filter((s) => s.status === "done").length;
  return `<section class="blk" aria-label="${T("Plan")}"><div class="blk-h">${ic("layers", "s")}<h3>${T("Plan")} · ${d}/${t.plan.length} ${T("steps")}</h3><a class="btn xs ghost" href="#/tasks/${t.id}" data-k="pb-${t.id}">${T("Open")}</a></div>
    <div class="blk-b"><div class="steps">${t.plan.map((s) => { const a = A.agent(s.agent); return `<div class="step ${s.status}"><span class="ic">${stepIcon(s)}</span><span class="stack"><span class="row"><span class="ell">${esc(s.title)}</span>${s.from ? `<span class="tag" title="${T("Reassigned by the Manager")}">${ic("refresh", "xs")}${esc(A.agent(s.from).name)} → ${esc(a.name)}</span>` : ""}</span>${s.note ? `<span class="xs faint ell">${esc(s.note)}</span>` : ""}</span><span class="row">${s.lab ? `<a class="tag" href="#/labs/${s.lab}" title="${T("Runs in a lab")}">${ic("box", "xs")}${T("Lab")}</a>` : ""}${achip(s.agent)}</span></div>`; }).join("")}</div></div></section>`;
}
function decisionBlock(d, via) {
  if (!d) return "";
  const pend = d.status === "pending";
  return `<section class="blk decision" aria-labelledby="dh-${d.id}-${via}"><div class="blk-h">${ic("shield", "s")}<h3 id="dh-${d.id}-${via}" tabindex="-1" data-k="dh-${d.id}-${via}">${esc(d.title)}</h3>${st(d.status)}</div>
    <div class="blk-b"><p class="small muted">${esc(d.why)}</p><p class="small"><b>${T("Affects")}:</b> <span class="mono">${esc(d.scope)}</span></p>
      ${pend ? `<div style="display:grid;gap:8px">${d.options.map(([id, l, eff, rec]) => `<div class="row wrap" style="border:1px solid var(--line);border-radius:var(--r);padding:10px 12px;${rec ? "background:var(--panel-2)" : ""}"><span class="stack grow"><span style="font-weight:600">${esc(l)}${rec ? ` <span class="tag t0">${T("Recommended")}</span>` : ""}</span><span class="small faint">${esc(eff)}</span></span><button class="btn sm ${rec ? "primary" : ""}" data-act="answer" data-id="${d.id}" data-opt="${id}" data-via="${via}" data-k="ans-${d.id}-${id}-${via}">${T("Choose")}<span class="sr"> · ${esc(l)}</span></button></div>`).join("")}</div>`
        : d.status === "resolved" ? `<div class="notice ok">${ic("check", "s")}<span class="grow"><b>${esc(d.options.find((o) => o[0] === d.answer)[1])}</b> · ${T("answered in")} ${esc(T(d.via))} · ${esc(d.answered)}</span></div>` : `<div class="notice off">${ic("x", "s")}<span class="grow">${T("Withdrawn because the task was stopped.")}</span></div>`}
    </div><div class="blk-f"><span class="xs faint grow">${esc(d.id)} · ${T("one decision, shown in Chat, Inbox and on your phone later")}</span>${via !== "Inbox" ? `<a class="btn xs ghost" href="#/inbox/${d.id}" data-k="dec-inbox-${d.id}">${T("Open in Inbox")}</a>` : `<a class="btn xs ghost" href="#/chat/${d.task}" data-k="dec-chat-${d.id}">${T("Open in Chat")}</a>`}</div></section>`;
}
function resultBlock(t) {
  const r = t.result; const quota = Object.entries(t.quota).map(([k, v]) => `${adapterName(k)} +${v}%`).join(" · ");
  return `<section class="blk result" aria-label="${T("Verified result")}"><div class="blk-h">${ic("check", "s")}<h3>${T("Verified result")}</h3><span class="xs faint">${esc(r.at)}</span></div>
    <div class="blk-b"><div class="prose" lang="vi">${inline(r.text, r.cites, { task: t.id, key: "res" })}</div>
      ${(r.cites || []).length ? `<div class="srcrow"><span class="xs faint">${T("Sources")}</span>${r.cites.map((c, i) => `<button class="chip file" data-act="open-cite" data-id="${t.id}" data-n="${i}" data-k="src-${t.id}-${i}"><span class="cite" aria-hidden="true">${i + 1}</span>${fi(ftype(c.p))}<span class="ell" style="max-width:180px">${esc(c.p.split("/").pop())}</span><span class="faint">r${c.rev}</span></button>`).join("")}</div>` : ""}
      ${r.checks.length ? `<details><summary data-k="chk-${t.id}" class="small muted" style="cursor:pointer">${ic("shield", "xs")} ${r.checks.filter((c) => c[1] === "pass").length}/${r.checks.length} ${T("checks passed")}</summary><div class="steps mt-8">${r.checks.map(([n, s, d]) => `<div class="step ${s === "pass" ? "done" : "failed"}"><span class="ic">${ic(s === "pass" ? "check" : "x", "s")}</span><span class="stack"><span>${esc(n)}</span><span class="xs faint">${esc(d)}</span></span><span></span></div>`).join("")}</div></details>` : ""}
      ${t.artifacts.length ? `<div style="display:grid;gap:6px">${t.artifacts.map((a, i) => `<button class="art" data-act="open-art" data-id="${t.id}" data-i="${i}" data-k="art-${t.id}-${i}">${fi(a.type)}<span class="stack grow"><span style="font-weight:600" class="ell">${esc(a.name)}</span><span class="xs faint ell">${a.rev ? `${T("Report")} · r${a.rev} · ${T("Files")} › ${esc(pname(t.project))} › ${T("Reports")}` : `${esc(a.path)} · ${esc(A.agent(a.agent).name)}`}</span></span>${ic("sidebar-r", "s")}</button>`).join("")}</div>` : ""}
    </div><div class="blk-f"><span class="xs faint grow">${money(t.cost)}${quota ? " · " + esc(quota) : ""} · ${t.plan.filter((s) => s.from).length} ${T("reassignments")} · ${Object.values(A.S.decisions).filter((d) => d.task === t.id).length} ${T("decisions")}</span><a class="btn xs ghost tech" href="#/tasks/${t.id}" data-k="res-plan-${t.id}">${T("Plan & runs")}</a></div></section>`;
}
/* Workspace tabs (F1.3): exact files, reports and citations open beside Chat. Each tab pins a document ID and a revision,
   so a rename, a move or another document taking the old path never changes what the tab shows. */
const docTabs = (t) => G.tabs[t.id] || (G.tabs[t.id] = []);
const tabDoc = (d) => (d.id ? A.fs.byId(d.id) : A.file(d.c, d.p));
function openDoc(t, d, quiet) {
  if (d.art == null && !d.id) { const f = A.file(d.c, d.p); if (f) d.id = f.id; }
  const tabs = docTabs(t); let i = tabs.findIndex((x) => (d.art != null ? x.art === d.art : x.art == null && (x.id && d.id ? x.id === d.id : x.c === d.c && x.p === d.p) && x.rev === d.rev));
  if (i < 0) { tabs.push(d); i = tabs.length - 1; } else { tabs[i].hl = d.hl; tabs[i].n = d.n; }
  G.ptab[t.id] = "d" + i; G.panel = true; saveG(); ui.scrollHl = true;
  if (!quiet) { const q = d.art != null ? "" : `?tab=${enc(d.c + ":" + d.p + "@" + (d.rev || ""))}${d.id ? "&doc=" + d.id : ""}`; try { history.replaceState(null, "", `#/chat/${t.id}${q}`); ui.tabFrom = `#/chat/${t.id}${q}`; } catch (e) {} }
  return i;
}
const tabRev = (d) => (d.art == null && d.rev ? `<span class="faint">r${d.rev}</span>` : "");
function tabLabel(t, d) { if (d.art != null) { const a = t.artifacts[d.art]; return a ? a.name : "?"; } const f = tabDoc(d); return (f ? f.path : d.p).split("/").pop() + (d.rev ? " · r" + d.rev : ""); }
function workPanel(t) {
  const tabs = docTabs(t); let tab = G.ptab[t.id] || "outputs"; if (tab === "files") tab = "outputs"; if (/^d\d+$/.test(tab) && !tabs[Number(tab.slice(1))]) tab = "outputs";
  const hasLab = t.plan.some((s) => s.lab); const nOut = t.artifacts.length + (t.feed[0].attach || []).length;
  const fixed = [["outputs", T("Outputs") + ` (${nOut})`], ["plan", T("Plan")]].concat(hasLab ? [["lab", T("Lab")]] : []);
  let body = "";
  if (tab === "plan") body = `<div style="padding:14px;display:grid;gap:12px">${dag(t, true)}<div class="card pad" style="display:grid;gap:8px"><h3 class="h3">${T("Spend")}</h3><p class="small">${money(t.cost)} DeepSeek${Object.entries(t.quota).map(([k, v]) => ` · ${esc(adapterName(k))} +${v}%`).join("")}</p><p class="xs faint">${T("Estimated before start: ~$0.05 and ~6% Codex window")}</p></div></div>`;
  if (tab === "outputs") { const atts = (t.feed[0].attach || []).map((p) => ({ name: p.split("/").pop(), path: p, type: ftype(p), input: true })); const all = atts.concat(t.artifacts);
    body = all.length ? `<div style="padding:10px;display:grid;gap:6px">${all.map((a, i) => { const f = a.input ? A.file(t.project, a.path) : null; return `<button class="art" data-act="${a.input ? "open-art" : "open-art"}" data-id="${t.id}" ${a.input ? `data-path="${esc(a.path)}"` : `data-i="${i - atts.length}"`} data-k="out-${t.id}-${i}">${fi(a.type)}<span class="stack grow"><span class="ell" style="font-weight:600">${esc(a.name)}</span><span class="xs faint ell">${a.input ? `${T("Attached")} · r${f ? f.rev : "?"}` : a.rev ? `${T("Report")} · r${a.rev} · ${esc(A.agent(a.agent).name)}` : esc(A.agent(a.agent).name) + " · " + T("lab output")}</span></span>${ic("chev-r", "s")}</button>`; }).join("")}</div>
      ${t.report && A.file(t.project, t.report) ? `<p class="xs faint" style="padding:0 14px 14px">${T("Reports are saved under their project in")} <a href="#/files/${t.project}" data-k="out-files">${T("Files")} › ${esc(pname(t.project))} › ${T("Reports")}</a>.</p>` : ""}` : empty("file", T("No files yet"), T("Attachments and outputs appear here."));
  }
  if (tab === "lab") { const l = A.lab(t.plan.find((s) => s.lab).lab); body = l ? `<div style="padding:14px;display:grid;gap:10px"><div class="row">${st(l.status)}<span class="small mono ell">${esc(l.image)}</span></div>${meter("RAM", (l.ram / l.ramMax) * 100, l.ram.toFixed(1) + " GB")}<pre class="term">${labLog(l)}</pre><a class="btn sm" href="#/labs/${l.id}" data-k="pl-lab">${T("Open lab")}</a></div>` : `<div style="padding:14px" class="small faint">${T("The lab starts when its step begins.")}</div>`; }
  if (/^d\d+$/.test(tab)) body = docBody(t, tabs[Number(tab.slice(1))], Number(tab.slice(1)));
  return panelStrip(t, fixed, tab) + `<div class="wp-b" data-scroll="wp-${t.id}">${body}</div>`;
}
function docBody(t, d, i) {
  if (d.art != null) { const a = t.artifacts[d.art]; const c = artifactContent(a); return `<div class="doc-h">${fi(a.type)}<span class="stack grow"><b class="ell">${esc(a.name)}</b><span class="xs faint ell">${esc(a.path)} · ${esc(A.agent(a.agent).name)} · ${T("lab output")}</span></span><button class="btn xs" data-act="use-in-followup" data-id="${t.id}" data-path="${esc(a.path)}" data-k="doc-use-${i}">${T("Use in chat")}</button></div><div class="doc-b">${viewer(c.type, c.content)}</div>`; }
  const cur = tabDoc(d); const f = cur && A.fileAt(cur.c, cur.path, d.rev, cur.id);
  if (!cur) return empty("trash", T("This document is not available"), T("It was moved to Trash or removed. Restoring it from Trash keeps its document ID, history and links."));
  if (!f) return empty("file", T("Revision not available"), T("This revision is not in the retained history."));
  const where = `${T("Files")} › ${esc(pname(cur.c))}${/^reports\//.test(cur.path) ? " › " + T("Reports") : ""}`;
  return `<div class="doc-h">${fi(f.type)}<span class="stack grow"><b class="ell">${esc(cur.path.split("/").pop())}</b><span class="xs faint ell">${where} · r${f.rev} · ${esc(f.by)} · ${esc(f.at)}</span></span>
      <a class="btn xs" href="${citeHref({ c: cur.c, p: cur.path, rev: f.rev, span: d.hl }, t.isNew ? null : t.id)}" data-k="doc-files-${i}">${ic("folder", "xs")}${T("Open in Files")}</a><button class="btn xs" data-act="use-in-followup" data-id="${t.id}" data-path="${esc(cur.path)}" data-k="doc-use-${i}">${T("Use in chat")}</button>
    ${cur && d.rev && cur.rev !== d.rev ? `<div class="notice info doc-note">${ic("info", "s")}<span class="grow">${T("This is")} <b>r${d.rev}</b>${d.n != null ? `, ${T("the revision source")} [${d.n + 1}] ${T("cites")}` : ""}. ${T("Current is")} r${cur.rev}.</span><button class="btn xs" data-act="tab-current" data-id="${t.id}" data-i="${i}" data-k="doc-cur-${i}">${T("Open current")}</button></div>` : d.n != null ? `<div class="notice ok doc-note">${ic("check", "s")}<span class="grow">${T("Source")} [${d.n + 1}] · r${f.rev} ${T("is the current revision. The cited passage is highlighted.")}</span></div>` : ""}</div>
    <div class="doc-b">${viewer(f.type, f.content, { hl: d.hl, cites: f.cites, hlId: "hl-" + i })}</div>`;
}
function labLog(l) { return l.id === "lab_site" ? `<span class="d">$ git clone github.com/linhtran/apollo-site</span>\n<span class="d">$ pnpm install</span>  <span class="g">done in 4.1s</span>\n<span class="d">$ pnpm test -- --run</span>\n<span class="r">✗ price.test.ts › rounds to nearest thousand</span>\n<span class="y">  expected "40k" to be "39,5k"</span>\n<span class="d">… patch applied by Coder</span>\n<span class="g">✓ 12 passed</span>` : `<span class="d">$ npx serve site -p 49213</span>\n<span class="g">Serving on http://localhost:49213</span>\n<span class="d">$ npx lighthouse http://localhost:49213</span>\n<span class="g">performance 96 · accessibility 100 · seo 100</span>`; }
function dag(t, compact) {
  const depth = {}; const lvl = (s) => depth[s.id] != null ? depth[s.id] : (depth[s.id] = s.deps.length ? 1 + Math.max(...s.deps.map((d) => lvl(t.plan.find((x) => x.id === d)))) : 0);
  t.plan.forEach(lvl); const cols = []; t.plan.forEach((s) => { (cols[depth[s.id]] = cols[depth[s.id]] || []).push(s); });
  return `<div class="dag" role="list" aria-label="${T("Plan graph")}">${cols.map((c) => `<div class="dag-col">${c.map((s) => { const a = A.agent(s.agent); return `<div class="node ${s.status} ${s.from ? "reassigned" : ""}" role="listitem"><div class="row">${av(a, "sm")}<span class="small" style="font-weight:600">${esc(a.name)}</span><span class="grow"></span>${st(s.status)}</div><span class="small">${esc(s.title)}</span>${s.status === "running" ? `<div class="bar thin"><i style="width:${s.progress}%"></i></div>` : ""}${s.from && !compact ? `<span class="xs faint">${T("Reassigned from")} ${esc(A.agent(s.from).name)}</span>` : ""}</div>`; }).join("")}</div>`).join("")}</div>`;
}

/* ---------- Task: plan & runs ---------- */
function vTask(r) {
  const t = A.task(r.a); if (!t) return notFound(T("No task with ID") + " " + r.a);
  const receipts = t.feed.filter((f) => ["receipt", "skill", "wiki", "event"].includes(f.k) && (f.k !== "skill" || f.on));
  return `<div class="page-scroll"><div class="page">
    <div class="page-head"><div class="grow"><a class="small" href="#/chat/${t.id}" data-k="task-back">${ic("back", "xs")} ${T("Back to chat")}</a>${titleH1(t.title, 'style="margin-top:6px"')}<p class="sub small">${esc(t.id)} · ${esc(pname(t.project))} · ${t.mode === "direct" ? T("Direct to") + " " + esc(A.agent(t.agent).name) : T("Managed by Manager")} · ${T("started")} ${esc(t.at)}</p></div><div class="row">${st(t.status)}${["planning", "running", "waiting"].includes(t.status) ? `<button class="btn danger" data-act="stop" data-id="${t.id}" data-k="task-stop">${ic("stop", "xs")}${T("Stop task")}</button>` : ""}</div></div>
    <section class="card pad"><h2 class="h2">${ic("layers", "s")}${T("Plan graph")}</h2>${dag(t)}</section>
    <section><h2 class="h2">${ic("list", "s")}${T("Steps")}</h2><div class="card table-wrap"><table class="table"><thead><tr><th>${T("Step")}</th><th>${T("Agent")}</th><th>${T("Status")}</th><th class="hide-800">${T("Runs on")}</th><th class="hide-800">${T("Outputs")}</th></tr></thead><tbody>${t.plan.map((s) => `<tr><td>${esc(s.title)}${s.lab ? ` <a class="tag" href="#/labs/${s.lab}">${ic("box", "xs")}${T("Lab")}</a>` : ""}</td><td>${achip(s.agent)}${s.from ? `<div class="xs faint mt-8">${T("from")} ${esc(A.agent(s.from).name)}</div>` : ""}</td><td>${st(s.status)}</td><td class="hide-800 small">${esc(adapterName(A.agent(s.agent).adapter))}</td><td class="hide-800 small">${s.arts.map((a) => esc(a.name)).join(", ") || "—"}</td></tr>`).join("")}</tbody></table></div></section>
    <div class="grid c2 mt-24"><section class="card pad" style="margin:0"><h2 class="h2">${ic("spark", "s")}${T("Manager receipts")}</h2>${receipts.length ? `<div style="display:grid;gap:8px">${receipts.map((f) => `<div class="receipt"><span class="xs faint nowrap">${esc(f.at)}</span><span>${esc(f.text || (f.k === "skill" ? `${A.agent(f.agent).name} enabled ${f.skill}` : ""))}</span></div>`).join("")}</div>` : `<p class="small faint">${T("No routine decisions recorded yet.")}</p>`}</section>
      <section class="card pad" style="margin:0"><h2 class="h2">${ic("gauge", "s")}${T("Spend")}</h2><dl class="kv"><dt>DeepSeek</dt><dd>${money(t.cost)}</dd>${Object.entries(t.quota).map(([k, v]) => `<dt>${esc(adapterName(k))}</dt><dd>+${v}% ${T("of window")}</dd>`).join("")}<dt>${T("Ledger rows")}</dt><dd>${A.S.ledger.filter((x) => x.task === t.id).length}</dd></dl></section></div>
    <section class="mt-24 tech"><h2 class="h2">${ic("terminal", "s")}${T("Events")}</h2><div class="card table-wrap"><table class="table"><thead><tr><th>${T("Time")}</th><th>${T("Type")}</th><th>${T("Detail")}</th></tr></thead><tbody>${t.feed.map((f) => `<tr><td class="mono small nowrap">${esc(f.at)}</td><td><code>${esc({ user: "message", say: "agent.say", plan: "plan.accepted", receipt: "orchestrator.receipt", skill: "skill.enabled", wiki: "wiki.revision", event: "task.event", decision: "decision.requested", result: "task.succeeded" }[f.k])}</code></td><td class="small">${esc(f.text || (f.k === "plan" ? `${t.plan.length} steps` : f.k === "result" ? t.result.text.slice(0, 80) + "…" : f.id || ""))}</td></tr>`).join("")}</tbody></table></div></section>
  </div></div>`;
}

/* ---------- Inbox ---------- */
function vInbox(r) {
  const all = Object.values(A.S.decisions); const d = r.a ? A.S.decisions[r.a] : null;
  if (r.a && !d) return notFound(T("No decision with ID") + " " + r.a);
  const list = `<aside class="listpane"><div class="lp-h"><h1 ${d ? "" : 'data-title tabindex="-1"'}>${T("Inbox")}</h1></div><div class="lp-b">${all.length ? `<div class="list">${all.map((x) => `<a class="li" href="#/inbox/${x.id}" data-k="ib-${x.id}" ${d && d.id === x.id ? 'aria-current="page" style="background:var(--panel-2)"' : ""}>${dot(x.status === "pending" ? "waiting" : x.status === "resolved" ? "done" : "off")}<span class="stack"><span class="t ell">${esc(x.title)}</span><span class="xs faint">${esc(pname(x.project))} · ${esc(x.at)}</span></span></a>`).join("")}</div>` : empty("inbox", T("Inbox zero"), T("Only outside-project or impossible cases come here. Try the tax-file journey to see one."))}</div></aside>`;
  const detail = d ? `<section class="detail"><div class="page narrow"><a class="btn sm ghost backlink" href="#/inbox" data-k="ib-back">${ic("back", "xs")}${T("Inbox")}</a>${titleH1(d.title)}<p class="sub small">${T("From task")} <a href="#/chat/${d.task}">${esc(A.task(d.task).title)}</a></p><div class="mt-16">${decisionBlock(d, "Inbox")}</div></div></section>`
    : `<section class="detail">${empty("inbox", T("Select a decision"), T("Each decision is one record shared by Chat, Inbox and the CLI."))}</section>`;
  return `<div class="split" data-detail="${!!d}">${list}${detail}</div>`;
}
