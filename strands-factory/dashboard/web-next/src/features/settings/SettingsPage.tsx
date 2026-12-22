/**
 * Settings: a short list of sections and one panel at a time, each at `/settings/<section>`. Wide
 * screens show the list beside the panel and open the first section at `/settings`; on phones the
 * list is the Settings screen and a section pushes its panel. Every value lives in this browser;
 * the GitHub token never reaches the dashboard API.
 */
import { useEffect, useRef, type ComponentType } from "react";
import { Link, Navigate, useLocation, useNavigate, useParams } from "react-router-dom";
import {
  IconAdjustmentsHorizontal,
  IconBrandGithub,
  IconChevronLeft,
  IconChevronRight,
  IconCircleHalf2,
  IconNotes,
  IconUserCircle,
  type IconProps,
} from "@tabler/icons-react";
import { useGitHub } from "../../github/GitHubContext";
import { useIsPhone } from "../../lib/useIsPhone";
import { ThemeToggle } from "../../ui/ThemeToggle";
import { AccountSection } from "./AccountSection";
import { AdvancedSection } from "./AdvancedSection";
import { AppearanceSection } from "./AppearanceSection";
import { ContextSection } from "./ContextSection";
import { GitHubSection } from "./GitHubSection";
import { FIRST_SECTION, SECTIONS, sectionFromPath, sectionInfo, settingsPath, type SectionId } from "./sections";
import { tokenState } from "./settings";
import s from "./settings.module.css";

const ICONS: Record<SectionId, ComponentType<IconProps>> = {
  github: IconBrandGithub,
  appearance: IconCircleHalf2,
  account: IconUserCircle,
  context: IconNotes,
  advanced: IconAdjustmentsHorizontal,
};

const PANELS: Record<SectionId, ComponentType> = {
  github: GitHubSection,
  appearance: AppearanceSection,
  account: AccountSection,
  context: ContextSection,
  advanced: AdvancedSection,
};

/** Marks a push from the section list, so a phone's back chevron can return to it. */
const FROM_LIST = { fromSettingsList: true };

export function SettingsPage() {
  const { "*": rest } = useParams();
  const at = sectionFromPath(rest);
  const phone = useIsPhone();
  const scroller = useRef<HTMLDivElement>(null);
  useEffect(() => {
    scroller.current?.scrollTo({ top: 0 });
  }, [at]);
  if (at === null) return <Navigate to={settingsPath()} replace />;

  const index = at === "index";
  const current = index ? FIRST_SECTION : at;
  const showList = !phone || index;
  const showPanel = !phone || !index;
  const info = sectionInfo(current);
  const Panel = PANELS[current];

  return (
    <div ref={scroller} className={`${s.page} ${index ? s.atIndex : s.atSection}`}>
      <div className={s.inner}>
        <header className={s.head}>
          {phone && !index ? <BackToList /> : null}
          <h1 className={phone && !index ? s.hidden : s.title}>Settings</h1>
          <ThemeToggle place="header" />
        </header>
        <div className={s.split}>
          {showList ? (
            <nav className={s.nav} aria-label="Settings sections">
              <ul className={s.list}>
                {SECTIONS.map((section) => (
                  <li key={section.id}>
                    <SectionLink id={section.id} title={section.title} current={!phone && current === section.id} />
                  </li>
                ))}
              </ul>
              <p className={s.version}>Strandly portal {__APP_VERSION__}</p>
            </nav>
          ) : null}
          {showPanel ? (
            <section className={s.panel} aria-labelledby="settings-panel-title">
              <div className={s.panelHead}>
                <h2 id="settings-panel-title">{info.title}</h2>
                <p>{info.description}</p>
              </div>
              <Panel />
            </section>
          ) : null}
        </div>
      </div>
    </div>
  );
}

function SectionLink({ id, title, current }: { id: SectionId; title: string; current: boolean }) {
  const Icon = ICONS[id];
  return (
    <Link to={settingsPath(id)} state={FROM_LIST} className={s.item} aria-current={current ? "page" : undefined}>
      <span className={s.itemIcon}>
        <Icon size={18} stroke={1.7} aria-hidden />
      </span>
      <span className={s.itemLabel}>{title}</span>
      {id === "github" ? <GitHubState /> : null}
      <IconChevronRight size={17} stroke={1.8} className={s.chevron} aria-hidden />
    </Link>
  );
}

/** GitHub's row states whether a token works, in words beside a dot. */
function GitHubState() {
  const state = tokenState(useGitHub());
  if (state === "checking") return null;
  const label = { connected: "Connected", expired: "Reconnect", rejected: "Check token", none: "Not connected", demo: "Demo" }[state];
  const tone = state === "connected" ? s.dotDone : state === "expired" || state === "rejected" ? s.dotNeeds : "";
  return (
    <span className={s.itemState}>
      {tone ? <span className={`${s.dot} ${tone}`} aria-hidden /> : null}
      {label}
    </span>
  );
}

/** "‹ Settings": back to the list when the panel was opened from it, else to the list's path. */
function BackToList() {
  const navigate = useNavigate();
  const fromList = Boolean((useLocation().state as typeof FROM_LIST | null)?.fromSettingsList);
  return (
    <Link
      to={settingsPath()}
      className={s.back}
      onClick={(e) => {
        if (!fromList || e.metaKey || e.ctrlKey || e.shiftKey) return;
        e.preventDefault();
        navigate(-1);
      }}
    >
      <IconChevronLeft size={22} stroke={1.8} aria-hidden />
      Settings
    </Link>
  );
}
