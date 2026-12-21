/**
 * GitHub: the browser-only token that reads and writes GitHub as you. The token lives in
 * localStorage (src/github/token.ts) and goes only to api.github.com, never to the dashboard API.
 */
import { useState, type FormEvent, type ReactNode } from "react";
import { Button as AriaButton, Disclosure, DisclosurePanel, Heading } from "react-aria-components";
import { IconBrandGithub, IconChevronRight } from "@tabler/icons-react";
import { useGitHub } from "../../github/GitHubContext";
import { Button, Spinner, StatusPill, TextField } from "../../ui";
import { Block, Row, SettingsSection } from "./parts";
import { tokenErrorText, tokenState } from "./settings";
import s from "./settings.module.css";

const NEW_TOKEN_URL = "https://github.com/settings/personal-access-tokens/new";

export function GitHubSection() {
  const gh = useGitHub();
  const state = tokenState(gh);
  const [replacing, setReplacing] = useState(false);
  const showForm = state === "none" || state === "demo" || state === "rejected" || (state === "connected" && replacing);
  const clear = (
    <Button variant="ghost" onPress={gh.clearToken} className={s.btn}>
      Clear token
    </Button>
  );
  const ghTile = (
    <span className={`${s.tile} ${s.ghTile}`}>
      <IconBrandGithub size={20} stroke={1.7} aria-hidden />
    </span>
  );

  let status: ReactNode;
  if (state === "connected" && gh.viewer) {
    status = (
      <Row
        stack
        lead={ghTile}
        title={<>@{gh.viewer.login} <StatusPill status="done">Connected</StatusPill></>}
        sub={gh.viewer.name !== gh.viewer.login ? gh.viewer.name : "Issues and pull requests load with your token."}
        end={
          replacing ? null : (
            <>
              <Button onPress={() => setReplacing(true)} className={s.btn}>
                Replace
              </Button>
              {clear}
            </>
          )
        }
      />
    );
  } else if (state === "checking") {
    status = (
      <Row
        stack
        lead={ghTile}
        title={<>Checking your token <Spinner label="Checking your token" /></>}
        sub="Asking GitHub who this token belongs to."
        end={clear}
      />
    );
  } else if (state === "rejected") {
    status = (
      <Row
        stack
        lead={ghTile}
        title={<>Your token didn't work <StatusPill status="failed">Rejected</StatusPill></>}
        sub={tokenErrorText(gh.tokenError ?? "")}
        end={clear}
      />
    );
  } else if (state === "demo") {
    status = (
      <Row
        lead={ghTile}
        title={<>Demo identity <StatusPill status="plain">Demo</StatusPill></>}
        sub={`You're seeing a demo account${gh.viewer ? ` (@${gh.viewer.login})` : ""}. Add your token to load real GitHub data.`}
      />
    );
  } else {
    status = <Row lead={ghTile} title="No token" sub="Add a token to see your issues and pull requests here." />;
  }

  return (
    <SettingsSection
      title="GitHub"
      description="Your token stays in this browser and goes straight to GitHub, never to Strandly's server."
    >
      {status}
      {showForm ? (
        <TokenForm
          onSaved={() => setReplacing(false)}
          onCancel={state === "connected" ? () => setReplacing(false) : undefined}
        />
      ) : null}
      <Permissions />
    </SettingsSection>
  );
}

function TokenForm({ onSaved, onCancel }: { onSaved: () => void; onCancel?: () => void }) {
  const { saveToken } = useGitHub();
  const [draft, setDraft] = useState("");
  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    const token = draft.trim();
    if (!token) return;
    saveToken(token);
    setDraft("");
    onSaved();
  };
  return (
    <Block>
      <form className={`${s.inline} ${s.endAligned}`} onSubmit={onSubmit}>
        <TextField
          label="Personal access token"
          type="password"
          name="github-token"
          placeholder="github_pat_… or ghp_…"
          value={draft}
          onChange={setDraft}
          autoFocus={Boolean(onCancel)}
          className={s.grow}
        />
        <Button type="submit" variant="primary" isDisabled={!draft.trim()} className={s.btn}>
          Save token
        </Button>
        {onCancel ? (
          <Button variant="ghost" onPress={onCancel} className={s.btn}>
            Cancel
          </Button>
        ) : null}
      </form>
    </Block>
  );
}

/** The token's recommended permissions, folded away until asked for. */
function Permissions() {
  return (
    <Disclosure className={`${s.block} ${s.disclosure}`}>
      <Heading level={3} className={s.disclosureHead}>
        <AriaButton slot="trigger" className={s.disclosureButton}>
          <IconChevronRight size={16} stroke={2} className={s.chevron} aria-hidden />
          Which permissions to give the token
        </AriaButton>
      </Heading>
      <DisclosurePanel>
        <div className={s.panel}>
          <p>
            Create a{" "}
            <a href={NEW_TOKEN_URL} target="_blank" rel="noreferrer">
              fine-grained token
            </a>{" "}
            for one owner and only the repositories you need. A fine-grained token can't span several owners, so match it to
            the organizations under Scope. Give it the narrowest permissions that let you review and triage:
          </p>
          <ul>
            <li>
              <b>Pull requests:</b> read and write, for diffs, reviews and your comments
            </li>
            <li>
              <b>Issues:</b> read and write, for triage, comments, closing and reopening
            </li>
            <li>
              <b>Metadata:</b> read, for search
            </li>
            <li>
              <b>Organization members:</b> read, for the maintainers team (optional)
            </li>
          </ul>
          <p>Any script on this site could read the token, so keep its permissions narrow and clear it on shared computers.</p>
        </div>
      </DisclosurePanel>
    </Disclosure>
  );
}
