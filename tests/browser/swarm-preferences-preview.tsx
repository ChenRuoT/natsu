import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import type { Block, HarnessId } from "../../src/features/sessions/model/session";
import {
  getModelSnapshot,
  resetHarnessModelOverlays,
  setHarnessModels,
  subscribeModels,
} from "../../src/features/sessions/model/models";
import {
  emitHarnessAvailability,
  getHarnessAvailabilitySnapshot,
  markHarnessAvailabilityProbed,
  setHarnessAvailability,
  subscribeHarnessAvailability,
  type HarnessAvailability,
} from "../../src/integrations/harness/core/availabilityState";
import { currentChoices } from "../../src/features/orchestration/model/orchestrationCatalog";
import { SwarmModelPreferencesSettings } from "../../src/features/settings/ui/SettingsView";
import {
  DEFAULT_LIMITS,
  swarmPlanningPrompt,
  type SwarmProposal,
} from "../../src/features/swarm/model/plan";
import {
  loadSwarmModelPreferences,
  resolveSwarmPreferences,
  saveSwarmModelPreferences,
  subscribeSwarmModelPreferences,
} from "../../src/features/swarm/model/preferences";
import { swarm } from "../../src/features/swarm/model/engine";
import { SwarmActions } from "../../src/features/swarm/ui/SwarmActions";
import { SwarmCard } from "../../src/features/swarm/ui/SwarmCard";
import { setLocale, useLocale } from "../../src/shared/i18n/i18n";
import "../../src/styles/index.css";

/**
 * Hand-run interactive prototype preview (no Tauri required):
 * `npm run dev -- --port 1436`, then open /tests/browser/swarm-preferences-preview.html.
 */
swarm.hydrate = async () => {};

type Scenario = "multi" | "single-effort" | "none";

const ALL_OFF: HarnessAvailability = {
  claude: false,
  codex: false,
  cursor: false,
  grok: false,
  opencode: false,
  pi: false,
  omp: false,
  fx: false,
  hermes: false,
  antigravity: false,
  devin: false,
};

function applyScenario(scenario: Scenario) {
  resetHarnessModelOverlays();
  markHarnessAvailabilityProbed();
  if (scenario === "none") {
    setHarnessAvailability({ ...ALL_OFF });
    emitHarnessAvailability();
    return;
  }
  if (scenario === "single-effort") {
    setHarnessAvailability({ ...ALL_OFF, codex: true });
    setHarnessModels("codex", [
      {
        id: "codex:gpt-6.2-sol",
        harness: "codex",
        name: "GPT-6.2-Sol",
        settings: [
          {
            id: "reasoning",
            kind: "select",
            label: "Reasoning",
            value: "medium",
            options: [
              { value: "low", label: "Low" },
              { value: "medium", label: "Medium" },
              { value: "high", label: "High" },
            ],
          },
        ],
      },
    ]);
    emitHarnessAvailability();
    return;
  }
  setHarnessAvailability({
    ...ALL_OFF,
    claude: true,
    codex: true,
    antigravity: true,
  });
  setHarnessModels("claude", [
    {
      id: "claude:opus",
      harness: "claude",
      name: "Opus 5.5",
      settings: [
        {
          id: "effort",
          kind: "select",
          label: "Effort",
          value: "medium",
          options: [
            { value: "low", label: "Low" },
            { value: "medium", label: "Medium" },
            { value: "high", label: "High" },
          ],
        },
      ],
    },
    { id: "claude:sonnet", harness: "claude", name: "Sonnet 5.5" },
  ]);
  setHarnessModels("codex", [
    {
      id: "codex:gpt-6.2-sol",
      harness: "codex",
      name: "GPT-6.2-Sol",
      settings: [
        {
          id: "reasoning",
          kind: "select",
          label: "Reasoning",
          value: "medium",
          options: [
            { value: "low", label: "Low" },
            { value: "medium", label: "Medium" },
            { value: "high", label: "High" },
          ],
        },
      ],
    },
  ]);
  setHarnessModels("antigravity", [
    { id: "antigravity:gemini-4-neon", harness: "antigravity", name: "Gemini 4 Neon" },
  ]);
  emitHarnessAvailability();
}

const params = new URLSearchParams(window.location.search);
setLocale(params.get("lang") === "en" ? "en" : "zh-CN");
const initialScenario = (params.get("scenario") as Scenario) || "multi";
applyScenario(initialScenario);

if (!localStorage.getItem("natsu.swarm.modelPreferences")) {
  saveSwarmModelPreferences({
    version: 1,
    kinds: {
      decide: {
        harness: "claude",
        model: "claude:opus",
        modelSettings: { effort: "high" },
      },
      investigate: {
        harness: "claude",
        model: "claude:sonnet",
      },
    },
    specialties: {
      frontend: {
        harness: "claude",
        model: "claude:opus",
        modelSettings: { effort: "high" },
      },
      backend: {
        harness: "codex",
        model: "codex:gpt-6.2-sol",
        modelSettings: { reasoning: "high" },
      },
      text: {
        harness: "antigravity",
        model: "antigravity:gemini-4-neon",
      },
    },
  });
}

function buildProposal(): SwarmProposal {
  const choices = currentChoices();
  const fallbackChoice = choices[0] ?? {
    harness: "codex" as const,
    model: "codex:gpt-6.2-sol",
    name: "GPT-6.2-Sol",
  };
  const secondChoice = choices[1] ?? fallbackChoice;
  const preferences = resolveSwarmPreferences(
    loadSwarmModelPreferences(),
    choices,
  );
  return {
    version: 1,
    kind: "swarm",
    leadId: "lead",
    cwd: "E:/natsu",
    request: "重构配置解析并补齐中英文测试",
    author: fallbackChoice,
    choices: choices.length ? choices : [fallbackChoice],
    limits: DEFAULT_LIMITS,
    status: "ready",
    title: "配置解析与测试补齐",
    summary:
      "architect 审阅边界并负责方案评审，explorer 只读定位受影响调用点，builder 完成实现与单测。",
    ...(preferences ? { preferences } : {}),
    members: [
      {
        name: "architect",
        role: "架构设计与最终评审",
        brief: "评审配置数据结构与向后兼容性。",
        harness: preferences?.kinds.decide?.harness ?? fallbackChoice.harness,
        model: preferences?.kinds.decide?.model ?? fallbackChoice.model,
        ...(preferences?.kinds.decide?.modelSettings
          ? { modelSettings: preferences.kinds.decide.modelSettings }
          : {}),
        files: [],
        watches: ["ui", "backend", "docs"],
        wake: false,
      },
      {
        name: "ui",
        role: "前端界面与交互实现",
        brief: "实现设置卡片与 SwarmCard 摘要行。",
        harness:
          preferences?.specialties?.frontend?.harness ??
          preferences?.kinds.execute?.harness ??
          fallbackChoice.harness,
        model:
          preferences?.specialties?.frontend?.model ??
          preferences?.kinds.execute?.model ??
          fallbackChoice.model,
        ...(preferences?.specialties?.frontend?.modelSettings
          ? { modelSettings: preferences.specialties.frontend.modelSettings }
          : {}),
        files: ["src/features/settings/ui"],
        watches: [],
        wake: true,
      },
      {
        name: "backend",
        role: "核心数据层与校验逻辑",
        brief: "实现配置解析与提示词注入。",
        harness:
          preferences?.specialties?.backend?.harness ??
          preferences?.kinds.execute?.harness ??
          fallbackChoice.harness,
        model:
          preferences?.specialties?.backend?.model ??
          preferences?.kinds.execute?.model ??
          fallbackChoice.model,
        ...(preferences?.specialties?.backend?.modelSettings
          ? { modelSettings: preferences.specialties.backend.modelSettings }
          : {}),
        files: ["src/features/swarm/model"],
        watches: [],
        wake: true,
      },
      {
        name: "docs",
        role: "双语词条与文档更新",
        brief: "更新中英文词条与使用文档。",
        harness:
          preferences?.specialties?.text?.harness ??
          preferences?.kinds.execute?.harness ??
          secondChoice.harness,
        model:
          preferences?.specialties?.text?.model ??
          preferences?.kinds.execute?.model ??
          secondChoice.model,
        files: ["docs/swarm.md"],
        watches: [],
        wake: true,
      },
    ],
  };
}

function PrototypePreview() {
  const locale = useLocale();
  const [light, setLight] = useState(false);
  const [scenario, setScenario] = useState<Scenario>(initialScenario);
  const [revealLog, setRevealLog] = useState<string | null>(null);
  const [plan, setPlan] = useState<SwarmProposal>(() => buildProposal());

  useSyncExternalStore(subscribeModels, getModelSnapshot, getModelSnapshot);
  useSyncExternalStore(
    subscribeHarnessAvailability,
    getHarnessAvailabilitySnapshot,
    getHarnessAvailabilitySnapshot,
  );
  useSyncExternalStore(
    subscribeSwarmModelPreferences,
    loadSwarmModelPreferences,
    loadSwarmModelPreferences,
  );

  useEffect(() => {
    document.documentElement.classList.toggle("theme-light", light);
  }, [light]);

  const switchScenario = (next: Scenario) => {
    setScenario(next);
    applyScenario(next);
    setPlan(buildProposal());
  };

  const promptSnippet = useMemo(() => {
    const full = swarmPlanningPrompt(plan.request, plan);
    const match = full.match(
      /<user_model_preferences>[\s\S]*?<\/user_model_preferences>/,
    );
    return match?.[0] ?? "（当前无可用偏好：规划提示词与原版逐字节一致，不插入偏好段）";
  }, [plan]);

  const block: Block = { id: "preview-plan", role: "plan", text: "", swarm: plan };
  const btn =
    "rounded-md border border-content/15 px-2.5 py-1 text-[12px] text-content/75 hover:bg-content/8 hover:text-content";

  return (
    <div className="mx-auto max-w-4xl space-y-6 p-6 text-content">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-stroke pb-4">
        <div>
          <h1 className="text-[16px] font-semibold">
            Swarm 角色偏好模型 · 交互原型预览
          </h1>
          <p className="mt-0.5 text-[12px] text-content-secondary">
            上方为 Settings → Providers 中的真实配置卡片，下方为规划态 SwarmCard 快照与注入提示词预览。
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            className={btn}
            onClick={() => setLocale(locale === "zh-CN" ? "en" : "zh-CN")}
          >
            语言：{locale === "zh-CN" ? "简体中文" : "English"}
          </button>
          <button
            type="button"
            className={btn}
            onClick={() => setLight((v) => !v)}
          >
            主题：{light ? "浅色" : "深色"}
          </button>
          {(
            [
              ["multi", "多模型"],
              ["single-effort", "单模型 (含 Effort)"],
              ["none", "无可用 CLI"],
            ] as const
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              className={`${btn} ${scenario === id ? "bg-content/12 text-content" : ""}`}
              onClick={() => switchScenario(id)}
            >
              {label}
            </button>
          ))}
        </div>
      </header>

      <section data-preview-settings>
        <SwarmModelPreferencesSettings
          probing={false}
          onReveal={(section, id) =>
            setRevealLog(`跳转到 Settings → ${section} #${id ?? ""}`)
          }
        />
        {revealLog ? (
          <p className="mt-2 text-[11px] text-accent">{revealLog}</p>
        ) : null}
      </section>

      <section className="space-y-3" data-preview-card>
        <div className="flex items-center justify-between">
          <h2 className="text-[13px] font-semibold">
            SwarmCard 提案态快照预览
          </h2>
          <button
            type="button"
            className={btn}
            onClick={() => setPlan(buildProposal())}
          >
            按当前设置重新生成规划快照
          </button>
        </div>
        <SwarmActions.Provider
          value={{
            update: (_lead, _block, next) => setPlan(next),
            confirm: async () => {},
            retry: () => setPlan(buildProposal()),
            openPreferences: () =>
              setRevealLog("点击「打开设置」→ 跳转 Providers #swarm-model-preferences"),
          }}
        >
          <SwarmCard block={block} />
        </SwarmActions.Provider>
      </section>

      <section className="space-y-1.5" data-preview-prompt>
        <h2 className="text-[13px] font-semibold">
          注入给主会话的规划提示片段
        </h2>
        <pre className="overflow-x-auto whitespace-pre-wrap break-words rounded-xl border border-content/10 bg-content/4 p-3 font-mono text-[11px] leading-5 text-content/75">
          {promptSnippet}
        </pre>
      </section>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<PrototypePreview />);
