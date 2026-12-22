/**
 * Buttons for the rebuilt portal, on React Aria's `Button` (keyboard, press and focus handling).
 * `primary` is the one main action in a group, `secondary` an outlined alternative, `ghost` a quiet
 * text action, `chip` a suggested reply. `danger` colors any of them for a destructive action.
 * With `href` they render a React Aria `Link` that looks the same: in-app paths go through the
 * router (see App.tsx), and `http(s)` URLs open in a new tab.
 */
import type { ReactNode } from "react";
import {
  Button as AriaButton,
  Link as AriaLink,
  type ButtonProps as AriaButtonProps,
  type LinkProps as AriaLinkProps,
} from "react-aria-components";
import classes from "./ui.module.css";

type AsButton = Omit<AriaButtonProps, "className" | "children"> & { href?: undefined };
type AsLink = Omit<AriaLinkProps, "className" | "children"> & { href: string };

/** New tab for a URL off the portal; in-app paths stay in the tab. */
function linkTarget(props: AsLink): AsLink {
  if (!/^https?:\/\//i.test(props.href) || props.target) return props;
  return { ...props, target: "_blank", rel: props.rel ?? "noopener noreferrer" };
}

function Pressable({ className, children, ...rest }: (AsButton | AsLink) & { className: string; children: ReactNode }) {
  if (rest.href !== undefined) {
    return (
      <AriaLink {...linkTarget(rest)} className={className}>
        {children}
      </AriaLink>
    );
  }
  return (
    <AriaButton {...rest} className={className}>
      {children}
    </AriaButton>
  );
}

export type ButtonProps = (AsButton | AsLink) & {
  variant?: "primary" | "secondary" | "ghost" | "chip";
  /** A destructive action (delete, discard): red instead of the variant's own color. */
  danger?: boolean;
  size?: "sm" | "md";
  icon?: ReactNode;
  className?: string;
  children?: ReactNode;
};

export function Button({ variant = "secondary", danger, size = "md", icon, className, children, ...rest }: ButtonProps) {
  const cls = [classes.btn, classes[variant], danger ? classes.danger : "", classes[size], className].filter(Boolean).join(" ");
  return (
    <Pressable {...rest} className={cls}>
      {icon}
      {children}
    </Pressable>
  );
}

export type IconButtonProps = (AsButton | AsLink) & {
  /** Accessible name; icon buttons have no visible text. */
  label: string;
  children: ReactNode;
  className?: string;
};

export function IconButton({ label, children, className, ...rest }: IconButtonProps) {
  return (
    <Pressable {...rest} aria-label={label} className={[classes.iconBtn, className].filter(Boolean).join(" ")}>
      {children}
    </Pressable>
  );
}
