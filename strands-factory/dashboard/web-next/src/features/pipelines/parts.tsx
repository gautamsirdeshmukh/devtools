/** Small pieces the pipelines screens share: a titled section and a tinted banner. */
import type { ReactNode } from "react";
import type { Status } from "../../ui";
import classes from "./pipelines.module.css";

/** A titled block of a pipelines page. */
export function Section({ title, hint, children }: { title: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <section className={classes.section} aria-label={title}>
      <h2 className={classes.sectionTitle}>{title}</h2>
      {hint ? <p className={classes.hint}>{hint}</p> : null}
      {children}
    </section>
  );
}

/** A tinted block: a decision's result, or the packet's state. */
export function Banner({ tone, title, children }: { tone: Status; title: string; children?: ReactNode }) {
  const cls = tone === "none" || tone === "running" ? "" : classes[`banner_${tone}`];
  return (
    <div className={`${classes.banner} ${cls}`} role={tone === "failed" ? "alert" : "status"}>
      <div className={classes.bannerTitle}>{title}</div>
      {children}
    </div>
  );
}
