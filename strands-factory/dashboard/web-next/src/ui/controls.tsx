/**
 * Form and navigation controls on React Aria Components: text fields, selects and searchable
 * combo boxes, switches, segmented controls, tabs, menus, tooltips and dialogs (a centered dialog
 * on wide screens, a bottom sheet on phones). Each keeps React Aria's keyboard, focus and
 * screen-reader behavior; styling is controls.module.css.
 */
import type React from "react";
import { useMemo, type ReactElement, type ReactNode } from "react";
import {
  Button as AriaButton,
  ComboBox as AriaComboBox,
  Dialog,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  Menu as AriaMenu,
  MenuItem as AriaMenuItem,
  MenuTrigger,
  Modal,
  ModalOverlay,
  Popover,
  Select as AriaSelect,
  SelectValue,
  SwitchButton,
  SwitchField,
  Tab,
  TabList,
  TabPanel,
  Tabs as AriaTabs,
  Text,
  TextArea as AriaTextArea,
  TextField as AriaTextField,
  ToggleButton,
  ToggleButtonGroup,
  Tooltip,
  TooltipTrigger,
  type Key,
} from "react-aria-components";
import { IconCheck, IconChevronDown } from "@tabler/icons-react";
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
  /** For `type="number"`, `"date"` and `"time"`. */
  min?: number | string;
  max?: number | string;
  step?: number | string;
  spellCheck?: boolean;
  autoCorrect?: "on" | "off";
  autoCapitalize?: "none" | "off" | "on" | "sentences" | "words" | "characters";
  inputMode?: "none" | "text" | "decimal" | "numeric" | "tel" | "search" | "email" | "url";
  onKeyDown?: (e: React.KeyboardEvent) => void;
  "aria-label"?: string;
}) {
  const { placeholder, onKeyDown, rows = 4, min, max, step, spellCheck, autoCorrect, autoCapitalize, ...field } = rest;
  const native = { placeholder, onKeyDown, spellCheck, autoCorrect, autoCapitalize };
  return (
    <AriaTextField {...field} isInvalid={!!error} className={[classes.field, className].filter(Boolean).join(" ")}>
      {label ? <Label className={classes.label}>{label}</Label> : null}
      {multiline ? (
        <AriaTextArea className={classes.input} rows={rows} {...native} />
      ) : (
        <Input className={classes.input} min={min} max={max} step={step} {...native} />
      )}
      {description && !error ? <Text slot="description" className={classes.description}>{description}</Text> : null}
      {error ? <Text slot="errorMessage" className={classes.error}>{error}</Text> : null}
    </AriaTextField>
  );
}

export interface SelectOption<T extends string = string> {
  id: T;
  label: string;
  description?: string;
}

function OptionItem({ id, label, description }: SelectOption) {
  return (
    <ListBoxItem id={id} textValue={label} className={classes.option}>
      {({ isSelected }) => (
        <>
          <span className={classes.optionText}>
            <span>{label}</span>
            {description ? <small>{description}</small> : null}
          </span>
          {isSelected ? <IconCheck size={16} stroke={2} className={classes.optionCheck} aria-hidden /> : null}
        </>
      )}
    </ListBoxItem>
  );
}

/** One choice from a short list, in a field that looks like `TextField`. */
export function Select<T extends string>({
  label,
  description,
  value,
  onChange,
  options,
  className,
}: {
  label: string;
  description?: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly SelectOption<T>[];
  className?: string;
}) {
  return (
    <AriaSelect
      selectedKey={value}
      onSelectionChange={(k) => k !== null && onChange(String(k) as T)}
      className={[classes.field, className].filter(Boolean).join(" ")}
    >
      <Label className={classes.label}>{label}</Label>
      <AriaButton className={`${classes.input} ${classes.selectButton}`}>
        <SelectValue className={classes.selectValue} />
        <IconChevronDown size={16} stroke={1.8} aria-hidden />
      </AriaButton>
      {description ? (
        <Text slot="description" className={classes.description}>
          {description}
        </Text>
      ) : null}
      <Popover className={classes.listPopover} offset={6}>
        <ListBox className={classes.listBox}>
          {options.map((o) => (
            <OptionItem key={o.id} id={o.id} label={o.label} description={o.description} />
          ))}
        </ListBox>
      </Popover>
    </AriaSelect>
  );
}

/** One choice from a long list, searchable by typing any part of its label. */
export function ComboBox({
  label,
  value,
  onChange,
  options,
  buttonLabel,
  emptyText = "No matches",
  filter,
  className,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  options: readonly SelectOption[];
  /** Names the button that opens the list ("Show timezones"). */
  buttonLabel: string;
  emptyText?: string;
  /** Whether an option's label matches what was typed; default: contains, ignoring case. */
  filter?: (label: string, input: string) => boolean;
  className?: string;
}) {
  const items = useMemo(() => [...options], [options]);
  const current = options.find((o) => o.id === value)?.label;
  return (
    <AriaComboBox
      selectedKey={value}
      onSelectionChange={(k) => k !== null && onChange(String(k))}
      defaultItems={items}
      defaultFilter={filter ?? ((text, input) => text.toLowerCase().includes(input.trim().toLowerCase()))}
      menuTrigger="focus"
      allowsEmptyCollection
      className={[classes.field, className].filter(Boolean).join(" ")}
    >
      <Label className={classes.label}>{label}</Label>
      <div className={classes.combo}>
        {/* Selecting the chosen value on focus lets typing replace it; a search in progress is left alone. */}
        <Input
          className={`${classes.input} ${classes.comboInput}`}
          autoCorrect="off"
          spellCheck={false}
          onFocus={(e) => e.currentTarget.value === current && e.currentTarget.select()}
        />
        <AriaButton className={classes.comboButton} aria-label={buttonLabel}>
          <IconChevronDown size={16} stroke={1.8} aria-hidden />
        </AriaButton>
      </div>
      <Popover className={classes.listPopover} offset={6}>
        <ListBox className={classes.listBox} renderEmptyState={() => <div className={classes.listEmpty}>{emptyText}</div>}>
          {(item: SelectOption) => <OptionItem id={item.id} label={item.label} description={item.description} />}
        </ListBox>
      </Popover>
    </AriaComboBox>
  );
}

/** An on/off setting. Without visible `children`, pass `aria-label`. */
export function Switch({
  children,
  isSelected,
  onChange,
  isDisabled,
  "aria-label": ariaLabel,
  className,
}: {
  children?: ReactNode;
  isSelected?: boolean;
  onChange?: (v: boolean) => void;
  isDisabled?: boolean;
  "aria-label"?: string;
  className?: string;
}) {
  return (
    <SwitchField isSelected={isSelected} onChange={onChange} isDisabled={isDisabled} aria-label={ariaLabel} className={classes.switchField}>
      <SwitchButton className={[classes.switch, className].filter(Boolean).join(" ")}>
        <span className={classes.track} aria-hidden>
          <span className={classes.thumb} />
        </span>
        {children}
      </SwitchButton>
    </SwitchField>
  );
}

/** A short explanation shown while the pointer rests on, or focus is on, `children` (a Button or Link). */
export function Tip({ content, children, placement = "bottom" }: { content: ReactNode; children: ReactElement; placement?: "top" | "bottom" | "start" | "end" }) {
  return (
    <TooltipTrigger delay={350} closeDelay={100}>
      {children}
      <Tooltip placement={placement} offset={8} className={classes.tooltip}>
        {content}
      </Tooltip>
    </TooltipTrigger>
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
  /** What type-to-select matches, when `label` isn't plain text. */
  textValue?: string;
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
                textValue={it.textValue ?? (typeof it.label === "string" ? it.label : it.id)}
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
