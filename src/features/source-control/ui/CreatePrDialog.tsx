import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import {
  gitBranches,
  gitPrCreate,
  gitPush,
  gitRangeContext,
  type GitRangeContext,
} from "../../../platform/tauri/fs";
import type { HarnessId } from "../../sessions/model/session";
import { generatePrContent } from "../../../integrations/harness";
import { isRemoteProjectPath } from "../../projects/model/recents";
import { LAYER } from "../../../shared/lib/layers";
import { Modal } from "../../../shared/ui/Modal";
import { SearchableSelect } from "../../../shared/ui/SearchableSelect";
import {
  GitPullRequest,
  Loader,
  WandSparkles,
  X,
} from "../../../shared/ui/icons";
import { useT } from "../../../shared/i18n/i18n";

export function fallbackPrContentFromRange(range: GitRangeContext): {
  title: string;
  body: string;
  base: string;
  head: string;
} {
  const commits = range.commitSummary.trim();
  const firstCommit = commits
    .split(/\r?\n/, 1)[0]
    ?.replace(/^[0-9a-f]+\s+/i, "")
    .trim();
  const title = firstCommit || `Changes on ${range.head}`;
  const body = [
    commits && `## Commits\n\n${commits}`,
    range.diffSummary.trim() && `## Changes\n\n${range.diffSummary.trim()}`,
  ]
    .filter(Boolean)
    .join("\n\n");
  return { title, body: body || title, base: range.base, head: range.head };
}

export type CreatePrDialogProps = {
  cwd: string;
  head: string;
  defaultBase: string;
  needsPush: boolean;
  textHarness?: HarnessId;
  onCreated: (url: string) => void | Promise<void>;
  onCancel: () => void;
};

export function CreatePrDialog({
  cwd,
  head,
  defaultBase,
  needsPush,
  textHarness,
  onCreated,
  onCancel,
}: CreatePrDialogProps) {
  const t = useT();
  const isRemote = isRemoteProjectPath(cwd);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [base, setBase] = useState(defaultBase);
  const [draft, setDraft] = useState(false);
  const [branchNames, setBranchNames] = useState<string[]>(() =>
    defaultBase && defaultBase !== head ? [defaultBase] : [],
  );
  const [generating, setGenerating] = useState(false);
  const [aiError, setAiError] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const titleInputRef = useRef<HTMLInputElement>(null);
  const mountedRef = useRef(true);
  const titleVersionRef = useRef(0);
  const bodyVersionRef = useRef(0);
  const generateRunRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    const frame = requestAnimationFrame(() => titleInputRef.current?.focus());
    return () => {
      mountedRef.current = false;
      generateRunRef.current += 1;
      cancelAnimationFrame(frame);
    };
  }, []);

  useEffect(() => {
    let active = true;

    void gitRangeContext(cwd)
      .then((range) => {
        if (!active) return;
        const fallback = fallbackPrContentFromRange(range);
        if (titleVersionRef.current === 0) setTitle(fallback.title);
        if (bodyVersionRef.current === 0) setBody(fallback.body);
        if (range.base && range.base !== head) {
          setBase((current) => current || range.base);
          setBranchNames((prev) =>
            prev.includes(range.base) ? prev : [range.base, ...prev],
          );
        }
      })
      .catch(() => {
        if (!active) return;
        if (titleVersionRef.current === 0) {
          setTitle((current) => current || `Changes on ${head}`);
        }
      });

    void gitBranches(cwd)
      .then((listed) => {
        if (!active) return;
        const seen = new Set<string>();
        const ordered: string[] = [];
        const add = (name: string) => {
          const trimmed = name.trim();
          if (!trimmed || trimmed === head || seen.has(trimmed)) return;
          seen.add(trimmed);
          ordered.push(trimmed);
        };
        if (defaultBase) add(defaultBase);
        for (const branch of listed.branches) {
          add(branch.name);
        }
        setBranchNames(ordered);
        setBase((current) => {
          if (current && current !== head) return current;
          return ordered[0] ?? current;
        });
      })
      .catch(() => {
        // Keep the default base branch if listing branches fails.
      });

    return () => {
      active = false;
    };
  }, [cwd, defaultBase, head]);

  const baseOptions = useMemo(() => {
    const names = [...branchNames];
    if (base && base !== head && !names.includes(base)) {
      names.unshift(base);
    }
    return names.map((name) => ({ value: name, label: name }));
  }, [base, branchNames, head]);

  const handleGenerate = async () => {
    if (generating) {
      generateRunRef.current += 1;
      setGenerating(false);
      return;
    }
    if (submitting || isRemote) return;

    const runId = ++generateRunRef.current;
    const startTitleVersion = titleVersionRef.current;
    const startBodyVersion = bodyVersionRef.current;
    setGenerating(true);
    setAiError(null);

    try {
      const content = await generatePrContent(cwd, textHarness);
      if (!mountedRef.current || generateRunRef.current !== runId) return;
      if (!content) {
        setAiError(t("scm.createPrDialog.aiGenerateFailed"));
        return;
      }
      if (
        titleVersionRef.current === startTitleVersion &&
        content.title.trim()
      ) {
        setTitle(content.title.trim());
      }
      if (bodyVersionRef.current === startBodyVersion && content.body.trim()) {
        setBody(content.body.trim());
      }
    } catch (error) {
      if (!mountedRef.current || generateRunRef.current !== runId) return;
      const message =
        error instanceof Error && error.message.trim()
          ? error.message.trim()
          : t("scm.createPrDialog.aiGenerateFailed");
      setAiError(message);
    } finally {
      if (mountedRef.current && generateRunRef.current === runId) {
        setGenerating(false);
      }
    }
  };

  const trimmedTitle = title.trim();
  const trimmedBase = base.trim();
  const canSubmit = Boolean(trimmedTitle && trimmedBase) && !submitting;

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!canSubmit) return;

    generateRunRef.current += 1;
    setGenerating(false);
    setSubmitting(true);
    setSubmitError(null);

    try {
      if (needsPush) {
        await gitPush(cwd);
      }
      const url = await gitPrCreate(
        cwd,
        trimmedTitle,
        body.trim(),
        trimmedBase,
        head,
        draft,
      );
      await onCreated(url);
    } catch (error) {
      if (!mountedRef.current) return;
      setSubmitError(error instanceof Error ? error.message : String(error));
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  };

  return (
    <Modal
      title={t("scm.createPrDialog.title")}
      description={t("scm.createPrDialog.branchesSummary", {
        head,
        base: trimmedBase || defaultBase,
      })}
      size="md"
      fitViewport
      onClose={() => {
        if (!submitting) onCancel();
      }}
    >
      <form
        className="flex flex-col gap-3.5 p-4"
        onSubmit={(event) => void handleSubmit(event)}
      >
        <div className="flex items-end gap-2">
          <div className="flex min-w-0 flex-1 flex-col gap-1.5 text-[12px] text-content/70">
            <span>{t("scm.createPrDialog.baseBranch")}</span>
            <SearchableSelect
              label={t("scm.createPrDialog.baseBranch")}
              value={base}
              disabled={submitting}
              options={baseOptions}
              onChange={setBase}
              placeholder={t("scm.createPrDialog.chooseBaseBranch")}
              searchPlaceholder={t("scm.createPrDialog.searchBranches")}
              emptyLabel={t("scm.createPrDialog.noMatchingBranches")}
              layer={LAYER.dialogPopover}
            />
          </div>

          {!isRemote ? (
            <button
              type="button"
              disabled={submitting}
              onClick={() => void handleGenerate()}
              className="inline-flex h-9 shrink-0 items-center gap-1.5 rounded-md border border-content/10 bg-content/5 px-3 text-[12px] font-medium text-content/85 hover:bg-content/10 hover:text-content disabled:opacity-40"
            >
              {generating ? (
                <>
                  <Loader className="size-3.5 animate-spin" strokeWidth={1.75} />
                  <span>{t("scm.createPrDialog.cancelGenerate")}</span>
                  <X className="size-3" strokeWidth={1.75} />
                </>
              ) : (
                <>
                  <WandSparkles className="size-3.5" strokeWidth={1.75} />
                  <span>{t("scm.createPrDialog.generateWithAi")}</span>
                </>
              )}
            </button>
          ) : null}
        </div>

        {aiError ? (
          <p
            role="status"
            className="rounded-md border border-amber-500/25 bg-amber-500/10 px-2.5 py-1.5 text-[11px] leading-4 text-amber-300"
          >
            {aiError}
          </p>
        ) : null}

        <label className="flex flex-col gap-1.5">
          <span className="text-[12px] font-medium text-content/70">
            {t("scm.createPrDialog.prTitle")}
          </span>
          <input
            ref={titleInputRef}
            type="text"
            value={title}
            placeholder={t("scm.createPrDialog.prTitlePlaceholder")}
            aria-label={t("scm.createPrDialog.prTitle")}
            disabled={submitting}
            onChange={(event) => {
              titleVersionRef.current += 1;
              setTitle(event.target.value);
            }}
            className="h-9 rounded-md border border-content/10 bg-content/5 px-2.5 font-sans text-[13px] text-content outline-none placeholder:text-content/30 focus:border-content/25 disabled:opacity-50"
          />
        </label>

        <label className="flex flex-col gap-1.5">
          <span className="text-[12px] font-medium text-content/70">
            {t("scm.createPrDialog.description")}
          </span>
          <textarea
            rows={7}
            value={body}
            placeholder={t("scm.createPrDialog.descriptionPlaceholder")}
            aria-label={t("scm.createPrDialog.description")}
            disabled={submitting}
            onChange={(event) => {
              bodyVersionRef.current += 1;
              setBody(event.target.value);
            }}
            className="min-h-[140px] w-full resize-y rounded-md border border-content/10 bg-content/5 px-2.5 py-2 font-sans text-[13px] leading-5 text-content outline-none placeholder:text-content/30 focus:border-content/25 disabled:opacity-50"
          />
        </label>

        <label className="inline-flex w-fit cursor-pointer items-center gap-2 select-none text-[12px] text-content/80">
          <input
            type="checkbox"
            checked={draft}
            disabled={submitting}
            onChange={(event) => setDraft(event.target.checked)}
            className="size-3.5 rounded border-content/25 accent-accent"
          />
          <span>{t("scm.createPrDialog.createAsDraft")}</span>
        </label>

        {submitError ? (
          <p role="alert" className="text-[11px] leading-4 text-red-400/90">
            {submitError}
          </p>
        ) : null}

        <div className="flex justify-end gap-2 pt-1">
          <button
            type="button"
            disabled={submitting}
            onClick={onCancel}
            className="rounded-md px-3 py-1.5 text-[12px] text-content/70 hover:bg-content/8 hover:text-content disabled:opacity-40"
          >
            {t("scm.createPrDialog.cancel")}
          </button>
          <button
            type="submit"
            disabled={!canSubmit}
            className="inline-flex items-center gap-1.5 rounded-md bg-content px-3 py-1.5 text-[12px] font-medium text-background-base hover:bg-content/80 disabled:opacity-40"
          >
            {submitting ? (
              <Loader className="size-3.5 animate-spin" strokeWidth={1.75} />
            ) : (
              <GitPullRequest className="size-3.5" strokeWidth={1.75} />
            )}
            {draft
              ? t("scm.createPrDialog.submitDraft")
              : t("scm.createPrDialog.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
