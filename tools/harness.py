"""Shared helpers for running examples, webhook handlers and the packaging test against the mock server."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SANDBOX_KEY = f"aa-sandbox-conformance{'0' * 32}"
SIGNING_KEY = "0" * 96


def start_mock_server() -> tuple[str, subprocess.Popen[bytes], Path]:
    """Start the conformance mock server on a loopback port and return its base URL."""
    directory = Path(tempfile.mkdtemp(prefix="alsoasked-mock-"))
    port_file = directory / "port"
    log = (directory / "mock.log").open("wb")
    process = subprocess.Popen(
        [
            sys.executable,
            "-I",
            "-S",
            str(ROOT / "conformance" / "mock" / "server.py"),
            "--port",
            "0",
            "--port-file",
            str(port_file),
        ],
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    for _ in range(100):
        if port_file.is_file() and port_file.stat().st_size > 0:
            break
        if process.poll() is not None:
            log.close()
            raise RuntimeError(f"the mock server exited early: {(directory / 'mock.log').read_text()}")
        time.sleep(0.1)
    else:
        process.terminate()
        log.close()
        raise RuntimeError("the mock server did not write its port")
    base = f"http://127.0.0.1:{port_file.read_text().strip()}"
    return base, process, directory


def stop_mock_server(process: subprocess.Popen[bytes], directory: Path) -> None:
    """Stop the mock server and remove its temporary directory."""
    process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
    for path in directory.iterdir():
        path.unlink()
    directory.rmdir()


def open_session(base: str, example: str) -> str:
    """Open an example session and return its base URL."""
    request = urllib.request.Request(
        f"{base}/_mock/sessions",
        data=json.dumps({"example": example, "timeScale": 0.01}).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=10) as response:
        body = json.load(response)
    return str(body["baseUrl"])


def deliver(
    base: str,
    url: str,
    kind: str,
    signing_key: str = SIGNING_KEY,
    *,
    environment: str = "sandbox",
    size: int | None = None,
) -> dict[str, object]:
    """Have the mock server deliver one signed webhook and return its record."""
    spec: dict[str, object] = {
        "url": url,
        "signingKey": signing_key,
        "kind": kind,
        "environment": environment,
    }
    if size is not None:
        spec["bytes"] = size
    request = urllib.request.Request(
        f"{base}/_mock/deliver",
        data=json.dumps(spec).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)
