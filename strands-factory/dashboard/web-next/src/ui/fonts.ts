/**
 * The interface and code fonts Settings offers: the system's, the two bundled with the portal
 * (Lato and Maple Mono, under the SIL Open Font License, files and licenses in `ui/fonts/`), or
 * any family installed on the device. A choice is stored as its id, or `family:` and a name.
 */

/** The system stacks tokens.css starts with; every choice falls back to them. */
export const SYSTEM_UI = '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", "Segoe UI", system-ui, sans-serif';
export const SYSTEM_MONO = 'ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, monospace';

export type FontKind = "interface" | "code";

export interface FontOption {
  id: string;
  label: string;
  /** The family to put first; none for the system's own. */
  family?: string;
  /** Offered only where the family is installed (it isn't bundled) and isn't what System shows. */
  installedOnly?: boolean;
}

export const FONT_OPTIONS: Record<FontKind, readonly FontOption[]> = {
  interface: [
    { id: "system", label: "System" },
    { id: "lato", label: "Lato", family: "Lato" },
    { id: "maple", label: "Maple Mono", family: "Maple Mono" },
  ],
  code: [
    { id: "maple", label: "Maple Mono", family: "Maple Mono" },
    { id: "system", label: "System" },
    { id: "menlo", label: "Menlo", family: "Menlo", installedOnly: true },
  ],
};

export const DEFAULT_FONT: Record<FontKind, string> = { interface: "system", code: "system" };
const FAMILY_PREFIX = "family:";

/** A family name safe to quote in CSS: no quotes, backslashes or punctuation that ends a value. */
export function cleanFamily(name: string): string {
  return name.replace(/["'\\;{}<>()]/g, "").replace(/\s+/g, " ").trim().slice(0, 64);
}

export function familyChoice(name: string, kind: FontKind): string {
  const clean = cleanFamily(name);
  const quick = FONT_OPTIONS[kind].find((o) => o.family && o.family.toLowerCase() === clean.toLowerCase());
  return quick ? quick.id : `${FAMILY_PREFIX}${clean}`;
}

/** The installed family a choice names, if it names one. */
export function familyOf(choice: string): string | null {
  if (!choice.startsWith(FAMILY_PREFIX)) return null;
  return cleanFamily(choice.slice(FAMILY_PREFIX.length)) || null;
}

/** A stored choice if it's valid for `kind`, else the default. */
export function parseFontChoice(raw: unknown, kind: FontKind): string {
  if (typeof raw !== "string") return DEFAULT_FONT[kind];
  if (FONT_OPTIONS[kind].some((o) => o.id === raw)) return raw;
  const family = familyOf(raw);
  return family ? `${FAMILY_PREFIX}${family}` : DEFAULT_FONT[kind];
}

export function fontLabel(choice: string, kind: FontKind): string {
  return familyOf(choice) ?? FONT_OPTIONS[kind].find((o) => o.id === choice)?.label ?? "System";
}

/** The CSS `font-family` value for a choice, or null for the system stack. */
export function fontStack(choice: string, kind: FontKind): string | null {
  const system = kind === "interface" ? SYSTEM_UI : SYSTEM_MONO;
  const family = familyOf(choice) ?? FONT_OPTIONS[kind].find((o) => o.id === choice)?.family;
  return family ? `"${family}", ${system}` : null;
}

let probe: CanvasRenderingContext2D | null | undefined;
const SAMPLE = "mmmmmmmmmlli1WQ@#";

function measure(font: string): number | null {
  if (typeof document === "undefined") return null;
  if (probe === undefined) probe = document.createElement("canvas").getContext("2d");
  if (!probe) return null;
  probe.font = `72px ${font}`;
  return probe.measureText(SAMPLE).width;
}

/**
 * Whether `family` is installed on this device: text set in it measures differently from text in
 * every generic fallback. Bundled families count once their files have loaded.
 */
export function isInstalled(family: string): boolean {
  const clean = cleanFamily(family);
  if (!clean) return false;
  return ["monospace", "sans-serif", "serif"].some((base) => {
    const plain = measure(base);
    return plain === null || measure(`"${clean}", ${base}`) !== plain;
  });
}

/** Whether an installed-only option would show something System doesn't already. */
export function differsFromSystem(family: string, kind: FontKind): boolean {
  const system = kind === "interface" ? SYSTEM_UI : SYSTEM_MONO;
  return isInstalled(family) && measure(`"${cleanFamily(family)}", ${system}`) !== measure(system);
}

/** Whether the browser can list the installed families (`queryLocalFonts`, in Chromium). */
export function canListFonts(): boolean {
  return typeof window !== "undefined" && "queryLocalFonts" in window;
}

export async function listInstalledFamilies(): Promise<string[]> {
  const query = (window as unknown as { queryLocalFonts?: () => Promise<{ family: string }[]> }).queryLocalFonts;
  if (!query) return [];
  const fonts = await query();
  return [...new Set(fonts.map((f) => f.family))].sort((a, b) => a.localeCompare(b));
}
