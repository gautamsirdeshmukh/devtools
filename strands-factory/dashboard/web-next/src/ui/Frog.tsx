/**
 * The pixel frog: a 21 by 21 cell sprite with one headroom row, drawn as hard-edged SVG cells.
 * The grid is the Strands Desktop frog ('#' is the ink outline, 'o' the body color).
 */
import { memo } from "react";

const GRID = [
  "...###......###......", "..#ooo#....#ooo#.....", ".#o##oo#..#o##oo#....", ".#o##oo#..#o##oo#....",
  ".#oooooo##oooooo#....", "..#oooooooooooooo#...", "..#oooo#oooooooooo#..", ".#oo###ooooooooooo#..",
  ".#ooooooooooooooooo#.", "#oooooooooooooooooo#.", "#oooooooooooo##ooooo#", "#ooooooooooo#ooooooo#",
  "#o#####oooo#oooooooo#", "##ooooo#ooo#oooooooo#", "#ooooooo#oo#oooooooo#", "#ooooooo#oo#oooooooo#",
  ".#oooooo#ooo#ooooooo#", "..##ooooo#ooo#ooooo#.", ".##o#ooooo###ooooo#..", "#oooo######oooooo#...",
  "#####.....#######....",
];
const INK = "#071c11";

/** Runs of same-character cells per row, so a frog is about 60 rects instead of 300. */
const RUNS: { x: number; y: number; w: number; ink: boolean }[] = (() => {
  const runs: { x: number; y: number; w: number; ink: boolean }[] = [];
  GRID.forEach((row, y) => {
    let x = 0;
    while (x < row.length) {
      const ch = row[x];
      if (ch === ".") {
        x++;
        continue;
      }
      let end = x;
      while (end < row.length && row[end] === ch) end++;
      runs.push({ x, y: y + 1, w: end - x, ink: ch === "#" });
      x = end;
    }
  });
  return runs;
})();

export interface FrogProps {
  /** Body color, `#rrggbb`. */
  color?: string;
  /** Width in CSS pixels; the height follows the sprite (22 rows for 21 columns). */
  size?: number;
  className?: string;
  /** Accessible name; omitted frogs are decorative. */
  label?: string;
}

export const Frog = memo(function Frog({ color = "#77c482", size = 24, className, label }: FrogProps) {
  return (
    <svg
      className={className}
      width={size}
      height={(size * 22) / 21}
      viewBox="0 0 21 22"
      shapeRendering="crispEdges"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      style={{ display: "block", flex: "none" }}
    >
      {RUNS.map((r, i) => (
        <rect key={i} x={r.x} y={r.y} width={r.w} height={1} fill={r.ink ? INK : color} />
      ))}
    </svg>
  );
});
