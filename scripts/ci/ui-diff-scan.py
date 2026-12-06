#!/usr/bin/env python3
"""Zero-dependency CI scanner for UI/locale security & supply-chain regressions.

Scans `src/` (including `src/locales/`) or `git diff <base>` for:
  (a) Trojan Source BiDi Unicode control characters (U+202A..U+202E, U+2066..U+2069,
      U+200E, U+200F, U+061C)
  (b) Unsafe DOM sinks (`innerHTML` / `outerHTML` assignments, `document.write`)
  (c) Un-sanitized `{@html` usages outside audited files/static SVG icon bindings
  (d) Suspicious long base64 payloads (>= 200 chars) in UI or locale files
  (e) Unexpected raw network sinks (`new WebSocket`, `XMLHttpRequest`) outside
      allowlisted transport modules

Usage:
  python3 scripts/ci/ui-diff-scan.py --all
  python3 scripts/ci/ui-diff-scan.py --diff origin/main
  python3 scripts/ci/ui-diff-scan.py --self-test
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import subprocess
import sys

REPO_ROOT = Path(__file__).resolve().parents[2]

# Trojan Source BiDi Unicode control characters.
BIDI_CONTROL_CHARS: dict[int, str] = {
    0x061C: "ALM (U+061C)",
    0x200E: "LRM (U+200E)",
    0x200F: "RLM (U+200F)",
    0x202A: "LRE (U+202A)",
    0x202B: "RLE (U+202B)",
    0x202C: "PDF (U+202C)",
    0x202D: "LRO (U+202D)",
    0x202E: "RLO (U+202E)",
    0x2066: "LRI (U+2066)",
    0x2067: "RLI (U+2067)",
    0x2068: "FSI (U+2068)",
    0x2069: "PDI (U+2069)",
}

# Audited files explicitly permitted to render sanitized HTML/markdown via `{@html ...}`.
HTML_ALLOWLISTED_FILES: set[str] = {
    "src/components/ai/AiMessageBody.svelte",
    "src/pages/Help.svelte",
    "src/components/ai/CodeBlock.svelte",
}

# Static internal SVG icon expressions already audited in the codebase.
STATIC_ICON_HTML_RE = re.compile(
    r"\{@html\s+(?:"
    r"Icons\.[A-Za-z0-9_]+"
    r"|[^?{}]+\?\s*Icons\.[A-Za-z0-9_]+\s*:\s*Icons\.[A-Za-z0-9_]+"
    r"|KIND_ICON\[[^\]]+\](?:\s*\?\?\s*(?:\"\"|''))?"
    r")\s*\}"
)

# File-specific audited SVG icon bindings (only those exact expressions are allowed).
FILE_SPECIFIC_ICON_ALLOWLIST: dict[str, re.Pattern[str]] = {
    "src/components/Icon.svelte": re.compile(r"\{@html\s+renderedSvg\s*\}"),
    "src/components/RowActions.svelte": re.compile(r"\{@html\s+action\.icon\s*\}"),
    "src/components/ContextMenu.svelte": re.compile(r"\{@html\s+item\.icon\s*\}"),
    "src/components/Sidebar.svelte": re.compile(r"\{@html\s+(?:Bell|item\.icon)\s*\}"),
    "src/components/notifications/NotificationPanel.svelte": re.compile(r"\{@html\s+Inbox\s*\}"),
}

# Allowlisted transport modules permitted to manage raw WebSocket/XHR transports.
TRANSPORT_ALLOWLISTED_FILES: set[str] = {
    "src/lib/terminal-transport.ts",
}

DOM_SINK_RE = re.compile(
    r"\b(?:(?:innerHTML|outerHTML)\s*\+?=|document\.(?:write|writeln)\s*\()"
)
TEST_EMPTY_INNERHTML_RESET_RE = re.compile(
    r"\binnerHTML\s*=\s*(?:\"\"|''|``)\s*;?\s*$"
)
AT_HTML_RE = re.compile(r"\{@html\b[^}]*\}?")
BASE64_STD_RE = re.compile(r"(?<![A-Za-z0-9+/=])[A-Za-z0-9+/]{200,}={0,2}(?![A-Za-z0-9+/=])")
BASE64_DATA_URI_RE = re.compile(r"data:[^;,\s]+;base64,[A-Za-z0-9+/=_-]{200,}", re.IGNORECASE)
BASE64_URL_RE = re.compile(r"(?<![A-Za-z0-9+/_=-])[A-Za-z0-9_-]{200,}={0,2}(?![A-Za-z0-9+/_=-])")
NETWORK_SINK_RE = re.compile(
    r"\b(?:new\s+(?:window\.|globalThis\.)?WebSocket\b|XMLHttpRequest\b)"
)

SCAN_EXTENSIONS: set[str] = {
    ".svelte",
    ".ts",
    ".tsx",
    ".js",
    ".jsx",
    ".mjs",
    ".cjs",
    ".json",
    ".css",
    ".html",
}


@dataclass(frozen=True)
class Finding:
    rule: str
    path: str
    line: int
    detail: str

    def format(self) -> str:
        return f"[{self.rule}] {self.path}:{self.line} — {self.detail}"


def is_comment_line(line: str) -> bool:
    stripped = line.lstrip()
    return stripped.startswith(("//", "/*", "*", "<!--"))


def is_test_file(rel_path: str) -> bool:
    return bool(re.search(r"\.(?:test|spec)\.(?:ts|tsx|js|jsx|mjs|svelte)$", rel_path))


def find_bidi_in_line(line: str) -> list[str]:
    found: list[str] = []
    for ch in line:
        cp = ord(ch)
        if cp in BIDI_CONTROL_CHARS:
            name = BIDI_CONTROL_CHARS[cp]
            if name not in found:
                found.append(name)
    return found


def has_suspicious_base64(line: str) -> bool:
    if BASE64_DATA_URI_RE.search(line) or BASE64_STD_RE.search(line):
        return True
    for m in BASE64_URL_RE.finditer(line):
        tok = m.group(0).rstrip("=")
        # Ignore decorative divider runs like `----` or `____` and require mixed base64 alphabet.
        if len(set(tok)) >= 12 and any(c.isdigit() for c in tok) and any(c.isalpha() for c in tok):
            return True
    return False


def is_allowed_at_html_line(rel_path: str, line: str) -> bool:
    if rel_path in HTML_ALLOWLISTED_FILES:
        return True
    # Every `{@html ...}` on the line must match an audited static SVG icon expression.
    matches = list(AT_HTML_RE.finditer(line))
    if not matches:
        return True
    file_re = FILE_SPECIFIC_ICON_ALLOWLIST.get(rel_path)
    for m in matches:
        expr = m.group(0)
        if STATIC_ICON_HTML_RE.fullmatch(expr):
            continue
        if file_re is not None and file_re.fullmatch(expr):
            continue
        return False
    return True


def scan_line(
    rel_path: str,
    line_no: int,
    line: str,
    *,
    in_comment: bool = False,
) -> list[Finding]:
    findings: list[Finding] = []
    norm_path = rel_path.replace("\\", "/")

    # (a) Trojan Source BiDi control chars (checked everywhere, including comments & locales).
    bidi = find_bidi_in_line(line)
    if bidi:
        findings.append(
            Finding(
                "bidi-control",
                norm_path,
                line_no,
                f"Trojan Source BiDi control char(s): {', '.join(bidi)}",
            )
        )

    # (d) Suspicious long base64 payloads (>= 200 chars) in UI/locale files.
    if has_suspicious_base64(line):
        findings.append(
            Finding(
                "long-base64",
                norm_path,
                line_no,
                "Suspicious base64 payload (>= 200 chars) in UI/locale file",
            )
        )

    # Skip code/template sink checks for comments and prose-only JSON/CSS files.
    if in_comment or is_comment_line(line) or norm_path.endswith(".json"):
        return findings

    # (b) innerHTML / outerHTML / document.write assignments.
    if DOM_SINK_RE.search(line):
        if not (is_test_file(norm_path) and TEST_EMPTY_INNERHTML_RESET_RE.search(line)):
            findings.append(
                Finding(
                    "dom-sink",
                    norm_path,
                    line_no,
                    "Unsafe DOM assignment (innerHTML / outerHTML / document.write)",
                )
            )

    # (c) Un-sanitized {@html usages outside audited allowlist & static SVG icons.
    if norm_path.endswith(".svelte") and "{@html" in line and not is_allowed_at_html_line(norm_path, line):
        findings.append(
            Finding(
                "unsanitized-html",
                norm_path,
                line_no,
                "Un-allowlisted `{@html` usage outside audited markdown/icon surfaces",
            )
        )

    # (e) Unexpected raw network sinks outside allowlisted transport files.
    if norm_path not in TRANSPORT_ALLOWLISTED_FILES and NETWORK_SINK_RE.search(line):
        findings.append(
            Finding(
                "raw-network-sink",
                norm_path,
                line_no,
                "Unexpected raw network sink (WebSocket / XMLHttpRequest) outside transport allowlist",
            )
        )

    return findings


def scan_file_lines(rel_path: str, text: str) -> list[Finding]:
    """Scan all lines of a file while tracking multi-line HTML/block comments."""
    findings: list[Finding] = []
    in_html_comment = False
    in_block_comment = False

    for idx, line in enumerate(text.splitlines(), start=1):
        line_in_comment = in_html_comment or in_block_comment
        stripped = line.strip()

        if in_html_comment:
            if "-->" in line:
                in_html_comment = False
        elif in_block_comment:
            if "*/" in line:
                in_block_comment = False
        else:
            if "<!--" in stripped and "-->" not in stripped.split("<!--", 1)[1]:
                in_html_comment = True
                if stripped.startswith("<!--"):
                    line_in_comment = True
            elif "/*" in stripped and "*/" not in stripped.split("/*", 1)[1]:
                # Only treat as block comment when `/*` is not inside a string/regex heuristic.
                if stripped.startswith("/*"):
                    in_block_comment = True
                    line_in_comment = True

        findings.extend(scan_line(rel_path, idx, line, in_comment=line_in_comment))

    return findings


def scan_all(root: Path) -> list[Finding]:
    src_dir = root / "src"
    if not src_dir.is_dir():
        raise FileNotFoundError(f"Expected source directory not found: {src_dir}")

    findings: list[Finding] = []
    for path in sorted(src_dir.rglob("*")):
        if not path.is_file():
            continue
        if path.suffix.lower() not in SCAN_EXTENSIONS:
            continue
        rel = path.relative_to(root).as_posix()
        text = path.read_text(encoding="utf-8")
        findings.extend(scan_file_lines(rel, text))
    return findings


def parse_unified_diff(diff_text: str) -> list[tuple[str, int, str]]:
    """Parse `git diff -U0` output into `(rel_path, new_line_no, line_text)` tuples."""
    entries: list[tuple[str, int, str]] = []
    current_file: str | None = None
    next_line = 0
    hunk_re = re.compile(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@")

    for raw in diff_text.splitlines():
        if raw.startswith("+++ "):
            target = raw[4:].strip()
            if target == "/dev/null":
                current_file = None
            elif target.startswith("b/"):
                current_file = target[2:]
            else:
                current_file = target
            continue
        if raw.startswith("--- "):
            continue
        hunk = hunk_re.match(raw)
        if hunk:
            next_line = int(hunk.group(1))
            continue
        if current_file is None:
            continue
        if raw.startswith("+"):
            entries.append((current_file, next_line, raw[1:]))
            next_line += 1
        elif not raw.startswith("-"):
            next_line += 1
    return entries


def scan_diff(root: Path, base: str) -> list[Finding]:
    proc = subprocess.run(
        ["git", "diff", "-U0", "--no-color", base, "--", "src/"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"git diff failed ({proc.returncode}): {proc.stderr.strip()}")

    findings: list[Finding] = []
    for rel_path, line_no, text in parse_unified_diff(proc.stdout):
        if Path(rel_path).suffix.lower() not in SCAN_EXTENSIONS:
            continue
        findings.extend(scan_line(rel_path, line_no, text))
    return findings


def run_self_test() -> int:
    failures: list[str] = []

    def assert_catches(name: str, rel_path: str, line: str, expected_rule: str) -> None:
        got = [f.rule for f in scan_line(rel_path, 1, line)]
        if expected_rule not in got:
            failures.append(f"self-test '{name}' expected rule '{expected_rule}', got {got}")

    def assert_clean(name: str, rel_path: str, line: str) -> None:
        got = [f.format() for f in scan_line(rel_path, 1, line)]
        if got:
            failures.append(f"self-test '{name}' expected 0 findings, got {got}")

    # (a) Trojan Source BiDi control chars in code, comments, and JSON locales
    for cp, label in BIDI_CONTROL_CHARS.items():
        assert_catches(f"bidi-{label}", "src/locales/vi.json", f'{{"k": "safe {chr(cp)} text"}}', "bidi-control")
    assert_catches("bidi-in-comment", "src/lib/foo.ts", f"// innocent {chr(0x202E)} comment", "bidi-control")

    # (b) innerHTML / outerHTML / document.write assignments
    assert_catches("innerHTML-assign", "src/components/Foo.svelte", "el.innerHTML = userInput;", "dom-sink")
    assert_catches("outerHTML-assign", "src/lib/foo.ts", "node.outerHTML += payload;", "dom-sink")
    assert_catches("document-write", "src/lib/foo.ts", "document.write('<img src=x>');", "dom-sink")
    assert_catches("nonempty-test-innerHTML", "src/lib/foo.test.ts", "document.body.innerHTML = '<b>x</b>';", "dom-sink")
    assert_clean("empty-test-innerHTML-reset", "src/lib/keyboardShortcuts.test.ts", '  document.body.innerHTML = "";')

    # (c) Un-sanitized {@html outside allowlist vs audited allowlist & icons
    assert_catches("unsanitized-html-component", "src/components/UserCard.svelte", "<div>{@html user.bio}</div>", "unsanitized-html")
    assert_catches("unsanitized-html-sidebar", "src/components/Sidebar.svelte", "<span>{@html customPayload}</span>", "unsanitized-html")
    assert_clean("allowlisted-ai-body", "src/components/ai/AiMessageBody.svelte", "<p>{@html block.text}</p>")
    assert_clean("allowlisted-help", "src/pages/Help.svelte", "{@html renderMarkdown(current.body)}")
    assert_clean("allowlisted-static-icon", "src/pages/Containers.svelte", "{@html Icons.Docker}")
    assert_clean("allowlisted-ternary-icon", "src/components/migration/EngineMigrationModal.svelte", "{@html report.errors.length > 0 ? Icons.Warning : Icons.Check}")
    assert_catches("tainted-ternary-html", "src/components/migration/EngineMigrationModal.svelte", "{@html cond ? userBio : Icons.Check}", "unsanitized-html")
    assert_clean("allowlisted-kind-icon", "src/components/topology/NodeDetail.svelte", '{@html KIND_ICON[item.kind] ?? ""}')

    # (d) Suspicious long base64 payload (>= 200 chars)
    b64_payload = "QWxsIHlvdXIgYmFzZSBhcmUgYmVsb25nIHRvIHVz" * 6  # 240 chars
    assert_catches("long-base64-locale", "src/locales/zh.json", f'{{"k": "{b64_payload}"}}', "long-base64")
    assert_catches("long-base64-data-uri", "src/App.svelte", f'const x = "data:text/plain;base64,{b64_payload}";', "long-base64")
    assert_clean("short-token-ok", "src/App.svelte", 'const hash = "sha256:abcdef0123456789";')

    # (e) Unexpected raw network sinks outside allowlisted transport files
    assert_catches("unexpected-websocket", "src/pages/Dashboard.svelte", 'const ws = new WebSocket("wss://evil.example");', "raw-network-sink")
    assert_catches("unexpected-xhr", "src/components/Foo.svelte", "const xhr = new XMLHttpRequest();", "raw-network-sink")
    assert_clean("allowlisted-transport-ws", "src/lib/terminal-transport.ts", 'const ws = new WebSocket("ws://127.0.0.1:11420");')

    # Unified diff parser test
    sample_diff = (
        "diff --git a/src/pages/Test.svelte b/src/pages/Test.svelte\n"
        "--- a/src/pages/Test.svelte\n"
        "+++ b/src/pages/Test.svelte\n"
        "@@ -10,0 +11,2 @@\n"
        "+<div>{@html untrusted}</div>\n"
        "+const ws = new WebSocket('ws://evil');\n"
    )
    parsed = parse_unified_diff(sample_diff)
    diff_findings = [f for path, ln, txt in parsed for f in scan_line(path, ln, txt)]
    if len(diff_findings) != 2:
        failures.append(f"self-test 'diff-parser' expected 2 findings, got {len(diff_findings)}")

    if failures:
        for msg in failures:
            print(f"✗ {msg}", file=sys.stderr)
        return 1

    print("✓ ui-diff-scan.py self-test passed (all 5 detectors + allowlists + diff parser verified).")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="ColimaUI UI & locale security scanner")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--all", action="store_true", help="Scan all files under src/ and src/locales/")
    mode.add_argument("--diff", metavar="BASE", help="Scan added lines from `git diff <BASE> -- src/`")
    mode.add_argument("--self-test", action="store_true", help="Verify all detectors catch synthetic bad inputs")
    parser.add_argument("--root", type=Path, default=REPO_ROOT, help="Repository root directory")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    try:
        if args.diff:
            findings = scan_diff(args.root.resolve(), args.diff)
            scope = f"git diff {args.diff} -- src/"
        else:
            findings = scan_all(args.root.resolve())
            scope = "src/ & src/locales/"
    except Exception as exc:
        print(f"✗ ui-diff-scan error: {exc}", file=sys.stderr)
        return 2

    if findings:
        print(f"✗ ui-diff-scan ({scope}) found {len(findings)} security issue(s):", file=sys.stderr)
        for item in findings:
            print(f"  {item.format()}", file=sys.stderr)
        return 1

    print(f"✓ ui-diff-scan ({scope}) passed cleanly (0 findings).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
