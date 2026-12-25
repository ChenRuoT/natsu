import { isIP } from "node:net";
import type { HostMobile, LinkAddress, MobileDevice } from "./mobile";
import { fingerprint } from "./mobile";
import {
  isWildcard,
  listenAddress,
  type MobileRelay,
  parseAddress,
} from "./mobile-link";
import {
  type HostNetwork,
  hostNetwork,
  isLocalAddress,
} from "./mobile-network";

export type MobileStatus = HostNetwork & {
  /** Whether this host has the relay phones connect through. */
  available: boolean;
  reason?: string;
  enabled: boolean;
  listen: string | null;
  addresses: LinkAddress[];
  relay: { running: boolean; error?: string };
  fingerprint: string | null;
  devices: MobileDevice[];
};

/** How long a relay that cannot bind its address takes to say so. */
const SETTLE_MS = 500;

/** What a connected desktop does about this host's phones, as `natsu-host mobile` does locally. */
export class HostMobileAdmin {
  constructor(
    private mobile: HostMobile,
    private relay: Pick<MobileRelay, "sync" | "status" | "missing">,
    private network: () => Promise<HostNetwork> = hostNetwork,
  ) {}

  async status(): Promise<MobileStatus> {
    const network = await this.network();
    const config = this.mobile.config();
    const reason = this.relay.missing();
    const certificate = this.mobile.savedIdentity()?.certificate;
    return {
      available: !reason,
      ...(reason ? { reason } : {}),
      enabled: !!config,
      listen: config?.listen ?? null,
      addresses: config?.addresses ?? [],
      relay: this.relay.status(),
      fingerprint: certificate ? fingerprint(certificate) : null,
      devices: this.mobile.devices(),
      ...network,
    };
  }

  async request(
    method: string,
    params: Record<string, unknown>,
  ): Promise<unknown> {
    switch (method) {
      case "mobile.status":
        return this.status();
      case "mobile.enable": {
        const listen = parseAddress(String(params.listen ?? ""));
        if (!isIP(listen.host))
          throw new Error("Listen on one of this host's IP addresses");
        if (!isLocalAddress(listen.host))
          throw new Error(`This host does not have the address ${listen.host}`);
        const advertise = Array.isArray(params.advertise)
          ? params.advertise
          : [];
        const addresses = advertise.map((value) =>
          parseAddress(String(value), listen.port),
        );
        if (!addresses.length) {
          if (isWildcard(listen.host))
            throw new Error(
              "Listening on every address needs the addresses phones should dial",
            );
          addresses.push(listen);
        }
        await this.mobile.enable(listenAddress(listen), addresses);
        await this.relay.sync();
        await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
        return this.status();
      }
      case "mobile.disable":
        this.mobile.disable();
        await this.relay.sync();
        return this.status();
      case "mobile.invite":
        return this.mobile.invite();
      case "mobile.cancelInvite":
        this.mobile.cancelInvite();
        return null;
      case "mobile.revoke":
        if (!this.mobile.revoke(String(params.id ?? "")))
          throw new Error("Phone not found");
        return this.status();
      default:
        throw new Error("Unsupported host method");
    }
  }
}
