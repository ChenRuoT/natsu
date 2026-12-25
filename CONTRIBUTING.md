# Contributing

Natsu is an independent fork and continuation of MonoCode, so small and focused PRs land much faster than large and ambitious ones. Bug reports and fixes are genuinely welcome.

Please don’t open PRs that add a new provider right now. The existing harnesses still need to agree on a few patterns, and a new adapter would copy whatever is there today. See [New providers](#new-providers).

## Desktop work: GPUI only

The Rust + GPUI app in `crates/natsu-gpui` and `crates/natsu-core` is the only desktop app. The former Tauri/React app was removed in December 2026; its last version is at the tag `tauri-final`.

Target contributions at `main`. See [the native guide](docs/native/README.md) for setup and checks.

Before starting a larger change, open an issue so we can agree on the scope and target branch and avoid duplicated work. Existing PRs will be reviewed individually.

## Get it running

You need Node.js 22+, Rust installed via `rustup` (`rust-toolchain.toml` pins the toolchain version and `rustup` selects it automatically), and at least one provider CLI installed and logged in. See [provider setup](docs/providers.md) for installation and login instructions.

macOS, Linux, and Windows are supported targets. See [the native guide](docs/native/README.md#requirements) for platform prerequisites and build commands.

```bash
npm run native:dev
```

The native commands don't need `npm install`. Work on `host/` does, and it needs Node.js 24+; see [remote access](docs/remote-access.md).

## Where things live

- `crates/natsu-gpui/` - the desktop app: windows, composer, transcript, editor, terminal, settings
- `crates/natsu-core/` - its services: providers, storage, Git and worktrees, Swarm, remote connections
- `host/` - the headless remote host
- `mobile/` - the phone app

`crates/natsu-gpui` has its own Cargo workspace and lockfile. See the [native architecture](docs/native/migration.md).

`crates/natsu-core/src/provider/` is the most useful place to start if you want to fix something real on the desktop. The remote host uses the TypeScript harnesses in `host/shared/integrations/harness/` instead. Each folder under `providers/` has an adapter (`claudeAdapter.ts`) that implements the shared `HarnessAdapter` lifecycle from `core/registry.ts`, and a protocol module (`claudeProtocol.ts`) that translates the CLI’s output into Natsu’s own event types. The protocol modules are pure functions with unit tests beside them, so you can fix a Codex parsing bug with only Claude Code installed. That’s for the providers we already ship - please don’t add a new one yet.

## Before you push

Run the checks for the part you changed:

| Changed | Command |
| --- | --- |
| `crates/natsu-gpui`, `crates/natsu-core` | `npm run native:check` |
| `scripts/` | `npm run lint`, `npm run format:check`, `npm run typecheck:scripts` (after `npm ci --prefix scripts/native-editor`), and `npm run native:test:dev` (plus `node --test scripts/ci-changes.test.mjs` if touching `scripts/ci-changes.mjs`) |
| `host/` | `npm run lint`, `npm run format:check`, `npm run test:host`, and `node --test host/runtime-download.test.mjs` |
| `crates/mobile-link`, `crates/natsu-host-link` | `npm run links:check` |
| `mobile/` | `npx tsc --noEmit` and `npx expo lint` in `mobile/`, plus `npx vitest run --config mobile/vitest.config.ts` from the repository root |

Running `npm install` at the repository root also installs Lefthook `pre-commit` hooks (`lefthook.yml`) that run Biome on staged JS/TS files in `host/`, `scripts/`, and `tests/` and `rustfmt --check` on staged `.rs` files. Hook installation is automatically skipped when `CI` is set.

## New providers

I’m pausing new harnesses until the current ones share the same patterns - session lifecycle, catalog probes, usage, approvals, and how slash commands and skills are wired. A PR that adds another provider will be closed for now, even if the work is good. Fixes, tests, and protocol bugs on Claude, Codex, Cursor, Grok, OpenCode, Antigravity, Pi, omp, fx, Hermes Agent, and Devin are still the best kind of contribution.

When the pause lifts, this section goes away.

## Pull requests

Keep a PR to one thing, and say what changed and why. The [PR template](.github/pull_request_template.md) covers the rest. If it changes the UI, a before/after screenshot helps a lot.

For anything that moves product direction - a new surface, new provider behavior, a refactor that changes the shape of the app - open an issue first. That’s not gatekeeping, I’d just rather you hear “I’m already halfway through that” before you write it than after. New providers are the exception: don’t send the adapter, even from an issue, until the pause above is gone.

I might close a PR, ask you to shrink it, or end up implementing the idea differently. That’s a call about scope and timing, not about you or the quality of your work.

Be kind: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Security reports: [SECURITY.md](SECURITY.md).
