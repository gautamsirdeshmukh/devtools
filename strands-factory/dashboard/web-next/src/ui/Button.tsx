/**
 * Buttons for the rebuilt portal, on React Aria's `Button` (keyboard, press and focus handling).
 * `primary` is the one main action in a group, `secondary` an outlined alternative, `ghost` a quiet
 * text action, `chip` a suggested reply.
 */
import type { ReactNode } from "react";
import { Button as AriaButton, type ButtonProps as AriaButtonProps } from "react-aria-components";
import classes from "./ui.module.css";

export interface ButtonProps extends Omit<AriaButtonProps, "className" | "children"> {
  variant?: "primary" | "secondary" | "ghost" | "chip";
  size?: "sm" | "md";
  icon?: ReactNode;
  className?: string;
  children?: ReactNode;
}

export function Button({ variant = "secondary", size = "md", icon, className, children, ...rest }: ButtonProps) {
  return (
    <AriaButton {...rest} className={[classes.btn, classes[variant], classes[size], className].filter(Boolean).join(" ")}>
      {icon}
      {children}
    </AriaButton>
  );
}

export interface IconButtonProps extends Omit<AriaButtonProps, "className" | "children"> {
  /** Accessible name; icon buttons have no visible text. */
  label: string;
  children: ReactNode;
  className?: string;
}

export function IconButton({ label, children, className, ...rest }: IconButtonProps) {
  return (
    <AriaButton {...rest} aria-label={label} className={[classes.iconBtn, className].filter(Boolean).join(" ")}>
      {children}
    </AriaButton>
  );
}
