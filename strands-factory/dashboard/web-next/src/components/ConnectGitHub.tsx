/**
 * Connecting GitHub: one field to paste a token, checked with GitHub as soon as it looks whole and
 * saved only once GitHub accepts it, so a bad paste never replaces a working token. A link opens
 * GitHub's prefilled read-only token page. The token goes only to api.github.com (src/github/client.ts).
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { IconAlertCircle, IconExternalLink, IconLock } from "@tabler/icons-react";
import { LiveGitHubClient } from "../github/client";
import { useGitHub } from "../github/GitHubContext";
import { getScope, subscribeScope } from "../lib/scope";
import { Button, Spinner, TextField } from "../ui";
import { checkToken, fineGrainedTokenUrl, isUsableKind, setTokenInfo, tokenKind, type TokenInfo } from "./githubConnect";
import classes from "./ConnectGitHub.module.css";

type Phase = { at: "idle" } | { at: "checking" } | { at: "error"; problem: string } | { at: "done"; info: TokenInfo };

/** How long a value that isn't a token sits before saying so, so typing doesn't flash errors. */
const SHAPE_DELAY_MS = 700;

const check = (token: string) => new LiveGitHubClient(token).check();

/** The organization a new token should belong to: the maintainers' org, else the first scanned one. */
function tokenOwner(): string {
  const scope = getScope();
  return scope.maintainersOrg || scope.orgs[0] || "";
}

export function ConnectGitHub({
  linkLabel = "Create one on GitHub",
  onConnected,
  onCancel,
}: {
  /** The link under the field to GitHub's prefilled token page. */
  linkLabel?: string;
  /** Called once a pasted token checked out and was saved. */
  onConnected?: (info: TokenInfo) => void;
  /** Shows a Cancel button, for replacing a token that works. */
  onCancel?: () => void;
}) {
  const { saveToken } = useGitHub();
  useSyncExternalStore(subscribeScope, getScope, getScope);
  const owner = tokenOwner();
  const [draft, setDraft] = useState("");
  const [phase, setPhase] = useState<Phase>({ at: "idle" });
  const rootRef = useRef<HTMLDivElement>(null);
  const origin = typeof window === "undefined" ? undefined : window.location.origin;

  // Each value is checked once it looks whole; a newer value cancels the older check.
  useEffect(() => {
    const value = draft.trim();
    if (!value) {
      setPhase({ at: "idle" });
      return;
    }
    let live = true;
    const timer = setTimeout(
      () => {
        setPhase({ at: "checking" });
        void checkToken(value, "read", check).then((result) => {
          if (!live) return;
          if (!result.ok) {
            setPhase({ at: "error", problem: result.problem });
            return;
          }
          setTokenInfo(result.info);
          saveToken(value);
          setDraft("");
          setPhase({ at: "done", info: result.info });
          onConnected?.(result.info);
        });
      },
      isUsableKind(tokenKind(value)) ? 120 : SHAPE_DELAY_MS,
    );
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [draft]);

  return (
    <div className={classes.connect} ref={rootRef}>
      <TextField
        label="Personal access token"
        type="password"
        name="github-token"
        placeholder="Paste it here"
        autoComplete="off"
        spellCheck={false}
        autoCorrect="off"
        autoCapitalize="none"
        value={draft}
        onChange={setDraft}
        error={phase.at === "error" ? phase.problem : null}
        autoFocus={Boolean(onCancel)}
        className={classes.paste}
      />
      <Status phase={phase} />
      <div className={classes.foot}>
        {/* A plain link: the router's link handling would treat GitHub's URL as an app path. */}
        <a
          href={fineGrainedTokenUrl({ access: "read", owner: owner || undefined, origin })}
          target="_blank"
          rel="noopener noreferrer"
          className={classes.create}
          onClick={() => setTimeout(() => rootRef.current?.querySelector("input")?.focus(), 0)}
        >
          {linkLabel}
          <IconExternalLink size={14} stroke={1.8} aria-label="(opens GitHub in a new tab)" />
        </a>
        {onCancel ? (
          <Button variant="ghost" size="sm" onPress={onCancel}>
            Cancel
          </Button>
        ) : null}
      </div>
      <p className={classes.privacy}>
        <IconLock size={13} stroke={1.8} aria-hidden />
        The token stays in this browser and goes only to GitHub.
      </p>
    </div>
  );
}

/** The line under the field: checking, then whose token it is. Errors show on the field. */
function Status({ phase }: { phase: Phase }) {
  return (
    <div className={classes.status} role="status">
      {phase.at === "checking" ? (
        <>
          <Spinner label="Checking with GitHub" />
          Checking with GitHub…
        </>
      ) : phase.at === "done" ? (
        <>
          <Avatar info={phase.info} />
          Connected as <b>@{phase.info.login}</b>
        </>
      ) : phase.at === "error" ? (
        <span className={classes.hidden}>
          <IconAlertCircle size={14} aria-hidden />
          {phase.problem}
        </span>
      ) : null}
    </div>
  );
}

/** The account's avatar, or its first letter on a tile. */
export function Avatar({ info, size = 22 }: { info: { login: string; avatarUrl?: string }; size?: number }) {
  const [broken, setBroken] = useState(false);
  if (info.avatarUrl && !broken) {
    return <img src={info.avatarUrl} alt="" width={size} height={size} className={classes.avatar} onError={() => setBroken(true)} />;
  }
  return (
    <span className={`${classes.avatar} ${classes.letter}`} style={{ width: size, height: size, fontSize: size * 0.45 }} aria-hidden>
      {info.login.slice(0, 1).toUpperCase()}
    </span>
  );
}
