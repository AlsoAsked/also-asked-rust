"""Run every runnable example against its example session and compare standard output.

Usage: python3 tools/run_examples.py [--write] [name ...]
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

from harness import ROOT, SANDBOX_KEY, SIGNING_KEY, open_session, start_mock_server, stop_mock_server

NO_SESSION = {"sign_webhook", "verify_webhook", "testing"}
SCENARIO = {"custom_transport": "custom_http_client"}


def main() -> int:
    """Run the selected examples."""
    args = sys.argv[1:]
    write = "--write" in args
    wanted = [arg for arg in args if arg != "--write"]
    names = sorted(path.stem for path in (ROOT / "examples").glob("*.rs"))
    if wanted:
        unknown = sorted(set(wanted) - set(names))
        if unknown:
            print(f"unknown example names: {', '.join(unknown)}", file=sys.stderr)
            return 1
        names = [name for name in names if name in wanted]
    base, process, directory = start_mock_server()
    failures = 0
    ran = 0
    try:
        for name in names:
            binary = ROOT / "target" / "debug" / "examples" / name
            if not binary.is_file():
                print(f"missing {binary}; run cargo build --locked --examples first", file=sys.stderr)
                return 1
            env = os.environ.copy()
            env["ALSOASKED_API_KEY"] = SANDBOX_KEY
            env["ALSOASKED_WEBHOOK_SIGNING_KEY"] = SIGNING_KEY
            if name not in NO_SESSION:
                env["ALSOASKED_BASE_URL"] = open_session(base, SCENARIO.get(name, name))
            else:
                env.pop("ALSOASKED_BASE_URL", None)
            completed = subprocess.run(
                [str(binary)],
                cwd=ROOT,
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
                check=False,
            )
            ran += 1
            expected_path = ROOT / "examples" / "expected" / f"{name}.txt"
            if completed.returncode != 0:
                failures += 1
                print(
                    f"FAIL {name}: exit {completed.returncode}\n{completed.stdout}{completed.stderr}",
                    file=sys.stderr,
                )
            elif write:
                expected_path.parent.mkdir(parents=True, exist_ok=True)
                expected_path.write_text(completed.stdout, encoding="utf-8")
                print(f"wrote {expected_path.relative_to(ROOT)}")
            elif not expected_path.is_file() or expected_path.read_text(encoding="utf-8") != completed.stdout:
                failures += 1
                print(
                    f"FAIL {name}: output differs from {expected_path.relative_to(ROOT)}\n{completed.stdout}",
                    file=sys.stderr,
                )
            else:
                print(f"ok {name}")
    finally:
        stop_mock_server(process, directory)
    print(f"{ran - failures}/{ran} examples passed")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
