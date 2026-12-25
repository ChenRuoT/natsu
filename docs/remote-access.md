# Remote access (experimental)

Natsu can run Claude Code, Codex, Grok Build (including the older `cursor-agent`), OpenCode, Pi, OMP, fx, Hermes Agent, Antigravity, and Devin sessions on a separate Windows, Linux, or macOS host. The host owns the provider processes and session database. Closing the desktop, closing a session tab, or losing the SSH tunnel does not stop a host session.

A folder on a connected machine is a project in the rail, marked with a globe. Every session in it runs on that machine, in the same session view and composer as a local session. The Sessions sidebar lists that machine's sessions for the project.

## Connect through SSH

In **Settings → Connections → Add machine**, enter an SSH address (`user@my-mac-mini`) or an alias from your SSH config and click **Connect**. The machine picker also links to this Settings page. An optional name and SSH port are available.

Natsu downloads the host package matching the desktop release and remote architecture, verifies its checksum, installs a background service, pairs this desktop, and opens a private SSH forward. Node is included in the host package; users do not build the host, install Node, copy tokens, or run a tunnel command. Existing running hosts are reused without interrupting their agents.

Prerequisites:

- SSH must already be enabled and reachable on the host. Natsu uses the desktop's OpenSSH client and normal SSH config, keys, and agent. Windows clients need the OpenSSH Client feature installed.
- Hosts: Windows 10/11 or Server 2019+, Linux, or macOS, on x64 or arm64. Mac/Linux need `curl` or `wget`, `tar`, and `shasum` or `sha256sum`. Windows needs Windows PowerShell 5.1, OpenSSH Server, and Task Scheduler; no WSL or Unix shell is required. Setup detects the remote platform through SSH.
- Install and authenticate each provider you want to use on the host under the connecting OS account. The host must be able to find its CLI on PATH or in its standard install directory. For Antigravity, confirm `agy acp --help` works and run `agy acp --login` on the host.
- On Linux with systemd, setup installs a systemd user service and runs `loginctl enable-linger` for the SSH account so the host survives logout. Lingering applies to all of that account's user services, and `service uninstall` leaves it enabled. If enabling it requires administrator access, Settings displays the recovery command. On Linux without systemd (many containers and microVMs, such as Firecracker), setup starts the host as a detached background process instead. It survives SSH disconnects, but nothing restarts it if it exits or the machine reboots; the next connect starts it again. macOS needs an active desktop login; Natsu Host prevents idle sleep automatically while turns run, though the Mac must stay signed in and powered on (closing a laptop lid still sleeps).
- Windows uses a per-user Task Scheduler task, with no time limit, under the connecting user's normal permissions. Sign in to that same account at the Windows desktop and keep it signed in; Natsu Host prevents idle sleep automatically while turns run. Locking the desktop and disconnecting SSH are fine; signing out or rebooting interrupts agents. The task starts again at the next login. No Windows password is stored for scheduling. This uses an interactive logon token because S4U tasks cannot access network or encrypted files. [Microsoft task logon documentation](https://learn.microsoft.com/en-us/windows/win32/taskschd/principal-logontype).
- Windows provider discovery supports native `.exe` installations, including `agy.exe` under `%LOCALAPPDATA%\agy\bin`, and standard npm installations of `@openai/codex` and `@anthropic-ai/claude-code`. Those npm entry points run with the bundled Node runtime; arbitrary custom `.cmd` wrappers are not supported. SSH aliases can supply Windows domain/user names through the normal SSH config.

SSH host verification and password/passphrase prompts appear in Settings. Changed host keys are rejected by OpenSSH. Passwords/passphrases are used only for the current authentication, not saved. When key/agent authentication is available, opening the remote view restores a lost tunnel automatically. If SSH needs another prompt, use **Reconnect** in Settings. Reconnecting uses the saved device credential and checks the host's identity.

The forward binds to a temporary port on the laptop's loopback interface. Quitting the desktop closes only that forward. It does not stop the host service or its agent sessions.

**Remove** in Settings asks for confirmation and offers two choices. **Remove from this desktop only** deletes the saved connection and closes its forward. The host keeps running, and this desktop's device credential stays valid on it. **Revoke access and remove** first asks the host to revoke the credential this desktop is using, then removes the connection. It needs the machine to be reachable, and if revocation fails the connection is kept. Neither option stops the host, affects other desktops' credentials, or deletes sessions. Adding the same machine again reconnects its projects, tabs, and history.

## Start a session

1. In the project rail, click **+** next to Projects and choose **Open folder on a machine…**.
2. Choose the machine, browse to an existing checkout (or type its absolute path, such as `/home/me/code/my-app`), and click **Open**.
3. Send a message. The first message creates the session on the host with the model, reasoning effort, and permission mode shown in the composer.

The composer's model picker lists models for the providers installed on the host. Model, provider-specific settings, and permission changes apply to the host session directly, and the next turn uses them; a change made during a running turn is applied when that turn finishes. If the host cannot load its model list, or no longer lists the session's model, the session's saved settings remain visible. The normal workspace and branch pickers use the host checkout through the shared file and Git commands. Choose an existing host worktree or create one from a branch before the first message; the session then runs in that working copy. Once the conversation starts, its worktree is fixed, as in a local session. Start a new session to use another worktree. The branch picker can search local and remote branches, create a local branch, and switch the current working copy when it is clean and the project's sessions are idle. Machine connection state appears on its project rail dot.

The **Explorer** sidebar and Go to File use the normal file views for host folders and files. Opening a text file uses the normal editor tabs. Saving writes back to the host; remote reads and edits are limited to 1 MiB text files. File creation, rename, deletion, and project search use the same controls as local projects. The **Changes** sidebar and Git history graph use the normal Git views, including file diffs, staging, discarding, commits, pushing, and pull request creation through `gh` on the host. Remote pull requests use the host's commit list and diff summary for their title and body. An ordinary folder outside Git shows an empty Changes state. Git changes are refreshed every few seconds. Generated commit messages are not available remotely yet.

The composer’s **+** menu supports file and image attachments, Plan mode, and saved drafts when the host advertises these capabilities. Attachments are copied to the host’s private data directory before the turn or draft is recorded; each file is limited to 20 MiB. Image previews are restored from the host when you reopen a conversation. A draft can be sent or removed from its transcript card. Plan mode uses the host provider and produces a reviewable plan card whose Build action continues on the host with the session’s current model. Update older hosts to enable these menu actions.

Features that read or run on this computer are not available in these projects: `@` file mentions, skills and slash commands other than `/plan` and `/compact`, operator mode, and terminals. Worktree deletion and the local worktree settings page are not available remotely yet. Plans from the transcript open normal read-only plan tabs. Source files stay on the host; this feature shares host-owned sessions, not working-directory synchronization.

## Manual connection (advanced / development)

Use Node.js 24 or newer on the host. Install and sign in to the providers you want under the same OS account that runs the host. The host uses that account's default provider credentials and searches its PATH and common per-user and system installation directories.

From a checkout of this version of Natsu on the host:

```sh
npm ci
npm run host:build
node build/host/natsu-host.mjs start
node build/host/natsu-host.mjs pair --name "My laptop"
```

`start` launches the host independently of the terminal. `pair` prints a device ID and a device token; copy the token to the receiving desktop. Create a separate credential for each desktop. Tokens grant control of the host as its OS user, including provider execution and workspace reads.

The host binds only to `127.0.0.1:3774`. State and logs live in `~/.natsu-host` (`%USERPROFILE%\.natsu-host` on Windows). Unix permissions restrict access to the owner; Windows ACLs restrict it to the current user, SYSTEM, and Administrators. Use `--data-dir` and `--port` to override them. `serve` runs in the foreground for debugging.

Open an SSH tunnel from your laptop:

```sh
ssh -N -L 3774:127.0.0.1:3774 user@your-host
```

Under **Settings → Connections → Connect to an existing host by URL**, enter `http://127.0.0.1:3774` and the device token.

When the laptop wakes, restore the SSH tunnel. The remote view reconnects automatically and loads the host's latest persisted snapshot. An uncertain request retains its original command ID, including creation of a new session and its first message. **Retry** asks the host for that same command’s receipt, so a lost response does not create another conversation or submit the prompt again. Pending requests survive restarting the desktop and belong to the tab that created them.

HTTPS endpoints can also be entered if you operate a reverse proxy to the loopback host. Plain HTTP is accepted only for loopback endpoints. Native desktop HTTP carries the saved credential; it is not exposed to the renderer or browser storage. The native connection store is `remote-machines.json` in the desktop app's data directory, with mode 0600 on Unix. This initial implementation does not use the OS keychain.

## Manage the host

```sh
node build/host/natsu-host.mjs status
node build/host/natsu-host.mjs devices
node build/host/natsu-host.mjs revoke DEVICE_ID
node build/host/natsu-host.mjs stop
node build/host/natsu-host.mjs service uninstall
```

SSH setup names each device credential after the desktop's computer name. Removing a saved connection from the desktop does not stop the host. It revokes the device credential only when you choose **Revoke access and remove**. Otherwise, use `devices` and `revoke` on the host to remove access. Stopping the host interrupts active turns; restarting retains their transcripts and marks them interrupted. No uncertain provider operation is automatically replayed after a host crash.

`service uninstall` is the cleanup path for a host you no longer want running. It removes the systemd user service, the LaunchAgent, or this user's scheduled task. It then stops the host, including a manually started one, and interrupts any running turns. It never deletes the data directory. Sessions, logs, and device credentials stay in `~/.natsu-host` until you delete that directory yourself. To remove access without stopping the host, use `revoke` instead. On Linux, the command prints how to turn off lingering if nothing else needs it.

Natsu Host prevents idle sleep automatically while agent turns are running (with a 60-second grace window between back-to-back turns), though the machine must still stay powered on and cannot prevent lid-close sleep. Manual `start` launches a detached process. `service install` installs a user service; SSH setup runs it automatically. Only one host may own a data directory. Restart the host after changing its provider installation or PATH. Service installs preserve an already-running host, including one previously started manually.

SSH-installed hosts have a launcher at `~/.natsu-host/bin/natsu-host`; use it in place of `node build/host/natsu-host.mjs` in management commands. Linux services are named `natsu-host.service`; macOS uses `com.chenruot.natsu.host`. A service manager can restart a stopped process, so use `service uninstall` rather than `stop` to keep the host stopped.

On Windows, the launcher is `%USERPROFILE%\.natsu-host\bin\natsu-host.cmd`. The scheduled task is named `Natsu Host-<user SID>`; `service uninstall` unregisters it and stops the host. Normal cancellation and shutdown stop the provider's process tree. A plain manual `start` is detached, but use `service install` for SSH-hosted Windows sessions so Task Scheduler owns the process independently of the SSH login.

## Direct phone access (preview, Natsu Mesh)

A phone can pair with a host directly and follow its sessions while no desktop is running ([#190](https://github.com/ChenRuoT/natsu/issues/190), part of the [Natsu Mesh epic](https://github.com/ChenRuoT/natsu/issues/189)). The phone lists the host's projects and sessions, reads a conversation and watches a running turn. It can also send a follow-up (with attachments), start a session in one of the host's projects, change the model and permission mode, answer the agent's question and stop the running turn ([#191](https://github.com/ChenRuoT/natsu/issues/191)). Each change runs once per phone command ID, so a retry after a lost reply never repeats it. If the phone lost a reply it can ask what became of the command (`command.status`).

**Project pages.** A phone paired with the host can browse and search a project's files, read uncommitted changes with their diffs, and stage, commit, sync or open a pull request (`gh` on the host), in the main checkout or a worktree. As from the desktop, changing the repository waits until no session of that project is running. Syntax colours and generated commit messages still need a desktop.

**Approvals** ([#192](https://github.com/ChenRuoT/natsu/issues/192)). The phone gets each waiting approval with the provider's full request, not the transcript's shortened preview, and decides it with *allow once* or *deny*. An approval is named by its turn, its request and the text shown, so an old card never decides a later request. The first decision wins; the host records the device and time, and later answers are told who decided. When the request is longer than 16 KB, or the provider sent only a label, it is marked incomplete and the host refuses to allow it from a phone. Providers differ: Codex file changes need the change Codex announced beforehand, OpenCode only qualifies when it sends the tool's input, command or diff, and an ACP agent that offers no one-time option cannot be allowed once.

**Notifications** ([#193](https://github.com/ChenRuoT/natsu/issues/193)). The host sends pushes itself, for every turn it runs, to phones that registered a token with it: a question, an approval, a finished turn or an error, but not a turn someone stopped. They go through Expo's push service and say only that much, with the host's fingerprint and a random reference the phone resolves over its own connection. No project, session, path or command is sent. Revoking a phone or disabling access stops them.

**Away from home.** The simplest way to reach a computer from outside its network is [Tailscale](https://tailscale.com) on both it and the phone, signed in to the same account ([#196](https://github.com/ChenRuoT/natsu/issues/196)). Settings → Connections → Your phones → **Connect away from home** says whether it is missing, stopped, signed out or connected on this desktop, and offers the next step. On Windows and macOS that is the vendor's download page; on Linux Natsu shows the vendor's command, runs it in a terminal after you confirm, then does the same with `sudo tailscale up`. Pairing codes already contain every address of the desktop, so there is no address to choose once Tailscale runs, and paired phones learn new addresses the next time they connect. For a remote host, Natsu reports the same states under its **Phone access** and only shows the command to run there. Natsu never signs in to Tailscale, changes its settings or lists other devices on the tailnet.

The native desktop words its own pushes the same way, and the phone asks it what they are about. **Show details in notifications** (Settings → Connections → Your phones, off by default) adds the session title, project name and a reply excerpt, or a Mono's name and message. The project's path is never sent. Phones need an app that can ask (#207); an older one shows the notification, but tapping it opens nothing.

```sh
natsu-host mobile enable --listen 100.101.102.103      # e.g. the host's Tailscale IP; UDP 38416 by default
natsu-host mobile invite                               # one-time natsu://pair link, valid 15 minutes
natsu-host mobile devices
natsu-host mobile revoke PHONE_ID
natsu-host mobile disable                              # paired phones stay paired
```

`--listen` binds exactly that address. To listen on every interface (`0.0.0.0` or `::`), also give the addresses phones dial with `--advertise HOST[:PORT]` (repeatable, up to 16). A running host starts, restarts or stops its relay within a few seconds of these commands. The host never maps ports on a router; reach it over a private network such as Tailscale or the LAN.

How it fits together: `natsu-host-link` (`crates/natsu-host-link`) is a small Rust relay that terminates the phone protocol (natsu-link QUIC, `natsu-mobile/1`, the same as the desktop's) with the host's identity. It forwards each authenticated frame, tagged with the phone's certificate fingerprint, to the host's loopback `/mobile` route under a per-launch secret. Pairing, devices, the catalog, transcripts and watches live in the Node host (`host/mobile.ts`), which checks the device on every call. The relay reads its configuration from stdin and exits when the host does. The host's identity and paired phones are kept in `host.db`; phones are separate from desktop device credentials, so `devices`/`revoke` and `mobile devices`/`mobile revoke` manage different lists.

A connected desktop can do the same over the host's RPC (`mobile.status`, `mobile.enable`, `mobile.disable`, `mobile.invite`, `mobile.cancelInvite`, `mobile.revoke`; capability `mobile.access`). `mobile.status` also lists addresses to choose from: this machine's Tailscale addresses, read from `tailscale status --json`, then its private LAN addresses. It says whether Tailscale is missing, stopped or signed out, and never lists other devices in the tailnet. `environment.describe` reports `mobileAccess.enabled`.

The host looks for the relay in `NATSU_HOST_LINK`, then beside the host bundle, then on `PATH`. Release archives ship it beside `host.mjs`; for a development checkout, build it with `cargo build --release -p natsu-host-link`. `natsu-host-link probe 'natsu://pair?i=…' [--watch SECONDS]` pairs like a phone, reads the workspace and its newest conversation, then unpairs, to check that a phone on the same network could connect.

## Release packaging

`npm run host:package` builds a self-contained package for the current Windows/Mac/Linux architecture. `npm run host:package -- --all` builds all six archives, using pinned official Node binaries and checksums. Archives contain the host bundle, runtime, launcher, and licenses. `host/package.mjs` pins the runtime version. Cross-packaging Windows on Unix requires `zip` and `unzip`; native Windows packaging uses PowerShell.

`.github/workflows/host-packages.yml` builds `natsu-host-link` for each target (Linux as static musl binaries) and packages `natsu-host-{darwin,linux}-{arm64,x64}.tar.gz`, `natsu-host-win32-{arm64,x64}.zip`, and their `.sha256` files with `--require-link`. The release workflow calls it and attaches the archives to the `native-v<version>` release, whose host reports the native version (`NATSU_HOST_VERSION`). SSH setup downloads from the exact desktop version's GitHub release (`native-v<version>`), then installs under `~/.natsu-host/runtime`. Pull requests that touch the relay or the packaging run the same workflow.

**Unreleased development builds:** automatic first-time installation and **Update Host** require host archives published for the desktop version. Release builds from v0.5.0 onward include the matching archives; an unreleased checkout may not have them. Until the matching release is available, use the manual development connection above. A missing archive produces an explicit error in Settings. No fallback to an arbitrary latest release or unverified download is used. Connecting does not automatically upgrade a running host. When an SSH host lacks Explorer or Changes, Settings → Connections offers **Update Host**. This downloads and verifies the matching package, restarts the host service, and reconnects using the existing device credential. The restart interrupts active agent turns; sessions and history remain on the host. URL connections must be updated on the host manually.

## Scope of this first version

Supported: persistent remote text conversations with all ten local provider adapters, follow-up turns, approvals, questions where the provider offers them, cancellation, per-device revocation, reconnect, remote file browsing and text editing, Git status, file diffs, and history, staging and commits, branch selection and creation, worktree selection and creation, and a tracked Git diff against HEAD. OpenCode's server and event stream stay on the host's loopback interface. The optional `cursor-agent` enrichment from its native session database is not available on the headless host; basic transcript and subagent events still work. The desktop polls the host and downloads only transcript blocks that changed since its last update (every 0.75 s while a session runs, 3 s otherwise). The desktop rejects any single host response over 16 MiB. A sync above 4 MiB, such as reopening a very long transcript or one very large tool output, is sent as a series of bounded pieces of one consistent revision. Transcript size is therefore not limited by the response cap. The host writes streamed output in 120 ms batches and keeps a bounded event journal.

Remote history appears in the Sessions sidebar of each project on a machine. Host snapshots also populate the app's normal session state while the tab is open; they are not written to the local session store. Remote `/compact` uses the provider's context compaction, and `/plan` selects the host provider's plan mode. Queued follow-ups and editing the last message still need host commands. Other local slash commands and skill expansion are not yet available remotely. Worktree deletion, terminals, generated image output, named provider accounts, `/operator`, automations, orchestration, LAN discovery, and account-based tunnels are not implemented yet. Other remote prompts are sent directly to the provider.

The headless host runs the reused TypeScript adapters with a Node process backend. It proves the execution boundary without introducing the planned Rust daemon/worker IPC yet. Node is included in host release archives, separately from the desktop application.

## Verify

```sh
npm run host:build
npm run test:host
npm run links:check
```

Host tests use fake provider executables and temporary loopback servers. They do not contact paid models. They cover the Codex and Claude transports, Pi/OMP RPC, ACP providers, OpenCode HTTP and event streaming, cross-client reattachment, duplicate sends, approval races, interruption recovery, device revocation, path checks, and detached host lifecycle.

For the real OpenSSH transport and native askpass smoke test on Linux/macOS, build with `npm run host:package` and `cargo build --bin natsu`, then run `python3 scripts/test-remote-ssh.py`. It uses a disposable loopback sshd, temporary keys and known-hosts file, and an isolated packaged host. It leaves personal SSH configuration, provider credentials, and OS services untouched.

Host CI runs on Windows, macOS, and Linux. Windows-specific tests cover ACL inheritance, Task Scheduler definitions, bootstrap parsing/installation, and provider child-process cleanup. They use temporary data and mocked task registration so normal test runs do not install or replace a real user's background task. Full SSH-to-Task-Scheduler setup must also be validated on a signed-in Windows host before a supported release.
