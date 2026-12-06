#!/usr/bin/env python3
"""Zero-dependency PR gate validator for `tests/regressions.tsv`.

Validates:
  1. Exact TSV header (`id\\tdate\\ttitle\\ttest_ref\\tcaused_by\\tfiles`)
  2. Non-empty dataset with exact 6 tab-separated columns per row
  3. Unique, well-formed IDs (no duplicates) and valid ISO-8601 dates
  4. Every `test_ref` resolves to a real test function/name inside `src-tauri/` or `src/`
  5. Every `caused_by` reference is `-`, an existing row ID (acyclic), or a verified git commit
  6. Every path in `files` exists inside the repository

Usage:
  python3 scripts/ci/check-pr-gates.py
  python3 scripts/ci/check-pr-gates.py --self-test
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import datetime
from pathlib import Path
import re
import subprocess
import sys
import tempfile

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_TSV = Path("tests/regressions.tsv")
EXPECTED_HEADER = ["id", "date", "title", "test_ref", "caused_by", "files"]
ID_RE = re.compile(r"^[A-Za-z0-9._-]+$")
ISO_DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
COMMIT_REF_RE = re.compile(r"^commit:([0-9a-fA-F]{7,40})$")
TEST_EXTENSIONS_JS = {".ts", ".tsx", ".js", ".jsx", ".mjs", ".mts", ".svelte"}


@dataclass(frozen=True)
class RegressionRow:
    line_no: int
    id: str
    date: str
    title: str
    test_ref: str
    caused_by: str
    files: str


def is_safe_subpath(root: Path, rel: str, allowed_prefixes: tuple[str, ...] | None = None) -> Path | None:
    if not rel or rel.startswith("/") or "\\" in rel:
        return None
    parts = Path(rel).parts
    if not parts or any(p in ("", ".", "..") for p in parts):
        return None
    if allowed_prefixes is not None and not any(rel.startswith(prefix) for prefix in allowed_prefixes):
        return None
    resolved_root = root.resolve()
    candidate = (resolved_root / rel).resolve()
    try:
        candidate.relative_to(resolved_root)
    except ValueError:
        return None
    if not candidate.is_file():
        return None
    return candidate


def rust_test_exists(text: str, test_name: str) -> bool:
    # Allow attributes (e.g. #[cfg(unix)], #[ignore]) and comments between #[test]/#[tokio::test] and fn.
    attr_or_comment = r"(?:#\[[^\]]*\]\s*|//[^\n]*\n\s*)*"
    pattern = re.compile(
        r"#\[(?:[A-Za-z0-9_]+::)*test(?:\([^)]*\))?\]\s*"
        + attr_or_comment
        + r"(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+"
        + re.escape(test_name)
        + r"\s*(?:<|\()"
    )
    return bool(pattern.search(text))


def js_test_exists(text: str, test_name: str) -> bool:
    escaped = re.escape(test_name)
    for quote in ('"', "'", "`"):
        pattern = re.compile(
            r"\b(?:it|test|describe)(?:\.(?:only|skip|todo))?\(\s*"
            + re.escape(quote)
            + escaped
            + re.escape(quote)
            + r"\s*,"
        )
        if pattern.search(text):
            return True
    return False


def verify_test_ref(root: Path, test_ref: str) -> list[str]:
    errors: list[str] = []
    refs = [r.strip() for r in test_ref.split(";") if r.strip()]
    if not refs:
        return ["empty test_ref"]

    for ref in refs:
        if "::" not in ref:
            errors.append(f"test_ref '{ref}' must use '<file>::<test_name>' format")
            continue
        rel_file, test_name = ref.split("::", 1)
        rel_file = rel_file.strip()
        test_name = test_name.strip()
        if not test_name:
            errors.append(f"test_ref '{ref}' is missing a test name after '::'")
            continue
        target = is_safe_subpath(root, rel_file, allowed_prefixes=("src-tauri/", "src/"))
        if target is None:
            errors.append(f"test_ref file '{rel_file}' does not exist under src-tauri/ or src/")
            continue

        content = target.read_text(encoding="utf-8")
        suffix = target.suffix.lower()
        if suffix == ".rs":
            if not rust_test_exists(content, test_name):
                errors.append(
                    f"Rust #[test]/#[tokio::test] fn '{test_name}' not found in '{rel_file}'"
                )
        elif suffix in TEST_EXTENSIONS_JS:
            if not js_test_exists(content, test_name):
                errors.append(f"JS/TS test '{test_name}' not found in '{rel_file}'")
        else:
            errors.append(f"unsupported test file extension for '{rel_file}'")

    return errors


def git_commit_exists(root: Path, sha: str) -> bool:
    if not (root / ".git").exists():
        return True
    proc = subprocess.run(
        ["git", "cat-file", "-e", f"{sha}^{{commit}}"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    return proc.returncode == 0


def detect_caused_by_cycle(edges: dict[str, list[str]]) -> list[str] | None:
    visiting: set[str] = set()
    visited: set[str] = set()

    def dfs(node: str, trail: list[str]) -> list[str] | None:
        if node in visiting:
            idx = trail.index(node)
            return trail[idx:] + [node]
        if node in visited:
            return None
        visiting.add(node)
        for nxt in edges.get(node, []):
            cyc = dfs(nxt, trail + [nxt])
            if cyc:
                return cyc
        visiting.remove(node)
        visited.add(node)
        return None

    for start in edges:
        cyc = dfs(start, [start])
        if cyc:
            return cyc
    return None


def validate_regressions_tsv(root: Path, tsv_rel: Path = DEFAULT_TSV) -> tuple[list[RegressionRow], list[str]]:
    errors: list[str] = []
    tsv_path = tsv_rel if tsv_rel.is_absolute() else (root / tsv_rel)
    if not tsv_path.is_file():
        return [], [f"Regression registry TSV not found: {tsv_path}"]

    lines = tsv_path.read_text(encoding="utf-8").splitlines()
    non_empty = [
        (idx, line)
        for idx, line in enumerate(lines, start=1)
        if line.strip() and not line.lstrip().startswith("#")
    ]
    if not non_empty:
        return [], [f"{tsv_rel} is empty"]

    header_line_no, header_raw = non_empty[0]
    header_cols = header_raw.split("\t")
    if header_cols != EXPECTED_HEADER:
        return [], [
            f"{tsv_rel}:{header_line_no} invalid header {header_cols!r}; expected {EXPECTED_HEADER!r}"
        ]

    rows: list[RegressionRow] = []
    seen_ids: dict[str, int] = {}

    for line_no, raw in non_empty[1:]:
        cols = raw.split("\t")
        if len(cols) != len(EXPECTED_HEADER):
            errors.append(
                f"{tsv_rel}:{line_no} expected {len(EXPECTED_HEADER)} tab-separated columns, got {len(cols)}"
            )
            continue

        row = RegressionRow(
            line_no=line_no,
            id=cols[0].strip(),
            date=cols[1].strip(),
            title=cols[2].strip(),
            test_ref=cols[3].strip(),
            caused_by=cols[4].strip(),
            files=cols[5].strip(),
        )

        if not row.id or not ID_RE.fullmatch(row.id):
            errors.append(f"{tsv_rel}:{line_no} invalid id {row.id!r}")
        elif row.id in seen_ids:
            errors.append(
                f"{tsv_rel}:{line_no} duplicate id {row.id!r} (first seen at line {seen_ids[row.id]})"
            )
        else:
            seen_ids[row.id] = line_no

        if not ISO_DATE_RE.fullmatch(row.date):
            errors.append(f"{tsv_rel}:{line_no} ({row.id}) invalid ISO date {row.date!r}")
        else:
            try:
                datetime.date.fromisoformat(row.date)
            except ValueError as exc:
                errors.append(f"{tsv_rel}:{line_no} ({row.id}) invalid calendar date {row.date!r}: {exc}")

        if len(row.title) < 3:
            errors.append(f"{tsv_rel}:{line_no} ({row.id}) title too short/empty: {row.title!r}")

        for err in verify_test_ref(root, row.test_ref):
            errors.append(f"{tsv_rel}:{line_no} ({row.id}) {err}")

        file_list = [f.strip() for f in row.files.split(",") if f.strip()]
        if not file_list:
            errors.append(f"{tsv_rel}:{line_no} ({row.id}) files column must list at least one file")
        else:
            for fpath in file_list:
                if is_safe_subpath(root, fpath) is None:
                    errors.append(f"{tsv_rel}:{line_no} ({row.id}) file does not exist: '{fpath}'")

        if not row.caused_by:
            errors.append(f"{tsv_rel}:{line_no} ({row.id}) caused_by must be '-' or a reference")

        rows.append(row)

    if len(non_empty) <= 1:
        errors.append(f"{tsv_rel} contains header only and zero regression rows")

    # Second pass: validate caused_by references and acyclicity.
    id_edges: dict[str, list[str]] = {}
    for row in rows:
        if row.caused_by == "-":
            id_edges[row.id] = []
            continue
        refs = [r.strip() for r in row.caused_by.split(",") if r.strip()]
        if not refs:
            errors.append(f"{tsv_rel}:{row.line_no} ({row.id}) malformed caused_by {row.caused_by!r}")
            continue
        linked_ids: list[str] = []
        for ref in refs:
            if ref == row.id:
                errors.append(f"{tsv_rel}:{row.line_no} ({row.id}) caused_by cannot reference itself")
                continue
            if ref in seen_ids:
                linked_ids.append(ref)
                continue
            cm = COMMIT_REF_RE.fullmatch(ref)
            if cm:
                sha = cm.group(1)
                if not git_commit_exists(root, sha):
                    errors.append(
                        f"{tsv_rel}:{row.line_no} ({row.id}) caused_by commit '{sha}' not found in git"
                    )
                continue
            errors.append(
                f"{tsv_rel}:{row.line_no} ({row.id}) unknown caused_by reference {ref!r}"
            )
        id_edges[row.id] = linked_ids

    cycle = detect_caused_by_cycle(id_edges)
    if cycle:
        errors.append(f"{tsv_rel} caused_by reference cycle detected: {' -> '.join(cycle)}")

    return rows, errors


def run_self_test() -> int:
    failures: list[str] = []

    with tempfile.TemporaryDirectory(prefix="cui-pr-gates-selftest-") as tmp:
        root = Path(tmp)
        (root / "src-tauri" / "src").mkdir(parents=True)
        (root / "src" / "lib").mkdir(parents=True)
        (root / "tests").mkdir(parents=True)

        (root / "src-tauri" / "src" / "sample.rs").write_text(
            "fn helper_not_a_test() {}\n\n"
            "#[test]\n"
            "#[cfg(unix)]\n"
            "fn sample_rust_regression_test() {\n"
            "    assert_eq!(1, 1);\n"
            "}\n",
            encoding="utf-8",
        )
        (root / "src" / "lib" / "sample.test.ts").write_text(
            'import { it, expect } from "vitest";\n'
            'it("sample vitest regression guard", () => {\n'
            "  expect(true).toBe(true);\n"
            "});\n",
            encoding="utf-8",
        )

        valid_tsv = (
            "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
            "BASE-1\t2026-10-19\tInitial guard\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/sample.rs\n"
            "FIX-2\t2026-12-06\tFollow-up guard\tsrc/lib/sample.test.ts::sample vitest regression guard\tBASE-1\tsrc/lib/sample.test.ts\n"
        )
        (root / "tests" / "regressions.tsv").write_text(valid_tsv, encoding="utf-8")
        rows, errs = validate_regressions_tsv(root)
        if errs or len(rows) != 2:
            failures.append(f"valid fixture failed unexpectedly: {errs}")

        invalid_cases: list[tuple[str, str]] = [
            (
                "wrong-header",
                "bad\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BASE-1\t2026-10-19\tTitle\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/sample.rs\n",
            ),
            (
                "wrong-column-count",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BASE-1\t2026-10-19\tOnly five cols\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\n",
            ),
            (
                "duplicate-id",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "DUP-1\t2026-10-19\tFirst\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/sample.rs\n"
                "DUP-1\t2026-10-20\tSecond\tsrc/lib/sample.test.ts::sample vitest regression guard\t-\tsrc/lib/sample.test.ts\n",
            ),
            (
                "invalid-date",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-DATE\t2026-02-30\tTitle\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/sample.rs\n",
            ),
            (
                "non-test-helper-fn",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-FN\t2026-10-19\tTitle\tsrc-tauri/src/sample.rs::helper_not_a_test\t-\tsrc-tauri/src/sample.rs\n",
            ),
            (
                "missing-ts-test",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-TS\t2026-10-19\tTitle\tsrc/lib/sample.test.ts::nonexistent test\t-\tsrc/lib/sample.test.ts\n",
            ),
            (
                "traversal-test-ref",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-PATH\t2026-10-19\tTitle\t../src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/sample.rs\n",
            ),
            (
                "dangling-caused-by",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-CAUSE\t2026-10-19\tTitle\tsrc-tauri/src/sample.rs::sample_rust_regression_test\tUNKNOWN-99\tsrc-tauri/src/sample.rs\n",
            ),
            (
                "cyclic-caused-by",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "CYC-1\t2026-10-19\tOne\tsrc-tauri/src/sample.rs::sample_rust_regression_test\tCYC-2\tsrc-tauri/src/sample.rs\n"
                "CYC-2\t2026-10-19\tTwo\tsrc/lib/sample.test.ts::sample vitest regression guard\tCYC-1\tsrc/lib/sample.test.ts\n",
            ),
            (
                "missing-listed-file",
                "id\tdate\ttitle\ttest_ref\tcaused_by\tfiles\n"
                "BAD-FILE\t2026-10-19\tTitle\tsrc-tauri/src/sample.rs::sample_rust_regression_test\t-\tsrc-tauri/src/missing.rs\n",
            ),
        ]

        for name, tsv_content in invalid_cases:
            (root / "tests" / "regressions.tsv").write_text(tsv_content, encoding="utf-8")
            _, bad_errs = validate_regressions_tsv(root)
            if not bad_errs:
                failures.append(f"invalid case '{name}' unexpectedly passed")

    if failures:
        for msg in failures:
            print(f"✗ {msg}", file=sys.stderr)
        return 1

    print("✓ check-pr-gates.py self-test passed (valid + 10 invalid schema/ref/cycle cases verified).")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate tests/regressions.tsv PR gate invariants")
    parser.add_argument("--root", type=Path, default=REPO_ROOT, help="Repository root directory")
    parser.add_argument("--tsv", type=Path, default=DEFAULT_TSV, help="Path to regressions.tsv")
    parser.add_argument("--self-test", action="store_true", help="Run built-in validator self-tests")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    rows, errors = validate_regressions_tsv(args.root.resolve(), args.tsv)
    if errors:
        print(f"✗ check-pr-gates failed with {len(errors)} error(s):", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"✓ check-pr-gates passed: {len(rows)} regression entries verified "
        f"(schema, unique IDs, test_ref resolution, caused_by graph, and file paths OK)."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
