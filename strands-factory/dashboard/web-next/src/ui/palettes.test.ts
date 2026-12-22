import { describe, expect, it } from "vitest";
import { contrast, distance, hueGap, over, parseColor, perceptualDistance, toHsl, toOklch, type RGBA } from "./color";
import {
  CONTRAST,
  DEFAULT_THEME,
  DEFAULT_TOKENS,
  FAMILIES,
  NEEDS_DISTANCE,
  THEMES,
  TOKEN_NAMES,
  adjustsAccent,
  themeTokens,
  type Tokens,
} from "./palettes";

// Vitest stubs plain CSS imports, so the file is read from disk (Node's own module, untyped here).
const node = (globalThis as unknown as { process: { getBuiltinModule(name: string): unknown } }).process;
const fs = node.getBuiltinModule("node:fs") as { readFileSync(path: URL, encoding: "utf8"): string };
const tokensCss = fs.readFileSync(new URL("./tokens.css", import.meta.url), "utf8");

const c = (css: string): RGBA => {
  const parsed = parseColor(css);
  if (!parsed) throw new Error(`unparseable ${css}`);
  return parsed;
};

/** The `--ui-*` color declarations of one tokens.css block. */
function block(selector: string): Record<string, string> {
  const start = tokensCss.indexOf(`${selector} {`);
  const body = tokensCss.slice(start, tokensCss.indexOf("}", start));
  const out: Record<string, string> = {};
  for (const m of body.matchAll(/--ui-([a-z0-9-]+):\s*([^;]+);/g)) out[m[1]] = m[2].trim();
  return out;
}

const lum = (css: string) => {
  const x = c(css);
  return 0.2126 * x.r + 0.7152 * x.g + 0.0722 * x.b;
};

/** Every check a variant's tokens must pass, as failure messages. */
function problems(t: Tokens, dark: boolean): string[] {
  const out: string[] = [];
  const need = (what: string, ratio: number, min: number) => {
    if (ratio < min) out.push(`${what}: ${ratio.toFixed(2)} < ${min}`);
  };
  const grounds: [string, RGBA][] = [
    ["bg", c(t.bg)],
    ["sidebar", c(t.sidebar)],
    ["surface", c(t.surface)],
    ["raised", c(t.raised)],
  ];
  for (const [name, g] of grounds) if (g.a !== 1) out.push(`${name} is not opaque`);
  const hovered: [string, RGBA][] = grounds.map(([n, g]) => [`hover on ${n}`, over(c(t.hover), g)]);
  const tints: [string, RGBA][] = [
    ["tint", c(t.tint)],
    ["tint-strong", c(t["tint-strong"])],
  ];
  for (const [n, g] of grounds) need(`text on ${n}`, contrast(c(t.text), g), CONTRAST.text);
  for (const [n, g] of [...grounds, ...hovered, ...tints]) {
    need(`text on ${n}`, contrast(c(t.text), g), CONTRAST.readable);
    need(`text-2 on ${n}`, contrast(c(t["text-2"]), g), CONTRAST.readable);
    need(`text-3 on ${n}`, contrast(c(t["text-3"]), g), CONTRAST.readable);
  }
  for (const [n, g] of [...grounds, ...tints]) need(`brand-text on ${n}`, contrast(c(t["brand-text"]), g), CONTRAST.readable);
  need("brand on bg", contrast(c(t.brand), c(t.bg)), CONTRAST.ui);
  need("brand on surface", contrast(c(t.brand), c(t.surface)), CONTRAST.ui);
  need("on-brand on brand-strong", contrast(c(t["on-brand"]), c(t["brand-strong"])), CONTRAST.readable);
  need("out-fg on out", contrast(c(t["out-fg"]), c(t.out)), CONTRAST.readable);
  for (const s of ["needs", "failed", "running", "done", "src-schedule", "src-slack"] as const) {
    need(`${s} on its background`, contrast(c(t[s]), c(t[`${s}-bg`])), CONTRAST.readable);
    need(`${s} on surface`, contrast(c(t[s]), c(t.surface)), CONTRAST.readable);
    need(`${s} on bg`, contrast(c(t[s]), c(t.bg)), CONTRAST.readable);
  }
  // Status is never color alone, but the four must still look different from each other: far
  // apart (OKLab), or 30 degrees of hue apart with chroma enough to show it.
  const statuses = ["needs", "failed", "running", "done"] as const;
  for (const [i, x] of statuses.entries()) {
    for (const y of statuses.slice(i + 1)) {
      const [a, b] = [toOklch(c(t[x])), toOklch(c(t[y]))];
      const d = perceptualDistance(c(t[x]), c(t[y]));
      const hues = Math.min(a[1], b[1]) >= 0.04 ? hueGap(a[2], b[2]) : 0;
      if (d < 0.1 && hues < 30) out.push(`${x} and ${y} look alike (${d.toFixed(3)}, ${hues.toFixed(0)} degrees)`);
    }
  }
  if (distance(c(t.brand), c(t.needs)) <= NEEDS_DISTANCE) out.push("brand and needs look alike");
  if (!(c(t.line).a < 0.65 && c(t["line-strong"]).a > c(t.line).a)) out.push("lines");
  // Cards lift off the page: lighter in dark, never darker in light.
  if (dark ? lum(t.surface) <= lum(t.bg) : lum(t.surface) < lum(t.bg)) out.push("surface does not lift off bg");
  return out;
}

const variants = THEMES.flatMap((theme) => [false, true].map((dark) => ({ theme, dark, name: `${theme.label} ${dark ? "dark" : "light"}` })));

/** The problems `check` finds, by variant name; empty when every variant passes. */
function failing(check: (v: (typeof variants)[number]) => string[]): Record<string, string[]> {
  const out: Record<string, string[]> = {};
  for (const v of variants) {
    const found = check(v);
    if (found.length) out[v.name] = found;
  }
  return out;
}

describe("themes", () => {
  it("Strandly is exactly tokens.css", () => {
    const root = block(":root");
    const dark = { ...root, ...block('[data-color-scheme="dark"]') };
    for (const name of TOKEN_NAMES) {
      expect(DEFAULT_TOKENS.light[name], name).toBe(root[name]);
      expect(DEFAULT_TOKENS.dark[name], name).toBe(dark[name]);
    }
    expect(themeTokens(DEFAULT_THEME, false)).toBe(DEFAULT_TOKENS.light);
    expect(THEMES[0].id).toBe(DEFAULT_THEME);
  });

  it("keeps every contrast, keeps statuses apart and lifts cards off the page, light and dark", () => {
    expect(failing(({ theme, dark }) => problems(themeTokens(theme.id, dark), dark))).toEqual({});
  });

  it("lists each theme once, in families, with unique ids and labels", () => {
    expect(new Set(THEMES.map((t) => t.id)).size).toBe(THEMES.length);
    expect(new Set(THEMES.map((t) => t.label)).size).toBe(THEMES.length);
    expect(FAMILIES.flatMap((f) => THEMES.filter((t) => t.family === f.id))).toEqual(THEMES);
    expect(THEMES.every((t) => t.detail && (t.id === DEFAULT_THEME || (t.light && t.dark)))).toBe(true);
  });
});

/** Picks a user might make: primaries, near-black and near-white, greys, warning-like oranges. */
const PICKS = ["#0000ff", "#ff0000", "#00ff00", "#ffff00", "#ff9f0a", "#111111", "#fafafa", "#808080", "#3fc483", "#7a62a0", "#2e3440", "#c77700", "#ffc0cb"];

describe("a custom accent", () => {
  it("is fitted to stay legible on every theme, light and dark, keeping its hue", () => {
    const found = failing(({ theme, dark }) =>
      PICKS.flatMap((pick) => {
        const t = themeTokens(theme.id, dark, pick);
        const out = problems(t, dark).map((p) => `${pick}: ${p}`);
        // Only lighter or darker: the hue stays.
        const [h0, s0] = toHsl(c(pick));
        const [h1] = toHsl(c(t.brand));
        const turn = Math.abs(h1 - h0);
        if (s0 > 0.2 && Math.min(turn, 1 - turn) >= 0.01) out.push(`${pick}: hue moved to ${t.brand}`);
        return out;
      }),
    );
    expect(found).toEqual({});
  });

  it("is kept exactly when it already reads", () => {
    expect(themeTokens("strandly", false, "#3478f6").brand).toBe("#3478f6");
    expect(adjustsAccent("strandly", "#3478f6")).toEqual({ dark: false, light: false });
    // Navy is too dark for dark surfaces, lemon too light for light ones.
    expect(adjustsAccent("strandly", "#1a237e")).toEqual({ dark: true, light: false });
    expect(adjustsAccent("strandly", "#fff176")).toEqual({ dark: false, light: true });
  });

  it("moves Needs you away from an accent like it", () => {
    const t = themeTokens("strands", true, "#ff9f0a");
    expect(t.brand).toBe("#ff9f0a");
    expect(distance(c(t.needs), c(t.brand))).toBeGreaterThan(NEEDS_DISTANCE);
  });
});
