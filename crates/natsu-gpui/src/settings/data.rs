//! Settings discovery runs on a worker; rendering never probes CLIs or Git.
use natsu_core::{
    git,
    provider::{self, Kind},
};
use std::path::{Path, PathBuf};
#[derive(Clone, Debug)]
pub(super) struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub scope: String,
    pub provider: String,
}
#[derive(Clone, Debug)]
pub(super) struct McpServer {
    pub name: String,
    pub provider: String,
    pub scope: String,
    pub path: PathBuf,
    pub transport: String,
    pub status: String,
}
#[derive(Default)]
pub(super) struct Discovery {
    pub binaries: Vec<(Kind, Option<PathBuf>)>,
    pub skills: Vec<Skill>,
    pub mcp: Vec<McpServer>,
    pub mcp_error: Option<String>,
    pub worktrees: ResultTrees,
}
#[derive(Clone, Debug)]
pub(super) struct Tree {
    pub tree: git::Worktree,
    pub locked: bool,
    pub dirty: Option<bool>,
    pub unpushed: usize,
}
#[derive(Default)]
pub(super) struct ResultTrees {
    pub trees: Vec<Tree>,
    pub branches: Vec<git::Branch>,
    pub default_root: PathBuf,
    pub main: String,
    pub not_git_repo: bool,
    pub error: Option<String>,
    pub hook_info: Option<natsu_core::worktree_hooks::WorktreeHookInspection>,
}

fn is_not_git_repo_error(error: &str) -> bool {
    error.contains("not a git repository (or any")
}
pub(super) fn discover(cwd: &str) -> Discovery {
    // Taken before resolving, so a provider invalidated, retried or rescanned
    // meanwhile keeps its newer answer.
    let token = provider::availability_token();
    let mut data = Discovery {
        binaries: Kind::ALL
            .into_iter()
            .map(|k| (k, provider::resolve(k)))
            .collect(),
        ..Default::default()
    };
    // Settings just resolved every provider: share the answers with the
    // model pickers so their next open needs no scan. Collected first, so no
    // resolve runs under the availability lock.
    let installed: Vec<(Kind, bool)> = data
        .binaries
        .iter()
        .map(|(kind, binary)| (*kind, binary.is_some()))
        .collect();
    provider::record_availability_since(token, installed);
    data.skills = natsu_core::skills::list_skills(cwd.into(), None)
        .unwrap_or_default()
        .into_iter()
        .map(|s| {
            let path = PathBuf::from(s.path);

            Skill {
                name: s.name,
                description: s.description,
                path,
                scope: s.scope,
                provider: s.source,
            }
        })
        .collect();
    match natsu_core::mcp::mcp_discover(cwd.into()) {
        Ok(servers) => {
            data.mcp = servers
                .into_iter()
                .map(|s| McpServer {
                    name: s.name,
                    provider: s.provider,
                    scope: s.scope,
                    path: s.config_path.into(),
                    transport: s.transport,
                    status: if s.enabled { "Configured" } else { "Disabled" }.into(),
                })
                .collect()
        }
        Err(e) => data.mcp_error = Some(e),
    }
    if !cwd.is_empty() {
        match git::snapshot(Path::new(cwd)) {
            Ok(s) => {
                if let Some(main) = s.worktrees.first() {
                    data.worktrees.main = main.path.clone();
                    data.worktrees.default_root =
                        natsu_core::worktree_management::default_root(Path::new(&main.path));
                    data.worktrees.hook_info = Some(natsu_core::worktree_hooks::inspect_repo(
                        Path::new(&main.path),
                    ));
                }
                data.worktrees.branches = s.branches;
                data.worktrees.trees = s
                    .worktrees
                    .into_iter()
                    .filter(|t| !t.main)
                    .map(|tree| {
                        let status = natsu_core::worktree_management::status(Path::new(cwd), &tree);
                        Tree {
                            tree,
                            locked: status.0,
                            dirty: status.1,
                            unpushed: status.2,
                        }
                    })
                    .collect();
            }
            Err(e) if is_not_git_repo_error(&e) => {
                data.worktrees.not_git_repo = true;
            }
            Err(e) => data.worktrees.error = Some(e),
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "natsu-settings-data-{name}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn discover_marks_plain_folder_as_not_git_repo_and_recovers_after_git_init() {
        let dir = TempDir::new("plain");
        let cwd = dir.path().to_string_lossy().into_owned();

        let plain = discover(&cwd);
        assert!(plain.worktrees.not_git_repo);
        assert!(plain.worktrees.error.is_none());
        assert!(plain.worktrees.main.is_empty());

        let status = Command::new("git")
            .arg("init")
            .current_dir(dir.path())
            .status()
            .expect("run git init");
        assert!(status.success());

        let initialized = discover(&cwd);
        assert!(!initialized.worktrees.not_git_repo);
        assert!(initialized.worktrees.error.is_none());
        assert!(!initialized.worktrees.main.is_empty());
    }

    #[test]
    fn discover_preserves_real_git_error_for_corrupted_dot_git_file() {
        let dir = TempDir::new("corrupt");
        std::fs::write(dir.path().join(".git"), "not a valid gitdir pointer\n").unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();

        let result = discover(&cwd);
        assert!(!result.worktrees.not_git_repo);
        assert!(result.worktrees.error.is_some());
    }
}
