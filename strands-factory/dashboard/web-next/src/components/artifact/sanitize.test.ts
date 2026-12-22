import type { WindowLike } from "dompurify";
import { JSDOM } from "jsdom";
import { describe, expect, it } from "vitest";
import { artifactDocument, ARTIFACT_CSP, createSanitizer, SANITIZE_CONFIG } from "./sanitize";

const sanitize = createSanitizer(new JSDOM("").window as unknown as WindowLike);

describe("artifact sanitizer", () => {
  it.each([
    ["a script", "<p>hi</p><script>alert(1)</script>", /<script/i],
    ["an on* attribute", '<img src="data:image/png;base64,AA" onerror="alert(1)"><div onclick="x()">x</div>', /onerror|onclick/i],
    ["a javascript: URL", '<a href="javascript:alert(1)">go</a><svg><a xlink:href="javascript:alert(1)"><text>t</text></a></svg>', /javascript:/i],
    ["a form", '<form action="https://example.com"><input name="q"><button>Send</button></form>', /<form|<input|<button/i],
    ["an iframe or meta refresh", '<iframe src="https://example.com"></iframe><meta http-equiv="refresh" content="0;url=https://example.com">', /<iframe|<meta/i],
    ["a link href", '<a href="https://example.com">site</a>', /href/i],
  ])("removes %s", (_name, html, banned) => {
    expect(sanitize(html)).not.toMatch(banned);
  });

  it("keeps styles, inline SVG and text", () => {
    const html = '<style>.a{color:var(--done)}</style><div class="a"><svg viewBox="0 0 16 16"><path d="M3 8l3 3 6-7" stroke="currentColor"/></svg>Done</div>';
    const out = sanitize(html);
    expect(out).toContain("<style>");
    expect(out).toContain("<svg");
    expect(out).toContain("<path");
    expect(out).toContain("Done");
  });

  it("keeps a link's text but not where it goes", () => {
    expect(sanitize('<a href="https://example.com">PR #2963</a>')).toBe("<a>PR #2963</a>");
  });

  it("never opts into the risky DOMPurify switches", () => {
    for (const key of ["ADD_TAGS", "ADD_ATTR", "ALLOW_UNKNOWN_PROTOCOLS", "WHOLE_DOCUMENT"]) {
      expect(SANITIZE_CONFIG).not.toHaveProperty(key);
    }
    expect(SANITIZE_CONFIG.SANITIZE_NAMED_PROPS).toBe(true);
  });
});

describe("artifactDocument", () => {
  it("puts the CSP first and the theme in :root, dropping values that could break out", () => {
    const doc = artifactDocument("<p>x</p>", (name) => (name === "--ui-done" ? "#1a7f37" : name === "--ui-text" ? "red}</style><script>" : "1px"), "dark");
    expect(doc.indexOf(`content="${ARTIFACT_CSP}"`)).toBeLessThan(doc.indexOf("<body>"));
    expect(doc).toContain("--done:#1a7f37;");
    expect(doc).toContain("--text:;");
    expect(doc).not.toContain("<script>");
    expect(doc).toContain("color-scheme:dark");
  });
});
