/** Scope: the GitHub organizations the portal searches and the maintainers team (src/lib/scope.ts). */
import { useEffect, useId, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { Button as AriaButton, Input, Tag, TagGroup, TagList, TextField as AriaTextField } from "react-aria-components";
import { IconRefresh, IconX } from "@tabler/icons-react";
import { DEFAULT_SCOPE, getScope, resetScope, setScope, subscribeScope } from "../../lib/scope";
import { Button, TextField } from "../../ui";
import { SavedNote, SettingsSection, useSavedFlash } from "./parts";
import { addOrgs } from "./settings";
import s from "./settings.module.css";

export function ScopeSection() {
  const scope = useSyncExternalStore(subscribeScope, getScope, getScope);
  const [orgs, setOrgs] = useState<readonly string[]>(scope.orgs);
  const [mOrg, setMOrg] = useState(scope.maintainersOrg);
  const [mSlug, setMSlug] = useState(scope.maintainersTeamSlug);
  const [justSaved, flash] = useSavedFlash();
  useEffect(() => {
    setOrgs(scope.orgs);
    setMOrg(scope.maintainersOrg);
    setMSlug(scope.maintainersTeamSlug);
  }, [scope]);
  const dirty =
    orgs.join(",") !== scope.orgs.join(",") || mOrg !== scope.maintainersOrg || mSlug !== scope.maintainersTeamSlug;
  const defaults = DEFAULT_SCOPE.orgs.join(", ");

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!dirty || orgs.length === 0) return;
    setScope({ orgs: [...orgs], maintainersOrg: mOrg, maintainersTeamSlug: mSlug });
    flash();
  };

  return (
    <SettingsSection
      title="Scope"
      description="The GitHub organizations to search, and the team whose members count as maintainers."
    >
      <form className={s.block} onSubmit={onSubmit}>
        <OrgsField value={orgs} onChange={setOrgs} />
        <div className={s.pair}>
          <TextField label="Maintainers organization" value={mOrg} onChange={setMOrg} />
          <TextField label="Team slug" value={mSlug} onChange={setMSlug} />
        </div>
        <div className={s.formFoot}>
          <Button
            variant="ghost"
            icon={<IconRefresh size={15} stroke={1.8} aria-hidden />}
            onPress={() => resetScope()}
            className={s.btn}
          >
            {defaults ? `Reset to ${defaults}` : "Reset to defaults"}
          </Button>
          <SavedNote shown={justSaved} />
          <Button type="submit" variant="primary" isDisabled={!dirty || orgs.length === 0} className={s.btn}>
            Save
          </Button>
        </div>
      </form>
    </SettingsSection>
  );
}

/** Organizations as removable tags, with an input that adds on Enter, comma or space. */
function OrgsField({ value, onChange }: { value: readonly string[]; onChange: (v: readonly string[]) => void }) {
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const labelId = useId();
  const hintId = useId();
  const commit = (raw: string) => {
    const next = addOrgs(value, raw);
    if (next !== value) onChange(next);
    setDraft("");
  };

  return (
    <div className={s.field}>
      <span id={labelId} className={s.label}>
        Organizations
      </span>
      {/* A click on the box's padding focuses the input, as in a single text field. */}
      <div className={s.tagBox} onClick={(e) => e.target === e.currentTarget && inputRef.current?.focus()}>
        {value.length ? (
          <TagGroup aria-labelledby={labelId} onRemove={(keys) => onChange(value.filter((o) => !keys.has(o)))}>
            <TagList className={s.tagList}>
              {value.map((org) => (
                <Tag key={org} id={org} textValue={org} className={s.tag}>
                  {org}
                  <AriaButton slot="remove" aria-label={`Remove ${org}`} className={s.tagRemove}>
                    <IconX size={13} stroke={2.2} aria-hidden />
                  </AriaButton>
                </Tag>
              ))}
            </TagList>
          </TagGroup>
        ) : null}
        <AriaTextField
          aria-label="Add an organization"
          aria-describedby={hintId}
          value={draft}
          onChange={(v) => (/[\s,]/.test(v) ? commit(v) : setDraft(v))}
          onKeyDown={(e) => {
            if (e.key === "Enter" && draft.trim()) {
              e.preventDefault();
              commit(draft);
            } else if (e.key === "Backspace" && !draft && value.length) {
              onChange(value.slice(0, -1));
            } else {
              e.continuePropagation();
            }
          }}
          onBlur={() => draft.trim() && commit(draft)}
          className={s.tagInputField}
        >
          <Input ref={inputRef} className={s.tagInput} placeholder={value.length ? "Add another" : "Add an organization"} />
        </AriaTextField>
      </div>
      <span id={hintId} className={s.hint}>
        Press Enter or comma after each one.
      </span>
    </div>
  );
}
