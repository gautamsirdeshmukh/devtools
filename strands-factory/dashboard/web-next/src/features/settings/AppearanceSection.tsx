/** Appearance: light, dark or the system's choice, and installing the portal as an app. */
import type { ReactNode } from "react";
import { useMantineColorScheme, type MantineColorScheme } from "@mantine/core";
import { IconDeviceDesktop, IconDownload, IconMoon, IconSun } from "@tabler/icons-react";
import { useInstallPrompt } from "../../lib/useInstallPrompt";
import { Button, Segmented, StatusPill } from "../../ui";
import { Row, SettingsSection } from "./parts";
import s from "./settings.module.css";

const SCHEMES: readonly { value: MantineColorScheme; label: ReactNode }[] = [
  { value: "light", label: <><IconSun size={15} stroke={1.8} aria-hidden /> Light</> },
  { value: "dark", label: <><IconMoon size={15} stroke={1.8} aria-hidden /> Dark</> },
  { value: "auto", label: <><IconDeviceDesktop size={15} stroke={1.8} aria-hidden /> System</> },
];

export function AppearanceSection() {
  const { colorScheme, setColorScheme } = useMantineColorScheme();
  const { canInstall, install, installed } = useInstallPrompt();
  return (
    <SettingsSection title="Appearance" description="How Strandly looks on this device.">
      <Row
        stack
        title="Theme"
        sub="System follows your device's light or dark setting."
        end={
          <div className={s.segmented}>
            <Segmented label="Theme" options={SCHEMES} value={colorScheme} onChange={setColorScheme} />
          </div>
        }
      />
      {installed ? (
        <Row
          title={<>App <StatusPill status="done">Installed</StatusPill></>}
          sub="Strandly is running as an app on this device."
        />
      ) : canInstall ? (
        <Row
          stack
          title="Install app"
          sub="Open Strandly from your dock or home screen. On Android, GitHub links you share open in it."
          end={
            <Button icon={<IconDownload size={16} stroke={1.8} aria-hidden />} onPress={install} className={s.btn}>
              Install
            </Button>
          }
        />
      ) : null}
    </SettingsSection>
  );
}
