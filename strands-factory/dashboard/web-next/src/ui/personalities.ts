/**
 * Preset personalities the portal offers. The id travels with a chat message as `personality`;
 * the runtime owns the voice text, so this table only names and colors the choices.
 * Mirrors the runtime's preset ids (harness `core/personalities.py`).
 */
export type PersonalityId = "strandly" | "terse" | "chill" | "hype";

export interface Personality {
  id: PersonalityId;
  name: string;
  /** One line under the name in the picker. */
  description: string;
  /** The frog's body color. */
  color: string;
}

export const PERSONALITIES: readonly Personality[] = [
  { id: "strandly", name: "Strandly", description: "Your team's default voice", color: "#77c482" },
  { id: "terse", name: "Terse", description: "Pragmatic, concise, serious", color: "#777777" },
  { id: "chill", name: "Chill", description: "lowercase, a few emoji, a casual teammate", color: "#6fb7a7" },
  { id: "hype", name: "Hype", description: "Upbeat and encouraging", color: "#de7740" },
];

export const DEFAULT_PERSONALITY: PersonalityId = "strandly";

export function personality(id: string | null | undefined): Personality {
  return PERSONALITIES.find((p) => p.id === id) ?? PERSONALITIES[0];
}

/** The id to send with a turn: none for the default voice. */
export function personalityForTurn(id: PersonalityId): string | undefined {
  return id === DEFAULT_PERSONALITY ? undefined : id;
}
