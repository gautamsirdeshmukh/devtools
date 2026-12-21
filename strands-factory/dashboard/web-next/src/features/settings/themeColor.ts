/** Keeps the browser's theme color on the page background when the in-app scheme differs from the system's. */
import { useEffect } from "react";
import { useColorScheme } from "../../lib/colorScheme";

/**
 * Points every `theme-color` meta at `--ui-bg` for the scheme in use. The metas in index.html
 * follow the system through media queries; this covers an explicit Light or Dark choice.
 */
export function useThemeColorSync(): void {
  const { resolved: scheme } = useColorScheme();
  useEffect(() => {
    // The scheme attribute changes in the same tick; read the token a frame later.
    const id = requestAnimationFrame(() => {
      const bg = getComputedStyle(document.documentElement).getPropertyValue("--ui-bg").trim();
      if (!bg) return;
      document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]').forEach((meta) => {
        meta.content = bg;
      });
    });
    return () => cancelAnimationFrame(id);
  }, [scheme]);
}
