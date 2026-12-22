/**
 * The composer that starts a chat (New chat and the Overview): the message, files, a voice message,
 * and the personality and model chips. The session id is minted on mount so files upload to the
 * session the first send opens; nothing reaches the server before a file is attached or the message sent.
 */
import { useEffect, useRef, useState, type ClipboardEvent } from "react";
import { useNavigate } from "react-router-dom";
import { ComposerAttachments } from "../../components/Attachments";
import { Composer } from "../../components/AgentChatComposer";
import { ModelPicker } from "../../components/ModelPicker";
import { VoiceButton, VoiceStatus } from "../../components/Voice";
import { readyToSend } from "../../lib/attachments";
import { loadModelSelection, saveModelSelection, type ModelSelection } from "../../lib/modelChoice";
import { newPortalSessionId } from "../../lib/sessionId";
import { useAttachments } from "../../lib/useAttachments";
import { useVoiceInput } from "../../lib/useVoiceInput";
import type { PersonalityId } from "../../ui";
import { startNewChat } from "./newChat";
import { PersonalityPicker } from "./PersonalityPicker";
import classes from "./newChat.module.css";

export function NewChatComposer({
  login,
  persona,
  onPersona,
  placeholder,
  autoFocus,
  className,
}: {
  login: string;
  persona: PersonalityId;
  onPersona: (next: PersonalityId) => void;
  placeholder: string;
  autoFocus?: boolean;
  className?: string;
}) {
  const navigate = useNavigate();
  const [text, setText] = useState("");
  const [selection, setSelection] = useState<ModelSelection>(loadModelSelection);
  const [minted, setMinted] = useState(() => ({ login, id: newPortalSessionId(login) }));
  const files = useAttachments(minted.id);
  const voice = useVoiceInput(files);
  const recording = voice.state.phase === "starting" || voice.state.phase === "recording";
  const uploading = files.pending.some((a) => a.status === "uploading");
  const fileInput = useRef<HTMLInputElement>(null);

  // The id names its owner, so it follows the login once that resolves, unless files already went up under it.
  const untouched = files.pending.length === 0 && voice.state.phase === "idle";
  useEffect(() => {
    if (minted.login !== login && untouched) setMinted({ login, id: newPortalSessionId(login) });
  }, [login, minted.login, untouched]);

  const canSend = readyToSend(text, files.pending) && !recording;
  const send = () => {
    if (!canSend) return;
    startNewChat(navigate, login, { message: text.trim(), personality: persona, sessionId: minted.id, attachments: files.take() });
  };
  const pickModel = (next: ModelSelection) => {
    setSelection(next);
    saveModelSelection(next);
  };
  // Pasted files attach; a paste that also carries text (a copied document) stays text.
  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const pasted = Array.from(e.clipboardData.files);
    if (pasted.length === 0 || e.clipboardData.types.includes("text/plain")) return;
    e.preventDefault();
    files.add(pasted);
  };

  return (
    <div
      className={className}
      onKeyDown={(e) => {
        // Escape cancels a recording only from the composer, and only when it is recording.
        if (e.key === "Escape" && voice.escape()) e.preventDefault();
      }}
    >
      <input
        ref={fileInput}
        type="file"
        multiple
        hidden
        onChange={(e) => {
          files.add(Array.from(e.currentTarget.files ?? []));
          e.currentTarget.value = "";
        }}
      />
      <Composer
        value={text}
        onChange={setText}
        onSend={send}
        onPaste={onPaste}
        placeholder={files.pending.length ? "Say what to do with the files…" : placeholder}
        canSend={canSend}
        sendLabel={recording ? "Send (finish the recording first)" : uploading ? "Send (waiting for uploads)" : "Send"}
        autoFocus={autoFocus}
        onAttach={() => fileInput.current?.click()}
        tools={
          <>
            <PersonalityPicker value={persona} onChange={onPersona} variant="chip" />
            <ModelPicker selection={selection} onChange={pickModel} />
          </>
        }
        voice={<VoiceButton state={voice.state} onStart={() => void voice.start()} onStop={() => voice.stop()} />}
        above={
          files.notice || voice.state.phase !== "idle" || files.pending.length ? (
            <>
              {files.notice ? (
                <div className={classes.notice} role="alert">
                  {files.notice}
                </div>
              ) : null}
              <VoiceStatus state={voice.state} onCancel={() => voice.cancel()} onDismiss={() => voice.cancel()} />
              <ComposerAttachments items={files.pending} onRemove={(id) => files.remove(id)} />
            </>
          ) : null
        }
      />
    </div>
  );
}
