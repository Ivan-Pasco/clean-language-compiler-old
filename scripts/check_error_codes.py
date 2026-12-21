#!/usr/bin/env python3
"""Error-code coverage: every error code the compiler can report must be
asserted by at least one test.

A code counts as asserted when a test checks that it is printed, not when a
test only mentions it in a comment:

  - a tests/cln/ file lists it in its `// Expected error:` or
    `// Expected output:` block (checked by scripts/check_regressions.py);
  - a Rust integration test (tests/*.rs) or a unit test in src/ (the code
    after `#[cfg(test)]`) names it in a string literal ("SEM001",
    "error[SEM001]").

The codes come from the code index of foundation/docs/platform/error-codes.md
(section 5), read from the copy build.rs vendors into src/error/spec/. Rows whose name is `—` (not in the old toolchain) and rows that
say the compiler never emits the code are left out.

Codes not asserted yet are listed in tests/.error_codes_unasserted.txt. The
check fails when a code is unasserted and not on that list, so a new code
always arrives with its test. The list may only shrink: when a listed code
gets a test, the check says so and the line should be deleted.

    python3 scripts/check_error_codes.py            # check
    python3 scripts/check_error_codes.py --report   # per-family table
"""

from __future__ import annotations

import argparse
import re
import sys
from collections import defaultdict
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
# build.rs vendors the registry into src/error/spec/ (committed), so the
# check also runs where the foundation folder is not checked out (CI).
REGISTRY = REPO_ROOT / "src" / "error" / "spec" / "error-codes.md"
CLN_ROOT = REPO_ROOT / "tests" / "cln"
RUST_TESTS = REPO_ROOT / "tests"
SRC = REPO_ROOT / "src"
BASELINE = REPO_ROOT / "tests" / ".error_codes_unasserted.txt"

ROW = re.compile(r"^\|\s*([A-Z]+[0-9]{3})\s*\|\s*([^|]*)\|(.*)$")
NOT_EMITTED = re.compile(
    r"Not available in the old toolchain|never emit|Defined but never emitted|"
    r"Not reachable from (?:application )?source",
    re.IGNORECASE,
)
CODE = re.compile(r"\b([A-Z]+[0-9]{3})\b")
RUST_STRING_CODE = re.compile(r'"[^"\n]*?\b([A-Z]+[0-9]{3})\b[^"\n]*"')
BLOCKS = (
    re.compile(r"//\s*Expected error:\s*\n((?://[^\n]*\n)+)"),
    re.compile(r"//\s*Expected output:\s*\n((?://[^\n]*\n)+)"),
)


def registry_codes() -> dict[str, str]:
    """{code: family} for every code the compiler can report."""
    text = REGISTRY.read_text(encoding="utf-8")
    index = text.split("## 5. Code Index", 1)[-1].split("## 6. Reserved Codes", 1)[0]
    codes: dict[str, str] = {}
    for line in index.splitlines():
        m = ROW.match(line)
        if not m:
            continue
        code, name, rest = m.group(1), m.group(2).strip(), m.group(3)
        if name in ("—", "-", "") or NOT_EMITTED.search(rest):
            continue
        codes[code] = re.sub(r"[0-9]+$", "", code)
    return codes


def asserted_in_cln() -> dict[str, list[Path]]:
    hits: dict[str, list[Path]] = defaultdict(list)
    for cln in sorted(CLN_ROOT.rglob("*.cln")):
        if "future" in cln.parts:
            continue
        text = cln.read_text(encoding="utf-8", errors="replace")
        found: set[str] = set()
        for block in (b for rx in BLOCKS for b in rx.findall(text)):
            for line in block.splitlines():
                content = line.lstrip()[2:].strip()
                if re.match(r"^[A-Z][A-Za-z ]+:$", content):
                    break
                found.update(CODE.findall(content))
        for code in found:
            hits[code].append(cln)
    return hits


def asserted_in_rust() -> dict[str, list[Path]]:
    hits: dict[str, list[Path]] = defaultdict(list)
    files = list(RUST_TESTS.glob("*.rs")) + list(RUST_TESTS.glob("*/**/*.rs"))
    for rs in sorted(files):
        text = rs.read_text(encoding="utf-8", errors="replace")
        for code in set(RUST_STRING_CODE.findall(text)):
            hits[code].append(rs)
    for rs in sorted(SRC.rglob("*.rs")):
        text = rs.read_text(encoding="utf-8", errors="replace")
        if rs.name not in ("tests.rs",) and "#[cfg(test)]" not in text:
            continue
        test_part = text if rs.name == "tests.rs" else text.split("#[cfg(test)]", 1)[1]
        for code in set(RUST_STRING_CODE.findall(test_part)):
            hits[code].append(rs)
    return hits


def load_baseline() -> set[str]:
    if not BASELINE.exists():
        return set()
    codes = set()
    for line in BASELINE.read_text().splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            codes.add(line.split()[0])
    return codes


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--report", action="store_true", help="print coverage per family")
    ap.add_argument("--list", action="store_true", help="print every unasserted code")
    args = ap.parse_args()

    if not REGISTRY.exists():
        print(f"error: registry not found at {REGISTRY}", file=sys.stderr)
        return 2
    codes = registry_codes()
    cln, rust = asserted_in_cln(), asserted_in_rust()
    asserted = {c for c in codes if c in cln or c in rust}
    unasserted = sorted(set(codes) - asserted)
    baseline = load_baseline()

    if args.report:
        fams: dict[str, list[int]] = defaultdict(lambda: [0, 0])
        for c, fam in codes.items():
            fams[fam][1] += 1
            fams[fam][0] += c in asserted
        print(f"{'family':8} {'asserted':>8} {'codes':>6}")
        for fam, (a, t) in sorted(fams.items()):
            print(f"{fam:8} {a:8} {t:6}")
    if args.list:
        for c in unasserted:
            print(c)

    new = [c for c in unasserted if c not in baseline]
    fixed = sorted(c for c in baseline if c in asserted)
    gone = sorted(c for c in baseline if c not in codes)
    print(f"Error codes: {len(codes)} reportable, {len(asserted)} asserted by a test, "
          f"{len(unasserted)} not yet ({len(baseline)} on the {BASELINE.name} list)")
    status = 0
    if new:
        print("error: these codes have no test that checks them. Add a tests/cln file "
              "whose `// Expected error:` block shows the code (or a Rust test naming it):",
              file=sys.stderr)
        for c in new:
            print(f"  {c}", file=sys.stderr)
        status = 1
    if fixed or gone:
        print(f"note: delete these lines from {BASELINE.name}, they are tested now or no "
              f"longer in the registry: {' '.join(fixed + gone)}")
    return status


if __name__ == "__main__":
    sys.exit(main())
