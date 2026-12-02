import { invoke } from "@tauri-apps/api/core";
import { useRef, useState } from "react";
import { formatUsagePercent } from "../../features/providers/model/rateLimits";
import { HarnessIcon } from "../../features/sessions/ui/HarnessIcon";
import { useShowRemainingUsage } from "../../features/settings/model/displayPrefs";
import { useLocale, useT } from "../../shared/i18n/i18n";
import { Popover } from "../../shared/ui/Popover";
import { RefreshCw } from "../../shared/ui/icons";
import { USAGE_CHIP_CLASSES, USAGE_REFRESH_CLASSES, type UsageChipVariant } from "./UsageProviderChip";

type QuotaBucket = {
  id: string;
  name: string;
  window: string | null;
  remainingFraction: number;
  resetTime: string | null;
};

type QuotaResult =
  | { status: "ok"; groups: { name: string; buckets: QuotaBucket[] }[] }
  | { status: "cliUnavailable" | "signInRequired" | "timedOut" | "unavailable" | "error" };

const statusLabels = {
  cliUnavailable: "shell.antigravityUsage.cliUnavailable",
  signInRequired: "shell.antigravityUsage.signInRequired",
  timedOut: "shell.antigravityUsage.timedOut",
  unavailable: "shell.antigravityUsage.unavailable",
  error: "shell.antigravityUsage.error",
} as const;

let inflight: Promise<QuotaResult> | undefined;

function requestQuota(): Promise<QuotaResult> {
  inflight ??= invoke<QuotaResult>("fetch_antigravity_usage")
    .catch(() => ({ status: "error" as const }))
    .finally(() => { inflight = undefined; });
  return inflight;
}

export function AntigravityUsage({ variant }: { variant: UsageChipVariant }) {
  const t = useT();
  const locale = useLocale();
  const showRemaining = useShowRemainingUsage();
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [quota, setQuota] = useState<QuotaResult>();
  const title = t("shell.antigravityUsage.title");
  const refreshLabel = t("shell.usageFooter.refreshUsage");

  function refresh() {
    if (pending) return;
    setPending(true);
    void requestQuota().then(setQuota).finally(() => setPending(false));
  }

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={USAGE_CHIP_CLASSES[variant]}
        title={title}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => {
          if (!open) refresh();
          setOpen(!open);
        }}
      >
        <HarnessIcon harness="antigravity" className="size-3 shrink-0" />
        {title}
      </button>
      {open ? (
        <Popover
          anchor={trigger}
          side="top"
          align="start"
          gap={6}
          width={304}
          maxHeight={360}
          role="dialog"
          aria-label={title}
          onDismiss={(reason) => {
            setOpen(false);
            if (reason === "escape") trigger.current?.focus();
          }}
        >
          <div className="space-y-3 overflow-y-auto p-3 text-xs text-content" aria-busy={pending}>
            <div className="flex items-center justify-between gap-2">
              <span className="font-medium">{title}</span>
              <button type="button" title={refreshLabel} aria-label={refreshLabel}
                disabled={pending} className={USAGE_REFRESH_CLASSES[variant]} onClick={refresh}>
                <RefreshCw className={`size-3 ${pending ? "motion-safe:animate-spin" : ""}`} aria-hidden />
              </button>
            </div>
            {quota?.status === "ok" ? quota.groups.map((group) => (
              <section key={`${group.name}:${group.buckets[0]?.id}`} className="space-y-1.5">
                <h3 className="font-medium text-content/70">{group.name}</h3>
                <dl className="space-y-1.5">
                  {group.buckets.map((bucket) => {
                    const remaining = bucket.remainingFraction * 100;
                    const value = formatUsagePercent(showRemaining ? remaining : 100 - remaining);
                    const reset = bucket.resetTime ? Date.parse(bucket.resetTime) : NaN;
                    const window = bucket.window === "weekly" ? t("shell.antigravityUsage.weekly")
                      : bucket.window === "five_hour" || /^(5h|5-hour)$/i.test(bucket.window ?? "")
                        ? t("shell.antigravityUsage.fiveHours") : bucket.name;
                    return (
                      <div key={bucket.id} className="grid grid-cols-[1fr_auto] gap-x-3">
                        <dt>{window}</dt>
                        <dd className="tabular-nums">
                          {t(showRemaining ? "shell.antigravityUsage.remaining" : "shell.antigravityUsage.used", { value })}
                        </dd>
                        {Number.isFinite(reset) ? (
                          <dd className="col-span-2 text-content/50">
                            {t("shell.antigravityUsage.resetAt", { time: new Date(reset).toLocaleString(locale) })}
                          </dd>
                        ) : null}
                      </div>
                    );
                  })}
                </dl>
              </section>
            )) : (
              <p role="status" className="text-content/65">
                {pending || !quota ? t("shell.antigravityUsage.loading") : t(statusLabels[quota.status])}
              </p>
            )}
          </div>
        </Popover>
      ) : null}
    </>
  );
}
