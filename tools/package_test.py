"""The packaging test (plan sections 2.17 and 4.1).

Package the crate, check its contents, unpack the .crate into a clean Cargo project on the MSRV, and
run the quickstart example against the mock server. Nothing is uploaded.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

from harness import ROOT, SANDBOX_KEY, open_session, start_mock_server, stop_mock_server

ALLOWED = {"Cargo.toml", "Cargo.toml.orig", ".cargo_vcs_info.json", "Cargo.lock", "README.md", "CHANGELOG.md", "LICENSE"}


def main() -> int:
    """Run the packaging test."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--crate", type=Path, help="the built .crate to test instead of packaging")
    args = parser.parse_args()
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    if args.crate is None:
        subprocess.run(
            ["cargo", "package", "--locked", "--allow-dirty"],
            cwd=ROOT,
            check=True,
        )
        crate = ROOT / "target" / "package" / f"alsoasked-{version}.crate"
    else:
        crate = args.crate.resolve()
    with tarfile.open(crate, "r:gz") as archive:
        names = sorted(member.name for member in archive.getmembers() if member.isfile())
        bad = [
            name
            for name in names
            if not (
                name in ALLOWED
                or name.startswith(f"alsoasked-{version}/src/")
                or name in {f"alsoasked-{version}/{allowed}" for allowed in ALLOWED}
            )
        ]
        if bad:
            print(f"unexpected files in the .crate: {bad}", file=sys.stderr)
            return 1
        directory = Path(tempfile.mkdtemp(prefix="alsoasked-package-"))
        try:
            archive.extractall(directory, filter="data")
            vendor = directory / f"alsoasked-{version}"
            project = directory / "quickstart"
            (project / "src").mkdir(parents=True)
            (project / "Cargo.toml").write_text(
                f"""[package]
name = "alsoasked-quickstart-package-test"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
alsoasked = {{ path = "{vendor.as_posix()}" }}
tokio = {{ version = "1.54.1", features = ["macros", "rt-multi-thread"] }}
""",
                encoding="utf-8",
            )
            (project / "src" / "main.rs").write_text(
                (ROOT / "examples" / "quickstart.rs").read_text(encoding="utf-8"),
                encoding="utf-8",
            )
            base, mock, mock_directory = start_mock_server()
            try:
                session = open_session(base, "quickstart")
                env = os.environ.copy()
                env["ALSOASKED_API_KEY"] = SANDBOX_KEY
                env["ALSOASKED_BASE_URL"] = session
                toolchain = os.environ.get("RUST_MSRV", "1.88")
                completed = subprocess.run(
                    ["cargo", f"+{toolchain}", "run", "--quiet"],
                    cwd=project,
                    env=env,
                    capture_output=True,
                    text=True,
                    timeout=600,
                    check=False,
                )
                expected = (ROOT / "examples" / "expected" / "quickstart.txt").read_text(
                    encoding="utf-8"
                )
                if completed.returncode != 0:
                    print(
                        f"quickstart failed: {completed.stdout}{completed.stderr}",
                        file=sys.stderr,
                    )
                    return 1
                if completed.stdout != expected:
                    print(
                        f"quickstart output differs:\n{completed.stdout}\n--- expected ---\n{expected}",
                        file=sys.stderr,
                    )
                    return 1
                print(f"package test ok on Rust {toolchain}")
            finally:
                stop_mock_server(mock, mock_directory)
        finally:
            for path in sorted(directory.rglob("*"), reverse=True):
                if path.is_file():
                    path.unlink()
                elif path.is_dir():
                    path.rmdir()
            directory.rmdir()
    return 0


if __name__ == "__main__":
    sys.exit(main())
