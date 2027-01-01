import { execFile } from "node:child_process";
import { realpath, stat } from "node:fs/promises";
import {
  createServer,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";
import { homedir, hostname } from "node:os";
import { promisify } from "node:util";
import { readAttachmentChunk, writeAttachmentChunk } from "./attachments";
import { BranchCache, branchCacheKey, probeGitBranch } from "./branch-cache";
import { browseHostDirectories } from "./browse";
import type { HostEngine } from "./engine";
import {
  createHostBranch,
  hostBranches,
  switchHostBranch,
} from "./git-branches";
import {
  createHostWorktree,
  hostWorktrees,
  resolveHostWorktreeAsync,
} from "./git-worktrees";
import type { HostMobile } from "./mobile";
import type { HostMobileAdmin } from "./mobile-admin";
import {
  HOST_PROTOCOL_VERSION,
  type HostModelCatalog,
  type RemoteProvider,
} from "./shared/features/connections/model/protocol";
import {
  type AgentModel,
  setHarnessModels,
} from "./shared/features/sessions/model/models";
import type { LinkedWorkItem } from "./shared/features/sessions/model/session";
import { parseGithubWorkItemUrl } from "./shared/features/sessions/model/sessionWorkItem";
import {
  resolveAntigravityBinary,
  resolveClaudeBinary,
  resolveCodexBinary,
  resolveCursorBinary,
  resolveDevinBinary,
  resolveDshBinary,
  resolveFxBinary,
  resolveGrokBinary,
  resolveHermesBinary,
  resolveOmpBinary,
  resolveOpenCodeBinary,
  resolvePiBinary,
} from "./shared/integrations/harness/core/child";
import { discoverAntigravityModels } from "./shared/integrations/harness/providers/antigravity/antigravityCatalog";
import { discoverClaudeModels } from "./shared/integrations/harness/providers/claude/claudeCatalog";
import { discoverCodexModels } from "./shared/integrations/harness/providers/codex/codexCatalog";
import { discoverCursorModels } from "./shared/integrations/harness/providers/cursor/cursorCatalog";
import { discoverDevinModels } from "./shared/integrations/harness/providers/devin/devinCatalog";
import { discoverDshModels } from "./shared/integrations/harness/providers/dsh/dshCatalog";
import { discoverFxModels } from "./shared/integrations/harness/providers/fx/fxCatalog";
import { discoverGrokModels } from "./shared/integrations/harness/providers/grok/grokCatalog";
import { discoverHermesModels } from "./shared/integrations/harness/providers/hermes/hermesCatalog";
import { discoverOpenCodeModels } from "./shared/integrations/harness/providers/opencode/opencodeCatalog";
import {
  discoverOmpModels,
  discoverPiModels,
} from "./shared/integrations/harness/providers/pi/piCatalog";
import { SyncTransfers } from "./sync-transfer";
import {
  createHostPath,
  hostFileDiff,
  hostGitAction,
  hostGitIndex,
  indexHostFiles,
  invalidateHostFilePaths,
  listHostFiles,
  readHostFile,
  searchHostContent,
  searchHostFiles,
  writeHostFile,
} from "./workspace";
import { WorkspaceCommands } from "./workspace-commands";

const exec = promisify(execFile);
// Providers also add models server-side, without a CLI update.
const CATALOG_MAX_AGE_MS = 5 * 60_000;
// Keep failed probes cached briefly so one broken/unauthenticated CLI does not
// get re-probed on every request, while recovering soon after the user logs in.
const CATALOG_ERROR_MAX_AGE_MS = 20_000;
// Throttle per-provider realpath/stat checks across rapid consecutive requests.
const BINARY_CHECK_TTL_MS = 5_000;

type ProviderProbeResult =
  { ok: true; models: AgentModel[] } | { ok: false; error: string };

type ProviderCacheEntry = {
  binary: string;
  probed: number;
  expiresAt: number;
  result?: ProviderProbeResult;
  pending?: Promise<ProviderProbeResult>;
};

const resolveBinary: Record<RemoteProvider, () => Promise<{ path: string }>> = {
  codex: () => resolveCodexBinary(),
  claude: () => resolveClaudeBinary(),
  cursor: () => resolveCursorBinary(),
  grok: () => resolveGrokBinary(),
  opencode: () => resolveOpenCodeBinary(),
  pi: () => resolvePiBinary(),
  omp: () => resolveOmpBinary(),
  fx: () => resolveFxBinary(),
  hermes: () => resolveHermesBinary(),
  antigravity: () => resolveAntigravityBinary(),
  devin: () => resolveDevinBinary(),
  dsh: () => resolveDshBinary(),
};
// A 1 MiB text file can expand to 6 MiB when JSON escapes control characters.
// Existing files.write sends both the original and replacement contents.
const MAX_BODY = 16 * 1024 * 1024;
const discoverModels: Record<
  RemoteProvider,
  (cwd: string) => Promise<AgentModel[]>
> = {
  codex: discoverCodexModels,
  claude: discoverClaudeModels,
  cursor: discoverCursorModels,
  grok: discoverGrokModels,
  opencode: discoverOpenCodeModels,
  pi: discoverPiModels,
  omp: discoverOmpModels,
  fx: discoverFxModels,
  hermes: discoverHermesModels,
  antigravity: discoverAntigravityModels,
  devin: discoverDevinModels,
  dsh: discoverDshModels,
};

async function body(
  request: IncomingMessage,
): Promise<Record<string, unknown>> {
  let size = 0;
  const chunks: Buffer[] = [];
  for await (const chunk of request) {
    size += chunk.length;
    if (size > MAX_BODY) throw new Error("Request is too large");
    chunks.push(chunk);
  }
  const value: unknown = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("Invalid request");
  return value as Record<string, unknown>;
}

/** Identifies each installed provider CLI. An update changes its real path or
 * modification time, which invalidates the catalog entry for that provider. */
async function providerBinaries(
  providers: RemoteProvider[],
): Promise<Partial<Record<RemoteProvider, string>>> {
  const entries = await Promise.all(
    providers.map(async (provider) => {
      try {
        const file = await realpath((await resolveBinary[provider]()).path);
        return [provider, `${file}:${(await stat(file)).mtimeMs}`] as const;
      } catch {
        return [provider, ""] as const;
      }
    }),
  );
  return Object.fromEntries(entries) as Partial<Record<RemoteProvider, string>>;
}

export function createHostServer(
  engine: HostEngine,
  providers: RemoteProvider[],
  lifecycle?: (request: IncomingMessage, response: ServerResponse) => void,
  /** Direct phone access: the relay's loopback route and its per-launch secret. */
  mobile?: { host: HostMobile; secret: string; admin?: HostMobileAdmin },
) {
  const catalogs = new Map<string, Map<RemoteProvider, ProviderCacheEntry>>();
  let binaryCache:
    | {
        checkedAt: number;
        fingerprints: Partial<Record<RemoteProvider, string>>;
      }
    | undefined;
  let binaryPending:
    | Promise<Partial<Record<RemoteProvider, string>>>
    | undefined;
  const resolveProviderBinaries = (): Promise<
    Partial<Record<RemoteProvider, string>>
  > => {
    const now = Date.now();
    if (binaryCache && now - binaryCache.checkedAt < BINARY_CHECK_TTL_MS) {
      return Promise.resolve(binaryCache.fingerprints);
    }
    if (!binaryPending) {
      binaryPending = providerBinaries(providers)
        .then((fingerprints) => {
          binaryCache = { checkedAt: Date.now(), fingerprints };
          return fingerprints;
        })
        .finally(() => {
          binaryPending = undefined;
        });
    }
    return binaryPending;
  };
  const probeProvider = (
    cwd: string,
    cwdCache: Map<RemoteProvider, ProviderCacheEntry>,
    provider: RemoteProvider,
    binary: string,
  ): Promise<ProviderProbeResult> => {
    const now = Date.now();
    const cached = cwdCache.get(provider);
    if (cached && cached.binary === binary) {
      if (cached.pending) return cached.pending;
      if (cached.result && now < cached.expiresAt) {
        return Promise.resolve(cached.result);
      }
    }
    const entry: ProviderCacheEntry = {
      binary,
      probed: now,
      expiresAt: 0,
    };
    const pending = (async (): Promise<ProviderProbeResult> => {
      try {
        const discovered = await discoverModels[provider](cwd);
        if (discovered.length) setHarnessModels(provider, discovered);
        const probeResult: ProviderProbeResult = {
          ok: true,
          models: discovered,
        };
        if (cwdCache.get(provider) === entry) {
          const finishedAt = Date.now();
          entry.probed = finishedAt;
          entry.expiresAt = finishedAt + CATALOG_MAX_AGE_MS;
          entry.result = probeResult;
          entry.pending = undefined;
        }
        return probeResult;
      } catch (error) {
        const probeResult: ProviderProbeResult = {
          ok: false,
          error: error instanceof Error ? error.message : String(error),
        };
        if (cwdCache.get(provider) === entry) {
          const finishedAt = Date.now();
          entry.probed = finishedAt;
          entry.expiresAt = finishedAt + CATALOG_ERROR_MAX_AGE_MS;
          entry.result = probeResult;
          entry.pending = undefined;
        }
        return probeResult;
      }
    })();
    entry.pending = pending;
    cwdCache.set(provider, entry);
    return pending;
  };
  const transfers = new SyncTransfers();
  const branchCache = new BranchCache({ probe: probeGitBranch });
  const workspace = new WorkspaceCommands(engine.store, (projectId, action) =>
    engine.withIdleProject(projectId, action),
  );
  const models = async (projectId?: unknown): Promise<HostModelCatalog> => {
    const cwd =
      typeof projectId === "string"
        ? engine.store.project(projectId).cwd
        : homedir();
    const binaries = await resolveProviderBinaries();
    let cwdCache = catalogs.get(cwd);
    if (!cwdCache) {
      cwdCache = new Map();
      catalogs.set(cwd, cwdCache);
    }
    const settled = await Promise.all(
      providers.map(async (provider) => {
        const outcome = await probeProvider(
          cwd,
          cwdCache,
          provider,
          binaries[provider] ?? "",
        );
        return [provider, outcome] as const;
      }),
    );
    const result: HostModelCatalog = { models: {}, errors: {} };
    for (const [provider, outcome] of settled) {
      if (outcome.ok) {
        result.models[provider] = outcome.models;
      } else {
        result.errors[provider] = outcome.error;
      }
    }
    return result;
  };
  mobile?.host.bind({ engine, providers, models });
  return createServer(
    { requestTimeout: 20_000, headersTimeout: 10_000, maxHeaderSize: 8192 },
    async (request, response) => {
      if (request.url === "/lifecycle" && lifecycle) {
        lifecycle(request, response);
        return;
      }
      response.setHeader("Content-Type", "application/json");
      response.setHeader("Cache-Control", "no-store");
      response.setHeader("X-Content-Type-Options", "nosniff");
      if (request.url === "/mobile" && mobile) {
        await mobileRoute(mobile, request, response);
        return;
      }
      try {
        // Desktop native HTTP supplies credentials. This endpoint intentionally
        // accepts no browser origin and provides no permissive CORS escape hatch.
        if (
          request.headers.origin ||
          request.method !== "POST" ||
          request.url !== "/rpc"
        ) {
          response
            .writeHead(403)
            .end(
              JSON.stringify({ error: "Unsupported request origin or route" }),
            );
          return;
        }
        const token = request.headers.authorization?.match(
          /^Bearer ([A-Za-z0-9_-]{43})$/,
        )?.[1];
        if (!token || !engine.store.authenticated(token)) {
          response.writeHead(401).end(
            JSON.stringify({
              error: "Device credential is invalid or revoked",
            }),
          );
          return;
        }
        const input = await body(request);
        // Reading a request body yields: a device may have been revoked since
        // the headers arrived. Reject it before dispatching any operation.
        if (!engine.store.authenticated(token)) {
          response.writeHead(401).end(
            JSON.stringify({
              error: "Device credential is invalid or revoked",
            }),
          );
          return;
        }
        if (input.version !== HOST_PROTOCOL_VERSION)
          throw new Error("Incompatible protocol version");
        if (
          input.method !== "environment.describe" &&
          input.environmentId !== engine.store.environmentId
        )
          throw new Error(
            "Host identity changed; reconnect this machine explicitly",
          );
        const params =
          input.params &&
          typeof input.params === "object" &&
          !Array.isArray(input.params)
            ? (input.params as Record<string, unknown>)
            : {};
        let result: unknown;
        let rawResultJson: string | undefined;
        switch (input.method) {
          case "environment.describe":
            result = {
              protocolVersion: HOST_PROTOCOL_VERSION,
              environmentId: engine.store.environmentId,
              name: hostname(),
              platform: process.platform,
              // Older clients validate this list against Codex and Claude only.
              providers: providers.filter((provider) =>
                Array.isArray(params.supportedProviders)
                  ? params.supportedProviders.includes(provider)
                  : provider === "codex" || provider === "claude",
              ),
              capabilities: [
                "sessions",
                "projects.browse",
                "models.list",
                "approvals",
                "questions",
                "diff",
                "git.branches",
                "git.switch",
                "git.createBranch",
                "git.worktrees",
                "git.worktreeCreate",
                "files.read",
                "files.list",
                "files.index",
                "workspace.run",
                "files.search",
                "files.searchContent",
                "files.create",
                "files.write",
                "git.index",
                "git.fileDiff",
                "git.action",
                "attachments.upload",
                "attachments.read",
                "sessions.draft",
                "sessions.multiDraft",
                "sessions.plan",
                ...(mobile?.admin ? ["mobile.access"] : []),
              ],
              ...(mobile
                ? { mobileAccess: { enabled: !!mobile.host.config() } }
                : {}),
            };
            break;
          case "projects.list":
            result = engine.store.projects();
            break;
          case "projects.browse":
            result = await browseHostDirectories(params.path);
            break;
          case "projects.open":
            result = await engine.openProject(String(params.cwd ?? ""));
            break;
          case "models.list":
            result = await models(params.projectId);
            break;
          case "sessions.list": {
            const projectId = String(params.projectId ?? "");
            const project = engine.store.project(projectId);
            const summaries = engine.store.summaries(projectId);
            const activePaths = [
              ...new Set(
                summaries
                  .filter((session) => !session.archived)
                  .map((session) => session.cwd ?? project.cwd),
              ),
            ];
            const branches = await branchCache.resolveMany(activePaths);
            result = summaries.map((session) => ({
              ...session,
              repo: project.name,
              branch:
                branches.get(branchCacheKey(session.cwd ?? project.cwd)) ||
                undefined,
              worktreeCwd:
                session.cwd && session.cwd !== project.cwd
                  ? session.cwd
                  : undefined,
            }));
            break;
          }
          case "sessions.markRead": {
            const sessionId = String(params.sessionId ?? "");
            const current = engine.store.session(sessionId);
            if (current.projectId !== params.projectId)
              throw new Error("Session belongs to another project");
            const replyId = params.replyId;
            if (typeof replyId !== "string" || !replyId || replyId.length > 256)
              throw new Error("Missing reply identity");
            result = { changed: engine.markReplyRead(sessionId, replyId) };
            break;
          }
          case "sessions.update": {
            const sessionId = String(params.sessionId ?? "");
            const current = engine.store.session(sessionId);
            if (current.projectId !== params.projectId)
              throw new Error("Session does not belong to this project");
            const patch: {
              title?: string;
              archived?: boolean;
              pinned?: boolean;
              linkedWorkItem?: LinkedWorkItem | null;
            } = {};
            if (params.title !== undefined) {
              if (typeof params.title !== "string")
                throw new Error("Invalid session title");
              patch.title = params.title;
            }
            if (params.archived !== undefined) {
              if (typeof params.archived !== "boolean")
                throw new Error("Invalid archive value");
              patch.archived = params.archived;
            }
            if (params.pinned !== undefined) {
              if (typeof params.pinned !== "boolean")
                throw new Error("Invalid pin value");
              patch.pinned = params.pinned;
            }
            if (params.linkedWorkItem !== undefined) {
              const item = params.linkedWorkItem;
              const parsed =
                item && typeof item === "object" && !Array.isArray(item)
                  ? parseGithubWorkItemUrl(
                      String((item as LinkedWorkItem).url ?? ""),
                    )
                  : null;
              if (
                item !== null &&
                (typeof item !== "object" ||
                  Array.isArray(item) ||
                  !parsed ||
                  parsed.kind !== (item as LinkedWorkItem).kind ||
                  parsed.repo !== (item as LinkedWorkItem).repo ||
                  parsed.number !== (item as LinkedWorkItem).number ||
                  parsed.url !== (item as LinkedWorkItem).url)
              )
                throw new Error("Invalid linked work item");
              patch.linkedWorkItem = item as LinkedWorkItem | null;
            }
            if (Object.keys(patch).length === 0)
              throw new Error("No session changes supplied");
            result = engine.updateSession(sessionId, patch);
            break;
          }
          case "sessions.delete": {
            const sessionId = String(params.sessionId ?? "");
            const current = engine.store.session(sessionId);
            if (current.projectId !== params.projectId)
              throw new Error("Session does not belong to this project");
            engine.store.deleteSession(sessionId);
            result = { deleted: true };
            break;
          }
          case "sessions.sync": {
            const sessionId = String(params.sessionId ?? "");
            rawResultJson = transfers.respondJson(
              sessionId,
              engine.store.sync(
                sessionId,
                Number.isSafeInteger(params.revision)
                  ? Number(params.revision)
                  : undefined,
              ),
            );
            break;
          }
          case "sessions.syncChunk":
            result = transfers.chunk(
              String(params.sessionId ?? ""),
              String(params.transfer ?? ""),
              Number(params.offset),
            );
            break;
          case "sessions.get": {
            const value = engine.store.session(String(params.sessionId ?? ""));
            result = value.revision === params.revision ? null : value;
            break;
          }
          case "events.read": {
            if (!Number.isSafeInteger(params.after) || Number(params.after) < 0)
              throw new Error("Invalid event cursor");
            result = engine.store.events(
              String(params.sessionId ?? ""),
              Number(params.after),
            );
            break;
          }
          case "commands.dispatch":
            result = await engine.command(params, {
              device: engine.store.deviceName(token) ?? "Desktop",
            });
            break;
          case "attachments.upload":
            result = await writeAttachmentChunk(engine.store, params);
            break;
          case "attachments.read":
            result = await readAttachmentChunk(engine.store, params);
            break;
          case "devices.revokeSelf":
            // Only the caller's own credential. Sessions and other devices
            // are unaffected; the host keeps running.
            result = { revoked: engine.store.revokeToken(token) };
            break;
          case "git.diff": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            const diff = await exec(
              "git",
              [
                "-c",
                "core.pager=cat",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "HEAD",
                "--",
              ],
              {
                cwd: await resolveHostWorktreeAsync(project.cwd, params.cwd),
                timeout: 10_000,
                maxBuffer: 2 * 1024 * 1024,
              },
            );
            result = diff.stdout;
            break;
          }
          case "git.branches": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await hostBranches(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
            );
            break;
          }
          case "git.switch": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            const cwd = await resolveHostWorktreeAsync(project.cwd, params.cwd);
            result = await engine.withIdleProject(project.id, () =>
              switchHostBranch(cwd, params.branch, params.remote),
            );
            branchCache.invalidate(cwd);
            invalidateHostFilePaths(cwd);
            break;
          }
          case "git.createBranch": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            const cwd = await resolveHostWorktreeAsync(project.cwd, params.cwd);
            result = await engine.withIdleProject(project.id, () =>
              createHostBranch(cwd, params.branch),
            );
            branchCache.invalidate(cwd);
            invalidateHostFilePaths(cwd);
            break;
          }
          case "git.worktrees": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await hostWorktrees(project.cwd);
            break;
          }
          case "git.worktreeCreate": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            const cwd = await resolveHostWorktreeAsync(project.cwd, params.cwd);
            const created = await engine.withIdleProject(project.id, () =>
              createHostWorktree(
                project.cwd,
                params.branch,
                params.base,
                params.existing,
                cwd,
              ),
            );
            result = created;
            workspace.invalidateRoots();
            branchCache.invalidate(created.path);
            invalidateHostFilePaths(created.path);
            invalidateHostFilePaths(cwd);
            break;
          }
          case "files.read": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await readHostFile(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.path,
            );
            break;
          }
          case "files.list": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await listHostFiles(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.path,
            );
            break;
          }
          case "files.index": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await indexHostFiles(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.refresh === true,
            );
            break;
          }
          case "workspace.run":
            result = (await workspace.run(params.command, params.args)) ?? null;
            if (
              (params.command === "git_checkout" ||
                params.command === "git_create_branch") &&
              params.args &&
              typeof params.args === "object" &&
              !Array.isArray(params.args) &&
              typeof (params.args as Record<string, unknown>).cwd === "string"
            ) {
              const targetCwd = (params.args as Record<string, unknown>)
                .cwd as string;
              branchCache.invalidate(targetCwd);
              invalidateHostFilePaths(targetCwd);
            }
            break;
          case "files.search": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await searchHostFiles(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.query,
              params.refresh === true,
            );
            break;
          }
          case "files.searchContent": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await searchHostContent(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params,
            );
            break;
          }
          case "files.create": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await createHostPath(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.parent,
              params.name,
              params.isDir,
            );
            break;
          }
          case "files.write": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result =
              (await writeHostFile(
                await resolveHostWorktreeAsync(project.cwd, params.cwd),
                params.path,
                params.expected,
                params.content,
              )) ?? null;
            break;
          }
          case "git.index": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await hostGitIndex(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
            );
            break;
          }
          case "git.fileDiff": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            result = await hostFileDiff(
              await resolveHostWorktreeAsync(project.cwd, params.cwd),
              params.path,
              params.staged === true,
            );
            break;
          }
          case "git.action": {
            const project = engine.store.project(
              String(params.projectId ?? ""),
            );
            const cwd = await resolveHostWorktreeAsync(project.cwd, params.cwd);
            result =
              (await engine.withIdleProject(project.id, () =>
                hostGitAction(
                  cwd,
                  params.action,
                  params.path,
                  params.message,
                  params.content,
                ),
              )) ?? null;
            break;
          }
          case "mobile.status":
          case "mobile.enable":
          case "mobile.disable":
          case "mobile.invite":
          case "mobile.cancelInvite":
          case "mobile.revoke":
            if (!mobile?.admin) throw new Error("Unsupported host method");
            result = await mobile.admin.request(input.method, params);
            break;
          default:
            throw new Error("Unsupported host method");
        }
        response.end(
          rawResultJson !== undefined
            ? `{"result":${rawResultJson}}`
            : JSON.stringify({ result }),
        );
      } catch (error) {
        if (!response.destroyed)
          response.writeHead(400).end(
            JSON.stringify({
              error:
                error instanceof Error ? error.message : "Host request failed",
            }),
          );
      }
    },
  );
}

/** Room for a phone message's attachments (the relay's request limit) plus the envelope. */
const MOBILE_BODY = 33 * 1024 * 1024;

/**
 * The relay's only route. It carries frames the relay already authenticated
 * with TLS, tagged with the peer's certificate fingerprint; HostMobile checks
 * the device again on every call.
 */
async function mobileRoute(
  mobile: { host: HostMobile; secret: string },
  request: IncomingMessage,
  response: ServerResponse,
) {
  try {
    if (
      request.headers.origin ||
      request.method !== "POST" ||
      request.headers.authorization !== `Bearer ${mobile.secret}`
    ) {
      response.writeHead(403).end(JSON.stringify({ error: "Forbidden" }));
      return;
    }
    let size = 0;
    const chunks: Buffer[] = [];
    for await (const chunk of request) {
      size += chunk.length;
      if (size > MOBILE_BODY)
        throw new Error("Message exceeds the connection limit");
      chunks.push(chunk);
    }
    const input = JSON.parse(Buffer.concat(chunks).toString("utf8")) as {
      op?: unknown;
      peer?: unknown;
      request?: unknown;
      watchId?: unknown;
      waitMs?: unknown;
    };
    const peer =
      typeof input.peer === "string" && /^[0-9a-f]{64}$/.test(input.peer)
        ? input.peer
        : undefined;
    let result: unknown;
    switch (input.op) {
      case "gate":
        result = mobile.host.gate();
        break;
      case "request":
        if (!peer) throw new Error("Missing peer");
        result = await mobile.host.request(peer, input.request);
        break;
      case "watch":
        if (!peer) throw new Error("Missing peer");
        result = { watchId: mobile.host.watch(peer, input.request) };
        break;
      case "next":
        result = await mobile.host.next(
          String(input.watchId ?? ""),
          Number(input.waitMs) || 10_000,
        );
        break;
      case "close":
        mobile.host.closeWatch(String(input.watchId ?? ""));
        result = null;
        break;
      default:
        throw new Error("Unsupported relay operation");
    }
    response.end(JSON.stringify({ result }));
  } catch (error) {
    if (!response.destroyed)
      response.writeHead(400).end(
        JSON.stringify({
          error: error instanceof Error ? error.message : "Host request failed",
        }),
      );
  }
}
