/**
 * Account: the portal sign-in (Cognito, for the Strandly API), where the data comes from, and the
 * GitHub login this browser names as its person (advisory; see src/lib/person.ts).
 */
import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { IconBrandGithub, IconUser } from "@tabler/icons-react";
import { useDataSource, useFallback } from "../../api/ApiContext";
import { useAuth } from "../../auth/AuthContext";
import { useGitHub } from "../../github/GitHubContext";
import { getPersonLogin, normalizeLogin, setPersonLogin, subscribePersonLogin } from "../../lib/person";
import { Button, StatusPill, TextField } from "../../ui";
import { Block, Row, SavedNote, SettingsSection, useSavedFlash } from "./parts";
import { initial } from "./settings";
import s from "./settings.module.css";

export function AccountSection() {
  return (
    <SettingsSection title="Account" description="Your portal sign-in, where the data comes from, and who you are on GitHub.">
      <SignInRow />
      <DataRow />
      <PersonBlock />
    </SettingsSection>
  );
}

function SignInRow() {
  const { enabled, authenticated, identity, login, logout } = useAuth();
  if (!enabled) {
    return (
      <Row
        lead={<span className={s.tile}><IconUser size={18} stroke={1.7} aria-hidden /></span>}
        title="No sign-in"
        sub="This deployment runs without portal sign-in, as in local or demo mode."
      />
    );
  }
  if (!authenticated) {
    return (
      <Row
        lead={<span className={s.tile}><IconUser size={18} stroke={1.7} aria-hidden /></span>}
        title="Not signed in"
        sub="Sign in to chat with Strandly and see your runs."
        end={<Button variant="primary" onPress={login} className={s.btn}>Sign in</Button>}
      />
    );
  }
  const who = identity?.email || identity?.username || "";
  return (
    <Row
      lead={<span className={`${s.tile} ${s.avatar}`} aria-hidden>{initial(who)}</span>}
      title="Signed in"
      sub={who || "Your portal account"}
      end={<Button onPress={logout} className={s.btn}>Sign out</Button>}
    />
  );
}

function DataRow() {
  const dataSource = useDataSource();
  const fallback = useFallback();
  if (fallback) {
    return (
      <Row
        title={<>Data <StatusPill status="failed">Misconfigured</StatusPill></>}
        sub="This deployment asks for live data but names no API, so you see demo data."
      />
    );
  }
  return dataSource === "live" ? (
    <Row title={<>Data <StatusPill status="done">Live</StatusPill></>} sub="From this deployment's Strandly API." />
  ) : (
    <Row
      title={<>Data <StatusPill status="plain">Demo</StatusPill></>}
      sub="Chats, runs and schedules here are examples, kept only until you reload."
    />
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
  const verified = Boolean(saved && viewer && viewer.login.toLowerCase() === saved.toLowerCase());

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
      <div>
        <div className={s.rowTitle}>
          GitHub login
          {saved ? (
            verified ? <StatusPill status="done">Matches your GitHub token</StatusPill> : <StatusPill status="plain">Set by hand</StatusPill>
          ) : null}
        </div>
        <p className={s.rowSub}>Sent with each request as a hint. Your sign-in decides who you are, and this never changes that.</p>
      </div>
      <form className={s.inline} onSubmit={onSubmit}>
        <TextField
          aria-label="GitHub login"
          placeholder="octocat"
          value={draft}
          onChange={setDraft}
          error={invalid ? "That isn't a GitHub login." : null}
          className={s.grow}
        />
        <Button type="submit" variant="primary" isDisabled={!login || login === saved} className={s.btn}>
          Save
        </Button>
        {saved ? (
          <Button variant="ghost" onPress={() => save("")} className={s.btn}>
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
          className={`${s.btn} ${s.useLogin}`}
        >
          Use my GitHub login (@{viewer.login})
        </Button>
      ) : null}
    </Block>
  );
}
