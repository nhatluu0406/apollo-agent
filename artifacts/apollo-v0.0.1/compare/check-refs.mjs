// Broken-reference check for D2.1: resolves relative Markdown links and HTML href/src targets in tracked
// and to-be-tracked files, and fails on any remaining reference to the retired `artifacts/apollo-v0/` path.
// Usage (from the repository root or anywhere inside it): node artifacts/apollo-v0.0.1/compare/check-refs.mjs [--json out.json]
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const root = resolve(execFileSync("git", ["rev-parse", "--show-toplevel"], { encoding: "utf8" }).trim());
// Links that leave the repository (the read-only prototype at C:/Workspace/apollo) resolve from the main checkout.
const mainRoot = dirname(resolve(root, execFileSync("git", ["rev-parse", "--git-common-dir"], { cwd: root, encoding: "utf8" }).trim()));
const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard"], { cwd: root, encoding: "utf8" })
  .split("\n").filter((f) => /\.(md|html)$/i.test(f) && existsSync(join(root, f)));

const LINK = [/\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g, /\b(?:href|src)="([^"]+)"/g];
const broken = [], retired = [], outside = [];
let checked = 0;
for (const f of files) {
  const text = readFileSync(join(root, f), "utf8");
  text.split(/\r?\n/).forEach((line, i) => {
    if (/artifacts\/apollo-v0(\/|[`)\s]|$)/.test(line)) retired.push(`${f}:${i + 1}`);
    for (const re of LINK) {
      for (const m of line.matchAll(re)) {
        let t = m[1];
        if (/^(?:[a-z][a-z0-9+.-]*:|#|\/\/|<|\$\{|\{)/i.test(t) || t.includes("${")) continue; // external, anchors, templates
        t = decodeURIComponent(t.split("#")[0].split("?")[0]);
        if (!t) continue;
        checked++;
        let target = t.startsWith("/") ? join(root, t) : resolve(dirname(join(root, f)), t);
        if (!target.startsWith(root)) { target = resolve(dirname(join(mainRoot, f)), t); outside.push(`${f}:${i + 1} → ${m[1]}${existsSync(target) ? "" : " (missing)"}`); }
        if (!existsSync(target)) broken.push(`${f}:${i + 1} → ${m[1]}`);
      }
    }
  });
}
const result = { files: files.length, links: checked, broken, retired, outside };
console.log(`check-refs: ${files.length} files, ${checked} relative links, ${broken.length} broken, ${retired.length} retired-path references`);
for (const b of broken) console.log("  broken   " + b);
for (const o of outside) console.log("  outside  " + o);
for (const r of retired) console.log("  retired  " + r);
const j = process.argv.indexOf("--json");
if (j > 0) writeFileSync(process.argv[j + 1], JSON.stringify(result, null, 2));
process.exit(broken.length || retired.length ? 1 : 0);
