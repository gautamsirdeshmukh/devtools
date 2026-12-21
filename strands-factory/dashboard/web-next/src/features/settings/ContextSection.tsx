/** Strandly context: the free text that rides along with every chat turn (src/lib/userContext.ts). */
import { useEffect, useState, useSyncExternalStore } from "react";
import { getUserContext, setUserContext, subscribeUserContext, USER_CONTEXT_MAX_CHARS } from "../../lib/userContext";
import { Button, TextField } from "../../ui";
import { Block, SavedNote, SettingsSection, useSavedFlash } from "./parts";
import s from "./settings.module.css";

export function ContextSection() {
  const saved = useSyncExternalStore(subscribeUserContext, getUserContext, () => "");
  const [draft, setDraft] = useState(saved);
  const [justSaved, flash] = useSavedFlash();
  useEffect(() => setDraft(saved), [saved]);
  const dirty = draft.trim() !== saved;

  return (
    <SettingsSection
      title="Strandly context"
      description="Sent with every message you send Strandly, as background about you rather than an instruction."
    >
      <Block>
        <TextField
          multiline
          aria-label="What Strandly should know about you"
          placeholder="For example: I maintain the Python SDK's model providers. I like short answers with links. My timezone is CET."
          value={draft}
          onChange={(v) => setDraft(v.slice(0, USER_CONTEXT_MAX_CHARS))}
        />
        <div className={s.formFoot}>
          <span className={s.counter}>
            {draft.length} / {USER_CONTEXT_MAX_CHARS}
          </span>
          <SavedNote shown={justSaved} />
          {saved ? (
            <Button variant="ghost" onPress={() => setUserContext("")} className={s.btn}>
              Clear
            </Button>
          ) : null}
          <Button
            variant="primary"
            isDisabled={!dirty}
            onPress={() => {
              setUserContext(draft);
              flash();
            }}
            className={s.btn}
          >
            Save
          </Button>
        </div>
      </Block>
    </SettingsSection>
  );
}
