/**
 * A new chat: the frog in the chosen personality's color, one question, and the composer with
 * files, voice and the personality and model chips. Sending opens the session with the first message.
 */
import { useState } from "react";
import { IconChevronLeft } from "@tabler/icons-react";
import { useUser } from "../../auth/auth";
import { ROUTES } from "../../lib/links";
import { useBack } from "../../lib/useBack";
import { DEFAULT_PERSONALITY, Frog, IconButton, personality, type PersonalityId } from "../../ui";
import { NewChatComposer } from "./NewChatComposer";
import { useIsPhone } from "../../lib/useIsPhone";
import classes from "./newChat.module.css";

export function NewChatPage() {
  const user = useUser();
  const phone = useIsPhone();
  const goBack = useBack(ROUTES.chats);
  const [persona, setPersona] = useState<PersonalityId>(DEFAULT_PERSONALITY);
  const current = personality(persona);

  return (
    <div className={classes.page}>
      {phone ? (
        <header className={classes.head}>
          <IconButton label="Back to chats" onPress={goBack} className={classes.back}>
            <IconChevronLeft size={22} stroke={1.8} />
          </IconButton>
          <span className={classes.headTitle}>New chat</span>
        </header>
      ) : null}
      <div className={classes.body}>
        <div className={classes.hero}>
          <Frog color={current.color} size={phone ? 56 : 64} />
          <h1>What should Strandly work on?</h1>
          <p>Ask about a PR, an issue or a failing build, or start a new task.</p>
        </div>
        <NewChatComposer
          login={user.login}
          persona={persona}
          onPersona={setPersona}
          placeholder={`Message ${current.name}…`}
          autoFocus={!phone}
          className={classes.composer}
        />
      </div>
    </div>
  );
}
