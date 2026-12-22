/**
 * Settings > Appearance's text sizes: one size and line height for chat text (messages and the
 * composer), one pair for code (code blocks, diffs, tool output). The standard values are today's
 * look and set no token; others become `--ui-chat-size`, `--ui-chat-leading`, `--ui-chat-scale`,
 * `--ui-code-size` and `--ui-code-leading` (tokens.css documents them).
 */

export interface TextSizes {
  /** Chat text in px on a wide screen. */
  chat: number;
  chatLeading: number;
  /** Code in px. */
  code: number;
  codeLeading: number;
}

export const STANDARD_SIZES: TextSizes = { chat: 15, chatLeading: 1.65, code: 12.5, codeLeading: 1.5 };

/** Each control's range and step. */
export const SIZE_RANGES: Record<keyof TextSizes, { min: number; max: number; step: number }> = {
  chat: { min: 12, max: 22, step: 1 },
  chatLeading: { min: 1.3, max: 1.9, step: 0.05 },
  code: { min: 10, max: 18, step: 0.5 },
  codeLeading: { min: 1.3, max: 1.9, step: 0.05 },
};

/** `value` inside its range, on a step; anything not a finite number is the standard value. */
export function fitSize(key: keyof TextSizes, value: unknown): number {
  const { min, max, step } = SIZE_RANGES[key];
  if (typeof value !== "number" || !Number.isFinite(value)) return STANDARD_SIZES[key];
  const stepped = min + Math.round((value - min) / step) * step;
  // Two decimals, so 1.3 + 7 × 0.05 is 1.65 and not 1.6500000000000001.
  return Math.round(Math.min(max, Math.max(min, stepped)) * 100) / 100;
}

export function fitSizes(raw: Partial<Record<keyof TextSizes, unknown>> | null | undefined): TextSizes {
  const r = raw ?? {};
  return {
    chat: fitSize("chat", r.chat),
    chatLeading: fitSize("chatLeading", r.chatLeading),
    code: fitSize("code", r.code),
    codeLeading: fitSize("codeLeading", r.codeLeading),
  };
}

export const chatIsStandard = (s: TextSizes) => s.chat === STANDARD_SIZES.chat && s.chatLeading === STANDARD_SIZES.chatLeading;
export const codeIsStandard = (s: TextSizes) => s.code === STANDARD_SIZES.code && s.codeLeading === STANDARD_SIZES.codeLeading;

/** The size tokens for `s`; an empty map at the standard values (tokens.css holds those). */
export function sizeTokens(s: TextSizes): Record<string, string> {
  const out: Record<string, string> = {};
  if (s.chat !== STANDARD_SIZES.chat) {
    out["--ui-chat-size"] = `${s.chat}px`;
    out["--ui-chat-scale"] = String(Math.round((s.chat / STANDARD_SIZES.chat) * 10000) / 10000);
  }
  if (s.chatLeading !== STANDARD_SIZES.chatLeading) out["--ui-chat-leading"] = String(s.chatLeading);
  if (s.code !== STANDARD_SIZES.code) out["--ui-code-size"] = `${s.code}px`;
  if (s.codeLeading !== STANDARD_SIZES.codeLeading) out["--ui-code-leading"] = String(s.codeLeading);
  return out;
}

export const SIZE_TOKEN_NAMES = ["--ui-chat-size", "--ui-chat-scale", "--ui-chat-leading", "--ui-code-size", "--ui-code-leading"] as const;

/** "15 px", "12.5 px". */
export function px(value: number): string {
  return `${Number.isInteger(value) ? value : value.toFixed(1)} px`;
}

/** "1.65", "1.5". */
export function multiple(value: number): string {
  return String(Math.round(value * 100) / 100);
}
