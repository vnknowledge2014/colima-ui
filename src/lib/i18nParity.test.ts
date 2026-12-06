import { describe, it, expect } from "vitest";
// @ts-expect-error -- CLI helper module is plain ESM JS without a .d.ts file
import { extractHtmlTagSignatures, findBidiControlChars, findSecurityViolations, flattenTranslationEntries, checkLocaleParity } from "../../scripts/check-i18n-keys.mjs";
import enLocale from "../locales/en.json";
import viLocale from "../locales/vi.json";
import jaLocale from "../locales/ja.json";
import zhLocale from "../locales/zh.json";

describe("i18n markup & security parity helpers", () => {
  it("extracts normalized HTML tag signatures and ignores non-ASCII placeholders", () => {
    expect(extractHtmlTagSignatures("Plain text")).toEqual([]);
    expect(extractHtmlTagSignatures("Click <a href='https://example.com'>here</a> or <b>now</b>")).toEqual([
      "</a>",
      "</b>",
      "<a>",
      "<b>",
    ]);
    expect(extractHtmlTagSignatures("Line <BR/> break <custom-badge>ok</custom-badge>")).toEqual([
      "</custom-badge>",
      "<br>",
      "<custom-badge>",
    ]);
    expect(extractHtmlTagSignatures("Extract with: tar -xf <file>")).toEqual(["<file>"]);
    expect(extractHtmlTagSignatures("Giải nén bằng: tar -xf <tệp>")).toEqual([]);
    expect(extractHtmlTagSignatures("展開: tar -xf <ファイル>")).toEqual([]);
  });

  it("detects Trojan Source BiDi Unicode control characters", () => {
    const samples = [
      "\u202a",
      "\u202b",
      "\u202c",
      "\u202d",
      "\u202e",
      "\u2066",
      "\u2067",
      "\u2068",
      "\u2069",
      "\u200e",
      "\u200f",
      "\u061c",
    ];
    for (const ch of samples) {
      const text = `safe prefix ${ch} suffix`;
      expect(findBidiControlChars(text).length).toBeGreaterThan(0);
      expect(findSecurityViolations(text).some((r: string) => r.includes("BiDi"))).toBe(true);
    }
    expect(findBidiControlChars("Normal Vietnamese: Lưu dưới dạng kho .tar")).toEqual([]);
  });

  it("flags <script, inline event handlers, javascript:, vbscript:, and data:text/html", () => {
    expect(findSecurityViolations("<script>alert(1)</script>").length).toBeGreaterThan(0);
    expect(findSecurityViolations("<SCRIPT src='evil.js'>").length).toBeGreaterThan(0);
    expect(findSecurityViolations('<img src="x" onerror="alert(1)">').length).toBeGreaterThan(0);
    expect(findSecurityViolations("<svg/onload=alert(1)>").length).toBeGreaterThan(0);
    expect(findSecurityViolations("Click javascript:alert(1)").length).toBeGreaterThan(0);
    expect(findSecurityViolations("Click java\tscript:alert(1)").length).toBeGreaterThan(0);
    expect(findSecurityViolations("Run vbscript:msgbox(1)").length).toBeGreaterThan(0);
    expect(findSecurityViolations("Open data:text/html,<script>1</script>").length).toBeGreaterThan(0);

    // Benign prose or CLI flags must not trigger false positives
    expect(findSecurityViolations("Check version=1 or condition=healthy")).toEqual([]);
    expect(findSecurityViolations("Click <b>Save</b> to continue.")).toEqual([]);
  });

  it("rejects non-English locales that introduce HTML tags absent from en.json", () => {
    const result = checkLocaleParity({
      "en.json": {
        greeting: "Hello {name}",
        rich: "Read <strong>docs</strong>",
      },
      "vi.json": {
        greeting: "Xin chào <b>{name}</b>",
        rich: "Đọc <strong>tài liệu</strong>",
      },
    });

    expect(result.ok).toBe(false);
    expect(result.locales["vi.json"].markupMismatches).toEqual([
      {
        key: "greeting",
        extraTags: ["</b>", "<b>"],
        referenceTags: [],
      },
    ]);
  });

  it("rejects security violations in any locale including en.json", () => {
    const enBad = checkLocaleParity({
      "en.json": { msg: `Status \u202e ok` },
      "vi.json": { msg: "Trạng thái ok" },
    });
    expect(enBad.ok).toBe(false);
    expect(enBad.referenceSecurityViolations).toHaveLength(1);

    const jaBad = checkLocaleParity({
      "en.json": { msg: "Open link" },
      "ja.json": { msg: '<a href="javascript:alert(1)">開く</a>' },
    });
    expect(jaBad.ok).toBe(false);
    expect(jaBad.locales["ja.json"].securityViolations).toHaveLength(1);
    expect(jaBad.locales["ja.json"].markupMismatches).toHaveLength(1);
  });

  it("flattens nested dictionaries deterministically", () => {
    const flat = flattenTranslationEntries({ a: { b: "one", c: { d: "two" } } });
    expect(flat.get("a.b")).toBe("one");
    expect(flat.get("a.c.d")).toBe("two");
    expect(flat.size).toBe(2);
  });
});

describe("repository locales parity and security", () => {
  it("passes key, markup, and security parity across en, vi, ja, and zh locales", () => {
    const report = checkLocaleParity({
      "en.json": enLocale,
      "vi.json": viLocale,
      "ja.json": jaLocale,
      "zh.json": zhLocale,
    });

    expect(report.referenceSecurityViolations).toEqual([]);
    for (const localeFile of ["vi.json", "ja.json", "zh.json"] as const) {
      const res = report.locales[localeFile];
      expect(res.missing).toEqual([]);
      expect(res.extra).toEqual([]);
      expect(res.markupMismatches).toEqual([]);
      expect(res.securityViolations).toEqual([]);
    }
    expect(report.ok).toBe(true);
  });
});
