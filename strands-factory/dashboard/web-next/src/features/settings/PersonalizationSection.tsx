/** Personalization: the free text that rides along with every chat turn (src/lib/userContext.ts). */
import { useEffect, useState, useSyncExternalStore } from "react";
import { getUserContext, setUserContext, subscribeUserContext, USER_CONTEXT_MAX_CHARS } from "../../lib/userContext";
import { Button, TextField } from "../../ui";
import { Block, Group, SavedNote, useSavedFlash } from "./parts";
import s from "./settings.module.css";

export function PersonalizationSection() {
  const saved = useSyncExternalStore(subscribeUserContext, getUserContext, () => "");
  const [draft, setDraft] = useState(saved);
  const [justSaved, flash] = useSavedFlash();
  useEffect(() => setDraft(saved), [saved]);
  const dirty = draft.trim() !== saved;

  return (
    <Group>
      <Block>
        <TextField
          multiline
          rows={6}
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
            <Button variant="ghost" onPress={() => setUserContext("")}>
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
          >
            Save
          </Button>
        </div>
      </Block>
    </Group>
  );
}
