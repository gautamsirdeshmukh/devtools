/**
 * Settings: Account, GitHub, Appearance, Strandly context and Scope, each a titled card. Every
 * value lives in this browser; the GitHub token never reaches the dashboard API.
 */
import { PageHeader } from "../../ui";
import { AccountSection } from "./AccountSection";
import { AppearanceSection } from "./AppearanceSection";
import { ContextSection } from "./ContextSection";
import { GitHubSection } from "./GitHubSection";
import { ScopeSection } from "./ScopeSection";
import s from "./settings.module.css";

export function SettingsPage() {
  return (
    <div className={s.page}>
      <div className={s.inner}>
        <PageHeader title="Settings" />
        <AccountSection />
        <GitHubSection />
        <AppearanceSection />
        <ContextSection />
        <ScopeSection />
        <p className={s.foot}>Strandly portal, version {__APP_VERSION__}</p>
      </div>
    </div>
  );
}
