/**
 * sRGB color math for the theme palettes: parsing the CSS forms the tokens use (hex, rgb(a),
 * oklch), WCAG contrast, mixing, and moving a color's lightness until it reads on its surfaces.
 */

/** An sRGB color, channels 0 to 1, with alpha. */
export interface RGBA {
  r: number;
  g: number;
  b: number;
  a: number;
}

export function rgb(hex: number, a = 1): RGBA {
  return { r: ((hex >> 16) & 0xff) / 255, g: ((hex >> 8) & 0xff) / 255, b: (hex & 0xff) / 255, a };
}

export function withAlpha(c: RGBA, a: number): RGBA {
  return { ...c, a };
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

/** Gamma-encoded sRGB channel from a linear one, and back. */
const encode = (c: number) => (c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055);
const decode = (c: number) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));

/** `oklch(L C h)` to sRGB, clipped to the sRGB gamut. */
export function fromOklch(l: number, c: number, h: number, a = 1): RGBA {
  const rad = (h * Math.PI) / 180;
  const A = c * Math.cos(rad);
  const B = c * Math.sin(rad);
  const l_ = (l + 0.3963377774 * A + 0.2158037573 * B) ** 3;
  const m_ = (l - 0.1055613458 * A - 0.0638541728 * B) ** 3;
  const s_ = (l - 0.0894841775 * A - 1.291485548 * B) ** 3;
  return {
    r: clamp01(encode(4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_)),
    g: clamp01(encode(-1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_)),
    b: clamp01(encode(-0.0041960863 * l_ - 0.7034186147 * m_ + 1.707614701 * s_)),
    a,
  };
}

/** OKLab coordinates, for perceptual distance. */
export function oklab(c: RGBA): [number, number, number] {
  const [r, g, b] = [decode(c.r), decode(c.g), decode(c.b)];
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

/** OKLCH lightness, chroma and hue (degrees). */
export function toOklch(c: RGBA): [number, number, number] {
  const [l, a, b] = oklab(c);
  return [l, Math.hypot(a, b), ((Math.atan2(b, a) * 180) / Math.PI + 360) % 360];
}

/** The angle between two hues, in degrees (0 to 180). */
export function hueGap(x: number, y: number): number {
  const d = Math.abs(x - y) % 360;
  return d > 180 ? 360 - d : d;
}

/** How far apart two colors look (OKLab distance; about 0.02 is just noticeable). */
export function perceptualDistance(x: RGBA, y: RGBA): number {
  const [a, b] = [oklab(x), oklab(y)];
  return Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
}

/** Straight-line distance in sRGB (0 to about 1.73). */
export function distance(x: RGBA, y: RGBA): number {
  return Math.hypot(x.r - y.r, x.g - y.g, x.b - y.b);
}

const num = (s: string) => (s.endsWith("%") ? parseFloat(s) / 100 : parseFloat(s));

/** A color in the forms the tokens use: `#rgb`, `#rrggbb`, `rgb()`/`rgba()` and `oklch()`. */
export function parseColor(input: string): RGBA | null {
  const s = input.trim().toLowerCase();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/.exec(s);
  if (hex) {
    const h = hex[1].length === 3 ? hex[1].replace(/./g, (d) => d + d) : hex[1];
    return rgb(parseInt(h, 16));
  }
  const fn = /^(rgba?|oklch)\(([^)]*)\)$/.exec(s);
  if (!fn) return null;
  const parts = fn[2].split(/[\s,/]+/).filter(Boolean);
  if (parts.length < 3 || parts.length > 4 || parts.some((p) => Number.isNaN(parseFloat(p)))) return null;
  const alpha = parts[3] === undefined ? 1 : num(parts[3]);
  if (fn[1] === "oklch") return fromOklch(num(parts[0]), parseFloat(parts[1]), parseFloat(parts[2]), alpha);
  const channel = (p: string) => clamp01(p.endsWith("%") ? parseFloat(p) / 100 : parseFloat(p) / 255);
  return { r: channel(parts[0]), g: channel(parts[1]), b: channel(parts[2]), a: alpha };
}

/** `#rrggbb` (alpha dropped). */
export function toHex(c: RGBA): string {
  const h = (v: number) => Math.round(clamp01(v) * 255).toString(16).padStart(2, "0");
  return `#${h(c.r)}${h(c.g)}${h(c.b)}`;
}

/** `#rrggbb` when opaque, else `rgba()`. */
export function toCss(c: RGBA): string {
  if (c.a >= 1) return toHex(c);
  const ch = (v: number) => Math.round(clamp01(v) * 255);
  return `rgba(${ch(c.r)}, ${ch(c.g)}, ${ch(c.b)}, ${Math.round(c.a * 1000) / 1000})`;
}

/** `#rrggbb` or `rrggbb`; null for anything else. */
export function parseHex(input: string): RGBA | null {
  const m = /^#?([0-9a-f]{6})$/i.exec(input.trim());
  return m ? rgb(parseInt(m[1], 16)) : null;
}

/** `top` composited over an opaque `base`. */
export function over(top: RGBA, base: RGBA): RGBA {
  const a = top.a;
  return { r: top.r * a + base.r * (1 - a), g: top.g * a + base.g * (1 - a), b: top.b * a + base.b * (1 - a), a: 1 };
}

/** `t` of the way from `x` to `y`, in sRGB (CSS `color-mix(in srgb, …)`), opaque and on the hex grid. */
export function mix(x: RGBA, y: RGBA, t: number): RGBA {
  return quantize({ r: x.r + (y.r - x.r) * t, g: x.g + (y.g - x.g) * t, b: x.b + (y.b - x.b) * t, a: 1 });
}

/** WCAG relative luminance (alpha ignored). */
export function luminance(c: RGBA): number {
  return 0.2126 * decode(c.r) + 0.7152 * decode(c.g) + 0.0722 * decode(c.b);
}

/** WCAG contrast ratio between two opaque colors (1 to 21). */
export function contrast(x: RGBA, y: RGBA): number {
  const [a, b] = [luminance(x) + 0.05, luminance(y) + 0.05];
  return Math.max(a, b) / Math.min(a, b);
}

/** Hue (0 to 1), saturation and lightness. */
export function toHsl(c: RGBA): [number, number, number] {
  const hi = Math.max(c.r, c.g, c.b);
  const lo = Math.min(c.r, c.g, c.b);
  const l = (hi + lo) / 2;
  if (hi === lo) return [0, 0, l];
  const d = hi - lo;
  const s = l > 0.5 ? d / (2 - hi - lo) : d / (hi + lo);
  let h = hi === c.r ? (c.g - c.b) / d + (c.g < c.b ? 6 : 0) : hi === c.g ? (c.b - c.r) / d + 2 : (c.r - c.g) / d + 4;
  h /= 6;
  return [h, s, l];
}

export function fromHsl(h: number, s: number, l: number): RGBA {
  l = clamp01(l);
  s = clamp01(s);
  if (s === 0) return { r: l, g: l, b: l, a: 1 };
  const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
  const p = 2 * l - q;
  const ch = (t: number) => {
    t = t < 0 ? t + 1 : t > 1 ? t - 1 : t;
    if (t < 1 / 6) return p + (q - p) * 6 * t;
    if (t < 1 / 2) return q;
    if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
    return p;
  };
  return { r: ch(h + 1 / 3), g: ch(h), b: ch(h - 1 / 3), a: 1 };
}

/**
 * `color`, opaque, made lighter (`lighten`) or darker by the least that gives `minimum` contrast
 * against every surface. Hue and saturation are kept; a color that already reads comes back as is.
 */
export function legible(color: RGBA, surfaces: readonly RGBA[], minimum: number, lighten: boolean): RGBA {
  // Checked as `#rrggbb` holds it, so rounding never takes a color under the bar.
  const c = quantize(withAlpha(color, 1));
  const worst = (x: RGBA) => Math.min(...surfaces.map((s) => contrast(x, s)));
  if (worst(c) >= minimum) return c;
  const [h, s, l] = toHsl(c);
  const end = lighten ? 1 : 0;
  const at = (t: number) => quantize(fromHsl(h, s, l + (end - l) * t));
  // Contrast only grows on the way to white over dark surfaces (black over light ones), so the
  // smallest step that passes is found by halving.
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 30; i++) {
    const mid = (lo + hi) / 2;
    if (worst(at(mid)) >= minimum) hi = mid;
    else lo = mid;
  }
  return at(hi);
}

/** Text for a fill of `color`: white or a dark ink of its hue, whichever reads better. */
export function textOn(color: RGBA, minimum = 4.5): RGBA {
  const [h, s] = toHsl(color);
  const ink = fromHsl(h, Math.min(s, 0.6), 0.07);
  const white = rgb(0xffffff);
  const best = contrast(white, color) >= contrast(ink, color) ? white : ink;
  if (contrast(best, color) >= minimum) return best;
  return contrast(white, color) >= contrast(rgb(0), color) ? white : rgb(0);
}

/** The same color, rounded to what `#rrggbb` can hold. */
export function quantize(c: RGBA): RGBA {
  const q = (v: number) => Math.round(clamp01(v) * 255) / 255;
  return { r: q(c.r), g: q(c.g), b: q(c.b), a: c.a };
}
