# Live Swarm test

Runs one Natsu Swarm end to end with the production `SwarmEngine` and real CLI members. The lead is scripted: when the verifier tells it PASS, it merges both authors and finishes. The scenario is two authors and one read-only verifier, which watches both, implementing `SPEC.md` from [fixture.ts](fixture.ts). Member worktrees are seeded from the lead's working state, as in the app.

```powershell
$env:NATSU_SWARM_LIVE_DIR = "E:/natsu-swarm-live/run"
$env:NATSU_SWARM_PLAN = "codex"   # all members on Codex; "mixed" (default) puts the parser on Claude
$env:NATSU_SWARM_ISOLATION = "shared"   # optional: a folder without Git; writers share it and nothing is merged
npx vitest run -c scripts/swarm-live/vitest.config.ts
```

- Codex members run `codex exec` with the model in `NATSU_SWARM_CODEX_MODEL` (default `gpt-6.2-sol`). The CLI must be installed and logged in.
- Claude members run `claude -p` with `claude-haiku-5-5`, resuming their own session each turn, in `acceptEdits` mode with `node`, `git status`, `git diff` and `ls` allowed. The CLI authenticates with `CLAUDE_CODE_OAUTH_TOKEN`; when the shell running the test lacks it (as in a shell started by an agent session), the script reads it from the Windows user environment and passes it only to the Claude child process, never logging or saving it.
- Everything lands in the run directory: `events.jsonl` (turns, board posts, lead wakes, merges, scope violations), `turns/` (every prompt and reply), `board.md` (the board file members read) and `summary.json` (posts, member turns, `node --test`, and hidden acceptance checks the members never saw).

Each run costs real model usage and takes tens of minutes. It never runs as part of `npm run check`.
