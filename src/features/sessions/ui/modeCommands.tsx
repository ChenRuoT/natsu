import {
  AiIdea,
  CircleDashed,
  CursorMagicSelection,
  MessageSquare,
  Share,
  Swarm,
  X,
} from "../../../shared/ui/icons";
import { useT, type MessageKey } from "../../../shared/i18n/i18n";
import { BTW_COMMAND } from "../model/btw";
import { DRAFT_COMMAND } from "../model/draftCommand";
import { OPERATOR_COMMAND } from "../model/operatorCommand";
import { ORCHESTRATOR_COMMAND, SWARM_COMMAND } from "../model/orchestratorCommand";
import { PLAN_COMMAND } from "../model/plan";

type ModeCommandStyle = {
  Icon: typeof AiIdea;
  /** Text color of the command inside the prompt. */
  className: string;
  /** Mode pill shown under the prompt while the mode is on. */
  pill?: { labelKey: MessageKey; titleKey: MessageKey; className: string };
  /** Rows that list the mode, such as a + menu or command list. */
  menu?: {
    labelKey: MessageKey;
    descriptionKey: MessageKey;
    iconClassName: string;
    /** A small tag after the label, such as a version or "WIP". */
    badge?: { labelKey: MessageKey; titleKey?: MessageKey; className: string };
  };
};

export const MODE_COMMAND_STYLES: Record<string, ModeCommandStyle> = {
  [PLAN_COMMAND.name]: {
    Icon: AiIdea,
    className: "text-yellow-700 dark:text-yellow-200/90",
    pill: {
      labelKey: "sessions.modeCommands.planPill",
      titleKey: "sessions.modeCommands.planPillTitle",
      className:
        "bg-yellow-300/12 text-yellow-700 hover:bg-yellow-300/18 dark:text-yellow-200/90",
    },
    menu: {
      labelKey: "sessions.modeCommands.planMenuLabel",
      descriptionKey: "sessions.modeCommands.planMenuDescription",
      iconClassName: "text-yellow-300/80",
    },
  },
  [OPERATOR_COMMAND.name]: {
    Icon: CursorMagicSelection,
    className: "text-sky-700 dark:text-sky-200/90",
    pill: {
      labelKey: "sessions.modeCommands.operatorPill",
      titleKey: "sessions.modeCommands.operatorPillTitle",
      className:
        "bg-sky-500/15 font-medium text-sky-700 hover:bg-sky-500/20 dark:bg-sky-400/10 dark:text-sky-200/90 dark:hover:bg-sky-400/15",
    },
    menu: {
      labelKey: "sessions.modeCommands.operatorMenuLabel",
      descriptionKey: "sessions.modeCommands.operatorMenuDescription",
      iconClassName: "text-sky-300/80",
    },
  },
  [SWARM_COMMAND.name]: {
    Icon: Swarm,
    className: "text-green-700 dark:text-green-200/90",
    pill: {
      labelKey: "sessions.modeCommands.swarmPill",
      titleKey: "sessions.modeCommands.swarmPillTitle",
      className:
        "bg-green-500/15 font-medium text-green-700 hover:bg-green-500/20 dark:bg-green-400/10 dark:text-green-200/90 dark:hover:bg-green-400/15",
    },
    menu: {
      labelKey: "sessions.modeCommands.swarmMenuLabel",
      descriptionKey: "sessions.modeCommands.swarmMenuDescription",
      iconClassName: "text-green-300/75",
      badge: {
        labelKey: "sessions.modeCommands.swarmMenuBadge",
        titleKey: "sessions.modeCommands.swarmMenuBadgeTitle",
        className: "bg-green-300/10 text-green-200/60",
      },
    },
  },
  [ORCHESTRATOR_COMMAND.name]: {
    Icon: Share,
    className: "text-fuchsia-700 dark:text-fuchsia-200/90",
    pill: {
      labelKey: "sessions.modeCommands.orchestratorPill",
      titleKey: "sessions.modeCommands.orchestratorPillTitle",
      className:
        "bg-fuchsia-500/15 font-medium text-fuchsia-700 hover:bg-fuchsia-500/20 dark:bg-fuchsia-400/10 dark:text-fuchsia-200/90 dark:hover:bg-fuchsia-400/15",
    },
    menu: {
      labelKey: "sessions.modeCommands.orchestratorMenuLabel",
      descriptionKey: "sessions.modeCommands.orchestratorMenuDescription",
      iconClassName: "text-fuchsia-300/65",
      badge: {
        labelKey: "sessions.modeCommands.orchestratorMenuBadge",
        className: "bg-fuchsia-300/10 text-fuchsia-200/55",
      },
    },
  },
  [DRAFT_COMMAND.name]: {
    Icon: CircleDashed,
    className: "text-content/70",
    pill: {
      labelKey: "sessions.modeCommands.draftPill",
      titleKey: "sessions.modeCommands.draftPillTitle",
      className:
        "border border-dashed border-content/25 bg-content/5 text-content/70 hover:bg-content/10 hover:text-content",
    },
    menu: {
      labelKey: "sessions.modeCommands.draftMenuLabel",
      descriptionKey: "sessions.modeCommands.draftMenuDescription",
      iconClassName: "text-content-secondary",
    },
  },
  [BTW_COMMAND.name]: {
    Icon: MessageSquare,
    className: "text-emerald-700 dark:text-emerald-200/90",
  },
};

/** First-line indent that, with the `/`, makes room for a mode icon. */
export const MODE_COMMAND_INDENT = "13px";

export type ModeCommandToken = {
  name: string;
  end: number;
  style: ModeCommandStyle;
};

/** Mode commands only take effect at the start of a prompt. */
export function leadingModeCommand(
  text: string,
  names: ReadonlySet<string>,
): ModeCommandToken | null {
  const match = text.match(/^\/([a-z]+)(?=\s|$)/);
  const name = match?.[1];
  if (!match || !name || !names.has(name)) return null;
  const style = MODE_COMMAND_STYLES[name];
  if (!style) return null;
  return { name, end: match[0].length, style };
}

/**
 * The leading command inside a prompt's highlight layer. The `/` keeps its
 * width so the textarea underneath stays in lockstep; the shared first-line
 * indent widens its slot to fit the icon, like the `@` of a file mention.
 */
export function ModeCommandText({
  text,
  mode,
  indent = MODE_COMMAND_INDENT,
  iconClassName = "size-3.5",
}: {
  text: string;
  mode: ModeCommandToken;
  indent?: string;
  iconClassName?: string;
}) {
  return (
    <span className={mode.style.className}>
      <span className="relative">
        <span className="text-transparent">{"/"}</span>
        <mode.style.Icon
          className={`absolute top-1/2 -translate-y-1/2 ${iconClassName}`}
          style={{ left: `-${indent}` }}
        />
      </span>
      <span key={mode.name} className="composer-mode-shimmer">
        {text.slice(1, mode.end)}
      </span>
    </span>
  );
}

/** The tag a mode carries in menus, such as Orchestrator's "v1". */
export function ModeMenuBadge({ name }: { name: string }) {
  const t = useT();
  const badge = MODE_COMMAND_STYLES[name]?.menu?.badge;
  if (!badge) return null;
  return (
    <span
      title={badge.titleKey ? t(badge.titleKey) : undefined}
      className={`mb-px rounded-full px-1.5 py-0.5 text-[9px] font-medium leading-none tracking-wide ${badge.className}`}
    >
      {t(badge.labelKey)}
    </span>
  );
}

export function ModeCommandPill({
  name,
  onClear,
}: {
  name: string;
  onClear: () => void;
}) {
  const t = useT();
  const style = MODE_COMMAND_STYLES[name];
  if (!style?.pill) return null;
  const { Icon, pill } = style;
  const turnOff = t("sessions.modeCommands.turnOff", {
    name: t(pill.titleKey),
  });
  return (
    <button
      type="button"
      title={turnOff}
      aria-label={turnOff}
      onMouseDown={(event) => event.preventDefault()}
      onClick={onClear}
      className={`flex h-6.5 shrink-0 items-center gap-1 rounded-md px-1.5 text-[11px] ${pill.className}`}
    >
      <Icon className="size-3.5" />
      <span className="composer-mode-shimmer">{t(pill.labelKey)}</span>
      <X className="size-3" />
    </button>
  );
}
