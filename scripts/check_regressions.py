#!/usr/bin/env python3
"""Regression enforcement for tests/cln/bugfixes/.

For every *.cln file under tests/cln/bugfixes/ that carries an `// Expected output:`
header block, this script:
  1. Compiles the file with cln (release build).
  2. Runs the WASM through wasmtime_runner.
  3. Extracts stdout between the runner's `--- Output ---` markers.
  4. Diffs against the expected block from the header.

A file may instead carry an `// Expected error:` block: the compile must then
fail, and every listed line must appear in the compiler's output (stderr +
stdout). Use it for bugs where the compiler accepted bad code or reported an
error badly. Keep `// Expected output:` (empty) above it for the header rules.

Server-side code cannot run in wasmtime_runner (no host for the server
bridges). For those, `// Expected compile: success` (with an empty
`// Expected output:`) only checks that the compile succeeds.

A file whose `libraries:` line names a plugin that is not installed under
~/.cleen/plugins is skipped, so the pins also run where no plugins exist.

Exits non-zero on any mismatch. Intended to be wired into CI to catch silent
regressions on bugs that have already been resolved on errors.cleanlanguage.dev.

With --all, every file under tests/cln/ except future/ is checked, and the
`// Fixed in: compiler` marker is not required: any file with an
`// Expected output:` (or `// Expected error:`) header is checked. Files with
no header are counted as unchecked and listed with --list-unchecked.

Optional companion mode:
  --sync-resolved         pulls bugs marked resolved from the errors API and
                          creates skeleton test files for any that don't yet
                          exist locally (dev-only; requires ERROR_API_KEY).
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BUGFIXES_DIR = REPO_ROOT / "tests" / "cln" / "bugfixes"

# Prefer overrides from env, then fall back to the freshly-built release binaries.
# CI builds cln + wasmtime_runner into target/release before invoking this script.
# Locally, developers may point CLN / WASMTIME_RUNNER at ~/.cleen/bin/cln etc.
CLN_BIN = Path(os.environ.get("CLN") or REPO_ROOT / "target" / "release" / "cln")
RUNNER_BIN = Path(os.environ.get("WASMTIME_RUNNER") or REPO_ROOT / "target" / "release" / "wasmtime_runner")

HEADER_RE = re.compile(
    r"//\s*Expected output:\s*\n((?://[^\n]*\n)+)",
    re.MULTILINE,
)
OUTPUT_MARKER_START = "--- Output ---"
OUTPUT_MARKER_END = "--- End Output ---"


OPT_IN_MARKER = "// Fixed in: compiler"
CLN_ROOT = REPO_ROOT / "tests" / "cln"

# --all mode: check every annotated file, not only opted-in bugfix pins.
ALL_MODE = False


def opted_in(source: str) -> bool:
    return ALL_MODE or OPT_IN_MARKER in source


def parse_expected(source: str) -> list[str] | None:
    # Opt-in: only files that explicitly declare a `// Fixed in: compiler <ver>`
    # line are checked. Existing bugfixes/ files without this marker are treated
    # as legacy fixtures (may need plugins, may not have deterministic output).
    if not opted_in(source):
        return None
    m = HEADER_RE.search(source)
    if not m:
        return None
    raw_lines: list[str] = []
    for raw in m.group(1).splitlines():
        stripped = raw.lstrip()
        if not stripped.startswith("//"):
            break
        # Drop `//` and exactly one trailing space if present.
        content = stripped[2:]
        if content.startswith(" "):
            content = content[1:]
        # Stop when a new header field starts (e.g. `Fixed in:`, blank comment).
        if content == "" or re.match(r"^[A-Z][A-Za-z ]+:", content):
            break
        raw_lines.append(content.rstrip())
    # Compute common leading whitespace and strip it uniformly so header authors
    # can indent the expected block for readability without breaking the diff.
    non_empty = [l for l in raw_lines if l]
    if non_empty:
        indent = min(len(l) - len(l.lstrip(" ")) for l in non_empty)
        raw_lines = [l[indent:] if len(l) >= indent else l for l in raw_lines]
    while raw_lines and raw_lines[-1] == "":
        raw_lines.pop()
    return raw_lines


ERROR_HEADER_RE = re.compile(
    r"//\s*Expected error:\s*\n((?://[^\n]*\n)+)",
    re.MULTILINE,
)


def parse_expected_error(source: str) -> list[str] | None:
    """Substrings the failing compile must print, or None for a run test."""
    if not opted_in(source):
        return None
    m = ERROR_HEADER_RE.search(source)
    if not m:
        return None
    needles: list[str] = []
    for raw in m.group(1).splitlines():
        content = raw.lstrip()[2:].strip()
        if content == "" or re.match(r"^[A-Z][A-Za-z ]+:$", content):
            break
        needles.append(content)
    return needles


COMPILE_ONLY_MARKER = "// Expected compile: success"


def missing_plugins(source: str) -> list[str]:
    """Plugins the file's `libraries:` line (or a removed `plugins:` block,
    kept by a test that checks it is rejected) needs that are not installed."""
    root = Path(os.path.expanduser("~")) / ".cleen" / "plugins"
    names: list[str] = []
    line = re.search(r"^libraries:([^\n]*)$", source, re.MULTILINE)
    if line:
        names += [
            n.strip() if "." in n else "frame." + n.strip()
            for n in line.group(1).split("//")[0].split(",")
            if n.strip()
        ]
    m = re.search(r"^plugins:\s*\n((?:[ \t]+\S[^\n]*\n?)+)", source, re.MULTILINE)
    if m:
        names += [l.strip() for l in m.group(1).splitlines() if l.strip()]
    return [n for n in names if not (root / n / "plugin.toml").exists()]


def run_compile_only(cln_path: Path) -> tuple[bool, str]:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc = subprocess.run(
            [str(CLN_BIN), "compile", str(cln_path), "--output", str(wasm)],
            capture_output=True, text=True, timeout=60,
        )
        if proc.returncode != 0 or not wasm.exists():
            return False, f"COMPILE FAIL:\n{(proc.stderr or proc.stdout)[-2000:]}"
    return True, "OK (compiled)"


def run_error_case(cln_path: Path, needles: list[str]) -> tuple[bool, str]:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc = subprocess.run(
            [str(CLN_BIN), "compile", str(cln_path), "--output", str(wasm)],
            capture_output=True, text=True, timeout=20,
        )
    output = (proc.stderr or "") + (proc.stdout or "")
    if proc.returncode == 0:
        return False, "COMPILED, but the compile must fail"
    missing = [n for n in needles if n not in output]
    if missing:
        return False, (
            "ERROR TEXT MISMATCH\n  missing:\n    " + "\n    ".join(missing)
            + "\n  compiler output:\n    " + output[-2000:].replace("\n", "\n    ")
        )
    return True, f"OK (rejected, {len(needles)} lines matched)"


def extract_runner_stdout(raw: str) -> list[str]:
    lines = raw.splitlines()
    try:
        start = lines.index(OUTPUT_MARKER_START) + 1
    except ValueError:
        return []
    # A program that stops (an uncaught error, a broken contract) never
    # prints the end marker: its output is everything it printed up to the
    # stop (the runner's own error report goes to stderr).
    try:
        end = lines.index(OUTPUT_MARKER_END, start)
    except ValueError:
        end = len(lines)
    return [l.rstrip() for l in lines[start:end]]


TESTS_BLOCK_RE = re.compile(r"^tests:", re.MULTILINE)


def run_tests_block(cln_path: Path) -> list[str]:
    """The output of `cln test <file>` for a file with a `tests:` block: only
    a test build contains the tests (decision TST-03). The `Running tests
    for ...` header and blank lines are left out (an Expected-output header
    cannot hold a blank line); a compile error is the compiler's output."""
    proc = subprocess.run(
        [str(CLN_BIN), "test", str(cln_path)],
        capture_output=True, text=True, timeout=30,
    )
    lines = [l.rstrip() for l in proc.stdout.splitlines()]
    return [l for l in lines if l and not l.startswith("Running tests for ")]


def run_one(cln_path: Path) -> tuple[bool, str]:
    source = cln_path.read_text()
    if opted_in(source):
        absent = missing_plugins(source)
        if absent:
            return True, f"SKIP (plugin not installed: {', '.join(absent)})"
    if opted_in(source) and COMPILE_ONLY_MARKER in source:
        return run_compile_only(cln_path)
    needles = parse_expected_error(source)
    if needles:
        return run_error_case(cln_path, needles)
    expected = parse_expected(source)
    if expected is None:
        return True, "SKIP (no Expected output header)"

    if TESTS_BLOCK_RE.search(source):
        actual = run_tests_block(cln_path)
    else:
        with tempfile.TemporaryDirectory() as tmp:
            wasm = Path(tmp) / (cln_path.stem + ".wasm")
            compile_proc = subprocess.run(
                [str(CLN_BIN), "compile", str(cln_path), "--output", str(wasm)],
                capture_output=True, text=True, timeout=20,
            )
            if compile_proc.returncode != 0 or not wasm.exists():
                return False, f"COMPILE FAIL:\n{(compile_proc.stderr or compile_proc.stdout)[-2000:]}"
            run_proc = subprocess.run(
                [str(RUNNER_BIN), str(wasm)],
                capture_output=True, text=True, timeout=15,
            )
            runner_out = run_proc.stdout + run_proc.stderr
            if "UnknownImportError" in runner_out or "is not available in wasmtime_runner" in runner_out:
                # The plain runner has no host for this bridge (server, db,
                # file, time, ...): the program needs a real host to run.
                return True, "SKIP (needs a host bridge the plain runner lacks)"
            actual = extract_runner_stdout(run_proc.stdout)

    # The Expected-output header cannot express trailing blank lines (a blank
    # comment line ends the block, and parse_expected drops trailing blanks),
    # so trailing blank lines are not compared on the actual side either.
    while actual and actual[-1] == "":
        actual.pop()

    if actual == expected:
        return True, f"OK ({len(expected)} lines)"
    return False, (
        f"OUTPUT MISMATCH\n"
        f"  expected ({len(expected)}):\n    " + "\n    ".join(expected) + "\n"
        f"  actual   ({len(actual)}):\n    " + "\n    ".join(actual)
    )


def collect_files() -> list[Path]:
    if not ALL_MODE:
        return sorted(BUGFIXES_DIR.glob("*.cln"))
    # future/ holds unimplemented features; canaries/ are host programs run
    # by canary_matrix.py on real hosts (file, db, http, dev bridges).
    return sorted(
        p for p in CLN_ROOT.rglob("*.cln")
        if not {"future", "canaries"} & set(p.relative_to(CLN_ROOT).parts)
    )


def check(list_unchecked: bool = False) -> int:
    if not CLN_BIN.exists() or not RUNNER_BIN.exists():
        print(f"error: build cln + wasmtime_runner first (missing {CLN_BIN} or {RUNNER_BIN})", file=sys.stderr)
        return 2

    files = collect_files()
    if not files:
        print("no .cln files found", file=sys.stderr)
        return 2

    total = len(files)
    checked = 0
    failed: list[tuple[Path, str]] = []
    skipped = 0
    unchecked: list[Path] = []

    for f in files:
        ok, msg = run_one(f)
        if msg.startswith("SKIP"):
            skipped += 1
            if "no Expected output header" in msg:
                unchecked.append(f)
            continue
        checked += 1
        prefix = "PASS" if ok else "FAIL"
        name = str(f.relative_to(CLN_ROOT)) if ALL_MODE else f.name
        print(f"[{prefix}] {name}: {msg}")
        if not ok:
            failed.append((f, msg))

    print()
    if list_unchecked and unchecked:
        print("Unchecked (no Expected output / Expected error header):")
        for f in unchecked:
            print(f"  {f.relative_to(CLN_ROOT)}")
        print()
    print(f"Regression summary: {total} total, {checked} checked, {skipped} skipped "
          f"({len(unchecked)} without a header), {len(failed)} failed")
    return 0 if not failed else 1


def sync_resolved() -> int:
    api_key = os.environ.get("ERROR_API_KEY")
    if not api_key:
        keyfile = Path.home() / ".cleen" / "error-api-key"
        if keyfile.exists():
            api_key = keyfile.read_text().strip()
    if not api_key:
        print("error: ERROR_API_KEY not set and ~/.cleen/error-api-key missing", file=sys.stderr)
        return 2

    import urllib.request
    import json as jsonlib

    req = urllib.request.Request(
        "https://errors.cleanlanguage.dev/api/v1/bugs?component=compiler&status=resolved",
        headers={"X-API-Key": api_key},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        data = jsonlib.loads(resp.read())

    existing = {p.name for p in BUGFIXES_DIR.glob("*.cln")}
    added = 0
    for bug in data.get("bugs", []):
        fp_short = bug["fingerprint"][:12]
        code = (bug.get("error_code") or "unknown").lower().replace("-", "_")
        repro = (bug.get("minimal_repro") or "").strip()
        if not repro:
            continue
        candidate = f"{code}_{fp_short}.cln"
        if any(candidate == e or fp_short in e for e in existing):
            continue
        target = BUGFIXES_DIR / candidate
        header = (
            f"// Test: bugfixes/{target.stem}\n"
            f"// Grammar: TODO — cite grammar.ebnf production\n"
            f"// Semantic: {bug.get('error_code','?')} (tracking: {fp_short})\n"
            f"// Fixed in: compiler {bug.get('fixed_in_version','?')}\n"
            "//\n"
            "// Expected output:\n"
            "//   TODO — fill in from bug's expected_behavior field\n"
            "\n"
        )
        target.write_text(header + repro + "\n")
        print(f"created placeholder {target.name} (fill in Expected output before enabling)")
        added += 1

    print(f"Sync summary: {added} new placeholder(s) created; review + fill headers before committing.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--sync-resolved", action="store_true",
                    help="pull resolved bugs from the errors API and create placeholder .cln files")
    ap.add_argument("--all", action="store_true",
                    help="check every annotated file under tests/cln/ (except future/), not only bugfix pins")
    ap.add_argument("--list-unchecked", action="store_true",
                    help="list files that have no Expected output / Expected error header")
    args = ap.parse_args()
    if args.sync_resolved:
        return sync_resolved()
    global ALL_MODE
    ALL_MODE = args.all
    return check(list_unchecked=args.list_unchecked)


if __name__ == "__main__":
    sys.exit(main())
