/**
 * Voice input in the composer: the mic button (start, then stop), and the line above the input
 * that shows the recording timer or what went wrong. See lib/voice.ts.
 */
import { IconMicrophone, IconPlayerStopFilled, IconX } from "@tabler/icons-react";
import { Button as AriaButton } from "react-aria-components";
import { formatDuration, MAX_RECORDING_SECONDS, type RecorderState } from "../lib/voice";
import classes from "./Voice.module.css";

export function VoiceButton({ state, onStart, onStop }: { state: RecorderState; onStart: () => void; onStop: () => void }) {
  const recording = state.phase === "recording";
  const label = recording ? "Stop recording and attach it" : "Record a voice message";
  return (
    <AriaButton
      className={`${classes.mic} ${recording ? classes.recording : ""}`}
      onPress={recording ? onStop : onStart}
      aria-label={label}
    >
      {recording ? <IconPlayerStopFilled size={14} /> : <IconMicrophone size={19} stroke={1.7} />}
    </AriaButton>
  );
}

export function VoiceStatus({
  state,
  onCancel,
  onDismiss,
}: {
  state: RecorderState;
  onCancel: () => void;
  onDismiss: () => void;
}) {
  if (state.phase === "starting" || state.phase === "recording") {
    return (
      <div className={classes.bar} role="group" aria-label="Voice recording">
        <span className={classes.dot} aria-hidden />
        <span role="timer" aria-live="off" className={classes.timer}>
          {state.phase === "starting"
            ? "Waiting for the microphone…"
            : `Recording ${formatDuration(state.seconds)} / ${formatDuration(MAX_RECORDING_SECONDS)}`}
        </span>
        <AriaButton className={classes.cancel} onPress={onCancel} aria-label="Discard the recording">
          Cancel
        </AriaButton>
      </div>
    );
  }
  if (state.phase !== "error") return null;
  return (
    <div className={classes.error} role="alert">
      <span>{state.message}</span>
      <AriaButton className={classes.dismiss} onPress={onDismiss} aria-label="Dismiss">
        <IconX size={14} stroke={2} />
      </AriaButton>
    </div>
  );
}
