import { Navigate, Route, Routes, useHref, useNavigate, useParams } from "react-router-dom";
import { RouterProvider } from "react-aria-components";
import { ScrollPage, Shell } from "./shell/Shell";
import { ROUTES, issueLink, pullLink, sessionLink } from "./lib/links";
import { OverviewPage } from "./features/overview/OverviewPage";
import { ChatPage } from "./features/chat/ChatPage";
import { ChatsPage } from "./features/chat/ChatsPage";
import { NewChatPage } from "./features/chat/NewChatPage";
import { IssuesPage } from "./features/issues/IssuesPage";
import { IssuePage } from "./features/issues/IssuePage";
import { PullsPage } from "./features/pulls/PullsPage";
import { PullPage } from "./features/pulls/PullPage";
import { SettingsPage } from "./features/settings/SettingsPage";
import { SignInGate } from "./features/settings/SignIn";
import { SchedulesPage } from "./features/schedules/SchedulesPage";
import { SchedulePage } from "./features/schedules/SchedulePage";
import { PipelinesPage } from "./features/pipelines/PipelinesPage";
import { RunPage } from "./features/pipelines/RunPage";

/** Legacy `/strandly/:sessionId` → `/chat/:sessionId` (old deep links keep working). */
function LegacyChat() {
  const { sessionId } = useParams();
  return <Navigate to={sessionId ? sessionLink(sessionId) : ROUTES.chats} replace />;
}
/** Legacy `/review/pr/:owner/:repo/:n` → PR page. */
function LegacyReview() {
  const { owner = "", repo = "", number = "" } = useParams();
  return <Navigate to={pullLink(`${owner}/${repo}`, Number(number))} replace />;
}
/** Legacy `/triage/item/:owner/:repo/:n` → issue page. */
function LegacyTriage() {
  const { owner = "", repo = "", number = "" } = useParams();
  return <Navigate to={issueLink(`${owner}/${repo}`, Number(number))} replace />;
}

/** True for an href with a scheme (`https:`, `mailto:`): those leave the app as they are. */
export function isExternalHref(href: string): boolean {
  return /^[a-z][a-z0-9+.-]*:/i.test(href);
}

/** The router's href for in-app paths; external URLs pass through untouched. */
function useAppHref(href: string): string {
  const internal = useHref(isExternalHref(href) ? "/" : href);
  return isExternalHref(href) ? href : internal;
}

export function App() {
  const navigate = useNavigate();
  return (
    // React Aria links (a Button with `href`) navigate in-app paths through the router.
    <RouterProvider navigate={(to) => (isExternalHref(to) ? window.open(to, "_blank", "noopener") : navigate(to))} useHref={useAppHref}>
    <SignInGate>
    <Shell>
      <Routes>
        <Route path={ROUTES.overview} element={<OverviewPage />} />
        <Route path={ROUTES.chat} element={<NewChatPage />} />
        <Route path={`${ROUTES.chat}/:sessionId`} element={<ChatPage />} />
        <Route path={ROUTES.chats} element={<ChatsPage />} />
        <Route path={ROUTES.github} element={<Navigate to={ROUTES.pulls} replace />} />
        <Route path={ROUTES.issues} element={<IssuesPage />} />
        <Route path={`${ROUTES.issues}/:owner/:repo/:number`} element={<IssuePage />} />
        <Route path={ROUTES.pulls} element={<PullsPage />} />
        <Route path={`${ROUTES.pulls}/:owner/:repo/:number`} element={<PullPage />} />
        <Route path={ROUTES.schedules} element={<ScrollPage><SchedulesPage /></ScrollPage>} />
        <Route path={`${ROUTES.schedules}/:id`} element={<ScrollPage><SchedulePage /></ScrollPage>} />
        <Route path={`${ROUTES.settings}/*`} element={<SettingsPage />} />
        {/* Older bookmarks. */}
        <Route path="/today" element={<Navigate to={ROUTES.overview} replace />} />
        <Route path="/strandly" element={<Navigate to={ROUTES.chats} replace />} />
        <Route path="/strandly/:sessionId" element={<LegacyChat />} />
        <Route path="/sessions" element={<Navigate to={ROUTES.chats} replace />} />
        <Route path={ROUTES.pipelines} element={<ScrollPage><PipelinesPage /></ScrollPage>} />
        <Route path={`${ROUTES.pipelines}/:runId`} element={<ScrollPage><RunPage /></ScrollPage>} />
        <Route path="/review/pr/:owner/:repo/:number" element={<LegacyReview />} />
        <Route path="/triage/item/:owner/:repo/:number" element={<LegacyTriage />} />
        <Route path="/reviews" element={<Navigate to={ROUTES.pulls} replace />} />
        <Route path="/triage" element={<Navigate to={ROUTES.issues} replace />} />
        <Route path="*" element={<Navigate to={ROUTES.overview} replace />} />
      </Routes>
    </Shell>
    </SignInGate>
    </RouterProvider>
  );
}
