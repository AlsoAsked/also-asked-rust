"""Check cargo-llvm-cov's text report against the coverage floors (plan section 4.1).

Usage:
    cargo llvm-cov report --show-missing-lines > .cache/coverage.txt
    python3 tools/check-coverage.py .cache/coverage.txt

The overall floor is COVERAGE_FLOOR (90) percent of lines of the shipped library, excluding the
generated locale constants and the in-crate conformance runner (which is test-only). The critical
floor is COVERAGE_CRITICAL_FLOOR (100) percent of lines of the webhook, retry and error files.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

CRITICAL = ["webhook.rs", "retry.rs", "error.rs"]


def floor(name: str, fallback: float) -> float:
    """Read one percentage floor from the environment."""
    text = os.environ.get(name, "")
    if text == "":
        return fallback
    value = float(text)
    if not 0 <= value <= 100:
        raise ValueError(f"{name} must be from 0 to 100, not {text!r}")
    return value


def parse_report(text: str) -> tuple[int, int, dict[str, tuple[int, int]], dict[str, list[int]]]:
    """Return the overall counts, per-file counts and each file's uncovered lines."""
    covered = 0
    total = 0
    files: dict[str, tuple[int, int]] = {}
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
                file_total = int(parts[7])
                file_missed = int(parts[8])
                files[name] = (file_total, file_missed)
                total += file_total
                covered += file_total - file_missed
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
    return covered, total, files, uncovered


def main(argv: list[str]) -> int:
    """Run the check."""
    if len(argv) != 2:
        print(__doc__.splitlines()[3], file=sys.stderr)
        return 2
    covered, total, files, uncovered = parse_report(
        Path(argv[1]).read_text(encoding="utf-8")
    )
    problems: list[str] = []
    overall = 100.0 * covered / total if total else 0.0
    overall_floor = floor("COVERAGE_FLOOR", 90.0)
    critical_floor = floor("COVERAGE_CRITICAL_FLOOR", 100.0)
    if overall < overall_floor:
        problems.append(
            f"overall line coverage {overall:.2f}% is below {overall_floor:.0f}%"
        )
    for relative in CRITICAL:
        if relative not in files:
            problems.append(f"{relative} is missing from the coverage report")
            continue
        file_total, _file_missed = files[relative]
        missing = uncovered.get(relative, [])
        if missing:
            problems.append(f"{relative} misses critical lines: {missing}")
        percent = 100.0 if file_total <= 0 else 100.0 * (file_total - len(missing)) / file_total
        if percent < critical_floor:
            problems.append(
                f"{relative} line coverage {percent:.2f}% is below {critical_floor:.0f}%"
            )
    for problem in problems:
        print(problem, file=sys.stderr)
    print(f"coverage: {overall:.2f}% overall ({covered}/{total} lines)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
