/**
 * The sun/moon button: one press flips light and dark (from System, to the opposite of what
 * shows). The icon is what you'll get: a sun in dark mode, a moon in light. Pressing and holding
 * goes back to following the system, as does Settings > Appearance > Mode.
 */
import { useEffect, useId, useRef } from "react";
import { IconMoon, IconSun } from "@tabler/icons-react";
import { Button, Tooltip, TooltipTrigger } from "react-aria-components";
import { setColorScheme, toggleColorScheme, useColorScheme } from "../lib/colorScheme";
import { showToast } from "./Toast";
import classes from "./ThemeToggle.module.css";

const HOLD_MS = 600;

/**
 * `place="sidebar"` sits in the sidebar footer; `place="header"` is a 44 px target for a page
 * header that shows only on phones, which have no sidebar.
 */
export function ThemeToggle({ place = "sidebar" }: { place?: "sidebar" | "header" }) {
  const { colorScheme, resolved } = useColorScheme();
  const hintId = useId();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const held = useRef(false);
  const dark = resolved === "dark";
  const label = dark ? "Switch to light mode" : "Switch to dark mode";
  const hint = colorScheme === "auto" ? "Following the system" : "Hold to follow the system";

  const cancel = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => cancel, []);

  return (
    <TooltipTrigger delay={600} closeDelay={0}>
      <Button
        aria-label={label}
        aria-describedby={hintId}
        className={`${classes.toggle} ${place === "header" ? classes.header : ""}`}
        onPressStart={() => {
          held.current = false;
          cancel();
          timer.current = setTimeout(() => {
            held.current = true;
            setColorScheme("auto");
            showToast({ id: "color-scheme", message: "Following your device's light or dark setting.", timeout: 3000 });
          }, HOLD_MS);
        }}
        onPressEnd={cancel}
        onPress={() => {
          if (held.current) held.current = false;
          else toggleColorScheme();
        }}
      >
        {dark ? <IconSun size={place === "header" ? 21 : 18} stroke={1.7} aria-hidden /> : <IconMoon size={place === "header" ? 20 : 17} stroke={1.7} aria-hidden />}
        <span id={hintId} className={classes.hidden}>
          {colorScheme === "auto" ? "Now following the system." : "Press and hold to follow the system."}
        </span>
      </Button>
      <Tooltip className={classes.tooltip} placement={place === "header" ? "bottom" : "top"} offset={8}>
        <span>{label}</span>
        <small>{hint}</small>
      </Tooltip>
    </TooltipTrigger>
  );
}
