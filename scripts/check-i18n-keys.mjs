#!/usr/bin/env node
/**
 * Compare translation files against each other and enforce markup & security parity.
 *
 * `t()` takes a `{ default }` fallback, so a missing key renders English instead of
 * breaking the screen. That is the right runtime behaviour and a terrible review
 * signal: a locale can silently drift for months and nothing looks wrong to anyone
 * testing in English. This turns that drift into a failing check.
 *
 * In addition to key parity and undefined-key detection, this script verifies:
 *   1. Markup parity: non-reference locales may not introduce HTML tag signatures
 *      (`<tag>` / `</tag>`) absent from `en.json` for the same key.
 *   2. Injection & Trojan Source safety: no locale may contain `<script`,
 *      `on[a-z]+=`, `javascript:`, `vbscript:`, `data:text/html`, or BiDi Unicode
 *      control characters (`\u202A-\u202E`, `\u2066-\u2069`, `\u200E`, `\u200F`, `\u061C`).
 *
 *   node scripts/check-i18n-keys.mjs
 *
 * Exits non-zero when a locale is missing/extra keys, introduces unexpected HTML,
 * or contains dangerous script/BiDi patterns.
 */

import { readFileSync, readdirSync, realpathSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

export const REFERENCE = "en.json";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const DEFAULT_LOCALES_DIR = join(SCRIPT_DIR, "..", "src", "locales");
const DEFAULT_SRC_DIR = join(SCRIPT_DIR, "..", "src");

const BIDI_SINGLE_CODEPOINTS = new Set([0x200e, 0x200f, 0x061c]);
const HTML_TAG_RE = /<(\/?)([a-zA-Z][a-zA-Z0-9:-]*)(?=[\s/>])/g;
const SCRIPT_TAG_RE = /<\s*\/?\s*script(?![a-z0-9-])/i;
const EVENT_HANDLER_RE = /\bon[a-z]+\s*=/i;
const JAVASCRIPT_SCHEME_RE = /javascript\s*:/i;
const VBSCRIPT_SCHEME_RE = /vbscript\s*:/i;
const DATA_HTML_RE = /data\s*:\s*text\/html/i;
const CALL = /\bt\(\s*"([a-zA-Z0-9_.]+)"\s*,\s*\{\s*default:/g;

/**
 * Strip ASCII C0/DEL control characters before checking URI schemes so embedded
 * control bytes such as `java\tscript:` cannot bypass matching.
 * @param {string} text
 * @returns {string}
 */
function stripAsciiControlChars(text) {
  let out = "";
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code >= 0x20 && code !== 0x7f) {
      out += text[i];
    }
  }
  return out;
}

/**
 * Detect Trojan Source BiDi Unicode control characters (`\u202A-\u202E`,
 * `\u2066-\u2069`, `\u200E`, `\u200F`, `\u061C`).
 * @param {string} text
 * @returns {string[]}
 */
export function findBidiControlChars(text) {
  if (typeof text !== "string" || text.length === 0) return [];
  const found = [];
  for (const ch of text) {
    const cp = ch.codePointAt(0);
    if (cp === undefined) continue;
    if (
      (cp >= 0x202a && cp <= 0x202e) ||
      (cp >= 0x2066 && cp <= 0x2069) ||
      BIDI_SINGLE_CODEPOINTS.has(cp)
    ) {
      const hex = cp.toString(16).toUpperCase().padStart(4, "0");
      const label = `U+${hex}`;
      if (!found.includes(label)) found.push(label);
    }
  }
  return found;
}

/**
 * Extract normalized HTML tag signatures (`<tag>` and `</tag>`) from a string.
 * Non-ASCII placeholders such as `<tệp>` or `<ファイル>` are ignored.
 * @param {string} text
 * @returns {string[]}
 */
export function extractHtmlTagSignatures(text) {
  if (typeof text !== "string" || text.length === 0) return [];
  const signatures = new Set();
  for (const match of text.matchAll(HTML_TAG_RE)) {
    const slash = match[1] || "";
    const tag = match[2].toLowerCase();
    signatures.add(`<${slash}${tag}>`);
  }
  return [...signatures].sort();
}

/**
 * Scan a translation string for dangerous HTML/script payloads and Trojan Source BiDi chars.
 * @param {string} text
 * @returns {string[]}
 */
export function findSecurityViolations(text) {
  if (typeof text !== "string" || text.length === 0) return [];
  const reasons = [];
  const stripped = stripAsciiControlChars(text);

  if (SCRIPT_TAG_RE.test(text) || SCRIPT_TAG_RE.test(stripped)) {
    reasons.push("contains forbidden <script tag");
  }
  if (EVENT_HANDLER_RE.test(text) || EVENT_HANDLER_RE.test(stripped)) {
    reasons.push("contains forbidden inline event handler attribute (on*=)");
  }
  if (JAVASCRIPT_SCHEME_RE.test(text) || JAVASCRIPT_SCHEME_RE.test(stripped)) {
    reasons.push("contains forbidden javascript: URI scheme");
  }
  if (VBSCRIPT_SCHEME_RE.test(text) || VBSCRIPT_SCHEME_RE.test(stripped)) {
    reasons.push("contains forbidden vbscript: URI scheme");
  }
  if (DATA_HTML_RE.test(text) || DATA_HTML_RE.test(stripped)) {
    reasons.push("contains forbidden data:text/html payload");
  }
  const bidi = findBidiControlChars(text);
  for (const cp of bidi) {
    reasons.push(`contains Trojan Source BiDi control char ${cp}`);
  }
  return reasons;
}

/**
 * Flatten a nested locale dictionary to a Map of `dotted.key -> leafValue`.
 * @param {Record<string, unknown>} value
 * @param {string} [prefix]
 * @param {Map<string, unknown>} [out]
 * @returns {Map<string, unknown>}
 */
export function flattenTranslationEntries(value, prefix = "", out = new Map()) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return out;
  }
  for (const [key, child] of Object.entries(value)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (child && typeof child === "object" && !Array.isArray(child)) {
      flattenTranslationEntries(/** @type {Record<string, unknown>} */ (child), path, out);
    } else {
      out.set(path, child);
    }
  }
  return out;
}

/**
 * Validate key, HTML tag signature, and security parity across parsed locale maps.
 * @param {Record<string, Record<string, unknown>>} localesByFile
 * @param {string} [referenceFile]
 */
export function checkLocaleParity(localesByFile, referenceFile = REFERENCE) {
  const refObj = localesByFile[referenceFile];
  if (!refObj) {
    throw new Error(`Missing reference locale: ${referenceFile}`);
  }

  const refEntries = flattenTranslationEntries(refObj);
  const referenceSecurityViolations = [];
  const refTagsByKey = new Map();

  for (const [key, val] of refEntries.entries()) {
    if (typeof val === "string") {
      const violations = findSecurityViolations(val);
      if (violations.length > 0) {
        referenceSecurityViolations.push({ key, reasons: violations });
      }
      refTagsByKey.set(key, new Set(extractHtmlTagSignatures(val)));
    } else {
      refTagsByKey.set(key, new Set());
    }
  }

  const locales = {};
  let ok = referenceSecurityViolations.length === 0;

  for (const [file, dict] of Object.entries(localesByFile)) {
    if (file === referenceFile) continue;
    const entries = flattenTranslationEntries(dict);
    const missing = [...refEntries.keys()].filter((k) => !entries.has(k)).sort();
    const extra = [...entries.keys()].filter((k) => !refEntries.has(k)).sort();
    const markupMismatches = [];
    const securityViolations = [];

    for (const [key, val] of entries.entries()) {
      if (typeof val !== "string") continue;
      const violations = findSecurityViolations(val);
      if (violations.length > 0) {
        securityViolations.push({ key, reasons: violations });
      }
      if (refEntries.has(key)) {
        const refTags = refTagsByKey.get(key) ?? new Set();
        const locTags = extractHtmlTagSignatures(val);
        const extraTags = locTags.filter((tag) => !refTags.has(tag));
        if (extraTags.length > 0) {
          markupMismatches.push({
            key,
            extraTags,
            referenceTags: [...refTags].sort(),
          });
        }
      }
    }

    if (
      missing.length > 0 ||
      extra.length > 0 ||
      markupMismatches.length > 0 ||
      securityViolations.length > 0
    ) {
      ok = false;
    }

    locales[file] = {
      keyCount: entries.size,
      missing,
      extra,
      markupMismatches,
      securityViolations,
    };
  }

  return {
    ok,
    referenceFile,
    referenceCount: refEntries.size,
    referenceSecurityViolations,
    locales,
  };
}

function* sourceFiles(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) yield* sourceFiles(path);
    else if (/\.(svelte|ts)$/.test(entry.name) && !/\.test\.ts$/.test(entry.name)) yield path;
  }
}

/**
 * Scan `src/` for undefined `t("key", { default: ... })` keys and validate all
 * `src/locales/*.json` files.
 * @param {{ localesDir?: string; srcDir?: string; referenceFile?: string }} [options]
 */
export function checkI18nDirectory(options = {}) {
  const localesDir = options.localesDir ?? DEFAULT_LOCALES_DIR;
  const srcDir = options.srcDir ?? DEFAULT_SRC_DIR;
  const referenceFile = options.referenceFile ?? REFERENCE;

  const jsonFiles = readdirSync(localesDir)
    .filter((f) => f.endsWith(".json"))
    .sort((a, b) => (a === referenceFile ? -1 : b === referenceFile ? 1 : a.localeCompare(b)));

  const localesByFile = {};
  for (const file of jsonFiles) {
    localesByFile[file] = JSON.parse(readFileSync(join(localesDir, file), "utf8"));
  }

  const parity = checkLocaleParity(localesByFile, referenceFile);
  const referenceKeys = new Set(flattenTranslationEntries(localesByFile[referenceFile]).keys());
  const undefinedKeys = new Set();

  for (const file of sourceFiles(srcDir)) {
    const source = readFileSync(file, "utf8");
    for (const match of source.matchAll(CALL)) {
      if (!referenceKeys.has(match[1])) undefinedKeys.add(match[1]);
    }
  }

  return {
    ok: parity.ok && undefinedKeys.size === 0,
    undefinedKeys: [...undefinedKeys].sort(),
    parity,
  };
}

function runCli() {
  const report = checkI18nDirectory();
  const { parity, undefinedKeys } = report;

  if (undefinedKeys.length > 0) {
    console.error(`✗ ${parity.referenceFile} — used by the code, never defined:`);
    for (const key of undefinedKeys) console.error(`    ${key}`);
    console.error("  (these render their English `default` in every language)");
  }

  if (parity.referenceSecurityViolations.length > 0) {
    console.error(`✗ ${parity.referenceFile} — security violation(s):`);
    for (const item of parity.referenceSecurityViolations) {
      console.error(`    ${item.key}: ${item.reasons.join("; ")}`);
    }
  }

  const otherNames = Object.keys(parity.locales);
  for (const file of otherNames) {
    const res = parity.locales[file];
    if (
      res.missing.length === 0 &&
      res.extra.length === 0 &&
      res.markupMismatches.length === 0 &&
      res.securityViolations.length === 0
    ) {
      console.log(`✓ ${file} — ${res.keyCount} keys (markup & security parity OK)`);
      continue;
    }

    console.error(`✗ ${file}`);
    for (const key of res.missing) console.error(`    missing: ${key}`);
    for (const key of res.extra) console.error(`    not in ${parity.referenceFile}: ${key}`);
    for (const m of res.markupMismatches) {
      console.error(
        `    unexpected HTML tag(s) at ${m.key}: ${m.extraTags.join(", ")} (reference tags: ${m.referenceTags.join(", ") || "none"})`
      );
    }
    for (const s of res.securityViolations) {
      console.error(`    security violation at ${s.key}: ${s.reasons.join("; ")}`);
    }
  }

  if (!report.ok) {
    console.error("\ni18n parity/security check failed. Fix key drift, unexpected HTML, or dangerous patterns.");
    process.exit(1);
  }
  console.log(`\nAll ${otherNames.length + 1} locales agree (keys, markup, and security parity OK).`);
}

const isMain = (() => {
  if (!process.argv[1]) return false;
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
})();

if (isMain) {
  runCli();
}
