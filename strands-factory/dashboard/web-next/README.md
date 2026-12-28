# Strands Maintainer Portal (web-next)

The maintainer's workspace with the agent, which the portal calls Strandly: **Overview · Chat ·
GitHub · Schedules · Pipelines · Settings**. React 19, Vite and TypeScript (strict), with its own components on
React Aria Components; built for phones and desktops alike, installable as a PWA.

It is a standalone npm package under `dashboard/web-next/` (not wired into pytest / ruff / CDK
beyond the Dashboard stack's deploy). It is the only dashboard UI; see `dashboard/README.md` for the
API and hosting.

## Quick start

```bash
cd dashboard/web-next
npm ci
npm run dev          # http://localhost:5174, MOCK data and no sign-in by default, no backend needed
npm run typecheck    # tsc -b --noEmit
npm run build        # tsc -b (strict) + vite build → dist/ (incl. sw.js + manifest.webmanifest)
npm test             # vitest; unit tests live next to the code (*.test.ts, *.test.tsx)
npm run preview      # serve the production build (the service worker only registers on a build)
```

The check is `npm ci && npm run build && npm test` from a clean clone, so keep `package-lock.json`
in sync. `python build.py web` at the project root builds the assets the Python package ships.

## Information architecture

Routes are hash-based (`HashRouter`) so deep links survive a hard refresh on static hosting. Build
paths with `src/lib/links.ts`, never by hand. Desktops get a sidebar (New chat, Overview, GitHub,
Schedules, your 8 most recent chats, you and Settings); phones get a tab bar (Chats, Overview,
GitHub, Schedules, Settings) that hides inside a chat. Overview's item in both carries the count of
open **Needs you** items.

| Screen | Route | What it is |
|---|---|---|
| **Overview** (home) | `#/` | A greeting with a one-line summary, then a message box ("Ask Strandly about what it's working on, or start a new task") with personality and model chips; sending starts a new chat. **Needs you** holds one card per item: failing checks on your open PRs, review requests, and mentions from the last 7 days you haven't answered (from GitHub), and your chats and schedules whose last run failed (from the dashboard API). A card shows Strandly's take when the item's conversation has one, the buttons that handle it, and **Dismiss** (remembered per event for 30 days in this browser). The one-tap asks (**Ask Strandly why**, **Ask Strandly**, **Summarize for me**, **Try again**) send a fixed message to the item's own conversation with `noInterrupt` (`queue_strategy: "reject"`), so they never interrupt a running turn: a busy conversation answers `rejected` and the card says so. **Run now** starts the schedule. An acted card moves to **Strandly is working on** until its event clears (review submitted, checks pass, retry finished) or 6 hours pass. **Strandly is working on** also lists every running conversation, and **Done today** the conversations that completed today; each shows 5 rows, then "Show N more". |
| **Chat** | `#/chat`, `#/chat/:sessionId` | `#/chat` is a new chat: pick a personality and a model, then ask. Sending mints `portal-<login>-<yyyymmdd>-<rand8>` and opens it with the first message. A chat has a quiet header (Back on phones and the title on desktop, which renames in place; the personality picker; **⋯** with Copy link and Rename), the transcript and the composer (attachments, voice, the model chip, Stop). Picking a personality marks "Switched to …" in the transcript and applies from the next message; the chat keeps the choice for its session in this browser, else opens with its latest run's. A reply that links a PR or issue gets a card under it, which opens a side panel on desktop (the conversation narrows, it isn't covered) and the item's page on phones. Full screen on phones. |
| **Chats** | `#/chats` | The phone's Chats tab: **Mine** or **All**, newest activity first, one row per chat with its title, a preview (Strandly's last summary, else the ask), a status mark when running or failed, the time, and the personality's frog when it isn't the default. **Mine** = sessions carrying your login: `portal-<you>-…` by exact owner, plus any non-`gh-` id from another surface (Slack, CLI) with your login as a whole token. The search box filters the list; 3 or more characters also search past chats on the server. Paste a GitHub issue / PR URL (or `owner/repo#n`) and a row (or Enter) jumps to that item's `gh-…` chat, which shows in any scope. |
| **GitHub** | `#/pulls`, `#/pulls/:owner/:repo/:number`, `#/issues`, `#/issues/:owner/:repo/:number` (`#/github` opens Pull requests) | A **Pull requests · Issues** switch over the orgs in Settings → Scope. Lists have filter chips (PRs: All / Mine / Review requested / Strandly / Involved / Mentioned; issues: All / Involved / Assigned / Mine / Mentioned / Untriaged), search, a repository picker, Refresh and Load more; the filter persists for the tab. A PR has its header (state, checks, review decision, mergeability), **Review** / **Ask Strandly** / **Open on GitHub**, Strandly's take (the newest draft review), and **Conversation · Files · Checks** (`?tab=`). Files is a unified diff (own parser, syntax colors by file extension, a Wrap switch that starts on for phones, collapsible files, a comment box on a clicked line) with Strandly's findings under the lines they point at. **Review** opens a sheet: Approve / Request changes / Comment. An issue has its header, **Ask Strandly**, assign me, labels, close / reopen, **Open on GitHub**, Strandly's take (the newest draft triage), the body, comments and a comment box. **Ask Strandly** opens the item's `gh-…` chat with the item as `viewing`. |
| **Schedules** | `#/schedules`, `#/schedules?new`, `#/schedules/:id`, `#/schedules/:id?edit` | Strandly's scheduled jobs (`/api/schedules*`, see [dashboard/README.md](../README.md#scheduled-jobs)): each job's schedule in words, next run, last run (linked to its chat), creator, sync hint and an enabled switch; check jobs a chat armed are listed apart. `?new` (the new-schedule form) and `?edit` (a job's edit form) take the page's place as one column: the job's name as the title (renamed in place; a new job takes it from the prompt), what to do with its skill and conversation, when it runs as one sentence (Once / Every day / Every weekday / Every week / Every few hours / Custom `cron` or `rate`, a typed time, any timezone and, for a recurring job, its last day or the latest end the deployment allows) over the server's next runs, and where results go (a Slack DM to chosen people, the viewer by default; a GitHub issue / PR / discussion; only Strandly; or the current Slack target, kept) with a preview of what arrives. The pinned footer says the job, or on an edit what changes. The job page has Run now, the switch (pause / resume), Edit, Delete (in **⋯**), past runs and the revision history with revert; a deleted job keeps its history with Restore. |
| **Pipelines** | `#/pipelines`, `#/pipelines/:runId` | The factory's pipeline runs (`/api/pipelines/*`, owner only: anyone else sees an "only the owner" state). The list is newest first with pipeline, subject, trigger, status and a **Needs your decision** button on a run that waits on you. The run page opens on `?packet=<seq>`, else the packet the run waits on, else the newest; it shows the packet's verdict and headline, the items that need you (one choice each), what Approve publishes in plain words, the details (changes, checks, findings by tier, issue drafts, the drafted review, diff link) and the run's event timeline. An awaiting packet has **Approve** (confirms the publish list), **Send back** (notes required) and **Discard** (confirmed); each sends the packet's `digest`. A decision that lost the race (409) shows the one that won; a run that stopped waiting (410) says so. Packet text is agent-written: one-liners render as plain text, longer fields through `Markdown`. |
| **Settings** | `#/settings/<section>` | **Account** (portal sign-in and sign-out; the browser-only GitHub token, pasted once and checked on paste, with a link to create one on GitHub; and Details: the GitHub login this browser sends as `X-Strandly-Person` with **Use my GitHub login**, the orgs every search covers, the maintainers team, and where the data comes from), **Appearance** (Light / Dark / System, theme, accent, fonts, text sizes), **Personalization**. Old `#/settings/github`, `/context` and `/advanced` links redirect. |

With portal sign-in on (Cognito fields in `config.json`) and nobody signed in, a full-page sign-in
screen takes the app's place (`features/settings/SignIn.tsx`). Older bookmarked routes (`/today`,
`/strandly/:id`, `/sessions`, `/reviews`, `/triage`, …) redirect (`src/App.tsx`), and any unknown
route opens Overview.

### Layout

```
src/
  main.tsx                    boot: color scheme, share-target launch, service worker, providers
  App.tsx                     routes + redirects
  ui/                         the design system: tokens.css, Button, controls (TextField, Switch,
                              Segmented, Tabs, Menu, Sheet, PageHeader, EmptyState, Card, Spinner),
                              Status (StatusMark, StatusPill, Count), Frog, Wordmark, personalities,
                              Toast
  shell/                      Shell.tsx (desktop sidebar, phone tab bar, ScrollPage) and
                              needsCount.ts (the Needs you badge)
  components/                 AgentChat + AgentChatComposer + chatView.ts (the chat, windowed history),
                              tools/ (tool views), Markdown, ModelPicker, SessionTitle, Attachments,
                              Voice, FilterChips, LabelPill, NoTokenState
  features/
    overview/                 page, data.ts (Needs you and activity, pure, tested), github.ts (its one
                              GitHub query), useOverview.ts
    chat/                     chat, new chat, Chats, PersonalityPicker, linked-item cards
    strandly/                 session filters and router state that chat, Chats and the shell share
    pulls/  issues/           the GitHub section: lists, item pages, diff; data.ts (pure, tested)
    schedules/                list, job page, form; schedule.ts (pure, tested)
    pipelines/                runs list, run page, packet view and decision; pipeline.ts (pure, tested)
    settings/                 Settings sections and the sign-in screen
  github/   GitHubClient (viewer + generic graphql/rest seams + the human writes), token store,
            read cache, context, mock
  api/      PortalApi (dashboard API: sessions, chat, work-product lookups, schedules): live + mock
  auth/     Cognito sign-in, the dashboard bearer token, useUser
  lib/      links, scope, sessionId, colorScheme, userContext, person, modelChoice, format,
            chat (stream protocol), share target, voice, …
```

Feature modules own their GitHub queries (`features/<area>/data.ts` on `client.graphql` /
`client.rest`, and `features/overview/github.ts`); `src/github/client.ts` stays view-agnostic.

## Design notes

- **Tokens, not hard-coded colors.** Colors, type and radii are `--ui-*` variables in
  `src/ui/tokens.css`, including the status colors (`--ui-needs`, `--ui-failed`, `--ui-running`,
  `--ui-done`, each with `-bg`); a new component uses them, never a hex value. Muted text (`--ui-text-3`) keeps at least 4.5:1 on every surface
  it sits on. Components live in `src/ui/` on React Aria Components (keyboard, focus rings,
  labels); icons are `@tabler/icons-react`.
- **Light, dark or system.** Settings → Appearance picks one; `src/lib/colorScheme.ts` stores it in
  `localStorage`, writes the resolved scheme to `<html data-color-scheme>` (the tokens key on it)
  and to `color-scheme`, and runs before the first render, so a launch never flashes the other
  scheme. `index.html` paints the page color until then. Check every change in both schemes.
- **Phone and desktop are equal.** Below 768 px the sidebar becomes the tab bar; every screen has
  its own phone layout (checked at 390 px wide), lists are rows, not tables, and nothing scrolls
  sideways except a diff body with Wrap off. Touch targets are at least 44 by 44 px on phones, and
  fields use 16 px text so iOS doesn't zoom. The chat is `100dvh` with a safe-area composer;
  `index.html` sets `interactive-widget=resizes-content` so Android's keyboard shrinks the layout
  viewport and fixed / `100dvh` surfaces (composer, bottom sheet) rise with it. A `Sheet` is a
  dialog on desktop and a bottom sheet on phones.
- **One job per screen.** Panels open only on demand (the linked-item panel, the review sheet, the
  model chip's panel), and status is never color alone: a `StatusMark` carries a label.
- **Toasts** come from `src/ui/Toast.tsx`: `showToast` works from anywhere, even before the
  `Toaster` mounts, and announces to screen readers.
- **Back goes back.** Detail-page back buttons use `lib/useBack`: history back when react-router
  stamped an in-app entry behind us (`history.state.idx > 0`), else the section root. So PR →
  **Ask Strandly** → back lands on the PR, while a deep link or PWA launch still has somewhere to go.
- **A stored transcript renders like a live one.** The SDK stores one agent turn as several Memory
  messages (assistant text + `toolUse`; a user-role message of `toolResult`s; the follow-up).
  `chatView.foldToolTurns` folds them back into the single bubble a stream draws (results pair with
  their call by tool-use id in `groupBlocks`, never by position), on the first page and at every
  older-page seam (`prependPage`). A call with no stored result shows a dimmed dash, not a spinner.
- **Newest first, one card per item.** Lists sort by newest activity; a GitHub item gets one
  Overview card even when several reasons apply (failing checks, else review request, else mention).
- **Writes are the user's own words and decisions** (comment, review, line comment, assign, label,
  close) under the user's token. The portal never posts AI content with the user's token.
- **Voice messages are attachments.** The composer's record button attaches the recording
  (at most 5 minutes) like any file, and a message may carry only attachments. The agent hears it if
  its model accepts audio; otherwise the runtime gives it an Amazon Transcribe transcript.

## Tool views

A tool call in the chat is a one-line row (`name · preview · ✓`) that expands into its detail; a
run of more than 2 calls folds into one summary row ("6 steps · 1 failed") that expands. By
default the preview is the input JSON as `key: value` pairs and the detail is the raw input and
result. A tool with a **view** in `src/components/tools/registry.ts` gets its own preview and detail
instead: `shell` shows the directory of a leading `cd … &&` and the command as highlighted shell
with real newlines, plus the decoded output and exit code; `read` shows the file with its real line
numbers and colors; `edit` shows `old_str` → `new_str` as a diff; `write` shows the file written.

To add a view for a tool:

1. In `src/components/tools/<tool>.ts`, write `parse(input)` → the call's shape, and `preview(call)`
   → the collapsed line. Pure functions; test them in `tools.test.ts`. `parse` returns null for
   input it can't read (still streaming, another shape, over `TOOL_PARSE_MAX`), and the row keeps the
   generic view, so a view never renders something it doesn't understand.
   **Real input can be clipped**: the server cuts very long tool inputs and results, and cuts older
   ones harder in a large transcript (see the limits table), so a call can arrive as cut-off JSON
   ending in `…`. Parse with `parseToolObject`, which reads it and names the cut field, show a
   clipped field as far as it got with a note, and test with clipped input (`serverClip` in
   `tools.test.ts`), not only whole JSON.
2. In `views.tsx`, write the `Detail` component (`{ call, result? }`). Use the shared pieces there:
   `PathRow`, `CodeLines` (syntax colors, line numbers, +/- marks) and `ResultBlock`.
3. Register it in `TOOL_VIEWS`: `my_tool: defineToolView({ parse, preview, Detail })`.
4. Add a call to the bulky mock run in `src/api/mock.ts` (`BULKY_TURN`) so `npm run dev` shows it.

## Personalization (`invocationContext.userContext`)

Settings → **Personalization** is free text (at most 1500 chars, `src/lib/userContext.ts`) stored in
`localStorage`. Every chat turn the portal sends carries it as `invocationContext.userContext`,
next to `user` (your GitHub login) and `viewing` (the issue or PR the turn is about): the chat's
turns (`AgentChat`) and Overview's one-tap asks alike. The runtime already renders the whole
`invocationContext` as a labeled ambient block, so this is purely additive, with no backend change.

## Pagination & limits (the contract)

Owner's rule: *"be careful with pagination and limits, I don't want pages to bloat."* Nothing renders
an unbounded set; every list is a fixed page or a window of what was fetched.

| Surface | Fetch | Bound + how the UI says so |
|---|---|---|
| Overview | `GET /api/sessions` and `GET /api/schedules`; one GraphQL query with 3 aliased `search(first: 20)`: review requests and your open PRs (`commits(last: 1)` check counts; your own PRs also name the failed checks from `contexts(first: 50)`), and mentions updated in the last 7 days (`comments(last: 5)`, to find who mentioned you and whether you replied) | Needs you is what those pages hold, minus failed runs and mentions older than 7 days; Working on and Done today show 5 rows + "Show N more". The API is polled every 30 s and GitHub every 2 min, only while the tab is visible, and both once when it becomes visible again |
| Issues list | `search(first: 30, after:)`; rows `labels(first: 10)`, `assignees(first: 5)` | "Load more" (cursor), pages merged by `repo#number` |
| Issue detail | `comments(last: 50)` + `totalCount` + `pageInfo`; `labels(first: 20)`, `assignees(first: 10)`, repo `labels(first: 100)` | "Load N earlier comments" walks `before:` 50 at a time; a post-write refresh re-reads the newest page only and keeps loaded earlier pages |
| PRs list | `search(first: 30, after:)`; `labels(first: 10)`, `commits(last: 1)` for CI | "Load more" (cursor) |
| PR detail | `comments(last: 50)` + `reviews(last: 50)` (each `totalCount` + `pageInfo`); `latestReviews(first: 20)`, `reviewRequests(first: 10)`, `statusCheckRollup.contexts(first: 100)` | one "Load earlier comments · N not shown" walks both `before:` cursors (per connection, only while it has one) |
| PR files | REST `/pulls/:n/files?per_page=100` paged | capped at **300 files** with a "Showing the first 300" note; with more than 20 files, only those with Strandly's findings start expanded |
| PR diff syntax colors | none (`features/pulls/highlight.ts`, lowlight `common` grammars already bundled for Markdown) | each side highlighted as one document, then split per line; a side over **200 K chars** or any line over **2 000 chars** stays plain; computed once per patch (`useMemo`), only for expanded files |
| Chats | `GET /api/sessions`: fixed server window (`SESSIONS_WINDOW` = 200 ledger rows → ≤ 200 summaries; the API also pages with `?cursor=`, which Chats does not use); search `GET /api/sessions/search?q&limit=10` | renders **50** + "Show N more"; filters run on the full set, the window on the result. The sidebar shows your newest 8 |
| Chat | `GET /api/sessions/{id}?limit=50` → newest 50 + `next_cursor` + `history_boundary` | "Load older messages" (button + near-top auto-load, throttled 800 ms, stops after an error) prepends the page before the cursor with the reader's scroll position anchored; pages dedup by server message id; 409 `cursor_expired` → "History changed. Reload to see it." Server clamp 1–200; no params = the full transcript |
| Linked-item cards | GitHub `GET /repos/{repo}/issues/{n}` (read cache) per card | at most 3 per finished reply |
| Strandly's take | `GET /api/workproducts?session_id=…&limit=20` (newest-first; handler clamps to 100) | newest draft only |
| Pipelines list | `GET /api/pipelines/runs?limit=20[&cursor=]` | "Load more" (cursor), pages merged by `run_id` |
| Pipeline run | `GET /api/pipelines/runs/{id}` (events + packet summaries) + one `GET …/packets/{seq}` | the timeline shows the newest **50** events with "Show N earlier events" |
| Chat polling | `GET /api/chat?since=<seq>` deltas | never refetches the transcript |
| Tool rows in chat | none | collapsed preview reads ≤ 2 KB → 96 chars; expanded detail clipped at 32 KB with a size note; rows are `React.memo` |
| Tool input/result text (server-side) | the dashboard API clips each stored tool input and result at **16 000 chars** (`_TOOL_INPUT_LIMIT` / `_TOOL_RESULT_LIMIT` in `dashboard/api/handler.py`); once a transcript response passes **2.5 MB**, the oldest messages' tool blocks are clipped back to **600** / **1 500** (`_fit_response`). The live stream clips at **16 000** per tool input and per tool result (`_EVENT_CLIP` in `harness/src/strandly/serve/agentcore_app.py`), but a result over about 6 000 chars usually reaches it already shortened by the SDK's context manager to a `[Truncated: …]` preview (not JSON); the stored transcript has it whole. Each clip keeps the start and appends `…` | tool views read the cut JSON (`parseToolObject`) and say "… was clipped before it reached the portal"; the generic row shows the cut text as is |

No virtualization dependency: a 50–300 row window with memoized rows is fine; add one only with a
measured need.

## GitHub read cache (10 minutes)

Owner's rule: *"I don't want to see a loading screen every time I switch pages. Cache 10–15 min
unless I specifically refresh."* `src/github/readCache.ts` is a read-through TTL cache owned by the
`LiveGitHubClient` (so a token change starts empty); it lives in memory only: nothing is persisted,
and a full page reload or PWA cold start fetches again.

| | |
|---|---|
| What is cached | every GraphQL **query** and REST **GET** through the client, keyed by document + variables (key-order-stable) or by path + `accept` header: Overview's query, Issues/PRs first pages and cursor pages, issue/PR detail, earlier-comment pages, PR file pages, linked-item cards. A read whose answer depends on state the request doesn't name adds it to the key via `vary`: PR file pages are keyed by the head commit, so a diff fetched under an older head is never shown under a newer one |
| TTL / size | **`GITHUB_READ_TTL_MS` = 10 min**; at most 100 entries (oldest evicted first). Concurrent reads of one key share one request; errors are never cached |
| Bypass (`fresh: true`) | the **Refresh** button on Issues, PRs, an issue and a PR; Overview's 2-minute poll, its tab-return refetch and its Retry. After a fresh first page, that list's "Load more" pages are fetched fresh too (a cached page 2 under a just-refreshed page 1 would skip rows). Fresh results replace the cached copy |
| Invalidation | **every write through the client clears the whole cache** (comment, review, line comment, assign, label, close/reopen), so the quiet refetch after a write always hits the network and the lists reflect what you just did. Whole-cache on purpose: one label change touches the issue, every Issues search it appears in and Overview's query, and mapping writes to affected keys is exactly the bookkeeping that goes stale; writes are rare human actions, so the cost is one refetch per page visited afterwards |
| Not cached | `viewer` (token validation, once per client) and the dashboard API (`/api/*`: sessions, chat, schedules, work products), which are live by design |

Rule for new reads: call `client.graphql` / `client.rest("GET", …)` and you are cached; pass
`{ fresh: true }` only from an explicit user refresh or a poll tick, and `{ vary }` when the same
request can legitimately answer differently (a PR's files ↔ its head commit). Never cache a mutation
(`isCacheableGraphql`), and never add a second cache layer in a feature.

## PWA + hosting

- `vite-plugin-pwa` generates `manifest.webmanifest` + a Workbox `sw.js` that precaches the built
  app shell. **`config.json` is excluded from the precache and the navigation fallback**, and no
  cross-origin request (dashboard API, api.github.com, Cognito) is ever cached: Workbox only handles
  same-origin precache entries. New builds **never reload a tab on their own** (`registerType:
  "prompt"`): the new worker waits, a toast that stays until dismissed ("A new version of Strandly
  is ready." with **Reload**) offers the switch, and it also activates once every portal tab is
  closed. (autoUpdate would reload every open tab on activation and erase an unsent chat draft.)
- Icons (`public/icons/`): the strands-agents frog: `icon-192/512`, maskable variants,
  `apple-touch-icon`. `index.html` carries `theme-color` per scheme, `viewport-fit=cover` and the
  Apple web-app metas; Settings → Appearance offers the browser's install prompt where available.
- **Share target** (`share_target` in the manifest, defined once in `src/lib/shareTarget.ts`, and
  `src/lib/shareLaunch.ts`): once installed on Android (Chrome; iOS Safari has no share-target
  support), the portal is a destination in the share sheet. Share a GitHub **issue / PR** link from
  any app (Slack: long-press the link → Share; the GitHub app or Chrome: Share) → **Strandly** opens
  it on its page; a **discussion** link opens its `gh-…-disc-n` chat; anything else lands on Chats
  with a "Not a GitHub issue or PR link" toast. The launch is a GET onto the app root with
  namespaced params (`?share_url&share_text&share_title`; Android usually puts the URL in `text`),
  resolved **before the router mounts** and rewritten to the `#/…` route so a reload can't replay it.
  No server change: the query sits outside the hash route, so static hosting serves `index.html`.
- **Why share, not click:** a PWA cannot claim taps on `github.com` links. Android App Links need an
  `assetlinks.json` served *from github.com* (GitHub's own app holds that), Chrome's `scope_extensions`
  needs github.com to publish an origin association, and the manifest `handle_links` member only
  covers links inside **our** scope. We set `handle_links: "preferred"` + `launch_handler:
  navigate-existing` so *portal* URLs (a `#/pulls/…` link pasted in Slack) open the installed app and
  reuse its window. A one-tap "Open in portal" from Slack would have to come from the Slack side
  (an unfurl button on GitHub links pointing at a portal URL).
- Hosting: static assets behind CloudFront from the portal's S3 bucket, `base: "./"`
  so asset URLs are relative, `HashRouter` so no SPA rewrite rule is needed. `sw.js` and
  `manifest.webmanifest` are served from the same bucket as `index.html`.
- **Deploy the API and the frontend together**: the chat pages history with
  `GET /api/sessions/{id}?limit&before` ([transcript pagination](../README.md#opt-in-session-transcript-pagination)). A handler that ignores the
  query returns the whole transcript, which the client renders without paging.

## Mock vs. live

The data source is chosen at load time: a runtime `/config.json` next to `index.html` (written by
CDK: `dataSource`, `apiBase`, Cognito fields) overrides the build-time env
(`.env.example` → `.env`, `VITE_DATA_SOURCE=mock|live`, `VITE_API_BASE=…`). **Default is `mock`.**
`live` without an `apiBase` falls back to mock with a "Misconfigured" alert on every page
(`src/api/index.ts`). Sign-in engages only when the Cognito domain and client id are both set, so
mock runs without it.

In `mock`, `MockApi` (`src/api/mock.ts`, fixtures in `fixtures.ts`) serves a realistic day for the
demo identity, **Demo account** (`@example-maintainer`, `github/mock.ts`): their chats (one failed,
one running, one done), the team's running work and today's finished work, a weekly schedule whose
last run failed, Strandly's takes on the demo PRs, a 130-message paginated transcript for the
sessions with work products, and a streamed canned reply to any chat message, so Overview, the
chat, windowing and "Load older" all work with no backend. A run launched from the page shows as
running for 45 s, then completes, so a one-tap action moves through Working on to Done today; a
one-tap ask on a chat whose reply is still streaming answers `rejected`. Mock tool calls are mostly
whole, unlike live ones (the API clips them; see the limits table); the newest turn's long run
(`BULKY_TURN`) clips one input and one result the way the API does. Schedules are kept in memory.
Preview supports daily/weekly presets, rates and one-shots in the job's IANA timezone, including
DST transitions; the live API validates the full Scheduler expression syntax. Completed one-shots
stay completed after edits, even when given a future time: save, then explicitly Resume.

An optional browser regression exercises create / edit / preview / run / revert, stale-write
conflicts, completed-job edits, the end date, and the phone layout's 44 px targets: with Playwright
and Chromium installed separately, run `node scripts/schedules-browser.mjs` from this directory
(`PLAYWRIGHT_BROWSERS_PATH` may point to an existing browser installation). It starts its own local
Vite server on port 5187 (`SCHEDULES_BROWSER_PORT` picks another) and blocks all non-local requests.

The GitHub side in mock is the demo identity plus Overview's answers: the mock GitHub client
answers Overview's `OverviewNeedsYou` query by name (a review request, a failing check on one of
your PRs, a passing PR of yours and a recent mention) and rejects every other `graphql`/`rest`
read, so the GitHub section shows its "add a GitHub token in Settings" state and linked-item cards
show the reference alone. **A saved token always wins**: add one and GitHub goes live even while
the dashboard API is still mock.

## Auth: browser-only GitHub token

The portal authenticates the **user** with a GitHub token pasted into **Settings → GitHub**.

**HARD RULE: the token lives in the browser (`localStorage`) ONLY and is NEVER sent to the dashboard
API / server.** Every GitHub call that uses it goes browser → `https://api.github.com` directly.

The token is used for exactly three things:

1. **Identity**: the current user (login/name) from the GitHub `viewer` query; this is also what
   makes Overview, Issues and PRs *yours* (`mentions:<me>`, `author:<me>`, `review-requested:<me>`, …)
   and what `portal-<login>-…` session ids carry.
2. **Reads**: Overview's query, the org-scoped searches behind Issues and PRs, issue and PR detail,
   the PR files and the chat's linked-item cards (works for private repos, 5000/hr authenticated).
3. **Your own writes**: comments, reviews and line comments you typed yourself, assign, add/remove
   labels, close/reopen (your words and decisions, under your identity).

The token is **never** used to post AI-generated content; the agent posts through its own
credentials, and chatting with it (`/api/chat`) carries no GitHub token at all.

### Where the boundary is enforced

- `src/github/token.ts`: the only GitHub-token store (localStorage). `src/api/client.ts` does not
  import it, so the token has no path onto a dashboard-API request.
- `src/github/client.ts`: the only place the token is read for a network call; every target is
  `https://api.github.com` (GraphQL + REST). Feature queries build on its `graphql` / `rest` seams.
  Its read cache (`src/github/readCache.ts`) holds response bodies in memory only: never the token,
  never on disk.
- `src/auth/dashboardToken.ts`: the **separate** dashboard bearer seam (Cognito/JWT). `src/api/client.ts`
  attaches this and only this.
- `src/github/GitHubContext.tsx`: resolves `viewer` from the token and exposes the client + save/
  clear; `src/auth/auth.tsx` `useUser()` derives identity from it. The login (never the token) is
  the only identity that travels: into `invocationContext.user` on chat turns.

### Recommended scopes + XSS caveat

Use a **fine-grained PAT** scoped to the orgs in Settings → Scope, with the narrowest access that
lets you review: Pull requests (read + write), Issues (read + write), Metadata (read), and
Organization members (read) only for the maintainers team. `localStorage` is readable by any
script on the origin, so a successful XSS could leak the token: keep scopes minimal and
org-limited, and **Clear token** when done on a shared machine.

## Known limitations

- GitHub's inline review comments (code comments) are not shown, in the Conversation tab or in
  Files.
- The newest history page can START with a turn's tool-result message (its calls are on the page
  before); it renders as a user-side result row until "Load older" fetches the calls and the seam
  folds. A server-side page boundary that never splits a turn would remove that one frame.
