/**
 * Account: the portal sign-in (Cognito, for the Strandly API), the GitHub connection under it,
 * installing the portal as an app, and under "Details" the GitHub login this browser names as its
 * person (advisory; see src/lib/person.ts), the organizations and team to search, and the data source.
 */
import { useEffect, useId, useState, useSyncExternalStore, type FormEvent } from "react";
import { IconBrandGithub, IconDownload, IconUser } from "@tabler/icons-react";
import { useDataSource, useFallback } from "../../api/ApiContext";
import { useAuth } from "../../auth/AuthContext";
import { useGitHub } from "../../github/GitHubContext";
import { getPersonLogin, normalizeLogin, setPersonLogin, subscribePersonLogin } from "../../lib/person";
import { useInstallPrompt } from "../../lib/useInstallPrompt";
import { Button, Card, StatusPill, TextField } from "../../ui";
import { GitHubConnection } from "./GitHubConnection";
import { Block, BlockHead, Group, Row, SavedNote, useSavedFlash } from "./parts";
import { ScopeBlock } from "./ScopeSection";
import s from "./settings.module.css";

export function AccountSection() {
  return (
    <>
      <Group title="Sign-in">
        <SignInRow />
      </Group>
      <Group title="GitHub" bare>
        <GitHubConnection />
      </Group>
      <InstallGroup />
      <Details />
    </>
  );
}

function SignInRow() {
  const { enabled, authenticated, identity, login, logout } = useAuth();
  const tile = (
    <span className={s.tile}>
      <IconUser size={18} stroke={1.7} aria-hidden />
    </span>
  );
  if (!enabled) return <Row lead={tile} title="No sign-in" sub="This portal runs without sign-in, as on a laptop or in demo mode." />;
  if (!authenticated) {
    return <Row lead={tile} title="Not signed in" sub="Sign in to chat with Strandly and see your runs." end={<Button variant="primary" onPress={login}>Sign in</Button>} />;
  }
  const who = identity?.email || identity?.username || "";
  return (
    <Row
      stack
      lead={
        <span className={`${s.tile} ${s.avatar}`} aria-hidden>
          {(who.match(/[\p{L}\p{N}]/u)?.[0] ?? "?").toUpperCase()}
        </span>
      }
      title={who || "Your portal account"}
      sub="Signed in to this portal"
      end={<Button onPress={logout}>Sign out</Button>}
    />
  );
}

function InstallGroup() {
  const { canInstall, install, installed } = useInstallPrompt();
  if (!installed && !canInstall) return null;
  return (
    <Group title="App">
      {installed ? (
        <Row title={<>Strandly app <StatusPill status="done">Installed</StatusPill></>} sub="Strandly is running as an app on this device." />
      ) : (
        <Row
          stack
          title="Install app"
          sub="Open Strandly from your dock or home screen. On Android, GitHub links you share open in it."
          end={
            <Button icon={<IconDownload size={16} stroke={1.8} aria-hidden />} onPress={install}>
              Install
            </Button>
          }
        />
      )}
    </Group>
  );
}

/** Settings most people never change, under a quiet subheading in one card. */
function Details() {
  const id = useId();
  return (
    <section className={s.details} aria-labelledby={id}>
      <h3 id={id} className={s.detailsHead}>
        Details
      </h3>
      <Card padded={false}>
        <PersonBlock />
        <ScopeBlock />
        <DataRow />
      </Card>
    </section>
  );
}

/** The GitHub login sent with every request as `X-Strandly-Person`. */
function PersonBlock() {
  const saved = useSyncExternalStore(subscribePersonLogin, getPersonLogin, () => "");
  const { viewer } = useGitHub();
  const [draft, setDraft] = useState(saved);
  const [justSaved, flash] = useSavedFlash();
  useEffect(() => setDraft(saved), [saved]);
  const login = normalizeLogin(draft);
  const invalid = draft.trim() !== "" && !login;
  const matches = Boolean(saved && viewer && viewer.login.toLowerCase() === saved.toLowerCase());

  const save = (value: string) => {
    setPersonLogin(value);
    flash();
  };
  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (login && login !== saved) save(login);
  };

  return (
    <Block>
      <BlockHead
        title="Your GitHub login"
        sub="A hint about who you are, sent with each request. Your sign-in always decides."
        action={saved ? matches ? <StatusPill status="done">Matches your token</StatusPill> : <StatusPill status="plain">Set by hand</StatusPill> : null}
      />
      <form className={s.inline} onSubmit={onSubmit}>
        <TextField
          aria-label="Your GitHub login"
          placeholder="octocat"
          value={draft}
          onChange={setDraft}
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          error={invalid ? "That isn't a GitHub login." : null}
          className={s.grow}
        />
        <Button type="submit" variant="primary" isDisabled={!login || login === saved}>
          Save
        </Button>
        {saved ? (
          <Button variant="ghost" onPress={() => save("")}>
            Clear
          </Button>
        ) : null}
        <SavedNote shown={justSaved} />
      </form>
      {viewer && viewer.login !== saved ? (
        <Button
          variant="chip"
          size="sm"
          icon={<IconBrandGithub size={14} stroke={1.8} aria-hidden />}
          onPress={() => save(viewer.login)}
          className={s.useLogin}
        >
          Use @{viewer.login}
        </Button>
      ) : null}
    </Block>
  );
}

function DataRow() {
  const dataSource = useDataSource();
  const fallback = useFallback();
  if (fallback) {
    return (
      <Row
        title={<>Data source <StatusPill status="failed">Misconfigured</StatusPill></>}
        sub="Demo data. This deployment asks for live data but names no API, so you see examples."
      />
    );
  }
  if (dataSource === "live") return <Row title="Data source" sub="Live, from this deployment's Strandly API." />;
  return <Row title="Data source" sub="Demo data. Chats, runs and schedules here are examples, kept only until you reload." />;
}
