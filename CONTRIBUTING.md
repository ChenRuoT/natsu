# Contributing

Natsu is an independent fork and continuation of MonoCode, so small and focused PRs land much faster than large and ambitious ones. Bug reports and fixes are genuinely welcome.

Please don’t open PRs that add a new provider right now. The existing harnesses still need to agree on a few patterns, and a new adapter would copy whatever is there today. See [New providers](#new-providers).

## Desktop work: GPUI only

The Rust + GPUI app in `crates/natsu-gpui` and `crates/natsu-core` is the only desktop app. The React/Tauri app (`src-tauri/`, and the parts of `src/` that only serve its UI) is pending removal.

- Please don't open PRs or issues for the Tauri app. That includes features, refactors, performance, accessibility, styling, tests and bug fixes. They will be closed.
- The exceptions are the removal work itself and shared `src/` modules that `host/`, `scripts/` or `mobile/` actually use. [AGENTS.md](AGENTS.md#desktop-policy-gpui-only-tauri-pending-removal) shows how to check a file.
- Target GPUI contributions at `main`. See [the native guide](docs/native/README.md) for setup and checks.

Before starting a larger change, open an issue so we can agree on the scope and target branch and avoid duplicated work. Existing PRs will be reviewed individually.

## Get it running

You need Node.js 22+, a current stable Rust toolchain, and at least one provider CLI installed and logged in. See [provider setup](docs/providers.md) for installation and login instructions.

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

The legacy Tauri app is pending removal. Only its modules shared with `host/`, `scripts/` or `mobile/` still take changes:

- `src/app/` - application composition, startup behavior, window shell, and release/update UI
- `src/features/` - product behavior grouped by feature, with UI, model, data access, hooks, and tests kept together
- `src/integrations/harness/` - the provider-independent harness core and one folder per provider adapter
- `src/platform/tauri/` - browser-to-Tauri adapters for filesystem, PTY, clipboard, and platform behavior
- `src/shared/` - reusable UI, hooks, and small utilities that contain no feature behavior
- `src-tauri/src/` - the Rust side: PTYs, filesystem and git, session storage, native window

`crates/natsu-core/src/provider/` is the most useful place to start if you want to fix something real on the desktop. The remote host uses the TypeScript harnesses in `src/integrations/harness/` instead. Each folder under `providers/` has an adapter (`claudeAdapter.ts`) that implements the shared `HarnessAdapter` lifecycle from `core/registry.ts`, and a protocol module (`claudeProtocol.ts`) that translates the CLI’s output into Natsu’s own event types. The protocol modules are pure functions with unit tests beside them, so you can fix a Codex parsing bug with only Claude Code installed. That’s for the providers we already ship - please don’t add a new one yet.

## Before you push

Run the checks for the part you changed:

| Changed | Command |
| --- | --- |
| `crates/natsu-gpui`, `crates/natsu-core` | `npm run native:check` |
| `host/` | `npm run test:host` |
| Shared `src/` modules | `npm run check:web` and `npm run test:host` |
| `mobile/` | `npx tsc --noEmit` and `npx expo lint` in `mobile/` |

`npm run check` covers only `src/` and the Tauri Rust workspace, not the GPUI app. `npm run test:browser` covers only the Tauri transcript.

## New providers

I’m pausing new harnesses until the current ones share the same patterns - session lifecycle, catalog probes, usage, approvals, and how slash commands and skills are wired. A PR that adds another provider will be closed for now, even if the work is good. Fixes, tests, and protocol bugs on Claude, Codex, Cursor, Grok, OpenCode, Antigravity, Pi, omp, fx, Hermes Agent, and Devin are still the best kind of contribution.

When the pause lifts, this section goes away.

## Pull requests

Keep a PR to one thing, and say what changed and why. The [PR template](.github/pull_request_template.md) covers the rest. If it changes the UI, a before/after screenshot helps a lot.

For anything that moves product direction - a new surface, new provider behavior, a refactor that changes the shape of the app - open an issue first. That’s not gatekeeping, I’d just rather you hear “I’m already halfway through that” before you write it than after. New providers are the exception: don’t send the adapter, even from an issue, until the pause above is gone.

I might close a PR, ask you to shrink it, or end up implementing the idea differently. That’s a call about scope and timing, not about you or the quality of your work.

Be kind: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Security reports: [SECURITY.md](SECURITY.md).
