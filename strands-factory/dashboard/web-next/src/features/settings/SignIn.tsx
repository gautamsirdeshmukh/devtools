/**
 * The full-page sign-in screen, and the gate that shows it in place of the app while portal
 * sign-in (Cognito) is on and nobody is signed in, since every Strandly API call would fail then.
 */
import type { ReactNode } from "react";
import { useAuth } from "../../auth/AuthContext";
import { Button, Frog, Wordmark } from "../../ui";
import s from "./SignIn.module.css";

export function SignIn() {
  const { login } = useAuth();
  return (
    <main className={s.page}>
      <div className={s.stack}>
        <Frog size={64} />
        <h1 className={s.title}>
          <Wordmark height={22} />
        </h1>
        <p className={s.lede}>Sign in to chat with Strandly and see what needs you.</p>
        <Button variant="primary" onPress={login} className={s.button}>
          Sign in
        </Button>
      </div>
    </main>
  );
}

/** Renders `children`, or the sign-in screen when sign-in is on and nobody is signed in. */
export function SignInGate({ children }: { children: ReactNode }) {
  const { enabled, authenticated } = useAuth();
  return enabled && !authenticated ? <SignIn /> : <>{children}</>;
}
