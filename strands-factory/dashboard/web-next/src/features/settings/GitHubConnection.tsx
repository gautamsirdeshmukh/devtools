/**
 * The GitHub connection in Account: connect with a token, or the account it's connected to with
 * what it can do, Replace and Disconnect. The token lives in localStorage (src/github/token.ts)
 * and goes only to api.github.com, never to the dashboard API.
 */
import { useState, useSyncExternalStore } from "react";
import { Avatar, ConnectGitHub } from "../../components/ConnectGitHub";
import { abilityText, getTokenInfo, kindLabel, setTokenInfo, subscribeTokenInfo, type TokenInfo } from "../../components/githubConnect";
import { useGitHub } from "../../github/GitHubContext";
import { getGithubToken } from "../../github/token";
import type { GithubViewer } from "../../github/types";
import { Button, Card, Spinner, StatusPill } from "../../ui";
import { showToast } from "../../ui/Toast";
import { Block, Notice, Row } from "./parts";
import { tokenErrorText, tokenState } from "./settings";
import s from "./settings.module.css";

export function GitHubConnection() {
  const gh = useGitHub();
  const info = useSyncExternalStore(subscribeTokenInfo, getTokenInfo, () => null);
  const state = tokenState(gh);
  const [replacing, setReplacing] = useState(false);
  // The note describes the saved token only while it names the account GitHub resolved.
  const note = info && (!gh.viewer || gh.viewer.login.toLowerCase() === info.login.toLowerCase()) ? info : null;
  // Right after a paste, the context checks the saved token again; the note bridges that moment.
  const viewer: GithubViewer | null =
    state === "connected" ? gh.viewer : state === "checking" && note ? { login: note.login, name: note.name, avatarUrl: note.avatarUrl } : null;

  if (viewer) {
    return (
      <div className={s.stackGap}>
        <Connected viewer={viewer} note={note} replacing={replacing} onReplace={() => setReplacing(true)} />
        {replacing ? (
          <Card className={s.connectCard}>
            <ConnectGitHub
              onConnected={(info) => {
                setReplacing(false);
                announce(info);
              }}
              onCancel={() => setReplacing(false)}
            />
          </Card>
        ) : (
          <p className={s.quiet}>The token stays in this browser and goes only to GitHub.</p>
        )}
      </div>
    );
  }

  if (state === "checking") {
    return (
      <Card padded={false}>
        <Row lead={<Spinner label="Checking your GitHub token" />} title="Checking your token" sub="Asking GitHub whose token this is." />
      </Card>
    );
  }

  return (
    <div className={s.stackGap}>
      {state === "demo" ? (
        <Notice tone="info" title="You're seeing demo GitHub data" />
      ) : state === "expired" ? (
        <Notice tone="needs" title="Your GitHub token stopped working">
          It has probably expired or been revoked. Create a new one and paste it below.
        </Notice>
      ) : state === "rejected" ? (
        <Notice tone="needs" title="Couldn't use your GitHub token">
          {tokenErrorText(gh.tokenError ?? "")}
        </Notice>
      ) : null}
      <Card className={s.connectCard}>
        <ConnectGitHub createLabel={state === "expired" ? "Create a new token on GitHub" : undefined} onConnected={announce} />
      </Card>
    </div>
  );
}

function announce(info: TokenInfo) {
  showToast({ id: "github-connected", message: `Connected to GitHub as @${info.login}.`, timeout: 4000 });
}

function Connected({
  viewer,
  note,
  replacing,
  onReplace,
}: {
  viewer: GithubViewer;
  note: TokenInfo | null;
  replacing: boolean;
  onReplace: () => void;
}) {
  const { clearToken, saveToken } = useGitHub();
  const disconnect = () => {
    const token = getGithubToken();
    const kept = getTokenInfo();
    clearToken();
    setTokenInfo(null);
    const undo = token
      ? {
          label: "Undo",
          onPress: () => {
            setTokenInfo(kept);
            saveToken(token);
            showToast({ id: "github-disconnected", message: `Connected to GitHub as @${viewer.login} again.`, timeout: 3000 });
          },
        }
      : undefined;
    showToast({ id: "github-disconnected", message: "GitHub disconnected. The token is gone from this browser.", timeout: 8000, action: undo });
  };

  return (
    <Card padded={false}>
      <Row
        stack
        lead={<Avatar info={viewer} size={44} />}
        title={
          <>
            {viewer.name}
            <StatusPill status="done">Connected</StatusPill>
          </>
        }
        sub={note && note.kind !== "unknown" ? `@${viewer.login} · ${kindLabel(note.kind)}` : `@${viewer.login}`}
        end={
          replacing ? null : (
            <>
              <Button onPress={onReplace}>Replace token</Button>
              <Button variant="ghost" danger onPress={disconnect}>
                Disconnect
              </Button>
            </>
          )
        }
      />
      {note ? (
        <Block>
          <div>
            <div className={s.rowTitle}>What it can do</div>
            <p className={s.rowSub}>{abilityText(note)}</p>
          </div>
        </Block>
      ) : null}
    </Card>
  );
}
