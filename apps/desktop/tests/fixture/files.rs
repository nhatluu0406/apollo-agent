//! Files scenes (D2.6): Overview, the windowed Explorer over 1,444 synthetic files, exact revision
//! pages, conflict and restore, denied writes, Trash and the workspace gate. `files_bridge.js`
//! stands in for the document routes until F1.3 serves them. Nothing here ships.

use std::path::Path;

use serde_json::{json, Value};

use super::*;

const FILES_BRIDGE: &str = include_str!("files_bridge.js");
const DOCS: &str = "c0000000-0000-4000-8000-000000000004";
const RETENTION: &str = "d0000000-0000-4000-8000-000000000001";

pub(crate) fn ready_cfg() -> Value {
    json!({
        "status": status("ready", "complete", 1, Value::Null, json!([])),
        "checks": {}, "picks": [], "send": {},
    })
}

fn install_files(ui: &Ui, tweak: &str) {
    let source: Vec<&str> = FILES_BRIDGE
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let expression = source.join("\n");
    let installed = ui.0.settle(expression.trim().trim_end_matches(';'));
    assert_eq!(
        installed,
        json!({ "ok": "installed" }),
        "the files stand-in did not install"
    );
    if !tweak.is_empty() {
        ui.eval(&format!("(() => {{ {tweak} }})(), true"));
    }
    ui.eval("window.dispatchEvent(new Event('focus')), true");
}

/// A Files scene: the runner advertises documents, the folder is ready and the stand-ins answer.
pub(crate) fn files_scene(
    dir: &Path,
    cfg: Value,
    tweak: &'static str,
    body: impl FnOnce(&Ui) + Send + 'static,
) {
    ws_scene_with(dir, cfg, true, true, move |ui| {
        install_files(ui, tweak);
        ui.wait("document.querySelector('[data-k=\"nav-files\"]')");
        body(ui);
    });
}

fn fz_calls(ui: &Ui, command: &str) -> u64 {
    ui.eval(&format!(
        "window.__fz.calls.filter((c) => c.command === '{command}').length"
    ))
    .as_u64()
    .unwrap()
}

fn fz_last(ui: &Ui, command: &str) -> Value {
    ui.eval(&format!(
        "window.__fz.calls.filter((c) => c.command === '{command}').at(-1)?.args ?? null"
    ))
}

fn goto(ui: &Ui, hash: &str) {
    ui.eval(&format!("location.hash = '{hash}', true"));
    ui.wait(&format!("location.hash === '{hash}'"));
}

/// The Files entry exists only when documents are advertised. The Overview is a short landing page.
pub(crate) fn overview(dir: &Path) {
    files_scene(dir, ready_cfg(), "", |ui| {
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"nav-files\"]').getAttribute('href')"),
            "#/files"
        );
        goto(ui, "#/files");
        ui.wait("document.querySelector('[data-files=\"overview\"] [data-section=\"reports\"] [data-document]')");
        // Knowledge has its own screens: four places, no tree on the landing page.
        assert_eq!(
            ui.eval("document.querySelectorAll('[data-collection]').length"),
            4
        );
        assert_eq!(
            ui.eval("!!document.querySelector('[role=\"tree\"], .wlist')"),
            false
        );
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"reports\"] [data-document]').length"
            ),
            3
        );
        ui.wait("document.querySelector('[data-section=\"recent\"] [data-document]')");
        // Trashed documents stay out of Recent changes.
        assert!(!visible_text(ui).contains("Old plan"));
        matrix(ui, "files-overview");
        // Alt+digit reaches Files in sidebar order, after Activity.
        let key = ui.eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: '5', altKey: true, bubbles: true, cancelable: true })), true");
        let _ = key;
        goto(ui, "#/home");
        ui.eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: '5', altKey: true, bubbles: true, cancelable: true })), true");
        ui.wait("location.hash === '#/files'");
    });
}

/// 1,444 files in one collection: the list renders a window of rows, search is scoped to the folder
/// or to everything, sorting and keyboard movement keep the selection in view.
pub(crate) fn explorer_big(dir: &Path) {
    files_scene(dir, ready_cfg(), "", |ui| {
        goto(ui, &format!("#/files/c/{DOCS}"));
        ui.wait("document.querySelector('[data-files=\"explorer\"][data-state=\"ready\"]')");
        // Twelve area folders, then the hidden document, which is listed without a name or path
        // and never matches a search.
        assert_eq!(
            ui.text("document.querySelector('.wlist').dataset.rows"),
            "13"
        );
        assert!(ui
            .text("document.querySelector('[data-k=\"files-count\"]').textContent")
            .contains("13 items"));
        // Everything: a search that matches all of the 1,444 files.
        ui.eval(&format!(
            "location.hash = '#/files/c/{DOCS}?q=file-&scope=all', true"
        ));
        ui.wait("document.querySelector('.wlist')?.dataset.rows === '1444'");
        let rendered = ui
            .eval("document.querySelectorAll('.wlist [role=\"option\"]').length")
            .as_u64()
            .unwrap();
        assert!(rendered > 0 && rendered < 60, "{rendered} rows in the page");
        assert!(ui
            .text("document.querySelector('[data-k=\"files-count\"]').textContent")
            .contains("1444 matches of 1445 files"));
        // Pages came in order from the service: 1,444 files in eight pages.
        assert_eq!(fz_calls(ui, "documents_list"), 8);
        matrix(ui, "files-explorer-big");
        // Scrolling moves the window, and the last row is reachable by End.
        ui.eval("document.querySelector('.wlist').scrollTop = 44 * 1400, true");
        ui.wait("document.querySelector('[data-row][aria-posinset=\"1405\"]')");
        assert!(
            ui.eval("document.querySelectorAll('.wlist [role=\"option\"]').length")
                .as_u64()
                .unwrap()
                < 60
        );
        ui.eval("document.querySelector('.wlist').focus(), true");
        ui.eval("document.querySelector('.wlist').dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true, cancelable: true })), true");
        ui.wait("document.querySelector('[aria-posinset=\"1444\"][aria-selected=\"true\"]')");
        // Scope: this folder narrows the same search.
        ui.eval(&format!(
            "location.hash = '#/files/c/{DOCS}?dir=area-3/sub-3&q=file-', true"
        ));
        ui.wait("document.querySelector('.wlist')?.dataset.rows !== '1444'");
        let rows: u64 = ui
            .text("document.querySelector('.wlist').dataset.rows")
            .parse()
            .unwrap();
        assert!(rows > 0 && rows < 40, "{rows}");
        // Sorting by modified keeps folders first and toggles the order.
        ui.eval(&format!(
            "location.hash = '#/files/c/{DOCS}?dir=area-3', true"
        ));
        ui.wait("document.querySelector('[data-k=\"sort-modified\"]')");
        ui.click("sort-modified");
        ui.wait("location.hash.includes('sort=modified')");
        ui.click("sort-modified");
        ui.wait("location.hash.includes('desc=1')");
        // Selecting a file shows its preview; at 1280 it sits beside the list.
        ui.eval(&format!(
            "location.hash = '#/files/c/{DOCS}?dir=area-3/sub-3', true"
        ));
        ui.wait("document.querySelector('.wlist [role=\"option\"][data-row^=\"f:\"]')");
        ui.eval(
            "document.querySelector('.wlist [role=\"option\"][data-row^=\"f:\"]').click(), true",
        );
        ui.wait("document.querySelector('[data-k=\"xpreview\"] [data-content=\"ready\"]')");
        assert!(ui
            .text("document.querySelector('[data-k=\"xpreview\"]').textContent")
            .contains("Synthetic file"));
        matrix(ui, "files-explorer-preview");
    });
}

/// An exact revision link opens that revision by its digest. A digest that does not match is
/// shown as an error and the content is never requested.
pub(crate) fn revisions(dir: &Path) {
    files_scene(dir, ready_cfg(), "", |ui| {
        goto(ui, &format!("#/files/doc/{RETENTION}"));
        ui.wait("document.querySelector('[data-files=\"document\"][data-revision=\"4\"] [data-content=\"ready\"]')");
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"
            ),
            4
        );
        assert!(visible_text(ui).contains("90 days"));
        // The history names each author and links to its exact revision.
        let href =
            ui.text("document.querySelector('[data-k=\"rev-open-2\"]').getAttribute('href')");
        assert!(
            href.starts_with(&format!("#/files/doc/{RETENTION}/2?sha=")),
            "{href}"
        );
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"rev-task-2\"]').getAttribute('href')"),
            format!("#/chat/{}", "e0000000-0000-4000-8000-000000000001")
        );
        assert!(ui
            .text("document.querySelector('[data-revision=\"3\"]').textContent")
            .contains("Edited outside Apollo"));
        matrix(ui, "files-document");

        // The exact link of revision 2: an older revision, its own text, the exact digest asked for.
        ui.eval(&format!("location.hash = '{href}', true"));
        ui.wait("document.querySelector('[data-files=\"document\"][data-revision=\"2\"][data-exact=\"true\"] [data-content=\"ready\"]')");
        assert!(visible_text(ui).contains("An agent added a review."));
        assert!(visible_text(ui).contains("You are reading revision 2. The current revision is 4."));
        let sha = ui.text("document.querySelector('[data-k=\"rev-open-2\"]').getAttribute('href').split('sha=')[1]");
        assert_eq!(fz_last(ui, "revision_content_get")["sha256"], sha);
        // The authorship of revision 2 is listed with its author for each section.
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"authorship\"] [data-author]').length"
            ),
            2
        );
        matrix(ui, "files-revision-exact");

        // A link whose digest differs from the record: an error, and no content request.
        let before = fz_calls(ui, "revision_content_get");
        ui.eval(&format!(
            "location.hash = '#/files/doc/{RETENTION}/2?sha={}', true",
            "f".repeat(64)
        ));
        ui.wait("document.querySelector('[data-error=\"revision_mismatch\"]')");
        assert_eq!(fz_calls(ui, "revision_content_get"), before);
        assert_eq!(
            ui.eval("!!document.querySelector('[data-content=\"ready\"]')"),
            false
        );

        // An exact link to a revision on a later history page: its digest is checked against the record
        // first, so a wrong digest never asks for content, and the right one opens that revision.
        ui.eval("window.__fz.cfg.revPage = 2, true");
        ui.0.settle(&format!("import('./js/files.js').then((m) => {{ delete m.files.docsById['{RETENTION}']; return 'cleared'; }})"));
        goto(ui, "#/files");
        let before = fz_calls(ui, "revision_content_get");
        ui.eval(&format!(
            "location.hash = '#/files/doc/{RETENTION}/1?sha={}', true",
            "e".repeat(64)
        ));
        ui.wait("document.querySelector('[data-error=\"revision_mismatch\"]')");
        assert_eq!(
            fz_calls(ui, "revision_content_get"),
            before,
            "a wrong digest asked for content"
        );
        assert!(
            fz_calls(ui, "revisions_list") >= 2,
            "the history was paged to find the record"
        );
        ui.eval("window.__fz.cfg.revPage = null, true");
        // Restore revision 1 as a new revision on the current one.
        goto(ui, &format!("#/files/doc/{RETENTION}"));
        ui.wait("document.querySelector('[data-k=\"rev-restore-1\"]')");
        ui.click("rev-restore-1");
        ui.wait("document.querySelector('[role=\"dialog\"]')");
        assert!(ui
            .text("document.querySelector('[role=\"dialog\"]').textContent")
            .contains("Nothing is deleted"));
        ui.click("dialog-restore");
        ui.wait("location.hash.startsWith('#/files/doc/d0000000-0000-4000-8000-000000000001/5')");
        ui.wait("document.querySelector('[data-revision=\"5\"][data-section] .tag, [data-section=\"history\"] [data-revision=\"5\"]')");
        let created =
            ui.eval("window.__fz.calls.filter((c) => c.command === 'intent_create').at(-1).args");
        assert_eq!(created["kind"], "document_restore");
        assert_eq!(
            created["payload"],
            json!({ "document_id": RETENTION, "revision": 1, "expected_parent": 4 })
        );
        assert!(ui.text("document.querySelector('[data-section=\"history\"] [data-revision=\"5\"]').textContent").contains("Restored from 1"));
        // Nothing was deleted: five revisions.
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"
            ),
            5
        );
    });
}

/// A link names its document by identity, so a move and a new document at the old path change
/// nothing for it. A revision that is not in the history, a history that could not be read and
/// bytes that are not on disk are three different states with their own words.
pub(crate) fn link_states(dir: &Path) {
    let sha2 = format!("{:08x}{:08x}", 1, 2).repeat(4);
    let moved = format!(
        "window.__fz.move('{RETENTION}', 'archive/Retention.md'); \
         window.__fz.addDoc(50, 1, 'Retention.md', [{{ text: '# Retention\\n\\nA new document that reuses the name.\\n' }}]);"
    );
    let moved: &'static str = Box::leak(moved.into_boxed_str());
    files_scene(dir, ready_cfg(), moved, move |ui| {
        let reuse = "d0000000-0000-4000-8000-000000000050";
        // The old link still opens the original revision, by its identity and digest.
        goto(ui, &format!("#/files/doc/{RETENTION}/2?sha={sha2}"));
        ui.wait("document.querySelector('[data-files=\"document\"][data-revision=\"2\"][data-exact=\"true\"] [data-content=\"ready\"]')");
        assert!(visible_text(ui).contains("An agent added a review."));
        assert!(visible_text(ui).contains("archive/Retention.md"));
        assert!(!visible_text(ui).contains("reuses the name"));
        assert_eq!(
            fz_last(ui, "revision_content_get")["document_id"],
            RETENTION
        );
        matrix(ui, "files-moved-link");
        // The name now belongs to another document, with its own history.
        goto(ui, &format!("#/files/doc/{reuse}"));
        ui.wait("document.querySelector('[data-files=\"document\"][data-document=\"d0000000-0000-4000-8000-000000000050\"] [data-content=\"ready\"]')");
        assert!(visible_text(ui).contains("reuses the name"));
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"
            ),
            1
        );
        // A revision this document never had: its own state, with a way back to the current one.
        goto(ui, &format!("#/files/doc/{reuse}/7?sha={sha2}"));
        ui.wait("document.querySelector('[data-error=\"revision_missing\"]')");
        assert!(visible_text(ui).contains("no such revision in its history"));
        assert!(!visible_text(ui).contains("not on disk"));
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"open-current\"]')"),
            true
        );
        matrix(ui, "files-revision-missing");
    });
    // The history cannot be read: the document stays, the failure is its own, and Retry reads again.
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.historyError = 'internal_error'; window.__fz.cfg.historyErrorOnce = true;",
        |ui| {
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-history=\"error\"]')");
            assert!(visible_text(ui).contains("The history could not be read"));
            assert_eq!(
                ui.eval("!!document.querySelector('[data-document] [data-content]')"),
                true
            );
            assert!(!visible_text(ui).contains("no such revision"));
            matrix(ui, "files-history-failed");
            ui.click("history-retry");
            ui.wait("document.querySelectorAll('[data-section=\"history\"] [data-revision]').length === 4");
            assert_eq!(
                ui.eval("!!document.querySelector('[data-history=\"error\"]')"),
                false
            );
        },
    );
    // An exact link while the history cannot be read says so, never "no such revision".
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.historyError = 'internal_error';",
        |ui| {
            goto(
                ui,
                &format!(
                    "#/files/doc/{RETENTION}/2?sha={}",
                    format!("{:08x}{:08x}", 1, 2).repeat(4)
                ),
            );
            ui.wait("document.querySelector('[data-error=\"history_unavailable\"]')");
            assert!(visible_text(ui).contains("this revision is unknown for now"));
            assert!(!visible_text(ui).contains("no such revision"));
            assert_eq!(fz_calls(ui, "revision_content_get"), 0);
            ui.eval("window.__fz.cfg.historyError = null, true");
            ui.click("history-retry");
            ui.wait("document.querySelector('[data-files=\"document\"][data-revision=\"2\"] [data-content=\"ready\"]')");
        },
    );
}

/// A conflict keeps both versions and offers three equal choices. None is selected.
pub(crate) fn conflict(dir: &Path) {
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.conflictOnce = true;",
        |ui| {
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-k=\"doc-edit\"]')");
            ui.click("doc-edit");
            ui.wait("document.querySelector('[data-k=\"doc-text\"]')");
            ui.eval("(() => { const t = document.querySelector('[data-k=\"doc-text\"]'); t.value = '# Retention\\n\\nMy careful rewrite.\\n'; t.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("doc-save");
            ui.wait("document.querySelector('[data-conflict=\"revision_conflict\"]')");
            ui.wait_focus("conflict-title");
            // Both versions are on screen, the writer's and the head that won, and nothing is preselected.
            ui.wait("document.querySelector('[data-version=\"current\"]').textContent.includes('Someone else saved this first')");
            assert_eq!(
                ui.text("document.querySelector('[data-version=\"mine\"]').textContent"),
                "# Retention\n\nMy careful rewrite.\n"
            );
            assert_eq!(
                ui.eval("document.querySelectorAll('[data-conflict] .actions .btn').length"),
                3
            );
            assert_eq!(ui.eval("document.querySelectorAll('[data-conflict] .actions .btn.primary, [data-conflict] [aria-pressed=\"true\"]').length"), 0);
            // The write named the parent the owner saw.
            let write = ui
                .eval("window.__fz.calls.filter((c) => c.command === 'intent_create').at(-1).args");
            assert_eq!(write["payload"]["expected_parent"], 4);
            matrix(ui, "files-conflict");
            // Keep both: one new write on the head that won, with the current text and then the owner's.
            ui.click("conflict-both");
            ui.wait(
                "location.hash.startsWith('#/files/doc/d0000000-0000-4000-8000-000000000001/6')",
            );
            let written = ui
                .eval("window.__fz.calls.filter((c) => c.command === 'intent_create').at(-1).args");
            assert_eq!(written["kind"], "document_write");
            assert_eq!(written["payload"]["expected_parent"], 5);
            let text = written["payload"]["text"].as_str().unwrap();
            assert!(
                text.starts_with("# Retention\n\nSomeone else saved this first."),
                "{text}"
            );
            assert!(
                text.ends_with("## Your version\n\n# Retention\n\nMy careful rewrite.\n"),
                "{text}"
            );
            assert_eq!(ui.eval("window.__fz.calls.filter((c) => c.command === 'intent_create' && c.args.kind === 'document_create').length"), 0);
            ui.wait("document.querySelector('[data-content=\"ready\"]')");
            assert!(visible_text(ui).contains("My careful rewrite."));
        },
    );
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.conflictOnce = true;",
        |ui| {
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-k=\"doc-edit\"]')");
            ui.click("doc-edit");
            ui.eval("(() => { const t = document.querySelector('[data-k=\"doc-text\"]'); t.value = 'Mine wins'; t.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("doc-save");
            ui.wait("document.querySelector('[data-conflict]')");
            // Use my version writes on top of the head that won: nothing is overwritten.
            ui.click("conflict-mine");
            ui.wait(
                "location.hash.startsWith('#/files/doc/d0000000-0000-4000-8000-000000000001/6')",
            );
            let write = ui
                .eval("window.__fz.calls.filter((c) => c.command === 'intent_create').at(-1).args");
            assert_eq!(write["payload"]["expected_parent"], 5);
            ui.wait("document.querySelector('[data-content=\"ready\"]')");
            assert!(visible_text(ui).contains("Mine wins"));
            assert_eq!(ui.eval("document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"), 6);
        },
    );
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.conflictOnce = true;",
        |ui| {
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-k=\"doc-edit\"]')");
            ui.click("doc-edit");
            ui.eval("(() => { const t = document.querySelector('[data-k=\"doc-text\"]'); t.value = 'Dropped'; t.dispatchEvent(new Event('input', { bubbles: true })); })()");
            ui.click("doc-save");
            ui.wait("document.querySelector('[data-conflict]')");
            ui.click("conflict-current");
            ui.wait("!document.querySelector('[data-conflict]') && document.querySelector('[data-content=\"ready\"]')");
            assert!(visible_text(ui).contains("Someone else saved this first"));
            assert!(!visible_text(ui).contains("Dropped"));
        },
    );
}

/// A project source folder is read-only: the write actions are answered with one alert and no
/// request. Redaction, an unreadable revision and an unavailable folder keep names and history.
pub(crate) fn denied(dir: &Path) {
    files_scene(dir, ready_cfg(), "", |ui| {
        goto(ui, &format!("#/files/c/{DOCS}"));
        ui.wait("document.querySelector('[data-source-folder]')");
        assert!(visible_text(ui).contains("Apollo can read these notes but cannot change them."));
        let intents = fz_calls(ui, "intent_create");
        ui.click("source-new");
        ui.wait("document.querySelector('[data-denied=\"new\"]')");
        ui.wait_focus("denied-alert");
        assert!(visible_text(ui).contains("New document was not done"));
        assert!(visible_text(ui).contains("this folder is a project source"));
        ui.click("source-delete");
        ui.wait("document.querySelector('[data-denied=\"delete\"]')");
        assert_eq!(fz_calls(ui, "intent_create"), intents);
        assert_eq!(
            ui.eval("document.querySelectorAll('[data-denied]').length"),
            1
        );
        matrix(ui, "files-denied");
    });
    // Access ended: the hidden document shows no name or text.
    files_scene(dir, ready_cfg(), "", |ui| {
        goto(
            ui,
            &format!("#/files/doc/d0000000-0000-4000-8000-{:012}", 100 + 1444),
        );
        ui.wait("document.querySelector('[data-redacted]')");
        assert!(visible_text(ui).contains("Hidden document"));
        assert_eq!(
            ui.eval("!!document.querySelector('[data-content=\"ready\"]')"),
            false
        );
    });
    // The folder is unavailable: the list and history read, the content explains.
    let mut cfg = ready_cfg();
    cfg["status"] = status("unavailable", "complete", 1, json!("missing"), json!([]));
    files_scene(
        dir,
        cfg,
        "window.__fz.cfg.contentError['*'] = 'workspace_unavailable';",
        |ui| {
            goto(ui, "#/files");
            ui.wait("document.querySelector('[data-files=\"unavailable\"]')");
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-content=\"workspace_unavailable\"]')");
            assert_eq!(ui.eval("document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"), 4);
            assert_eq!(
                ui.eval("!!document.querySelector('[data-k=\"doc-edit\"]')"),
                false
            );
            matrix(ui, "files-unavailable");
        },
    );
    // The folder is back but this revision's bytes are not on disk.
    files_scene(
        dir,
        ready_cfg(),
        "window.__fz.cfg.contentError['*'] = 'revision_unavailable';",
        |ui| {
            goto(ui, &format!("#/files/doc/{RETENTION}"));
            ui.wait("document.querySelector('[data-content=\"revision_unavailable\"]')");
            assert!(visible_text(ui).contains("The bytes of this revision are not on disk."));
            assert_eq!(ui.eval("document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"), 4);
        },
    );
}

/// Trash lists trashed documents with their history and says that restoring waits for the service.
pub(crate) fn trash(dir: &Path) {
    files_scene(dir, ready_cfg(), "", |ui| {
        goto(ui, "#/files/trash");
        ui.wait("document.querySelector('[data-files=\"trash\"] [data-k^=\"trash-\"]')");
        assert!(visible_text(ui).contains("Old plan.md"));
        assert!(visible_text(ui).contains("Restoring from Trash needs"));
        ui.click("trash-d0000000-0000-4000-8000-000000000003");
        ui.wait("document.querySelector('[data-trashed]')");
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-section=\"history\"] [data-revision]').length"
            ),
            2
        );
        // A trashed document is never edited.
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"doc-edit\"]')"),
            false
        );
        matrix(ui, "files-trash");
    });
}

/// An existing profile confirms its folder at the first page that needs it, and Files opens.
pub(crate) fn gate(dir: &Path) {
    let mut cfg = ready_cfg();
    cfg["status"] = status("unselected", "existing_profile", 0, Value::Null, json!([]));
    cfg["checks"] = json!({ "portable_default": candidate(json!({ "kind": "portable_default" }), PORTABLE_ROOT, "create", "none", Value::Null) });
    cfg["send"] = json!({ "workspace_select": [{ "state": "settled", "data": selection(1), "status": status("ready", "complete", 1, Value::Null, json!([])) }] });
    ws_scene_with(dir, cfg, true, true, |ui| {
        install_files(ui, "");
        // Home never asked. Files does.
        ui.wait("document.querySelector('[data-workspace=\"setup\"]')");
        goto(ui, "#/files");
        ui.wait(
            "document.querySelector('[data-state=\"workspace_gate\"] [data-verdict=\"create\"]')",
        );
        assert_eq!(fz_calls(ui, "collections_list"), 0);
        ui.click("ws-confirm");
        ui.wait("document.querySelector('[data-files=\"overview\"]')");
        assert_eq!(fz_calls(ui, "collections_list"), 1);
    });
}

/// Without the documents feature there is no Files entry and the route is not found.
pub(crate) fn unsupported(dir: &Path) {
    ws_scene(dir, ready_cfg(), true, |ui| {
        ui.wait("document.querySelector('[data-view=\"home\"]')");
        assert_eq!(
            ui.eval("!!document.querySelector('[data-k=\"nav-files\"]')"),
            false
        );
        goto(ui, "#/files");
        ui.wait("document.querySelector('[data-state=\"not_found\"]')");
    });
}
