/**
 * A new chat: the frog in the chosen personality's color, one question, and the composer with the
 * personality and model chips. Sending mints the session and opens it with the first message.
 */
import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { IconChevronLeft } from "@tabler/icons-react";
import { useUser } from "../../auth/auth";
import { Composer } from "../../components/AgentChatComposer";
import { ModelPicker } from "../../components/ModelPicker";
import { ROUTES } from "../../lib/links";
import { loadModelSelection, saveModelSelection, type ModelSelection } from "../../lib/modelChoice";
import { useBack } from "../../lib/useBack";
import { DEFAULT_PERSONALITY, Frog, IconButton, personality, type PersonalityId } from "../../ui";
import { startNewChat } from "./newChat";
import { PersonalityPicker } from "./PersonalityPicker";
import { useIsPhone } from "./useIsPhone";
import classes from "./newChat.module.css";

export function NewChatPage() {
  const navigate = useNavigate();
  const user = useUser();
  const phone = useIsPhone();
  const goBack = useBack(ROUTES.chats);
  const [text, setText] = useState("");
  const [persona, setPersona] = useState<PersonalityId>(DEFAULT_PERSONALITY);
  const [selection, setSelection] = useState<ModelSelection>(loadModelSelection);
  const current = personality(persona);

  const pickModel = (next: ModelSelection) => {
    setSelection(next);
    saveModelSelection(next);
  };
  const send = () => {
    const message = text.trim();
    if (!message) return;
    startNewChat(navigate, user.login, { message, personality: persona });
  };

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
        <div className={classes.composer}>
          <Composer
            value={text}
            onChange={setText}
            onSend={send}
            placeholder={`Message ${current.name}…`}
            canSend={!!text.trim()}
            autoFocus={!phone}
            tools={
              <>
                <PersonalityPicker value={persona} onChange={setPersona} variant="chip" />
                <ModelPicker selection={selection} onChange={pickModel} />
              </>
            }
          />
        </div>
      </div>
    </div>
  );
}
