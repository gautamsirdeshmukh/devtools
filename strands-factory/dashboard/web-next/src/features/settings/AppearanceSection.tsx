/**
 * Appearance: light, dark or the system's; the color theme, as small previews in the current
 * mode; the accent; interface and code fonts; chat and code text sizes; a live preview; and
 * installing the portal as an app. Every choice is this browser's and applies at once.
 */
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { IconCheck, IconChevronDown, IconDownload, IconList } from "@tabler/icons-react";
import {
  Button as AriaButton,
  ListBox,
  ListBoxItem,
  Radio,
  RadioGroup,
  ToggleButton,
  ToggleButtonGroup,
} from "react-aria-components";
import { setColorScheme, setLook, useColorScheme, useLook, type ColorScheme, type Look } from "../../lib/colorScheme";
import { useInstallPrompt } from "../../lib/useInstallPrompt";
import { Button, Card, Frog, Segmented, Sheet, StatusPill, TextField } from "../../ui";
import {
  FONT_OPTIONS,
  SYSTEM_MONO,
  SYSTEM_UI,
  canListFonts,
  differsFromSystem,
  familyChoice,
  familyOf,
  fontStack,
  isInstalled,
  listInstalledFamilies,
  type FontKind,
} from "../../ui/fonts";
import { FAMILIES, THEMES, adjustsAccent, ownAccent, themeTokens, type Theme } from "../../ui/palettes";
import { Stepper } from "../../ui/Stepper";
import { SIZE_RANGES, STANDARD_SIZES, chatIsStandard, codeIsStandard, multiple, px, type TextSizes } from "../../ui/textSizes";
import { Row } from "./parts";
import a from "./appearance.module.css";
import s from "./settings.module.css";

const MODES: readonly { value: ColorScheme; label: string }[] = [
  { value: "auto", label: "System" },
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
];

export function AppearanceSection() {
  const id = useId();
  const look = useLook();
  const { colorScheme } = useColorScheme();
  const sizes = look.sizes;
  const setSizes = (patch: Partial<TextSizes>) => setLook({ sizes: { ...sizes, ...patch } }, { fade: false });

  return (
    <section className={s.section} aria-labelledby={id}>
      <div className={s.sectionHead}>
        <h2 id={id}>Appearance</h2>
        <p>How Strandly looks on this device.</p>
      </div>

      <Group title="Look">
        <Row
          stack
          title="Mode"
          sub="Light, dark, or follow your device"
          end={
            <div className={a.segmented}>
              <Segmented label="Mode" options={MODES} value={colorScheme} onChange={setColorScheme} />
            </div>
          }
        />
        <div className={`${s.block} ${a.themeBlock}`}>
          <div className={s.rowText}>
            <div className={s.rowTitle}>Theme</div>
            <p className={s.rowSub}>Colors for every screen, in light and dark</p>
          </div>
          <ThemePicker look={look} />
        </div>
        <Row title="Accent color" sub={accentDetail(look)} end={<AccentControl look={look} />} />
      </Group>

      <Group title="Text">
        <Row stack title="Interface font" sub={fontDetail(look.interfaceFont, "Menus, chats and labels")} end={<FontPicker kind="interface" look={look} />} />
        <Row stack title="Code font" sub={fontDetail(look.codeFont, "Code, diffs and tool output")} end={<FontPicker kind="code" look={look} />} />
      </Group>

      <Group
        title="Chat text"
        action={chatIsStandard(sizes) ? null : <Reset label="Reset chat text" onPress={() => setSizes({ chat: STANDARD_SIZES.chat, chatLeading: STANDARD_SIZES.chatLeading })} />}
      >
        <Row title="Text size" sub="Messages and the composer" end={<SizeStepper label="Chat text size" field="chat" sizes={sizes} onChange={setSizes} format={px} />} />
        <Row
          title="Line height"
          sub="The space each line of a message takes, as a multiple of its size"
          end={<SizeStepper label="Chat line height" field="chatLeading" sizes={sizes} onChange={setSizes} format={multiple} />}
        />
      </Group>

      <Group
        title="Code"
        action={codeIsStandard(sizes) ? null : <Reset label="Reset code" onPress={() => setSizes({ code: STANDARD_SIZES.code, codeLeading: STANDARD_SIZES.codeLeading })} />}
      >
        <Row title="Code size" sub="Code blocks, diffs and tool output" end={<SizeStepper label="Code size" field="code" sizes={sizes} onChange={setSizes} format={px} />} />
        <Row
          title="Line height"
          sub="Line spacing in code blocks, diffs and tool output"
          end={<SizeStepper label="Code line height" field="codeLeading" sizes={sizes} onChange={setSizes} format={multiple} />}
        />
      </Group>

      <Group title="Preview">
        <Preview />
      </Group>

      <InstallGroup />
    </section>
  );
}

/** A titled group: a small heading (with an optional action at its right) over a card of rows. */
function Group({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  const id = useId();
  return (
    <section className={a.group} aria-labelledby={id}>
      <div className={a.groupHead}>
        <h3 id={id}>{title}</h3>
        {action}
      </div>
      <Card padded={false}>{children}</Card>
    </section>
  );
}

function Reset({ label, onPress }: { label: string; onPress: () => void }) {
  return (
    <AriaButton className={a.reset} aria-label={label} onPress={onPress}>
      Reset
    </AriaButton>
  );
}

// Theme

const TILE_MIN = 88;
const TILE_MAX = 112;
const TILE_GAP = 14;

/** How many tiles fit across `width`, and how wide each is so a full row spans it. */
function tileLayout(width: number): { fit: number; tile: number } {
  const fit = Math.max(1, Math.floor((width + TILE_GAP) / (TILE_MIN + TILE_GAP)));
  return { fit, tile: Math.min(TILE_MAX, (width - (fit - 1) * TILE_GAP) / fit) };
}

/** Columns for `count` tiles in rows as even as they can be: eight in two rows go four and four. */
function columns(count: number, fit: number): number {
  const rows = Math.ceil(count / Math.min(fit, count));
  return Math.ceil(count / rows);
}

/**
 * The themes by family, each a small window in its palette for the mode in use. A radio group:
 * the arrow keys move the choice through every theme in order, and each family is a named group.
 */
function ThemePicker({ look }: { look: Look }) {
  const { resolved } = useColorScheme();
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(620);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    setWidth(el.clientWidth);
    const ro = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const { fit, tile } = tileLayout(width);
  const base = useId();

  return (
    <div ref={ref} className={a.themesWrap}>
      <RadioGroup aria-label="Theme" value={look.theme} onChange={(theme) => setLook({ theme })} className={a.themes} style={{ "--tile": `${tile}px` } as CSSProperties}>
        {FAMILIES.map((family) => {
          const themes = THEMES.filter((t) => t.family === family.id);
          const wide = themes.length > 2;
          return (
            <div key={family.id} role="group" aria-labelledby={`${base}-${family.id}`} className={`${a.family} ${wide ? a.wide : ""}`}>
              <div id={`${base}-${family.id}`} className={a.familyTitle}>
                {family.title}
              </div>
              <div className={a.tiles} style={{ gridTemplateColumns: `repeat(${wide ? columns(themes.length, fit) : themes.length}, var(--tile))` }}>
                {themes.map((t) => (
                  <ThemeTile key={t.id} theme={t} dark={resolved === "dark"} accent={look.accent} />
                ))}
              </div>
            </div>
          );
        })}
      </RadioGroup>
    </div>
  );
}

function ThemeTile({ theme, dark, accent }: { theme: Theme; dark: boolean; accent: string | null }) {
  const t = themeTokens(theme.id, dark, accent);
  return (
    <Radio value={theme.id} className={a.tile}>
      <span className={a.swatch} style={{ background: t.bg }} aria-hidden title={theme.detail}>
        <span className={a.swSide} style={{ background: t.sidebar, borderColor: t.line }}>
          <i className={a.swRow} style={{ background: t["tint-strong"] }} />
          <i className={a.swLine} style={{ background: t["text-3"], width: "60%" }} />
          <i className={a.swLine} style={{ background: t["text-3"], width: "46%" }} />
        </span>
        <span className={a.swMain}>
          <i className={a.swCard} style={{ background: t.surface, boxShadow: `inset 0 0 0 1px ${t.line}` }} />
          <i className={a.swLine} style={{ background: t.text, width: "78%" }} />
          <i className={a.swLine} style={{ background: t["text-2"], width: "58%" }} />
          <i className={a.swButton} style={{ background: t["brand-strong"] }} />
        </span>
      </span>
      <span className={a.tileName}>
        {theme.label}
        <span className={a.hidden}>, {theme.detail}</span>
      </span>
    </Radio>
  );
}

// Accent

function accentDetail(look: Look): string {
  if (!look.accent) return "The theme’s own, for links, buttons, your messages and selection";
  const moved = adjustsAccent(look.theme, look.accent);
  if (moved.dark && moved.light) return "Adjusted in light and dark mode so text in it stays readable";
  if (moved.dark) return "Lightened in dark mode so text in it stays readable";
  if (moved.light) return "Darkened in light mode so text in it stays readable";
  return "Links, buttons, your messages and selection";
}

/**
 * Theme's Own while a custom accent is set, then a color well. The well streams colors as it's
 * dragged; each applies once the stream pauses, and picking the theme's own clears the custom one.
 */
function AccentControl({ look }: { look: Look }) {
  const { resolved } = useColorScheme();
  const own = ownAccent(look.theme, resolved === "dark");
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? look.accent ?? own;

  useEffect(() => {
    if (!draft) return;
    const t = setTimeout(() => {
      setLook({ accent: draft.toLowerCase() === own.toLowerCase() ? null : draft }, { fade: false });
      setDraft(null);
    }, 120);
    return () => clearTimeout(t);
  }, [draft, own]);

  return (
    <div className={a.accent}>
      {look.accent ? (
        <Button size="sm" className={a.ownButton} onPress={() => setLook({ accent: null }, { fade: false })}>
          Theme’s own
        </Button>
      ) : null}
      <label className={a.well} title="Choose an accent color">
        <span className={a.wellColor} style={{ background: shown }} aria-hidden />
        <input type="color" value={shown} aria-label="Accent color" onChange={(e) => setDraft(e.target.value)} />
      </label>
    </div>
  );
}

// Fonts

const installedCache = new Map<string, boolean>();
function installed(family: string): boolean {
  const known = installedCache.get(family);
  if (known !== undefined) return known;
  const found = isInstalled(family);
  installedCache.set(family, found);
  return found;
}

/** A font row's description, or (quietly) why the saved family isn't the one showing. */
function fontDetail(choice: string, detail: string): string {
  const family = familyOf(choice);
  if (!family || installed(family)) return detail;
  return `${family} isn’t installed on this device, so System is used`;
}

const SAMPLE_STACK: Record<FontKind, string> = { interface: SYSTEM_UI, code: SYSTEM_MONO };
/** Other…'s key among the choices: selected while an installed family is in use. */
const OTHER = "other";
const quoted = (family: string, kind: FontKind) => `"${family.replace(/["\\]/g, "")}", ${SAMPLE_STACK[kind]}`;

/**
 * The quick choices, each in its own font, then Other…, which asks for any family installed on
 * the device. A family picked there takes Other…'s place, in its own font.
 */
function FontPicker({ kind, look }: { kind: FontKind; look: Look }) {
  const value = kind === "interface" ? look.interfaceFont : look.codeFont;
  const family = familyOf(value);
  const [open, setOpen] = useState(false);
  const options = useMemo(() => FONT_OPTIONS[kind].filter((o) => !o.installedOnly || (o.family && differsFromSystem(o.family, kind))), [kind]);
  const set = (choice: string) => setLook(kind === "interface" ? { interfaceFont: choice } : { codeFont: choice });

  return (
    <div className={a.fonts}>
      <ToggleButtonGroup
        aria-label={kind === "interface" ? "Interface font" : "Code font"}
        selectionMode="single"
        disallowEmptySelection
        selectedKeys={[family ? OTHER : value]}
        onSelectionChange={(keys) => {
          const next = [...keys][0];
          if (next !== undefined && next !== OTHER) set(String(next));
        }}
        className={a.fontGroup}
      >
        {options.map((o) => (
          <ToggleButton key={o.id} id={o.id} className={a.chip} style={{ fontFamily: fontStack(o.id, kind) ?? SAMPLE_STACK[kind] }}>
            {o.label}
          </ToggleButton>
        ))}
        <ToggleButton
          id={OTHER}
          className={a.chip}
          style={family ? { fontFamily: quoted(family, kind) } : undefined}
          aria-label={family ? `${family}, another font on this device` : `Other ${kind} font`}
          onPress={() => setOpen(true)}
        >
          <span className={a.chipLabel}>{family ?? "Other…"}</span>
          {family ? <IconChevronDown size={13} stroke={1.8} aria-hidden /> : null}
        </ToggleButton>
      </ToggleButtonGroup>
      <OtherFont kind={kind} isOpen={open} current={family ?? ""} onClose={() => setOpen(false)} onChoose={(f) => set(familyChoice(f, kind))} />
    </div>
  );
}

/** Other…: type a family installed on this device or, where the browser can list them, pick one. */
function OtherFont({
  kind,
  isOpen,
  current,
  onClose,
  onChoose,
}: {
  kind: FontKind;
  isOpen: boolean;
  current: string;
  onClose: () => void;
  onChoose: (family: string) => void;
}) {
  const [name, setName] = useState(current);
  const [families, setFamilies] = useState<string[] | null>(null);
  const [listError, setListError] = useState(false);
  useEffect(() => {
    if (isOpen) setName(current);
  }, [isOpen, current]);
  const trimmed = name.trim();
  const found = trimmed ? installed(trimmed) : false;
  const shown = useMemo(() => {
    if (!families) return [];
    const q = trimmed.toLowerCase();
    return (q ? families.filter((f) => f.toLowerCase().includes(q)) : families).slice(0, 200);
  }, [families, trimmed]);
  const use = () => {
    if (!trimmed) return;
    onChoose(trimmed);
    onClose();
  };

  return (
    <Sheet isOpen={isOpen} onOpenChange={(o) => !o && onClose()} title={kind === "interface" ? "Other interface font" : "Other code font"}>
      <div className={a.other}>
        <TextField
          label="Font family"
          value={name}
          onChange={setName}
          placeholder={kind === "interface" ? "Inter" : "JetBrains Mono"}
          autoFocus
          autoComplete="off"
          onKeyDown={(e) => {
            if (e.key === "Enter") use();
          }}
        />
        <p className={`${a.otherStatus} ${found ? a.found : ""}`} role="status">
          {!trimmed ? (
            "The name of a font installed on this device."
          ) : found ? (
            <>
              <IconCheck size={14} stroke={2.4} aria-hidden /> Installed on this device
            </>
          ) : (
            "Not found on this device, so System would show instead."
          )}
        </p>
        <p className={a.otherSample} style={{ fontFamily: trimmed ? quoted(trimmed, kind) : SAMPLE_STACK[kind] }} aria-hidden>
          {kind === "interface" ? "The quick brown fox jumps over the lazy dog" : "for attempt in range(max_attempts):"}
        </p>
        {canListFonts() ? (
          families ? (
            <ListBox
              aria-label="Fonts on this device"
              selectionMode="single"
              selectedKeys={trimmed ? [trimmed] : []}
              onSelectionChange={(keys) => {
                const next = [...keys][0];
                if (next !== undefined) setName(String(next));
              }}
              className={a.familyList}
              renderEmptyState={() => <span className={a.otherStatus}>No font on this device matches.</span>}
            >
              {shown.map((f) => (
                <ListBoxItem key={f} id={f} textValue={f} className={a.familyItem} style={{ fontFamily: quoted(f, kind) }}>
                  {f}
                </ListBoxItem>
              ))}
            </ListBox>
          ) : (
            <Button
              size="sm"
              icon={<IconList size={15} stroke={1.8} aria-hidden />}
              className={a.listButton}
              onPress={() => {
                setListError(false);
                listInstalledFamilies()
                  .then(setFamilies)
                  .catch(() => setListError(true));
              }}
            >
              {listError ? "The browser didn’t allow the list. Try again" : "Show the fonts on this device"}
            </Button>
          )
        ) : null}
        <div className={a.otherFoot}>
          <Button variant="ghost" onPress={onClose}>
            Cancel
          </Button>
          <Button variant="primary" isDisabled={!trimmed} onPress={use}>
            Use font
          </Button>
        </div>
      </div>
    </Sheet>
  );
}

// Sizes

function SizeStepper({
  label,
  field,
  sizes,
  onChange,
  format,
}: {
  label: string;
  field: keyof TextSizes;
  sizes: TextSizes;
  onChange: (patch: Partial<TextSizes>) => void;
  format: (v: number) => string;
}) {
  const r = SIZE_RANGES[field];
  return <Stepper label={label} value={sizes[field]} min={r.min} max={r.max} step={r.step} format={format} onChange={(v) => onChange({ [field]: v })} />;
}

// Preview

/** A message, Strandly's reply with inline code and a code block, and the four statuses. */
function Preview() {
  return (
    <figure className={a.preview} aria-label="Preview of chat text, code and status colors">
      <div className={a.you}>Can you check my branch before I commit?</div>
      <div className={a.reply}>
        <Frog size={22} />
        <div className={a.replyBody}>
          <p>
            I’ll look over <code>git diff main</code> before you commit, then run the whole suite once more so nothing else broke.
          </p>
          <pre>
            <code>{"for attempt in range(max_attempts):\n    if reply := send(request):\n        return reply"}</code>
          </pre>
        </div>
      </div>
      <div className={a.statuses}>
        <StatusPill status="needs">Needs you</StatusPill>
        <StatusPill status="running">Running</StatusPill>
        <StatusPill status="done">Done</StatusPill>
        <StatusPill status="failed">Failed</StatusPill>
      </div>
    </figure>
  );
}

// App

function InstallGroup() {
  const { canInstall, install, installed: isApp } = useInstallPrompt();
  if (!isApp && !canInstall) return null;
  return (
    <Group title="App">
      {isApp ? (
        <Row title={<>App <StatusPill status="done">Installed</StatusPill></>} sub="Strandly is running as an app on this device." />
      ) : (
        <Row
          stack
          title="Install app"
          sub="Open Strandly from your dock or home screen. On Android, GitHub links you share open in it."
          end={
            <Button icon={<IconDownload size={16} stroke={1.8} aria-hidden />} onPress={install} className={a.installButton}>
              Install
            </Button>
          }
        />
      )}
    </Group>
  );
}
