# Provider setup

Install and sign in to at least one supported agent before using Natsu. Natsu runs the CLIs you install and reuses their existing logins.

First-launch setup and Settings > Providers list the agents that are missing, with the command each vendor documents for your system and a link to its guide. **Install…** shows the command and, after you confirm, runs it in a terminal inside Natsu. When it ends, Natsu looks for the CLI again and offers to sign in; no restart is needed. Natsu never bundles or downloads a CLI itself, and never asks for administrator rights on its own. The commands are kept in `crates/natsu-core/src/provider/install.rs`.

Follow each provider’s linked installation guide for platform requirements and installation options. Use the installation and login commands below where provided.

- [Claude Code](https://claude.com/product/claude-code) - `claude auth login`
- [Codex](https://developers.openai.com/codex/cli) - `codex login`
- [Grok Build](https://docs.grok.com/build/overview) - macOS/Linux: `curl -fsSL https://x.ai/cli/unified/install.sh | bash`; Windows PowerShell: `irm https://x.ai/cli/unified/install.ps1 | iex`; then run `grok login`
- Grok Build (cursor-agent), the former Cursor CLI - `cursor-agent login`. [Grok Build 2.x replaces it](https://docs.grok.com/build/whats-new); Natsu keeps supporting an existing installation, and lists the `cursor-agent` command that Grok Build 2.x installs only as Grok Build
- [OpenCode](https://opencode.ai) - `opencode auth login`
- [Antigravity](https://antigravity.google/docs/cli/getting-started/) (Windows, macOS, Linux). Install the official `agy` CLI, confirm `agy acp --help` works, and sign in with `agy acp --login` or interactive `agy`. For an old `.par` override, clear the binary path or point it to `agy` (`agy.exe` on Windows).
- [Pi](https://pi.dev/) - `npm install -g --ignore-scripts @earendil-works/pi-coding-agent`
- [omp](https://omp.sh) - macOS/Linux: `curl -fsSL https://omp.sh/install | sh`; Windows PowerShell: `irm https://omp.sh/install.ps1 | iex`
- [fx](https://fx.sh) - `curl -fsSL https://fx.sh/setup.sh | bash` then `fx login`
- [Hermes Agent](https://github.com/NousResearch/hermes-agent) - macOS/Linux: `curl -fsSL https://hermesagent.com/install.sh | bash`; Windows PowerShell: `iex (irm https://hermesagent.com/install.ps1)`; then run `hermes model`
- [Devin CLI](https://docs.devin.ai/cli) - macOS/Linux: `curl -fsSL https://cli.devin.ai/install.sh | bash` (or `brew install --cask devin-cli`); Windows PowerShell: `irm https://static.devin.ai/cli/setup.ps1 | iex`; then run `devin auth login` (Natsu reuses that login)
- [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) (desktop app only, developer preview) - `npm install -g @deepseek-ai/dsh` (needs Node.js 24.9+), or the official DeepSeek Harness Desktop app, whose bundled `dsh` Natsu finds on its own; give it a DeepSeek key with `DEEPSEEK_API_KEY` or on the Models page of `dsh web`. Natsu launches `dsh --profile acp` and needs dsh 0.2.1 or newer

One provider is enough. Natsu probes for each CLI at startup and disables the ones it can’t find, with a hint about how to install them, so a missing Codex doesn’t stop you from working on anything else.

Once a provider is installed and signed in, open a project folder in Natsu, choose that agent, and send a message. For sessions on another machine, install and authenticate the providers on the host as described in [remote access](remote-access.md).

For a local Antigravity session, the desktop footer shows the tightest 5-hour and weekly usage as a chip, like Codex. Open it for the quota windows of each model group. The chip loads once per window and the refresh button re-queries; it runs `agy -p "/usage" --output-format json` with your CLI login. Remote Antigravity sessions show no quota chip, since the local login says nothing about the remote account.

DeepSeek Harness asks for approval only when an action leaves its sandbox (by default, anything outside the workspace). Edits inside the project run without asking in every mode, Supervised included; Full access also approves the escalations. Its titles are generated in an empty scratch directory, and it has no side conversations (`/btw`), because dsh has no read-only mode.

## Switching agents in a chat

Pick another agent in the composer of a chat that already has messages, and a **Handoff** card shows what the new agent will be told: your last two requests, the start of the last reply and the files the chat edited. Natsu puts this together itself, without asking an agent. You can edit it, close it to send only your message, or pick the old agent again to undo the switch.

For long work, **Write summary** on the card has the previous agent write a fuller one, with decisions, their reasons and what is left. It uses that agent's quota, so it only runs when you ask. The agent reads the saved chat (tool calls without their output) in a separate run without tools; its own session stays as it was. The text appears on the card for you to check before you send, and **Use the previous text** brings back what was there. The button is missing while the agent is still working, after it ran out of quota, and for Antigravity, Devin, fx and Hermes, which Natsu can't run without tools.

To run Natsu from a checkout, see [building from source](building.md). Return to the [README](../README.md) for project overview and setup.
