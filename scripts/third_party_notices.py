"""R1.2 license inventory: the third-party notices for the two shipped Windows executables.

`apollo.exe` (package `apollo-desktop`) and `apollo-runner.exe` (package `apollo-cli`) link the
normal dependency closure of their packages for `x86_64-pc-windows-msvc`. Build scripts and
procedural macros run only at build time and are not redistributed. The renderer embeds the
Be Vietnam Pro fonts. Everything is read offline from `cargo metadata` and the local registry.

    python scripts/third_party_notices.py --out THIRD-PARTY-NOTICES.txt [--inventory inv.json]
    python scripts/third_party_notices.py --check

`--check` exits 1 when a shipped crate has no license expression, a license outside the
reviewed allowlist, or no license file to reproduce, unless it is listed in `REVIEWED_TEXTS`.
"""

import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
SHIPPED = ("apollo-desktop", "apollo-cli")
FONT_LICENSE = ROOT / "apps" / "desktop" / "ui" / "fonts" / "OFL-BeVietnamPro.txt"
FONTS = ("BeVietnamPro-Regular.ttf", "BeVietnamPro-Medium.ttf", "BeVietnamPro-SemiBold.ttf", "BeVietnamPro-Bold.ttf")
# SPDX identifiers reviewed for redistribution in a closed binary with notices.
ALLOWED = {
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0",
    "Unlicense", "0BSD", "BSL-1.0", "CC0-1.0", "MIT-0", "MPL-2.0", "CDLA-Permissive-2.0",
}
LICENSE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense", "copyright")
# Crates whose license text is not in their package: reviewed verbatim texts in the repository.
# Provenance is recorded in `third_party/licenses/README.md`.
LICENSES = ROOT / "third_party" / "licenses"
REVIEWED_TEXTS: dict[str, list[Path]] = {
    "selectors": [LICENSES / "MPL-2.0.txt"],
    "webview2-com": [LICENSES / "webview2-rs-LICENSE.txt"],
    "webview2-com-sys": [LICENSES / "webview2-rs-LICENSE.txt", LICENSES / "Microsoft.Web.WebView2-LICENSE.txt"],
}


def metadata() -> dict:
    out = subprocess.run(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1", "--filter-platform", TARGET],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True,
    )
    return json.loads(out.stdout)


def is_proc_macro(package: dict) -> bool:
    return any("proc-macro" in t["kind"] for t in package["targets"])


def shipped_packages(meta: dict) -> list[dict]:
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    workspace = set(meta["workspace_members"])
    roots = [pid for pid in workspace if packages[pid]["name"] in SHIPPED]
    seen, stack = set(), list(roots)
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        # A procedural macro runs in the compiler: nothing it depends on is linked.
        if is_proc_macro(packages[pid]):
            continue
        for dep in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    shipped = []
    for pid in seen:
        package = packages[pid]
        if pid in workspace:
            continue
        if is_proc_macro(package):
            continue
        shipped.append(package)
    return sorted(shipped, key=lambda p: (p["name"], p["version"]))


def license_files(package: dict) -> list[Path]:
    folder = Path(package["manifest_path"]).parent
    found = []
    for path in sorted(folder.iterdir()):
        if path.is_file() and path.name.lower().startswith(LICENSE_PREFIXES):
            found.append(path)
    if package.get("license_file"):
        extra = folder / package["license_file"]
        if extra.is_file() and extra not in found:
            found.append(extra)
    return found


def identifiers(expression: str) -> set[str]:
    words = expression.replace("(", " ").replace(")", " ").replace("/", " OR ").split()
    return {w for w in words if w not in ("AND", "OR", "WITH")}


def inventory() -> dict:
    meta = metadata()
    crates, problems = [], []
    for package in shipped_packages(meta):
        expression = package.get("license") or ""
        files = license_files(package) or REVIEWED_TEXTS.get(package["name"], [])
        name = f"{package['name']} {package['version']}"
        unknown = sorted(identifiers(expression) - ALLOWED) if expression else ["(none)"]
        if unknown:
            problems.append(f"{name}: license {expression or '(none)'} has unreviewed terms {unknown}")
        if not files or not all(f.is_file() for f in files):
            problems.append(f"{name}: no license file in the package")
        crates.append({
            "name": package["name"],
            "version": package["version"],
            "license": expression,
            "repository": package.get("repository"),
            "files": [{"name": f.name, "sha256": hashlib.sha256(f.read_bytes()).hexdigest()} for f in files],
            "_paths": [str(f) for f in files],
        })
    return {"target": TARGET, "shipped": list(SHIPPED), "crates": crates, "problems": problems}


def render(inv: dict) -> str:
    lines = [
        "Apollo v1.0.0 for Windows: third-party notices",
        "",
        "apollo.exe and apollo-runner.exe include the components below. Each is listed with its",
        "license as declared by its authors, followed by the license and notice texts its package",
        "ships. Source for every Rust component, including those under MPL-2.0, is available from",
        "https://crates.io/crates/<name>/<version>.",
        "",
        "Fonts embedded in apollo.exe: Be Vietnam Pro (" + ", ".join(FONTS) + "),",
        "under the SIL Open Font License 1.1 (text at the end).",
        "",
        "Components:",
    ]
    for c in inv["crates"]:
        lines.append(f"  {c['name']} {c['version']}  ({c['license'] or 'no license declared'})")
    texts: dict[str, dict] = {}
    for c in inv["crates"]:
        for path in c["_paths"]:
            body = Path(path).read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
            key = hashlib.sha256(body.encode()).hexdigest()
            texts.setdefault(key, {"body": body, "users": []})["users"].append(f"{c['name']} {c['version']} ({Path(path).name})")
    for entry in texts.values():
        lines += ["", "=" * 78, "Applies to: " + "; ".join(entry["users"]), "-" * 78, entry["body"]]
    lines += ["", "=" * 78, "Applies to: Be Vietnam Pro fonts", "-" * 78,
              FONT_LICENSE.read_text(encoding="utf-8").replace("\r\n", "\n").strip(), ""]
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", type=Path)
    parser.add_argument("--inventory", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    inv = inventory()
    if args.out:
        args.out.write_text(render(inv).replace("\n", "\r\n"), encoding="utf-8", newline="")
    if args.inventory:
        public = {**inv, "crates": [{k: v for k, v in c.items() if not k.startswith("_")} for c in inv["crates"]]}
        args.inventory.write_text(json.dumps(public, indent=2) + "\n", encoding="utf-8")
    print(f"shipped crates: {len(inv['crates'])}; problems: {len(inv['problems'])}")
    for problem in inv["problems"]:
        print(f"  {problem}")
    return 1 if args.check and inv["problems"] else 0


if __name__ == "__main__":
    sys.exit(main())
