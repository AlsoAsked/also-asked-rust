"""Check the .crate's contents against the package allow-list (plan section 4.3)."""

from __future__ import annotations

import sys
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWED_FILES = {
    "Cargo.toml",
    "Cargo.toml.orig",
    ".cargo_vcs_info.json",
    "Cargo.lock",
    "README.md",
    "CHANGELOG.md",
    "LICENSE",
    "build.rs",
}


def problems(crate: Path) -> list[str]:
    """Return the unexpected files in one .crate."""
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    prefix = f"alsoasked-{version}/"
    with tarfile.open(crate, "r:gz") as archive:
        names = [member.name for member in archive.getmembers() if member.isfile()]
    bad = []
    for name in names:
        if not name.startswith(prefix):
            bad.append(name)
            continue
        relative = name.removeprefix(prefix)
        if relative in ALLOWED_FILES or (
            relative.startswith("src/") and not relative.startswith("src/conformance/")
        ):
            continue
        bad.append(relative)
    return sorted(bad)


def main() -> int:
    """Check one .crate path."""
    if len(sys.argv) != 2:
        print(__doc__.splitlines()[0], file=sys.stderr)
        return 2
    crate = Path(sys.argv[1])
    bad = problems(crate)
    if bad:
        print(f"unexpected files in the .crate: {bad}", file=sys.stderr)
        return 1
    with tarfile.open(crate, "r:gz") as archive:
        count = sum(1 for member in archive.getmembers() if member.isfile())
    print(f"the .crate holds {count} allowed files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
