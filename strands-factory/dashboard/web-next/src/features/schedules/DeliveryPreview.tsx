/**
 * What a run's result looks like where it arrives: a Slack DM from Strandly, or a comment on the
 * GitHub thread. The body is the latest run's result when there is one, else grey lines.
 */
import { IconClock } from "@tabler/icons-react";
import { Markdown } from "../../components/Markdown";
import { Frog } from "../../ui";
import classes from "./form.module.css";

function Body({ text }: { text: string | null }) {
  if (text) {
    return (
      <div className={classes.dmText}>
        <Markdown text={text} />
      </div>
    );
  }
  return (
    <div className={classes.dmGhost} aria-label="The run's result">
      <i style={{ width: "92%" }} />
      <i style={{ width: "76%" }} />
      <i style={{ width: "84%" }} />
    </div>
  );
}

/** Link-looking words in the footer: the preview is a picture, so they do nothing here. */
const Fake = ({ children }: { children: string }) => <span className={classes.dmLink}>{children}</span>;

export function DeliveryPreview({
  kind,
  name,
  body,
  time,
  by,
}: {
  kind: "slack" | "github";
  name: string;
  /** The result as markdown, or null for grey lines. */
  body: string | null;
  /** When it arrives, as the viewer reads a clock ("9:03 AM"); empty leaves it out. */
  time: string;
  by: string;
}) {
  if (kind === "github") {
    return (
      <div className={classes.gh} role="figure" aria-label={`Preview of the GitHub comment: ${name}`}>
        <div className={classes.ghHead}>
          <Frog size={18} />
          <b>Strandly</b>
          <span>commented{time ? ` · ${time}` : ""}</span>
        </div>
        <div className={classes.ghBody}>
          <div className={classes.dmTitle}>{name}</div>
          <Body text={body} />
          <div className={classes.dmFoot}>
            <IconClock size={13} stroke={1.8} aria-hidden />
            <span>
              Scheduled by {by} in Strandly · <Fake>Open the run</Fake>
            </span>
          </div>
        </div>
      </div>
    );
  }
  return (
    <div className={classes.dm} role="figure" aria-label={`Preview of the Slack message: ${name}`}>
      <span className={classes.dmAvatar}>
        <Frog size={22} />
      </span>
      <div className={classes.dmMain}>
        <div className={classes.dmMeta}>
          <b>Strandly</b>
          <span className={classes.dmApp}>APP</span>
          {time ? <span className={classes.dmTime}>{time}</span> : null}
        </div>
        <div className={classes.dmTitle}>{name}</div>
        <Body text={body} />
        <div className={classes.dmFoot}>
          <IconClock size={13} stroke={1.8} aria-hidden />
          <span>
            Scheduled by {by} · <Fake>Open the run</Fake> · <Fake>Stop these messages</Fake>
          </span>
        </div>
      </div>
    </div>
  );
}
