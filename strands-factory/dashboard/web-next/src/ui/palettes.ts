/**
 * Color themes: each a light and a dark palette that maps onto the `--ui-*` tokens of tokens.css.
 * Strandly (the default) is tokens.css itself; every other theme is a small set of base colors
 * from which `themeTokens` derives the full token set, fitted so text keeps its contrast. A custom
 * accent replaces a theme's own and is fitted the same way.
 *
 * The editor classics adapt MIT-licensed palettes: Nord (nordtheme.com), Solarized
 * (ethanschoonover.com/solarized), Gruvbox (github.com/morhetz/gruvbox), Tokyo Night
 * (github.com/enkia/tokyo-night-vscode-theme), Catppuccin (github.com/catppuccin/catppuccin),
 * Rosé Pine (rosepinetheme.com), One (github.com/atom/atom) and GitHub (github.com/primer/primitives).
 */
import {
  distance,
  legible,
  mix,
  over,
  parseColor,
  rgb,
  textOn,
  toCss,
  toHex,
  toHsl,
  toOklch,
  fromHsl,
  fromOklch,
  withAlpha,
  type RGBA,
} from "./color";

export const TOKEN_NAMES = [
  "bg",
  "sidebar",
  "surface",
  "raised",
  "hover",
  "line",
  "line-strong",
  "text",
  "text-2",
  "text-3",
  "brand",
  "brand-strong",
  "brand-text",
  "brand-line",
  "on-brand",
  "tint",
  "tint-strong",
  "out",
  "out-fg",
  "needs",
  "needs-bg",
  "failed",
  "failed-bg",
  "running",
  "running-bg",
  "done",
  "done-bg",
  "src-schedule",
  "src-schedule-bg",
  "src-slack",
  "src-slack-bg",
] as const;
export type TokenName = (typeof TOKEN_NAMES)[number];
/** Token values as CSS colors, by name without the `--ui-` prefix. */
export type Tokens = Record<TokenName, string>;

/** Strandly's own tokens, exactly as tokens.css sets them (a test keeps the two equal). */
export const DEFAULT_TOKENS: { light: Tokens; dark: Tokens } = {
  light: {
    bg: "#f4f5f1",
    sidebar: "#eef0ea",
    surface: "#ffffff",
    raised: "#ffffff",
    hover: "rgba(23, 40, 26, 0.05)",
    line: "rgba(23, 40, 26, 0.09)",
    "line-strong": "rgba(23, 40, 26, 0.16)",
    text: "#16201a",
    "text-2": "#3f4a43",
    "text-3": "#5a655d",
    brand: "oklch(0.56 0.13 142)",
    "brand-strong": "oklch(0.43 0.11 145)",
    "brand-text": "oklch(0.42 0.11 145)",
    "brand-line": "oklch(0.56 0.13 142 / 0.35)",
    "on-brand": "#ffffff",
    tint: "oklch(0.96 0.03 140)",
    "tint-strong": "oklch(0.925 0.05 140)",
    out: "oklch(0.43 0.11 145)",
    "out-fg": "#f3faf2",
    needs: "oklch(0.5 0.13 65)",
    "needs-bg": "oklch(0.95 0.05 80)",
    failed: "oklch(0.52 0.19 27)",
    "failed-bg": "oklch(0.95 0.035 25)",
    running: "oklch(0.5 0.14 255)",
    "running-bg": "oklch(0.95 0.03 255)",
    done: "oklch(0.47 0.12 145)",
    "done-bg": "oklch(0.95 0.04 145)",
    "src-schedule": "oklch(0.42 0.09 200)",
    "src-schedule-bg": "oklch(0.93 0.04 200)",
    "src-slack": "oklch(0.42 0.12 320)",
    "src-slack-bg": "oklch(0.93 0.04 320)",
  },
  dark: {
    bg: "#0f1411",
    sidebar: "#131915",
    surface: "#171e19",
    raised: "#1d2520",
    hover: "rgba(225, 240, 228, 0.06)",
    line: "rgba(225, 240, 228, 0.09)",
    "line-strong": "rgba(225, 240, 228, 0.16)",
    text: "#e6eee8",
    "text-2": "#bac6be",
    "text-3": "#97a49b",
    brand: "oklch(0.7 0.14 142)",
    "brand-strong": "oklch(0.5 0.12 145)",
    "brand-text": "oklch(0.8 0.13 142)",
    "brand-line": "oklch(0.7 0.14 142 / 0.35)",
    "on-brand": "#ffffff",
    tint: "oklch(0.24 0.03 145)",
    "tint-strong": "oklch(0.29 0.045 145)",
    out: "oklch(0.45 0.1 145)",
    "out-fg": "#f1faf1",
    needs: "oklch(0.82 0.13 75)",
    "needs-bg": "oklch(0.3 0.05 70)",
    failed: "oklch(0.76 0.15 25)",
    "failed-bg": "oklch(0.29 0.06 25)",
    running: "oklch(0.78 0.11 255)",
    "running-bg": "oklch(0.28 0.05 255)",
    done: "oklch(0.8 0.12 145)",
    "done-bg": "oklch(0.28 0.05 145)",
    "src-schedule": "oklch(0.85 0.07 200)",
    "src-schedule-bg": "oklch(0.3 0.05 200)",
    "src-slack": "oklch(0.85 0.08 320)",
    "src-slack-bg": "oklch(0.3 0.06 320)",
  },
};

/** One variant's base colors (hex). Lines are `line` (default: the text color) at two alphas. */
interface Base {
  side: number;
  main: number;
  raised: number;
  raised2: number;
  sheet: number;
  text: number;
  text2: number;
  accent: number;
  onAccent: number;
  green: number;
  red: number;
  amber: number;
  /** Running work; Strandly's own blue when unset. */
  blue?: number;
  lines?: { color?: number; alpha: [number, number] };
}

export type ThemeFamily = "strandly" | "editor" | "accessible" | "warm";

export interface Theme {
  id: string;
  label: string;
  /** A line about it: the picker's tooltip and screen-reader description. */
  detail: string;
  family: ThemeFamily;
  light?: Base;
  dark?: Base;
}

export const FAMILIES: readonly { id: ThemeFamily; title: string }[] = [
  { id: "strandly", title: "Strandly" },
  { id: "editor", title: "Editor classics" },
  { id: "accessible", title: "Accessible" },
  { id: "warm", title: "Warm" },
];

// Status colors shared by the first family, as the system's own green, red and orange.
const OWN_DARK = { green: 0x30d158, red: 0xff453a, amber: 0xff9f0a };
const OWN_LIGHT = { green: 0x248a3d, red: 0xd70015, amber: 0xc77700 };

/**
 * Every theme, in picker order (the arrow keys walk it). Stored ids never change. Where a
 * palette's own color misses the contrast bar, `themeTokens` deepens or lightens it along its hue.
 */
export const THEMES: readonly Theme[] = [
  { id: "strandly", label: "Strandly", detail: "Sage grey and white, Strandly green", family: "strandly" },
  {
    id: "strands",
    label: "Strands",
    detail: "Near-black and white, Strands green",
    family: "strandly",
    dark: { side: 0x0a0b0b, main: 0x101112, raised: 0x1c1e1f, raised2: 0x272a2b, sheet: 0x17191a, text: 0xf0f3f1, text2: 0x9ea6a1, accent: 0x3fc483, onAccent: 0x03150c, ...OWN_DARK },
    light: { side: 0xf1f4f2, main: 0xffffff, raised: 0xedf1ee, raised2: 0xdfe5e1, sheet: 0xffffff, text: 0x101412, text2: 0x5b6560, accent: 0x15804c, onAccent: 0xffffff, ...OWN_LIGHT },
  },
  {
    id: "minimal",
    label: "Minimal",
    detail: "Neutral greys, a slate accent",
    family: "strandly",
    dark: { side: 0x161619, main: 0x1d1d20, raised: 0x29292d, raised2: 0x34343a, sheet: 0x232327, text: 0xf2f2f5, text2: 0xa3a3ab, accent: 0x93a4bd, onAccent: 0x10141b, ...OWN_DARK },
    light: { side: 0xf1f1f4, main: 0xffffff, raised: 0xefeff2, raised2: 0xe3e3e8, sheet: 0xffffff, text: 0x1d1d1f, text2: 0x66666d, accent: 0x4a5b75, onAccent: 0xffffff, ...OWN_LIGHT },
  },
  {
    id: "corporate",
    label: "Corporate",
    detail: "Navy ink and orange",
    family: "strandly",
    // The accent is orange, so warnings go yellow; the light accent is a deeper orange that reads on white.
    dark: { side: 0x1b2430, main: 0x232f3e, raised: 0x2e3b4c, raised2: 0x394759, sheet: 0x283546, text: 0xf3f5f8, text2: 0xa9b4c2, accent: 0xff9900, onAccent: 0x161d27, ...OWN_DARK, amber: 0xf5d04c },
    light: { side: 0xf2f3f5, main: 0xffffff, raised: 0xeef0f3, raised2: 0xe0e4ea, sheet: 0xffffff, text: 0x232f3e, text2: 0x566273, accent: 0xc45500, onAccent: 0xffffff, ...OWN_LIGHT, amber: 0x9a7300 },
  },
  {
    id: "dusk",
    label: "Dusk",
    detail: "Indigo, coral",
    family: "strandly",
    dark: { side: 0x141329, main: 0x1a1933, raised: 0x262547, raised2: 0x312f56, sheet: 0x201f3e, text: 0xeeedf8, text2: 0xa8a6c8, accent: 0xff7f6b, onAccent: 0x1f0c0a, ...OWN_DARK },
    light: { side: 0xf1f0f8, main: 0xfcfcff, raised: 0xedecf6, raised2: 0xe0deee, sheet: 0xffffff, text: 0x1d1b3a, text2: 0x5c5a80, accent: 0xc4432f, onAccent: 0xffffff, ...OWN_LIGHT, lines: { color: 0x1d1b3a, alpha: [0.09, 0.19] } },
  },
  {
    id: "paper",
    label: "Paper",
    detail: "Off-white paper, ink, a muted red",
    family: "strandly",
    dark: { side: 0x1b1916, main: 0x22201c, raised: 0x2d2a25, raised2: 0x38342e, sheet: 0x282521, text: 0xe7e1d5, text2: 0xa8a093, accent: 0xc97a6e, onAccent: 0x1b1916, ...OWN_DARK, amber: 0xd9a24a, lines: { color: 0xfff4e0, alpha: [0.075, 0.16] } },
    light: { side: 0xefebe2, main: 0xf9f6ef, raised: 0xede8dd, raised2: 0xe2dbcc, sheet: 0xfcfaf5, text: 0x1f1d1a, text2: 0x5e5850, accent: 0xa3423a, onAccent: 0xfcfaf5, ...OWN_LIGHT, amber: 0xa86a00, lines: { color: 0x3c2814, alpha: [0.1, 0.2] } },
  },
  {
    id: "nord",
    label: "Nord",
    detail: "Snow Storm and Polar Night, a Frost accent",
    family: "editor",
    dark: { side: 0x272c36, main: 0x2e3440, raised: 0x3b4252, raised2: 0x434c5e, sheet: 0x353b49, text: 0xeceff4, text2: 0xaeb6c5, accent: 0x88c0d0, onAccent: 0x2e3440, green: 0xa3be8c, red: 0xbf616a, amber: 0xebcb8b, blue: 0x81a1c1 },
    light: { side: 0xe5e9f0, main: 0xeceff4, raised: 0xe3e8ef, raised2: 0xd8dee9, sheet: 0xf3f5f8, text: 0x2e3440, text2: 0x4c566a, accent: 0x4b6d99, onAccent: 0xffffff, green: 0x5a7a3f, red: 0xa8434d, amber: 0x9a6519, blue: 0x5e81ac },
  },
  {
    id: "solarized",
    label: "Solarized",
    detail: "Solarized’s base tones, its blue",
    family: "editor",
    dark: { side: 0x00222b, main: 0x002b36, raised: 0x073642, raised2: 0x0f4351, sheet: 0x04313d, text: 0xeee8d5, text2: 0x93a1a1, accent: 0x4a9fe0, onAccent: 0x002b36, green: 0x859900, red: 0xdc322f, amber: 0xb58900, blue: 0x2aa198 },
    light: { side: 0xf4eedb, main: 0xfdf6e3, raised: 0xf2ecd9, raised2: 0xeee8d5, sheet: 0xfffaeb, text: 0x073642, text2: 0x4f646b, accent: 0x1f73b0, onAccent: 0xffffff, green: 0x657a00, red: 0xc42a27, amber: 0x946f00, blue: 0x2aa198 },
  },
  {
    id: "gruvbox",
    label: "Gruvbox",
    detail: "Warm retro browns, an aqua accent",
    family: "editor",
    dark: { side: 0x1d2021, main: 0x282828, raised: 0x32302f, raised2: 0x3c3836, sheet: 0x2e2c2b, text: 0xebdbb2, text2: 0xa89984, accent: 0x8ec07c, onAccent: 0x1d2021, green: 0xb8bb26, red: 0xfb4934, amber: 0xfabd2f, blue: 0x83a598 },
    light: { side: 0xf5eac2, main: 0xfbf1c7, raised: 0xf2e5bc, raised2: 0xebdbb2, sheet: 0xf9f5d7, text: 0x3c3836, text2: 0x665c54, accent: 0x427b58, onAccent: 0xffffff, green: 0x79740e, red: 0x9d0006, amber: 0xa8650a, blue: 0x076678 },
  },
  {
    id: "tokyoNight",
    label: "Tokyo Night",
    detail: "Tokyo Night Day and Night, its blue",
    family: "editor",
    dark: { side: 0x16161e, main: 0x1a1b26, raised: 0x24283b, raised2: 0x292e42, sheet: 0x1f2130, text: 0xc0caf5, text2: 0x9aa5ce, accent: 0x7aa2f7, onAccent: 0x1a1b26, green: 0x9ece6a, red: 0xf7768e, amber: 0xe0af68, blue: 0x7dcfff },
    light: { side: 0xd9dbe3, main: 0xe1e2e7, raised: 0xd8dae2, raised2: 0xc4c8da, sheet: 0xe9e9ee, text: 0x2a3050, text2: 0x4c5480, accent: 0x2e64c9, onAccent: 0xffffff, green: 0x4e6a32, red: 0xc4224f, amber: 0x8c6c3e, blue: 0x007197 },
  },
  {
    id: "catppuccin",
    label: "Catppuccin",
    detail: "Latte in light, Mocha in dark, mauve",
    family: "editor",
    dark: { side: 0x181825, main: 0x1e1e2e, raised: 0x313244, raised2: 0x45475a, sheet: 0x262637, text: 0xcdd6f4, text2: 0xa6adc8, accent: 0xcba6f7, onAccent: 0x1e1e2e, green: 0xa6e3a1, red: 0xf38ba8, amber: 0xfab387, blue: 0x89b4fa },
    light: { side: 0xe9ecf1, main: 0xeff1f5, raised: 0xe6e9ef, raised2: 0xdce0e8, sheet: 0xf6f7fa, text: 0x33364d, text2: 0x5c5f77, accent: 0x8839ef, onAccent: 0xffffff, green: 0x367f24, red: 0xd20f39, amber: 0xc2560a, blue: 0x1e66f5 },
  },
  {
    id: "rosePine",
    label: "Rosé Pine",
    detail: "Dawn in light, Rosé Pine in dark, iris",
    family: "editor",
    // The palette has no green; done is its pine, which its terminals use for green.
    dark: { side: 0x16141f, main: 0x191724, raised: 0x1f1d2e, raised2: 0x26233a, sheet: 0x1f1d2e, text: 0xe0def4, text2: 0x908caa, accent: 0xc4a7e7, onAccent: 0x191724, green: 0x3e8fb0, red: 0xeb6f92, amber: 0xf6c177, blue: 0xc4a7e7 },
    light: { side: 0xf4ede8, main: 0xfaf4ed, raised: 0xf2e9e1, raised2: 0xdfdad9, sheet: 0xfffaf3, text: 0x3f3a5c, text2: 0x5f5a7c, accent: 0x7a62a0, onAccent: 0xffffff, green: 0x286983, red: 0xb4637a, amber: 0xa86a12, blue: 0x7a62a0 },
  },
  {
    id: "one",
    label: "One",
    detail: "One Light and One Dark, its blue",
    family: "editor",
    dark: { side: 0x21252b, main: 0x282c34, raised: 0x2c313a, raised2: 0x3e4451, sheet: 0x2c313a, text: 0xd7dae0, text2: 0x9da5b4, accent: 0x61afef, onAccent: 0x21252b, green: 0x98c379, red: 0xe06c75, amber: 0xe5c07b, blue: 0x56b6c2 },
    light: { side: 0xeeeeef, main: 0xfafafa, raised: 0xeaeaeb, raised2: 0xe0e0e2, sheet: 0xffffff, text: 0x383a42, text2: 0x5d6069, accent: 0x3466d6, onAccent: 0xffffff, green: 0x3f8a3e, red: 0xd04437, amber: 0x986801, blue: 0x0184bc },
  },
  {
    id: "github",
    label: "GitHub",
    detail: "GitHub’s light and dark, its blue",
    family: "editor",
    dark: { side: 0x010409, main: 0x0d1117, raised: 0x161b22, raised2: 0x21262d, sheet: 0x161b22, text: 0xe6edf3, text2: 0x8b949e, accent: 0x58a6ff, onAccent: 0x0d1117, green: 0x3fb950, red: 0xf85149, amber: 0xd29922, blue: 0x58a6ff },
    light: { side: 0xf6f8fa, main: 0xffffff, raised: 0xf6f8fa, raised2: 0xeaeef2, sheet: 0xffffff, text: 0x1f2328, text2: 0x656d76, accent: 0x0969da, onAccent: 0xffffff, green: 0x1a7f37, red: 0xcf222e, amber: 0x9a6700, blue: 0x0969da },
  },
  {
    id: "highContrast",
    label: "High Contrast",
    detail: "Black and white, strong lines; text at 18:1 or more",
    family: "accessible",
    dark: { side: 0x000000, main: 0x000000, raised: 0x161616, raised2: 0x262626, sheet: 0x0d0d0d, text: 0xffffff, text2: 0xd6d6d6, accent: 0x6cb8ff, onAccent: 0x000000, green: 0x4be37e, red: 0xff7070, amber: 0xffc23d, blue: 0x6cb8ff, lines: { alpha: [0.28, 0.6] } },
    light: { side: 0xf4f4f4, main: 0xffffff, raised: 0xefefef, raised2: 0xdedede, sheet: 0xffffff, text: 0x000000, text2: 0x2e2e2e, accent: 0x0043b8, onAccent: 0xffffff, green: 0x0b6b2c, red: 0xb3001e, amber: 0x8a5300, blue: 0x0043b8, lines: { alpha: [0.28, 0.6] } },
  },
  {
    id: "sepia",
    label: "Sepia",
    detail: "Sepia paper, brown ink, sienna",
    family: "warm",
    dark: { side: 0x1c1712, main: 0x221c16, raised: 0x2d261e, raised2: 0x383027, sheet: 0x28211a, text: 0xeadfc8, text2: 0xb3a58c, accent: 0xd4895a, onAccent: 0x1c1712, green: 0xa3b46a, red: 0xe5646e, amber: 0xdcc15a, blue: 0x8fb0cf },
    light: { side: 0xede2c9, main: 0xf5ecd7, raised: 0xebdfc4, raised2: 0xdfd1b2, sheet: 0xf9f2e2, text: 0x3a2e1f, text2: 0x66553d, accent: 0x9a4f26, onAccent: 0xfbf5e8, green: 0x5a6e1c, red: 0xb02a30, amber: 0x8a6a00, blue: 0x3a6890 },
  },
  {
    id: "sand",
    label: "Sand",
    detail: "Pale sand, warm grey ink, sea teal",
    family: "warm",
    dark: { side: 0x1c1a15, main: 0x23211b, raised: 0x2e2b23, raised2: 0x39352c, sheet: 0x28261f, text: 0xe8e4da, text2: 0xaaa496, accent: 0x6fb5ac, onAccent: 0x13201f, green: 0x9bbf7a, red: 0xe07a6a, amber: 0xd8a84e, blue: 0x8ab4d8 },
    light: { side: 0xe8e3d8, main: 0xefebe3, raised: 0xe5dfd3, raised2: 0xd9d2c3, sheet: 0xf5f2ec, text: 0x2b2925, text2: 0x5d5850, accent: 0x2c6e69, onAccent: 0xffffff, green: 0x4f7a2e, red: 0xb23a2e, amber: 0x9a6a10, blue: 0x2f5f8a },
  },
];

export const DEFAULT_THEME = "strandly";

export function theme(id: string): Theme {
  return THEMES.find((t) => t.id === id) ?? THEMES[0];
}

/** The minimums `themeTokens` fits to, which the palette tests check. */
export const CONTRAST = {
  /** Body text on every surface (WCAG AAA). */
  text: 7,
  /** Secondary and muted text, link text, status text, text on fills (WCAG AA). */
  readable: 4.5,
  /** Focus rings and accents that aren't text (WCAG non-text). */
  ui: 3,
} as const;
/** How far apart (sRGB distance) the accent and the Needs-you color stay. */
export const NEEDS_DISTANCE = 0.15;

const WHITE = rgb(0xffffff);
const must = (css: string): RGBA => {
  const c = parseColor(css);
  if (!c) throw new Error(`Unparseable token color ${css}`);
  return c;
};

/** The opaque surfaces text sits on: page, sidebar, cards and popovers. */
interface Grounds {
  bg: RGBA;
  sidebar: RGBA;
  surface: RGBA;
  raised: RGBA;
}

/**
 * The accent's tokens over a variant's surfaces. A theme's own accent comes with its text color
 * and is kept as is; a custom pick (`onAccent` null) is first fitted to the surfaces.
 */
function accentTokens(accent: RGBA, onAccent: RGBA | null, g: Grounds, dark: boolean) {
  const all = [g.bg, g.sidebar, g.surface, g.raised];
  const brand = onAccent ? accent : legible(accent, all, CONTRAST.ui, dark);
  const tint = mix(g.surface, brand, dark ? 0.14 : 0.08);
  const tintStrong = mix(g.bg, brand, dark ? 0.2 : 0.15);
  const brandText = legible(brand, [...all, tint, tintStrong], CONTRAST.readable, dark);
  // Buttons are filled with the accent; your messages, in dark, with a deeper one under white.
  const onBrand = onAccent ?? textOn(brand);
  const out = dark ? legible(brand, [WHITE], CONTRAST.readable, false) : brand;
  const outFg = dark ? WHITE : onBrand;
  return { brand, brandText, tint, tintStrong, onBrand, out, outFg };
}

/**
 * The OKLCH hue band each status stays in, so failed reads red, needs amber, done green and
 * running blue in every palette, at least 30 degrees from its neighbors.
 */
export const STATUS_HUES = {
  failed: [5, 30],
  needs: [60, 85],
  done: [130, 160],
  running: [220, 300],
} as const satisfies Record<string, readonly [number, number]>;

/** `color` with its OKLCH hue moved into `[lo, hi]`, lightness and chroma kept. */
function inBand(color: RGBA, [lo, hi]: readonly [number, number]): RGBA {
  const [l, c, h] = toOklch(color);
  if (h >= lo && h <= hi) return color;
  const near = (x: number) => Math.min(Math.abs(h - x), 360 - Math.abs(h - x));
  return fromOklch(l, c, near(lo) <= near(hi) ? lo : hi);
}

/** A status color and its pill background, the color fitted to read on the pill and the surfaces. */
function statusPair(own: RGBA, g: Grounds, dark: boolean, hues?: readonly [number, number]): [RGBA, RGBA] {
  const base = hues ? inBand(own, hues) : own;
  const bg = mix(g.surface, base, dark ? 0.17 : 0.11);
  return [legible(base, [bg, g.bg, g.sidebar, g.surface, g.raised], CONTRAST.readable, dark), bg];
}

/**
 * Needs-you's color for a palette whose accent is `accent`: its own unless that's too like the
 * accent, then orange or yellow, whichever is further from it, stepped lighter (dark) or darker.
 */
export function needsApart(own: RGBA, accent: RGBA, dark: boolean): RGBA {
  if (distance(own, accent) > NEEDS_DISTANCE) return own;
  const options = dark ? [rgb(0xff9f0a), rgb(0xf5d04c)] : [rgb(0xc77700), rgb(0x9a7300)];
  const best = options.reduce((a, b) => (distance(b, accent) > distance(a, accent) ? b : a));
  const [h, s, l] = toHsl(best);
  for (let step = 0; step <= 20; step++) {
    const t = step / 20;
    const c = step === 0 ? best : fromHsl(h, s, dark ? l + (1 - l) * t : l * (1 - t));
    if (distance(c, accent) > NEEDS_DISTANCE) return c;
  }
  return best;
}

function css(map: Record<TokenName, RGBA>): Tokens {
  return Object.fromEntries(TOKEN_NAMES.map((k) => [k, toCss(map[k])])) as Tokens;
}

function derive(base: Base, dark: boolean, custom: RGBA | null): Tokens {
  const c = (hex: number) => rgb(hex);
  const text = c(base.text);
  const side = c(base.side);
  const sheet = c(base.sheet);
  // The portal lays cards on a tinted page: in light the page takes the palette's sidebar color
  // and the sidebar a shade darker; in dark the page is its main color and cards its sheet.
  const g: Grounds = {
    bg: dark ? c(base.main) : side,
    sidebar: dark ? side : mix(side, text, 0.03),
    surface: sheet,
    // Popovers lift off cards; where a palette's two are one color, halfway to its selection color.
    raised: dark ? (base.raised === base.sheet ? mix(c(base.raised), c(base.raised2), 0.5) : c(base.raised)) : sheet,
  };
  const all = [g.bg, g.sidebar, g.surface, g.raised];
  const hover = withAlpha(text, dark ? 0.06 : 0.05);
  const lineColor = c(base.lines?.color ?? base.text);
  const [lineA, strongA] = base.lines?.alpha ?? (dark ? [0.075, 0.16] : [0.09, 0.19]);

  const own = c(base.accent);
  const a = accentTokens(custom ?? own, custom ? null : c(base.onAccent), g, dark);
  const muted = legible(c(base.text2), [...all, ...all.map((s) => over(hover, s)), a.tint, a.tintStrong], CONTRAST.readable, dark);

  const defaults = DEFAULT_TOKENS[dark ? "dark" : "light"];
  const amber = custom ? needsApart(c(base.amber), a.brand, dark) : c(base.amber);
  const [needs, needsBg] = statusPair(amber, g, dark, STATUS_HUES.needs);
  const [failed, failedBg] = statusPair(c(base.red), g, dark, STATUS_HUES.failed);
  const [running, runningBg] = statusPair(base.blue === undefined ? must(defaults.running) : c(base.blue), g, dark, STATUS_HUES.running);
  const [done, doneBg] = statusPair(c(base.green), g, dark, STATUS_HUES.done);
  const [schedule, scheduleBg] = statusPair(must(defaults["src-schedule"]), g, dark);
  const [slack, slackBg] = statusPair(must(defaults["src-slack"]), g, dark);

  return css({
    ...g,
    hover,
    line: withAlpha(lineColor, lineA),
    "line-strong": withAlpha(lineColor, strongA),
    text,
    "text-2": mix(text, muted, 0.55),
    "text-3": muted,
    brand: a.brand,
    "brand-strong": a.brand,
    "brand-text": a.brandText,
    "brand-line": withAlpha(a.brand, 0.35),
    "on-brand": a.onBrand,
    tint: a.tint,
    "tint-strong": a.tintStrong,
    out: a.out,
    "out-fg": a.outFg,
    needs,
    "needs-bg": needsBg,
    failed,
    "failed-bg": failedBg,
    running,
    "running-bg": runningBg,
    done,
    "done-bg": doneBg,
    "src-schedule": schedule,
    "src-schedule-bg": scheduleBg,
    "src-slack": slack,
    "src-slack-bg": slackBg,
  });
}

/** Strandly's own tokens with a custom accent: the accent's tokens change, the rest stay. */
function defaultWithAccent(dark: boolean, accent: RGBA): Tokens {
  const t = DEFAULT_TOKENS[dark ? "dark" : "light"];
  const g: Grounds = { bg: must(t.bg), sidebar: must(t.sidebar), surface: must(t.surface), raised: must(t.raised) };
  const a = accentTokens(accent, null, g, dark);
  // Muted text keeps its contrast on the new tints; a Needs-you color too like the accent moves.
  const fitted = (name: TokenName) => toCss(legible(must(t[name]), [a.tint, a.tintStrong], CONTRAST.readable, dark));
  const needs = needsApart(must(t.needs), a.brand, dark);
  const needsCss =
    toHex(needs) === toHex(must(t.needs))
      ? t.needs
      : toCss(legible(needs, [must(t["needs-bg"]), g.bg, g.sidebar, g.surface, g.raised], CONTRAST.readable, dark));
  return {
    ...t,
    "text-2": fitted("text-2"),
    "text-3": fitted("text-3"),
    brand: toCss(a.brand),
    "brand-strong": toCss(a.brand),
    "brand-text": toCss(a.brandText),
    "brand-line": toCss(withAlpha(a.brand, 0.35)),
    "on-brand": toCss(a.onBrand),
    tint: toCss(a.tint),
    "tint-strong": toCss(a.tintStrong),
    out: toCss(a.out),
    "out-fg": toCss(a.outFg),
    needs: needsCss,
  };
}

const cache = new Map<string, Tokens>();

/**
 * Every token for `themeId` in light or dark, with `accent` (`#rrggbb`) in place of the theme's
 * own when given. Strandly without an accent is exactly tokens.css.
 */
export function themeTokens(themeId: string, dark: boolean, accent?: string | null): Tokens {
  const key = `${themeId}|${dark}|${accent ?? ""}`;
  const hit = cache.get(key);
  if (hit) return hit;
  const t = theme(themeId);
  const custom = accent ? parseColor(accent) : null;
  const base = dark ? t.dark : t.light;
  const tokens = base
    ? derive(base, dark, custom)
    : custom
      ? defaultWithAccent(dark, custom)
      : DEFAULT_TOKENS[dark ? "dark" : "light"];
  cache.set(key, tokens);
  return tokens;
}

/** The theme's own accent, as `#rrggbb`, for the color well. */
export function ownAccent(themeId: string, dark: boolean): string {
  return toHex(must(themeTokens(themeId, dark).brand));
}

/** Which variants change `accent` to keep it legible: what Settings notes under the control. */
export function adjustsAccent(themeId: string, accent: string): { dark: boolean; light: boolean } {
  const picked = parseColor(accent);
  if (!picked) return { dark: false, light: false };
  const moved = (dark: boolean) => toHex(must(themeTokens(themeId, dark, accent).brand)) !== toHex(picked);
  return { dark: moved(true), light: moved(false) };
}
