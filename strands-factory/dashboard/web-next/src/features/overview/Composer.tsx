/**
 * The Overview's composer: a question for Strandly or a new task, with files and voice. Sending
 * starts a new chat with the chosen personality; the model choice is the chat's own saved selection.
 */
import { useState } from "react";
import { DEFAULT_PERSONALITY, type PersonalityId } from "../../ui";
import { NewChatComposer } from "../chat/NewChatComposer";
import classes from "./Overview.module.css";

export const COMPOSER_PLACEHOLDER = "Ask Strandly about what it's working on, or start a new task";

export function Composer({ login }: { login: string }) {
  const [voice, setVoice] = useState<PersonalityId>(DEFAULT_PERSONALITY);
  return (
    <NewChatComposer
      login={login}
      persona={voice}
      onPersona={setVoice}
      placeholder={COMPOSER_PLACEHOLDER}
      className={classes.composer}
    />
  );
}
