/**
 * The session list: a "Sessions" header whose menu filters it, then collapsible status groups,
 * and under each a row per session with the personality's frog, the title, a status line and a
 * status mark. One navigation tree, so arrow keys move through it and Left / Right collapse and
 * expand a group. The sidebar shows it compact; the Chats page shows it in cards with phone-sized rows.
 */
import { useState, type ReactNode } from "react";
import { IconCheck, IconChevronRight, IconDots } from "@tabler/icons-react";
import {
  Button,
  Header,
  Link,
  Menu,
  MenuItem,
  MenuSection,
  MenuTrigger,
  NavigationTree,
  NavigationTreeItem,
  NavigationTreeItemContent,
  Popover,
  type Key,
} from "react-aria-components";
import { relTime, relTimeAgo } from "../lib/format";
import { sessionLink } from "../lib/links";
import { Frog, IconButton, personality } from "../ui";
import {
  isDefaultFilter,
  SHOW_OPTIONS,
  SOURCE_OPTIONS,
  type ChatGroup,
  type ChatRowModel,
  type RowStatus,
  type SessionFilter,
} from "./chatList";
import { setFilter, updateCollapsed, useCollapsed, useFilter } from "./chatListPrefs";
import classes from "./ChatTree.module.css";

/** Rows a group shows before "Show more". */
const GROUP_LIMIT = 8;

/** What a non-default filter keeps, in words: "Everyone · Slack". */
export function filterSummary(filter: SessionFilter): string {
  const parts = [
    filter.show === "everyone" ? "Everyone" : "",
    filter.source === "all" ? "" : (SOURCE_OPTIONS.find((o) => o.value === filter.source)?.label ?? ""),
  ];
  return parts.filter(Boolean).join(" · ");
}

function FilterSection<T extends string>({
  title,
  options,
  value,
  onChange,
}: {
  title: string;
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (next: T) => void;
}) {
  return (
    <MenuSection
      className={classes.menuSection}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={(keys) => {
        const next = [...keys][0];
        if (next !== undefined) onChange(String(next) as T);
      }}
    >
      <Header className={classes.menuHead}>{title}</Header>
      {options.map((o) => (
        <MenuItem key={o.value} id={o.value} textValue={o.label} className={classes.menuItem}>
          {({ isSelected }) => (
            <>
              <span>{o.label}</span>
              {isSelected ? <IconCheck size={16} stroke={2.2} className={classes.menuCheck} aria-hidden /> : null}
            </>
          )}
        </MenuItem>
      ))}
    </MenuSection>
  );
}

/** "Sessions" with the filter menu on its right; a non-default filter shows its summary. */
export function SessionsHeader({ variant = "sidebar", children }: { variant?: "sidebar" | "page"; children?: ReactNode }) {
  const filter = useFilter();
  const summary = isDefaultFilter(filter) ? "" : filterSummary(filter);
  const Heading = variant === "page" ? "h1" : "h2";
  return (
    <div className={`${classes.head} ${classes[`${variant}Head`]}`}>
      <Heading className={classes.heading}>Sessions</Heading>
      {summary ? <span className={classes.summary}>{summary}</span> : null}
      <MenuTrigger>
        <IconButton label={summary ? `Filter sessions, showing ${summary}` : "Filter sessions"} className={classes.filterBtn}>
          <IconDots size={18} stroke={1.8} />
          {summary ? <span className={classes.filterDot} aria-hidden /> : null}
        </IconButton>
        <Popover placement={variant === "page" ? "bottom end" : "bottom start"} className={classes.popover}>
          <Menu aria-label="Filter sessions" className={classes.menu}>
            <FilterSection title="Show" options={SHOW_OPTIONS} value={filter.show} onChange={(show) => setFilter({ show })} />
            <FilterSection title="Source" options={SOURCE_OPTIONS} value={filter.source} onChange={(source) => setFilter({ source })} />
          </Menu>
        </Popover>
      </MenuTrigger>
      {children ? <span className={classes.headEnd}>{children}</span> : null}
    </div>
  );
}

/** The mark at the row's end: what the status line says, as a shape. */
export function RowMark({ status }: { status: RowStatus }) {
  if (status.kind === "working") return <span className={classes.spinner} aria-hidden />;
  if (status.kind === "done")
    return (
      <span className={`${classes.mark} ${classes.done}`} aria-hidden>
        <IconCheck size={14} stroke={2.4} />
      </span>
    );
  return <span className={`${classes.mark} ${classes.dot} ${classes[status.kind]}`} aria-hidden />;
}

function statusLine(row: ChatRowModel): string {
  const at = row.status.kind === "working" ? "" : relTime(row.session.last_activity ?? undefined);
  return at ? `${row.status.label} · ${at}` : row.status.label;
}

/** The row's name for screen readers: title, status and when. */
export function rowLabel(row: ChatRowModel): string {
  const at = row.status.kind === "working" ? "" : relTimeAgo(row.session.last_activity ?? undefined);
  return [row.title, row.status.label, at].filter(Boolean).join(", ");
}

function RowContent({ row }: { row: ChatRowModel }) {
  const voice = personality(row.session.personality);
  return (
    <>
      <Frog size={26} color={voice.color} className={classes.frog} />
      <span className={classes.text}>
        <span className={classes.title}>{row.title}</span>
        <span className={classes.status}>{statusLine(row)}</span>
      </span>
      <RowMark status={row.status} />
    </>
  );
}

export function ChatTree({
  groups,
  selectedRoute,
  variant = "sidebar",
  label,
}: {
  groups: ChatGroup[];
  selectedRoute?: string | null;
  variant?: "sidebar" | "page";
  label: string;
}) {
  const collapsed = useCollapsed();
  const [more, setMore] = useState<ReadonlySet<string>>(new Set());
  const ids = groups.map((g) => g.id);
  const expanded = new Set<Key>(ids.filter((id) => !collapsed.has(id)));
  const onExpandedChange = (keys: Set<Key>) =>
    updateCollapsed(
      ids.filter((id) => !keys.has(id)),
      ids.filter((id) => keys.has(id)),
    );

  return (
    <NavigationTree
      aria-label={label}
      className={`${classes.tree} ${classes[variant]}`}
      selectedRoute={selectedRoute}
      expandedKeys={expanded}
      onExpandedChange={onExpandedChange}
    >
      {groups.map((group) => {
        const showAll = variant === "page" || more.has(group.id) || group.rows.length <= GROUP_LIMIT + 1;
        const rows = showAll ? group.rows : group.rows.slice(0, GROUP_LIMIT);
        const hidden = group.rows.length - rows.length;
        return (
          <NavigationTreeItem
            key={group.id}
            id={group.id}
            textValue={group.title}
            aria-label={`${group.title}, ${group.rows.length} ${group.rows.length === 1 ? "session" : "sessions"}`}
            className={classes.group}
          >
            <NavigationTreeItemContent>
              {({ isExpanded }) => (
                <Button slot="chevron" className={classes.groupHead}>
                  <IconChevronRight size={13} stroke={2} className={`${classes.chevron} ${isExpanded ? classes.open : ""}`} aria-hidden />
                  <span className={classes.groupTitle}>{group.title}</span>
                  <span className={classes.count}>{group.rows.length}</span>
                </Button>
              )}
            </NavigationTreeItemContent>
            {rows.map((row, i) => (
              <NavigationTreeItem
                key={row.session.session_id}
                id={row.session.session_id}
                href={sessionLink(row.session.session_id)}
                textValue={row.title}
                className={`${classes.item} ${i === 0 ? classes.first : ""} ${i === rows.length - 1 && !hidden ? classes.last : ""}`}
              >
                <NavigationTreeItemContent>
                  <Link className={classes.row} aria-label={rowLabel(row)}>
                    <RowContent row={row} />
                  </Link>
                </NavigationTreeItemContent>
              </NavigationTreeItem>
            ))}
            {hidden > 0 ? (
              <NavigationTreeItem
                id={`${group.id}:more`}
                textValue={`Show ${hidden} more`}
                className={`${classes.item} ${classes.moreItem} ${classes.last}`}
                onPress={() => setMore((m) => new Set(m).add(group.id))}
              >
                <NavigationTreeItemContent>
                  <span className={classes.more}>Show {hidden} more</span>
                </NavigationTreeItemContent>
              </NavigationTreeItem>
            ) : null}
          </NavigationTreeItem>
        );
      })}
    </NavigationTree>
  );
}
