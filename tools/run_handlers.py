"""Start each webhook handler on a loopback port and have the mock server deliver signed webhooks.

Usage: python3 tools/run_handlers.py [axum|actix ...]

It needs the framework examples built (`cargo build --manifest-path examples/Cargo.toml --bins`).
"""

from __future__ import annotations

import os
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

from harness import ROOT, SANDBOX_KEY, SIGNING_KEY, deliver, start_mock_server, stop_mock_server

EXPECTED: list[tuple[str, int | tuple[int, int]]] = [
    ("valid", (200, 299)),
    ("tampered", (401, 401)),
    ("stale", (401, 401)),
    ("empty", (200, 299)),
    ("other-environment", (200, 299)),
    ("large", (200, 299)),
]
BINARIES = {"axum": "webhooks-axum", "actix": "webhooks-actix"}


def free_port() -> int:
    """Return an unused loopback port."""
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return int(probe.getsockname()[1])


def wait_for_port(port: int, process: subprocess.Popen[str]) -> None:
    """Wait until the handler listens, failing if it exits."""
    for _ in range(200):
        if process.poll() is not None:
            raise RuntimeError(f"the handler exited with {process.returncode}")
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=1):
                return
        except urllib.error.HTTPError:
            return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError(f"nothing listened on port {port}")


def main() -> int:
    """Run the selected handlers."""
    wanted = sys.argv[1:] or list(BINARIES)
    unknown = sorted(set(wanted) - set(BINARIES))
    if unknown:
        print(f"unknown handler names: {', '.join(unknown)}", file=sys.stderr)
        return 1
    base, mock, directory = start_mock_server()
    failures = 0
    try:
        for name in wanted:
            binary = ROOT / "examples" / "target" / "debug" / BINARIES[name]
            if not binary.is_file():
                print(
                    f"missing {binary}; run cargo build --manifest-path examples/Cargo.toml --bins",
                    file=sys.stderr,
                )
                return 1
            port = free_port()
            env = os.environ.copy()
            env.update(
                {
                    "PORT": str(port),
                    "ALSOASKED_API_KEY": SANDBOX_KEY,
                    "ALSOASKED_WEBHOOK_SIGNING_KEY": SIGNING_KEY,
                }
            )
            process = subprocess.Popen(
                [str(binary)],
                cwd=ROOT / "examples",
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            queued: list[str] = []

            def read_output() -> None:
                assert process.stdout is not None
                for line in process.stdout:
                    if line.startswith("Queued search "):
                        queued.append(line.strip())

            reader = threading.Thread(target=read_output, daemon=True)
            reader.start()
            try:
                wait_for_port(port, process)
                url = f"http://127.0.0.1:{port}/webhooks/alsoasked"
                for kind, expected_status in EXPECTED:
                    record = deliver(
                        base,
                        url,
                        kind,
                        environment="sandbox",
                        size=2 * 1024 * 1024 if kind == "large" else None,
                    )
                    status = int(record["status"])  # type: ignore[arg-type]
                    if isinstance(expected_status, tuple):
                        ok = expected_status[0] <= status <= expected_status[1]
                    else:
                        ok = status == expected_status
                    if ok:
                        print(f"ok {name} {kind}: {status}")
                    else:
                        failures += 1
                        print(f"FAIL {name} {kind}: answered {status}", file=sys.stderr)
                for _ in range(40):
                    if len(queued) >= 2:
                        break
                    time.sleep(0.05)
                time.sleep(0.25)
                if len(queued) == 2:
                    print(f"ok {name} queued {len(queued)} searches")
                else:
                    failures += 1
                    print(
                        f"FAIL {name}: queued {len(queued)} searches, expected 2 (valid and large)",
                        file=sys.stderr,
                    )
            finally:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                reader.join(timeout=1)
    finally:
        stop_mock_server(mock, directory)
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
