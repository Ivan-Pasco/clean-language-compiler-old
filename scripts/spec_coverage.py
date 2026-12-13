#!/usr/bin/env python3
"""Spec-rule coverage report for the Clean Language compiler.

Reads the numbered rule codes out of `foundation/docs/language/semantics.md`,
scans every `.cln` file under `tests/cln/` (and the `//!` module header of
every Rust integration test in `tests/`) for citations, and reports the
gap. Produces both a human-readable summary and a machine-readable JSON
artifact for CI.

Usage
-----
    scripts/spec_coverage.py                       # print human report
    scripts/spec_coverage.py --json out.json       # write machine artifact
    scripts/spec_coverage.py --min-per-rule N      # fail if any rule < N cites
    scripts/spec_coverage.py --strict-structured   # only count // Semantic: cites

Exit codes
----------
    0    All rules meet the coverage floor.
    1    One or more rules are below the floor (uncovered by default).
    2    Usage or environment error (spec file missing, etc.).

What counts as a citation
-------------------------
    Default (lenient): the rule code appears anywhere in the `.cln` file.
    This catches both the structured header (`// Semantic: SEM007`) and any
    ad-hoc mention in a comment. Rationale: the goal is to know a rule has
    at least one test *anchored* to it, not to police the header format.

    Rust integration tests (`tests/*.rs`): only the `//!` module header
    lines count, in both modes. Codes in a test body (for example an
    assertion that a code is *absent*) are not citations. Some codes can
    only be reached through the `cln` binary (a missing file, a plugin
    manifest, a folder layout), so their tests are Rust, not `.cln`.

    Strict (`--strict-structured`): only `// Semantic: <CODE>` or
    `// Grammar: <production>` header lines count. Use this to measure how
    close we are to the UNIFIED_TESTING_STRATEGY.md ideal.

Why this exists
---------------
    Line coverage (grcov) does not tell us whether a specific numbered
    semantic rule is exercised by a test. A rule can be "well covered" by
    lines while having zero end-to-end tests that specifically anchor to it.
    Spec-rule coverage is the second axis called out in the testing
    strategy plan; this script measures it.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# The spec lives one level up in foundation/. Fall back to a search if the
# expected layout ever changes.
_DEFAULT_SPEC = REPO_ROOT.parent / "foundation" / "docs" / "language" / "semantics.md"

_TESTS_DIR = REPO_ROOT / "tests" / "cln"
_RUST_TESTS_DIR = REPO_ROOT / "tests"

# Section headings in the spec look like `### SEM001 — …` (h3), sometimes `##`.
_RULE_HEADING = re.compile(r"^#{2,4}\s+([A-Z]+[0-9]{3,4})\b")

# Any occurrence of a rule code in a .cln file.
_ANY_CITE = re.compile(r"\b([A-Z]+[0-9]{3,4})\b")

# Structured citation: `// Semantic: SEM001` or `// Semantic: SEM001, IDX002`
_STRUCTURED_CITE = re.compile(
    r"^\s*//\s*(?:Semantic|Grammar):\s*(.*)$",
    re.IGNORECASE,
)


# The first lines of a rule say when the old compiler cannot emit it at all:
# such a rule has nothing to test and is listed apart, not as a gap.
_NOT_EMITTED = re.compile(
    r"Not available in the old toolchain|Defined but never emitted|Not reachable from application source|Not reachable from source"
)
# `Old counterpart: `PLUGIN001`` — the old compiler reports the rule under
# that code, so a test citing the counterpart covers the rule.
_COUNTERPART = re.compile(r"Old counterpart:\s*`([A-Z]+[0-9]{3,4})`")


def load_rules(spec_path: Path) -> tuple[list[str], set[str], dict[str, str]]:
    """Return (codes in spec order, codes the old compiler never emits,
    {code: old counterpart code})."""
    codes: list[str] = []
    seen = set()
    not_emitted: set[str] = set()
    counterparts: dict[str, str] = {}
    try:
        lines = spec_path.read_text(encoding="utf-8").splitlines()
    except OSError as e:
        print(f"spec_coverage: cannot read {spec_path}: {e}", file=sys.stderr)
        raise
    for i, line in enumerate(lines):
        m = _RULE_HEADING.match(line)
        if not m:
            continue
        code = m.group(1)
        if code in seen:
            continue
        seen.add(code)
        codes.append(code)
        head = " ".join(lines[i + 1 : i + 4])
        if _NOT_EMITTED.search(head):
            not_emitted.add(code)
        cm = _COUNTERPART.search(head)
        if cm:
            counterparts[code] = cm.group(1)
    return codes, not_emitted, counterparts


def load_rule_codes(spec_path: Path) -> list[str]:
    return load_rules(spec_path)[0]


def scan_tests(strict_structured: bool) -> dict[str, list[Path]]:
    """Return {rule_code: [paths that cite it]}."""
    hits: dict[str, list[Path]] = defaultdict(list)
    if not _TESTS_DIR.is_dir():
        return hits

    for cln in sorted(_TESTS_DIR.rglob("*.cln")):
        # Skip files under future/ — those are intentionally uncovered.
        if "future" in cln.parts:
            continue
        try:
            text = cln.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue

        cites: set[str] = set()
        if strict_structured:
            for line in text.splitlines():
                m = _STRUCTURED_CITE.match(line)
                if not m:
                    continue
                # Payload after `// Semantic:` — extract any rule codes.
                for code_m in _ANY_CITE.finditer(m.group(1)):
                    cites.add(code_m.group(1))
        else:
            for code_m in _ANY_CITE.finditer(text):
                cites.add(code_m.group(1))

        for code in cites:
            hits[code].append(cln)

    # Rust integration tests: the `//!` module header names what they check.
    if _RUST_TESTS_DIR.is_dir():
        for rs in sorted(_RUST_TESTS_DIR.glob("*.rs")):
            try:
                text = rs.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            cites = {
                code_m.group(1)
                for line in text.splitlines()
                if line.lstrip().startswith("//!")
                for code_m in _ANY_CITE.finditer(line)
            }
            for code in cites:
                hits[code].append(rs)

    return hits


def build_report(
    rule_codes: list[str],
    hits: dict[str, list[Path]],
    not_emitted: set[str] | None = None,
    counterparts: dict[str, str] | None = None,
) -> dict:
    """Assemble a JSON-friendly report. Rules the old compiler never emits
    are left out of the totals and listed under `not_emitted`."""
    not_emitted = not_emitted or set()
    counterparts = counterparts or {}
    entries = []
    covered = 0
    skipped = [c for c in rule_codes if c in not_emitted]
    rule_codes = [c for c in rule_codes if c not in not_emitted]
    for code in rule_codes:
        paths = hits.get(code, []) or hits.get(counterparts.get(code, ""), [])
        if paths:
            covered += 1
        entries.append(
            {
                "code": code,
                "citations": len(paths),
                "sample_files": [
                    str(p.relative_to(REPO_ROOT)) for p in paths[:3]
                ],
            }
        )
    total = len(rule_codes)
    return {
        "total_rules": total,
        "covered_rules": covered,
        "uncovered_rules": total - covered,
        "coverage_pct": round(100.0 * covered / total, 2) if total else 0.0,
        "rules": entries,
        "not_emitted": skipped,
    }


def print_human(report: dict, min_per_rule: int) -> None:
    print(
        f"Spec-rule coverage: {report['covered_rules']}/{report['total_rules']}"
        f" rules cited ({report['coverage_pct']}%)"
    )
    print()
    print(f"{'CODE':<12} {'CITES':>6}  status")
    print("-" * 50)
    for rule in report["rules"]:
        cites = rule["citations"]
        if cites == 0:
            status = "UNCOVERED"
        elif cites < min_per_rule:
            status = f"below min ({min_per_rule})"
        else:
            status = "ok"
        print(f"{rule['code']:<12} {cites:>6}  {status}")
    print()
    if report.get("not_emitted"):
        print(
            f"Not emitted by the old compiler ({len(report['not_emitted'])}, "
            f"nothing to test): {', '.join(report['not_emitted'])}"
        )
    uncovered = [r["code"] for r in report["rules"] if r["citations"] == 0]
    if uncovered:
        print(f"Uncovered ({len(uncovered)}): {', '.join(uncovered)}")


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="spec_coverage.py")
    p.add_argument(
        "--spec",
        type=Path,
        default=_DEFAULT_SPEC,
        help=f"Path to semantics.md (default: {_DEFAULT_SPEC})",
    )
    p.add_argument(
        "--json",
        type=Path,
        default=None,
        help="Write machine-readable JSON report to this path",
    )
    p.add_argument(
        "--min-per-rule",
        type=int,
        default=1,
        help="Fail if any rule has fewer than N citing tests (default: 1)",
    )
    p.add_argument(
        "--strict-structured",
        action="store_true",
        help="Only count `// Semantic:` / `// Grammar:` header citations",
    )
    p.add_argument(
        "--allow-uncovered",
        type=str,
        default="",
        help="Comma-separated rule codes exempt from the min-per-rule check "
             "(use sparingly, for rules that are intentionally unimplemented)",
    )
    args = p.parse_args(argv)

    if not args.spec.is_file():
        print(f"spec_coverage: spec file not found: {args.spec}", file=sys.stderr)
        return 2

    rule_codes, not_emitted, counterparts = load_rules(args.spec)
    if not rule_codes:
        print(f"spec_coverage: no rule codes extracted from {args.spec}", file=sys.stderr)
        return 2

    hits = scan_tests(strict_structured=args.strict_structured)
    report = build_report(rule_codes, hits, not_emitted, counterparts)

    if args.json:
        args.json.write_text(json.dumps(report, indent=2), encoding="utf-8")
        print(f"wrote {args.json}", file=sys.stderr)

    print_human(report, args.min_per_rule)

    exempt = {c.strip() for c in args.allow_uncovered.split(",") if c.strip()}
    below = [
        r for r in report["rules"]
        if r["citations"] < args.min_per_rule and r["code"] not in exempt
    ]
    if below:
        print(
            f"\nFAIL: {len(below)} rule(s) below the coverage floor "
            f"(--min-per-rule={args.min_per_rule}).",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
