/**
 * Connecting GitHub in two steps: create a token on GitHub's prefilled page, then paste it here.
 * A pasted token is checked with GitHub before it is saved, so a bad paste never replaces a
 * working token. The token goes only to api.github.com (src/github/client.ts).
 */
import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { IconAlertCircle, IconBrandGithub, IconExternalLink, IconLock } from "@tabler/icons-react";
import { LiveGitHubClient } from "../github/client";
import { useGitHub } from "../github/GitHubContext";
import { getScope, subscribeScope } from "../lib/scope";
import { Button, Spinner, Switch, TextField } from "../ui";
import {
  checkToken,
  classicTokenUrl,
  fineGrainedTokenUrl,
  isUsableKind,
  setTokenInfo,
  tokenKind,
  tokenPermissions,
  type TokenAccess,
  type TokenInfo,
} from "./githubConnect";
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
  createLabel = "Create a token on GitHub",
  onConnected,
  onCancel,
}: {
  /** The first step's button. */
  createLabel?: string;
  /** Called once a pasted token checked out and was saved. */
  onConnected?: (info: TokenInfo) => void;
  /** Shows a Cancel button, for replacing a token that works. */
  onCancel?: () => void;
}) {
  const { saveToken } = useGitHub();
  useSyncExternalStore(subscribeScope, getScope, getScope);
  const owner = tokenOwner();
  const [access, setAccess] = useState<TokenAccess>("read");
  const [draft, setDraft] = useState("");
  const [phase, setPhase] = useState<Phase>({ at: "idle" });
  const pasteRef = useRef<HTMLDivElement>(null);
  const stepId = useId();
  const origin = typeof window === "undefined" ? undefined : window.location.origin;

  // Each value is checked once it looks whole; a newer value cancels the older check.
  useEffect(() => {
    const value = draft.trim();
    if (!value) {
      setPhase({ at: "idle" });
      return;
    }
    let live = true;
    const usable = isUsableKind(tokenKind(value));
    const timer = setTimeout(
      () => {
        setPhase({ at: "checking" });
        void checkToken(value, access, check).then((result) => {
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
      usable ? 120 : SHAPE_DELAY_MS,
    );
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // `access` is read when the check starts; changing it later doesn't recheck a pasted token.
  }, [draft]);

  const focusPaste = () => setTimeout(() => pasteRef.current?.querySelector("input")?.focus(), 0);

  return (
    <div className={classes.connect}>
      <ol className={classes.steps}>
        <li className={classes.step} aria-labelledby={`${stepId}-1`}>
          <span className={classes.num} aria-hidden>
            1
          </span>
          <div className={classes.body}>
            <h3 id={`${stepId}-1`}>Create a token</h3>
            <p className={classes.lede}>
              GitHub opens with everything filled in. Pick the repositories, then press <b>Generate token</b>.
            </p>
            <div className={classes.perms}>
              {tokenPermissions(access, Boolean(owner)).map((group) => (
                <div key={group.level} className={classes.permRow}>
                  <span className={classes.level}>{group.level}</span>
                  <span className={classes.names}>{group.names.join(", ")}</span>
                </div>
              ))}
              <div className={classes.toggle}>
                <Switch isSelected={access === "write"} onChange={(on) => setAccess(on ? "write" : "read")}>
                  Also let me merge and rerun checks
                </Switch>
                <p>Adds write access, so whoever holds the token can change code as you.</p>
              </div>
            </div>
            {/* A plain link: the router's link handling would treat GitHub's URL as an app path. */}
            <a
              href={fineGrainedTokenUrl({ access, owner: owner || undefined, origin })}
              target="_blank"
              rel="noopener noreferrer"
              className={classes.create}
              onClick={focusPaste}
            >
              <IconBrandGithub size={18} stroke={1.8} aria-hidden />
              {createLabel}
              <IconExternalLink size={15} stroke={1.8} className={classes.external} aria-label="(opens GitHub in a new tab)" />
            </a>
          </div>
        </li>
        <li className={classes.step} aria-labelledby={`${stepId}-2`}>
          <span className={classes.num} aria-hidden>
            2
          </span>
          <div className={classes.body} ref={pasteRef}>
            <h3 id={`${stepId}-2`}>Paste it here</h3>
            <TextField
              aria-label="Your GitHub token"
              type="password"
              name="github-token"
              placeholder="github_pat_…"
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
          </div>
        </li>
      </ol>
      <div className={classes.foot}>
        <p className={classes.privacy}>
          <IconLock size={14} stroke={1.8} aria-hidden />
          The token stays in this browser and goes only to GitHub.
        </p>
        {onCancel ? (
          <Button variant="ghost" onPress={onCancel}>
            Cancel
          </Button>
        ) : null}
      </div>
      <p className={classes.alt}>
        Need several organizations in one token?{" "}
        <a href={classicTokenUrl(access)} target="_blank" rel="noopener noreferrer" onClick={focusPaste}>
          Use a classic token
        </a>
      </p>
    </div>
  );
}

/** The line under the paste field: checking, then whose token it is. Errors show on the field. */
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
