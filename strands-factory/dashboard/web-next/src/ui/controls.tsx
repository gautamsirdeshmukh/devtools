/**
 * Form and navigation controls on React Aria Components: text fields, switches, segmented
 * controls, tabs, menus and dialogs (a centered dialog on wide screens, a bottom sheet on phones).
 * Each keeps React Aria's keyboard, focus and screen-reader behavior; styling is ui.module.css.
 */
import type React from "react";
import type { ReactNode } from "react";
import {
  Dialog,
  Input,
  Label,
  Menu as AriaMenu,
  MenuItem as AriaMenuItem,
  MenuTrigger,
  Modal,
  ModalOverlay,
  Popover,
  Switch as AriaSwitch,
  Tab,
  TabList,
  TabPanel,
  Tabs as AriaTabs,
  Text,
  TextArea as AriaTextArea,
  TextField as AriaTextField,
  ToggleButton,
  ToggleButtonGroup,
  type Key,
} from "react-aria-components";
import classes from "./controls.module.css";

export function TextField({
  label,
  description,
  error,
  multiline,
  className,
  ...rest
}: {
  label?: string;
  description?: string;
  error?: string | null;
  multiline?: boolean;
  value?: string;
  defaultValue?: string;
  onChange?: (v: string) => void;
  placeholder?: string;
  type?: string;
  autoFocus?: boolean;
  isDisabled?: boolean;
  name?: string;
  className?: string;
  maxLength?: number;
  autoComplete?: string;
  rows?: number;
  onKeyDown?: (e: React.KeyboardEvent) => void;
  "aria-label"?: string;
}) {
  const { placeholder, onKeyDown, rows = 4, ...field } = rest;
  return (
    <AriaTextField {...field} isInvalid={!!error} className={[classes.field, className].filter(Boolean).join(" ")}>
      {label ? <Label className={classes.label}>{label}</Label> : null}
      {multiline ? (
        <AriaTextArea className={classes.input} placeholder={placeholder} rows={rows} onKeyDown={onKeyDown} />
      ) : (
        <Input className={classes.input} placeholder={placeholder} onKeyDown={onKeyDown} />
      )}
      {description && !error ? <Text slot="description" className={classes.description}>{description}</Text> : null}
      {error ? <Text slot="errorMessage" className={classes.error}>{error}</Text> : null}
    </AriaTextField>
  );
}

export function Switch({
  children,
  isSelected,
  onChange,
  isDisabled,
}: {
  children?: ReactNode;
  isSelected?: boolean;
  onChange?: (v: boolean) => void;
  isDisabled?: boolean;
}) {
  return (
    <AriaSwitch isSelected={isSelected} onChange={onChange} isDisabled={isDisabled} className={classes.switch}>
      <span className={classes.track} aria-hidden>
        <span className={classes.thumb} />
      </span>
      {children}
    </AriaSwitch>
  );
}

/** A small set of mutually exclusive choices shown together (Light / Dark / System, Mine / Team). */
export function Segmented<T extends string>({
  options,
  value,
  onChange,
  label,
  fullWidth,
  className,
}: {
  options: readonly { value: T; label: ReactNode }[];
  value: T;
  onChange: (v: T) => void;
  label: string;
  /** Stretch to the container's width, segments sharing it equally. */
  fullWidth?: boolean;
  className?: string;
}) {
  return (
    <ToggleButtonGroup
      aria-label={label}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={(keys) => {
        const next = [...keys][0];
        if (next !== undefined) onChange(String(next) as T);
      }}
      className={[classes.segmented, fullWidth ? classes.segmentedFull : "", className].filter(Boolean).join(" ")}
    >
      {options.map((o) => (
        <ToggleButton key={o.value} id={o.value} className={classes.segment}>
          {o.label}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}

/** In-page tabs (Overview / Conversation / Files). For section tabs that are routes, use NavTabs. */
export function Tabs({
  tabs,
  selected,
  onChange,
  label,
}: {
  tabs: readonly { id: string; label: ReactNode; content: ReactNode }[];
  selected?: string;
  onChange?: (id: string) => void;
  label: string;
}) {
  return (
    <AriaTabs selectedKey={selected} onSelectionChange={(k: Key) => onChange?.(String(k))} className={classes.tabs}>
      <TabList aria-label={label} className={classes.tabList}>
        {tabs.map((t) => (
          <Tab key={t.id} id={t.id} className={classes.tab}>
            {t.label}
          </Tab>
        ))}
      </TabList>
      {tabs.map((t) => (
        <TabPanel key={t.id} id={t.id} className={classes.tabPanel}>
          {t.content}
        </TabPanel>
      ))}
    </AriaTabs>
  );
}

export interface MenuAction {
  id: string;
  label: ReactNode;
  /** A second line under the label. */
  description?: ReactNode;
  icon?: ReactNode;
  /** Shows a check (the current choice). */
  selected?: boolean;
  danger?: boolean;
  isDisabled?: boolean;
}

/** A button that opens a list of actions. */
export function Menu({
  trigger,
  items,
  onAction,
  label,
  placement = "bottom start",
  width,
}: {
  trigger: ReactNode;
  items: readonly (MenuAction | "separator")[];
  onAction: (id: string) => void;
  label: string;
  placement?: "bottom start" | "bottom end" | "bottom" | "top start" | "top end" | "top";
  width?: number;
}) {
  return (
    <MenuTrigger>
      {trigger}
      <Popover placement={placement} className={classes.popover} style={width ? { width } : undefined}>
        <AriaMenu aria-label={label} onAction={(k) => onAction(String(k))} className={classes.menu}>
          {items.map((it, i) =>
            it === "separator" ? (
              <AriaMenuItem key={`sep-${i}`} isDisabled className={classes.separator} aria-hidden textValue="" />
            ) : (
              <AriaMenuItem
                key={it.id}
                id={it.id}
                isDisabled={it.isDisabled}
                textValue={typeof it.label === "string" ? it.label : it.id}
                className={`${classes.menuItem} ${it.danger ? classes.danger : ""}`}
              >
                {it.icon ? <span className={classes.menuIcon}>{it.icon}</span> : null}
                <span className={classes.menuText}>
                  <span>{it.label}</span>
                  {it.description ? <small>{it.description}</small> : null}
                </span>
                {it.selected ? <span className={classes.check} aria-label="Selected">✓</span> : null}
              </AriaMenuItem>
            ),
          )}
        </AriaMenu>
      </Popover>
    </MenuTrigger>
  );
}

/**
 * A modal: centered on wide screens, a bottom sheet on phones. Controlled by `isOpen`.
 * `title` names it for screen readers and shows at the top.
 */
export function Sheet({
  isOpen,
  onOpenChange,
  title,
  children,
}: {
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  children: ReactNode;
}) {
  return (
    <ModalOverlay isOpen={isOpen} onOpenChange={onOpenChange} isDismissable className={classes.overlay}>
      <Modal className={classes.modal}>
        <Dialog aria-label={title} className={classes.dialog}>
          <div className={classes.grab} aria-hidden />
          <div className={classes.sheetTitle}>{title}</div>
          {children}
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}

/** A screen's title row: title, optional subtitle, actions on the right. */
export function PageHeader({ title, subtitle, actions }: { title: ReactNode; subtitle?: ReactNode; actions?: ReactNode }) {
  return (
    <header className={classes.pageHeader}>
      <div className={classes.pageTitles}>
        <h1>{title}</h1>
        {subtitle ? <p>{subtitle}</p> : null}
      </div>
      {actions ? <div className={classes.pageActions}>{actions}</div> : null}
    </header>
  );
}

/** What a list says when it has nothing to show, or cannot load. */
export function EmptyState({ icon, title, children, action }: { icon?: ReactNode; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className={classes.empty}>
      {icon ? <div className={classes.emptyIcon}>{icon}</div> : null}
      <b>{title}</b>
      {children ? <p>{children}</p> : null}
      {action}
    </div>
  );
}

/** A surface for grouped content. */
export function Card({ children, className, padded = true }: { children: ReactNode; className?: string; padded?: boolean }) {
  return <div className={[classes.card, padded ? classes.cardPad : "", className].filter(Boolean).join(" ")}>{children}</div>;
}

export function Spinner({ label = "Loading" }: { label?: string }) {
  return <span className={classes.spinner} role="status" aria-label={label} />;
}
