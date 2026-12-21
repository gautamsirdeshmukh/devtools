/**
 * The Overview's composer: a question for Strandly or a new task. Sending starts a new chat with
 * the chosen personality; the model choice is the chat's own saved selection.
 */
import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { useNavigate } from "react-router-dom";
import { Button as AriaButton } from "react-aria-components";
import { IconArrowUp, IconChevronDown } from "@tabler/icons-react";
import { ModelPicker } from "../../components/ModelPicker";
import { loadModelSelection, saveModelSelection, type ModelSelection } from "../../lib/modelChoice";
import { DEFAULT_PERSONALITY, Frog, Menu, PERSONALITIES, personality, type PersonalityId } from "../../ui";
import { startNewChat } from "../chat/newChat";
import classes from "./Overview.module.css";

export const COMPOSER_PLACEHOLDER = "Ask Strandly about what it's working on, or start a new task";
const MAX_HEIGHT = 220;

export function Composer({ login }: { login: string }) {
  const navigate = useNavigate();
  const [text, setText] = useState("");
  const [voice, setVoice] = useState<PersonalityId>(DEFAULT_PERSONALITY);
  const [model, setModel] = useState<ModelSelection>(() => loadModelSelection());
  const area = useRef<HTMLTextAreaElement>(null);
  const current = personality(voice);
  const canSend = text.trim().length > 0;

  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_HEIGHT)}px`;
  }, [text]);

  const send = () => {
    const message = text.trim();
    if (!message) return;
    startNewChat(navigate, login, { message, personality: voice });
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      send();
    }
  };

  return (
    <form
      className={classes.composer}
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <textarea
        ref={area}
        className={classes.composerInput}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={onKeyDown}
        placeholder={COMPOSER_PLACEHOLDER}
        aria-label="Message Strandly"
        rows={1}
      />
      <div className={classes.composerBar}>
        <Menu
          label="Personality"
          width={330}
          items={PERSONALITIES.map((p) => ({
            id: p.id,
            label: p.name,
            description: p.description,
            icon: <Frog color={p.color} size={24} />,
            selected: p.id === voice,
          }))}
          onAction={(id) => setVoice(id as PersonalityId)}
          trigger={
            <AriaButton className={classes.chip} aria-label={`Personality: ${current.name}`}>
              <Frog color={current.color} size={17} />
              <span>{current.name}</span>
              <IconChevronDown size={14} stroke={1.8} aria-hidden />
            </AriaButton>
          }
        />
        <div className={classes.modelSlot}>
          <ModelPicker
            selection={model}
            onChange={(next) => {
              setModel(next);
              saveModelSelection(next);
            }}
          />
        </div>
        <button type="submit" className={classes.send} disabled={!canSend} aria-label="Send">
          <IconArrowUp size={18} stroke={2.2} aria-hidden />
        </button>
      </div>
    </form>
  );
}
