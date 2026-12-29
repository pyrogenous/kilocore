"""Bump the kilocore version in Cargo.toml and Cargo.lock.

    python scripts/bump_version.py patch|minor|major [--dry-run]
    python scripts/bump_version.py patch|minor|major --from=1.2.3   (implies --dry-run)
    python scripts/bump_version.py current

Prints the resulting version (without a leading "v"). Any pre-release suffix on the
current version is dropped: 0.3.0-rc.1 + patch = 0.3.0.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CARGO_TOML = ROOT / "Cargo.toml"
CARGO_LOCK = ROOT / "Cargo.lock"
PACKAGE = "kilocore"

# `version = "..."` inside the [package] table (before the next table header).
TOML_VERSION = re.compile(r'(\[package\][^\[]*?\nversion\s*=\s*")([^"]+)(")', re.S)
LOCK_VERSION = re.compile(r'(\[\[package\]\]\nname = "' + PACKAGE + r'"\nversion = ")([^"]+)(")')
SEMVER = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$")


def current() -> str:
    m = TOML_VERSION.search(CARGO_TOML.read_text(encoding="utf-8"))
    if not m:
        sys.exit("bump_version: no [package] version in Cargo.toml")
    return m.group(2)


def bumped(version: str, part: str) -> str:
    m = SEMVER.match(version)
    if not m:
        sys.exit(f"bump_version: {version!r} is not a semantic version")
    major, minor, patch = (int(x) for x in m.groups())
    is_pre = "-" in version.split("+")[0]
    if part == "major":
        return f"{major + 1}.0.0"
    if part == "minor":
        return f"{major}.{minor + 1}.0"
    if part == "patch":
        # Releasing 1.2.3-rc.1 as a patch means releasing 1.2.3 itself.
        return f"{major}.{minor}.{patch if is_pre else patch + 1}"
    sys.exit(f"bump_version: unknown part {part!r} (patch, minor or major)")


def write(path: Path, pattern: re.Pattern[str], version: str) -> None:
    text = path.read_text(encoding="utf-8")
    new, count = pattern.subn(lambda m: m.group(1) + version + m.group(3), text, count=1)
    if count != 1:
        sys.exit(f"bump_version: version of {PACKAGE} not found in {path.name}")
    path.write_text(new, encoding="utf-8", newline="\n")


def main(argv: list[str]) -> None:
    args = [a for a in argv if not a.startswith("--")]
    if len(args) != 1:
        sys.exit(__doc__)
    if args[0] == "current":
        print(current())
        return
    base = next((a.split("=", 1)[1] for a in argv if a.startswith("--from=")), None)
    version = bumped(base or current(), args[0])
    if base is None and "--dry-run" not in argv:
        write(CARGO_TOML, TOML_VERSION, version)
        if CARGO_LOCK.exists():
            write(CARGO_LOCK, LOCK_VERSION, version)
    print(version)


if __name__ == "__main__":
    main(sys.argv[1:])
