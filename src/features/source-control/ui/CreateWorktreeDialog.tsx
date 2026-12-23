import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useProjectBranchesState } from "../hooks/useProjectBranches";
import { LAYER } from "../../../shared/lib/layers";
import { createWorktree, type Worktree } from "../model/worktrees";
import { prettyCwd } from "../../../shared/lib/paths";
import { Modal } from "../../../shared/ui/Modal";
import { SearchableSelect } from "../../../shared/ui/SearchableSelect";
import { Loader } from "../../../shared/ui/icons";
import { useT } from "../../../shared/i18n/i18n";

export function CreateWorktreeDialog({
  cwd,
  baseCwd,
  defaultRoot,
  onCreated,
  onCancel,
}: {
  cwd: string;
  baseCwd: string;
  defaultRoot?: string;
  onCreated: (tree: Worktree) => void | Promise<void>;
  onCancel: () => void;
}) {
  const t = useT();
  const { branches } = useProjectBranchesState(baseCwd, true);
  const [name, setName] = useState("");
  const [base, setBase] = useState("HEAD");
  const [existing, setExisting] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (existing) return;
    const frame = requestAnimationFrame(() => input.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [existing]);
  const localBranches = useMemo(
    () =>
      (branches?.branches ?? [])
        .filter((branch) => !branch.remote)
        .map((branch) => ({ value: branch.name, label: branch.name })),
    [branches],
  );
  const baseOptions = useMemo(
    () => [
      {
        value: "HEAD",
        label: branches?.current
          ? t("scm.createWorktreeDialog.currentCommitOn", {
              branch: branches.current,
            })
          : t("scm.createWorktreeDialog.currentCommit"),
        keywords: "HEAD current commit",
      },
      ...(branches?.branches ?? []).map((branch) => {
        const ref = branch.remote
          ? `${branch.remote}/${branch.name}`
          : branch.name;
        return { value: ref, label: ref };
      }),
    ],
    [branches, t],
  );
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || !name.trim()) return;
    setBusy(true);
    setError(undefined);
    try {
      const tree = await createWorktree(baseCwd, name.trim(), base, existing);
      await onCreated(tree);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };
  const field =
    "h-9 rounded-md border border-content/10 bg-background-base px-2.5 text-[13px] outline-none focus:border-content/25 disabled:opacity-50";
  return (
    <Modal
      title={t("scm.createWorktreeDialog.createWorktree")}
      size="sm"
      onClose={() => {
        if (!busy) onCancel();
      }}
    >
      <form
        className="flex flex-col gap-4 p-4"
        onSubmit={(e) => void submit(e)}
      >
        <p className="text-[12px] text-content-secondary">
          {t("scm.createWorktreeDialog.independentCopy", {
            path: prettyCwd(cwd),
          })}
        </p>
        <div className="flex flex-col gap-1.5 text-[12px] text-content/70">
          <span>{t("scm.createWorktreeDialog.branch")}</span>
          <SearchableSelect
            label={t("scm.createWorktreeDialog.branchType")}
            disabled={busy}
            value={existing ? "existing" : "new"}
            options={[
              {
                value: "new",
                label: t("scm.createWorktreeDialog.createNewBranch"),
              },
              {
                value: "existing",
                label: t("scm.createWorktreeDialog.useExistingBranch"),
              },
            ]}
            onChange={(value) => {
              setExisting(value === "existing");
              setName("");
            }}
            searchPlaceholder={t("scm.createWorktreeDialog.searchOptions")}
            layer={LAYER.dialogPopover}
          />
        </div>
        <div className="flex flex-col gap-1.5 text-[12px] text-content/70">
          <span>
            {existing
              ? t("scm.createWorktreeDialog.existingBranch")
              : t("scm.createWorktreeDialog.newBranchName")}
          </span>
          {existing ? (
            <SearchableSelect
              label={t("scm.createWorktreeDialog.existingBranch")}
              value={name}
              disabled={busy}
              options={localBranches}
              onChange={setName}
              placeholder={t("scm.createWorktreeDialog.chooseBranch")}
              searchPlaceholder={t(
                "scm.createWorktreeDialog.searchLocalBranches",
              )}
              emptyLabel={t("scm.createWorktreeDialog.noMatchingLocalBranches")}
              layer={LAYER.dialogPopover}
            />
          ) : (
            <input
              ref={input}
              aria-label={t("scm.createWorktreeDialog.newBranchName")}
              className={field}
              value={name}
              disabled={busy}
              placeholder="feature/my-task"
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setName(e.target.value)}
            />
          )}
        </div>
        {!existing && (
          <div className="flex flex-col gap-1.5 text-[12px] text-content/70">
            <span>{t("scm.createWorktreeDialog.startFrom")}</span>
            <SearchableSelect
              label={t("scm.createWorktreeDialog.startFrom")}
              value={base}
              disabled={busy}
              options={baseOptions}
              onChange={setBase}
              searchPlaceholder={t(
                "scm.createWorktreeDialog.searchBranchesAndRefs",
              )}
              layer={LAYER.dialogPopover}
            />
          </div>
        )}
        {defaultRoot && (
          <p className="break-all text-[11px] text-content-muted">
            {t("scm.createWorktreeDialog.createdIn", {
              path: prettyCwd(defaultRoot),
            })}
          </p>
        )}
        {error && (
          <p role="alert" className="text-[12px] text-red-400">
            {error}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onCancel}
            className="rounded-md px-3 py-1.5 text-[12px] hover:bg-content/8 active:scale-[0.97]"
          >
            {t("scm.createWorktreeDialog.cancel")}
          </button>
          <button
            type="submit"
            disabled={busy || !name.trim()}
            className="inline-flex items-center gap-1.5 rounded-md bg-content px-3 py-1.5 text-[12px] font-medium text-background-base disabled:opacity-40 active:scale-[0.97]"
          >
            {busy && <Loader className="size-3.5 animate-spin" />}
            {t("scm.createWorktreeDialog.createWorktree")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
