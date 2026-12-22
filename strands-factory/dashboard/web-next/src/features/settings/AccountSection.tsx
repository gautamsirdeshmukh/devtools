/**
 * Account: the portal sign-in (Cognito, for the Strandly API), one GitHub card (the connection,
 * where the portal searches, and the login sent as the person hint), and installing the portal as an app.
 */
import { IconDownload, IconUser } from "@tabler/icons-react";
import { useAuth } from "../../auth/AuthContext";
import { useInstallPrompt } from "../../lib/useInstallPrompt";
import { Button, StatusPill } from "../../ui";
import { GitHubCard } from "./GitHubConnection";
import { Group, Row } from "./parts";
import s from "./settings.module.css";

export function AccountSection() {
  return (
    <>
      <Group title="Sign-in">
        <SignInRow />
      </Group>
      <Group title="GitHub" bare>
        <GitHubCard />
      </Group>
      <InstallGroup />
    </>
  );
}

function SignInRow() {
  const { enabled, authenticated, identity, login, logout } = useAuth();
  const tile = (
    <span className={s.tile}>
      <IconUser size={18} stroke={1.7} aria-hidden />
    </span>
  );
  if (!enabled) return <Row lead={tile} title="No sign-in" sub="This portal runs without sign-in, as on a laptop or in demo mode." />;
  if (!authenticated) {
    return <Row lead={tile} title="Not signed in" sub="Sign in to chat with Strandly and see your runs." end={<Button variant="primary" onPress={login}>Sign in</Button>} />;
  }
  const who = identity?.email || identity?.username || "";
  return (
    <Row
      stack
      lead={
        <span className={`${s.tile} ${s.avatar}`} aria-hidden>
          {(who.match(/[\p{L}\p{N}]/u)?.[0] ?? "?").toUpperCase()}
        </span>
      }
      title={who || "Your portal account"}
      sub="Signed in to this portal"
      end={<Button onPress={logout}>Sign out</Button>}
    />
  );
}

function InstallGroup() {
  const { canInstall, install, installed } = useInstallPrompt();
  if (!installed && !canInstall) return null;
  return (
    <Group title="App">
      {installed ? (
        <Row title={<>Strandly app <StatusPill status="done">Installed</StatusPill></>} sub="Strandly is running as an app on this device." />
      ) : (
        <Row
          stack
          title="Install app"
          sub="Open Strandly from your dock or home screen. On Android, GitHub links you share open in it."
          end={
            <Button icon={<IconDownload size={16} stroke={1.8} aria-hidden />} onPress={install}>
              Install
            </Button>
          }
        />
      )}
    </Group>
  );
}
