/**
 * The `update_artifact` tool's call and result — PURE (no React). Input `{title, html, summary,
 * actions?, progress?, step?}`; the result text names the stored version ("Artifact updated to v12: …").
 */
import { int, parseToolObject, str } from "./parse";

export interface ArtifactCall {
  title: string;
  /** Empty when the transcript clipped the input before it. */
  summary: string;
  progress: { done: number; total: number } | null;
}

export function parseArtifactCall(input: string | undefined): ArtifactCall | null {
  const parsed = parseToolObject(input);
  if (!parsed) return null;
  const { obj } = parsed;
  const title = str(obj.title).trim();
  if (!title) return null;
  const raw = obj.progress && typeof obj.progress === "object" ? (obj.progress as Record<string, unknown>) : null;
  const done = int(raw?.done);
  const total = int(raw?.total);
  return {
    title,
    summary: str(obj.summary).trim(),
    progress: done !== undefined && total !== undefined && total > 0 ? { done, total } : null,
  };
}

/** The version a successful call stored, from its result text. */
export function artifactResultVersion(text: string | undefined): number | null {
  const m = /^Artifact updated to v(\d+)\b/.exec(text ?? "");
  return m ? Number(m[1]) : null;
}

/** "Updated the artifact · Step 6 failed: out of disk · 5 of 9". */
export function previewArtifact(call: ArtifactCall): string {
  const parts = ["Updated the artifact"];
  if (call.summary) parts.push(call.summary);
  if (call.progress) parts.push(`${call.progress.done} of ${call.progress.total}`);
  return parts.join(" · ");
}
