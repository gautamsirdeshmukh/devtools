/** The Settings sections, in the order the list shows them, and their paths (`/settings/<id>`). */
import { ROUTES } from "../../lib/links";

export type SectionId = "github" | "appearance" | "account" | "context" | "advanced";

export interface SectionInfo {
  id: SectionId;
  title: string;
  /** One line under the panel's title. */
  description: string;
}

export const SECTIONS: readonly SectionInfo[] = [
  { id: "github", title: "GitHub", description: "Your GitHub account, for your pull requests, issues and checks." },
  { id: "appearance", title: "Appearance", description: "How Strandly looks on this device." },
  { id: "account", title: "Account", description: "Your sign-in to this portal." },
  { id: "context", title: "Strandly context", description: "Background about you that Strandly reads with every message you send." },
  { id: "advanced", title: "Advanced", description: "Who you are on GitHub, which organizations to search, and where data comes from." },
];

/** The section wide screens open at `/settings`. */
export const FIRST_SECTION: SectionId = SECTIONS[0].id;

/** `/settings`, or one section's panel. */
export function settingsPath(id?: SectionId): string {
  return id ? `${ROUTES.settings}/${id}` : ROUTES.settings;
}

/**
 * The section a path under `/settings` names: "index" for `/settings` itself, null for anything
 * that isn't a section (the page sends those back to `/settings`).
 */
export function sectionFromPath(rest: string | undefined): SectionId | "index" | null {
  const id = (rest ?? "").replace(/^\/+|\/+$/g, "").toLowerCase();
  if (!id) return "index";
  return SECTIONS.find((s) => s.id === id)?.id ?? null;
}

export function sectionInfo(id: SectionId): SectionInfo {
  return SECTIONS.find((s) => s.id === id) ?? SECTIONS[0];
}
