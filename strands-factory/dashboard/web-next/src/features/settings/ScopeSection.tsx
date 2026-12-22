/** Where the portal searches: the GitHub organizations and the maintainers team (src/lib/scope.ts). */
import { useEffect, useId, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { Button as AriaButton, Input, Tag, TagGroup, TagList, TextField as AriaTextField } from "react-aria-components";
import { IconRefresh, IconX } from "@tabler/icons-react";
import { DEFAULT_SCOPE, getScope, resetScope, setScope, subscribeScope } from "../../lib/scope";
import { Button, TextField } from "../../ui";
import { SavedNote, useSavedFlash } from "./parts";
import { addOrgs } from "./settings";
import s from "./settings.module.css";

export function ScopeBlock() {
  const scope = useSyncExternalStore(subscribeScope, getScope, getScope);
  const [orgs, setOrgs] = useState<readonly string[]>(scope.orgs);
  const [mOrg, setMOrg] = useState(scope.maintainersOrg);
  const [mSlug, setMSlug] = useState(scope.maintainersTeamSlug);
  const [justSaved, flash] = useSavedFlash();
  const orgsLabel = useId();
  const teamLabel = useId();
  const revert = () => {
    setOrgs(scope.orgs);
    setMOrg(scope.maintainersOrg);
    setMSlug(scope.maintainersTeamSlug);
  };
  useEffect(revert, [scope]);
  const dirty =
    orgs.join(",") !== scope.orgs.join(",") || mOrg !== scope.maintainersOrg || mSlug !== scope.maintainersTeamSlug;
  const isDefault =
    scope.orgs.join(",") === DEFAULT_SCOPE.orgs.join(",") &&
    scope.maintainersOrg === DEFAULT_SCOPE.maintainersOrg &&
    scope.maintainersTeamSlug === DEFAULT_SCOPE.maintainersTeamSlug;
  const defaults = DEFAULT_SCOPE.orgs.join(", ");

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!dirty || orgs.length === 0) return;
    setScope({ orgs: [...orgs], maintainersOrg: mOrg, maintainersTeamSlug: mSlug });
    flash();
  };

  return (
    <form className={s.scopeForm} onSubmit={onSubmit}>
      <div className={s.block}>
        <div className={s.blockHead}>
          <div id={orgsLabel} className={`${s.rowTitle} ${s.headTitle}`}>
            Searches in
          </div>
          <SavedNote shown={justSaved} />
          {isDefault ? null : (
            <Button variant="ghost" size="sm" icon={<IconRefresh size={14} stroke={1.8} aria-hidden />} onPress={() => resetScope()}>
              {defaults ? `Reset to ${defaults}` : "Reset"}
            </Button>
          )}
        </div>
        <OrgsField labelId={orgsLabel} value={orgs} onChange={setOrgs} />
      </div>
      <div className={s.block}>
        <div className={s.teamRow}>
          <div className={s.rowText}>
            <div id={teamLabel} className={s.rowTitle}>
              Maintainers team
            </div>
            <p className={s.rowSub}>Its members count as maintainers.</p>
          </div>
          <div className={s.teamFields} role="group" aria-labelledby={teamLabel}>
            <TextField aria-label="Maintainers organization" placeholder="org" value={mOrg} onChange={setMOrg} autoCapitalize="none" autoCorrect="off" spellCheck={false} className={s.teamField} />
            <span className={s.slash} aria-hidden>
              /
            </span>
            <TextField aria-label="Team slug" placeholder="team" value={mSlug} onChange={setMSlug} autoCapitalize="none" autoCorrect="off" spellCheck={false} className={s.teamField} />
          </div>
        </div>
        {dirty ? (
          <div className={s.scopeFoot}>
            {orgs.length === 0 ? <span className={s.hint}>Add at least one organization.</span> : null}
            <Button variant="ghost" onPress={revert}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" isDisabled={orgs.length === 0}>
              Save
            </Button>
          </div>
        ) : null}
      </div>
    </form>
  );
}

/** Organizations as removable tags, with an input that adds on Enter, comma or space. */
function OrgsField({
  labelId,
  value,
  onChange,
}: {
  labelId: string;
  value: readonly string[];
  onChange: (v: readonly string[]) => void;
}) {
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const hintId = useId();
  const commit = (raw: string) => {
    const next = addOrgs(value, raw);
    if (next !== value) onChange(next);
    setDraft("");
  };

  return (
    <div className={s.field}>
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
        Pull requests and issues come from these organizations. Press Enter after each.
      </span>
    </div>
  );
}
