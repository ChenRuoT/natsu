import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { type NetworkInterfaceInfo, networkInterfaces } from "node:os";
import { promisify } from "node:util";

const exec = promisify(execFile);

/** An address of this machine that a phone could dial; not a promise that it can. */
export type AddressCandidate = {
  host: string;
  kind: "tailscale" | "lan";
  name?: string;
};
export type TailscaleStatus = {
  state: "missing" | "stopped" | "signedOut" | "running";
  /** This machine's name in the tailnet, when it is connected. */
  name?: string;
};
export type HostNetwork = {
  candidates: AddressCandidate[];
  tailscale: TailscaleStatus;
};

/** Where the vendor's installers put the CLI when it is not on PATH. */
const TAILSCALE = {
  win32: ["C:\\Program Files\\Tailscale\\tailscale.exe"],
  darwin: [
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
  ],
  linux: ["/usr/bin/tailscale", "/usr/sbin/tailscale"],
} as Record<string, string[] | undefined>;

/** Reads `tailscale status --json`: only this machine, never who else is in the tailnet. */
export function readTailscale(input: unknown): {
  status: TailscaleStatus;
  addresses: string[];
} {
  const value = (input && typeof input === "object" ? input : {}) as {
    BackendState?: unknown;
    Self?: { TailscaleIPs?: unknown; DNSName?: unknown };
  };
  if (
    value.BackendState === "NeedsLogin" ||
    value.BackendState === "NeedsMachineAuth"
  )
    return { status: { state: "signedOut" }, addresses: [] };
  if (value.BackendState !== "Running")
    return { status: { state: "stopped" }, addresses: [] };
  const name =
    typeof value.Self?.DNSName === "string"
      ? value.Self.DNSName.replace(/\.$/, "")
      : "";
  const addresses = Array.isArray(value.Self?.TailscaleIPs)
    ? value.Self.TailscaleIPs.filter(
        (ip): ip is string => typeof ip === "string",
      )
    : [];
  return { status: { state: "running", ...(name ? { name } : {}) }, addresses };
}

async function tailscale(): Promise<ReturnType<typeof readTailscale>> {
  const known = (TAILSCALE[process.platform] ?? []).filter((path) =>
    existsSync(path),
  );
  for (const command of ["tailscale", ...known]) {
    try {
      const { stdout } = await exec(
        command,
        ["status", "--json", "--peers=false"],
        {
          timeout: 5_000,
          windowsHide: true,
          maxBuffer: 4 * 1024 * 1024,
        },
      );
      return readTailscale(JSON.parse(stdout));
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      // Signed out or stopped, it may still print its state and exit non-zero.
      try {
        return readTailscale(
          JSON.parse(String((error as { stdout?: unknown }).stdout)),
        );
      } catch {
        return { status: { state: "stopped" }, addresses: [] };
      }
    }
  }
  return { status: { state: "missing" }, addresses: [] };
}

/** Adapters of containers and virtual machines, which no phone can reach. */
const VIRTUAL =
  /^(vEthernet|docker|br-|veth|virbr|vmnet|VirtualBox|VMware|utun|awdl|llw|tailscale)/i;
const isPrivate = (ip: string) =>
  /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/.test(ip);

export function lanCandidates(
  interfaces: Record<string, NetworkInterfaceInfo[] | undefined>,
): AddressCandidate[] {
  return Object.entries(interfaces).flatMap(([name, entries]) =>
    VIRTUAL.test(name)
      ? []
      : (entries ?? [])
          .filter(
            (entry) =>
              !entry.internal &&
              entry.family === "IPv4" &&
              isPrivate(entry.address),
          )
          .map((entry) => ({
            host: entry.address,
            kind: "lan" as const,
            name,
          })),
  );
}

/** Tailscale first: it is the one that still works away from home. */
export async function hostNetwork(): Promise<HostNetwork> {
  const { status, addresses } = await tailscale();
  return {
    tailscale: status,
    candidates: [
      ...addresses.map((host) => ({
        host,
        kind: "tailscale" as const,
        ...(status.name ? { name: status.name } : {}),
      })),
      ...lanCandidates(networkInterfaces()),
    ],
  };
}

/** Whether the relay could listen here: every interface, or an address this machine has. */
export function isLocalAddress(host: string): boolean {
  if (host === "0.0.0.0" || host === "::") return true;
  const wanted = host.toLowerCase();
  return Object.values(networkInterfaces()).some((entries) =>
    entries?.some((entry) => entry.address.toLowerCase() === wanted),
  );
}
