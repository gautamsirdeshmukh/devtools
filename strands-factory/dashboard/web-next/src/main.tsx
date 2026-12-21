import React from "react";
import ReactDOM from "react-dom/client";
import { MantineProvider, v8CssVariablesResolver } from "@mantine/core";
import { HashRouter } from "react-router-dom";
import "@mantine/core/styles.css";
import "./styles.css";
import "./ui/tokens.css";
import { registerSW } from "virtual:pwa-register";
import { theme } from "./theme";
import { ApiProvider } from "./api/ApiContext";
import { AuthProvider } from "./auth/AuthContext";
import { GitHubProvider } from "./github/GitHubContext";
import { App } from "./App";
import { consumeShareLaunch } from "./lib/shareLaunch";
import { initColorScheme, useColorScheme } from "./lib/colorScheme";
import { Toaster, showToast } from "./ui/Toast";

// Before the first render, so the page never flashes the other scheme.
initColorScheme();

// Service worker: precaches the app shell for installability/offline; config.json and every API
// call are excluded (see vite.config.ts). A new build never reloads a tab on its own — it waits
// until the user taps Reload here (or every portal tab is closed), so an unsent draft survives.
const updateSW = registerSW({
  onNeedRefresh() {
    showToast({
      id: "pwa-update",
      timeout: null,
      message: "A new version of Strandly is ready.",
      action: { label: "Reload", onPress: () => void updateSW(true) },
    });
  },
});

// Share-target launch (`?share_url=…` from the OS share sheet): resolve to the item's route and
// rewrite the URL BEFORE the HashRouter mounts, so it starts on that page. Must run before render.
const shareLaunch = consumeShareLaunch();

/** Screens still on Mantine follow the portal's scheme instead of keeping their own. */
function LegacyTheme({ children }: { children: React.ReactNode }) {
  const { resolved } = useColorScheme();
  return (
    <MantineProvider theme={theme} forceColorScheme={resolved} cssVariablesResolver={v8CssVariablesResolver}>
      {children}
    </MantineProvider>
  );
}

// HashRouter (not BrowserRouter): the portal is served as static assets behind CloudFront with no
// SPA rewrite rule wired for this app yet, and the current dashboard already routes on the hash —
// so deep links survive a hard refresh without server config.
ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <LegacyTheme>
      <Toaster />
      <HashRouter>
        <ApiProvider>
          <AuthProvider>
            <GitHubProvider>
              <App />
            </GitHubProvider>
          </AuthProvider>
        </ApiProvider>
      </HashRouter>
    </LegacyTheme>
  </React.StrictMode>,
);

// Shared text that wasn't a GitHub issue / PR / discussion link: say so instead of landing on the
// Chats tab in silence. showToast works before the Toaster mounts.
if (shareLaunch && !shareLaunch.item) {
  const preview = shareLaunch.shared.length > 80 ? `${shareLaunch.shared.slice(0, 77)}…` : shareLaunch.shared;
  showToast({
    id: "share-unrecognized",
    tone: "warning",
    timeout: 8000,
    message: preview
      ? `Not a GitHub issue or PR link. Shared: ${preview}`
      : "Share a github.com issue, pull request or discussion link to open it here.",
  });
}
