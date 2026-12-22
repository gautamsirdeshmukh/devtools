/**
 * Advanced: the GitHub login this browser names as its person (advisory; see src/lib/person.ts),
 * the organizations and maintainers team to search, and where the data comes from.
 */
import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { IconBrandGithub } from "@tabler/icons-react";
import { useDataSource, useFallback } from "../../api/ApiContext";
import { useGitHub } from "../../github/GitHubContext";
import { getPersonLogin, normalizeLogin, setPersonLogin, subscribePersonLogin } from "../../lib/person";
import { Button, StatusPill, TextField } from "../../ui";
import { Block, Group, Row, SavedNote, useSavedFlash } from "./parts";
import { ScopeGroup } from "./ScopeSection";
import s from "./settings.module.css";

export function AdvancedSection() {
  return (
    <>
      <PersonGroup />
      <ScopeGroup />
      <DataGroup />
    </>
  );
}

/** The GitHub login sent with every request as `X-Strandly-Person`. */
function PersonGroup() {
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
    <Group
      title="GitHub login"
      hint="Sent with each request as a hint about who you are. Your sign-in decides, and this never overrides it."
      action={saved ? matches ? <StatusPill status="done">Matches your token</StatusPill> : <StatusPill status="plain">Set by hand</StatusPill> : null}
    >
      <Block>
        <form className={s.inline} onSubmit={onSubmit}>
          <TextField
            aria-label="GitHub login"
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
    </Group>
  );
}

function DataGroup() {
  const dataSource = useDataSource();
  const fallback = useFallback();
  let row;
  if (fallback) {
    row = <Row title={<>Demo data <StatusPill status="failed">Misconfigured</StatusPill></>} sub="This deployment asks for live data but names no API, so you see examples." />;
  } else if (dataSource === "live") {
    row = <Row title="Live" sub="From this deployment's Strandly API." />;
  } else {
    row = <Row title="Demo data" sub="Chats, runs and schedules here are examples, kept only until you reload." />;
  }
  return <Group title="Data source">{row}</Group>;
}
