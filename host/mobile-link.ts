import { type ChildProcess, execFile, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { delimiter, dirname, isAbsolute, join } from "node:path";
import { promisify } from "node:util";
import type { HostMobile, LinkAddress, LinkIdentity } from "./mobile";
import { MOBILE_PORT } from "./mobile";

const exec = promisify(execFile);
const RELAY =
  process.platform === "win32" ? "natsu-host-link.exe" : "natsu-host-link";

/**
 * The QUIC relay binary: `NATSU_HOST_LINK`, else beside the host bundle (the
 * release archive ships it there), else on PATH.
 */
export function relayPath(entry: string): string {
  const configured = process.env.NATSU_HOST_LINK;
  if (configured) return configured;
  const beside = join(dirname(entry), RELAY);
  return existsSync(beside) ? beside : RELAY;
}

/** Why the relay cannot run here, or undefined when it is there. */
export function relayMissing(relay: string): string | undefined {
  const found =
    isAbsolute(relay) || relay.includes("/") || relay.includes("\\")
      ? existsSync(relay)
      : (process.env.PATH ?? "")
          .split(delimiter)
          .some((dir) => dir && existsSync(join(dir, relay)));
  return found
    ? undefined
    : `${RELAY} was not found on this host. Update Natsu Host to a release that includes it.`;
}

export async function relayIdentity(relay: string): Promise<LinkIdentity> {
  try {
    const { stdout } = await exec(relay, ["identity"], {
      timeout: 15_000,
      windowsHide: true,
    });
    const identity = JSON.parse(stdout) as LinkIdentity;
    if (
      typeof identity.certificate !== "string" ||
      typeof identity.privateKey !== "string"
    )
      throw new Error("Invalid identity");
    return identity;
  } catch (error) {
    const missing = (error as NodeJS.ErrnoException).code === "ENOENT";
    throw new Error(
      missing
        ? `Mobile access needs ${RELAY}, which was not found. Set NATSU_HOST_LINK or place it beside the host.`
        : `${RELAY} could not make an identity: ${(error as Error).message}`,
    );
  }
}

/** A host name or IP with an optional port, as `natsu_mobile_link::Address::parse` takes it. */
export function parseAddress(value: string, port = MOBILE_PORT): LinkAddress {
  const input = value.trim();
  if (!input || input.length > 253 || /[\s/?#@]/.test(input))
    throw new Error("Enter a hostname or IP address with an optional port");
  let host: string;
  let portText: string | undefined;
  if (input.startsWith("[")) {
    const end = input.indexOf("]");
    if (end < 0) throw new Error("Invalid IPv6 address");
    host = input.slice(1, end);
    const tail = input.slice(end + 1);
    if (tail && !tail.startsWith(":")) throw new Error("Invalid port");
    portText = tail ? tail.slice(1) : undefined;
  } else if (input.split(":").length === 2) {
    [host, portText] = input.split(":");
  } else host = input;
  const parsed = portText === undefined ? port : Number(portText);
  if (
    !host ||
    !Number.isInteger(parsed) ||
    parsed < 1 ||
    parsed > 65535 ||
    !/^[A-Za-z0-9.\-:_]+$/.test(host)
  )
    throw new Error("Invalid address");
  return { host, port: parsed };
}

/** The relay's listen socket address, in the form Rust's SocketAddr parses. */
export function listenAddress(address: LinkAddress): string {
  return address.host.includes(":")
    ? `[${address.host}]:${address.port}`
    : `${address.host}:${address.port}`;
}

export const isWildcard = (host: string) => host === "0.0.0.0" || host === "::";

/**
 * Runs the relay while mobile access is enabled, following `natsu-host mobile
 * enable/disable` without a restart. The relay reads its configuration from
 * stdin and exits when stdin closes, so it never outlives the host.
 */
export class MobileRelay {
  private child?: ChildProcess;
  private running = "";
  private timer?: NodeJS.Timeout;
  private failures = 0;
  private retryAt = 0;
  private stopped = false;
  /** The relay's last words, which say why it could not listen. */
  private error?: string;

  constructor(
    private mobile: HostMobile,
    private relay: string,
    private upstreamPort: number,
    private secret: string,
  ) {}

  start() {
    void this.sync();
    this.timer = setInterval(() => void this.sync(), 3_000);
  }

  missing() {
    return relayMissing(this.relay);
  }

  status(): { running: boolean; error?: string } {
    return this.child
      ? { running: true }
      : {
          running: false,
          ...(this.error && this.running ? { error: this.error } : {}),
        };
  }

  /** Matches the relay to the saved configuration, now rather than at the next tick. */
  async sync() {
    if (this.stopped) return;
    const config = this.mobile.config();
    const wanted = config ? JSON.stringify(config) : "";
    if (wanted === this.running && (this.child || !wanted)) return;
    if (this.child && wanted !== this.running) this.kill();
    if (wanted !== this.running) {
      // A new address owes nothing to the last one's failures.
      this.error = undefined;
      this.failures = 0;
      this.retryAt = 0;
    }
    this.running = wanted;
    if (!config || Date.now() < this.retryAt) return;
    let identity: LinkIdentity;
    try {
      identity = await this.mobile.identity();
    } catch (error) {
      this.error = (error as Error).message;
      console.error(`Mobile access: ${this.error}`);
      return;
    }
    if (this.stopped || this.child) return;
    const child = spawn(this.relay, ["serve"], {
      stdio: ["pipe", "inherit", "pipe"],
      windowsHide: true,
    });
    this.child = child;
    child.stderr?.setEncoding("utf8").on("data", (text: string) => {
      process.stderr.write(text);
      const line = text.trim().split("\n").at(-1)?.trim();
      if (line && this.child === child) this.error = line.slice(0, 500);
    });
    child.on("error", (error) => {
      if (this.child === child) {
        this.error = error.message;
        // A program that never started sends no exit.
        if (child.pid === undefined) {
          this.child = undefined;
          this.failures++;
          this.retryAt =
            Date.now() + Math.min(60_000, 1_000 * 2 ** this.failures);
        }
      }
      console.error(
        `Mobile access: could not start ${this.relay}: ${error.message}`,
      );
    });
    child.on("exit", (code) => {
      if (this.child !== child) return;
      this.child = undefined;
      if (this.stopped) return;
      this.failures++;
      this.retryAt = Date.now() + Math.min(60_000, 1_000 * 2 ** this.failures);
      console.error(
        `Mobile access relay exited (${code ?? "signal"}); retrying`,
      );
    });
    child.stdin?.on("error", () => {});
    child.stdin?.write(
      JSON.stringify({
        identity,
        listen: config.listen,
        upstream: this.upstreamPort,
        secret: this.secret,
      }) + "\n",
    );
    console.log(`Mobile access listening on ${config.listen}`);
    setTimeout(() => {
      if (this.child === child) this.failures = 0;
    }, 30_000).unref();
  }

  private kill() {
    const child = this.child;
    this.child = undefined;
    child?.stdin?.end();
    child?.kill();
  }

  stop() {
    this.stopped = true;
    clearInterval(this.timer);
    this.kill();
  }
}
