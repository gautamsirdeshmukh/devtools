/**
 * A task's live artifact: its version menu, when it was updated, the buttons it declares and the
 * page itself, sanitized and shown in a sandboxed frame (see ./sanitize.ts). The buttons are the
 * portal's own: each only sends its message to the task's session.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Button as AriaButton } from "react-aria-components";
import { IconAlertTriangle, IconArrowBackUp, IconChevronDown, IconMaximize, IconX } from "@tabler/icons-react";
import type { ArtifactAction, ArtifactPage, ArtifactVersion } from "../../api/types";
import { relTimeAgo } from "../../lib/format";
import { useColorScheme, useLook } from "../../lib/colorScheme";
import { Button, IconButton, Menu } from "../../ui";
import { artifactDocument, createSanitizer } from "./sanitize";
import classes from "./ArtifactFrame.module.css";

let sanitizer: ((html: string) => string) | null = null;

/** The page's srcdoc, or null when it can't be sanitized (never the raw HTML). */
function useArtifactDocument(html: string, root: React.RefObject<HTMLElement | null>): string | null {
  const { resolved } = useColorScheme();
  const look = useLook();
  const clean = useMemo(() => {
    try {
      sanitizer ??= createSanitizer(window);
      return sanitizer(html);
    } catch {
      return null;
    }
  }, [html]);
  const [doc, setDoc] = useState<string | null>(null);
  useEffect(() => {
    if (clean === null) {
      setDoc(null);
      return;
    }
    const style = getComputedStyle(root.current ?? document.documentElement);
    setDoc(artifactDocument(clean, (name) => style.getPropertyValue(name), resolved));
  }, [clean, resolved, look, root]);
  return clean === null ? null : doc;
}

function versionLine(v: ArtifactVersion): string {
  return relTimeAgo(v.created_at ?? undefined) || "";
}

export interface ArtifactFrameProps {
  page: ArtifactPage;
  versions: ArtifactVersion[];
  /** True when `page` is the newest version (only then do its buttons show). */
  isLatest: boolean;
  onSelectVersion(version: number | null): void;
  /** Sends a button's message to the task's session; without it the page shows no buttons. */
  onAction?(action: ArtifactAction): void;
  /** A turn is running: the buttons wait for it (they never interrupt). */
  busy: boolean;
  /** Phones: no frame chrome and no full-screen button (the page already fills the screen). */
  compact?: boolean;
}

export function ArtifactFrame({ page, versions, isLatest, onSelectVersion, onAction, busy, compact }: ArtifactFrameProps) {
  const root = useRef<HTMLDivElement>(null);
  const doc = useArtifactDocument(page.html, root);
  const [full, setFull] = useState(false);
  const newest = versions[0]?.version ?? page.version;

  useEffect(() => {
    if (!full) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setFull(false);
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [full]);

  const menuItems = versions.map((v) => ({
    id: String(v.version),
    label: (
      <span className={classes.vItem}>
        <span className={classes.vNum}>v{v.version}</span>
        <span className={classes.vText}>
          <b>{v.summary}</b>
          <small>{versionLine(v)}</small>
        </span>
      </span>
    ),
    textValue: `v${v.version} ${v.summary}`,
    selected: v.version === page.version,
  }));

  const frame =
    doc === null ? (
      <div className={classes.failed} role="alert">
        <IconAlertTriangle size={18} stroke={1.8} aria-hidden />
        <span>This artifact couldn't be shown safely, so it is hidden. The chat has the details.</span>
      </div>
    ) : (
      <iframe
        className={classes.iframe}
        title={`Artifact: ${page.title}, version ${page.version}`}
        sandbox=""
        referrerPolicy="no-referrer"
        srcDoc={doc}
      />
    );

  return (
    <div ref={root} className={`${classes.card} ${compact ? classes.compact : ""}`}>
      <div className={classes.bar}>
        <Menu
          label="Versions of this artifact"
          width={340}
          trigger={
            <AriaButton className={classes.versionBtn} aria-label={`Artifact version ${page.version}, show versions`}>
              Artifact <span className={classes.dot}>·</span> v{page.version}
              <IconChevronDown size={14} stroke={1.8} aria-hidden />
            </AriaButton>
          }
          items={menuItems}
          onAction={(id) => onSelectVersion(Number(id) === newest ? null : Number(id))}
        />
        {!compact ? <span className={classes.summary}>{page.summary}</span> : null}
        <span className={classes.updated}>
          <span className={classes.liveDot} data-busy={busy || undefined} aria-hidden />
          Updated {relTimeAgo(page.created_at ?? undefined) || "just now"}
        </span>
        {!compact ? (
          <IconButton label="Open full screen" onPress={() => setFull(true)}>
            <IconMaximize size={17} stroke={1.8} />
          </IconButton>
        ) : null}
      </div>
      {!isLatest ? (
        <div className={classes.older}>
          <span>
            Viewing v{page.version} of {newest}: {page.summary}
          </span>
          <Button size="sm" variant="ghost" icon={<IconArrowBackUp size={15} stroke={1.8} />} onPress={() => onSelectVersion(null)}>
            Back to latest
          </Button>
        </div>
      ) : onAction && page.actions.length > 0 ? (
        <div className={classes.actions} role="group" aria-label="Next steps">
          {page.actions.map((a, i) => (
            <Button key={a.id} size="sm" variant={i === 0 ? "primary" : "secondary"} isDisabled={busy} onPress={() => onAction(a)}>
              {a.label}
            </Button>
          ))}
          {busy ? <span className={classes.wait}>Available when the current step finishes</span> : null}
        </div>
      ) : null}
      <div className={classes.body}>{frame}</div>
      {full && doc !== null ? (
        <div className={classes.full} role="dialog" aria-modal="true" aria-label={`${page.title}, full screen`}>
          <div className={classes.fullBar}>
            <b>{page.title}</b>
            <span className={classes.summary}>v{page.version} · {page.summary}</span>
            <IconButton label="Close full screen" onPress={() => setFull(false)} autoFocus>
              <IconX size={18} stroke={1.8} />
            </IconButton>
          </div>
          <iframe className={classes.iframe} title={`Artifact: ${page.title}, full screen`} sandbox="" referrerPolicy="no-referrer" srcDoc={doc} />
        </div>
      ) : null}
    </div>
  );
}
