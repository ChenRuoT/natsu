import { t as tNow } from "@/i18n/i18n";
import { errorText, linkProblem } from "./linkErrors";
import type { Address } from "./nativeLink";

/** Whether an address is only reachable over a Tailscale network. */
export function isTailscale({ host }: Pick<Address, "host">): boolean {
  const [a, b] = host.split(".").map(Number);
  return (
    (/^\d+\.\d+\.\d+\.\d+$/.test(host) && a === 100 && b >= 64 && b <= 127) ||
    /^fd7a:115c:a1e0:/i.test(host) ||
    /\.ts\.net\.?$/i.test(host)
  );
}

/**
 * Why a computer could not be used: the step that failed, and what to check.
 * It names a cause only where the computer gave one. Failing to connect looks
 * the same whether the network, the computer or Natsu on it is off, so that
 * lists the addresses tried. A refusal it has no better words for is passed on.
 */
export function explainFailure(
  reason: unknown,
  computer: { name: string; addresses: Address[] },
  pairing = false,
): string {
  const { name } = computer;
  const text = errorText(reason);
  if (/\bDevice revoked\b/.test(text))
    return tNow("workspace.diagnosis.revoked", { name });
  if (text.includes("the cryptographic handshake failed"))
    return tNow(pairing ? "workspace.diagnosis.linkRefused" : "workspace.diagnosis.refused", { name });
  if (text === "Mobile access disabled")
    return tNow("workspace.diagnosis.disabled", { name });
  if (text === "Update Natsu on both devices")
    return tNow("workspace.diagnosis.version", { name });
  if (text === "Desktop has no usable addresses")
    return tNow("workspace.diagnosis.noAddress", { name });
  switch (linkProblem(reason)) {
    case "unreachable": {
      const tried = computer.addresses.map(({ host, port }) =>
        host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`,
      );
      return tNow(
        computer.addresses.length > 0 && computer.addresses.every(isTailscale)
          ? "workspace.diagnosis.unreachableTailscale"
          : "workspace.diagnosis.unreachable",
        { name, addresses: tried.join(", ") },
      );
    }
    case "timeout":
      return tNow("workspace.diagnosis.timeout", { name });
    case "hostSilent":
      return tNow("workspace.diagnosis.hostSilent", { name });
    case "dropped":
      return tNow(pairing ? "workspace.diagnosis.linkDropped" : "workspace.diagnosis.dropped", { name });
    default:
      return text;
  }
}
