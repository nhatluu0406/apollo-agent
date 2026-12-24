//! Reviewed report composer scenes (WF1.2): the workflow choice, the labelled Writer and Reviewer
//! pickers with eligibility, the report name, a refusal that keeps the draft, the exact attempt with
//! its steps, and the unavailable, empty and failed-read states. `workspace_bridge.js` stands in for
//! `profiles_list` and the `submit_report` intent. Nothing here ships.

use std::path::Path;

use serde_json::{json, Value};

use super::*;

const RUN: &str = "e0000000-0000-4000-8000-0000000000a1";
const TASK: &str = "e0000000-0000-4000-8000-0000000000a2";
const DOC: &str = "e0000000-0000-4000-8000-0000000000a3";
const COLLECTION: &str = "e0000000-0000-4000-8000-0000000000a4";
const DIGEST: &str = "4f8b42c22dd3729b519ba6f68d2da7cc5b2d606d05daed5ad5128cc03e6c6358";
const LONG_NAME: &str = "Claude Code reviewer for the quarterly retention and transport policy comparison of the finance team";

fn item(id: &str, name: &str, kind: &str, readiness: &str, enabled: bool) -> Value {
    json!({
        "profile": {
            "profile_id": id,
            "profile_revision": 3,
            "display_name": name,
            "role_label": "general",
            "adapter_kind": kind,
            "destination_id": if kind == "cli:codex" { "openai.codex.cli" } else if kind == "cli:claude" { "anthropic.claude.cli" } else { "openai.api.responses" },
            "connection_id": if kind.starts_with("cloud:") { json!("conn-a") } else { Value::Null },
            "requested_model": null,
            "credential_configured": kind.starts_with("cloud:"),
            "budget_scope": format!("{kind}-scope"),
            "tool_policy": "disabled",
            "bounds": { "timeout_ms": 120000, "max_output_tokens": null, "sub_caps": null },
            "enabled": enabled,
        },
        "readiness_state": readiness,
    })
}

fn profiles() -> Value {
    json!([
        item("codex-writer", "Codex writer", "cli:codex", "fresh", true),
        item("claude-reviewer", LONG_NAME, "cli:claude", "fresh", true),
        item("cold", "Unchecked", "cli:agy", "unknown", true),
        item("off", "Turned off", "cli:codex", "fresh", false),
        item("cloud", "OpenAI API", "cloud:openai", "fresh", true),
    ])
}

/// The exact attempt that the settled send names: its summary and its snapshot with both steps.
fn report_run(fixture: &ApiFixture) {
    let mut summary = settled_run(RUN.parse().unwrap());
    summary["task_id"] = json!(TASK);
    summary["goal"] = json!("Review the retention change");
    summary["submitted_source_ids"] = json!(["policy", "policy-new"]);
    fixture.reply(
        &format!("/v1/run-summaries/{RUN}"),
        Reply::Json(200, json!({ "data": summary })),
    );
    let step = |name: &str, profile: &str| json!({ "step": name, "profile_id": profile, "profile_revision": 3, "destination_id": "openai.codex.cli", "approved_revision": 1, "budget_scope": "cli:codex", "state": "succeeded", "input_sha256": DIGEST, "output_sha256": DIGEST, "receipt_sha256": DIGEST, "consumes": null });
    let snapshot = json!({ "data": {
        "task_id": TASK, "run_id": RUN, "attempt_number": 1, "parent_run_id": null, "state": "succeeded",
        "cancel_requested": false, "cursor_seq": 9, "min_retained_seq": 1, "decision": null, "outcome": null,
        "execution": null,
        "workflow": {
            "kind": "reviewed_report",
            "report": { "path": "reports/retention-review.md" },
            "spend": { "max_cost_micros_usd": null, "max_total_tokens": null, "max_requests": 2 },
            "destinations": [],
            "steps": [step("write", "codex-writer"), step("review", "claude-reviewer")],
            "checks": [],
            "verdict": "approve",
            "published": { "collection_id": COLLECTION, "document_id": DOC, "revision": 1, "sha256": DIGEST },
        },
    }});
    fixture.reply(&format!("/v1/runs/{RUN}"), Reply::Json(200, snapshot));
}

/// The project with two notes, so a report can name both.
fn two_notes(fixture: &ApiFixture) {
    project_with_source(fixture);
    let source = |id: &str, file: &str| json!({ "project_id": "fixture-notes", "source_id": id, "path": format!("C:\\fixture\\notes\\{file}"), "grant_active": true, "registration_rev": 1, "created_at": STAMP, "updated_at": STAMP });
    let sources = json!({ "data": { "project_id": "fixture-notes", "sources": [source("policy", "policy.md"), source("policy-new", "policy-new.md")] } });
    fixture.reply(
        "/v1/projects/fixture-notes/sources",
        Reply::Json(200, sources),
    );
}

fn advertise(fixture: &ApiFixture, reviewed_report: bool) {
    let capabilities = json!({ "data": {
        "protocol_version": { "major": 1, "minor": 0 },
        "features": { "projects": true, "run_summaries": true, "workspace": true, "documents": false, "reviewed_report": reviewed_report },
        "limits": { "max_request_bytes": 65536 },
    }});
    fixture.reply("/v1/capabilities", Reply::Json(200, capabilities));
}

fn report_scene(
    dir: &Path,
    reviewed_report: bool,
    cfg: Value,
    body: impl FnOnce(&Ui) + Send + 'static,
) {
    scene_with(
        dir,
        move |fixture| advertise(fixture, reviewed_report),
        |fixture| {
            two_notes(fixture);
            report_run(fixture);
            surfaces(fixture, vec![], vec![], vec![]);
        },
        move |ui| {
            ui.wait("document.getElementById('app').dataset.state");
            english(ui);
            install(ui, &cfg);
            ui.wait("document.querySelector('[data-k=\"workflow-comparison\"]')");
            body(ui);
        },
    );
}

fn cfg(profiles: Value, send: Value) -> Value {
    let mut cfg = files::ready_cfg();
    cfg["profiles"] = profiles;
    cfg["send"] = send;
    cfg
}

fn type_in(ui: &Ui, key: &str, text: &str) {
    ui.eval(&format!(
        "(() => {{ const f = document.querySelector('[data-k=\"{key}\"]'); f.value = {text}; f.dispatchEvent(new Event('input', {{ bubbles: true }})); f.dispatchEvent(new Event('change', {{ bubbles: true }})); }})(), true",
        text = json!(text)
    ));
}

fn choose(ui: &Ui, key: &str, value: &str) {
    ui.wait(&format!("document.querySelector('[data-k=\"{key}\"]')"));
    ui.eval(&format!(
        "(() => {{ const s = document.querySelector('[data-k=\"{key}\"]'); s.value = '{value}'; s.dispatchEvent(new Event('change', {{ bubbles: true }})); }})(), true"
    ));
    ui.wait(&format!(
        "document.querySelector('[data-k=\"{key}\"]').value === '{value}'"
    ));
}

fn reasons(ui: &Ui, key: &str) -> Value {
    ui.eval(&format!(
        "Object.fromEntries([...document.querySelectorAll('[data-k=\"{key}\"] option')].filter((o) => o.value).map((o) => [o.value, o.disabled ? o.dataset.reason : null]))"
    ))
}

fn send_disabled(ui: &Ui) -> bool {
    ui.eval("document.querySelector('[data-k=\"send\"]').disabled") == true
}

/// One refused Send: how the bridge stand-in refuses it, where focus must land and what it says.
struct Refusal {
    code: &'static str,
    focus: &'static str,
    en: &'static str,
    vi: &'static str,
}

const PATH_OCCUPIED: Refusal = Refusal {
    code: "path_occupied",
    focus: "report-path",
    en: "A report with this name already exists. Choose another name.",
    vi: "Đã có báo cáo trùng tên này. Hãy chọn tên khác.",
};
const READINESS_STALE: Refusal = Refusal {
    code: "readiness_stale",
    focus: "report-writer",
    en: "A chosen profile's check is too old. Check it again, then send.",
    vi: "Lần kiểm tra của một hồ sơ đã chọn đã quá cũ. Hãy kiểm tra lại rồi gửi.",
};
const USAGE_CAP: Refusal = Refusal {
    code: "usage_cap_reached",
    focus: "send",
    en: "Sending this would pass a usage limit, so nothing was sent.",
    vi: "Gửi yêu cầu này sẽ vượt giới hạn sử dụng nên chưa có gì được gửi.",
};
/// Revoked access while sending a report: the reason sits under the goal, which keeps the draft.
const GRANT_REVOKED: Refusal = Refusal {
    code: "grant_revoked",
    focus: "goal",
    en: "Access to these notes was revoked.",
    vi: "Quyền truy cập các ghi chú này đã bị thu hồi.",
};
/// A code with its own owner-facing text elsewhere: the notice shows the announced sentence.
const SCOPE_ESCAPE: Refusal = Refusal {
    code: "scope_escape",
    focus: "send",
    en: "Apollo could not finish this.",
    vi: "Apollo không thể hoàn tất việc này.",
};
const NO_WORKSPACE: Refusal = Refusal {
    code: "workspace_unselected",
    focus: "submit-storage",
    en: "Choose where Apollo keeps documents in Settings, Storage first.",
    vi: "Hãy chọn nơi Apollo giữ tài liệu trong Cài đặt, Lưu trữ trước.",
};

impl Refusal {
    /// Every following send is refused with this code.
    fn arm(&self, ui: &Ui) {
        let send =
            json!({ "submit_report": [{ "state": "rejected", "error": { "code": self.code } }] });
        set(ui, "send", send);
    }

    /// Send from the top of the page with no earlier refusal on screen, then check the answer.
    fn send(&self, ui: &Ui, lang: &str, at: &str) {
        // Choosing the workflow again drops the last refusal and keeps the draft.
        ui.click("workflow-reviewed_report");
        ui.wait("!document.querySelector('[data-k=\"submit-error\"]') && !document.querySelector('[data-k=\"send\"]').disabled");
        ui.eval("document.getElementById('announce').textContent = '', document.querySelector('.view').scrollTop = 0, true");
        ui.click("send");
        ui.wait(&format!(
            "document.querySelector('[data-k=\"submit-error\"][data-error=\"{}\"]')",
            self.code
        ));
        ui.wait_focus(self.focus);
        self.visible(ui, lang, at);
        let sentence = json!(if lang == "vi" { self.vi } else { self.en });
        ui.wait(&format!(
            "document.getElementById('announce').textContent === {sentence}"
        ));
    }

    /// The whole reason and the focused control lie inside the view on both axes, and the reason
    /// describes a focused field.
    fn visible(&self, ui: &Ui, lang: &str, at: &str) {
        let shown = ui.eval(
            "(() => {
               const view = document.querySelector('.view');
               const v = view.getBoundingClientRect();
               const right = Math.min(v.left + view.clientWidth, innerWidth), bottom = Math.min(v.top + view.clientHeight, innerHeight);
               const inside = (e) => { const r = e.getBoundingClientRect();
                 return r.width > 0 && r.height > 0 && r.left >= v.left - 1 && r.right <= right + 1 && r.top >= v.top - 1 && r.bottom <= bottom + 1; };
               const notice = document.querySelector('[data-k=\"submit-error\"]');
               const active = document.activeElement;
               return { notices: document.querySelectorAll('[data-k=\"submit-error\"]').length,
                        notice: inside(notice), focus: inside(active), focused: active.dataset.k ?? null,
                        text: notice.querySelector('.grow > span').textContent,
                        tied: notice.contains(active) || (active.getAttribute('aria-describedby') ?? '').split(' ').includes(notice.id) };
             })()",
        );
        let text = if lang == "vi" { self.vi } else { self.en };
        assert_eq!(
            shown,
            json!({ "notices": 1, "notice": true, "focus": true, "focused": self.focus, "text": text, "tied": true }),
            "{} at {at}",
            self.code
        );
    }

    /// A fresh refusal at every matrix width in both languages. The matrix's own controls and
    /// resizes move focus and reflow the page, so one refusal cannot stand for all of them. With
    /// `name`, both themes run and each of the 16 cells is captured as the refusal left it. Without
    /// it only Light runs, because a theme does not change the layout.
    fn matrix(&self, ui: &Ui, name: Option<&str>) {
        self.arm(ui);
        let folder = name
            .and_then(|_| std::env::var_os("APOLLO_FRONTEND_CAPTURES"))
            .map(std::path::PathBuf::from);
        if let Some(folder) = &folder {
            std::fs::create_dir_all(folder).unwrap();
        }
        let themes: &[&str] = if name.is_some() {
            &["light", "dark"]
        } else {
            &["light"]
        };
        let was = ui.text("document.documentElement.dataset.theme");
        for lang in ["en", "vi"] {
            for &theme in themes {
                show(ui, lang, theme);
                for width in WIDTHS {
                    let at = format!("{width} {theme} {lang}");
                    ui.fits(width);
                    activity_entry(ui, lang);
                    self.send(ui, lang, &at);
                    // The refusal itself must not widen the page.
                    ui.fits(width);
                    if let (Some(folder), Some(name)) = (&folder, name) {
                        ui.0.window
                            .set_size(tauri::LogicalSize::new(width, 760.0))
                            .unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        self.visible(ui, lang, &at);
                        write_cell(ui, folder, name, width, theme, lang);
                    }
                }
            }
        }
        show(ui, "en", &was);
    }
}

fn focused(ui: &Ui) -> Value {
    ui.eval("document.activeElement?.dataset?.k ?? null")
}

/// The next `intent_send` waits for `window.__release()`.
fn hold_send(ui: &Ui) {
    let held = ui.0.settle(
        "import('./js/bridge.js').then(({ bridge }) => { const real = bridge.intentSend; delete window.__release;
           bridge.intentSend = (id) => new Promise((resolve) => { window.__release = () => { bridge.intentSend = real; resolve(real(id)); }; }); })",
    );
    assert!(held.get("ok").is_some(), "{held}");
}

/// A refusal that arrives after the owner moved on is announced and moves nothing: neither on
/// another page nor to another control of the same page.
fn late_refusals(ui: &Ui) {
    PATH_OCCUPIED.arm(ui);
    let announced = format!(
        "document.getElementById('announce').textContent === {}",
        json!(PATH_OCCUPIED.en)
    );
    for leave in [true, false] {
        ui.click("workflow-reviewed_report");
        ui.wait("!document.querySelector('[data-k=\"submit-error\"]') && !document.querySelector('[data-k=\"send\"]').disabled");
        ui.eval("document.getElementById('announce').textContent = '', true");
        hold_send(ui);
        ui.click("send");
        ui.wait("window.__release");
        if leave {
            ui.eval("location.hash = '#/settings', true");
            ui.wait("!document.querySelector('.composer')");
        } else {
            ui.eval("document.querySelector('[data-k=\"pref-lang\"]').focus(), true");
        }
        let before = focused(ui);
        assert!(before.is_string(), "focus has a place to stay: {before}");
        ui.eval("window.__release(), true");
        ui.wait(&announced);
        assert_eq!(
            focused(ui),
            before,
            "a late refusal took focus, left: {leave}"
        );
        if leave {
            // Back on Home the reason still stands at its field, without taking focus.
            ui.eval("location.hash = '#/home', true");
            ui.wait("document.querySelector('[data-field=\"report-path\"] [data-error=\"path_occupied\"]')");
            assert_ne!(focused(ui), json!("report-path"));
        }
    }
}

/// A reviewed report is the default where the runner offers it, and Compare notes is an explicit
/// choice. The report fills in the only two eligible profiles and a name from the request, refuses
/// an invalid name, keeps the choices across navigation and a refusal, and opens the exact attempt.
pub(crate) fn composer(dir: &Path) {
    let admission = json!({ "task_id": TASK, "run_id": RUN, "attempt_number": 1, "state": "queued", "replayed": false });
    let send = json!({ "submit_report": [
        { "state": "rejected", "error": { "code": "path_occupied" } },
    ] });
    let accepted = json!({ "submit_report": [{ "state": "settled", "data": admission }] });
    report_scene(dir, true, cfg(profiles(), send), |ui| {
        ui.wait("location.hash === '#/home'");
        ui.wait("document.querySelector('[data-k=\"workflow-reviewed_report\"]')?.getAttribute('aria-pressed') === 'true'");
        assert_eq!(ui.text("document.querySelector('[data-k=\"workflow-comparison\"]').getAttribute('aria-pressed')"), "false");
        type_in(ui, "goal", "Review the retention change");
        // Compare notes is one click away and drops the report fields.
        ui.click("workflow-comparison");
        ui.wait("!document.querySelector('[data-report]')");
        ui.click("workflow-reviewed_report");
        ui.wait(
            "document.querySelector('[data-k=\"report-writer\"] option[value=\"codex-writer\"]')",
        );
        ui.wait_focus("workflow-reviewed_report");
        assert!(calls(ui, "profiles_list") >= 1);
        // Labelled pickers: each select has its own label.
        for role in ["writer", "reviewer"] {
            assert_eq!(
                ui.eval(&format!(
                    "document.querySelector('label[for=\"report-{role}\"]').textContent"
                )),
                json!(if role == "writer" {
                    "Writer"
                } else {
                    "Reviewer"
                })
            );
        }
        assert_eq!(
            reasons(ui, "report-writer"),
            json!({ "codex-writer": null, "claude-reviewer": null, "cold": "readiness", "off": "disabled", "cloud": "metered" })
        );
        // The only two eligible profiles fill the roles, by their names.
        ui.wait("document.querySelector('[data-k=\"report-writer\"]').value === 'codex-writer'");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-reviewer\"]').value"),
            "claude-reviewer"
        );
        assert_eq!(
            reasons(ui, "report-reviewer")["codex-writer"],
            json!("same"),
            "the Writer cannot also review"
        );
        // The name follows the request until the owner types one.
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-path\"]').placeholder"),
            "review-the-retention-change.md"
        );
        ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
        type_in(ui, "report-path", "..\\escape.md");
        ui.wait("document.querySelector('[data-path-problem=\"invalid\"]')");
        assert!(send_disabled(ui));
        type_in(ui, "report-path", "reports/retention-review.md");
        ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
        // A report reads up to eight notes, and the hint about a second note does not apply.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-hint=\"one\"]')"),
            false
        );
        // The notes list stays in the composer's flow, apart from the project menu.
        assert_eq!(
            ui.eval("(() => { const l = document.querySelector('.composer .picker .pick-list'); return getComputedStyle(l).position === 'static' && l.querySelectorAll('li').length === 2 && l.getBoundingClientRect().height > 40; })()"),
            true
        );
        // The notes carry their place in the request, lined up at the end of the row.
        assert_eq!(
            ui.eval("(() => { const tags = [...document.querySelectorAll('.composer .pick-list .tag')]; const right = tags.map((e) => Math.round(e.getBoundingClientRect().right)); return { text: tags.map((e) => e.textContent), aligned: new Set(right).size === 1 }; })()"),
            json!({ "text": ["Note 1", "Note 2"], "aligned": true })
        );
        // A closed select cuts a long name off, so the whole choice is written out below it.
        assert_eq!(
            ui.eval("[...document.querySelectorAll('[data-chosen]')].map((e) => e.textContent)"),
            json!([
                "Codex writer · Codex CLI · ready",
                format!("{LONG_NAME} · Claude Code · ready")
            ])
        );
        matrix(ui, "report-composer");

        // The draft and both selections survive navigation.
        ui.eval("location.hash = '#/settings', true");
        ui.wait(
            "document.querySelector('[data-view=\"settings\"]') || location.hash === '#/settings'",
        );
        ui.eval("location.hash = '#/home', true");
        ui.wait("document.querySelector('[data-k=\"report-writer\"]') && document.querySelector('[data-k=\"report-writer\"]').value === 'codex-writer'");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-reviewer\"]').value"),
            "claude-reviewer"
        );
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-path\"]').value"),
            "reports/retention-review.md"
        );

        // A recheck that cannot read the profiles refuses Send instead of trusting the cached list.
        let created = calls(ui, "intent_create");
        ui.eval("window.__fx.cfg.profilesError = { code: 'runner_unavailable', disposition: 'unavailable' }, true");
        ui.click("send");
        ui.wait("document.querySelector('[data-error=\"runner_unavailable\"]')");
        assert_eq!(
            calls(ui, "intent_create"),
            created,
            "no intent after a failed recheck"
        );
        // Sending again is what resolves it, so focus returns to Send with the reason above it.
        ui.wait_focus("send");
        ui.eval("delete window.__fx.cfg.profilesError, true");
        ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");

        // A refusal keeps the draft and says what to change. Send read the profiles again first.
        let before = calls(ui, "profiles_list");
        ui.click("send");
        ui.wait("document.querySelector('[data-error=\"path_occupied\"]')");
        assert!(
            calls(ui, "profiles_list") > before,
            "Send rechecks the profiles"
        );
        let text = visible_text(ui);
        assert!(
            text.contains("A report with this name already exists"),
            "{text}"
        );
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"goal\"]').value"),
            "Review the retention change"
        );
        assert_eq!(
            last_args(ui, "intent_create"),
            json!({ "kind": "submit_report", "payload": {
                "project_id": "fixture-notes",
                "goal": "Review the retention change",
                "source_ids": ["policy", "policy-new"],
                "workflow": {
                    "writer": { "profile_id": "codex-writer", "profile_revision": 3 },
                    "reviewer": { "profile_id": "claude-reviewer", "profile_revision": 3 },
                    "report": { "path": "reports/retention-review.md" },
                    "spend": { "max_cost_micros_usd": null, "max_total_tokens": null, "max_requests": 2 },
                },
            } })
        );
        // The refused name is marked at its own field until it is edited.
        ui.wait_focus("report-path");
        let marked =
            "document.querySelector('[data-k=\"report-path\"]').getAttribute('aria-invalid')";
        assert_eq!(ui.text(marked), "true");
        ui.eval("(() => { const f = document.querySelector('[data-k=\"report-path\"]'); f.dispatchEvent(new Event('input', { bubbles: true })); })(), true");
        assert_eq!(ui.text(marked), "false");
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"submit-error\"]')"),
            false,
            "typing answers the refusal at once"
        );

        // In view, focused and announced in full in every matrix cell. `states` covers the refusals
        // that belong elsewhere, so that each scene stays within its time limit.
        PATH_OCCUPIED.matrix(ui, Some("report-composer-error"));

        // The accepted send opens its exact attempt with both steps and the saved revision.
        set(ui, "send", accepted);
        type_in(ui, "report-path", "reports/retention-review-2.md");
        press(ui, "send");
        ui.wait(&format!("location.hash === '#/chat/{RUN}'"));
        ui.wait("document.querySelector('[data-section=\"report-steps\"] [data-published=\"1\"]')");
        assert_eq!(
            ui.eval("[...document.querySelectorAll('[data-step]')].map((s) => s.dataset.step + ':' + s.dataset.stepState)"),
            json!(["write:succeeded", "review:succeeded"])
        );
        let text = visible_text(ui);
        assert!(
            text.contains("Saved in Reports as reports/retention-review.md, revision 1."),
            "{text}"
        );
        assert!(
            text.contains("The Reviewer approved every claim."),
            "{text}"
        );
        // Files is off in this runner, so no Files link is offered.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"report-open-file\"]')"),
            false
        );
        matrix(ui, "report-attempt");
        // Home again: the workflow and profiles stay chosen, the used name and goal are cleared.
        ui.eval("location.hash = '#/home', true");
        ui.wait("document.querySelector('[data-k=\"report-path\"]')");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-path\"]').value"),
            ""
        );
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"goal\"]').value"),
            ""
        );
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"report-writer\"]').value"),
            "codex-writer"
        );
    });
}

/// The runner does not advertise the workflow: an actionable notice, and Compare notes still works.
pub(crate) fn unavailable(dir: &Path) {
    report_scene(dir, false, cfg(profiles(), json!({})), |ui| {
        type_in(ui, "goal", "Review the retention change");
        ui.click("workflow-reviewed_report");
        ui.wait("document.querySelector('[data-report=\"unavailable\"]')");
        assert_eq!(
            calls(ui, "profiles_list"),
            0,
            "no profiles are read without the feature"
        );
        assert!(send_disabled(ui), "an unavailable workflow is never sent");
        let text = visible_text(ui);
        assert!(
            text.contains("Reviewed reports are not available on this runner"),
            "{text}"
        );
        // The exact current sentence, so a capture of older copy cannot pass for this candidate.
        assert!(
            text.contains(
                "This version has no Writer or Reviewer adapter that Apollo has verified"
            ),
            "{text}"
        );
        matrix(ui, "report-unavailable");
        press(ui, "report-use-comparison");
        ui.wait_focus("workflow-comparison");
        assert_eq!(ui.text("document.querySelector('[data-k=\"workflow-comparison\"]').getAttribute('aria-pressed')"), "true");
        ui.wait("!document.querySelector('[data-k=\"send\"]').disabled");
    });
}

/// A failed profile read offers Read again. An empty list offers to set up the Codex agents.
/// Refusals that belong to a picker, to Send or to Settings lead there, and a late one moves nothing.
pub(crate) fn states(dir: &Path) {
    let mut config = cfg(json!([]), json!({}));
    config["profilesError"] = json!({ "code": "runner_unavailable", "disposition": "unavailable" });
    report_scene(dir, true, config, |ui| {
        ui.click("workflow-reviewed_report");
        ui.wait("document.querySelector('[data-k=\"report-profiles-error\"]')");
        let text = visible_text(ui);
        assert!(
            text.contains("Apollo could not read the profiles."),
            "{text}"
        );
        matrix(ui, "report-profiles-error");
        ui.eval("delete window.__fx.cfg.profilesError, true");
        press(ui, "report-profiles-retry");
        ui.wait("document.querySelector('[data-report=\"empty\"]')");
        let text = visible_text(ui);
        assert!(text.contains("No agent can write or review yet."), "{text}");
        ui.wait("document.querySelector('[data-agents] [data-k=\"agents-setup\"]')");
        // With the ordinary ZIP the production table qualifies no Codex build: setup creates both
        // profiles, the check says this version is not qualified, and nothing can be sent.
        type_in(ui, "goal", "Review the retention change");
        // As the runner answers for a signed-in codex-cli 0.172.0 and an empty table: the check
        // is fresh and the CLI looks ready, but admission would answer control_unverified.
        let unqualified = |id: &str| json!({ "profile_id": id, "readiness_state": "fresh", "capability_state": "ready", "sign_in_state": "signed_in" });
        let blocked = |id: &str, name: &str| {
            let mut entry = item(id, name, "cli:codex", "fresh", true);
            entry["blocked"] = json!("control_unverified");
            entry
        };
        set(
            ui,
            "agentsProfiles",
            json!([
                blocked("reviewer", "Codex reviewer"),
                blocked("writer", "Codex writer")
            ]),
        );
        set(
            ui,
            "agentsResult",
            json!({ "created": ["writer", "reviewer"], "profiles": [unqualified("writer"), unqualified("reviewer")] }),
        );
        press(ui, "agents-setup");
        ui.wait("document.querySelector('[data-agents-hint=\"unqualified\"]')");
        assert_eq!(calls(ui, "agents_setup"), 1);
        let text = visible_text(ui);
        assert!(text.contains("is not qualified for Apollo yet"), "{text}");
        assert!(
            !text.contains("codex login"),
            "a signed-in owner is not told to sign in: {text}"
        );
        assert!(send_disabled(ui));
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"goal\"]').value"),
            "Review the retention change"
        );
        ui.wait("document.querySelector('[data-k=\"agents-check\"]')");
        ui.wait_focus("agents-check");
        assert_eq!(
            reasons(ui, "report-writer"),
            json!({ "reviewer": "blocked", "writer": "blocked" }),
            "a fresh but blocked profile cannot be chosen"
        );
        matrix(ui, "report-agents-unqualified");
        // Check again probes the blocked profiles, not only the stale ones.
        press(ui, "agents-check");
        ui.wait("document.querySelector('[data-agents-hint=\"unqualified\"]')");
        assert_eq!(calls(ui, "profiles_check"), 1);
        matrix(ui, "report-profiles-empty");

        // Profiles added from the CLI meanwhile appear when the window gains focus.
        set(ui, "profiles", profiles());
        ui.eval("window.dispatchEvent(new Event('focus')), true");
        choose(ui, "report-writer", "codex-writer");
        choose(ui, "report-reviewer", "claude-reviewer");
        type_in(ui, "goal", "Review the retention change");
        type_in(ui, "report-path", "reports/retention-review.md");
        // A refusal goes to the picker, the Send button or the link that resolves it.
        READINESS_STALE.matrix(ui, None);
        USAGE_CAP.matrix(ui, None);
        NO_WORKSPACE.matrix(ui, None);
        late_refusals(ui);
        for refusal in [&SCOPE_ESCAPE, &GRANT_REVOKED] {
            refusal.arm(ui);
            refusal.send(ui, "en", "1280 light en");
        }
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"goal\"]').value"),
            "Review the retention change"
        );
    });
}

/// A report refused because the final grant was revoked: the composer falls back to the grant
/// composer, keeps the draft, shows and announces the reason under the goal with focus there, and
/// neither Send nor Enter can resend the refused intent; both ask for notes again.
pub(crate) fn revoked_final(dir: &Path) {
    let shared: std::sync::Arc<std::sync::Mutex<Option<ApiFixture>>> = Default::default();
    let keep = shared.clone();
    let config = cfg(profiles(), json!({}));
    scene_with(
        dir,
        move |fixture| advertise(fixture, true),
        move |fixture| {
            two_notes(fixture);
            report_run(fixture);
            surfaces(fixture, vec![], vec![], vec![]);
            *keep.lock().unwrap() = Some(fixture.clone());
        },
        move |ui| {
            ui.wait("document.getElementById('app').dataset.state");
            english(ui);
            install(ui, &config);
            ui.wait("document.querySelector('[data-k=\"workflow-comparison\"]')");
            ui.click("workflow-reviewed_report");
            choose(ui, "report-writer", "codex-writer");
            choose(ui, "report-reviewer", "claude-reviewer");
            type_in(ui, "goal", "Review the retention change");
            type_in(ui, "report-path", "reports/retention-review.md");
            GRANT_REVOKED.arm(ui);
            // The runner revoked the last note: its list now holds no active source.
            let fixture = shared.lock().unwrap().clone().unwrap();
            fixture.reply(
                "/v1/projects/fixture-notes/sources",
                Reply::Json(
                    200,
                    json!({ "data": { "project_id": "fixture-notes", "sources": [] } }),
                ),
            );
            ui.eval("document.getElementById('announce').textContent = '', true");
            press(ui, "send");
            ui.wait("document.querySelector('[data-composer=\"grant\"]')");
            ui.wait(&format!(
                "document.getElementById('announce').textContent === {}",
                json!(GRANT_REVOKED.en)
            ));
            ui.wait_focus("goal");
            let state = ui.eval(
                "(() => {
                   const goal = document.querySelector('[data-k=\"goal\"]');
                   const notice = document.querySelector('[data-k=\"submit-error\"]');
                   const ids = (goal.getAttribute('aria-describedby') ?? '').split(' ').filter(Boolean);
                   return { value: goal.value,
                            notice: notice ? notice.dataset.error : null,
                            text: notice?.querySelector('.grow > span')?.textContent ?? null,
                            dangling: ids.filter((id) => !document.getElementById(id)),
                            tied: notice !== null && ids.includes(notice.id),
                            pickers: !!document.querySelector('[data-k=\"report-writer\"]') };
                 })()",
            );
            assert_eq!(
                state,
                json!({ "value": "Review the retention change", "notice": "grant_revoked",
                        "text": GRANT_REVOKED.en, "dangling": [], "tied": true, "pickers": false }),
            );
            // No stale send: Enter in the goal and Send both ask for notes, never resend.
            let (created, sent) = (calls(ui, "intent_create"), calls(ui, "intent_send"));
            ui.eval("document.querySelector('[data-k=\"goal\"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })), true");
            ui.wait(
                "document.querySelector('[data-k=\"notes-choose\"], [data-k=\"folder-choose\"]')",
            );
            press(ui, "send");
            assert_eq!(calls(ui, "intent_create"), created, "no new intent");
            assert_eq!(
                calls(ui, "intent_send"),
                sent,
                "the refused intent is not resent"
            );
            assert_eq!(
                ui.text("document.querySelector('[data-k=\"goal\"]').value"),
                "Review the retention change"
            );
            matrix(ui, "report-revoked-final");
        },
    );
}
