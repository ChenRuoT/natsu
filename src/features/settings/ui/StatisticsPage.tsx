import { invoke } from "@tauri-apps/api/core";
import { useEffect, useMemo, useState } from "react";
import { useRovingTabIndex } from "../../../shared/hooks/useRovingTabIndex";
import { useLocale, useT, type MessageKey } from "../../../shared/i18n/i18n";
import { PercentageBar } from "../../../shared/ui/PercentageBar";
import { ChevronRight, RefreshCw } from "../../../shared/ui/icons";
import {
  modelEfficiency,
  rangeStart,
  summarize,
  type Rates,
  type UsageMetric,
  type UsageRange,
  type UsageTurn,
} from "../model/usageStatistics";
import {
  UsageActivityChart,
  defaultChartMode,
  metricAccent,
  useMetricFormat,
} from "./UsageActivityChart";
import { UsageFrontier } from "./UsageFrontier";
import {
  CARD,
  ProviderMark,
  Section,
  Segmented,
  providerTitle,
} from "./usageChartParts";

const storageKey = "natsu.statistics.modelRates";
const rangeLabels = {
  "24h": "settings.statistics.24h",
  "7d": "settings.statistics.7d",
  "30d": "settings.statistics.30d",
  "365d": "settings.statistics.365d",
} as const satisfies Record<UsageRange, MessageKey>;
const metricLabels = {
  input: "settings.statistics.inputTokens",
  output: "settings.statistics.outputTokens",
  cache: "settings.statistics.cache",
  cost: "settings.statistics.turnCost",
} as const satisfies Record<UsageMetric, MessageKey>;

/** The speed column gives way first; the frontier below carries the figure. */
const narrowHidden = "@max-[639px]/settings:hidden";

function loadRates(): Rates {
  try {
    return JSON.parse(localStorage.getItem(storageKey) ?? "{}") ?? {};
  } catch {
    return {};
  }
}

export function StatisticsPage({
  initialRange = "24h",
}: {
  initialRange?: UsageRange;
}) {
  const [today, setToday] = useState(() => new Date());
  const t = useT();
  const locale = useLocale();
  const compact = new Intl.NumberFormat(locale, {
    notation: "compact",
    maximumFractionDigits: 1,
  });
  const money = useMetricFormat("cost");
  const speed = new Intl.NumberFormat(locale, {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });

  const [range, setRange] = useState<UsageRange>(initialRange);
  const [chartMode, setChartMode] = useState(() =>
    defaultChartMode(initialRange),
  );
  const [metric, setMetric] = useState<UsageMetric>("input");
  const [rates, setRates] = useState(loadRates);
  const [ratesOpen, setRatesOpen] = useState(false);
  const [rows, setRows] = useState<UsageTurn[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [storageError, setStorageError] = useState(false);
  useEffect(() => {
    let active = true;
    setError("");
    setLoading(true);
    invoke<UsageTurn[]>("session_usage_turns", {
      since: rangeStart(today, "365d").getTime(),
    })
      .then((data) => {
        if (active) setRows(data ?? []);
      })
      .catch((e) => {
        if (active) setError(String(e));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [today]);
  const start = useMemo(() => rangeStart(today, range), [today, range]);
  const [selectedProvider, setSelectedProvider] = useState<string | null>(null);
  const [selectedModel, setSelectedModel] = useState<string | null>(null);
  const providers = useMemo(
    () => [...new Set(rows?.map((row) => row.provider))].sort(),
    [rows],
  );
  const providerFilter =
    selectedProvider && providers.includes(selectedProvider)
      ? selectedProvider
      : null;
  const { total, models, activity, modelActivity, speeds } = useMemo(
    () =>
      summarize(
        providerFilter
          ? (rows ?? []).filter((row) => row.provider === providerFilter)
          : (rows ?? []),
        today,
        range,
        rates,
      ),
    [rows, providerFilter, today, range, rates],
  );
  const efficiency = useMemo(
    () => modelEfficiency(models, speeds),
    [models, speeds],
  );
  const entries = [...models].sort(
    (a, b) => b[1].input + b[1].output - a[1].input - a[1].output,
  );
  const emphasis =
    selectedModel && models.has(selectedModel) ? selectedModel : null;
  const modelLabel = (key: string) =>
    (JSON.parse(key) as [string, string | null])[1] ??
    t("settings.statistics.unknownModel");
  function updateRate(key: string, field: "input" | "output", value: string) {
    const next = {
      ...rates,
      [key]: { ...(rates[key] ?? { input: "", output: "" }), [field]: value },
    };
    setRates(next);
    try {
      localStorage.setItem(storageKey, JSON.stringify(next));
      setStorageError(false);
    } catch {
      setStorageError(true);
    }
  }
  const tiles: Record<UsageMetric, { value: string; note: string }> = {
    input: {
      value: compact.format(total.input),
      note: t("settings.statistics.cacheInfo"),
    },
    output: {
      value: compact.format(total.output),
      note: t("settings.statistics.metered", { count: total.turns }),
    },
    cache: {
      value: total.eligible
        ? ((100 * total.reads) / total.eligible).toFixed(1) + "%"
        : "—",
      note: t("settings.statistics.cacheScope"),
    },
    cost: {
      value: total.priced ? money(total.reported + total.estimated) : "—",
      note: t("settings.statistics.priced", {
        priced: total.priced,
        turns: total.turns,
      }),
    },
  };
  const tokenTotal = total.input + total.output;
  const metricKeys = Object.keys(tiles) as UsageMetric[];
  const metricRoving = useRovingTabIndex({
    items: metricKeys,
    activeId: metric,
    onSelect: setMetric,
    orientation: "horizontal",
  });
  return (
    <div className="min-w-0">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <Segmented
          label={t("settings.statistics.timeRange")}
          value={range}
          onChange={(next) => {
            if (next === range) return;
            setRange(next);
            setChartMode(defaultChartMode(next));
          }}
          options={(Object.keys(rangeLabels) as UsageRange[]).map((value) => ({
            value,
            label: t(rangeLabels[value]),
          }))}
        />
        {providers.length > 1 && (
          <Segmented<string>
            label={t("settings.statistics.provider")}
            value={providerFilter ?? ""}
            onChange={(next) => setSelectedProvider(next || null)}
            options={[
              { value: "", label: t("settings.statistics.allProviders") },
              ...providers.map((provider) => ({
                value: provider,
                label: (
                  <>
                    <ProviderMark provider={provider} />
                    {providerTitle(provider)}
                  </>
                ),
              })),
            ]}
          />
        )}
        <button
          type="button"
          onClick={() => setToday(new Date())}
          aria-label={t("settings.statistics.refresh")}
          title={t("settings.statistics.refresh")}
          className="ml-auto grid size-7 place-items-center rounded-md text-content/45 transition-transform duration-150 hover:bg-content/10 hover:text-content active:scale-[0.96]"
        >
          <RefreshCw
            className={`size-3.5 ${loading && rows ? "animate-spin" : ""}`}
            strokeWidth={1.75}
          />
        </button>
      </div>
      {error ? (
        <p role="alert" className="pt-4 text-[13px] text-content/70">
          {t("settings.statistics.loadError", { error })}
        </p>
      ) : !rows ? (
        <p role="status" className="pt-4 text-[12px] text-content/45">
          {t("settings.statistics.loading")}
        </p>
      ) : (
        <div
          className={`transition-opacity duration-150 ${loading ? "opacity-60" : ""}`}
        >
          <section
            aria-label={t("settings.statistics.activity")}
            className={`mt-4 ${CARD}`}
          >
            <div
              role="tablist"
              aria-label={t("settings.statistics.metric")}
              className="grid grid-cols-2 border-b border-content/5 @min-[640px]/settings:grid-cols-4"
            >
              {metricKeys.map((key) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={metric === key}
                  {...metricRoving.getItemProps(key)}
                  onClick={() => setMetric(key)}
                  className={`group relative min-w-0 border-content/5 px-4 py-3 text-left transition-colors odd:border-r @max-[639px]/settings:[&:nth-child(-n+2)]:border-b @min-[640px]/settings:border-r @min-[640px]/settings:last:border-r-0 focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-accent ${metricAccent(key)} ${
                    metric === key
                      ? "bg-content/[0.04]"
                      : "hover:bg-content/[0.03]"
                  }`}
                >
                  <i
                    className={`absolute inset-x-0 top-0 h-0.5 bg-[var(--usage-accent)] transition-opacity ${
                      metric === key ? "opacity-100" : "opacity-0"
                    }`}
                  />
                  <div
                    className={`text-[12px] ${metric === key ? "text-content/75" : "text-content/45 group-hover:text-content/65"}`}
                  >
                    {t(metricLabels[key])}
                  </div>
                  <div className="my-0.5 text-[22px] font-semibold leading-8 text-content">
                    {tiles[key].value}
                  </div>
                  <div className="truncate text-[11px] text-content/45">
                    {tiles[key].note}
                  </div>
                </button>
              ))}
            </div>
            <UsageActivityChart
              metric={metric}
              label={t(metricLabels[metric])}
              mode={chartMode}
              onModeChange={setChartMode}
              activity={activity}
              modelActivity={modelActivity}
              emphasis={emphasis}
              modelLabel={modelLabel}
              start={start}
              range={range}
              end={today}
            />
          </section>

          <Section
            title={t("settings.statistics.modelUsage")}
            description={
              entries.length
                ? t("settings.statistics.modelUsageInfo") +
                  (total.priced
                    ? " " +
                      t("settings.statistics.costSplit", {
                        reported: money(total.reported),
                        estimated: money(total.estimated),
                      })
                    : "")
                : undefined
            }
          >
            {entries.length ? (
              <>
                <div className="overflow-x-auto">
                  <table className="w-full min-w-[30rem] text-right text-[12px] tabular-nums">
                    <thead className="text-[11px] text-content/45">
                      <tr>
                        {[
                          t("settings.statistics.model"),
                          t("settings.statistics.turns"),
                          t("settings.statistics.input"),
                          t("settings.statistics.output"),
                          t("settings.statistics.share"),
                          t("settings.statistics.speedColumn"),
                          t("settings.statistics.cost"),
                        ].map((s, i) => (
                          <th
                            key={s}
                            scope="col"
                            className={`whitespace-nowrap px-2 pb-2 pt-2.5 font-normal first:pl-4 last:pr-4 ${i === 0 || i === 4 ? "text-left" : ""} ${i === 5 ? narrowHidden : ""}`}
                          >
                            {s}
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody>
                      {entries.map(([key, m]) => {
                        const [provider, model] = JSON.parse(key) as [
                          string,
                          string | null,
                        ];
                        const share = tokenTotal
                          ? (100 * (m.input + m.output)) / tokenTotal
                          : 0;
                        const pace = efficiency.find((e) => e.key === key);
                        const selected = emphasis === key;
                        return (
                          <tr
                            key={key}
                            onClick={() =>
                              setSelectedModel(selected ? null : key)
                            }
                            className={`cursor-pointer border-t border-content/5 transition-colors ${selected ? "bg-selection" : "hover:bg-content/[0.03]"}`}
                          >
                            <td className="py-2.5 pl-4 pr-2 text-left">
                              <button
                                type="button"
                                aria-pressed={selected}
                                title={t("settings.statistics.highlight")}
                                className="flex w-full items-center gap-3 rounded-md text-left outline-none focus-visible:ring-1 focus-visible:ring-content/30"
                              >
                                <span
                                  className={`grid size-7 shrink-0 place-items-center rounded-lg ring-1 ring-inset ${selected ? "bg-brand-glacier/20 ring-brand-glacier/40" : "bg-content/[0.05] ring-content/[0.06]"}`}
                                >
                                  <ProviderMark provider={provider} />
                                </span>
                                <span className="min-w-0">
                                  <span className="block truncate text-[13px] font-medium text-content">
                                    {model ??
                                      t("settings.statistics.unknownModel")}
                                  </span>
                                  <span className="block text-[12px] text-content/45">
                                    {providerTitle(provider)}
                                  </span>
                                </span>
                              </button>
                            </td>
                            <td className="px-2">{m.turns}</td>
                            <td
                              className="px-2"
                              title={m.input.toLocaleString(locale)}
                            >
                              {compact.format(m.input)}
                            </td>
                            <td
                              className="px-2"
                              title={m.output.toLocaleString(locale)}
                            >
                              {compact.format(m.output)}
                            </td>
                            <td className="w-[22%] min-w-28 px-2">
                              <div className="flex items-center gap-2.5">
                                <div className="min-w-0 flex-1 [&>div]:mt-0">
                                  <PercentageBar
                                    value={share}
                                    label={t("settings.statistics.share")}
                                    fillClassName="bg-brand-glacier"
                                  />
                                </div>
                                <span className="w-11 shrink-0 text-right text-content/70">
                                  {share.toFixed(1)}%
                                </span>
                              </div>
                            </td>
                            <td
                              className={`whitespace-nowrap px-2 text-content/70 ${narrowHidden}`}
                            >
                              {pace ? speed.format(pace.speed) : "—"}
                            </td>
                            <td className="pl-2 pr-4">
                              {m.priced ? money(m.reported + m.estimated) : "—"}
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
                <div className="border-t border-content/5">
                  <button
                    type="button"
                    aria-expanded={ratesOpen}
                    onClick={() => setRatesOpen((open) => !open)}
                    className="flex w-full items-center gap-2 px-4 py-2.5 text-left text-[12px] text-content/60 hover:text-content"
                  >
                    <ChevronRight
                      className={`size-3.5 transition-transform duration-150 ${ratesOpen ? "rotate-90" : ""}`}
                      strokeWidth={1.75}
                    />
                    {t("settings.statistics.estimate")}
                  </button>
                  {ratesOpen && (
                    <div className="px-4 pb-3.5">
                      <p className="max-w-2xl pb-3 text-[12px] leading-relaxed text-content/45">
                        {t("settings.statistics.rateHelp")}
                      </p>
                      <div className="grid gap-2">
                        {entries.map(([key]) => {
                          const [provider, model] = JSON.parse(key) as [
                            string,
                            string | null,
                          ];
                          return (
                            model && (
                              <div
                                key={key}
                                className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[12px]"
                              >
                                <span className="inline-flex min-w-40 flex-1 items-center gap-1.5 text-content/80">
                                  <ProviderMark provider={provider} />
                                  {model}
                                </span>
                                {(["input", "output"] as const).map((field) => (
                                  <label
                                    key={field}
                                    className="inline-flex items-center gap-2 text-content/45"
                                  >
                                    {t(
                                      field === "input"
                                        ? "settings.statistics.inputRate"
                                        : "settings.statistics.outputRate",
                                    )}
                                    <input
                                      aria-label={t(
                                        field === "input"
                                          ? "settings.statistics.inputRateLabel"
                                          : "settings.statistics.outputRateLabel",
                                        { provider, model },
                                      )}
                                      type="number"
                                      min="0"
                                      step="any"
                                      placeholder="—"
                                      value={rates[key]?.[field] ?? ""}
                                      onChange={(e) =>
                                        updateRate(key, field, e.target.value)
                                      }
                                      className="w-20 rounded-md border border-content/10 bg-transparent px-2 py-1 text-right text-content tabular-nums outline-none placeholder:text-content/25 focus:border-content/30"
                                    />
                                  </label>
                                ))}
                              </div>
                            )
                          );
                        })}
                      </div>
                      {storageError && (
                        <p role="alert" className="pt-2 text-[12px]">
                          {t("settings.statistics.storageError")}
                        </p>
                      )}
                    </div>
                  )}
                </div>
              </>
            ) : (
              <p className="px-4 py-8 text-center text-[12px] text-content/45">
                {t("settings.statistics.empty")}
              </p>
            )}
          </Section>

          <UsageFrontier
            models={efficiency}
            modelCount={entries.filter(([key]) => JSON.parse(key)[1]).length}
          />
        </div>
      )}
    </div>
  );
}
