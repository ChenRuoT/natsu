import { useEffect, useRef, useState } from "react";
import {
  applyAccentColor,
  applyThemePreference,
  loadAccentColor,
  loadThemePreference,
  saveAccentColor,
  saveThemePreference,
  type ThemePreference,
} from "../../features/settings/model/appearance";
import {
  applyUiScale,
  loadUiScale,
  saveUiScale,
  UI_SCALE_PERCENTS,
} from "../../features/settings/model/uiScale";
import {
  UI_FONT_OPTIONS,
  saveUiFont,
  useUiFont,
  type UiFont,
} from "../../features/settings/model/uiFont";
import {
  HARNESSES,
  HARNESS_TITLE,
  type HarnessId,
} from "../../features/sessions/model/session";
import {
  isPickerProviderVisible,
  savePickerProviderVisible,
} from "../../features/sessions/model/models";
import { HarnessIcon } from "../../features/sessions/ui/HarnessIcon";
import { ProviderSignInDialog } from "../../features/sessions/ui/ProviderSignInDialog";
import {
  looksLikeProject,
  MAX_RECENT_PROJECTS,
  normalizeProjectPath,
} from "../../features/projects/model/recents";
import {
  isHarnessAvailable,
  probeHarnessAvailability,
} from "../../integrations/harness/core/availability";
import { supportsHarnessLogin } from "../../integrations/harness/core/authSupport";
import { pickFolders } from "../../platform/tauri/fs";
import { IS_MAC } from "../../platform/tauri/platform";
import {
  LOCALE_OPTIONS,
  setLocale,
  useLocale,
  useT,
  type Locale,
} from "../../shared/i18n/i18n";
import { pathKey, projectName } from "../../shared/lib/paths";
import { SecondaryButton } from "../../shared/ui/SecondaryButton";
import {
  Check,
  FolderOpen,
  Palette,
  Pause,
  Play,
  RefreshCw,
  Terminal,
} from "../../shared/ui/icons";
import {
  discoverFirstLaunchProjects,
  importFirstLaunchSessions,
  type FirstLaunchImport,
  type FirstLaunchProject,
} from "../model/firstLaunch";
import { WindowControls } from "../shell/WindowControls";
import { GlassBackdrop } from "../shell/GlassBackdrop";
import "./FirstLaunch.css";

const STEPS = [
  {
    id: "appearance",
    icon: Palette,
    label: "onboarding.navAppearance",
    title: "onboarding.appearance",
    hint: "onboarding.appearanceHint",
  },
  {
    id: "agents",
    icon: Terminal,
    label: "onboarding.navAgents",
    title: "onboarding.agents",
    hint: "onboarding.agentsHint",
  },
  {
    id: "projects",
    icon: FolderOpen,
    label: "onboarding.navProjects",
    title: "onboarding.projects",
    hint: "onboarding.projectsHint",
  },
] as const;
const THEMES = ["system", "light", "dark"] as const;
const ACCENTS = [
  { name: "default", color: null },
  { name: "blue", color: "#4da3f5" },
  { name: "violet", color: "#8b5cf6" },
  { name: "pink", color: "#ec4899" },
  { name: "red", color: "#ef4444" },
  { name: "orange", color: "#f59e0b" },
  { name: "green", color: "#10b981" },
] as const;

function AppearanceStep() {
  const t = useT();
  const locale = useLocale();
  const font = useUiFont();
  const [scale, setScale] = useState(loadUiScale);
  const [theme, setTheme] = useState(loadThemePreference);
  const [accent, setAccent] = useState(loadAccentColor);

  return (
    <div className="first-launch-settings">
      <label>
        {t("onboarding.language")}
        <select
          value={locale}
          onChange={(event) => setLocale(event.target.value as Locale)}
        >
          {LOCALE_OPTIONS.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("settings.appearance.uiFont.label")}
        <select
          value={font}
          onChange={(event) => saveUiFont(event.target.value as UiFont)}
        >
          {UI_FONT_OPTIONS.map((option) => (
            <option key={option.value} value={option.value}>
              {t(option.labelKey)}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("settings.appearance.uiScale.label")}
        <select
          value={Math.round(scale * 100)}
          onChange={(event) => {
            const next = saveUiScale(Number(event.target.value) / 100);
            setScale(next);
            void applyUiScale(next);
          }}
        >
          {UI_SCALE_PERCENTS.map((percent) => (
            <option key={percent} value={percent}>
              {percent}%
            </option>
          ))}
        </select>
      </label>
      <label>
        {t("onboarding.theme")}
        <select
          value={theme}
          onChange={(event) => {
            const next = event.target.value as ThemePreference;
            saveThemePreference(next);
            applyThemePreference(next);
            setTheme(next);
          }}
        >
          {THEMES.map((value) => (
            <option key={value} value={value}>
              {t(`settings.theme.${value}`)}
            </option>
          ))}
        </select>
      </label>
      <div role="group" aria-label={t("settings.appearance.accentColor.label")}>
        <span>{t("settings.appearance.accentColor.label")}</span>
        <div className="first-launch-swatches">
          {ACCENTS.map(({ name, color }) => {
            const label = t(`settings.appearance.accentColor.swatch.${name}`);
            return (
              <button
                key={name}
                type="button"
                title={label}
                aria-label={label}
                aria-pressed={accent === color}
                onClick={() => {
                  const next = applyAccentColor(color);
                  saveAccentColor(next);
                  setAccent(next);
                }}
              >
                <span style={{ background: color ?? "var(--color-content)" }} />
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}

type ScanState = "idle" | "scanning" | "done" | "error";

export function FirstLaunch({
  onDone,
}: {
  onDone: (paths?: readonly string[]) => void;
}) {
  const t = useT();
  const heading = useRef<HTMLHeadingElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const [step, setStep] = useState(0);
  const [gardenPaused, setGardenPaused] = useState(false);
  const [agentState, setAgentState] = useState<ScanState>("idle");
  const [agents, setAgents] = useState<HarnessId[]>([]);
  const [agentChoices, setAgentChoices] = useState<
    Partial<Record<HarnessId, boolean>>
  >({});
  const [signIn, setSignIn] = useState<HarnessId>();
  const [projectState, setProjectState] = useState<ScanState>("idle");
  const [discovered, setDiscovered] = useState<FirstLaunchProject[]>([]);
  const [chosen, setChosen] = useState<string[]>([]);
  const [browsed, setBrowsed] = useState<string[]>([]);
  const [folderError, setFolderError] = useState(false);
  const [picking, setPicking] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState(false);
  const [importResult, setImportResult] = useState<FirstLaunchImport>();
  const projects = new Map(
    discovered.map((project) => [pathKey(project.path), project]),
  );
  for (const path of browsed) {
    const key = pathKey(path);
    if (!projects.has(key)) {
      projects.set(key, {
        path,
        natsuSessions: 0,
        codexSessions: 0,
        claudeSessions: 0,
      });
    }
  }
  const chosenKeys = new Set(chosen.map(pathKey));
  const selectedPaths = chosen.map(
    (path) => projects.get(pathKey(path))?.path ?? path,
  );
  const busy = importing || picking;
  const acknowledgedImportIssue = importError || Boolean(importResult?.skipped);
  const currentStep = STEPS[step];
  const gardenAction = t(
    gardenPaused ? "onboarding.playGarden" : "onboarding.pauseGarden",
  );

  useEffect(() => {
    const scale = loadUiScale();
    if (scale !== 1) void applyUiScale(scale);
  }, []);

  useEffect(() => {
    if (body.current) body.current.scrollTop = 0;
    heading.current?.focus({ preventScroll: true });
  }, [step]);

  async function scanAgents(force = false) {
    setAgentState("scanning");
    try {
      await probeHarnessAvailability({ force });
      setAgents(HARNESSES.filter(isHarnessAvailable));
      setAgentState("done");
    } catch {
      setAgentState("error");
    }
  }

  async function scanProjects() {
    setProjectState("scanning");
    try {
      setDiscovered(
        (await discoverFirstLaunchProjects()).filter(({ path }) =>
          looksLikeProject(path),
        ),
      );
      setProjectState("done");
    } catch {
      setProjectState("error");
    }
  }

  async function chooseFolders() {
    setFolderError(false);
    setPicking(true);
    try {
      const paths = (await pickFolders(t("onboarding.addFolder")))
        .map(normalizeProjectPath)
        .filter(looksLikeProject);
      if (!paths.length) return;
      setBrowsed((previous) => [...previous, ...paths]);
      const next = new Map(chosen.map((path) => [pathKey(path), path]));
      for (const path of paths) {
        if (next.size >= MAX_RECENT_PROJECTS) break;
        next.set(pathKey(path), path);
      }
      setChosen([...next.values()]);
      setImportResult(undefined);
      setImportError(false);
    } catch {
      setFolderError(true);
    } finally {
      setPicking(false);
    }
  }

  function toggleProject(path: string) {
    const key = pathKey(path);
    setChosen(
      chosenKeys.has(key)
        ? chosen.filter((candidate) => pathKey(candidate) !== key)
        : [...chosen, path],
    );
    setImportResult(undefined);
    setImportError(false);
  }

  async function restoreProjects() {
    if (chosen.length === 0) {
      onDone();
      return;
    }
    setImporting(true);
    setImportError(false);
    try {
      const result = await importFirstLaunchSessions(selectedPaths);
      if (result.skipped > 0) setImportResult(result);
      else onDone(selectedPaths);
    } catch {
      setImportError(true);
    } finally {
      setImporting(false);
    }
  }

  function continueSetup() {
    if (step === 0) {
      if (agentState === "idle") void scanAgents();
      setStep(1);
    } else if (step === 1) {
      if (agentState === "done") {
        for (const agent of agents) {
          savePickerProviderVisible(
            agent,
            agentChoices[agent] ?? isPickerProviderVisible(agent),
          );
        }
      }
      if (projectState === "idle") void scanProjects();
      setStep(2);
    } else if (acknowledgedImportIssue) {
      onDone(selectedPaths);
    } else {
      void restoreProjects();
    }
  }

  const action =
    currentStep.id !== "projects"
      ? t("onboarding.continue")
      : importing
        ? t("onboarding.importing")
        : acknowledgedImportIssue
          ? t("onboarding.openAvailable")
          : chosen.length
            ? t("onboarding.import")
            : t("onboarding.finish");

  return (
    <div className="first-launch body-glass">
      <div
        className="first-launch-garden"
        aria-hidden="true"
        data-paused={gardenPaused || undefined}
      />
      <div className="first-launch-titlebar" data-tauri-drag-region>
        <div className="flex-1 self-stretch" data-tauri-drag-region />
        <button
          type="button"
          className="first-launch-motion-toggle"
          aria-label={gardenAction}
          title={gardenAction}
          onClick={() => setGardenPaused((paused) => !paused)}
        >
          {gardenPaused ? (
            <Play className="size-3.5" aria-hidden />
          ) : (
            <Pause className="size-3.5" aria-hidden />
          )}
        </button>
        {!IS_MAC && <WindowControls />}
      </div>
      <main className="first-launch-stage">
        <section
          className="first-launch-panel"
          aria-labelledby="first-launch-title"
          data-first-launch-panel
        >
          <GlassBackdrop className="first-launch-glass" />
          <nav
            className="first-launch-nav"
            aria-label={t("onboarding.progress")}
          >
            <header className="first-launch-header">
              <img
                src="/natsu.png"
                alt=""
                draggable={false}
                data-first-launch-logo
              />
              <p id="first-launch-title">{t("onboarding.title")}</p>
            </header>
            <ol className="first-launch-steps">
              {STEPS.map(({ id, label, icon: Icon }, index) => (
                <li key={id}>
                  <button
                    type="button"
                    aria-current={index === step ? "step" : undefined}
                    disabled={index >= step || busy}
                    onClick={() => setStep(index)}
                  >
                    <Icon className="size-4 shrink-0" aria-hidden />
                    <span>{t(label)}</span>
                    {index < step && (
                      <Check className="ml-auto size-3 shrink-0" aria-hidden />
                    )}
                  </button>
                </li>
              ))}
            </ol>
          </nav>
          <div className="first-launch-body" ref={body}>
            <h1 ref={heading} tabIndex={-1}>
              {t(currentStep.title)}
            </h1>
            <p className="first-launch-hint">{t(currentStep.hint)}</p>
            {currentStep.id === "appearance" && <AppearanceStep />}
            {currentStep.id === "agents" && (
              <>
                {agentState === "scanning" && (
                  <p className="first-launch-status" role="status">
                    {t("onboarding.scanningAgents")}
                  </p>
                )}
                {agentState === "error" && (
                  <p className="first-launch-status" role="alert">
                    {t("onboarding.agentScanError")}
                  </p>
                )}
                {agentState === "done" && agents.length === 0 && (
                  <p className="first-launch-status" role="status">
                    {t("onboarding.noAgents")}
                  </p>
                )}
                {agents.length > 0 && (
                  <ul className="first-launch-list">
                    {agents.map((agent) => (
                      <li key={agent}>
                        <label>
                          <input
                            type="checkbox"
                            checked={
                              agentChoices[agent] ??
                              isPickerProviderVisible(agent)
                            }
                            onChange={(event) =>
                              setAgentChoices({
                                ...agentChoices,
                                [agent]: event.target.checked,
                              })
                            }
                          />
                          <HarnessIcon
                            harness={agent}
                            className="first-launch-item-icon"
                          />
                          <span>{HARNESS_TITLE[agent]}</span>
                        </label>
                        {supportsHarnessLogin(agent) && (
                          <button
                            className="first-launch-text-button"
                            type="button"
                            onClick={() => setSignIn(agent)}
                          >
                            {t("onboarding.signIn")}
                          </button>
                        )}
                      </li>
                    ))}
                  </ul>
                )}
                <SecondaryButton
                  type="button"
                  disabled={agentState === "scanning"}
                  onClick={() => void scanAgents(true)}
                >
                  <RefreshCw className="size-3.5" aria-hidden />
                  {t("onboarding.checkAgain")}
                </SecondaryButton>
              </>
            )}
            {currentStep.id === "projects" && (
              <>
                {projectState === "scanning" && (
                  <p className="first-launch-status" role="status">
                    {t("onboarding.scanningProjects")}
                  </p>
                )}
                {projectState === "error" && (
                  <p className="first-launch-status" role="alert">
                    {t("onboarding.projectScanError")}
                  </p>
                )}
                {projectState === "done" && projects.size === 0 && (
                  <p className="first-launch-status" role="status">
                    {t("onboarding.noProjects")}
                  </p>
                )}
                {projects.size > 0 && (
                  <ul className="first-launch-list">
                    {[...projects].map(([key, project]) => {
                      const checked = chosenKeys.has(key);
                      const counts = [
                        ["Natsu", project.natsuSessions],
                        ["Codex", project.codexSessions],
                        ["Claude Code", project.claudeSessions],
                      ] as const;
                      return (
                        <li key={key}>
                          <label>
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={
                                busy ||
                                (!checked &&
                                  chosen.length >= MAX_RECENT_PROJECTS)
                              }
                              onChange={() => toggleProject(project.path)}
                            />
                            <FolderOpen
                              className="first-launch-item-icon"
                              aria-hidden
                            />
                            <span className="min-w-0">
                              <span className="block">
                                {projectName(project.path)}
                              </span>
                              <span
                                className="first-launch-path"
                                title={project.path}
                              >
                                {project.path}
                              </span>
                              <span className="first-launch-counts">
                                {counts
                                  .filter(([, count]) => count > 0)
                                  .map(([provider, count]) => (
                                    <span key={provider}>
                                      {t("onboarding.sessionCount", {
                                        provider,
                                        count,
                                      })}
                                    </span>
                                  ))}
                              </span>
                            </span>
                          </label>
                        </li>
                      );
                    })}
                  </ul>
                )}
                {chosen.length >= MAX_RECENT_PROJECTS && (
                  <p className="first-launch-status">
                    {t("onboarding.projectLimit", {
                      count: MAX_RECENT_PROJECTS,
                    })}
                  </p>
                )}
                {folderError && (
                  <p className="first-launch-status" role="alert">
                    {t("onboarding.folderError")}
                  </p>
                )}
                {importError && (
                  <p className="first-launch-status" role="alert">
                    {t("onboarding.importError")}
                  </p>
                )}
                {importResult?.skipped ? (
                  <p className="first-launch-status" role="status">
                    {t("onboarding.importSummary", {
                      imported: importResult.imported,
                      skipped: importResult.skipped,
                    })}
                  </p>
                ) : null}
                <div className="first-launch-actions">
                  <SecondaryButton
                    type="button"
                    disabled={busy || chosen.length >= MAX_RECENT_PROJECTS}
                    onClick={() => void chooseFolders()}
                  >
                    <FolderOpen className="size-3.5" aria-hidden />
                    {t("onboarding.addFolder")}
                  </SecondaryButton>
                  {projectState === "error" && (
                    <SecondaryButton
                      type="button"
                      disabled={busy}
                      onClick={() => void scanProjects()}
                    >
                      <RefreshCw className="size-3.5" aria-hidden />
                      {t("onboarding.checkAgain")}
                    </SecondaryButton>
                  )}
                  {acknowledgedImportIssue && (
                    <SecondaryButton
                      type="button"
                      disabled={busy}
                      onClick={() => void restoreProjects()}
                    >
                      <RefreshCw className="size-3.5" aria-hidden />
                      {t("onboarding.retry")}
                    </SecondaryButton>
                  )}
                </div>
              </>
            )}
          </div>
          <footer className="first-launch-footer">
            <button
              className="first-launch-text-button"
              type="button"
              disabled={busy}
              onClick={() => onDone()}
            >
              {t("onboarding.skip")}
            </button>
            <div className="first-launch-actions">
              {step > 0 && (
                <SecondaryButton
                  type="button"
                  disabled={busy}
                  onClick={() => setStep(step - 1)}
                >
                  {t("onboarding.back")}
                </SecondaryButton>
              )}
              <button
                className="primary-action first-launch-primary"
                type="button"
                disabled={
                  busy ||
                  (currentStep.id === "agents" && agentState === "scanning")
                }
                onClick={continueSetup}
              >
                {action}
              </button>
            </div>
          </footer>
        </section>
      </main>
      {signIn && (
        <ProviderSignInDialog
          harness={signIn}
          onClose={() => setSignIn(undefined)}
        />
      )}
    </div>
  );
}
