#!/usr/bin/env python3
"""Roll pending changesets into a version bump and tag the committed release.

Usage:
  python3 scripts/release.py --dry-run
  python3 scripts/release.py --prepare
  python3 scripts/release.py --tag
"""
import argparse
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CARGO_VERSION = re.compile(
    r'(^\[package\]\s*(?:.*?\n)*?version\s*=\s*")(\d+\.\d+\.\d+)(")',
    re.M,
)


def parse_changeset(text: str) -> dict:
    lines = text.splitlines()
    if len(lines) < 5 or lines[0] != "---" or lines[-1] != "---":
        raise ValueError("invalid changeset frontmatter")
    values = {}
    for line in lines[1:-1]:
        key, sep, value = line.partition(":")
        key = key.strip()
        if not sep or key not in ("bump", "category", "summary") or key in values:
            raise ValueError(f"invalid changeset field: {line!r}")
        values[key] = value.strip()
    if (
        set(values) != {"bump", "category", "summary"}
        or values["bump"] not in ("major", "minor", "patch")
        or not values["category"]
        or not values["summary"]
    ):
        raise ValueError("invalid changeset values")
    return values


def next_version(version: tuple[int, int, int], bumps: list[str]) -> tuple[int, int, int]:
    major, minor, patch = version
    if "major" in bumps:
        return major + 1, 0, 0
    if "minor" in bumps:
        return major, minor + 1, 0
    return major, minor, patch + 1


def prepare(root: pathlib.Path, dry_run: bool) -> str:
    cargo_toml = root / "Cargo.toml"
    text = cargo_toml.read_text(encoding="utf-8")
    match = CARGO_VERSION.search(text)
    if not match:
        raise ValueError("Cargo.toml [package] must contain version = \"X.Y.Z\"")

    files = sorted(
        p for p in (root / ".changesets").glob("*.md") if p.name != "README.md"
    )
    if not files:
        raise ValueError("no pending changesets")

    changes = [parse_changeset(p.read_text(encoding="utf-8")) for p in files]
    current = tuple(int(part) for part in match.group(2).split("."))
    version = ".".join(str(p) for p in next_version(current, [c["bump"] for c in changes]))
    section = (
        f"## v{version}\n\n"
        + "".join(f"- **{c['category']}:** {c['summary']}\n" for c in changes)
        + "\n"
    )
    print(section, end="")

    if not dry_run:
        changelog = root / "CHANGELOG.md"
        old = changelog.read_text(encoding="utf-8") if changelog.exists() else ""
        if old.startswith("# Changelog\n\n"):
            header, rest = old.split("\n\n", 1)
            changelog.write_text(f"{header}\n\n{section}{rest}", encoding="utf-8", newline="\n")
        else:
            changelog.write_text(f"# Changelog\n\n{section}{old}", encoding="utf-8", newline="\n")

        updated_cargo = (
            text[: match.start()]
            + f"{match.group(1)}{version}{match.group(3)}"
            + text[match.end() :]
        )
        cargo_toml.write_text(updated_cargo, encoding="utf-8", newline="\n")
        cargo_lock = root / "Cargo.lock"
        if cargo_lock.exists():
            subprocess.check_call(
                ["cargo", "check", "--quiet", "--offline"],
                cwd=root,
            )
        for path in files:
            path.unlink()

    return version


def tag_release(root: pathlib.Path) -> str:
    status = subprocess.check_output(
        ["git", "status", "--porcelain"], cwd=root, text=True, encoding="utf-8"
    ).strip()
    if status:
        raise ValueError("working tree must be clean before tagging")

    cargo_toml = root / "Cargo.toml"
    match = CARGO_VERSION.search(cargo_toml.read_text(encoding="utf-8"))
    if not match:
        raise ValueError("Cargo.toml [package] must contain version = \"X.Y.Z\"")
    tag = f"v{match.group(2)}"
    subprocess.check_call(["git", "tag", "-a", tag, "-m", f"Release {tag}"], cwd=root)
    print(f"Created tag {tag}")
    return tag


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--tag", action="store_true")
    args = parser.parse_args()
    try:
        if args.tag:
            if args.prepare or args.dry_run:
                raise ValueError("--tag cannot be combined with --prepare or --dry-run")
            tag_release(ROOT)
            return 0
        if args.prepare and args.dry_run:
            raise ValueError("use either --prepare or --dry-run")
        prepare(ROOT, dry_run=not args.prepare)
        return 0
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
