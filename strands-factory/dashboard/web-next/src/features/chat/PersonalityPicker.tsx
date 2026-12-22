/**
 * Who you are talking to: the frog and name at the top of a chat, opening the preset
 * personalities (a menu on wide screens, a bottom sheet on phones). A change applies from the
 * next message.
 */
import { useState } from "react";
import { IconCheck, IconChevronDown } from "@tabler/icons-react";
import {
  Button as AriaButton,
  ListBox,
  ListBoxItem,
  Menu as AriaMenu,
  MenuItem,
  MenuTrigger,
  Popover,
} from "react-aria-components";
import { Frog, PERSONALITIES, personality, Sheet, type PersonalityId } from "../../ui";
import { isPersonalityId } from "./personality";
import { useIsPhone } from "../../lib/useIsPhone";
import classes from "./PersonalityPicker.module.css";

const FOOT = "Changes the voice from your next message.";

export function PersonalityPicker({
  value,
  onChange,
  variant = "header",
}: {
  value: PersonalityId;
  onChange: (next: PersonalityId) => void;
  /** `header`: the chat's title control. `chip`: a small chip in a composer. */
  variant?: "header" | "chip";
}) {
  const phone = useIsPhone();
  const [sheetOpen, setSheetOpen] = useState(false);
  const current = personality(value);
  const pick = (key: unknown) => {
    const id = String(key);
    if (isPersonalityId(id)) onChange(id);
  };

  const trigger = (
    <AriaButton
      className={`${classes.trigger} ${classes[variant]}`}
      aria-label={`Personality: ${current.name}`}
      onPress={phone ? () => setSheetOpen(true) : undefined}
    >
      <Frog color={current.color} size={variant === "header" ? 22 : 16} />
      <span className={classes.name}>{current.name}</span>
      <IconChevronDown size={14} stroke={1.8} className={classes.chevron} aria-hidden />
    </AriaButton>
  );

  if (phone) {
    return (
      <>
        {trigger}
        <Sheet isOpen={sheetOpen} onOpenChange={setSheetOpen} title="Talk to">
          <ListBox
            aria-label="Personality"
            selectionMode="single"
            disallowEmptySelection
            selectedKeys={[value]}
            onSelectionChange={(keys) => {
              if (keys !== "all") pick([...keys][0]);
              setSheetOpen(false);
            }}
            className={classes.list}
          >
            {PERSONALITIES.map((p) => (
              <ListBoxItem key={p.id} id={p.id} textValue={p.name} className={`${classes.item} ${classes.sheetItem}`}>
                <Frog color={p.color} size={30} />
                <span className={classes.text}>
                  <b>{p.name}</b>
                  <small>{p.description}</small>
                </span>
                <IconCheck size={18} stroke={2.2} className={classes.check} aria-hidden />
              </ListBoxItem>
            ))}
          </ListBox>
          <p className={classes.foot}>{FOOT}</p>
        </Sheet>
      </>
    );
  }

  return (
    <MenuTrigger>
      {trigger}
      <Popover placement={variant === "header" ? "bottom" : "top start"} offset={8} className={classes.popover}>
        <AriaMenu
          aria-label="Personality"
          selectionMode="single"
          selectedKeys={[value]}
          onAction={pick}
          className={classes.list}
        >
          {PERSONALITIES.map((p) => (
            <MenuItem key={p.id} id={p.id} textValue={p.name} className={classes.item}>
              <Frog color={p.color} size={30} />
              <span className={classes.text}>
                <b>{p.name}</b>
                <small>{p.description}</small>
              </span>
              <IconCheck size={18} stroke={2.2} className={classes.check} aria-hidden />
            </MenuItem>
          ))}
        </AriaMenu>
        <p className={classes.foot}>{FOOT}</p>
      </Popover>
    </MenuTrigger>
  );
}
