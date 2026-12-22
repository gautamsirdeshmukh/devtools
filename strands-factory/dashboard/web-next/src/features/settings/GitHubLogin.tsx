/**
 * The GitHub login this browser sends as `X-Strandly-Person` (advisory; see src/lib/person.ts).
 * With a connected token it is the token's login, shown as one line; otherwise a field.
 */
import { useEffect, useState, useSyncExternalStore, type FormEvent } from "react";
import { IconBrandGithub } from "@tabler/icons-react";
import { getPersonLogin, normalizeLogin, setPersonLogin, subscribePersonLogin } from "../../lib/person";
import { Button, TextField } from "../../ui";
import { Block, BlockHead, Row, SavedNote, useSavedFlash } from "./parts";
import s from "./settings.module.css";

export function LoginBlock({ tokenLogin, viewerLogin }: { tokenLogin: string | null; viewerLogin: string | null }) {
  const saved = useSyncExternalStore(subscribePersonLogin, getPersonLogin, () => "");
  const [draft, setDraft] = useState(saved);
  const [editing, setEditing] = useState(false);
  const [justSaved, flash] = useSavedFlash();
  useEffect(() => setDraft(saved), [saved]);
  // An empty hint follows the connected token, so "Sent as @login" is what requests carry.
  useEffect(() => {
    if (tokenLogin && !saved) setPersonLogin(tokenLogin);
  }, [tokenLogin, saved]);

  const fromToken = Boolean(tokenLogin && (!saved || saved.toLowerCase() === tokenLogin.toLowerCase()));
  const login = normalizeLogin(draft);
  const invalid = draft.trim() !== "" && !login;

  const save = (value: string) => {
    setPersonLogin(value);
    setEditing(false);
    flash();
  };
  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (login && login !== saved) save(login);
  };

  if (fromToken && !editing) {
    return (
      <Row
        title="Your GitHub login"
        sub={
          <>
            Sent as <b className={s.strong}>@{tokenLogin}</b>, from your token.
          </>
        }
        end={
          <>
            <SavedNote shown={justSaved} />
            <Button variant="ghost" size="sm" onPress={() => setEditing(true)}>
              Change
            </Button>
          </>
        }
      />
    );
  }

  const help =
    tokenLogin && !fromToken
      ? `Set by hand. Your token is @${tokenLogin}.`
      : "A hint about who you are, sent with each request. Your sign-in always decides.";
  return (
    <Block>
      <BlockHead title="Your GitHub login" sub={help} />
      <form className={s.inline} onSubmit={onSubmit}>
        <TextField
          aria-label="Your GitHub login"
          placeholder="octocat"
          value={draft}
          onChange={setDraft}
          autoFocus={editing}
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          error={invalid ? "That isn't a GitHub login." : null}
          className={s.grow}
        />
        <Button type="submit" variant="primary" isDisabled={!login || login === saved}>
          Save
        </Button>
        {editing ? (
          <Button
            variant="ghost"
            onPress={() => {
              setDraft(saved);
              setEditing(false);
            }}
          >
            Cancel
          </Button>
        ) : saved && !tokenLogin ? (
          <Button variant="ghost" onPress={() => save("")}>
            Clear
          </Button>
        ) : null}
        <SavedNote shown={justSaved} />
      </form>
      {viewerLogin && viewerLogin !== saved ? (
        <Button
          variant="chip"
          size="sm"
          icon={<IconBrandGithub size={14} stroke={1.8} aria-hidden />}
          onPress={() => save(viewerLogin)}
          className={s.useLogin}
        >
          Use @{viewerLogin}
        </Button>
      ) : null}
    </Block>
  );
}
