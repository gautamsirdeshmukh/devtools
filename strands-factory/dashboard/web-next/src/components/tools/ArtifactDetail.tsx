import type { ToolDetailProps } from "./registry";
import { artifactResultVersion, type ArtifactCall } from "./artifact";
import classes from "./tools.module.css";

/** The expanded `update_artifact` row: what the version says and which version it became. */
export function ArtifactDetail({ call, result }: ToolDetailProps<ArtifactCall>) {
  const version = artifactResultVersion(result?.text);
  const failed = result && result.status !== "success";
  return (
    <div className={classes.artifactCard}>
      <b>{call.title}</b>
      {call.summary ? <span>{call.summary}</span> : null}
      <small>
        {call.progress ? `Step ${call.progress.done} of ${call.progress.total}` : null}
        {call.progress && (version || failed) ? " · " : null}
        {version ? `v${version}` : failed ? `Not saved: ${result.text}` : null}
      </small>
    </div>
  );
}
