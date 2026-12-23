import { useState, type CSSProperties, type ReactNode } from "react";
import { useRovingTabIndex } from "../../../shared/hooks/useRovingTabIndex";
import { useT } from "../../../shared/i18n/i18n";
import { Loader } from "../../../shared/ui/icons";
import { Modal } from "../../../shared/ui/Modal";
import { SearchableSelect } from "../../../shared/ui/SearchableSelect";
import {
  CHAT_BACKGROUND_OPACITY_DEFAULT,
  CHAT_BACKGROUND_OPACITY_MAX,
  CHAT_BACKGROUND_OPACITY_MIN,
  chatBackgroundSrc,
  loadChatBackgroundEmptyOpacity,
  loadChatBackgroundPath,
  loadChatBackgroundSessionOpacity,
  loadChatBackgroundScope,
  loadNewThreadBackgroundEffect,
  NEW_THREAD_BACKGROUND_EFFECT_DEFAULT,
  NEW_THREAD_BACKGROUND_EFFECT_DESCRIPTION_KEYS,
  NEW_THREAD_BACKGROUND_EFFECT_LABEL_KEYS,
  NEW_THREAD_BACKGROUND_EFFECTS,
  type ChatBackgroundScope,
  type NewThreadBackgroundEffect,
} from "../../settings/model/appearance";
import {
  clearProjectChatBackground,
  pickAndSaveProjectChatBackground,
  projectChatBackgroundSrc,
} from "../model/chatBackground";
import {
  clearProjectChatBackgroundSetting,
  loadProjectChatBackgroundSettings,
  projectChatBackgroundImageRevision,
  saveProjectChatBackgroundSettings,
} from "../model/projectChatBackground";
import { useProjectBackgroundEffect } from "./useProjectBackgroundEffect";
import { GradientBlurBackground } from "../../settings/ui/GradientBlurBackground";

type Props = {
  project: string;
  name: string;
  /**
   * Only the image can change: it shows as a dimmed Haze on every chat, and
   * nothing falls back to the global background. A Mono's chat is like this.
   */
  locked?: boolean;
  onClose: () => void;
};

/** What a locked background always looks like. */
const LOCKED_LOOK = {
  emptyOpacity: CHAT_BACKGROUND_OPACITY_DEFAULT,
  sessionOpacity: CHAT_BACKGROUND_OPACITY_DEFAULT,
  scope: "all",
  effect: "gradient-blur",
} as const;

export function ProjectBackgroundDialog({
  project,
  name,
  locked = false,
  onClose,
}: Props) {
  const t = useT();
  const initial = loadProjectChatBackgroundSettings(project);
  const [path, setPath] = useState(initial?.path ?? null);
  const [emptyOpacity, setEmptyOpacity] = useState(
    locked
      ? LOCKED_LOOK.emptyOpacity
      : (initial?.emptyOpacity ?? loadChatBackgroundEmptyOpacity()),
  );
  const [sessionOpacity, setSessionOpacity] = useState(
    locked
      ? LOCKED_LOOK.sessionOpacity
      : (initial?.sessionOpacity ?? loadChatBackgroundSessionOpacity()),
  );
  const [scope, setScope] = useState<ChatBackgroundScope>(
    locked ? LOCKED_LOOK.scope : (initial?.scope ?? loadChatBackgroundScope()),
  );
  const [effect, setEffect] = useState<NewThreadBackgroundEffect>(
    locked
      ? LOCKED_LOOK.effect
      : (initial?.effect ?? NEW_THREAD_BACKGROUND_EFFECT_DEFAULT),
  );
  const [revision, setRevision] = useState(projectChatBackgroundImageRevision);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const globalPath = loadChatBackgroundPath();
  const effectPreviewSrc = useProjectBackgroundEffect(path, effect, revision);
  const previewSrc = path
    ? (effectPreviewSrc ?? projectChatBackgroundSrc(path, revision))
    : locked
      ? null
      : chatBackgroundSrc(globalPath);
  const previewEffect =
    path || locked ? effect : loadNewThreadBackgroundEffect();

  const save = (
    nextPath: string,
    nextEmptyOpacity: number,
    nextSessionOpacity: number,
    nextScope: ChatBackgroundScope,
    nextEffect: NewThreadBackgroundEffect,
    imageChanged = false,
  ) => {
    saveProjectChatBackgroundSettings(
      project,
      {
        path: nextPath,
        emptyOpacity: nextEmptyOpacity,
        sessionOpacity: nextSessionOpacity,
        scope: nextScope,
        effect: nextEffect,
      },
      imageChanged,
    );
    setRevision(projectChatBackgroundImageRevision());
  };

  const choose = async () => {
    setBusy(true);
    setError(null);
    try {
      const nextPath = await pickAndSaveProjectChatBackground(project);
      if (!nextPath) return;
      save(nextPath, emptyOpacity, sessionOpacity, scope, effect, true);
      setPath(nextPath);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const removeImage = async () => {
    setBusy(true);
    setError(null);
    try {
      await clearProjectChatBackground(project);
      clearProjectChatBackgroundSetting(project);
      setPath(null);
      if (!locked) {
        setEmptyOpacity(loadChatBackgroundEmptyOpacity());
        setSessionOpacity(loadChatBackgroundSessionOpacity());
        setScope(loadChatBackgroundScope());
        setEffect(NEW_THREAD_BACKGROUND_EFFECT_DEFAULT);
      }
      setRevision(projectChatBackgroundImageRevision());
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const updateOpacity = (kind: "empty" | "session", percent: number) => {
    const next = Math.min(
      CHAT_BACKGROUND_OPACITY_MAX,
      Math.max(CHAT_BACKGROUND_OPACITY_MIN, percent / 100),
    );
    const nextEmptyOpacity = kind === "empty" ? next : emptyOpacity;
    const nextSessionOpacity = kind === "session" ? next : sessionOpacity;
    if (kind === "empty") setEmptyOpacity(next);
    else setSessionOpacity(next);
    if (path) save(path, nextEmptyOpacity, nextSessionOpacity, scope, effect);
  };

  const updateScope = (next: ChatBackgroundScope) => {
    setScope(next);
    if (path) save(path, emptyOpacity, sessionOpacity, next, effect);
  };

  const updateEffect = (next: NewThreadBackgroundEffect) => {
    setEffect(next);
    if (path) save(path, emptyOpacity, sessionOpacity, scope, next);
  };

  return (
    <Modal
      title={t("projects.backgroundDialog.title")}
      description={t("projects.backgroundDialog.description", { name })}
      size="sm"
      fitViewport
      onClose={onClose}
    >
      <div className="flex flex-col gap-5 p-4">
        <div>
          <div
            className={`overflow-hidden rounded-xl border border-content/10 ${previewEffect === "gradient-blur" ? "bg-background-base" : "bg-content/5"}`}
          >
            {previewSrc ? (
              previewEffect === "gradient-blur" ? (
                <div className="relative h-40">
                  <GradientBlurBackground
                    className="gradient-blur-preview absolute inset-0"
                    style={
                      {
                        "--chat-background-image": `url(${JSON.stringify(previewSrc)})`,
                        opacity: emptyOpacity,
                      } as CSSProperties
                    }
                  />
                </div>
              ) : (
                <img
                  src={previewSrc}
                  alt=""
                  draggable={false}
                  className="chat-background-fade h-40 w-full object-cover"
                  style={{ opacity: emptyOpacity }}
                />
              )
            ) : (
              <div className="grid h-40 place-items-center text-[12px] text-content/40">
                {t("projects.backgroundDialog.empty")}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={() => void choose()}
            disabled={busy}
            className="mt-2 flex w-full items-center justify-center gap-1.5 rounded-md border border-content/10 px-2.5 py-1.5 text-[12px] text-content/70 hover:bg-content/10 hover:text-content disabled:opacity-40"
          >
            {busy ? (
              <Loader className="size-3.5 animate-spin" aria-hidden />
            ) : null}
            {path
              ? t("projects.backgroundDialog.changeImage")
              : t("projects.backgroundDialog.chooseImage")}
          </button>
          <p className="mt-1.5 text-[11px] leading-relaxed text-content/45">
            {locked
              ? t("projects.backgroundDialog.lockedHint", { name })
              : path
                ? t("projects.backgroundDialog.overrideHint")
                : t("projects.backgroundDialog.followsGlobalHint")}
          </p>
          {error ? (
            <p className="mt-1.5 text-[12px] text-red-400">{error}</p>
          ) : null}
        </div>

        {path && !locked ? (
          <div className="border-t border-stroke pt-4">
            <div className="flex items-center justify-between gap-4">
              <div className="min-w-0 flex-1">
                <span className="text-[13px] font-medium text-content">
                  {t("projects.backgroundDialog.effectTitle")}
                </span>
                <p className="text-[11px] text-content/45 line-clamp-1">
                  {t(NEW_THREAD_BACKGROUND_EFFECT_DESCRIPTION_KEYS[effect])}
                </p>
              </div>
              <div className="w-36 shrink-0">
                <SearchableSelect
                  label={t("projects.backgroundDialog.effectSelectLabel")}
                  variant="transparent"
                  value={effect}
                  options={NEW_THREAD_BACKGROUND_EFFECTS.map((option) => ({
                    value: option,
                    label: t(NEW_THREAD_BACKGROUND_EFFECT_LABEL_KEYS[option]),
                  }))}
                  onChange={(next) =>
                    updateEffect(next as NewThreadBackgroundEffect)
                  }
                  searchable={false}
                  align="end"
                />
              </div>
            </div>
          </div>
        ) : null}

        {locked ? null : (
          <>
            <ProjectBackgroundRow label={t("projects.backgroundDialog.showOn")}>
              <ScopeRadioGroup
                label={t("projects.backgroundDialog.showOnLabel")}
                scope={scope}
                emptyLabel={t("projects.backgroundDialog.scopeEmpty")}
                allLabel={t("projects.backgroundDialog.scopeAll")}
                onChange={updateScope}
              />
            </ProjectBackgroundRow>

            <ProjectBackgroundRow
              label={t("projects.backgroundDialog.emptyVisibility")}
            >
              <div className="flex w-56 items-center gap-3">
                <input
                  type="range"
                  min={Math.round(CHAT_BACKGROUND_OPACITY_MIN * 100)}
                  max={Math.round(CHAT_BACKGROUND_OPACITY_MAX * 100)}
                  value={Math.round(emptyOpacity * 100)}
                  aria-label={t(
                    "projects.backgroundDialog.emptyVisibilityLabel",
                  )}
                  className="sidebar-opacity-slider min-w-0 flex-1"
                  onChange={(event) =>
                    updateOpacity("empty", Number(event.target.value))
                  }
                />
                <span className="w-10 shrink-0 text-right text-[12px] tabular-nums text-content">
                  {Math.round(emptyOpacity * 100)}%
                </span>
              </div>
            </ProjectBackgroundRow>

            <ProjectBackgroundRow
              label={t("projects.backgroundDialog.sessionVisibility")}
            >
              <div className="flex w-56 items-center gap-3">
                <input
                  type="range"
                  min={Math.round(CHAT_BACKGROUND_OPACITY_MIN * 100)}
                  max={Math.round(CHAT_BACKGROUND_OPACITY_MAX * 100)}
                  value={Math.round(sessionOpacity * 100)}
                  aria-label={t(
                    "projects.backgroundDialog.sessionVisibilityLabel",
                  )}
                  className="sidebar-opacity-slider min-w-0 flex-1"
                  onChange={(event) =>
                    updateOpacity("session", Number(event.target.value))
                  }
                />
                <span className="w-10 shrink-0 text-right text-[12px] tabular-nums text-content">
                  {Math.round(sessionOpacity * 100)}%
                </span>
              </div>
            </ProjectBackgroundRow>
          </>
        )}

        {path ? (
          <button
            type="button"
            onClick={() => void removeImage()}
            disabled={busy}
            className="w-full rounded-md border border-content/10 px-2.5 py-1.5 text-[12px] text-red-400 hover:border-red-400/40 hover:bg-red-400/10 disabled:opacity-40"
          >
            {t("projects.backgroundDialog.removeImage")}
          </button>
        ) : null}
      </div>
    </Modal>
  );
}

function ProjectBackgroundRow({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 border-t border-stroke pt-4">
      <span className="text-[13px] font-medium text-content">{label}</span>
      {children}
    </div>
  );
}

const SCOPE_OPTIONS = ["empty", "all"] as const;

function ScopeRadioGroup({
  label,
  scope,
  emptyLabel,
  allLabel,
  onChange,
}: {
  label: string;
  scope: ChatBackgroundScope;
  emptyLabel: string;
  allLabel: string;
  onChange: (scope: ChatBackgroundScope) => void;
}) {
  const roving = useRovingTabIndex({
    items: SCOPE_OPTIONS,
    activeId: scope,
    onSelect: onChange,
    orientation: "both",
  });
  const options = [
    { value: "empty" as const, label: emptyLabel },
    { value: "all" as const, label: allLabel },
  ];
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="grid w-44 grid-cols-2 gap-0.5 rounded-md border border-content/10 p-0.5 text-[12px]"
    >
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="radio"
          aria-checked={scope === option.value}
          {...roving.getItemProps(option.value)}
          onClick={() => onChange(option.value)}
          className={`rounded-[5px] px-1.5 py-1 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent ${
            scope === option.value
              ? "bg-selection text-content"
              : "text-content/50 hover:text-content"
          }`}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}
