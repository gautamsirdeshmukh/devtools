/**
 * The floating chat composer: an auto-growing message field over a row of controls (attach, the
 * model and personality chips, the mic, Stop while a turn runs, Send). Presentation only: the
 * chat and the new-chat page own the text, files and sending.
 */
import { useImperativeHandle, useLayoutEffect, useRef, type ClipboardEvent, type KeyboardEvent, type ReactNode, type Ref } from "react";
import { IconArrowUp, IconPlayerStopFilled, IconPlus } from "@tabler/icons-react";
import { Button as AriaButton } from "react-aria-components";
import classes from "./AgentChatComposer.module.css";

const MAX_HEIGHT = 220;

export interface ComposerProps {
  value: string;
  onChange: (next: string) => void;
  /** Enter (without Shift) and the Send button. */
  onSend: () => void;
  placeholder: string;
  canSend: boolean;
  /** The send is in flight: Send shows a spinner. */
  sending?: boolean;
  sendLabel?: string;
  /** A turn is running: Stop shows beside Send. */
  busy?: boolean;
  onStop?: () => void;
  /** Shows the attach button. */
  onAttach?: () => void;
  /** Chips after the attach button (personality, model). */
  tools?: ReactNode;
  /** The mic button. */
  voice?: ReactNode;
  /** Inside the box, above the field: attachments, the voice line, notices. */
  above?: ReactNode;
  onPaste?: (e: ClipboardEvent<HTMLTextAreaElement>) => void;
  autoFocus?: boolean;
  /** `float` (default): the page composer. `inset`: inside an embedded panel. */
  variant?: "float" | "inset";
  ref?: Ref<HTMLTextAreaElement | null>;
}

export function Composer({
  value,
  onChange,
  onSend,
  placeholder,
  canSend,
  sending,
  sendLabel = "Send",
  busy,
  onStop,
  onAttach,
  tools,
  voice,
  above,
  onPaste,
  autoFocus,
  variant = "float",
  ref,
}: ComposerProps) {
  const field = useRef<HTMLTextAreaElement>(null);
  useImperativeHandle(ref, () => field.current as HTMLTextAreaElement, []);

  // Grow with the text up to MAX_HEIGHT, then scroll.
  useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_HEIGHT)}px`;
    el.style.overflowY = el.scrollHeight > MAX_HEIGHT ? "auto" : "hidden";
  }, [value]);

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    // Enter sends, Shift+Enter inserts a newline. An IME composition's Enter is left alone.
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      onSend();
    }
  };

  return (
    <div className={`${classes.box} ${classes[variant]}`} onClick={(e) => e.target === e.currentTarget && field.current?.focus()}>
      {above ? <div className={classes.above}>{above}</div> : null}
      <textarea
        ref={field}
        className={classes.field}
        rows={1}
        value={value}
        placeholder={placeholder}
        aria-label="Message"
        onChange={(e) => onChange(e.currentTarget.value)}
        onKeyDown={onKeyDown}
        onPaste={onPaste}
        enterKeyHint="send"
        autoCapitalize="sentences"
        autoFocus={autoFocus}
      />
      <div className={classes.bar}>
        {onAttach ? (
          <AriaButton className={classes.icon} onPress={onAttach} aria-label="Attach files">
            <IconPlus size={19} stroke={1.7} />
          </AriaButton>
        ) : null}
        <div className={classes.tools}>{tools}</div>
        <div className={classes.end}>
          {voice}
          {busy && onStop ? (
            <AriaButton className={classes.stop} onPress={onStop} aria-label="Stop">
              <IconPlayerStopFilled size={13} />
            </AriaButton>
          ) : null}
          <AriaButton className={classes.send} onPress={onSend} isDisabled={!canSend} aria-label={sendLabel} aria-busy={sending || undefined}>
            {sending ? <span className={classes.spinner} aria-hidden /> : <IconArrowUp size={18} stroke={2.2} />}
          </AriaButton>
        </div>
      </div>
    </div>
  );
}
