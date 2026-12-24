<h1 align="center">Natsu</h1>

<p align="center"><strong>Your next ADE, in full bloom.</strong></p>

<p align="center">
  Natsu is a next-generation, open-source Agentic Development Environment.<br>
  Bring Claude Code, Codex, and more together as a team, from the first plan to the final diff.
</p>

<p align="center">
  <a href="https://github.com/ChenRuoT/natsu/releases">Download</a> ·
  <a href="docs/providers.md">Set up an agent</a> ·
  English · <a href="README.zh-CN.md" lang="zh-CN">简体中文</a>
</p>

<!-- Hero · en · Komorebi on macOS, full workspace. -->

## Your agents, one workspace.

Run agents side by side and follow their progress without switching between terminal windows.

Keep your existing CLIs, logins, and subscriptions. Set a default model for each agent, then pick the agent that fits the task.

**Zero usage tracking.** Natsu sends no usage telemetry to us or to third-party analytics services. The agents and services you connect have their own data policies.

<!-- Harnesses · en · Agent logos and settings. After #93 ships, show one verified configuration change and its effect in the picker. -->

## Pick up where you left off.

Browse sessions by project and worktree, or search for a conversation you remember. Open two sessions side by side to compare approaches or keep a design decision in view while you code.

<!-- Sessions · en · After #90 ships, loop from the workspace map to the original design session. -->

## Room to work in parallel.

Give each task its own Git worktree. Agents can work on different branches at the same time, each in a separate directory. Review a diff or run tests on one branch without stashing changes on another.

<!-- Worktrees · en · feat/forecast and fix/calendar-layout, with the fix selected for review. -->

## From one agent to a team.

Give [Swarm](docs/swarm.md) a goal. Agents divide the work, ask each other questions, and share findings directly on the board. Follow their decisions and review the code without having to relay messages between sessions.

Each file has a single writer. Only the lead session can merge changes.

<!-- Swarm · en · Loop from the team plan through a cache timestamp question to the reviewed diff. -->

## Ready to bloom?

1. [Download Natsu](https://github.com/ChenRuoT/natsu/releases) for macOS, Windows, or Linux.
2. [Install and sign in to one supported CLI](docs/providers.md). Skip this step if you already use one.
3. Open a project folder, pick an agent, and ask it to walk you through the code.

Natsu finds CLIs on your `PATH` or at a path you specify. It doesn’t bundle proprietary agent binaries or sell tokens.

[Build from source](docs/native/README.md) · [Legacy Tauri build (pending removal)](docs/building.md) · [Linux setup](docs/install.md) · [Remote sessions](docs/remote-access.md) · [Mobile companion](mobile/README.md) · [Agent access](docs/agent-access.md)

## Why Natsu?

*Natsu* (夏) means summer in Japanese. The name was inspired by the [Endless Summer hydrangea](docs/brand.md), which flowers on both old and new wood. An old branch you pick up again can bloom alongside one you started today.

## Roots & acknowledgements

Natsu is an independent, open-source fork of [MonoCode](https://github.com/hardbeat920/monocode). We’re grateful to Nick and the MonoCode contributors whose work made Natsu possible.

[Report an issue](https://github.com/ChenRuoT/natsu/issues) · [Contribute](CONTRIBUTING.md) · [MIT License](LICENSE) · [Third-party notices](NOTICE)

Original work © 2026 Nick. Natsu modifications © 2026 ChenRuoT. Provider names and logos belong to their respective owners.
