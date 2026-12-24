//! Exact report and evidence routes (J1, J4 and J6): the bytes and digests that `apollo artifact`
//! and `apollo evidence` read, inert untrusted Markdown, citation lines, direct entry, reload, Back,
//! a runner restart, revocation with a read in flight, and the unavailable and integrity states.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apollo_client::connect::ApiClient;
use apollo_client::error::ClientError;
use apollo_core::sources::sha256_hex;
use apollo_desktop::{shell, Bridge};
use apollo_service::bootstrap::start_service_with_metrics;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::decisions::{go, headline, show, wait_state};
use crate::page::{attach, with_bridge, Page, Scenario};
use crate::scenarios::{attempt_shown, on_home, ready, stage, type_goal, wrap_bridge, Sent, Stage};
use crate::ui::{english, Ui};

pub const ALL: &[Scenario] = &[
    ("results_report_and_evidence_match_the_cli", exact),
    (
        "results_revocation_evicts_bytes_and_reads_in_flight",
        revoked,
    ),
    ("results_chat_preview_is_fenced", preview_fenced),
    ("results_unavailable_and_integrity_stay_explicit", refused),
    ("results_reopen_after_runner_restart", restart),
    ("results_panel_tabs_follow_the_runner", panel),
];

const QUIET: Duration = Duration::from_millis(1200);
/// Notes whose changed lines carry markup, a script URL, an image and an external address. The
/// comparison copies changed lines into the report.
const OLD: &str = "# Policy v1\n\nRetention: 30 days\n<script>window.__pwned = 1</script>\n<img src=x onerror=\"window.__pwned = 2\">\n";
const NEW: &str = "# Policy v2\n\nRetention: 90 days\n[run me](javascript:window.__pwned=3) ![pixel](https://example.com/p.png)\nSee https://example.com/policy for details.\n";
const GOAL: &str = "Compare <b>retention</b> [elsewhere](#/runs/00000000-0000-4000-8000-000000000000) `code` **bold**";

/// A stage whose notes hold the unsafe lines above.
fn unsafe_stage(dir: &Path) -> Stage {
    let stage = stage(dir);
    let scope = dir.join("T\u{e0}i li\u{1ec7}u");
    std::fs::write(scope.join("old.md"), OLD).unwrap();
    std::fs::write(scope.join("new.md"), NEW).unwrap();
    stage
}

/// Send both notes from Home and wait for the verified outcome. Returns the run.
fn succeed(ui: &Ui, goal: &str) -> String {
    go(ui, "#/home");
    ready(ui);
    ui.eval(
        "['new', 'old'].forEach((id) => { const e = document.querySelector(`[data-k=\"source-${id}\"]`);
           if (!e.checked) e.click(); })",
    );
    type_goal(ui, goal);
    ui.click("send");
    let run = attempt_shown(ui).0;
    wait_state(ui, "succeeded");
    assert!(
        headline(ui).starts_with("Comparison checked"),
        "{}",
        headline(ui)
    );
    run
}

fn id(text: &str) -> Uuid {
    Uuid::parse_str(text).unwrap()
}

fn decode(text: &str) -> Vec<u8> {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::new();
    for byte in text.bytes().filter(|b| *b != b'=') {
        bits = (bits << 6) | TABLE.iter().position(|c| *c == byte).unwrap() as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// What `apollo artifact` or `apollo evidence` reads: the response and its decoded bytes.
fn cli_content(
    sent: &Sent,
    client: &ApiClient,
    run: &str,
    report: bool,
    refid: &str,
) -> Result<(Value, Vec<u8>), String> {
    let read = if report {
        sent.handle
            .block_on(client.get_artifact(id(run), id(refid)))
    } else {
        sent.handle
            .block_on(client.get_evidence(id(run), id(refid)))
    };
    match read {
        Ok(envelope) => {
            let data = serde_json::to_value(envelope.data).unwrap();
            let bytes = decode(data["bytes"].as_str().unwrap());
            Ok((data, bytes))
        }
        Err(ClientError::Api { code, .. }) => Err(code),
        Err(other) => panic!("{other}"),
    }
}

pub(crate) fn content_state(ui: &Ui, state: &str) {
    ui.wait(&format!(
        "document.querySelector('.page[data-content-state=\"{state}\"]')"
    ));
}

pub(crate) fn has_body(ui: &Ui) -> bool {
    ui.eval("!!document.querySelector('[data-content-body]')") == true
}

fn back(ui: &Ui) {
    ui.eval("history.back()");
}

/// Record what the copy buttons write instead of using the system clipboard.
fn capture_copies(ui: &Ui) {
    ui.eval("navigator.clipboard.writeText = (text) => { window.__copied = text; return Promise.resolve(); }");
}

fn exact(dir: &Path) {
    on_home(unsafe_stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = succeed(&ui, GOAL);
        let snapshot = show(sent, client, &run);
        let report = snapshot["outcome"]["report"].clone();
        let evidence = snapshot["outcome"]["evidence"].as_array().unwrap().clone();
        let report_ref = report["ref_id"].as_str().unwrap().to_string();

        // Chat previews the report as inert text, and a citation there returns to itself.
        ui.wait("document.querySelector('[data-preview-body] [data-citation]')");
        assert_eq!(
            ui.eval(
                "document.querySelectorAll('[data-preview-body] :is(script, img, iframe)').length"
            ),
            0
        );
        ui.click("cite-1");
        content_state(&ui, "ready");
        back(&ui);
        ui.wait(&format!("location.hash === '#/chat/{run}'"));
        ui.wait_focus("cite-1");

        // Chat links to the report. Its bytes are those of `apollo artifact`.
        ui.click("open-report");
        let report_route = format!("#/runs/{run}/report/{report_ref}");
        ui.wait(&format!("location.hash === '{report_route}'"));
        content_state(&ui, "ready");
        let (data, bytes) = cli_content(sent, client, &run, true, &report_ref).unwrap();
        assert_eq!(sha256_hex(&bytes), report["sha256"].as_str().unwrap());
        assert_eq!(data["sha256"], report["sha256"]);
        assert_eq!(
            ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
            report["sha256"].as_str().unwrap()
        );
        let markdown = String::from_utf8(bytes).unwrap();
        assert!(markdown.contains("<script>"), "{markdown}");

        // The content leads; the digest and the link wait in Details.
        assert!(
            ui.eval(
                "(() => { const d = document.querySelector('[data-section=\"details\"]');
                   const body = document.querySelector('article[data-content-body]');
                   return !d.open && d.querySelector('[data-k=\"copy-link\"]') !== null
                     && (body.compareDocumentPosition(d) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0; })()"
            ) == true
        );

        // Nothing in the report is markup, nothing loads and only this attempt's routes navigate.
        let article = "document.querySelector('article[data-content-body]')";
        assert_eq!(
            ui.eval(&format!("{article}.querySelectorAll('script, img, iframe, object, embed, style, link, svg, video, audio, form, input').length")),
            0
        );
        assert_eq!(ui.eval("window.__pwned ?? null"), Value::Null);
        let hrefs: Vec<String> = serde_json::from_value(ui.eval(&format!(
            "[...{article}.querySelectorAll('a')].map((a) => a.getAttribute('href'))"
        )))
        .unwrap();
        assert!(!hrefs.is_empty());
        for href in &hrefs {
            assert!(
                href.starts_with(&format!("#/runs/{run}/evidence/")),
                "{href}"
            );
        }
        let text = ui.text(&format!("{article}.textContent"));
        for literal in [
            "<script>window.__pwned = 1</script>",
            "<b>retention</b>",
            "javascript:window.__pwned=3",
            "![pixel](https://example.com/p.png)",
            "[elsewhere](#/runs/00000000-0000-4000-8000-000000000000)",
        ] {
            assert!(text.contains(literal), "{literal} in {text}");
        }
        assert!(
            ui.eval(&format!(
                "{article}.querySelector('[data-inert-link]') !== null"
            )) == true
        );
        assert!(ui.eval(&format!("[...{article}.querySelectorAll('[data-external-url]')].some((e) => e.textContent === 'https://example.com/policy')")) == true);
        assert_eq!(ui.eval(&format!("{article}.querySelectorAll('code.md-code').length > 0 && {article}.querySelectorAll('strong').length > 0")), true);

        // Every citation line of the bytes is a link, in order.
        let cited: Vec<String> = markdown
            .split("## Citations\n\n")
            .nth(1)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("- ["))
            .map(|rest| {
                let (target, _) = rest.split_once("] ").unwrap();
                target.replace(":L", ":")
            })
            .collect();
        assert!(!cited.is_empty());
        assert_eq!(ui.values("[data-citation]", "citation"), cited);

        // An external address is copied, not opened.
        capture_copies(&ui);
        let copy = ui.text(&format!("[...{article}.querySelectorAll('[data-external-url]')].find((e) => e.textContent === 'https://example.com/policy').nextElementSibling.dataset.k"));
        ui.click(&copy);
        ui.wait("window.__copied === 'https://example.com/policy'");
        ui.click("copy-link");
        ui.wait(&format!("window.__copied === '{report_route}'"));
        ui.click("copy-digest");
        ui.wait(&format!(
            "window.__copied === '{}'",
            report["sha256"].as_str().unwrap()
        ));
        assert_eq!(ui.text("location.hash"), report_route);

        // A citation opens its evidence at the line, with the bytes of `apollo evidence`.
        let (cited_ref, cited_line) = cited[0].split_once(':').unwrap();
        ui.click("cite-1");
        let evidence_route = format!("#/runs/{run}/evidence/{cited_ref}?line={cited_line}");
        ui.wait(&format!("location.hash === '{evidence_route}'"));
        content_state(&ui, "ready");
        ui.wait_focus("evidence-line");
        assert_eq!(ui.text("document.activeElement.dataset.line"), cited_line);
        let (_, evidence_bytes) = cli_content(sent, client, &run, false, cited_ref).unwrap();
        let expected = evidence.iter().find(|e| e["ref_id"] == cited_ref).unwrap();
        assert_eq!(
            sha256_hex(&evidence_bytes),
            expected["sha256"].as_str().unwrap()
        );
        let evidence_text = String::from_utf8(evidence_bytes).unwrap();
        let lines: Vec<String> = serde_json::from_value(
            ui.eval("[...document.querySelectorAll('[data-line] .lt')].map((e) => e.textContent)"),
        )
        .unwrap();
        assert_eq!(
            lines,
            evidence_text
                .strip_suffix('\n')
                .unwrap_or(&evidence_text)
                .split('\n')
                .collect::<Vec<_>>()
        );
        assert_eq!(
            ui.eval("document.querySelectorAll('.lines img, .lines script').length"),
            0
        );
        assert_eq!(ui.eval("window.__pwned ?? null"), Value::Null);

        // Back returns to the report and to that citation.
        back(&ui);
        ui.wait(&format!("location.hash === '{report_route}'"));
        content_state(&ui, "ready");
        ui.wait_focus("cite-1");

        // Reload and direct entry show the same bytes.
        page.reload();
        content_state(&ui, "ready");
        assert_eq!(ui.values("[data-citation]", "citation"), cited);
        go(&ui, "#/home");
        ready(&ui);
        go(&ui, &evidence_route);
        content_state(&ui, "ready");
        ui.wait_focus("evidence-line");
        page.reload();
        content_state(&ui, "ready");
        ui.wait(&format!(
            "document.querySelector('[data-line=\"{cited_line}\"].target')"
        ));

        // A line outside the evidence is named, and no line is marked.
        go(
            &ui,
            &format!("#/runs/{run}/evidence/{cited_ref}?line=99999"),
        );
        ui.wait("document.querySelector('[data-line-missing=\"99999\"]')");
        assert!(ui.eval("!document.querySelector('.lines .target')") == true);

        // Unknown refs keep the attempt link; unknown or malformed runs are not found.
        let unknown = Uuid::new_v4();
        go(&ui, &format!("#/runs/{run}/report/{unknown}"));
        content_state(&ui, "not_found");
        assert!(ui.eval(&format!("document.querySelector('[data-k=\"content-run\"]').getAttribute('href') === '#/runs/{run}'")) == true);
        go(&ui, &format!("#/runs/{run}/report/{cited_ref}"));
        content_state(&ui, "not_found");
        go(&ui, &format!("#/runs/{unknown}/report/{report_ref}"));
        ui.wait("document.querySelector('.page[data-state=\"not_found\"]')");
        go(&ui, "#/runs/not-a-run");
        ui.wait("document.querySelector('.page[data-state=\"not_found\"]')");

        // Details list the refs that `apollo show` lists.
        go(&ui, &format!("#/runs/{run}"));
        ui.wait(&format!(
            "document.querySelector('[data-run-details=\"{run}\"]')"
        ));
        let mut listed: Vec<String> = serde_json::from_value(ui.eval("[...document.querySelectorAll('[data-ref]')].map((e) => `${e.dataset.ref}:${e.querySelector('[data-digest]').dataset.digest}`)")).unwrap();
        let mut recorded: Vec<String> = std::iter::once(&report)
            .chain(evidence.iter())
            .map(|r| {
                format!(
                    "{}:{}",
                    r["ref_id"].as_str().unwrap(),
                    r["sha256"].as_str().unwrap()
                )
            })
            .collect();
        listed.sort();
        recorded.sort();
        assert_eq!(listed, recorded);
        assert_eq!(
            ui.text("document.querySelector('[data-task-id]').textContent"),
            snapshot["task_id"].as_str().unwrap()
        );
        ui.click("open-report");
        content_state(&ui, "ready");
        back(&ui);
        ui.wait_focus("open-report");
        for width in [720.0, 1024.0, 1180.0, 1280.0] {
            ui.fits(width);
        }

        // Vietnamese copy, with the quoted report text unchanged.
        go(&ui, &report_route);
        content_state(&ui, "ready");
        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        ui.wait("document.querySelector('[data-title]').textContent === 'B\u{e1}o c\u{e1}o'");
        assert_eq!(
            ui.text("document.querySelector('[data-k=\"copy-link\"]').textContent"),
            "Sao ch\u{e9}p li\u{ea}n k\u{1ebf}t"
        );
        assert!(ui
            .text(&format!("{article}.textContent"))
            .contains("<b>retention</b>"));
        ui.fits(720.0);
        english(&ui);

        // The preview is bounded, and a note's folder is told from its granted folder.
        let helpers = page.settle(
            "Promise.all([import('./js/markdown.js'), import('./js/views/composer.js')]).then(([m, c]) => {
               const size = (t) => { const p = m.previewParts(t, 40, 4000); return [p.markdown.length + p.tail.length, p.truncated]; };
               return [size('x\\n'.repeat(40)), size('x\\n'.repeat(41)), size('y'.repeat(9000)),
                 size('a'.repeat(3999) + '\\u{1F600}'.repeat(9)),
                 c.folderLabel('C:\\\\Work\\\\Notes', 'c:/work/notes/2026/a.md'),
                 c.folderLabel('C:\\\\Work\\\\Notes', 'C:\\\\Work\\\\Notes\\\\a.md'),
                 c.folderLabel('C:\\\\Work\\\\Notes', 'D:\\\\a.md'), c.folderLabel(null, 'a.md'),
                 c.folderLabel('C:\\\\Work\\\\Notes', '2026\\\\a.md'), c.folderLabel('C:\\\\Work\\\\Notes', 'a.md')]; })",
        );
        assert_eq!(
            helpers["ok"],
            json!([
                [80, false],
                [80, true],
                [4000, true],
                [3999, true],
                "Notes\\2026",
                "Notes",
                null,
                null,
                "Notes\\2026",
                "Notes"
            ]),
            "{helpers}"
        );

        // A cut never makes a link that the whole report does not have, wherever it falls.
        let cite = format!("[{cited_ref}:L1]");
        let route = format!("#/runs/{run}");
        let hostile = [
            format!("Intro {cite}\n\nOpen `span\n{cite}\n[go]({route}) end`\n"),
            format!("``two\n{cite}\n``\n"),
            format!("![alt\n{cite}](x.png)\n"),
            format!("[see\n{cite}](https://example.com)\n"),
            format!("- item `{cite}`\n> quote `{cite}`\n# head `{cite}`\n"),
            format!("~~~\n{cite}\n~~~\n{cite}\n"),
            format!("text\r\n`code\r\n{cite} [go]({route})`\r\n"),
        ];
        let cuts = page.settle(&format!(
            "import('./js/markdown.js').then(({{ renderMarkdown, previewParts }}) => {{
               const scope = {{ runId: '{run}', reportRef: '{report_ref}', evidenceRefs: new Set(['{cited_ref}']), copy: () => document.createElement('button') }};
               const links = (t) => {{ const box = document.createElement('div'); box.append(...renderMarkdown(t, scope)); return [...box.querySelectorAll('a')].map((a) => a.getAttribute('href')); }};
               const bad = [];
               let cut = 0;
               for (const text of {}) {{
                 const full = links(text);
                 for (let chars = 1; chars <= text.length; chars += 1) for (const lines of [1, 2, 3, 40]) {{
                   const part = previewParts(text, lines, chars);
                   const got = links(part.markdown);
                   cut += part.truncated ? 1 : 0;
                   if (got.some((href, i) => href !== full[i])) bad.push([text, lines, chars, got]);
                 }}
               }}
               return [bad.slice(0, 3), cut > 100]; }})",
            json!(hostile)
        ));
        assert_eq!(cuts["ok"], json!([[], true]), "{cuts}");

        // The renderer by itself: only routes of this attempt navigate, rebuilt from their IDs.
        let other = Uuid::new_v4();
        let probe = format!(
            "[a](#/runs/{run}/evidence/{cited_ref}?line=2) [b](#/runs/{run}/report/{other}) [c](#/runs/{other}) [d](#/runs/{run}) [e](#/runs/{run}/evidence/{cited_ref}?line=2&x=1) [{other}:L1] <a href=\"#/home\">f</a> [g](HTTPS://example.com) \\[h\\](#/home)"
        );
        let rendered = page.settle(&format!(
            "import('./js/markdown.js').then(({{ renderMarkdown }}) => {{
               const box = document.createElement('div');
               box.append(...renderMarkdown({}, {{ runId: '{run}', reportRef: '{report_ref}', evidenceRefs: new Set(['{cited_ref}']), copy: () => document.createElement('button') }}));
               return [[...box.querySelectorAll('a')].map((a) => a.getAttribute('href')), box.querySelectorAll('[data-inert-link]').length, box.querySelectorAll('[data-citation-inert]').length, box.textContent];
             }})",
            json!(probe)
        ));
        let rendered = &rendered["ok"];
        assert_eq!(
            rendered[0],
            json!([
                format!("#/runs/{run}/evidence/{cited_ref}?line=2"),
                format!("#/runs/{run}")
            ]),
            "{rendered}"
        );
        assert_eq!(rendered[1], 4, "{rendered}");
        assert_eq!(rendered[2], 1, "{rendered}");
        assert!(
            rendered[3]
                .as_str()
                .unwrap()
                .contains("<a href=\"#/home\">f</a> [g](HTTPS://example.com) [h](#/home)"),
            "{rendered}"
        );
    });
}

fn revoked(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        let run = succeed(&ui, "Compare before revoking");
        let snapshot = show(sent, client, &run);
        let report_ref = snapshot["outcome"]["report"]["ref_id"]
            .as_str()
            .unwrap()
            .to_string();
        let digest = snapshot["outcome"]["report"]["sha256"]
            .as_str()
            .unwrap()
            .to_string();
        let evidence = snapshot["outcome"]["evidence"].as_array().unwrap().clone();
        let report_route = format!("#/runs/{run}/report/{report_ref}");
        go(&ui, &report_route);
        content_state(&ui, "ready");
        assert!(ui
            .text("document.querySelector('article').textContent")
            .contains("Compare before revoking"));

        // A read that the runner answered before the revocation arrives after it.
        wrap_bridge(
            page,
            "artifactGet",
            "real(...args).then((read) => window.__held ? read : new Promise((resolve) => {
               window.__held = 1; window.__release = () => resolve(read); }))",
        );
        ui.click("content-refresh");
        ui.wait("window.__release");
        sent.handle
            .block_on(client.revoke_source("policies", "old"))
            .unwrap();
        assert_eq!(
            cli_content(sent, client, &run, true, &report_ref).unwrap_err(),
            "grant_revoked"
        );

        // Focus reads again: the runner refuses, and the bytes go.
        ui.eval("window.dispatchEvent(new Event('focus'))");
        content_state(&ui, "denied");
        assert!(!has_body(&ui));
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        content_state(&ui, "denied");
        assert!(!has_body(&ui));
        let page_text = ui.text("document.body.textContent");
        assert!(
            !page_text.contains("Compare before revoking"),
            "{page_text}"
        );
        assert!(!page_text.contains("Retention"), "{page_text}");
        assert!(page_text.contains("Access to these notes was revoked."));
        assert_eq!(
            ui.text("document.querySelector('[data-run-id]').textContent"),
            run
        );
        assert_eq!(
            ui.text("document.querySelector('[data-digest]').dataset.digest"),
            digest
        );

        // Every evidence route agrees with `apollo evidence`, and no route brings bytes back.
        for reference in &evidence {
            let refid = reference["ref_id"].as_str().unwrap();
            go(&ui, &format!("#/runs/{run}/evidence/{refid}?line=1"));
            match cli_content(sent, client, &run, false, refid) {
                Ok(_) => content_state(&ui, "ready"),
                Err(code) => {
                    assert_eq!(code, "grant_revoked");
                    content_state(&ui, "denied");
                    assert!(!has_body(&ui));
                }
            }
        }
        back(&ui);
        ui.wait("location.hash.includes('/evidence/') || location.hash.includes('/report/')");
        go(&ui, &report_route);
        content_state(&ui, "denied");
        page.reload();
        content_state(&ui, "denied");
        assert!(!has_body(&ui));
        back(&ui);
        ui.wait("document.querySelector('.page[data-content-state]')");
        go(&ui, &format!("#/chat/{run}"));
        ui.wait("document.querySelector('[data-denied]')");

        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        go(&ui, &report_route);
        content_state(&ui, "denied");
        assert!(ui.text("document.body.textContent").contains("Quy\u{1ec1}n truy c\u{1ead}p c\u{e1}c ghi ch\u{fa} n\u{e0}y \u{111}\u{e3} b\u{1ecb} thu h\u{1ed3}i."));
        ui.fits(720.0);
        english(&ui);
    });
}

const PREVIEW: &str = "document.querySelector('[data-preview-body]')";

/// The first artifact read waits for `window.__release()`; later ones never answer.
fn hold_artifact_reads(page: &Page) {
    wrap_bridge(
        page,
        "artifactGet",
        "window.__held ? new Promise(() => {}) : real(...args).then((read) => new Promise((resolve) => {
           window.__held = 1; window.__release = () => resolve(read); }))",
    );
}

/// A preview read in flight when the profile or the authority changes never reaches the page.
fn preview_fenced(dir: &Path) {
    on_home(stage(dir), |page, client, sent, _| {
        let ui = Ui(page);
        succeed(&ui, "Compare then change authority");
        ui.wait(PREVIEW);

        hold_artifact_reads(page);
        ui.click("attempt-refresh");
        ui.wait("window.__release");
        page.settle(
            "import('./js/state.js').then((m) => {
               m.setAttach({ ...m.store.attach, profile_id: '00000000-0000-4000-8000-000000000000' });
               m.changed(); })",
        );
        ui.wait(&format!("!{PREVIEW}"));
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        assert!(ui.eval(&format!("!{PREVIEW}")) == true, "old profile bytes");

        page.reload();
        ui.wait(PREVIEW);
        hold_artifact_reads(page);
        ui.click("attempt-refresh");
        ui.wait("window.__release");
        sent.handle
            .block_on(client.revoke_source("policies", "old"))
            .unwrap();
        ui.eval("window.dispatchEvent(new Event('focus'))");
        ui.wait("document.querySelector('[data-denied]')");
        assert!(ui.eval(&format!("!{PREVIEW}")) == true);
        ui.eval("window.__release()");
        std::thread::sleep(QUIET);
        assert!(ui.eval(&format!("!{PREVIEW}")) == true, "revoked bytes");
        let text = ui.text("document.body.textContent");
        assert!(!text.contains("Retention"), "{text}");
        assert!(
            text.contains("Access to these notes was revoked."),
            "{text}"
        );
    });
}

/// Files under `root` whose bytes have this digest.
fn blobs_with(root: &Path, digest: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file() {
                if let Ok(bytes) = std::fs::read(&path) {
                    if sha256_hex(&bytes) == digest {
                        found.push(path);
                    }
                }
            }
        }
    }
    found
}

fn refused(dir: &Path) {
    let stage = stage(dir);
    let root = stage.root.clone();
    on_home(stage, move |page, client, sent, _| {
        let ui = Ui(page);
        let run = succeed(&ui, "Compare and lose a snapshot");
        let snapshot = show(sent, client, &run);
        let evidence = snapshot["outcome"]["evidence"].as_array().unwrap().clone();
        let first = evidence[0]["ref_id"].as_str().unwrap().to_string();
        let second = evidence[1]["ref_id"].as_str().unwrap().to_string();

        // The runner reports the retained bytes as unavailable: the digest stays, no current bytes.
        let digest = evidence[0]["sha256"].as_str().unwrap();
        let blobs = blobs_with(&root, digest);
        assert!(!blobs.is_empty(), "no retained blob for {digest}");
        for blob in &blobs {
            std::fs::write(blob, "replaced\n").unwrap();
        }
        assert_eq!(
            cli_content(sent, client, &run, false, &first).unwrap_err(),
            "evidence_unavailable"
        );
        go(&ui, &format!("#/runs/{run}/evidence/{first}"));
        content_state(&ui, "unavailable");
        ui.wait("document.querySelector('[data-unavailable]')");
        assert!(!has_body(&ui));
        assert_eq!(
            ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
            digest
        );
        assert!(ui
            .text("document.body.textContent")
            .contains("Metadata is retained but the bytes are not available."));

        // Bytes that do not match what the attempt recorded are never shown.
        let route = format!("#/runs/{run}/evidence/{second}");
        let tamper = [
            ("bytes", "read.data.bytes = btoa('Retention: 1 day\\n');"),
            (
                "run",
                "read.data.run_id = '00000000-0000-4000-8000-000000000000';",
            ),
            (
                "ref",
                "read.data.ref_id = '00000000-0000-4000-8000-000000000000';",
            ),
            ("digest", "read.data.sha256 = '0'.repeat(64);"),
            ("media", "read.data.media_type = 'text/html';"),
        ];
        for (name, change) in tamper {
            go(&ui, "#/home");
            ready(&ui);
            wrap_bridge(
                page,
                "evidenceGet",
                &format!("real(...args).then((read) => {{ {change} return read; }})"),
            );
            go(&ui, &route);
            content_state(&ui, "integrity");
            assert!(!has_body(&ui), "{name}");
            ui.wait("document.querySelector('[data-integrity]')");
            page.reload();
        }
        content_state(&ui, "ready");
        let (_, bytes) = cli_content(sent, client, &run, false, &second).unwrap();
        assert_eq!(sha256_hex(&bytes), evidence[1]["sha256"].as_str().unwrap());

        ui.click("pref-lang");
        ui.wait("document.documentElement.lang === 'vi'");
        go(&ui, &format!("#/runs/{run}/evidence/{first}"));
        content_state(&ui, "unavailable");
        assert!(ui.text("document.body.textContent").contains(
            "Si\u{ea}u d\u{1eef} li\u{1ec7}u v\u{1eab}n \u{111}\u{1b0}\u{1ee3}c gi\u{1eef}"
        ));
        english(&ui);
    });
}

fn restart(dir: &Path) {
    let stage = stage(dir);
    let sent = stage.sent();
    let restart = stage.restart_metrics();
    let root: PathBuf = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let generation = runtime.block_on(attach(&root));
    let runner = Arc::new(Mutex::new(Some(stage.service)));
    let held = runner.clone();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            let run = succeed(&ui, "Reopen after restart");
            let before = show(&sent, &client, &run);
            let evidence = before["outcome"]["evidence"][0].clone();
            let refid = evidence["ref_id"].as_str().unwrap();
            let route = format!("#/runs/{run}/evidence/{refid}?line=1");
            go(&ui, &route);
            content_state(&ui, "ready");
            let lines = ui.values("[data-line]", "line");

            // The runner stops: what was read stays, marked as last seen.
            let service = held.lock().unwrap().take().unwrap();
            sent.handle.block_on(service.shutdown()).unwrap();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            content_state(&ui, "ready");
            assert_eq!(ui.values("[data-line]", "line"), lines);
            assert!(
                ui.eval("document.querySelector('[data-k=\"content-refresh\"]').disabled") == true
            );

            // It starts again with the same profile: the route reads the same bytes.
            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *held.lock().unwrap() = Some(service);
            ui.wait("!document.querySelector('[data-connection]')");
            content_state(&ui, "ready");
            assert_eq!(ui.text("location.hash"), route);
            let fresh = sent.handle.block_on(attach(&root)).client;
            assert_eq!(show(&sent, &fresh, &run)["outcome"], before["outcome"]);
            let (_, bytes) = cli_content(&sent, &fresh, &run, false, refid).unwrap();
            assert_eq!(sha256_hex(&bytes), evidence["sha256"].as_str().unwrap());
            assert_eq!(
                ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
                evidence["sha256"].as_str().unwrap()
            );
            page.reload();
            content_state(&ui, "ready");
            assert_eq!(ui.values("[data-line]", "line"), lines);
            let report = before["outcome"]["report"]["ref_id"].as_str().unwrap();
            go(&ui, &format!("#/runs/{run}/report/{report}"));
            content_state(&ui, "ready");
            assert_eq!(
                ui.text("document.querySelector('[data-content-sha256]').dataset.contentSha256"),
                before["outcome"]["report"]["sha256"].as_str().unwrap()
            );
        },
    );
    let service = runner.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}

/// The workspace panel beside Chat on the real service: the report opens as a tab with the same
/// bytes as the CLI, tabs and bytes survive a runner restart and a reload, and a revoked note
/// removes the bytes while the tab stays.
fn panel(dir: &Path) {
    let stage = stage(dir);
    let sent = stage.sent();
    let restart = stage.restart_metrics();
    let root: PathBuf = stage.root.clone();
    let runtime = stage.runtime;
    let client = stage.client;
    let generation = runtime.block_on(attach(&root));
    let runner = Arc::new(Mutex::new(Some(stage.service)));
    let held = runner.clone();
    with_bridge(
        &root.clone(),
        shell::context(),
        Bridge::new(generation),
        move |page: Page| {
            let ui = Ui(&page);
            ready(&ui);
            english(&ui);
            let run = succeed(&ui, "Panel after restart");
            let before = show(&sent, &client, &run);
            let report = before["outcome"]["report"]["ref_id"]
                .as_str()
                .unwrap()
                .to_string();
            let evidence = before["outcome"]["evidence"][0]["ref_id"]
                .as_str()
                .unwrap()
                .to_string();
            let (_, bytes) = cli_content(&sent, &client, &run, true, &report).unwrap();
            let heading = String::from_utf8(bytes)
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .trim_start_matches('#')
                .trim()
                .to_string();

            go(&ui, &format!("#/chat/{run}"));
            ui.wait("document.querySelector('[data-section=\"preview\"][data-preview-state=\"ready\"]')");
            // The report opens beside Chat with the exact bytes, and the link carries the tab.
            // With the panel closed the link navigates as before. Open, it opens a tab.
            ui.click("panel-toggle");
            ui.wait("document.querySelector('[data-panel-empty]')");
            ui.click("open-report");
            ui.wait("document.querySelector('.wpanel [data-panel-tab] .md')");
            ui.wait_focus(&format!("panel-tab-{report}"));
            assert!(ui
                .text("document.querySelector('.wpanel .md').textContent")
                .contains(&heading));
            assert_eq!(
                ui.text("location.hash"),
                format!("#/chat/{run}?tab=run:{run}/{report}")
            );
            // The evidence opens from the menu, and the draft composer route stays Chat.
            ui.click("panel-add");
            ui.click(&format!("panel-pick-{evidence}"));
            ui.wait("document.querySelector('.wpanel [data-panel-tab] .lines')");
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                2
            );
            let lines = ui.values(".wpanel [data-line]", "line");

            // The runner stops: tabs and what was read stay, marked as last seen.
            let service = held.lock().unwrap().take().unwrap();
            sent.handle.block_on(service.shutdown()).unwrap();
            ui.wait("document.querySelector('[data-connection=\"disconnected\"]')");
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                2
            );
            assert_eq!(ui.values(".wpanel [data-line]", "line"), lines);

            // It starts again with the same profile: the active tab reads the same bytes.
            let service = sent
                .handle
                .block_on(start_service_with_metrics(&root, restart))
                .unwrap();
            *held.lock().unwrap() = Some(service);
            ui.wait("!document.querySelector('[data-connection]')");
            ui.wait("document.querySelector('.wpanel [data-content-state=\"ready\"]')");
            assert_eq!(ui.values(".wpanel [data-line]", "line"), lines);
            page.reload();
            ui.wait("document.querySelector('.wpanel [data-content-state=\"ready\"]')");
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                2
            );
            assert_eq!(ui.values(".wpanel [data-line]", "line"), lines);

            // A revoked note: the runner refuses the bytes, they go, and the tabs stay.
            let fresh = sent.handle.block_on(attach(&root)).client;
            for note in ["old", "new"] {
                sent.handle
                    .block_on(fresh.revoke_source("policies", note))
                    .unwrap();
            }
            ui.eval("window.dispatchEvent(new Event('focus'))");
            ui.wait("document.querySelector('.wpanel [data-content-state=\"denied\"]')");
            assert_eq!(
                ui.eval("!!document.querySelector('.wpanel .lines, .wpanel .md')"),
                false
            );
            assert_eq!(
                ui.eval("document.querySelectorAll('.wpanel [role=tab]').length"),
                2
            );
        },
    );
    let service = runner.lock().unwrap().take().unwrap();
    runtime.block_on(service.shutdown()).unwrap();
}
