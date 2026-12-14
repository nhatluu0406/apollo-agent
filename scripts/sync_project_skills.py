"""Copy Apollo's project skill entry points to Claude Code and Cursor."""

import argparse
from pathlib import Path


SKILLS = (
    "agent-adapter",
    "contracts",
    "core-module",
    "frontend",
    "labs-docker",
    "orchestrator",
    "scheduler",
    "testing-release",
    "wiki-memory",
)
TARGETS = (Path(".claude/skills"), Path(".cursor/skills"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="report drift without writing")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    updates: dict[Path, bytes] = {}

    for name in SKILLS:
        source = root / ".agents" / "skills" / name / "SKILL.md"
        if source.resolve() != source:
            parser.error(f"unexpected redirected source for {name}")
        expected = source.read_bytes()
        for directory in TARGETS:
            target = root / directory / name / "SKILL.md"
            if target.resolve() != target:
                parser.error(f"unexpected redirected target for {name} in {directory}")
            if not target.exists() or target.read_bytes() != expected:
                updates[target] = expected

    if args.check and updates:
        for target in updates:
            print(f"Out of sync: {target.relative_to(root).as_posix()}")
        return 1

    for target, content in updates.items():
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)

    print(f"{len(SKILLS)} project skills match Claude Code and Cursor ({len(updates)} files updated).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
