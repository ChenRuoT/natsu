import { useEffect, useRef, useState } from "react";
import { useT } from "../../../shared/i18n/i18n";
import { prettyCwd } from "../../../shared/lib/paths";
import { Modal } from "../../../shared/ui/Modal";
import { projectSessionCount } from "../model/projectData";

type Props = {
  name: string;
  path: string;
  onCancel: () => void;
  onConfirm: () => void;
};

/**
 * Delete drops the project from the rail and its saved chats. The folder on
 * disk is left alone; opening it again brings the project back empty.
 */
export function RemoveProjectDialog({ name, path, onCancel, onConfirm }: Props) {
  const t = useT();
  const [sessions, setSessions] = useState<number | null>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let cancelled = false;
    void projectSessionCount(path).then((count) => {
      if (!cancelled) setSessions(count);
    });
    return () => {
      cancelled = true;
    };
  }, [path]);

  return (
    <Modal
      title={t("projects.removeProjectDialog.title", { name })}
      ariaLabel={t("projects.removeProjectDialog.label", { name })}
      size="sm"
      hideClose
      initialFocusRef={cancelRef}
      onClose={onCancel}
    >
      <div className="flex flex-col gap-3 px-4 pb-4 pt-2">
        <div className="flex flex-col gap-1">
          <p className="text-[12px] leading-snug text-content/55">
            {t("projects.removeProjectDialog.body")}
          </p>
          {sessions != null && sessions > 0 ? (
            <p className="text-[12px] leading-snug text-content/45">
              {sessions === 1
                ? t("projects.removeProjectDialog.savedConversations.one")
                : t("projects.removeProjectDialog.savedConversations.other", {
                    count: sessions,
                  })}
            </p>
          ) : null}
          <p className="truncate text-[11px] leading-tight text-content/40">
            {prettyCwd(path)}
          </p>
        </div>

        <div className="flex justify-end gap-2">
          <button
            ref={cancelRef}
            type="button"
            onClick={onCancel}
            className="rounded-md px-3 py-1.5 text-[12px] text-content/70 hover:bg-content/8 hover:text-content"
          >
            {t("projects.removeProjectDialog.cancel")}
          </button>
          <button
            type="button"
            onClick={onConfirm}
            className="rounded-md bg-red-500/20 px-3 py-1.5 text-[12px] font-medium text-red-300 hover:bg-red-500/30"
          >
            {t("projects.removeProjectDialog.delete")}
          </button>
        </div>
      </div>
    </Modal>
  );
}
