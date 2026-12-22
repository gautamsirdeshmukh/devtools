/**
 * The portal's look on this device: light, dark or the system's choice, plus Settings >
 * Appearance's theme, accent, fonts and text sizes. Choices persist in localStorage. The resolved
 * scheme is written to `<html data-color-scheme>` (the tokens key on it) and to `color-scheme`;
 * the rest goes on `<html>` as `--ui-*` values over tokens.css. Apply it before the first render
 * (`initColorScheme`) so the page never flashes another look.
 */
import { useSyncExternalStore } from "react";
import { parseHex, toHex } from "../ui/color";
import { DEFAULT_FONT, fontStack, parseFontChoice } from "../ui/fonts";
import { DEFAULT_THEME, DEFAULT_TOKENS, THEMES, TOKEN_NAMES, themeTokens } from "../ui/palettes";
import { SIZE_TOKEN_NAMES, STANDARD_SIZES, fitSizes, sizeTokens, type TextSizes } from "../ui/textSizes";

export type ColorScheme = "light" | "dark" | "auto";
export type ResolvedScheme = "light" | "dark";

export interface Look {
  /** A theme id from ui/palettes.ts. */
  theme: string;
  /** `#rrggbb` in place of the theme's accent, or null for the theme's own. */
  accent: string | null;
  interfaceFont: string;
  codeFont: string;
  sizes: TextSizes;
}

export const DEFAULT_LOOK: Look = {
  theme: DEFAULT_THEME,
  accent: null,
  interfaceFont: DEFAULT_FONT.interface,
  codeFont: DEFAULT_FONT.code,
  sizes: STANDARD_SIZES,
};

// The key earlier portal builds stored the scheme under, so a saved choice survives the update.
const STORAGE_KEY = "mantine-color-scheme-value";
const LOOK_KEY = "strandly.look";
const listeners = new Set<() => void>();

function readChoice(): ColorScheme {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    return v === "light" || v === "dark" || v === "auto" ? v : "auto";
  } catch {
    return "auto";
  }
}

/** A stored look, every field checked; anything missing or invalid is the default. */
export function parseLook(raw: string | null): Look {
  let v: Record<string, unknown> = {};
  try {
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) v = parsed as Record<string, unknown>;
  } catch {
    // A corrupt value reads as the default look.
  }
  const accent = typeof v.accent === "string" ? parseHex(v.accent) : null;
  const sizes = v.sizes && typeof v.sizes === "object" ? (v.sizes as Partial<Record<keyof TextSizes, unknown>>) : null;
  return {
    theme: typeof v.theme === "string" && THEMES.some((t) => t.id === v.theme) ? v.theme : DEFAULT_THEME,
    accent: accent ? toHex(accent) : null,
    interfaceFont: parseFontChoice(v.interfaceFont, "interface"),
    codeFont: parseFontChoice(v.codeFont, "code"),
    sizes: fitSizes(sizes),
  };
}

function readLook(): Look {
  try {
    return parseLook(localStorage.getItem(LOOK_KEY));
  } catch {
    return DEFAULT_LOOK;
  }
}

function systemScheme(): ResolvedScheme {
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

let choice: ColorScheme = typeof window === "undefined" ? "auto" : readChoice();
let look: Look = typeof window === "undefined" ? DEFAULT_LOOK : readLook();

export function resolveScheme(c: ColorScheme, system: ResolvedScheme): ResolvedScheme {
  return c === "auto" ? system : c;
}

/** The `--ui-*` values to set on `<html>` for a look; tokens.css covers whatever is absent. */
export function lookProperties(l: Look, scheme: ResolvedScheme): Record<string, string> {
  const out: Record<string, string> = {};
  if (l.theme !== DEFAULT_THEME || l.accent) {
    const tokens = themeTokens(l.theme, scheme === "dark", l.accent);
    for (const name of TOKEN_NAMES) out[`--ui-${name}`] = tokens[name];
  }
  const ui = fontStack(l.interfaceFont, "interface");
  const mono = fontStack(l.codeFont, "code");
  if (ui) out["--ui-font"] = ui;
  if (mono) out["--ui-mono"] = mono;
  return { ...out, ...sizeTokens(l.sizes) };
}

const LOOK_PROPERTIES = [...TOKEN_NAMES.map((n) => `--ui-${n}`), "--ui-font", "--ui-mono", ...SIZE_TOKEN_NAMES];

function apply(): void {
  if (typeof document === "undefined") return;
  const resolved = resolveScheme(choice, systemScheme());
  const root = document.documentElement;
  root.dataset.colorScheme = resolved;
  root.style.colorScheme = resolved;
  const props = lookProperties(look, resolved);
  for (const name of LOOK_PROPERTIES) {
    if (props[name]) root.style.setProperty(name, props[name]);
    else root.style.removeProperty(name);
  }
  // The browser chrome (theme-color) follows the page color of the theme in use.
  const bg = props["--ui-bg"] ?? DEFAULT_TOKENS[resolved].bg;
  document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]').forEach((meta) => {
    meta.content = bg;
  });
}

function notify(): void {
  apply();
  listeners.forEach((l) => l());
}

/**
 * Runs `change` while the old look dissolves into the new one (a view transition), or at once
 * where the browser has none, motion is reduced, or the tab is hidden.
 */
function crossfade(change: () => void): void {
  const doc = typeof document === "undefined" ? null : (document as Document & { startViewTransition?: (cb: () => void) => unknown });
  const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (!doc?.startViewTransition || still || doc.visibilityState !== "visible") {
    change();
    return;
  }
  doc.startViewTransition(change);
}

/** Write the current look to the document and follow the system while the choice is "auto". */
export function initColorScheme(): void {
  apply();
  if (typeof matchMedia === "function") {
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
      if (choice === "auto") notify();
    });
  }
  window.addEventListener("storage", (e) => {
    if (e.key === STORAGE_KEY) choice = readChoice();
    else if (e.key === LOOK_KEY) look = readLook();
    else return;
    notify();
  });
}

function save(key: string, value: string | null): void {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: the choice holds for this tab only.
  }
}

export function setColorScheme(next: ColorScheme): void {
  if (next === choice) return;
  const before = resolveScheme(choice, systemScheme());
  choice = next;
  save(STORAGE_KEY, next);
  if (resolveScheme(next, systemScheme()) === before) notify();
  else crossfade(notify);
}

/** Light to dark or back; from System, to the opposite of what shows. */
export function toggleColorScheme(): void {
  setColorScheme(resolveScheme(choice, systemScheme()) === "dark" ? "light" : "dark");
}

/**
 * Change part of the look. Theme and font changes crossfade; small steps (a color well's stream,
 * a stepper's clicks) pass `fade: false` and switch at once.
 */
export function setLook(patch: Partial<Look>, { fade = true }: { fade?: boolean } = {}): void {
  const next = parseLook(JSON.stringify({ ...look, ...patch }));
  const raw = JSON.stringify(next);
  if (raw === JSON.stringify(look)) return;
  look = next;
  save(LOOK_KEY, raw === JSON.stringify(DEFAULT_LOOK) ? null : raw);
  if (fade) crossfade(notify);
  else notify();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The saved choice and the scheme in use. */
export function useColorScheme(): { colorScheme: ColorScheme; resolved: ResolvedScheme; setColorScheme: (c: ColorScheme) => void } {
  const colorScheme = useSyncExternalStore(subscribe, () => choice, () => "auto" as ColorScheme);
  const resolved = useSyncExternalStore(
    subscribe,
    () => resolveScheme(choice, systemScheme()),
    () => "light" as ResolvedScheme,
  );
  return { colorScheme, resolved, setColorScheme };
}

/** The look in use: theme, accent, fonts and sizes. */
export function useLook(): Look {
  return useSyncExternalStore(subscribe, () => look, () => DEFAULT_LOOK);
}
