// Backfill the concrete model of saved Claude turns, the usage that earlier
// builds undercounted and the usage of subagents, which they did not save.
// See docs/native/usage-backfill.md.
//
//   node scripts/backfill-usage-models.mjs [--db PATH] [--logs DIR]...
//     [--backup DIR] [--apply]
//
// Without --apply nothing is written. Running it again changes nothing.
import { execFileSync } from "node:child_process";
import {
  existsSync,
  readdirSync,
  readFileSync,
  realpathSync,
  statSync,
} from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve, sep } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

const IDENTIFIER = "com.chenruot.natsu";
/// The last request of a turn can reach the log just after Natsu closes it.
const END_SLACK_MS = 3000;
const KINDS = [
  ["inputTokens", "input_tokens"],
  ["outputTokens", "output_tokens"],
  ["cacheReadTokens", "cache_read_input_tokens"],
  ["cacheWriteTokens", "cache_creation_input_tokens"],
];

/// `Opus 5.5` names one model; `Opus` or `Claude Opus` does not.
export function modelFromName(name) {
  const match =
    /^(?:Claude )?(Fable|Opus|Sonnet|Haiku) (\d{1,2})\.(\d{1,2})$/.exec(
      name ?? "",
    );
  return match && `claude-${match[1].toLowerCase()}-${match[2]}-${match[3]}`;
}

/// The main conversation in Claude Code's session logs: one entry per API
/// request (its last row holds the final usage) and each message that is not
/// a tool result. Subagents are left out, as in `turnMetrics`. With `agents`
/// the texts are the logs of subagents instead.
export function parseLog(texts, agents = false) {
  const requests = new Map();
  const messages = new Map();
  for (const text of texts) {
    for (const line of text.split("\n")) {
      const assistant = line.includes('"type":"assistant"');
      if (!assistant && !line.includes('"type":"user"')) continue;
      let row;
      try {
        row = JSON.parse(line);
      } catch {
        continue;
      }
      const at = Date.parse(row.timestamp);
      const sidechain = Boolean(row.isSidechain || row.agentId);
      if ((sidechain && !agents) || !Number.isFinite(at)) continue;
      const message = row.message;
      if (row.type === "assistant" && message?.usage) {
        // `<synthetic>` rows are the CLI's own notices, not requests.
        if (!message.model?.startsWith("claude-")) continue;
        requests.set(message.id, {
          id: message.id,
          at: Math.min(at, requests.get(message.id)?.at ?? at),
          model: message.model,
          usage: KINDS.map(([, key]) => message.usage[key] ?? 0),
        });
      } else if (row.type === "user") {
        const content = message?.content;
        const toolResult =
          Array.isArray(content) &&
          content.some((part) => part?.type === "tool_result");
        if (!toolResult) messages.set(row.uuid ?? line, at);
      }
    }
  }
  return {
    requests: [...requests.values()].sort((a, b) => a.at - b.at),
    messages: [...messages.values()].sort((a, b) => a - b),
  };
}

const sum = (requests) =>
  KINDS.map((_, kind) =>
    requests.reduce((total, request) => total + request.usage[kind], 0),
  );

/// Earlier builds kept only the last `result` of a turn, so a turn that was
/// steered or woken by a background task saved the usage since that message.
/// It is repaired only when the saved numbers are exactly the requests after
/// such a message; anything else is left alone.
function usageRepair(saved, requests, messages) {
  const total = sum(requests);
  if (isDeepStrictEqual(saved, total)) return { state: "exact" };
  for (let from = 1; from < requests.length; from++) {
    const previous = requests[from - 1].at;
    if (
      isDeepStrictEqual(saved, sum(requests.slice(from))) &&
      messages.some((at) => at >= previous && at <= requests[from].at)
    ) {
      return { state: "repaired", total };
    }
  }
  return { state: "unexplained" };
}

/// `subagentMetrics` as the app saves it: one entry per model.
function subagentUsage(requests) {
  const models = Map.groupBy(requests, (request) => request.model);
  return [...models.keys()].sort().map((model) => {
    const used = sum(models.get(model));
    return {
      model: `claude:${model}`,
      ...Object.fromEntries(KINDS.map(([key], kind) => [key, used[kind]])),
    };
  });
}

/// The changes to one session's blocks: `{index, set: [[path, value]]}`.
/// `turns` lists what each Claude turn was found to be, for the report.
export function planBlocks(blocks, sessionHarness, log) {
  const edits = [];
  const turns = [];
  const starts = blocks
    .filter((block) => block?.role === "user" && block.startedAt)
    .map((block) => block.startedAt)
    .sort((a, b) => a - b);
  blocks.forEach((block, index) => {
    const model = block?.turnModel;
    if (
      block?.role !== "user" ||
      !model ||
      (model.harness ?? sessionHarness) !== "claude"
    )
      return;
    const metered =
      block.turnMetrics !== null && typeof block.turnMetrics === "object";
    const set = [];
    let requests = [];
    let subagents = [];
    if (log && block.startedAt) {
      const next = starts.find((at) => at > block.startedAt) ?? Infinity;
      const end = block.startedAt + (block.durationMs ?? 0) + END_SLACK_MS;
      const during = ({ at }) =>
        at >= block.startedAt && at <= end && at < next;
      requests = log.requests.filter(during);
      if (!block.subagentMetrics)
        subagents = subagentUsage((log.subagents ?? []).filter(during));
    }
    const logged = [...new Set(requests.map((request) => request.model))];
    let source;
    if (model.resolvedId && !model.resolvedFrom) {
      source = "saved";
    } else if (/^(claude:)?claude-\w+-\d/.test(model.id ?? "")) {
      source = "id";
    } else {
      // Two models in one turn (a fallback, say) name neither.
      let found = logged.length === 1 ? logged[0] : null;
      source = "log";
      if (!found && logged.length === 0) {
        found = modelFromName(model.name);
        source = "name";
      }
      if (!found && model.resolvedId) {
        source = model.resolvedFrom;
      } else if (!found) {
        source = logged.length > 1 ? "mixed" : "unknown";
      } else if (
        !(source === "name" && model.resolvedFrom === "log") &&
        (model.resolvedId !== `claude:${found}` ||
          model.resolvedFrom !== source)
      ) {
        set.push([".turnModel.resolvedId", `claude:${found}`]);
        set.push([".turnModel.resolvedFrom", source]);
      } else {
        source = model.resolvedFrom;
      }
    }
    let usage = "unlogged";
    if (metered && requests.length && block.turnMetrics.costUsd == null) {
      const saved = KINDS.map(([key]) => block.turnMetrics[key] ?? 0);
      const repair = usageRepair(saved, requests, log.messages);
      usage = repair.state;
      if (repair.total) {
        KINDS.forEach(([key], kind) => {
          set.push([`.turnMetrics.${key}`, BigInt(repair.total[kind])]);
        });
        const [input, , read, write] = repair.total;
        set.push([
          ".turnMetrics.cacheHitPercent",
          (read / (input + read + write)) * 100,
        ]);
        set.push([".turnMetricsFrom", "log"]);
      }
    }
    if (subagents.length) set.push([".subagentMetrics", subagents]);
    turns.push({ metered, source, usage });
    if (set.length) edits.push({ index, set });
  });
  return { edits, turns };
}

/// `edits` applied to parsed blocks: what the database must hold afterwards.
export function applied(blocks, edits) {
  const result = structuredClone(blocks);
  for (const { index, set } of edits) {
    for (const [path, value] of set) {
      const keys = path.slice(1).split(".");
      const last = keys.pop();
      const target = keys.reduce((at, key) => at[key], result[index]);
      target[last] = typeof value === "bigint" ? Number(value) : value;
    }
  }
  return result;
}

/// The logs of each session: `<session>.jsonl`, and of its subagents
/// `<session>/subagents/**/agent-*.jsonl`.
function logFiles(directories) {
  const files = new Map();
  const add = (id, kind, path) => {
    if (!files.has(id)) files.set(id, { main: [], agents: [] });
    files.get(id)[kind].push(path);
  };
  for (const directory of directories) {
    for (const entry of readdirSync(directory, {
      recursive: true,
      withFileTypes: true,
    })) {
      if (!entry.isFile() || !entry.name.endsWith(".jsonl")) continue;
      const path = join(entry.parentPath, entry.name);
      const folders = entry.parentPath.split(sep);
      const subagents = folders.lastIndexOf("subagents");
      if (subagents < 1) add(basename(entry.name, ".jsonl"), "main", path);
      else if (entry.name.startsWith("agent-"))
        add(folders[subagents - 1], "agents", path);
    }
  }
  return files;
}

function readLogs({ main, agents }) {
  const read = (paths) => paths.map((path) => readFileSync(path, "utf8"));
  const log = parseLog(read(main));
  // An agent forked from the conversation repeats it in its own log.
  const own = new Set(log.requests.map((request) => request.id));
  log.subagents = parseLog(read(agents), true).requests.filter(
    (request) => !own.has(request.id),
  );
  return log;
}

/// Turns and tokens per model of every metered turn, by the statistics' key.
/// Subagents add tokens to their own model, but no turn.
export function totals(db) {
  const models = {};
  const add = (key, turns, metrics) => {
    let row = models[key];
    if (!row) {
      row = { turns: 0 };
      models[key] = row;
    }
    row.turns += turns;
    for (const [name] of KINDS)
      row[name] = (row[name] ?? 0) + (metrics[name] ?? 0);
  };
  const each = (harness, blocks) => {
    for (const block of blocks) {
      if (block?.role === "user")
        for (const used of block.subagentMetrics ?? [])
          add(used.model, 0, used);
      const metrics = block?.turnMetrics;
      if (block?.role !== "user" || !metrics || typeof metrics !== "object")
        continue;
      const model = block.turnModel ?? {};
      const key =
        model.resolvedId ??
        model.id ??
        `${model.harness ?? harness}: unrecorded`;
      add(key, 1, metrics);
    }
  };
  for (const row of sessionRows(db)) each(row.harness, row.blocks);
  return models;
}

function* sessionRows(db) {
  const monos = db
    .prepare("SELECT 1 FROM sqlite_master WHERE name='mono_blocks'")
    .get();
  for (const { id } of db
    .prepare("SELECT id FROM sessions ORDER BY id")
    .all()) {
    const session = db
      .prepare(
        "SELECT harness, provider_session_id AS provider, blocks_json AS raw FROM sessions WHERE id=?",
      )
      .get(id);
    // Long Mono conversations keep one row per block instead.
    const rows = monos
      ? db
          .prepare(
            "SELECT seq, block_json AS raw FROM mono_blocks WHERE session_id=? ORDER BY seq",
          )
          .all(id)
      : [];
    yield {
      id,
      ...session,
      seqs: rows.length ? rows.map((row) => row.seq) : null,
      blocks: rows.length
        ? rows.map((row) => JSON.parse(row.raw))
        : JSON.parse(session.raw),
    };
  }
}

/// Plan every session and, with `write`, save it. The caller owns the
/// transaction. Returns the counts for the report.
export function backfill(db, logs, write) {
  const files = logFiles(logs);
  const report = {
    sessions: 0,
    changed: 0,
    source: {},
    usage: {},
    subagents: 0,
  };
  const count = (group, key) => (group[key] = (group[key] ?? 0) + 1);
  for (const session of sessionRows(db)) {
    const { id, blocks, seqs } = session;
    if (
      !blocks.some(
        (block) => (block?.turnModel?.harness ?? session.harness) === "claude",
      )
    )
      continue;
    report.sessions += 1;
    const paths = session.harness === "claude" && files.get(session.provider);
    const log = paths && readLogs(paths);
    const { edits, turns } = planBlocks(blocks, session.harness, log);
    for (const turn of turns) {
      if (!turn.metered) continue;
      count(report.source, turn.source);
      count(report.usage, turn.usage);
    }
    report.changed += edits.length;
    report.subagents += edits.filter(({ set }) =>
      set.some(([path]) => path === ".subagentMetrics"),
    ).length;
    if (!write || !edits.length) continue;
    // SQLite sets only the planned fields and keeps the rest of the text.
    const slots = (pairs) =>
      pairs
        .map(([, value]) => (Array.isArray(value) ? ", ?, json(?)" : ", ?, ?"))
        .join("");
    const values = (pairs) =>
      pairs.flatMap(([path, value]) => [
        path,
        Array.isArray(value) ? JSON.stringify(value) : value,
      ]);
    if (seqs) {
      for (const { index, set } of edits) {
        const pairs = set.map(([path, value]) => [`$${path}`, value]);
        db.prepare(
          `UPDATE mono_blocks SET block_json=json_set(block_json${slots(pairs)}) WHERE session_id=? AND seq=?`,
        ).run(...values(pairs), id, seqs[index]);
      }
    } else {
      // One statement per batch: each rewrites the whole conversation.
      const pairs = edits.flatMap(({ index, set }) =>
        set.map(([path, value]) => [`$[${index}]${path}`, value]),
      );
      for (let at = 0; at < pairs.length; at += 40) {
        const batch = pairs.slice(at, at + 40);
        db.prepare(
          `UPDATE sessions SET blocks_json=json_set(blocks_json${slots(batch)}) WHERE id=?`,
        ).run(...values(batch), id);
      }
    }
    const saved = seqs
      ? db
          .prepare(
            "SELECT block_json AS raw FROM mono_blocks WHERE session_id=? ORDER BY seq",
          )
          .all(id)
          .map((row) => JSON.parse(row.raw))
      : JSON.parse(
          db
            .prepare("SELECT blocks_json AS raw FROM sessions WHERE id=?")
            .get(id).raw,
        );
    if (!isDeepStrictEqual(saved, applied(blocks, edits)))
      throw new Error(
        `Session ${id} did not save as planned; nothing was changed.`,
      );
  }
  return report;
}

function defaultDatabase() {
  const home = homedir();
  const data =
    process.platform === "win32"
      ? (process.env.APPDATA ?? join(home, "AppData", "Roaming"))
      : process.platform === "darwin"
        ? join(home, "Library", "Application Support")
        : (process.env.XDG_DATA_HOME ?? join(home, ".local", "share"));
  return join(data, IDENTIFIER, "natsu.db");
}

/// Process ids of running Natsu apps, old and new.
function natsuProcesses() {
  const windows = process.platform === "win32";
  const listing = windows
    ? execFileSync("tasklist", ["/fo", "csv", "/nh"], { encoding: "utf8" })
    : execFileSync("ps", ["-A", "-o", "pid=,comm="], { encoding: "utf8" });
  const row = windows ? /^"([^"]+)","(\d+)"/ : /^\s*(\d+)\s+(.+?)\s*$/;
  return listing.split(/\r?\n/).flatMap((line) => {
    const match = row.exec(line);
    if (!match) return [];
    const [name, pid] = windows ? [match[1], match[2]] : [match[2], match[1]];
    return /^natsu(-gpui)?(\.exe)?$/i.test(basename(name)) ? [Number(pid)] : [];
  });
}

/// An open Natsu holds conversations in memory: it would refuse to save the
/// ones changed here, or write its own copy over them.
function refuseWhileRunning(database) {
  const running = natsuProcesses();
  const usual = defaultDatabase();
  const real =
    existsSync(usual) && realpathSync(usual) === realpathSync(database);
  let owner = null;
  try {
    owner = JSON.parse(
      readFileSync(`${database}.gpui-instance.json`, "utf8"),
    ).pid;
  } catch {
    // No app has recorded itself for this database.
  }
  const blocking = real ? running : running.filter((pid) => pid === owner);
  if (blocking.length)
    throw new Error(
      `Natsu is running (process ${blocking.join(", ")}). Quit it first; nothing was changed.`,
    );
}

function parseArguments(list) {
  const options = {
    db: defaultDatabase(),
    logs: [],
    backup: null,
    apply: false,
  };
  const rest = [...list];
  const value = (flag) => {
    const next = rest.shift();
    if (!next) throw new Error(`${flag} needs a path`);
    return resolve(next);
  };
  while (rest.length) {
    const flag = rest.shift();
    if (flag === "--apply") options.apply = true;
    else if (flag === "--db") options.db = value(flag);
    else if (flag === "--backup") options.backup = value(flag);
    else if (flag === "--logs") options.logs.push(value(flag));
    else throw new Error(`Unknown option: ${flag}`);
  }
  if (!options.logs.length)
    options.logs.push(
      join(
        process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude"),
        "projects",
      ),
    );
  options.backup ??= dirname(options.db);
  for (const path of [options.db, options.backup, ...options.logs])
    if (!existsSync(path)) throw new Error(`Not found: ${path}`);
  if (!statSync(options.db).isFile())
    throw new Error(`Not a file: ${options.db}`);
  return options;
}

function main() {
  const {
    db: path,
    logs,
    backup,
    apply,
  } = parseArguments(process.argv.slice(2));
  if (apply) refuseWhileRunning(path);
  const db = new DatabaseSync(path, { readOnly: !apply });
  try {
    if (apply && backfill(db, logs, false).changed === 0) {
      console.log("Nothing to change.");
      return;
    }
    let copy;
    if (apply) {
      const stamp = new Date().toISOString().replace(/[:.]/g, "-");
      copy = join(backup, `${basename(path)}.before-usage-backfill-${stamp}`);
      db.prepare("VACUUM INTO ?").run(copy);
    }
    db.exec(apply ? "BEGIN IMMEDIATE" : "BEGIN");
    const before = totals(db);
    let report;
    let after;
    try {
      report = backfill(db, logs, apply);
      after = totals(db);
      const turns = (models) =>
        Object.values(models).reduce((total, model) => total + model.turns, 0);
      if (turns(before) !== turns(after))
        throw new Error("The number of turns changed; nothing was saved.");
      db.exec("COMMIT");
    } catch (error) {
      db.exec("ROLLBACK");
      throw error;
    }
    console.log(`Database: ${path}`);
    console.log(`Metered Claude turns by the source of their model:`);
    console.table(report.source);
    console.log(
      `Metered Claude turns by how their usage compares with the log:`,
    );
    console.table(report.usage);
    console.log(
      `Claude turns whose subagents' usage is added: ${report.subagents}`,
    );
    console.log("Before");
    console.table(before);
    if (apply) {
      console.log("After");
      console.table(after);
      console.log(
        `Saved ${report.changed} turns. The earlier database: ${copy}`,
      );
    } else {
      console.log(
        `${report.changed} turns would change. Add --apply to save them.`,
      );
    }
  } finally {
    db.close();
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href
) {
  try {
    main();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
