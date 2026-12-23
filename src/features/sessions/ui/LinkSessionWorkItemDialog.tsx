import { useT, t as tNow } from "../../../shared/i18n/i18n";
import { useState, type FormEvent } from "react";
import { Modal } from "../../../shared/ui/Modal";
import type { LinkedWorkItem } from "../model/session";
import { parseGithubWorkItemUrl } from "../model/sessionWorkItem";

export function LinkSessionWorkItemDialog({
  initial,
  sessionTitle,
  onSave,
  onClose,
}: {
  initial?: LinkedWorkItem;
  sessionTitle: string;
  onSave: (item: LinkedWorkItem | undefined) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [url, setUrl] = useState(initial?.url ?? "");
  const [error, setError] = useState("");

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const item = parseGithubWorkItemUrl(url.trim());
    if (!item) {
      setError(tNow("sessions.linkWorkItemDialog.invalidUrl"));
      return;
    }
    onSave(item);
  };

  return (
    <Modal
      title={
        initial
          ? t("sessions.linkWorkItemDialog.editTitle")
          : t("sessions.linkWorkItemDialog.linkTitle")
      }
      description={sessionTitle}
      size="sm"
      onClose={onClose}
    >
      <form onSubmit={submit} className="flex flex-col gap-4 p-4 text-[12px]">
        <label className="flex flex-col gap-1.5">
          <span className="font-medium text-content/80">
            {t("sessions.linkWorkItemDialog.urlLabel")}
          </span>
          <input
            // biome-ignore lint/a11y/noAutofocus: baseline: pre-existing violation before Biome adoption
            autoFocus
            type="url"
            value={url}
            aria-label={t("sessions.linkWorkItemDialog.ariaUrlLabel")}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? "linked-work-item-error" : undefined}
            placeholder="https://github.com/owner/repo/pull/123"
            onChange={(event) => {
              setUrl(event.target.value);
              if (error) setError("");
            }}
            className={`h-9 rounded-md border bg-content/5 px-2.5 text-[13px] text-content outline-none placeholder:text-content/30 focus:border-content/30 ${
              error ? "border-red-400/60" : "border-content/10"
            }`}
          />
          {error ? (
            <span id="linked-work-item-error" role="alert" className="text-[11px] text-red-400">
              {error}
            </span>
          ) : (
            <span className="text-[11px] text-content/45">
              {t("sessions.linkWorkItemDialog.pasteHint")}
            </span>
          )}
        </label>
        <div className="flex items-center justify-end gap-2">
          {initial ? (
            <button
              type="button"
              onClick={() => onSave(undefined)}
              className="mr-auto rounded-md px-3 py-1.5 text-red-400 hover:bg-red-400/10 active:scale-[0.97]"
            >
              {t("sessions.linkWorkItemDialog.removeLink")}
            </button>
          ) : null}
          <button
            type="button"
            onClick={onClose}
            className="rounded-md px-3 py-1.5 hover:bg-content/8 active:scale-[0.97]"
          >
            {t("sessions.linkWorkItemDialog.cancel")}
          </button>
          <button
            type="submit"
            className="rounded-md bg-accent px-3 py-1.5 font-medium text-white hover:brightness-110 active:scale-[0.97]"
          >
            {initial
              ? t("sessions.linkWorkItemDialog.updateLink")
              : t("sessions.linkWorkItemDialog.link")}
          </button>
        </div>
      </form>
    </Modal>
  );
}
