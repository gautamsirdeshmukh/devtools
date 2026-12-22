/**
 * The GitHub card in Account: the connection (a token field, or the connected account with Replace
 * and Disconnect), where the portal searches, and the login sent as the person hint. The token
 * lives in localStorage (src/github/token.ts) and goes only to api.github.com, never to the dashboard API.
 */
import { useState, useSyncExternalStore } from "react";
import { Avatar, ConnectGitHub } from "../../components/ConnectGitHub";
import { abilityText, getTokenInfo, kindLabel, setTokenInfo, subscribeTokenInfo, type TokenInfo } from "../../components/githubConnect";
import { useGitHub } from "../../github/GitHubContext";
import { getGithubToken } from "../../github/token";
import type { GithubViewer } from "../../github/types";
import { Button, Card, Spinner, StatusPill } from "../../ui";
import { showToast } from "../../ui/Toast";
import { LoginBlock } from "./GitHubLogin";
import { Notice, Row } from "./parts";
import { ScopeBlock } from "./ScopeSection";
import { tokenErrorText, tokenState, type TokenState } from "./settings";
import s from "./settings.module.css";

export function GitHubCard() {
  const gh = useGitHub();
  const info = useSyncExternalStore(subscribeTokenInfo, getTokenInfo, () => null);
  const state = tokenState(gh);
  const [replacing, setReplacing] = useState(false);
  // The note describes the saved token only while it names the account GitHub resolved.
  const note = info && (!gh.viewer || gh.viewer.login.toLowerCase() === info.login.toLowerCase()) ? info : null;
  // Right after a paste, the context checks the saved token again; the note bridges that moment.
  const viewer: GithubViewer | null =
    state === "connected" ? gh.viewer : state === "checking" && note ? { login: note.login, name: note.name, avatarUrl: note.avatarUrl } : null;

  return (
    <div className={s.stackGap}>
      {viewer ? null : <StateNotice state={state} error={gh.tokenError} />}
      <Card padded={false} className={s.ghCard}>
        {viewer ? (
          <>
            <Connected viewer={viewer} note={note} replacing={replacing} onReplace={() => setReplacing(true)} />
            {replacing ? (
              <div className={s.connectBlock}>
                <ConnectGitHub
                  onConnected={(info) => {
                    setReplacing(false);
                    announce(info);
                  }}
                  onCancel={() => setReplacing(false)}
                />
              </div>
            ) : null}
          </>
        ) : state === "checking" ? (
          <Row lead={<Spinner label="Checking your GitHub token" />} title="Checking your token" sub="Asking GitHub whose token this is." />
        ) : (
          <div className={s.connectBlock}>
            <ConnectGitHub linkLabel={state === "expired" ? "Create a new one on GitHub" : undefined} onConnected={announce} />
          </div>
        )}
        <ScopeBlock />
        <LoginBlock tokenLogin={state === "connected" ? (gh.viewer?.login ?? null) : null} viewerLogin={gh.viewer?.login ?? null} />
      </Card>
      {viewer && !replacing ? <p className={s.quiet}>The token stays in this browser and goes only to GitHub.</p> : null}
    </div>
  );
}

function StateNotice({ state, error }: { state: TokenState; error: string | null }) {
  if (state === "demo") return <Notice tone="info" title="You're seeing demo GitHub data" />;
  if (state === "expired") {
    return (
      <Notice tone="needs" title="Your GitHub token stopped working">
        It has probably expired or been revoked. Create a new one and paste it below.
      </Notice>
    );
  }
  if (state === "rejected") {
    return (
      <Notice tone="needs" title="Couldn't use your GitHub token">
        {tokenErrorText(error ?? "")}
      </Notice>
    );
  }
  return null;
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
    <Row
      stack
      lead={<Avatar info={viewer} size={40} />}
      title={
        <>
          {viewer.name}
          <StatusPill status="done">Connected</StatusPill>
        </>
      }
      sub={
        <>
          {note && note.kind !== "unknown" ? `@${viewer.login} · ${kindLabel(note.kind)}` : `@${viewer.login}`}
          {note ? <span className={s.subLine}>{abilityText(note)}</span> : null}
        </>
      }
      end={
        replacing ? null : (
          <>
            <Button onPress={onReplace}>Replace</Button>
            <Button variant="ghost" danger onPress={disconnect}>
              Disconnect
            </Button>
          </>
        )
      }
    />
  );
}
