/** The Settings sections, in the order the list shows them, and their paths (`/settings/<id>`). */
import { ROUTES } from "../../lib/links";

export type SectionId = "account" | "appearance" | "personalization";

/** Sections folded into another one; their paths and links open the section that holds them. */
const MOVED = new Map<string, SectionId>([
  ["github", "account"],
  ["advanced", "account"],
  ["context", "personalization"],
]);
type MovedId = "github" | "advanced" | "context";

export interface SectionInfo {
  id: SectionId;
  title: string;
  /** One line under the panel's title. */
  description: string;
}

export const SECTIONS: readonly SectionInfo[] = [
  { id: "account", title: "Account", description: "Your sign-in, your GitHub connection and where Strandly looks." },
  { id: "appearance", title: "Appearance", description: "How Strandly looks on this device." },
  { id: "personalization", title: "Personalization", description: "Tell Strandly about yourself. It reads this with every message you send." },
];

/** The section wide screens open at `/settings`. */
export const FIRST_SECTION: SectionId = SECTIONS[0].id;

/** `/settings`, or one section's panel. */
export function settingsPath(id?: SectionId | MovedId): string {
  return id ? `${ROUTES.settings}/${MOVED.get(id) ?? id}` : ROUTES.settings;
}

/**
 * The section a path under `/settings` names: "index" for `/settings` itself, null for anything
 * that isn't a section (the page sends those back to `/settings`).
 */
export function sectionFromPath(rest: string | undefined): SectionId | "index" | null {
  const id = (rest ?? "").replace(/^\/+|\/+$/g, "").toLowerCase();
  if (!id) return "index";
  return SECTIONS.find((s) => s.id === id)?.id ?? MOVED.get(id) ?? null;
}

export function sectionInfo(id: SectionId): SectionInfo {
  return SECTIONS.find((s) => s.id === id) ?? SECTIONS[0];
}
