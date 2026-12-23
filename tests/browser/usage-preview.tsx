import { mockIPC } from "@tauri-apps/api/mocks";
import { createRoot } from "react-dom/client";
import { StatisticsPage } from "../../src/features/settings/ui/StatisticsPage";
import type { UsageTurn } from "../../src/features/settings/model/usageStatistics";
import { setLocale } from "../../src/shared/i18n/i18n";
import "../../src/styles/index.css";

function demoTurns(end: Date): UsageTurn[] {
  const turns: UsageTurn[] = [];
  const models = [
    ["codex", "codex-demo"],
    ["claude", "sonnet-demo"],
    ["opencode", "local-demo"],
  ] as const;
  function add(at: number, intensity: number, seed: number, unknown = false) {
    const [provider, model] = models[seed % models.length];
    const input = Math.round(8 * 10 ** intensity);
    const output = Math.ceil(input * (0.08 + (seed % 7) / 30));
    const reads = Math.floor((input * ((seed * 13) % 96)) / 100);
    turns.push({
      id: "preview-" + turns.length,
      at,
      provider,
      model,
      duration: 1600 + output * (provider === "codex" ? 12 : provider === "claude" ? 3 : 8),
      metrics: {
        inputTokens: provider === "codex" || unknown ? input : input - reads,
        outputTokens: output,
        ...(unknown
          ? {}
          : { cacheReadTokens: reads, cacheHitPercent: (100 * reads) / input }),
        ...(!unknown && (provider !== "opencode" || seed % 2 === 0)
          ? { costUsd: ((input + 4 * output) * (1 + (seed % 3))) / 1e6 }
          : {}),
      },
    });
  }
  for (let ago = 364; ago >= 1; ago--) {
    const day = new Date(end);
    day.setDate(day.getDate() - ago);
    if (ago % 13 === 0 || (day.getDay() === 0 && ago % 3 !== 0)) continue;
    for (let i = 0; i < 1 + (ago % 5); i++) {
      day.setHours(7 + i * 3, (ago * 7) % 60, 0, 0);
      add(day.getTime(), ((ago * 17 + i) % 48) / 10, ago + i, ago % 11 === 0);
    }
  }
  for (let hour = 0; hour < 24; hour++) {
    if (hour % 7 === 3) continue;
    add(
      end.getTime() - (hour * 60 + 2) * 60000,
      ((hour * 7) % 48) / 10,
      hour,
      hour % 6 === 1,
    );
  }
  return turns;
}

const preview = new URLSearchParams(location.search);
const initialRange = (["24h", "7d", "30d", "365d"] as const).find(
  range => range === preview.get("range"),
) ?? "365d";
document.documentElement.classList.toggle("theme-light", preview.get("theme") === "light");
const english = preview.get("lang") === "en";
setLocale(english ? "en" : "zh-CN");
document.documentElement.lang = english ? "en" : "zh-CN";
const title = english ? "Usage statistics preview" : "用量统计目检";
document.title = title;
const root = createRoot(document.getElementById("root")!);
const localSnapshot = import.meta.env.MODE === "usage-local";

async function loadRows(): Promise<UsageTurn[]> {
  if (!localSnapshot) return demoTurns(new Date());
  const response = await fetch("/__local_usage_snapshot", { cache: "no-store" });
  if (!response.ok) throw new Error(String(response.status));
  return response.json();
}

loadRows().then((rows) => {
  mockIPC((cmd) => {
    if (cmd === "session_usage_turns") return rows;
    throw new Error("Unsupported preview command: " + cmd);
  });
  const source = localSnapshot
    ? (english ? "Local snapshot · Codex / Claude Code" : "本机快照 · Codex / Claude Code")
    : (english ? "Sample data" : "模拟数据");
  root.render(
    <main className="h-screen overflow-y-auto bg-background-base text-content">
      <div className="@container/settings mx-auto max-w-5xl px-5 py-7">
        <h1 className="text-lg font-medium">{title}</h1>
        <p className="mb-5 mt-1 text-xs text-content-secondary">
          {source} · {english ? `${rows.length} turns · Last 365 days` : `${rows.length} 个回合 · 最近 365 天`}
        </p>
        <StatisticsPage initialRange={initialRange} />
      </div>
    </main>,
  );
}).catch(() => {
  root.render(<p role="alert">{english ? "Could not load the usage snapshot." : "无法载入用量快照。"}</p>);
});
