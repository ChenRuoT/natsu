import React, { useLayoutEffect, useState } from "react";
import ReactDOM from "react-dom/client";
// TEMPORARY: remove with src/debugMonoScroll.ts.
if (import.meta.env.DEV) void import("./debugMonoScroll");
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  activateWindowAppearance,
  initAppearance,
} from "./features/settings/model/appearance";
import { initSounds } from "./features/settings/model/sounds";
import { initI18n } from "./shared/i18n/i18n";
import { syncNativeLanguage } from "./platform/tauri/nativeLanguage";
import {
  abortQuit,
  askQuitConfirmation,
  commitQuit,
  loadBootWorkspace,
  reportQuitPoll,
  type BootWorkspace,
} from "./app/model/appLifecycle";
import { finishFirstLaunch, needsFirstLaunch } from "./app/model/firstLaunch";
import { FirstLaunch } from "./app/ui/FirstLaunch";
import { homeDir } from "./platform/tauri/fs";
import { setHomeDir } from "./shared/lib/paths";
import { installNativeContextMenuGuard } from "./shared/lib/nativeContextMenu";
import {
  consumeInstalledUpdate,
  type InstalledUpdate,
} from "./app/model/updateNotice";
import { initializeProviderBinaryPaths } from "./features/providers/model/providerBinaryPaths";
// Lets file commands reach a connected machine for `remote://` paths.
import "./features/connections/model/remoteCommands";
import "./styles/index.css";

performance.mark("natsu:bootstrap");
// Let local boot IPC overlap loading/evaluating the workspace UI.
const appLoaded = import("./app/App");

initI18n();
syncNativeLanguage();
initAppearance();
initSounds();
installNativeContextMenuGuard();
// Prime the real home directory before the first render so every `~/` file
// reference resolves consistently. The IPC call is local and failures remain
// best-effort, falling back to inference from a session's cwd.
const homeDirPrimed = homeDir()
  .then(setHomeDir)
  .catch(() => {});
const providerBinaryPathsPrimed = initializeProviderBinaryPaths().catch(
  () => undefined,
);

function dismissBootSplash(firstLaunch: boolean) {
  const splash = document.getElementById("boot-splash");
  if (!splash || splash.dataset.dismissed === "1") return;
  splash.dataset.dismissed = "1";
  const finish = () => {
    splash.remove();
    performance.mark("natsu:ui-ready");
    performance.measure("natsu:navigation-to-ui", {
      start: 0,
      end: "natsu:ui-ready",
    });
  };
  const fade = () => {
    if (!firstLaunch) activateWindowAppearance();
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      finish();
      return;
    }
    const source = splash.querySelector("img");
    const target =
      firstLaunch && document.querySelector("[data-first-launch-logo]");
    if (source && target && typeof splash.animate === "function") {
      const from = source.getBoundingClientRect();
      const to = target.getBoundingClientRect();
      const duration = 460;
      const timing = { duration, easing: "cubic-bezier(.22,.8,.28,1)" };
      const deltaX = to.left + to.width / 2 - from.left - from.width / 2;
      const deltaY = to.top + to.height / 2 - from.top - from.height / 2;
      source.animate(
        [
          { transform: "none" },
          {
            transform: `translate(${deltaX}px, ${deltaY}px) scale(${to.width / from.width})`,
          },
        ],
        timing,
      );
      source.animate(
        [{ opacity: 1 }, { opacity: 1, offset: 0.76 }, { opacity: 0 }],
        { duration, fill: "forwards" },
      );
      target.animate(
        [{ opacity: 0 }, { opacity: 0, offset: 0.75 }, { opacity: 1 }],
        { duration },
      );
      splash.animate(
        [
          { backgroundColor: getComputedStyle(splash).backgroundColor },
          { backgroundColor: "transparent" },
        ],
        { duration, fill: "forwards" },
      );
      window.setTimeout(finish, duration);
      return;
    }
    splash.classList.add("boot-splash-out");
    window.setTimeout(finish, 180);
  };
  // useLayoutEffect runs before paint. Two frames later the app is on
  // screen, so the fade reveals UI instead of the desktop blur.
  requestAnimationFrame(() => {
    requestAnimationFrame(fade);
  });
}

function BootGate({
  boot,
  App,
  installedUpdate,
  firstLaunch,
}: {
  boot: BootWorkspace;
  App: typeof import("./app/App").default;
  installedUpdate: InstalledUpdate | null;
  firstLaunch: boolean;
}) {
  const [setupOpen, setSetupOpen] = useState(firstLaunch);
  useLayoutEffect(() => {
    dismissBootSplash(firstLaunch);
  }, [firstLaunch]);
  if (setupOpen) {
    return (
      <FirstLaunch
        onDone={(paths) => {
          finishFirstLaunch(paths);
          setSetupOpen(false);
        }}
      />
    );
  }
  return <App {...boot} installedUpdate={installedUpdate} />;
}

void listen<number>("quit_poll", (event) => {
  void reportQuitPoll(event.payload);
});
// Scoped to this window on purpose: a global `listen` is registered as `Any`,
// which Tauri matches for every event regardless of the emitter's target, so
// one dialog would become one per window.
const webviewWindow = getCurrentWebviewWindow();
void webviewWindow.listen<{ id: number; inFlight: number }>(
  "quit_confirm",
  (event) => {
    void askQuitConfirmation(event.payload.id, event.payload.inFlight);
  },
);
void listen<number>("quit_commit", (event) => {
  void commitQuit(event.payload);
});
void listen("quit_aborted", () => {
  abortQuit();
});

const launch = loadBootWorkspace().then((boot) => {
  const installedUpdate = boot.windowTransfer ? null : consumeInstalledUpdate();
  const firstLaunch = needsFirstLaunch(
    boot,
    webviewWindow.label === "main",
    installedUpdate != null,
  );
  if (firstLaunch) {
    // Let the logo sit on the window's own material while the UI bundle loads.
    document.getElementById("boot-splash")?.classList.add("body-glass");
    activateWindowAppearance();
  }
  return { boot, installedUpdate, firstLaunch };
});

void Promise.all([
  homeDirPrimed,
  providerBinaryPathsPrimed,
  launch,
  appLoaded,
]).then(([, , props, { default: App }]) => {
  performance.mark("natsu:workspace-ready");
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <BootGate App={App} {...props} />
    </React.StrictMode>,
  );
});
