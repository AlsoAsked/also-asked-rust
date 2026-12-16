"""Check the .crate's contents against the package allow-list (plan section 4.3)."""

from __future__ import annotations

import sys
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWED_FILES = {"Cargo.toml", "Cargo.toml.orig", ".cargo_vcs_info.json", "Cargo.lock", "README.md", "CHANGELOG.md", "LICENSE"}


def main() -> int:
    """Check one .crate path."""
    if len(sys.argv) != 2:
        print(__doc__.splitlines()[0], file=sys.stderr)
        return 2
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    prefix = f"alsoasked-{version}/"
    with tarfile.open(sys.argv[1], "r:gz") as archive:
        names = [member.name for member in archive.getmembers() if member.isfile()]
    bad = sorted(
        name.removeprefix(prefix)
        for name in names
        if not name.startswith(prefix)
        or (
            name.removeprefix(prefix) not in ALLOWED_FILES
            and not name.removeprefix(prefix).startswith("src/")
        )
    )
    if bad:
        print(f"unexpected files in the .crate: {bad}", file=sys.stderr)
        return 1
    print(f"the .crate holds {len(names)} allowed files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
