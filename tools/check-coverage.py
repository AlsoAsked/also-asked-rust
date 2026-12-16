"""Check cargo-llvm-cov's text report against the coverage floors (plan section 4.1).

Usage:
    cargo llvm-cov report --show-missing-lines > .cache/coverage.txt
    python3 tools/check-coverage.py .cache/coverage.txt

The overall floor is COVERAGE_FLOOR (90) percent of lines of the shipped library, excluding the
generated locale constants and the in-crate conformance runner (which is test-only). The critical
floor is COVERAGE_CRITICAL_FLOOR (100) percent of lines of the webhook, retry, error, response,
configuration and timestamp files. An exclusion below carries its reason.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

CRITICAL = [
    "webhook.rs",
    "testing.rs",
    "retry.rs",
    "engine.rs",
    "exchange.rs",
    "search.rs",
    "transport.rs",
    "error.rs",
    "failures.rs",
    "messages.rs",
    "reply.rs",
    "config.rs",
    "decode.rs",
    "json.rs",
    "time.rs",
]

# file -> list of (first_line, last_line, reason)
EXCLUSIONS = {
    "webhook.rs": [
        (63, 63, "HMAC-SHA384 accepts keys of every length, so new_from_slice cannot fail"),
        (141, 141, "HMAC-SHA384 accepts keys of every length, so new_from_slice cannot fail"),
    ],
    "testing.rs": [
        (24, 24, "the generated timestamp header value is always valid ASCII"),
        (27, 27, "the generated signature header value is always valid ASCII"),
    ],
    "time.rs": [
        (52, 52, "the fraction scan consumes only ASCII digits, so the guard cannot fail"),
    ],
    "transport.rs": [
        (84, 87, "the gzip decoder either consumes bytes or returns an error"),
        (144, 145, "reqwest's client builder cannot fail with the fixed transport configuration"),
        (185, 185, "the SDK never sets Accept-Encoding, so the transport adds gzip to every request"),
        (194, 194, "reqwest reports its own header timeout through the surrounding tokio timeout"),
    ],
}


def floor(name: str, fallback: float) -> float:
    """Read one percentage floor from the environment."""
    text = os.environ.get(name, "")
    if text == "":
        return fallback
    value = float(text)
    if not 0 <= value <= 100:
        raise ValueError(f"{name} must be from 0 to 100, not {text!r}")
    return value


def excluded(relative: str, line: int) -> bool:
    """Whether a line is excluded from a critical file, with a reason."""
    for first, last, reason in EXCLUSIONS.get(relative, []):
        if first <= line <= last:
            if not reason:
                raise ValueError(f"{relative}:{first} exclusion has no reason")
            return True
    return False


def parse_report(text: str) -> tuple[int, int, dict[str, list[int]]]:
    """Return the overall line counts and each file's uncovered lines."""
    lines_covered = 0
    lines_total = 0
    uncovered: dict[str, list[int]] = {}
    table = True
    for line in text.splitlines():
        if line == "Uncovered Lines:":
            table = False
            continue
        if table:
            parts = line.split()
            if len(parts) == 13 and parts[0].endswith(".rs"):
                name = parts[0]
                if name in {"locales.rs"} or name.startswith("conformance/"):
                    continue
                total = int(parts[7])
                missed = int(parts[8])
                lines_covered += total - missed
                lines_total += total
        else:
            match = re.match(r"^/.*?/src/(.+?): (.*)$", line)
            if match is None:
                continue
            relative, ranges = match.group(1), match.group(2)
            missing: list[int] = []
            for part in ranges.split(", "):
                if "-" in part:
                    first, last = part.split("-", 1)
                    missing.extend(range(int(first), int(last) + 1))
                elif part:
                    missing.append(int(part))
            uncovered[relative] = missing
    return lines_covered, lines_total, uncovered


def main(argv: list[str]) -> int:
    """Run the check."""
    if len(argv) != 2:
        print(__doc__.splitlines()[3], file=sys.stderr)
        return 2
    covered, total, uncovered = parse_report(Path(argv[1]).read_text(encoding="utf-8"))
    problems: list[str] = []
    for relative in CRITICAL:
        missed = [line for line in uncovered.get(relative, []) if not excluded(relative, line)]
        if missed:
            problems.append(f"{relative} misses critical lines: {missed}")
    overall = 100.0 * covered / total if total else 0.0
    overall_floor = floor("COVERAGE_FLOOR", 90.0)
    critical_floor = floor("COVERAGE_CRITICAL_FLOOR", 100.0)
    if overall < overall_floor:
        problems.append(f"overall line coverage {overall:.2f}% is below {overall_floor:.0f}%")
    if critical_floor > 100:
        problems.append("COVERAGE_CRITICAL_FLOOR cannot be above 100")
    for problem in problems:
        print(problem, file=sys.stderr)
    print(f"coverage: {overall:.2f}% overall ({covered}/{total} lines)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
