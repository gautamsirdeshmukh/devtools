/**
 * Task artifacts are untrusted HTML the agent wrote. They render only after DOMPurify removes
 * everything active (scripts, event handlers, forms, frames, links' targets), and only inside a
 * `sandbox=""` iframe whose CSP blocks every fetch except inline styles and data: images.
 */
import createDOMPurify, { type Config, type DOMPurify, type WindowLike } from "dompurify";

/** DOMPurify's settings. Never add ADD_TAGS, ADD_ATTR, ALLOW_UNKNOWN_PROTOCOLS or WHOLE_DOCUMENT. */
export const SANITIZE_CONFIG: Config = {
  USE_PROFILES: { html: true, svg: true },
  FORBID_TAGS: ["form", "input", "button", "select", "option", "textarea", "iframe", "frame", "object", "embed", "link", "meta", "base", "dialog"],
  // Links open nothing: an href would navigate the sandboxed frame itself.
  FORBID_ATTR: ["href", "xlink:href", "action", "formaction", "target", "ping", "srcset"],
  ALLOW_DATA_ATTR: false,
  SANITIZE_NAMED_PROPS: true,
  // Keeps a leading <style> block, which DOMPurify drops from a fragment otherwise.
  FORCE_BODY: true,
};

/** The frame's content security policy: no scripts, no network, inline styles and data: images. */
export const ARTIFACT_CSP = "default-src 'none'; style-src 'unsafe-inline'; img-src data:";

/** A DOMPurify instance bound to `window` (the page's, or a test DOM's). */
export function createSanitizer(window: WindowLike): (html: string) => string {
  const purify: DOMPurify = createDOMPurify(window);
  if (!purify.isSupported) throw new Error("This browser can't sanitize artifacts.");
  return (html) => purify.sanitize(html, { ...SANITIZE_CONFIG, RETURN_TRUSTED_TYPE: false }) as string;
}

/** Theme tokens the artifact may use, by the name the agent's tool description gives them. */
export const ARTIFACT_THEME_VARS: Readonly<Record<string, string>> = {
  "--bg": "--ui-bg",
  "--surface": "--ui-surface",
  "--text": "--ui-text",
  "--text-2": "--ui-text-2",
  "--muted": "--ui-text-3",
  "--border": "--ui-line",
  "--hover": "--ui-hover",
  "--accent": "--ui-brand",
  "--font": "--ui-font",
  "--mono": "--ui-mono",
  "--done": "--ui-done",
  "--done-bg": "--ui-done-bg",
  "--failed": "--ui-failed",
  "--failed-bg": "--ui-failed-bg",
  "--running": "--ui-running",
  "--running-bg": "--ui-running-bg",
  "--needs": "--ui-needs",
  "--needs-bg": "--ui-needs-bg",
};

/** A CSS declaration value safe to place in the frame's `:root` rule (no rule or tag breakouts). */
function cssValue(raw: string): string {
  return /[;{}<>\\]/.test(raw) ? "" : raw.trim();
}

/**
 * The iframe's whole `srcdoc`: the CSP, the theme as CSS variables, base styles, then the
 * already-sanitized body. `tokens` maps each `--ui-*` name to its current value.
 */
export function artifactDocument(sanitizedBody: string, tokens: (name: string) => string, scheme: "light" | "dark"): string {
  const vars = Object.entries(ARTIFACT_THEME_VARS)
    .map(([name, source]) => `${name}:${cssValue(tokens(source))};`)
    .join("");
  return (
    "<!doctype html><html><head><meta charset=\"utf-8\">" +
    `<meta http-equiv="Content-Security-Policy" content="${ARTIFACT_CSP}">` +
    `<meta name="color-scheme" content="${scheme}">` +
    `<style>:root{${vars}color-scheme:${scheme}}` +
    "html,body{margin:0;background:var(--surface);color:var(--text);font:14px/1.5 var(--font),system-ui,sans-serif;-webkit-font-smoothing:antialiased}" +
    "a{color:inherit;text-decoration:none;pointer-events:none}img,svg{max-width:100%}*{box-sizing:border-box}</style>" +
    `</head><body>${sanitizedBody}</body></html>`
  );
}
