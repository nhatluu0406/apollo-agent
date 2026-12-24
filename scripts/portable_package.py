"""R1.0b/R1.1b offline preparation: package one executable pair as the portable ZIP and rehearse it.

The script never touches `artifacts/apollo-v1.0.0/` or any existing profile. It works only in a
fresh folder under `--work` (default `state/reports/r1-package/<UTC stamp>/`):

1. Build `apollo-v<version>-windows-x64.zip` holding `apollo-v<version>/apollo.exe`,
   `apollo-runner.exe`, `README.txt` and `THIRD-PARTY-NOTICES.txt` (from
   `scripts/third_party_notices.py`, which must report no problem), and inspect it: exact entries, digests equal to the inputs,
   no profile data, symbols or test binaries.
2. Check version consistency: `apollo-runner.exe --version` and the `apollo.exe` file version.
3. Extract the ZIP to a path with spaces and non-ASCII text in the user's temporary folder, whose
   owner-only ACLs a profile needs. Start `apollo-runner.exe serve` from an unrelated working
   directory and confirm that CLI calls from another working directory reach the same sibling
   `data/` profile, while `--data-dir` selects a separate profile. An extraction under the report
   folder, whose parent inherits broader write access, must refuse with `profile_acl_unsafe`.
   `--work` must therefore sit under such a folder, as the default under the repository does;
   under an owner-only folder that check fails honestly after its 30 s deadline.
4. Rehearse binary replacement and rollback: stop, swap in the `--next-*` pair (default: the same
   pair), start, confirm the profile, then restore the first pair and confirm it again.
5. Rehearse R1.0a on the extracted pair: a profile backup through the running service, an offline
   restore into a fresh `--data-dir`, the same profile identity there, no excluded category in the
   backup, and a refused restore into the existing profile.
6. With `--older-apollo/--older-runner` (an earlier release pair, copied, never modified): start it
   on a fresh profile, keep a copy of that data, upgrade with the new pair (the schema migrates),
   refuse the older runner on the upgraded data, then roll back with the older pair and the copy.

Only processes this script starts are stopped, by their process ID. Usage:

    python scripts/portable_package.py --apollo target/release/apollo.exe \
        --runner target/release/apollo-runner.exe [--next-apollo X --next-runner Y] \
        [--older-apollo OLD/apollo.exe --older-runner OLD/apollo-runner.exe]
"""

import argparse
import datetime as dt
import hashlib
import json
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import third_party_notices  # noqa: E402
VERSION = "1.0.0"
README = """Apollo v{version} for Windows (portable)

Requires the Microsoft Edge WebView2 Runtime.

Extract this folder to a writable local NTFS folder and open apollo.exe. It starts or connects to
apollo-runner.exe beside it and keeps the profile in the data folder beside both executables.
Third-party components and their licenses are listed in THIRD-PARTY-NOTICES.txt.
The command line uses the same profile from any working directory:

    apollo-runner.exe status
    apollo-runner.exe shutdown

To update, stop Apollo, replace both executables and keep the data folder.
"""


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run(args, cwd, timeout=60):
    done = subprocess.run(args, cwd=cwd, capture_output=True, timeout=timeout)
    return done.returncode, done.stdout.decode("utf-8", "replace"), done.stderr.decode("utf-8", "replace")


def file_version(path: Path) -> str:
    code, out, _ = run(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command",
         "(Get-Item -LiteralPath '{}').VersionInfo.ProductVersion".format(str(path).replace("'", "''"))],
        cwd=path.parent,
    )
    return out.strip() if code == 0 else ""


def icon_groups(path: Path) -> int:
    """Counts RT_GROUP_ICON entries in a PE image's resource directory."""
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        return 0
    sections = struct.unpack_from("<H", data, pe + 6)[0]
    optional_size = struct.unpack_from("<H", data, pe + 20)[0]
    optional = pe + 24
    magic = struct.unpack_from("<H", data, optional)[0]
    directories = optional + (112 if magic == 0x20B else 96)
    rva = struct.unpack_from("<I", data, directories + 2 * 8)[0]
    if not rva:
        return 0
    base = None
    for i in range(sections):
        entry = optional + optional_size + i * 40
        vsize, va = struct.unpack_from("<II", data, entry + 8)
        raw = struct.unpack_from("<I", data, entry + 20)[0]
        if va <= rva < va + max(vsize, 1):
            base = raw + (rva - va)
            break
    if base is None:
        return 0
    named, ids = struct.unpack_from("<HH", data, base + 12)
    for k in range(named + ids):
        name, offset = struct.unpack_from("<II", data, base + 16 + k * 8)
        if not name & 0x80000000 and name == 14 and offset & 0x80000000:
            sub = base + (offset & 0x7FFFFFFF)
            n, m = struct.unpack_from("<HH", data, sub + 12)
            return n + m
    return 0


def build_zip(apollo: Path, runner: Path, out: Path) -> dict:
    top = f"apollo-v{VERSION}"
    notices = third_party_notices.inventory()
    if notices["problems"]:
        raise SystemExit("third-party notices incomplete: " + "; ".join(notices["problems"]))
    notices_text = third_party_notices.render(notices).replace("\n", "\r\n")
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        archive.write(apollo, f"{top}/apollo.exe")
        archive.write(runner, f"{top}/apollo-runner.exe")
        archive.writestr(f"{top}/README.txt", README.format(version=VERSION).replace("\n", "\r\n"))
        archive.writestr(f"{top}/THIRD-PARTY-NOTICES.txt", notices_text.encode("utf-8"))
    with zipfile.ZipFile(out) as archive:
        names = sorted(archive.namelist())
        digests = {n: hashlib.sha256(archive.read(n)).hexdigest() for n in names}
    expected = sorted(f"{top}/{n}" for n in ("apollo.exe", "apollo-runner.exe", "README.txt", "THIRD-PARTY-NOTICES.txt"))
    forbidden = [n for n in names if "/data/" in n or n.endswith((".pdb", ".d", ".sqlite"))]
    return {
        "zip": str(out.relative_to(ROOT)) if out.is_relative_to(ROOT) else str(out),
        "zip_sha256": sha256(out),
        "entries": names,
        "entries_exact": names == expected,
        "forbidden": forbidden,
        "apollo_matches_input": digests.get(f"{top}/apollo.exe") == sha256(apollo),
        "runner_matches_input": digests.get(f"{top}/apollo-runner.exe") == sha256(runner),
        "notices_crates": len(notices["crates"]),
        "notices_sha256": digests.get(f"{top}/THIRD-PARTY-NOTICES.txt"),
    }


def status(runner: Path, cwd: Path, data_dir: Path | None = None):
    args = [str(runner)] + (["--data-dir", str(data_dir)] if data_dir else []) + ["status"]
    code, out, err = run(args, cwd=cwd)
    data = None
    if code == 0:
        try:
            data = json.loads(out.splitlines()[0])["data"]
        except (ValueError, KeyError, IndexError):
            data = None
    return code, data, err.strip()[:300]


def serve(runner: Path, cwd: Path, data_dir: Path | None = None):
    args = [str(runner)] + (["--data-dir", str(data_dir)] if data_dir else []) + ["serve"]
    return subprocess.Popen(args, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def wait_ready(runner: Path, cwd: Path, data_dir: Path | None = None, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        code, data, _ = status(runner, cwd, data_dir)
        if code == 0 and data:
            return data
        time.sleep(0.5)
    return None


def stop(runner: Path, cwd: Path, process: subprocess.Popen, data_dir: Path | None = None) -> dict:
    args = [str(runner)] + (["--data-dir", str(data_dir)] if data_dir else []) + ["shutdown"]
    code, _, err = run(args, cwd=cwd, timeout=90)
    try:
        exit_code = process.wait(timeout=30)
        forced = False
    except subprocess.TimeoutExpired:
        process.kill()
        exit_code = process.wait(timeout=10)
        forced = True
    return {"shutdown_exit": code, "runner_exit": exit_code, "forced": forced, "stderr": err.strip()[:300]}


def unsafe_parent_refused(zip_path: Path, work: Path) -> dict:
    """The same bundle under the report folder: a profile there must be refused, not repaired."""
    target = work / "unsafe-parent"
    with zipfile.ZipFile(zip_path) as archive:
        archive.extractall(target)
    runner = target / f"apollo-v{VERSION}" / "apollo-runner.exe"
    try:
        code, out, err = run([str(runner), "serve"], cwd=work, timeout=30)
    except subprocess.TimeoutExpired:
        # `run` killed the serve child it started; a running serve is a failed check.
        return {"serve_exit": None, "refused_profile_acl_unsafe": False}
    refused = code != 0 and "profile_acl_unsafe" in out + err
    return {"serve_exit": code, "refused_profile_acl_unsafe": refused}


def replace_file(source: Path, target: Path, tries: list) -> None:
    """Copy over an executable whose image Windows may still hold briefly after its exit."""
    for attempt in range(1, 41):
        try:
            shutil.copy2(source, target)
            tries.append(attempt)
            return
        except OSError:
            time.sleep(0.25)
    raise RuntimeError(f"{target.name} stayed locked after its process exited")


def rehearse(zip_path: Path, work: Path, next_pair) -> dict:
    bundle_parent = work / "Apollo thử nghiệm"
    bundle_parent.mkdir()
    with zipfile.ZipFile(zip_path) as archive:
        archive.extractall(bundle_parent)
    bundle = bundle_parent / f"apollo-v{VERSION}"
    runner = bundle / "apollo-runner.exe"
    elsewhere = work / "other cwd"
    elsewhere.mkdir()
    separate = work / "separate-profile"
    report = {"bundle": str(bundle.relative_to(work)), "data_before": (bundle / "data").exists()}

    first = serve(runner, cwd=elsewhere)
    try:
        ready = wait_ready(runner, elsewhere)
        report["first_start"] = bool(ready)
        if not ready:
            return report
        profile_id = ready.get("profile_id")
        report["profile_id_fingerprint"] = hashlib.sha256(str(profile_id).encode()).hexdigest()[:12]
        report["schema_version"] = ready.get("schema_version")
        report["sibling_data_created"] = (bundle / "data").is_dir()
        _, again, _ = status(runner, ROOT)
        report["same_profile_from_repo_cwd"] = bool(again) and again.get("profile_id") == profile_id
    finally:
        report["first_stop"] = stop(runner, elsewhere, first)

    other = serve(runner, cwd=elsewhere, data_dir=separate)
    try:
        ready = wait_ready(runner, elsewhere, separate)
        report["separate_profile_distinct"] = bool(ready) and ready.get("profile_id") != profile_id
        report["separate_profile_outside_bundle"] = separate.is_dir() and not separate.is_relative_to(bundle)
    finally:
        report["separate_stop"] = stop(runner, elsewhere, other, separate)

    # Replacement keeps data/; rollback restores the first pair with the same profile.
    keep = work / "previous-pair"
    keep.mkdir()
    for name in ("apollo.exe", "apollo-runner.exe"):
        shutil.copy2(bundle / name, keep / name)
    next_apollo, next_runner = next_pair
    tries = report.setdefault("replace_attempts", [])
    replace_file(next_apollo, bundle / "apollo.exe", tries)
    replace_file(next_runner, bundle / "apollo-runner.exe", tries)
    replaced = serve(runner, cwd=elsewhere)
    try:
        ready = wait_ready(runner, elsewhere)
        report["replacement_same_profile"] = bool(ready) and ready.get("profile_id") == profile_id
        report["replacement_schema_version"] = ready.get("schema_version") if ready else None
    finally:
        report["replacement_stop"] = stop(runner, elsewhere, replaced)
    for name in ("apollo.exe", "apollo-runner.exe"):
        replace_file(keep / name, bundle / name, tries)
    rolled = serve(runner, cwd=elsewhere)
    try:
        ready = wait_ready(runner, elsewhere)
        code, _, err = status(runner, elsewhere)
        report["rollback_same_profile"] = bool(ready) and ready.get("profile_id") == profile_id
        report["rollback_status_exit"] = code
        report["rollback_error"] = err if not ready else ""
    finally:
        report["rollback_stop"] = stop(runner, elsewhere, rolled)
    report["bundle_entries_after"] = sorted(p.name for p in bundle.iterdir())
    report["diagnostics"] = diagnostics_scan(bundle / "data", work)
    report["registration"] = registration_scan()
    return report


def diagnostics_scan(data: Path, work: Path) -> dict:
    """The extracted runner's local diagnostics exist and name no local path or account."""
    home = Path.home()
    needles = {str(work), str(data), str(home), home.name, "thử nghiệm"}
    needles |= {n.replace("\\", "\\\\") for n in list(needles)}
    needles |= {n.replace("\\", "/") for n in list(needles)}
    files, lines, leaks = 0, 0, set()
    logs = data / "logs"
    for path in sorted(logs.rglob("*")) if logs.is_dir() else []:
        if not path.is_file():
            continue
        files += 1
        text = path.read_text(encoding="utf-8", errors="replace")
        lines += text.count("\n")
        lowered = text.lower()
        for needle in needles:
            if needle and needle.lower() in lowered:
                # Record which kind of value leaked, never the value itself.
                leaks.add("user_name" if needle == home.name else "path")
    return {"files": files, "lines": lines, "leaks": sorted(leaks)}


def registration_scan() -> dict:
    """Read-only: no startup entry, Installed Apps registration or service names Apollo."""
    import winreg

    found = []
    keys = [
        (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Run"),
        (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\RunOnce"),
        (winreg.HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\Run"),
        (winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        (winreg.HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        (winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Services"),
    ]
    for hive, sub in keys:
        try:
            with winreg.OpenKey(hive, sub) as key:
                count_keys, count_values, _ = winreg.QueryInfoKey(key)
                names = [winreg.EnumKey(key, i) for i in range(count_keys)]
                for i in range(count_values):
                    name, value, _ = winreg.EnumValue(key, i)
                    names.append(f"{name}={value}")
        except OSError:
            continue
        found += [sub.rsplit("\\", 1)[-1] for n in names if "apollo" in n.lower()]
    startup = Path.home() / "AppData" / "Roaming" / "Microsoft" / "Windows" / "Start Menu" / "Programs" / "Startup"
    if startup.is_dir() and any("apollo" in p.name.lower() for p in startup.iterdir()):
        found.append("Startup folder")
    return {"apollo_entries": sorted(set(found))}


def cli(runner: Path, cwd: Path, args: list, data_dir: Path | None = None, timeout=120):
    full = [str(runner)] + (["--data-dir", str(data_dir)] if data_dir else []) + args
    code, out, err = run(full, cwd=cwd, timeout=timeout)
    try:
        data = json.loads(out.splitlines()[0])
    except (ValueError, IndexError):
        data = None
    return code, data, err.strip()[:300]


# The contract's excluded categories (profile-backup.md section 2) and the WebView2 cache name.
EXCLUDED_NAMES = ("credentials", "logs", "runtime", "webview", "webview2", "EBWebView", "staging", "profile.json")


def backup_restore(bundle: Path, work: Path) -> dict:
    """R1.0a on the extracted pair: back up through the service, then restore offline."""
    runner = bundle / "apollo-runner.exe"
    elsewhere = work / "other cwd"
    backups = work / "profile backups"
    backups.mkdir()
    restored = work / "restored profile"
    report = {}
    process = serve(runner, cwd=elsewhere)
    try:
        ready = wait_ready(runner, elsewhere)
        profile_id = ready.get("profile_id") if ready else None
        code, plan, err = cli(runner, elsewhere, ["profile", "backup", "plan", "--destination", str(backups)])
        report["plan_exit"] = code
        if code != 0 or not plan:
            report["plan_error"] = err
            return report
        plan_id = plan["data"]["plan_id"]
        report["plan_bytes"] = plan["data"].get("bytes")
        code, created, err = cli(runner, elsewhere, ["profile", "backup", "create", "--plan", plan_id, "--key", "r1-rehearsal"])
        report["create_exit"] = code
        if code != 0 or not created:
            report["create_error"] = err
            return report
        operation_id = created["data"]["operation_id"]
        deadline = time.monotonic() + 120
        state = created["data"]
        while state.get("state") == "running" and time.monotonic() < deadline:
            time.sleep(0.5)
            _, polled, _ = cli(runner, elsewhere, ["profile", "backup", "status", operation_id])
            state = polled["data"] if polled else state
        report["backup_state"] = state.get("state")
        name = state.get("backup_name")
    finally:
        report["backup_stop"] = stop(runner, elsewhere, process)
    if report.get("backup_state") != "committed" or not name:
        return report
    folder = backups / name
    entries = [p.relative_to(folder).as_posix() for p in folder.rglob("*")]
    report["backup_entries"] = len(entries)
    report["backup_has_manifest"] = (folder / "profile-manifest.json").is_file()
    report["backup_excluded_present"] = [
        e for e in entries if any(part.lower() == x.lower() for part in e.split("/") for x in EXCLUDED_NAMES)
    ]
    code, restored_report, err = cli(runner, elsewhere, ["profile", "restore", "--backup", str(folder), "--json"], data_dir=restored)
    report["restore_exit"] = code
    report["restore_error"] = err if code != 0 else ""
    if code == 0:
        process = serve(runner, cwd=elsewhere, data_dir=restored)
        try:
            ready = wait_ready(runner, elsewhere, restored)
            report["restored_same_profile"] = bool(ready) and ready.get("profile_id") == profile_id
            report["restored_schema_version"] = ready.get("schema_version") if ready else None
        finally:
            report["restored_stop"] = stop(runner, elsewhere, process, restored)
    code, refused, err = cli(runner, elsewhere, ["profile", "restore", "--backup", str(folder), "--json"], data_dir=bundle / "data")
    reason = (refused or {}).get("error", {}).get("details", {}).get("reason") if isinstance(refused, dict) else None
    report["restore_into_existing_profile"] = {"exit": code, "reason": reason, "stderr": err}
    return report


def copy_profile(source: Path, target: Path) -> None:
    """Copy a profile with its protected DACL (docs/windows-portable-data.md); a plain copy is refused."""
    code, out, _ = run(
        ["robocopy", str(source), str(target), "/E", "/COPY:DATS", "/DCOPY:DAT", "/R:0", "/W:0", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"],
        cwd=source.parent,
        timeout=120,
    )
    if code >= 8:
        raise RuntimeError(f"robocopy exit {code}: {out.strip()[:300]}")


def upgrade_rollback(older: tuple, newer: tuple, work: Path) -> dict:
    """Upgrade a profile created by an older release pair, refuse the downgrade, then roll back."""
    bundle = work / "upgrade" / f"apollo-v{VERSION}"
    bundle.mkdir(parents=True)
    elsewhere = work / "other cwd"
    runner = bundle / "apollo-runner.exe"
    tries = []
    report = {"older": {"apollo": sha256(older[0]), "runner": sha256(older[1])}}

    def install(pair):
        for source, name in zip(pair, ("apollo.exe", "apollo-runner.exe")):
            replace_file(source, bundle / name, tries)

    def start_status():
        process = serve(runner, cwd=elsewhere)
        try:
            return wait_ready(runner, elsewhere), process
        except Exception:
            process.kill()
            raise

    install(older)
    ready, process = start_status()
    report["older_start"] = bool(ready)
    report["older_schema_version"] = ready.get("schema_version") if ready else None
    profile_id = ready.get("profile_id") if ready else None
    report["older_stop"] = stop(runner, elsewhere, process)
    saved = work / "upgrade" / "pre-upgrade data"
    copy_profile(bundle / "data", saved)

    install(newer)
    ready, process = start_status()
    report["upgraded_same_profile"] = bool(ready) and ready.get("profile_id") == profile_id
    report["upgraded_schema_version"] = ready.get("schema_version") if ready else None
    report["upgraded_stop"] = stop(runner, elsewhere, process)

    install(older)
    try:
        code, out, err = run([str(runner), "serve"], cwd=elsewhere, timeout=30)
        text = out + err
        report["downgrade"] = {
            "serve_exit": code,
            "refused_unsupported_schema": code != 0 and "unsupported_schema_version" in text,
        }
    except subprocess.TimeoutExpired:
        # `run` killed the serve child it started; an older runner serving newer data failed the check.
        report["downgrade"] = {"serve_exit": None, "refused_unsupported_schema": False}

    shutil.rmtree(bundle / "data")
    copy_profile(saved, bundle / "data")
    ready, process = start_status()
    report["rollback_same_profile"] = bool(ready) and ready.get("profile_id") == profile_id
    report["rollback_schema_version"] = ready.get("schema_version") if ready else None
    report["rollback_stop"] = stop(runner, elsewhere, process)
    if not ready:
        try:
            code, out, err = run([str(runner), "serve"], cwd=elsewhere, timeout=30)
            report["rollback_error"] = {"serve_exit": code, "output": (out + err).strip()[:400]}
        except subprocess.TimeoutExpired:
            report["rollback_error"] = {"serve_exit": None, "output": "serve kept running"}
    report["replace_attempts"] = tries
    return report


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--apollo", type=Path, required=True)
    parser.add_argument("--runner", type=Path, required=True)
    parser.add_argument("--next-apollo", type=Path)
    parser.add_argument("--next-runner", type=Path)
    parser.add_argument("--work", type=Path)
    parser.add_argument("--older-apollo", type=Path)
    parser.add_argument("--older-runner", type=Path)
    args = parser.parse_args()
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    work = (args.work or ROOT / "state" / "reports" / "r1-package" / stamp).resolve()
    work.mkdir(parents=True, exist_ok=False)
    apollo, runner = args.apollo.resolve(), args.runner.resolve()
    next_pair = (
        (args.next_apollo or apollo).resolve(),
        (args.next_runner or runner).resolve(),
    )
    _, head, _ = run(["git", "rev-parse", "HEAD"], cwd=ROOT)
    _, dirty, _ = run(["git", "status", "--porcelain", "--untracked-files=no"], cwd=ROOT)
    report = {
        "source": {"head": head.strip(), "dirty": dirty.splitlines()},
        "pair": {
            "apollo": {"sha256": sha256(apollo), "product_version": file_version(apollo)},
            "runner": {"sha256": sha256(runner)},
        },
    }
    code, out, _ = run([str(runner), "--version"], cwd=work)
    report["pair"]["runner"]["version_output"] = out.strip()
    report["pair"]["apollo"]["icon_groups"] = icon_groups(apollo)
    report["pair"]["runner"]["icon_groups"] = icon_groups(runner)
    report["version_consistent"] = (
        code == 0
        and VERSION in out
        and report["pair"]["apollo"]["product_version"].startswith(VERSION)
    )
    zip_path = work / f"apollo-v{VERSION}-windows-x64.zip"
    report["package"] = build_zip(apollo, runner, zip_path)
    report["unsafe_parent"] = unsafe_parent_refused(zip_path, work)
    with tempfile.TemporaryDirectory(prefix="apollo-r1-") as tmp:
        report["rehearsal"] = rehearse(zip_path, Path(tmp), next_pair)
        bundle = Path(tmp) / "Apollo thử nghiệm" / f"apollo-v{VERSION}"
        report["backup_restore"] = backup_restore(bundle, Path(tmp))
        if args.older_apollo and args.older_runner:
            older = (args.older_apollo.resolve(), args.older_runner.resolve())
            report["upgrade"] = upgrade_rollback(older, (apollo, runner), Path(tmp))
    r = report["rehearsal"]
    p = report["package"]
    checks = {
        "entries_exact": p["entries_exact"] and not p["forbidden"],
        "digests_match": p["apollo_matches_input"] and p["runner_matches_input"],
        "version_consistent": report["version_consistent"],
        "icons": report["pair"]["apollo"]["icon_groups"] >= 1 and report["pair"]["runner"]["icon_groups"] >= 1,
        "fresh_bundle_has_no_data": r.get("data_before") is False,
        "unsafe_parent_refused": report["unsafe_parent"]["refused_profile_acl_unsafe"],
        "sibling_profile": bool(r.get("sibling_data_created") and r.get("same_profile_from_repo_cwd")),
        "separate_profile": bool(r.get("separate_profile_distinct") and r.get("separate_profile_outside_bundle")),
        "replacement": bool(r.get("replacement_same_profile")),
        "rollback": bool(r.get("rollback_same_profile")),
        "diagnostics_redacted": r.get("diagnostics", {}).get("files", 0) >= 1 and not r.get("diagnostics", {}).get("leaks"),
        "no_registration": r.get("registration", {}).get("apollo_entries") == [],
        "clean_stops": all(
            r.get(k, {}).get("runner_exit") == 0 and not r.get(k, {}).get("forced")
            for k in ("first_stop", "separate_stop", "replacement_stop", "rollback_stop")
        )
        and all(
            report["backup_restore"].get(k, {}).get("runner_exit") == 0
            and not report["backup_restore"].get(k, {}).get("forced")
            for k in ("backup_stop", "restored_stop")
        )
        and all(
            report.get("upgrade", {}).get(k, {}).get("runner_exit") == 0
            and not report.get("upgrade", {}).get(k, {}).get("forced")
            for k in (("older_stop", "upgraded_stop", "rollback_stop") if "upgrade" in report else ())
        ),
    }
    b = report["backup_restore"]
    checks["profile_backup_restore"] = bool(
        b.get("backup_state") == "committed"
        and b.get("backup_has_manifest")
        and not b.get("backup_excluded_present")
        and b.get("restore_exit") == 0
        and b.get("restored_same_profile")
        and b.get("restore_into_existing_profile", {}).get("exit") == 5
        and b.get("restore_into_existing_profile", {}).get("reason") == "destination_not_empty"
    )
    if "upgrade" in report:
        u = report["upgrade"]
        checks["upgrade_rollback"] = bool(
            u.get("older_start")
            and u.get("upgraded_same_profile")
            and (u.get("older_schema_version") or 0) < (u.get("upgraded_schema_version") or 0)
            and u.get("downgrade", {}).get("refused_unsupported_schema")
            and u.get("rollback_same_profile")
            and u.get("rollback_schema_version") == u.get("older_schema_version")
        )
    report["checks"] = checks
    report["passed"] = all(checks.values())
    out_file = work / "report.json"
    out_file.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps({"passed": report["passed"], "checks": checks, "report": str(out_file)}, ensure_ascii=False))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
