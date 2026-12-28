# Setup for new worktrees

A new Git worktree has only the tracked files. A repository can ask Natsu to add the rest: local files such as `.env`, shared folders such as `node_modules`, and commands to run. It does so with one or both of these files at its root, read from the main working copy:

**`.worktreeinclude`** lists files to copy, in `.gitignore` syntax, as in [Claude Code](https://code.claude.com/docs/en/worktrees#copy-gitignored-files-into-worktrees). Only files that Git ignores are copied.

```gitignore
.env*
!.env.example
/config/secrets.json
```

**`.natsu/worktree.json`** can also link folders and run commands. Every field is optional.

```json
{
  "copyPaths": [".env.local"],
  "linkPaths": ["node_modules"],
  "setup": ["npm run prepare-worktree"],
  "waitForSetup": true,
  "cleanup": ["npm run drop-test-database"],
  "timeoutSecs": 120
}
```

- `copyPaths` and `linkPaths` are files or folders inside the repository, not patterns. A linked folder is shared: a change in the worktree is a change in the main working copy.
- `setup` runs in the new worktree, `cleanup` before Natsu deletes one. `waitForSetup: false` lets you start working while `setup` still runs. Each step stops after `timeoutSecs` (at most 600).

## Permission

Nothing is copied, linked or run before you allow it. **Create worktree** and **Settings > Worktrees** list every file, link and command. Natsu asks again when the list or a command changes. It cannot notice a change in a script that a command starts, so allow commands only in repositories you trust.

Without permission the worktree is created all the same, without the setup. Natsu does not interrupt you when it creates a worktree for a new chat: the chat then says that the setup was skipped and links to the settings.

Links on the way to a file are never followed, so nothing is read from or written to a place outside the repository and its worktree. When a cleanup command fails, nothing is deleted until you choose **Delete anyway**.

Worktrees on a remote host get no setup, because the host has nobody to ask.
