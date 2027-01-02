use super::*;

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// A repository in a folder of its own, so its `-worktrees` folder goes too.
fn repo_named(name: &str) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(name);
    std::fs::create_dir(&root).unwrap();
    let repo = Repo { _dir: dir, root };
    repo.git(&["init", "-b", "main"]);
    repo.git(&["config", "user.email", "hooks@example.invalid"]);
    repo.git(&["config", "user.name", "Hooks Test"]);
    repo.write(
        ".gitignore",
        ".env*\nnode_modules/\nsecrets/\nignored.txt\n",
    );
    repo.write("README.md", "hello\n");
    repo.git(&["add", "."]);
    repo.git(&["-c", "commit.gpgsign=false", "commit", "-m", "init"]);
    repo
}

fn repo() -> Repo {
    repo_named("project")
}

impl Repo {
    fn git(&self, args: &[&str]) -> String {
        crate::git::git(&self.root, args).unwrap()
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn config(&self, value: serde_json::Value) {
        self.write(CONFIG_RELATIVE_PATH, &value.to_string());
    }
    fn plan(&self) -> Plan {
        load_plan(&self.root).unwrap()
    }
    fn approve(&self) {
        let key = canonical_repo_key(&self.root);
        set_trusted(&key, self.plan().approval());
        assert_eq!(self.trust(), TrustStatus::Trusted);
    }
    fn trust(&self) -> TrustStatus {
        inspect_repo(&self.root).trust_status
    }
    fn worktree(&self, branch: &str) -> PathBuf {
        PathBuf::from(
            crate::git::create_named_worktree(&self.root, branch)
                .unwrap()
                .path,
        )
    }
    fn remove(&self, tree: &Path) {
        crate::worktree_management::remove(&self.root, tree).unwrap();
        assert!(!tree.exists());
    }
}

/// A folder link that needs no privilege on Windows.
fn link_folder(target: &Path, link: &Path) {
    #[cfg(windows)]
    junction(target, link).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn paths_stay_in_the_repository_and_out_of_gits_folder() {
    for (raw, clean) in [
        (".env", ".env"),
        ("apps/web/.env.local", "apps/web/.env.local"),
        (".\\node_modules", "node_modules"),
        ("a//b/./c/", "a/b/c"),
    ] {
        assert_eq!(relative_path(raw).as_deref(), Some(clean));
    }
    for raw in [
        "",
        "  ",
        ".",
        "../outside",
        "a/../../outside",
        "/etc/passwd",
        "\\\\server\\share",
        ".git",
        ".GIT/config",
        "vendor/lib/.git/config",
        ".git./config",
        "git~1/config",
        "foo\0bar",
    ] {
        assert_eq!(relative_path(raw), None, "{raw:?}");
    }
    #[cfg(windows)]
    for raw in [
        "C:\\Windows",
        "C:relative",
        ".git::$INDEX_ALLOCATION/config",
    ] {
        assert_eq!(relative_path(raw), None, "{raw:?}");
    }
}

#[test]
fn include_patterns_select_the_same_files_as_git() {
    let repo = repo();
    std::fs::remove_file(repo.root.join(".gitignore")).unwrap();
    for file in [
        ".env",
        ".env.local",
        "a.txt",
        "config/.env",
        "config/secrets.json",
        "config/deep/er/secrets.json",
        "config/deep/er/.env.test",
        "vendor/config.json",
        "vendor/x/config.json",
        "vendor/x/y/config.json",
        "keys/a1.pem",
        "keys/b2.pem",
        "keys/z-.pem",
        "keys/keep.pem",
        "keys/]x.pem",
        "name with space.txt",
        "tail ",
        "#hash",
        "!bang",
        "file+(1).txt",
    ] {
        // Windows drops a trailing space from a file name.
        if !(cfg!(windows) && file.ends_with(' ')) {
            repo.write(file, "x");
        }
    }
    // Unset on Linux, where asking for it is an error.
    let ignore_case = crate::git::git(&repo.root, &["config", "--type=bool", "core.ignorecase"])
        .is_ok_and(|value| value.trim() == "true");
    for patterns in [
        ".env",
        ".env*",
        "/.env",
        "/config/.env",
        "config/.env*",
        "config/",
        "config",
        "/config/*",
        "config/**",
        "config/**/secrets.json",
        "**/secrets.json",
        "**/deep/**",
        "vendor/*/config.json",
        "vendor/**/config.json",
        "*.json\n!vendor/x/config.json",
        "vendor/\n!vendor/x/config.json",
        "keys/*.pem\n!keys/keep.pem",
        "keys/[ab][0-9].pem",
        "keys/[!ab]*.pem",
        "keys/[^a]*",
        "keys/[]]x.pem",
        "keys/[a-z]-.pem",
        "keys/[[:alpha:]]?.pem",
        "KEYS/*.PEM",
        "name with space.txt   ",
        "\\#hash",
        "\\!bang",
        "#hash\n\n   \na.txt",
        "file+(1).txt",
        "file+(?).*",
        "*",
        "*/",
        "**",
        "deep/",
        "a.txt/",
        "keys/[a",
    ] {
        let list = repo.root.join("../patterns");
        std::fs::write(&list, patterns).unwrap();
        let from = format!("--exclude-from={}", list.display());
        let mut git: Vec<String> = repo
            .git(&["ls-files", "-z", "--others", "--ignored", &from])
            .split('\0')
            .filter(|f| !f.is_empty())
            .map(str::to_owned)
            .collect();
        git.sort();
        let parsed: Vec<Pattern> = patterns
            .lines()
            .filter_map(|line| Pattern::parse(line, ignore_case)?.ok())
            .collect();
        let mut ours: Vec<String> = repo
            .git(&["ls-files", "-z", "--others"])
            .split('\0')
            .filter(|f| !f.is_empty() && selects(&parsed, f, false))
            .map(str::to_owned)
            .collect();
        ours.sort();
        assert_eq!(ours, git, "{patterns:?}");
    }
}

#[test]
fn an_include_file_copies_only_ignored_files_and_does_not_search_ignored_folders() {
    let repo = repo();
    for file in [
        ".env",
        ".env.local",
        "config/.env",
        "secrets/api/key.json",
        "secrets/readme.txt",
        "node_modules/pkg/.env",
        "node_modules/pkg/index.js",
        "notes.txt",
    ] {
        repo.write(file, "x");
    }
    repo.write(
        INCLUDE_RELATIVE_PATH,
        "# local settings\r\n.env*\r\n/config/.env\r\nsecrets/**/*.json\r\n!.env.local\r\nREADME.md\r\nnotes.txt\r\n",
    );
    let plan = repo.plan();
    assert!(plan.has_worktree_include && !plan.has_json_config);
    assert_eq!(plan.problems, vec![]);
    // README.md is tracked and notes.txt is not ignored; the .env of a package
    // is not the project's.
    assert_eq!(plan.copies, [".env", "config/.env", "secrets/api/key.json"]);

    repo.approve();
    let tree = repo.worktree("include");
    for file in &plan.copies {
        assert!(tree.join(file).is_file(), "{file}");
    }
    assert!(!tree.join(".env.local").exists());
    repo.remove(&tree);
}

#[test]
fn nothing_happens_without_approval_and_every_change_needs_a_new_one() {
    let repo = repo();
    repo.write(".env", "SECRET=1\n");
    repo.write("local/a.txt", "a");
    repo.write("node_modules/pkg/index.js", "ok");
    let config = |setup: &str| {
        serde_json::json!({
            "copyPaths": [".env", "local"], "linkPaths": ["node_modules"], "setup": [setup]
        })
    };
    repo.config(config("echo ran > setup-ran.txt"));
    assert_eq!(repo.trust(), TrustStatus::Untrusted);

    // The three ways a worktree is made: a new chat, by name, for an agent.
    let trees = [
        crate::git::create_worktree(&repo.root, "HEAD", 1).unwrap(),
        repo.worktree("named"),
        PathBuf::from(
            crate::git::create_seeded_worktree(&repo.root, "natsu/seeded")
                .unwrap()
                .path,
        ),
    ];
    for tree in &trees {
        assert!(tree.join("README.md").is_file());
        for path in [".env", "node_modules", "setup-ran.txt"] {
            assert!(!tree.join(path).exists(), "{path} in {}", tree.display());
        }
        assert_eq!(attention(tree), Some(Attention::NeedsApproval));
    }
    assert!(latest_status(&repo.root).unwrap().skipped);
    dismiss_attention(&trees[0]);
    assert_eq!(attention(&trees[0]), None);

    // The list names single files, also inside a folder.
    assert_eq!(repo.plan().copies, [".env", "local/a.txt"]);
    assert_eq!(repo.plan().links, ["node_modules"]);
    repo.approve();
    let approved = repo.worktree("approved");
    assert!(approved.join("setup-ran.txt").is_file());
    assert!(approved.join("local/a.txt").is_file());
    assert!(is_link_or_junction(&approved.join("node_modules")));
    assert_eq!(attention(&approved), None);

    // Another content of the same file is not a new list.
    repo.write(".env", "SECRET=2\n");
    assert_eq!(repo.trust(), TrustStatus::Trusted);
    repo.write("local/b.txt", "b");
    assert_eq!(repo.trust(), TrustStatus::Modified);
    let modified = repo.worktree("modified");
    assert!(!modified.join(".env").exists());
    assert_eq!(attention(&modified), Some(Attention::NeedsApproval));
    repo.approve();
    repo.config(config("echo other > setup-ran.txt"));
    assert_eq!(repo.trust(), TrustStatus::Modified);
    repo.approve();
    revoke_trust(&canonical_repo_key(&repo.root));
    assert_eq!(repo.trust(), TrustStatus::Untrusted);
}

#[test]
fn a_bad_entry_or_an_unreadable_file_never_blocks_new_worktrees() {
    let repo = repo();
    repo.write(".env", "x");
    repo.config(serde_json::json!({"copyPaths": ["../outside", ".env", ".git/config", "missing"]}));
    let plan = repo.plan();
    assert_eq!(plan.copies, [".env"]);
    let left_out: Vec<_> = plan.problems.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(left_out, ["../outside", ".git/config"]);
    repo.approve();
    let tree = repo.worktree("partly");
    assert!(tree.join(".env").is_file());

    repo.write(CONFIG_RELATIVE_PATH, "{ not json");
    assert!(inspect_repo(&repo.root).config_error.is_some());
    let tree = repo.worktree("unreadable");
    assert!(tree.join("README.md").is_file());
    assert_eq!(attention(&tree), Some(Attention::Incomplete));
}

#[test]
fn too_many_files_are_refused_as_a_whole() {
    let repo = repo();
    for index in 0..=MAX_COPIES {
        repo.write(&format!("secrets/{index}"), "");
    }
    repo.write(".env", "x");
    repo.config(serde_json::json!({"copyPaths": [".env", "secrets"]}));
    let plan = repo.plan();
    assert_eq!(plan.copies, Vec::<String>::new());
    assert_eq!(plan.problems, [Problem::new("secrets", Reason::TooMany)]);
}

/// `&` ends a command in cmd.exe; the rest of the folder name used to run.
#[test]
fn a_link_is_made_without_a_shell() {
    let repo = repo_named("R&D & mkdir pwned & rem");
    repo.write("node_modules/pkg/index.js", "ok");
    repo.write("50% off & more/x.txt", "x");
    repo.config(serde_json::json!({"linkPaths": ["node_modules", "50% off & more"]}));
    repo.approve();
    let here = std::env::current_dir().unwrap();
    let tree = repo.worktree("linked");
    assert_eq!(
        latest_status(&repo.root).unwrap().linked,
        ["50% off & more", "node_modules"]
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("node_modules/pkg/index.js")).unwrap(),
        "ok"
    );
    assert!(tree.join("50% off & more/x.txt").is_file());
    for folder in [here.as_path(), &repo.root, &tree, repo._dir.path()] {
        assert!(!folder.join("pwned").exists());
    }
    repo.remove(&tree);
    assert!(repo.root.join("node_modules/pkg/index.js").is_file());
    assert!(repo.root.join("50% off & more/x.txt").is_file());
}

#[test]
fn copying_never_follows_a_link_at_any_level() {
    let repo = repo();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("private.txt"), "private").unwrap();
    repo.write("local/deep/a.txt", "from the repository");
    link_folder(outside.path(), &repo.root.join("local/away"));
    repo.config(serde_json::json!({"copyPaths": ["local", "local/away/private.txt"]}));
    let plan = repo.plan();
    // Not out of the repository through its own link...
    assert_eq!(plan.copies, ["local/deep/a.txt"]);
    assert_eq!(
        plan.problems,
        [
            Problem::new("local/away", Reason::ThroughLink),
            Problem::new("local/away/private.txt", Reason::ThroughLink)
        ]
    );
    // ...and not out of the worktree through one the branch brings along.
    let tree = tempfile::tempdir().unwrap();
    std::fs::create_dir(tree.path().join("local")).unwrap();
    link_folder(outside.path(), &tree.path().join("local/deep"));
    assert_eq!(
        copy_file(&repo.root, tree.path(), "local/deep/a.txt"),
        Err(Reason::ThroughLink)
    );
    assert!(!outside.path().join("a.txt").exists());
    assert_eq!(
        link_path(&repo.root, tree.path(), "local/deep/a.txt"),
        Err(Reason::ThroughLink)
    );
}

#[test]
fn nothing_is_copied_below_a_link_into_the_main_checkout() {
    let repo = repo();
    repo.write("node_modules/pkg/index.js", "ok");
    repo.config(
        serde_json::json!({"copyPaths": ["node_modules/pkg"], "linkPaths": ["node_modules"]}),
    );
    assert_eq!(repo.plan().copies, Vec::<String>::new());
}

#[test]
fn a_failed_setup_command_takes_the_worktree_back_but_not_what_it_links() {
    let repo = repo();
    repo.write("node_modules/pkg/index.js", "ok");
    repo.config(serde_json::json!({"linkPaths": ["node_modules"], "setup": ["exit 3"]}));
    repo.approve();
    let error = crate::git::create_named_worktree(&repo.root, "fails").unwrap_err();
    assert!(error.contains("exited with code 3"), "{error}");
    assert_eq!(crate::git::worktrees(&repo.root).unwrap().len(), 1);
    assert_eq!(repo.git(&["branch", "--list", "fails"]), "");
    assert!(repo.root.join("node_modules/pkg/index.js").is_file());
}

#[test]
fn a_failed_cleanup_is_reported_and_does_not_block_the_removal() {
    let repo = repo();
    repo.write("apps/web/node_modules/pkg/index.js", "ok");
    let marker = repo._dir.path().join("cleaned.txt");
    let config = |cleanup: &str| serde_json::json!({"linkPaths": ["apps/web/node_modules"], "cleanup": [cleanup]});
    repo.config(config(&format!("echo done> \"{}\"", marker.display())));
    // Not approved: not run.
    let tree = repo.worktree("one");
    run_cleanup(&repo.root, &tree, Some("one")).unwrap();
    assert!(!marker.exists());
    repo.approve();
    // Another file list later does not take back the approved command.
    repo.write(".env", "x");
    repo.write(INCLUDE_RELATIVE_PATH, ".env\n");
    assert_eq!(repo.trust(), TrustStatus::Modified);
    run_cleanup(&repo.root, &tree, Some("one")).unwrap();
    assert!(marker.is_file());
    repo.remove(&tree);

    repo.config(config("exit 5"));
    repo.approve();
    let tree = repo.worktree("two");
    assert!(is_link_or_junction(&tree.join("apps/web/node_modules")));
    let error = run_cleanup(&repo.root, &tree, Some("two")).unwrap_err();
    assert!(error.contains("cleanup command `exit 5`"), "{error}");
    assert!(tree.join("README.md").is_file(), "nothing is deleted yet");
    // The link is known from when it was made, not from today's list.
    std::fs::remove_file(repo.root.join(CONFIG_RELATIVE_PATH)).unwrap();
    repo.remove(&tree);
    assert!(repo
        .root
        .join("apps/web/node_modules/pkg/index.js")
        .is_file());
}

#[test]
fn an_agents_worktree_gets_only_ignored_files_from_the_main_checkout() {
    let repo = repo();
    repo.write(".env", "LOCAL=1\n");
    repo.write("README.md", "changed\n");
    repo.config(serde_json::json!({
        "copyPaths": [".env", "README.md"], "setup": ["echo ok> ignored.txt"], "waitForSetup": false
    }));
    repo.approve();
    let lead = repo.worktree("lead");
    std::fs::write(lead.join("README.md"), "the lead's\n").unwrap();
    // The approval is the repository's, also when the lead has a worktree.
    let tree = crate::git::create_seeded_worktree(&lead, "natsu/member").unwrap();
    let tree = Path::new(&tree.path);
    assert_eq!(
        std::fs::read_to_string(tree.join(".env")).unwrap(),
        "LOCAL=1\n"
    );
    assert_eq!(
        std::fs::read_to_string(tree.join("README.md")).unwrap(),
        "the lead's\n"
    );
    assert!(tree.join("ignored.txt").is_file(), "setup finished first");
    assert_eq!(latest_status(&repo.root).unwrap().copied, [".env"]);
}

#[test]
fn a_hanging_command_is_stopped() {
    let repo = repo();
    let script = if cfg!(windows) {
        "ping -n 30 127.0.0.1 >nul"
    } else {
        "sleep 30"
    };
    let out = run_single_hook_command(
        script,
        &repo.root,
        &repo.root,
        Some("main"),
        Duration::from_millis(250),
        &crate::project_env::ResolvedProjectEnv::default(),
    )
    .unwrap();
    assert!(out.timed_out && !out.success);
}

#[test]
fn hook_command_receives_project_env_and_redacts_secrets_on_failure() {
    let repo = repo();
    let secret = "sk-proj-worktreeHookSecretValue987654";
    let mut resolved = crate::project_env::ResolvedProjectEnv::default();
    resolved
        .env
        .insert("MY_PROJECT_VAR".into(), "hello-natsu".into());
    resolved.env.insert("MY_SECRET_KEY".into(), secret.into());
    // Reserved key must be ignored even if present in map.
    resolved
        .env
        .insert("NATSU_WORKTREE_PATH".into(), "/forbidden/override".into());
    resolved.secret_values.push(secret.into());

    let script = if cfg!(windows) {
        "echo var=%MY_PROJECT_VAR% wt=%NATSU_WORKTREE_PATH% & echo leaked=%MY_SECRET_KEY% 1>&2 & exit /b 1"
    } else {
        "echo \"var=$MY_PROJECT_VAR wt=$NATSU_WORKTREE_PATH\"; echo \"leaked=$MY_SECRET_KEY\" >&2; exit 1"
    };

    let out = run_single_hook_command(
        script,
        &repo.root,
        &repo.root,
        Some("feat/env"),
        Duration::from_secs(5),
        &resolved,
    )
    .unwrap();
    assert!(!out.success);
    assert!(out.stdout.contains("var=hello-natsu"));
    assert!(!out.stdout.contains("/forbidden/override"));
    assert!(out.stderr.contains("leaked=[REDACTED]"));
    assert!(!out.stderr.contains(secret));
    let formatted = format_hook_failure(Phase::Setup, &out);
    assert!(formatted.contains("[REDACTED]"));
    assert!(!formatted.contains(secret));
}

#[test]
fn windows_cmd_script_wraps_quotes_without_backslash_escaping() {
    let script = r#"echo cleanup-ok > "C:\Users\RUNNER~1\AppData\Local\Temp\cleaned.txt""#;
    assert_eq!(format_windows_cmd_script(script), format!("\"{script}\""));
}
