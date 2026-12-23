import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import { useT, type MessageKey } from "../../../shared/i18n/i18n";
import { richText } from "../../../shared/i18n/rich";
import { Internet, Loader, Plus, Trash2 } from "../../../shared/ui/icons";
import { setupMessage } from "../model/setupMessages";
import {
  connectMachine,
  disconnectMachine,
  refreshRemoteMachines,
  remoteRequest,
  useRemoteMachines,
} from "../model/connections";
import {
  REMOTE_PROVIDERS,
  type HostDescriptor,
  type RemoteMachine,
  type SshSetup,
} from "../model/protocol";

const input =
  "w-full rounded-lg border border-content/15 bg-content/3 px-3 py-2 text-[13px] outline-none focus:border-content/35";
const button =
  "rounded-lg bg-selection px-3 py-2 text-[13px] font-medium hover:bg-selection-hover disabled:opacity-40";

export function ConnectionsSettings() {
  const t = useT();
  const { machines, loaded } = useRemoteMachines();
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [target, setTarget] = useState("");
  const [port, setPort] = useState("");
  const [jobId, setJobId] = useState<string>();
  const [job, setJob] = useState<SshSetup>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [answer, setAnswer] = useState("");
  const [answering, setAnswering] = useState(false);
  const [status, setStatus] = useState<Record<string, MessageKey>>({});
  const [needsUpdate, setNeedsUpdate] = useState<Record<string, boolean>>({});
  const [updatingMachine, setUpdatingMachine] = useState<string>();
  const [removing, setRemoving] = useState<string>();
  const [revoking, setRevoking] = useState(false);
  const [url, setUrl] = useState("http://127.0.0.1:3774");
  const [token, setToken] = useState("");
  const alive = useRef(true);
  const currentJob = useRef<string | undefined>(undefined);
  const submitting = useRef(false);
  const progress = useRef<HTMLDivElement>(null);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      if (currentJob.current)
        void invoke("remote_ssh_cancel", { jobId: currentJob.current }).catch(() => {});
    };
  }, []);
  // biome-ignore lint/correctness/useExhaustiveDependencies: baseline: pre-existing violation before Biome adoption
  useEffect(() => {
    if (!jobId) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const next = await invoke<SshSetup>("remote_ssh_poll", { jobId });
        if (disposed) return;
        setJob(next);
        if (next.done) {
          currentJob.current = undefined;
          submitting.current = false;
          setBusy(false);
          setJobId(undefined);
          setAnswer("");
          if (next.error) setError(next.error);
          else if (next.machine) {
            setAdding(false);
            setTarget("");
            setName("");
            setPort("");
            setNotice(
              updatingMachine
                ? t("settings.connections.updatedNotice", {
                    name: next.machine.name,
                  })
                : t("settings.connections.connectedNotice", {
                    name: next.machine.name,
                  }),
            );
            setUpdatingMachine(undefined);
            setStatus((current) => ({
              ...current,
              [next.machine!.id]: "settings.connections.status.connected",
            }));
            refreshRemoteMachines();
          }
          return;
        }
      } catch (reason) {
        if (disposed) return;
        setError(String(reason));
        void invoke("remote_ssh_cancel", { jobId }).catch(() => {});
        currentJob.current = undefined;
        submitting.current = false;
        setBusy(false);
        setJobId(undefined);
        return;
      }
      timer = setTimeout(() => void poll(), 350);
    };
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [jobId, updatingMachine]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: baseline: pre-existing violation before Biome adoption
  useEffect(() => {
    setAnswer("");
    setAnswering(false);
    if (job?.prompt)
      progress.current?.scrollIntoView?.({
        block: "nearest",
        behavior: "smooth",
      });
  }, [job?.prompt?.id]);
  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const check = async () => {
      if (!busy)
        await Promise.all(
          machines.map(async (machine) => {
            let label: MessageKey = "settings.connections.status.connected";
            try {
              const host = await remoteRequest<HostDescriptor>(machine.id, "environment.describe", {
                supportedProviders: REMOTE_PROVIDERS,
              });
              if (host.environmentId !== machine.environmentId)
                throw new Error("Host identity changed");
              if (!host.providers.length) label = "settings.connections.status.noProvider";
              const update =
                !host.capabilities?.includes("workspace.run") ||
                !host.capabilities?.includes("git.worktreeCreate");
              if (update) label = "settings.connections.status.updateNeeded";
              if (!disposed)
                setNeedsUpdate((current) => ({
                  ...current,
                  [machine.id]: update,
                }));
            } catch {
              label = "settings.connections.status.offline";
            }
            if (!disposed) setStatus((current) => ({ ...current, [machine.id]: label }));
          }),
        );
      if (!disposed) timer = setTimeout(() => void check(), 10_000);
    };
    void check();
    return () => {
      disposed = true;
      clearTimeout(timer);
    };
  }, [machines, busy]);
  const begin = async (machine?: RemoteMachine, upgrade = false) => {
    if (submitting.current) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    setNotice("");
    setJob(undefined);
    setUpdatingMachine(upgrade ? machine?.id : undefined);
    try {
      const id = machine
        ? await invoke<string>("remote_ssh_reconnect", {
            machineId: machine.id,
            ...(upgrade ? { upgrade: true } : {}),
          })
        : await invoke<string>("remote_ssh_begin", {
            target: target.trim(),
            name: name.trim(),
            port: port ? Number(port) : null,
          });
      if (!alive.current) {
        await invoke("remote_ssh_cancel", { jobId: id });
        return;
      }
      currentJob.current = id;
      setJobId(id);
    } catch (reason) {
      submitting.current = false;
      if (alive.current) {
        setError(String(reason));
        setBusy(false);
      }
    }
  };
  const respond = async (value: string) => {
    if (!jobId || !job?.prompt || answering) return;
    setAnswering(true);
    setError("");
    try {
      await invoke("remote_ssh_answer", {
        jobId,
        promptId: job.prompt.id,
        answer: value,
      });
      setAnswer("");
    } catch (reason) {
      setError(String(reason));
      setAnswering(false);
    }
  };
  const remove = async (machine: RemoteMachine, revoke: boolean) => {
    setError("");
    setNotice("");
    setRevoking(true);
    try {
      if (revoke) {
        try {
          await remoteRequest(machine.id, "devices.revokeSelf");
        } catch (reason) {
          throw new Error(
            t("settings.connections.revokeFailed", {
              name: machine.name,
              reason: String(reason),
            }),
          );
        }
      }
      await disconnectMachine(machine.id);
      setRemoving(undefined);
      setNotice(
        revoke
          ? t("settings.connections.removedRevoked", { name: machine.name })
          : t("settings.connections.removedLocal", { name: machine.name }),
      );
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      if (alive.current) setRevoking(false);
    }
  };
  return (
    <div data-setting-id="remote-machines" className="flex flex-col gap-5">
      <div className="flex items-end justify-between gap-4">
        <div className="min-w-0">
          <h2 className="text-[13px] font-semibold text-content">
            {t("settings.connections.heading")}
          </h2>
          <p className="mt-1 text-[12px] leading-relaxed text-content/45">
            {t("settings.connections.intro")}
          </p>
        </div>
        {!adding && (
          <button
            type="button"
            className={`${button} flex shrink-0 items-center gap-2`}
            disabled={busy}
            onClick={() => {
              setAdding(true);
              setError("");
              setNotice("");
            }}
          >
            <Plus className="size-4" /> {t("settings.connections.addMachine")}
          </button>
        )}
      </div>
      {machines.length > 0 ? (
        <div className="divide-y divide-stroke overflow-hidden rounded-xl border border-stroke">
          {machines.map((machine) => (
            <div key={machine.id}>
              <div className="flex items-center gap-3 px-4 py-4">
                <Internet className="size-5 shrink-0 text-content/45" />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-[13px] font-medium">{machine.name}</div>
                  <div className="mt-1 truncate text-[12px] text-content/45">
                    {machine.ssh
                      ? machine.ssh.port
                        ? t("settings.connections.sshTargetPort", {
                            target: machine.ssh.target,
                            port: machine.ssh.port,
                          })
                        : t("settings.connections.sshTarget", {
                            target: machine.ssh.target,
                          })
                      : machine.endpoint}
                  </div>
                  <div className="mt-1 text-[12px] text-content/50">
                    {t(status[machine.id] ?? "settings.connections.status.checking")}
                  </div>
                  {machine.ssh && needsUpdate[machine.id] ? (
                    <div className="mt-1 text-[11px] text-content/45">
                      {t("settings.connections.updateNote")}
                    </div>
                  ) : null}
                </div>
                {machine.ssh && (
                  <div className="flex shrink-0 items-center gap-2">
                    {needsUpdate[machine.id] ? (
                      <button
                        type="button"
                        className={button}
                        disabled={busy}
                        title={t("settings.connections.updateHostTitle")}
                        onClick={() => void begin(machine, true)}
                      >
                        {t("settings.connections.updateHost")}
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className={button}
                      disabled={busy}
                      onClick={() => void begin(machine)}
                    >
                      {t("settings.connections.reconnect")}
                    </button>
                  </div>
                )}
                <button
                  type="button"
                  disabled={busy || revoking}
                  className="rounded p-2 text-content/40 hover:bg-selection hover:text-content disabled:opacity-40"
                  aria-label={t("settings.connections.removeLabel", {
                    name: machine.name,
                  })}
                  title={t("settings.connections.removeTitle")}
                  onClick={() => {
                    setError("");
                    setRemoving(machine.id);
                  }}
                >
                  <Trash2 className="size-4" />
                </button>
              </div>
              {removing === machine.id && (
                // biome-ignore lint/a11y/useSemanticElements: baseline: pre-existing violation before Biome adoption
                <div
                  role="group"
                  aria-label={t("settings.connections.removeConfirmLabel", {
                    name: machine.name,
                  })}
                  className="flex flex-col gap-3 border-t border-stroke bg-content/3 px-4 py-4 text-[12px] leading-relaxed text-content/60"
                >
                  <p className="text-[13px] font-medium text-content">
                    {t("settings.connections.removeQuestion", {
                      name: machine.name,
                    })}
                  </p>
                  <p>{t("settings.connections.removeLocal")}</p>
                  <p>{t("settings.connections.removeCredential")}</p>
                  <p>
                    {richText(t("settings.connections.removeService"), {
                      code: (chunk) => <code className="rounded bg-content/10 px-1">{chunk}</code>,
                    })}
                  </p>
                  <div className="flex flex-wrap gap-2">
                    <button
                      type="button"
                      className={button}
                      disabled={revoking}
                      onClick={() => void remove(machine, true)}
                    >
                      {t("settings.connections.revokeAndRemove")}
                    </button>
                    <button
                      type="button"
                      className={button}
                      disabled={revoking}
                      onClick={() => void remove(machine, false)}
                    >
                      {t("settings.connections.removeLocalOnly")}
                    </button>
                    <button
                      type="button"
                      className="px-3 py-2 text-[13px] text-content/50"
                      disabled={revoking}
                      onClick={() => setRemoving(undefined)}
                    >
                      {t("settings.connections.cancel")}
                    </button>
                  </div>
                </div>
              )}
            </div>
          ))}
        </div>
      ) : loaded && !adding ? (
        <div className="rounded-xl border border-dashed border-content/15 px-5 py-8 text-center text-[13px] text-content/45">
          {t("settings.connections.emptyState")}
        </div>
      ) : null}
      {adding && (
        <form
          className="flex flex-col gap-4 rounded-xl border border-stroke p-5"
          onSubmit={(event) => {
            event.preventDefault();
            void begin();
          }}
        >
          <div className="flex items-center justify-between">
            <h3 className="text-[14px] font-medium">{t("settings.connections.sshTitle")}</h3>
            <span className="rounded bg-selection px-2 py-1 text-[11px] text-content/60">SSH</span>
          </div>
          <label className="flex flex-col gap-1.5 text-[12px] text-content/65">
            {t("settings.connections.sshAddress")}
            <input
              // biome-ignore lint/a11y/noAutofocus: baseline: pre-existing violation before Biome adoption
              autoFocus
              required
              disabled={busy}
              className={input}
              value={target}
              onChange={(event) => setTarget(event.target.value)}
              placeholder={t("settings.connections.sshPlaceholder")}
              autoComplete="off"
              spellCheck={false}
            />
          </label>
          <label className="flex flex-col gap-1.5 text-[12px] text-content/65">
            {t("settings.connections.nameLabel")}{" "}
            <span className="sr-only">{t("settings.connections.optional")}</span>
            <input
              disabled={busy}
              className={input}
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t("settings.connections.namePlaceholder")}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              spellCheck={false}
            />
          </label>
          <details className="text-[12px] text-content/50">
            <summary className="cursor-pointer">{t("settings.connections.advanced")}</summary>
            <label className="mt-3 flex max-w-40 flex-col gap-1.5">
              {t("settings.connections.sshPort")}
              <input
                disabled={busy}
                type="number"
                min={1}
                max={65535}
                className={input}
                value={port}
                onChange={(event) => setPort(event.target.value)}
                placeholder={t("settings.connections.sshPortPlaceholder")}
              />
            </label>
          </details>
          <p className="text-[12px] leading-relaxed text-content/45">
            {t("settings.connections.setupNote")}
          </p>
          <p className="text-[12px] leading-relaxed text-content/45">
            {richText(t("settings.connections.linuxNote"), {
              code: (chunk) => <code className="rounded bg-content/10 px-1">{chunk}</code>,
            })}
          </p>
          <div className="flex justify-end gap-2">
            <button
              type="button"
              disabled={busy}
              className="px-3 py-2 text-[13px] text-content/50"
              onClick={() => setAdding(false)}
            >
              {t("settings.connections.cancel")}
            </button>
            <button type="submit" className={button} disabled={busy || !target.trim()}>
              {busy ? t("settings.connections.connecting") : t("settings.connections.connect")}
            </button>
          </div>
        </form>
      )}
      {busy && jobId && (
        <div
          className="flex flex-col gap-3 rounded-xl border border-stroke p-5"
          role="status"
          ref={progress}
        >
          <div className="flex items-center gap-2 text-[13px]">
            <Loader className="size-4 animate-spin" />
            {job ? setupMessage(job.message, t) : t("settings.connections.startingConnection")}
          </div>
          {job?.prompt && (
            <form
              className="flex flex-col gap-3"
              onSubmit={(event) => {
                event.preventDefault();
                void respond(job.prompt!.confirm ? "yes" : answer);
              }}
            >
              <p className="whitespace-pre-wrap break-words text-[12px] leading-relaxed text-content/70">
                {job.prompt.message}
              </p>
              {!job.prompt.confirm && (
                <input
                  key={job.prompt.id}
                  // biome-ignore lint/a11y/noAutofocus: baseline: pre-existing violation before Biome adoption
                  autoFocus
                  type="password"
                  aria-label={t("settings.connections.passwordLabel")}
                  autoComplete="off"
                  disabled={answering}
                  className={input}
                  value={answer}
                  onChange={(event) => setAnswer(event.target.value)}
                />
              )}
              <div className="flex gap-2">
                <button type="submit" className={button} disabled={answering}>
                  {job.prompt.confirm
                    ? t("settings.connections.trustAndContinue")
                    : t("settings.connections.continue")}
                </button>
                {job.prompt.confirm && (
                  <button
                    type="button"
                    className={button}
                    disabled={answering}
                    onClick={() => void respond("no")}
                  >
                    {t("settings.connections.reject")}
                  </button>
                )}
              </div>
            </form>
          )}
          <button
            type="button"
            className="self-start text-[12px] text-content/50 hover:text-content"
            onClick={() => {
              if (jobId)
                void invoke("remote_ssh_cancel", { jobId }).catch((reason) =>
                  setError(String(reason)),
                );
            }}
          >
            {t("settings.connections.cancelConnection")}
          </button>
        </div>
      )}
      {error && (
        <p
          role="alert"
          className="whitespace-pre-wrap break-words rounded-lg bg-red-500/5 p-3 text-[12px] leading-relaxed text-red-400"
        >
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="text-[13px] text-emerald-500">
          {notice}
        </p>
      )}
      <details className="text-[12px] text-content/45">
        <summary className="cursor-pointer">{t("settings.connections.byUrlSummary")}</summary>
        <form
          className="mt-4 flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (busy) return;
            setBusy(true);
            setError("");
            void connectMachine("", url, token)
              .then((machine) => {
                setToken("");
                setNotice(
                  t("settings.connections.urlConnectedNotice", {
                    name: machine.name,
                  }),
                );
              })
              .catch((reason) => setError(String(reason)))
              .finally(() => setBusy(false));
          }}
        >
          <label>
            {t("settings.connections.hostUrl")}
            <input
              required
              disabled={busy}
              className={`${input} mt-1`}
              value={url}
              onChange={(event) => setUrl(event.target.value)}
            />
          </label>
          <label>
            {t("settings.connections.deviceToken")}
            <input
              required
              disabled={busy}
              type="password"
              autoComplete="off"
              className={`${input} mt-1`}
              value={token}
              onChange={(event) => setToken(event.target.value)}
            />
          </label>
          <button type="submit" className={`${button} self-start`} disabled={busy}>
            {t("settings.connections.connectByUrl")}
          </button>
        </form>
      </details>
    </div>
  );
}
