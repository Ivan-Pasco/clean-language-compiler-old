#!/usr/bin/env python3
"""The .cln corpus check: every program in tests/cln/ is compiled, and checked
against what its header says it must do.

Default mode checks the tests/cln/bugfixes/ pins (files with a
`// Fixed in: compiler` line). With --all, every file under tests/cln/
except future/ and canaries/ is checked. Each file is one of:

  run        `// Expected output:` lines. The program is compiled, run in
             wasmtime_runner, and its stdout must equal the lines. It must
             end normally (exit 0, `--- End Output ---` printed), unless it
             is expected to stop: an expected line is a trap report
             (`error[RUNxxx]: ...`), or the header says
             `// Expected exit: error` (for the stops the spec prints without
             a code, such as `range step is 0`). Then it must stop (non-zero
             exit, no end marker).
  tests      a run file with a `tests:` block: the output of `cln test`.
  error      `// Expected error:` lines. The compile must fail with a
             diagnostic (exit 1, not a crash) and print every line.
  compile    `// Expected compile: success`: the compile must succeed and the
             module must be valid WebAssembly. For server code the plain
             runner has no host for.
  smoke      (--all only) no header. The file must compile to a valid module.
             A file without `start:` that does not compile alone is a module
             of a multi-file test and is skipped. Smoke files are counted:
             their number may only go down (tests/.regression_unchecked_max),
             because a smoke check proves much less than an expected output.

Every compile, in every kind, fails the check when the compiler crashes
(a Rust panic or any exit code other than 0 and 1): an internal compiler
error is never an acceptable answer, even to bad code.

--opt-levels 0,2 compiles and runs every run file at each level: the output
must be the same at every optimisation level (CI checks 0 and 2).

A file whose `libraries:` line names a plugin that is not installed under
~/.cleen/plugins is skipped, so the pins also run where no plugins exist.
Exits non-zero on any failure.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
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
# The most files --all may leave unchecked (no Expected output / Expected
# error header). The number only goes down.
UNCHECKED_MAX_FILE = REPO_ROOT / "tests" / ".regression_unchecked_max"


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
EXPECTED_EXIT_ERROR = re.compile(r"^//\s*Expected exit:\s*error\s*$", re.MULTILINE)
RUNTIME_ERROR_LINE = re.compile(r"^error\[RUN\d{3}\]")
START_RE = re.compile(r"^start:", re.MULTILINE)

# Exit codes of `cln compile`: 0 compiled, 1 reported a diagnostic. Anything
# else (101 is a Rust panic, negative is a signal) is a compiler crash.
COMPILE_OK_CODES = (0, 1)

OPT_LEVELS = ["2"]


class Result:
    """The outcome of one file: status is PASS, FAIL or SKIP."""

    def __init__(self, status: str, msg: str, kind: str = ""):
        self.status = status
        self.msg = msg
        self.kind = kind


def compile_file(cln_path: Path, wasm: Path, opt: str = "2", timeout: int = 60):
    """Compile; return (proc, crash message or None)."""
    proc = subprocess.run(
        [str(CLN_BIN), "compile", str(cln_path), "--output", str(wasm), "--opt-level", opt],
        capture_output=True, text=True, timeout=timeout,
    )
    out = (proc.stderr or "") + (proc.stdout or "")
    if proc.returncode not in COMPILE_OK_CODES or "panicked at" in out:
        return proc, (
            f"COMPILER CRASH (exit {proc.returncode}) at -O{opt}:\n" + out[-2000:]
        )
    return proc, None


def validate(wasm: Path) -> str | None:
    """None when the module is valid WebAssembly, else the reason."""
    proc = subprocess.run(
        [str(RUNNER_BIN), "--validate", str(wasm)],
        capture_output=True, text=True, timeout=30,
    )
    if proc.returncode != 0:
        return "INVALID WASM:\n" + (proc.stderr or proc.stdout)[-2000:]
    return None


def run_compile_only(cln_path: Path) -> Result:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc, crash = compile_file(cln_path, wasm)
        if crash:
            return Result("FAIL", crash, "compile")
        if proc.returncode != 0 or not wasm.exists():
            return Result("FAIL", f"COMPILE FAIL:\n{(proc.stderr or proc.stdout)[-2000:]}", "compile")
        bad = validate(wasm)
        if bad:
            return Result("FAIL", bad, "compile")
    return Result("PASS", "OK (compiled, valid)", "compile")


def run_smoke(cln_path: Path, source: str) -> Result:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc, crash = compile_file(cln_path, wasm)
        if crash:
            return Result("FAIL", crash, "smoke")
        if proc.returncode != 0 or not wasm.exists():
            if not START_RE.search(source):
                return Result("SKIP", "SKIP (module of a multi-file test)", "module")
            return Result("FAIL", f"COMPILE FAIL (no header, must compile):\n{(proc.stderr or proc.stdout)[-2000:]}", "smoke")
        bad = validate(wasm)
        if bad:
            return Result("FAIL", bad, "smoke")
    return Result("PASS", "OK (smoke: compiled, valid)", "smoke")


def run_error_case(cln_path: Path, needles: list[str]) -> Result:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc, crash = compile_file(cln_path, wasm, timeout=20)
    if crash:
        return Result("FAIL", crash, "error")
    output = (proc.stderr or "") + (proc.stdout or "")
    if proc.returncode == 0:
        return Result("FAIL", "COMPILED, but the compile must fail", "error")
    missing = [n for n in needles if n not in output]
    if missing:
        return Result("FAIL", (
            "ERROR TEXT MISMATCH\n  missing:\n    " + "\n    ".join(missing)
            + "\n  compiler output:\n    " + output[-2000:].replace("\n", "\n    ")
        ), "error")
    return Result("PASS", f"OK (rejected, {len(needles)} lines matched)", "error")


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


def expects_stop(source: str, expected: list[str]) -> bool:
    """The program is meant to stop with a run-time error."""
    if EXPECTED_EXIT_ERROR.search(source):
        return True
    # A trap prints `error[RUNxxx]: ...` (a contract report adds indented
    # lines under it) and stops: nothing the program prints comes after it.
    return any(RUNTIME_ERROR_LINE.match(line) for line in expected)


def run_program(cln_path: Path, source: str, expected: list[str], opt: str) -> Result:
    with tempfile.TemporaryDirectory() as tmp:
        wasm = Path(tmp) / (cln_path.stem + ".wasm")
        proc, crash = compile_file(cln_path, wasm, opt, timeout=20)
        if crash:
            return Result("FAIL", crash, "run")
        if proc.returncode != 0 or not wasm.exists():
            return Result("FAIL", f"COMPILE FAIL at -O{opt}:\n{(proc.stderr or proc.stdout)[-2000:]}", "run")
        # Each program runs in an empty folder of its own, so file.* calls
        # never see files from another test or from the checkout.
        work = Path(tmp) / "work"
        work.mkdir()
        run_proc = subprocess.run(
            [str(RUNNER_BIN.resolve()), str(wasm.resolve())],
            capture_output=True, text=True, timeout=15, cwd=work,
        )
        runner_out = run_proc.stdout + run_proc.stderr
        if "UnknownImportError" in runner_out or "is not available in wasmtime_runner" in runner_out:
            # The plain runner has no host for this bridge (server, db,
            # file, time, ...): the program needs a real host to run, so
            # only the module itself is checked.
            bad = validate(wasm)
            if bad:
                return Result("FAIL", bad, "run")
            return Result("SKIP", "SKIP (needs a host bridge the plain runner lacks; module valid)", "host")
        actual = extract_runner_stdout(run_proc.stdout)

    # The Expected-output header cannot express trailing blank lines (a blank
    # comment line ends the block, and parse_expected drops trailing blanks),
    # so trailing blank lines are not compared on the actual side either.
    while actual and actual[-1] == "":
        actual.pop()

    if actual != expected:
        return Result("FAIL", (
            f"OUTPUT MISMATCH at -O{opt}\n"
            f"  expected ({len(expected)}):\n    " + "\n    ".join(expected) + "\n"
            f"  actual   ({len(actual)}):\n    " + "\n    ".join(actual)
            + ("\n  runner stderr:\n    " + run_proc.stderr[-800:].replace("\n", "\n    ")
               if run_proc.returncode != 0 else "")
        ), "run")

    finished = run_proc.returncode == 0 and OUTPUT_MARKER_END in run_proc.stdout
    if expects_stop(source, expected):
        if finished:
            return Result("FAIL", (
                f"EXIT MISMATCH at -O{opt}: the program must stop with its run-time "
                "error, but it ended normally"
            ), "run")
    elif not finished:
        return Result("FAIL", (
            f"EXIT MISMATCH at -O{opt}: the output matched, but the program did not end "
            f"normally (exit {run_proc.returncode}). If stopping is intended, end the "
            "expected output with its `error[RUNxxx]` line or add `// Expected exit: error`.\n"
            "  runner stderr:\n    " + run_proc.stderr[-1200:].replace("\n", "\n    ")
        ), "run")
    return Result("PASS", f"OK ({len(expected)} lines)", "run")


def run_one(cln_path: Path) -> Result:
    source = cln_path.read_text()
    if opted_in(source):
        absent = missing_plugins(source)
        if absent:
            return Result("SKIP", f"SKIP (plugin not installed: {', '.join(absent)})", "plugin")
    if opted_in(source) and COMPILE_ONLY_MARKER in source:
        return run_compile_only(cln_path)
    needles = parse_expected_error(source)
    if needles:
        return run_error_case(cln_path, needles)
    expected = parse_expected(source)
    if expected is None:
        if ALL_MODE:
            return run_smoke(cln_path, source)
        return Result("SKIP", "SKIP (no Expected output header)", "none")

    if TESTS_BLOCK_RE.search(source):
        proc = subprocess.run(
            [str(CLN_BIN), "test", str(cln_path)],
            capture_output=True, text=True, timeout=30,
        )
        out = (proc.stderr or "") + (proc.stdout or "")
        if proc.returncode not in COMPILE_OK_CODES or "panicked at" in out:
            return Result("FAIL", f"COMPILER CRASH (exit {proc.returncode}) in cln test:\n" + out[-2000:], "tests")
        actual = [l.rstrip() for l in proc.stdout.splitlines()]
        actual = [l for l in actual if l and not l.startswith("Running tests for ")]
        if actual == expected:
            return Result("PASS", f"OK ({len(expected)} lines)", "tests")
        return Result("FAIL", (
            "OUTPUT MISMATCH (cln test)\n"
            f"  expected ({len(expected)}):\n    " + "\n    ".join(expected) + "\n"
            f"  actual   ({len(actual)}):\n    " + "\n    ".join(actual)
        ), "tests")

    for opt in OPT_LEVELS:
        r = run_program(cln_path, source, expected, opt)
        if r.status != "PASS":
            return r
    levels = ",".join(OPT_LEVELS)
    return Result("PASS", f"OK ({len(expected)} lines, -O{levels})", "run")


def collect_files() -> list[Path]:
    if not ALL_MODE:
        return sorted(BUGFIXES_DIR.glob("*.cln"))
    # future/ holds unimplemented features; canaries/ are host programs
    # (file, db, http, dev bridges) the plain runner cannot execute.
    return sorted(
        p for p in CLN_ROOT.rglob("*.cln")
        if not {"future", "canaries"} & set(p.relative_to(CLN_ROOT).parts)
    )


def check(list_unchecked: bool = False, jobs: int = 1, quiet: bool = False) -> int:
    if not CLN_BIN.exists() or not RUNNER_BIN.exists():
        print(f"error: build cln + wasmtime_runner first (missing {CLN_BIN} or {RUNNER_BIN})", file=sys.stderr)
        return 2

    files = collect_files()
    if not files:
        print("no .cln files found", file=sys.stderr)
        return 2

    def safe_run(f: Path) -> Result:
        try:
            return run_one(f)
        except subprocess.TimeoutExpired as e:
            return Result("FAIL", f"TIMEOUT after {e.timeout}s: {' '.join(map(str, e.cmd))}", "timeout")

    with ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        results = list(pool.map(safe_run, files))

    kinds: Counter[str] = Counter()
    failed: list[tuple[Path, Result]] = []
    skipped = 0
    unchecked: list[Path] = []
    for f, r in zip(files, results):
        name = str(f.relative_to(CLN_ROOT)) if ALL_MODE else f.name
        if r.status == "SKIP":
            skipped += 1
            continue
        kinds[r.kind] += 1
        if r.kind == "smoke":
            unchecked.append(f)
        if r.status == "FAIL":
            failed.append((f, r))
            print(f"[FAIL] {name}: {r.msg}")
        elif not quiet:
            print(f"[PASS] {name}: {r.msg}")

    print()
    if list_unchecked and unchecked:
        print("Smoke only (no Expected output / Expected error header):")
        for f in unchecked:
            print(f"  {f.relative_to(CLN_ROOT)}")
        print()
    by_kind = ", ".join(f"{k} {v}" for k, v in sorted(kinds.items()))
    print(f"Regression summary: {len(files)} total, {len(files) - skipped} checked ({by_kind}), "
          f"{skipped} skipped, {len(failed)} failed; run files at -O{','.join(OPT_LEVELS)}")
    if failed:
        print("\nFailed:")
        for f, r in failed:
            print(f"  {f.relative_to(CLN_ROOT)}: {r.msg.splitlines()[0]}")
        return 1
    if ALL_MODE:
        try:
            allowed = int(UNCHECKED_MAX_FILE.read_text().split()[0])
        except (OSError, ValueError, IndexError):
            print(f"error: {UNCHECKED_MAX_FILE} must hold one number", file=sys.stderr)
            return 2
        if len(unchecked) > allowed:
            print(f"error: {len(unchecked)} files have no Expected output / Expected error "
                  f"header (smoke only), more than the {allowed} allowed by {UNCHECKED_MAX_FILE.name}. "
                  f"Add a header to the new files (--list-unchecked shows them).",
                  file=sys.stderr)
            return 1
        if len(unchecked) < allowed:
            print(f"note: only {len(unchecked)} files lack a header; lower "
                  f"{UNCHECKED_MAX_FILE.name} from {allowed} to keep the gain.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--all", action="store_true",
                    help="check every file under tests/cln/ (except future/ and canaries/), not only bugfix pins")
    ap.add_argument("--list-unchecked", action="store_true",
                    help="list files that have no Expected output / Expected error header")
    ap.add_argument("--opt-levels", default="2",
                    help="comma-separated optimisation levels every run file is compiled and run at (default: 2)")
    ap.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 1,
                    help="files checked in parallel (default: number of CPUs)")
    ap.add_argument("-q", "--quiet", action="store_true", help="print only failures and the summary")
    args = ap.parse_args()
    global ALL_MODE, OPT_LEVELS
    ALL_MODE = args.all
    OPT_LEVELS = [l.strip() for l in args.opt_levels.split(",") if l.strip()]
    if not OPT_LEVELS or any(l not in {"0", "1", "2", "3"} for l in OPT_LEVELS):
        ap.error("--opt-levels takes levels 0-3, e.g. 0,2")
    return check(list_unchecked=args.list_unchecked, jobs=args.jobs, quiet=args.quiet)


if __name__ == "__main__":
    sys.exit(main())
