// Minimal, dependency-free headless Edge driver for the D2.1 comparison (Node 22+).
// Serves the repository's artifacts/ folder on loopback and drives Edge over the DevTools protocol.
// No network access beyond 127.0.0.1 is needed: both designs are offline fixtures.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, existsSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, extname, normalize, dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const ARTIFACTS = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".mjs": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".ttf": "font/ttf", ".json": "application/json", ".jpg": "image/jpeg", ".png": "image/png", ".svg": "image/svg+xml", ".md": "text/plain; charset=utf-8", ".txt": "text/plain; charset=utf-8" };

export function serve() {
  return new Promise((ok) => {
    const srv = createServer((req, res) => {
      const p = normalize(decodeURIComponent(new URL(req.url, "http://x").pathname)).replace(/^([/\\])+/, "");
      const f = join(ARTIFACTS, p);
      if (!f.startsWith(ARTIFACTS) || !existsSync(f)) { res.writeHead(404); res.end("not found"); return; }
      try { const b = readFileSync(f); res.writeHead(200, { "content-type": TYPES[extname(f)] || "application/octet-stream", "cache-control": "no-store" }); res.end(b); } catch (e) { res.writeHead(404); res.end(); }
    });
    srv.listen(0, "127.0.0.1", () => ok({ srv, base: `http://127.0.0.1:${srv.address().port}` }));
  });
}

const EDGE = [process.env.EDGE_PATH, "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "C:/Program Files/Microsoft/Edge/Application/msedge.exe"].find((p) => p && existsSync(p));

export async function launch() {
  if (!EDGE) throw new Error("Microsoft Edge not found; set EDGE_PATH");
  const prof = mkdtempSync(join(tmpdir(), "apollo-d21-edge-"));
  const proc = spawn(EDGE, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${prof}`, "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--disable-background-networking", "--disable-component-update", "--force-device-scale-factor=1", "--hide-scrollbars", "about:blank"], { stdio: "ignore" });
  const portFile = join(prof, "DevToolsActivePort"); const t0 = Date.now();
  while (!existsSync(portFile)) { if (Date.now() - t0 > 15000) throw new Error("Edge did not start"); await new Promise((r) => setTimeout(r, 100)); }
  await new Promise((r) => setTimeout(r, 150));
  const [port, path] = readFileSync(portFile, "utf8").trim().split("\n");
  const ws = new WebSocket(`ws://127.0.0.1:${port}${path}`);
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  let id = 0; const pending = new Map(); const listeners = [];
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { const [ok, no] = pending.get(d.id); pending.delete(d.id); d.error ? no(new Error(d.error.message)) : ok(d.result); } else listeners.forEach((f) => f(d)); };
  const send = (method, params = {}, sessionId) => new Promise((ok, no) => { const i = ++id; pending.set(i, [ok, no]); ws.send(JSON.stringify({ id: i, method, params, sessionId })); });
  const close = async () => { try { await send("Browser.close"); } catch (e) {} try { proc.kill(); } catch (e) {} await new Promise((r) => setTimeout(r, 400)); try { rmSync(prof, { recursive: true, force: true }); } catch (e) {} };
  async function page(width = 1280, height = 900) {
    const { targetId } = await send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
    const s = (m, p) => send(m, p, sessionId);
    await s("Page.enable"); await s("Runtime.enable");
    const size = async (w, h) => { await s("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false }); };
    await size(width, height);
    const evaluate = async (expr) => { const r = await s("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error((r.exceptionDetails.exception && r.exceptionDetails.exception.description) || r.exceptionDetails.text); return r.result.value; };
    const goto = async (url) => { await s("Page.navigate", { url }); const t = Date.now(); while (Date.now() - t < 15000) { try { if (await evaluate("document.readyState") === "complete") break; } catch (e) {} await new Promise((r) => setTimeout(r, 50)); } };
    const shot = async (clip) => Buffer.from((await s("Page.captureScreenshot", Object.assign({ format: "jpeg", quality: 82 }, clip ? { clip: Object.assign({ scale: 1 }, clip) } : {}))).data, "base64");
    const key = async (key, mods = 0, code) => { const base = { key, code: code || key, modifiers: mods, windowsVirtualKeyCode: { Tab: 9, Enter: 13, Escape: 27, ArrowDown: 40, ArrowUp: 38, ArrowLeft: 37, ArrowRight: 39, Delete: 46, F2: 113, Home: 36, End: 35, PageDown: 34, PageUp: 33, Backspace: 8, " ": 32 }[key] || key.toUpperCase().charCodeAt(0) };
      if (key === "Enter") Object.assign(base, { text: "\r", unmodifiedText: "\r" });
      await s("Input.dispatchKeyEvent", Object.assign({ type: "keyDown" }, base)); await s("Input.dispatchKeyEvent", Object.assign({ type: "keyUp" }, base)); };
    const close = () => send("Target.closeTarget", { targetId });
    return { s, size, evaluate, goto, shot, key, close };
  }
  return { send, page, close, on: (f) => listeners.push(f) };
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
