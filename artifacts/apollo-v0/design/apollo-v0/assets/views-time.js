/* Apollo v0 — "While you were away" catch-up, Schedules calendar (week, month, agenda), event drawer and new dated task. */
"use strict";
const DOWS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const dayDate = (d) => { const base = Date.UTC(2026, 11, 14); const t = new Date(base + d * 864e5); return { dow: DOWS[(t.getUTCDay() + 6) % 7], date: t.getUTCDate(), month: t.getUTCMonth(), iso: t.toISOString().slice(0, 10) }; };
const hhmm = (h) => `${String(Math.floor(h)).padStart(2, "0")}:${String(Math.round((h % 1) * 60)).padStart(2, "0")}`;
const EV_ST = { done: ["ok", "check", "Done"], planned: ["off", "clock", "Planned"], overdue: ["err", "alert", "Overdue"], blocked: ["warn", "alert", "Needs reassignment"], paused: ["off", "pause", "Paused"], skipped: ["off", "skip", "Skipped"] };
const evSt = (s) => { const [c, i, l] = EV_ST[s] || EV_ST.planned; return `<span class="st ${c}">${ic(i)}${T(l)}</span>`; };
const agentColor = (id) => (id ? `var(--a-${(A.agent(id) || { cls: "writer" }).cls})` : "var(--text-3)");
const POLICIES = [["run_once", "Run once to catch up"], ["run_all", "Replay every missed run"], ["skip", "Skip missed runs"], ["ask", "Ask me"]];

/* ---------- While you were away ---------- */
function awayPanel() {
  const S = A.S; if (S.awayDismissed || !S.away) return "";
  const icon = { ran: ["check", "ok"], skipped: ["skip", "off"], overdue: ["alert", "err"], ask: ["shield", "warn"], resumed: ["refresh", "run"] };
  const open = S.away.items.filter((x) => x.actions && !S.awayDone[x.id]).length;
  return `<section class="card away" aria-labelledby="away-h"><div class="card-h"><span class="away-ic" aria-hidden="true">${ic("moon")}</span><h2 id="away-h">${T("While you were away")}</h2><span class="small faint hide-800">${esc(S.away.from)} → ${esc(S.away.to)} · ${esc(S.away.duration)}</span>
      <a class="btn sm ghost" href="#/schedules" data-k="away-cal">${ic("cal", "xs")}${T("Calendar")}</a><button class="ibtn sm" data-act="away-dismiss" aria-label="${T("Dismiss")}" data-k="away-x">${ic("x", "s")}</button></div>
    <p class="small muted" style="padding:10px 16px 0">${T("The laptop was off, so the runner caught up when it started: routine items ran once, time-sensitive ones were skipped, and only what needs you is waiting below.")} ${open ? `<b>${open} ${T(open === 1 ? "item needs you" : "items need you")}</b>` : `<b>${T("Nothing needs you.")}</b>`}</p>
    <div class="list">${S.away.items.map((x) => { const [i, c] = icon[x.kind]; const done = S.awayDone[x.id];
      return `<div class="li"><span class="away-dot ${c}" aria-hidden="true">${ic(i, "xs")}</span><span class="stack"><span class="t">${esc(x.title)} <span class="tag">${T({ ran: "Ran automatically", skipped: "Skipped", overdue: "Overdue", ask: "Needs you", resumed: "Resumed" }[x.kind])}</span></span><span class="small faint">${esc(x.detail)}</span></span>
        ${x.actions ? (done ? `<span class="st ok">${ic("check")}${T({ run: "Started", once: "Started", skip: "Skipped", resched: "Rescheduled" }[done])}</span>` : `<span class="row wrap" style="justify-content:flex-end">${x.actions.map(([a, l], j) => `<button class="btn sm ${j === 0 ? "primary" : ""}" data-act="away-act" data-id="${x.id}" data-a="${a}" data-k="aw-${x.id}-${a}">${T(l)}</button>`).join("")}</span>`) : x.href ? `<a class="btn sm ghost" href="${x.href}" data-k="aw-open-${x.id}">${T("View")}</a>` : ""}</div>`; }).join("")}</div></section>`;
}

/* ---------- Schedules: calendar ---------- */
function monthEvents() {
  // Expand recurring schedules across the visible month grid (Mon 30 Nov … Sun 3 Jan) around the week fixtures.
  const out = A.S.events.slice();
  for (let d = -14; d <= 20; d++) { if (d >= 0 && d <= 6) continue; const dow = ((d % 7) + 7) % 7;
    if (dow <= 4) out.push({ id: "gen_dg_" + d, title: "Tin ngành F&B buổi sáng", agent: "research", day: d, start: 7.5, dur: 0.5, status: d < 0 ? (d === -2 || d === -1 ? "skipped" : "done") : "planned", kind: "recurring" });
    if (dow === 0) out.push({ id: "gen_au_" + d, title: "Weekly Wiki audit", agent: "manager", day: d, start: 8, dur: 0.5, status: d < 0 ? "done" : "planned", kind: "recurring" }); }
  return out;
}
function vSchedulesCal(r) {
  if (r.a) return vSchedules(r);
  const view = r.q.get("view") || (W() < 800 ? "agenda" : "week"); const mode = r.q.get("mode") || "calendar";
  const hidden = ui.calHide || {}; const evs = A.S.events.filter((e) => !hidden[e.agent || "system"]);
  const seg = (v, l) => `<button data-act="nav" data-h="#/schedules?view=${v}" aria-pressed="${view === v}" data-k="cv-${v}">${T(l)}</button>`;
  const head = `<div class="page-head"><div class="grow">${titleH1(T("Schedules"))}<p class="sub">${T("Recurring work and dated tasks for every agent, in one calendar. Quota resets are marked so heavy work lands where there is room.")}</p></div>
    <div class="row wrap"><div class="seg" role="group" aria-label="${T("Mode")}"><button data-act="nav" data-h="#/schedules" aria-pressed="${mode === "calendar"}" data-k="cm-cal">${ic("cal", "xs")}${T("Calendar")}</button><button data-act="nav" data-h="#/schedules?mode=list" aria-pressed="${mode === "list"}" data-k="cm-list">${ic("list", "xs")}${T("Policies")}</button></div><button class="btn primary" data-act="new-event" data-k="new-event">${ic("plus", "s")}${T("New dated task")}</button></div></div>`;
  if (mode === "list") return `<div class="page-scroll"><div class="page">${head}<div class="card list">${A.S.schedules.map((s) => `<a class="li" href="#/schedules/${s.id}" data-k="pol-${s.id}">${ic("cal", "s")}<span class="stack"><span class="t">${esc(s.name)}</span><span class="small faint">${esc(s.cadence)} · ${T("next")} ${esc(s.next)} · ${T("catch-up")}: ${T(s.id === "sch_quota" ? "Skip missed runs" : "Run once to catch up")}</span></span>${achip(s.agent)}${st(s.status)}</a>`).join("")}</div></div></div>`;
  const toolbar = `<div class="cal-bar"><div class="row"><button class="ibtn" data-act="toast" data-msg="${T("Previous week (fixture shows one week)")}" aria-label="${T("Previous")}" data-k="cal-prev">${ic("chev-l", "s")}</button><button class="btn sm" data-act="toast" data-msg="${T("Today is Mon 14 Dec 2026 in the fixture")}" data-k="cal-today">${T("Today")}</button><button class="ibtn" data-act="toast" data-msg="${T("Next week (fixture shows one week)")}" aria-label="${T("Next")}" data-k="cal-next">${ic("chev-r", "s")}</button><b class="cal-range">${view === "month" ? T("December 2026") : "14 – 20 Dec 2026"}</b></div>
    <div class="row wrap"><div class="row wrap cal-filter" role="group" aria-label="${T("Agents shown")}">${A.S.agents.map((a) => `<button class="agent-chip" data-act="cal-hide" data-id="${a.id}" aria-pressed="${!hidden[a.id]}" data-k="cf-${a.id}" style="${hidden[a.id] ? "opacity:.45" : ""}">${av(a)}${esc(a.name)}</button>`).join("")}</div><div class="seg" role="group" aria-label="${T("View")}">${seg("week", "Week")}${seg("month", "Month")}${seg("agenda", "Agenda")}</div></div></div>`;
  let body = "";
  if (view === "week") {
    const H0 = 7, H1 = 22, PX = 46;
    body = `<div class="cal-week-wrap" tabindex="0" role="region" aria-label="${T("Week calendar")}"><div class="cal-week" style="--px:${PX}px;--hours:${H1 - H0}">
      <div class="cal-gutter"><div class="cal-dh"></div>${Array.from({ length: H1 - H0 }, (_, i) => `<div class="cal-hr">${hhmm(H0 + i)}</div>`).join("")}</div>
      ${DOWS.map((_, d) => { const dd = dayDate(d); const today = d === 0; const list = evs.filter((e) => e.day === d);
        return `<div class="cal-day ${today ? "today" : ""} ${d >= 5 ? "weekend" : ""}"><div class="cal-dh"><span>${T(dd.dow)}</span><b>${dd.date}</b></div><div class="cal-col">
          ${today ? `<div class="cal-now" style="top:${(9.5 - H0) * PX}px" aria-label="${T("Now")} 09:30"><i></i></div>` : ""}
          ${D.quotaMarks.filter((q) => q.day === d).map((q) => `<div class="cal-quota" style="top:${(q.time - H0) * PX}px" title="${esc(q.label)} ${hhmm(q.time)}"><span>${ic("gauge", "xs")}${esc(q.label)} · ${hhmm(q.time)}</span></div>`).join("")}
          ${list.map((e) => `<button class="cal-ev ${e.status} ${e.dur < 0.75 ? "short" : ""}" style="top:${(e.start - H0) * PX}px;height:${Math.max(24, e.dur * PX - 3)}px;--ac:${agentColor(e.agent)}" data-act="event-open" data-id="${e.id}" data-k="ev-${e.id}" aria-label="${esc(e.title)}, ${T(dd.dow)} ${hhmm(e.start)}, ${T((EV_ST[e.status] || EV_ST.planned)[2])}"><span class="cal-ev-t">${e.status === "overdue" ? ic("alert", "xs") : e.status === "done" ? ic("check", "xs") : e.status === "blocked" ? ic("alert", "xs") : ""}${esc(e.title)}</span><span class="cal-ev-m">${hhmm(e.start)} · ${e.agent ? esc(A.agent(e.agent).name) : T("System")}${e.kind === "recurring" ? " · ↻" : ""}</span></button>`).join("")}
        </div></div>`; }).join("")}</div></div>`;
  }
  if (view === "month") {
    const all = monthEvents().filter((e) => !hidden[e.agent || "system"]);
    body = `<div class="cal-month" role="grid" aria-label="${T("Month calendar")}"><div class="cal-mh" role="row">${DOWS.map((d) => `<div role="columnheader">${T(d)}</div>`).join("")}</div>${Array.from({ length: 5 }, (_, w) => `<div class="cal-mrow" role="row">${Array.from({ length: 7 }, (_, d) => { const off = -14 + w * 7 + d; const dd = dayDate(off); const list = all.filter((e) => e.day === off).sort((a, b) => a.start - b.start);
      return `<div class="cal-cell ${off === 0 ? "today" : ""} ${dd.month !== 11 ? "out" : ""}" role="gridcell"><span class="cal-n">${dd.date}</span>${list.slice(0, 3).map((e) => `<button class="cal-chip ${e.status}" style="--ac:${agentColor(e.agent)}" data-act="event-open" data-id="${e.id}" data-k="mev-${e.id}" title="${esc(e.title)}">${hhmm(e.start)} ${esc(e.title)}</button>`).join("")}${list.length > 3 ? `<span class="xs faint">+${list.length - 3} ${T("more")}</span>` : ""}</div>`; }).join("")}</div>`).join("")}</div>`;
  }
  if (view === "agenda") {
    body = `<div class="card">${DOWS.map((_, d) => { const list = evs.filter((e) => e.day === d).sort((a, b) => a.start - b.start); if (!list.length) return ""; const dd = dayDate(d);
      return `<div class="agenda-day"><div class="agenda-h">${T(dd.dow)} ${dd.date} Dec${d === 0 ? ` · <b>${T("Today")}</b>` : ""}</div><div class="list">${list.map((e) => `<button class="li" data-act="event-open" data-id="${e.id}" data-k="ag-${e.id}"><span class="mono small nowrap" style="width:44px">${hhmm(e.start)}</span><span class="agenda-bar" style="background:${agentColor(e.agent)}"></span><span class="stack"><span class="t">${esc(e.title)}</span><span class="xs faint">${e.agent ? esc(A.agent(e.agent).name) : T("System")} · ${e.kind === "recurring" ? T("recurring") : T("dated task")}${e.estimate ? " · " + esc(e.estimate) : ""}</span></span>${evSt(e.status)}</button>`).join("")}</div></div>`; }).join("")}</div>`;
  }
  const attention = A.S.events.filter((e) => ["overdue", "blocked"].includes(e.status));
  return `<div class="page-scroll"><div class="page wide-page">${head}${attention.length ? `<div class="notice warn" style="margin-bottom:14px">${ic("alert", "s")}<span class="grow"><b>${attention.length} ${T(attention.length === 1 ? "item needs attention" : "items need attention")}:</b> ${attention.map((e) => `<button class="linklike" data-act="event-open" data-id="${e.id}" data-k="att-${e.id}">${esc(e.title)}</button>`).join(" · ")}</span></div>` : ""}
    <div class="card cal-card">${toolbar}${body}</div>
    <div class="legend mt-12"><span><i style="background:var(--ok)"></i>${T("Done")}</span><span><i style="background:var(--err)"></i>${T("Overdue")}</span><span><i style="background:var(--warn)"></i>${T("Needs reassignment")}</span><span>↻ ${T("recurring")}</span><span>${ic("gauge", "xs")} ${T("quota reset")}</span></div></div></div>`;
}

/* ---------- Event drawer and new dated task ---------- */
function layerExtra() {
  let h = "";
  if (ui.drawer === "event") { const e = A.S.events.find((x) => x.id === ui.evt) || monthEvents().find((x) => x.id === ui.evt); if (!e) return "";
    const dd = dayDate(e.day); const live = A.S.events.includes(e);
    h += `<div class="overlay" style="background:transparent;padding:0" data-act="overlay-x"></div><aside class="drawer" role="dialog" aria-modal="true" aria-labelledby="ev-h"><div class="dh"><span class="cal-swatch" style="background:${agentColor(e.agent)}"></span><h2 id="ev-h">${esc(e.title)}</h2><button class="ibtn sm" data-act="overlay-close" aria-label="${T("Close")}" data-k="ev-close">${ic("x", "s")}</button></div>
      <div class="dbody" style="padding:16px;display:grid;gap:14px">${evSt(e.status)}
        <dl class="kv"><dt>${T("When")}</dt><dd>${T(dd.dow)} ${dd.date} Dec · ${hhmm(e.start)}–${hhmm(e.start + e.dur)} (GMT+7)</dd><dt>${T("Agent")}</dt><dd>${e.agent ? achip(e.agent) : T("System")}</dd><dt>${T("Type")}</dt><dd>${e.kind === "recurring" ? T("Recurring occurrence") : e.kind === "system" ? T("System job") : T("Dated task")}</dd>${e.project ? `<dt>${T("Project")}</dt><dd>${esc(pname(e.project))}</dd>` : ""}${e.due ? `<dt>${T("Due")}</dt><dd>${esc(e.due)}</dd>` : ""}${e.estimate ? `<dt>${T("Estimate")}</dt><dd>${esc(e.estimate)}</dd>` : ""}</dl>
        ${e.note ? `<div class="notice ${e.status === "overdue" ? "err" : e.status === "blocked" ? "warn" : "info"}">${ic("info", "s")}<span class="grow">${esc(e.note)}</span></div>` : ""}
        ${live ? `<label class="field"><span>${T("If the laptop is off at this time")}</span><select class="input" data-act-change="ev-policy" data-id="${e.id}" data-k="ev-policy">${POLICIES.map(([v, l]) => `<option value="${v}" ${e.policy === v ? "selected" : ""}>${T(l)}</option>`).join("")}</select></label><p class="hint">${T("Grace window: 12 h for daily, 3 days for weekly. Catch-up runs go through the normal quota router, at most 2 at a time.")}</p>
        <div class="row wrap"><button class="btn primary" data-act="ev-run" data-id="${e.id}" data-k="ev-run">${ic("play", "xs")}${T("Run now")}</button><button class="btn" data-act="ev-move" data-id="${e.id}" data-k="ev-move">${ic("cal", "xs")}${T("Move to tomorrow")}</button><button class="btn ghost" data-act="ev-skip" data-id="${e.id}" data-k="ev-skip">${T("Skip")}</button></div>` : `<p class="small faint">${T("Generated from the recurring policy.")}</p>`}
        ${e.schedule ? `<a class="small" href="#/schedules/${e.schedule}" data-k="ev-policy-link">${T("Open recurring policy")}</a>` : ""}</div></aside>`; }
  if (ui.overlay === "newevent") h += `<div class="overlay" data-act="overlay-x"><form class="dialog" role="dialog" aria-modal="true" aria-labelledby="ne-h" onsubmit="return false"><h2 id="ne-h">${T("New dated task")}</h2><div class="db">
      <label class="field"><span>${T("Task")}</span><input class="input" id="ne-title" data-k="ne-title" value="Tổng hợp doanh thu tuần cho cuộc họp thứ Hai"></label>
      <div class="grid c2"><label class="field"><span>${T("Agent")}</span><select class="input" id="ne-agent" data-k="ne-agent">${A.S.agents.map((a) => `<option value="${a.id}" ${a.id === "writer" ? "selected" : ""}>${esc(a.name)}</option>`).join("")}</select></label>
      <label class="field"><span>${T("Day")}</span><select class="input" id="ne-day" data-k="ne-day">${DOWS.map((d, i) => `<option value="${i}" ${i === 6 ? "selected" : ""}>${T(d)} ${dayDate(i).date} Dec</option>`).join("")}</select></label></div>
      <div class="grid c2"><label class="field"><span>${T("Start")}</span><select class="input" id="ne-start" data-k="ne-start">${[8, 9, 10, 14, 16, 18, 20].map((h) => `<option value="${h}" ${h === 18 ? "selected" : ""}>${hhmm(h)}</option>`).join("")}</select></label>
      <label class="field"><span>${T("If the laptop is off")}</span><select class="input" id="ne-policy" data-k="ne-policy">${POLICIES.map(([v, l]) => `<option value="${v}">${T(l)}</option>`).join("")}</select></label></div>
      <p class="hint">${T("Tip: you can also say it in Chat — “Friday 17:00, Writer drafts the weekly report”.")}</p></div>
      <div class="df"><button class="btn" data-act="overlay-close" data-k="ne-cancel">${T("Cancel")}</button><button class="btn primary" data-act="event-create" data-k="ne-create">${T("Add to calendar")}</button></div></form></div>`;
  return h;
}

const EXTRA_ACTIONS = {
  "away-dismiss": () => { A.ops.dismissAway(); ui.restore = "nav-new"; },
  "away-act": (el) => { A.ops.awayAction(el.dataset.id, el.dataset.a); ui.restore = "away-x"; toast(T("Done · recorded in Activity")); },
  "cal-hide": (el) => { ui.calHide = ui.calHide || {}; ui.calHide[el.dataset.id] = !ui.calHide[el.dataset.id]; ui.restore = el.dataset.k; render(); },
  "event-open": (el) => { ui.drawer = "event"; ui.evt = el.dataset.id; ui.opener = el.dataset.k; renderLayer(); const b = document.querySelector('[data-k="ev-close"]'); if (b) b.focus(); },
  "ev-run": (el) => { A.ops.eventAction(el.dataset.id, "run"); renderLayer(); toast(T("Started · it appears in Chat and Activity")); },
  "ev-skip": (el) => { A.ops.eventAction(el.dataset.id, "skip"); renderLayer(); },
  "ev-move": (el) => { const e = A.S.events.find((x) => x.id === el.dataset.id); A.ops.eventAction(e.id, "move", { day: Math.min(6, e.day + 1), start: e.start }); renderLayer(); toast(T("Moved to the next day")); },
  "new-event": (el) => { ui.overlay = "newevent"; ui.opener = el.dataset.k; renderLayer(); document.getElementById("ne-title").focus(); },
  "event-create": () => { const g = (id) => document.getElementById(id).value; A.ops.addEvent({ title: g("ne-title"), agent: g("ne-agent"), day: Number(g("ne-day")), start: Number(g("ne-start")), dur: 1, policy: g("ne-policy"), project: G.project }); closeLayer(false); toast(T("Added to the calendar")); }
};
