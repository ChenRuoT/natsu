use super::*;
use crate::control::client::send_to;
use crate::control::{ENDPOINT_ENV, TOKEN_ENV};

#[test]
fn a_lead_request_round_trips_with_its_grant_and_nothing_else_gets_in() {
    let (host, requests) = ControlHost::start().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = folder.path().to_string_lossy().into_owned();
    let cli = host.enable("lead", &cwd, RunKind::Swarm, false).unwrap();
    assert!(!cli.is_empty());
    assert!(host.enabled("lead"));
    let environment = host.environment("lead");
    assert_eq!(environment[ENDPOINT_ENV], host.endpoint());
    let token = environment[TOKEN_ENV].clone();
    assert!(host.environment("other").is_empty());

    let receiver = requests.clone();
    let app = std::thread::spawn(move || {
        let requests = receiver;
        let request = requests.recv_blocking().unwrap();
        assert_eq!(
            (
                request.namespace.as_str(),
                request.session_id.as_str(),
                request.request_id.as_str(),
                request.action.as_str()
            ),
            ("swarm", "lead", "r1", "board")
        );
        assert_eq!(request.input, json!({"after": 0}));
        request.respond(Ok(json!({"status": "active"})));
        // The second request is dropped unanswered.
        drop(requests.recv_blocking().unwrap());
    });
    let answer = send_to(
        host.endpoint(),
        &token,
        "swarm",
        "board",
        &json!({"after": 0}),
        "r1",
    )
    .unwrap();
    assert_eq!(answer, json!({"ok": true, "result": {"status": "active"}}));
    let dropped = send_to(host.endpoint(), &token, "swarm", "post", &json!({}), "r2").unwrap();
    assert_eq!(dropped["ok"], false);
    assert!(dropped["error"]
        .as_str()
        .unwrap()
        .contains("Retry with the same request ID"));
    app.join().unwrap();

    let refused = send_to(host.endpoint(), "wrong", "swarm", "board", &json!({}), "r3").unwrap();
    assert_eq!(refused["error"], "Connection revoked or unauthorized");
    let refused = send_to(host.endpoint(), &token, "app", "board", &json!({}), "r4").unwrap();
    assert_eq!(refused["error"], "Unknown control namespace");
    let refused = send_to(host.endpoint(), &token, "swarm", "board", &json!([]), "r5").unwrap();
    assert_eq!(refused["error"], "Invalid input or request ID");

    host.disable("lead");
    assert!(!host.enabled("lead"));
    let revoked = send_to(host.endpoint(), &token, "swarm", "board", &json!({}), "r6").unwrap();
    assert_eq!(revoked["error"], "Connection revoked or unauthorized");

    // Without anyone to answer, a granted request fails at once.
    host.enable("lead", &cwd, RunKind::Swarm, false).unwrap();
    let token = host.environment("lead")[TOKEN_ENV].clone();
    drop(requests);
    let closed = send_to(host.endpoint(), &token, "swarm", "board", &json!({}), "r7").unwrap();
    assert_eq!(closed["error"], "Natsu executor is unavailable");
}

#[test]
fn oversized_requests_are_refused() {
    let (host, _requests) = ControlHost::start().unwrap();
    let mut stream = TcpStream::connect(host.endpoint()).unwrap();
    let big = "x".repeat(MAX_REQUEST + 10);
    let _ = writeln!(stream, "{big}");
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    assert!(line.contains("Request exceeds 256 KiB"), "{line}");
}

#[test]
fn members_get_private_scratch_and_matching_temp_environment() {
    let (host, _requests) = ControlHost::start().unwrap();
    let lead = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    host.enable(
        "lead",
        &lead.path().to_string_lossy(),
        RunKind::Swarm,
        false,
    )
    .unwrap();
    let scratch = host
        .attach_worker("lead", "member", Some(&worktree.path().to_string_lossy()))
        .unwrap();
    assert!(Path::new(&scratch).is_dir());
    // Attaching again keeps the same directory.
    assert_eq!(
        host.attach_worker("lead", "member", Some(&worktree.path().to_string_lossy()))
            .unwrap(),
        scratch
    );
    let other = host.attach_worker("lead", "reader", None).unwrap();
    assert_ne!(other, scratch);
    let environment = host.environment("member");
    for key in ["TMP", "TEMP", "TMPDIR"] {
        assert_eq!(environment[key], scratch);
    }
    assert!(!environment.contains_key(ENDPOINT_ENV));
    // Another session cannot run in the member's worktree, even read-only.
    let error = host
        .authorize_turn("outsider", &worktree.path().to_string_lossy(), true)
        .unwrap_err();
    assert!(error.contains("active swarm member"), "{error}");
    host.authorize_turn("member", &worktree.path().to_string_lossy(), false)
        .unwrap();
    host.turn_finished("member");
    host.release_worker_checkout("lead", "member");
    host.authorize_turn("outsider", &worktree.path().to_string_lossy(), false)
        .unwrap();
    host.disable("lead");
    assert!(host.environment("member").is_empty());
    assert!(host.attach_worker("lead", "late", None).is_err());
}

#[test]
fn checkout_keys_drop_the_verbatim_prefix_and_fold_windows_case() {
    let key = comparison_path(Path::new(r"\\?\C:\Repo\Src"));
    if cfg!(windows) {
        assert_eq!(key, "c:/repo/src");
        assert_eq!(
            comparison_path(Path::new(r"\\?\UNC\host\share\x")),
            "//host/share/x"
        );
    } else {
        assert!(key.starts_with("//?/"));
    }
    if !cfg!(windows) {
        assert_eq!(
            comparison_path(Path::new("/home/User/Repo")),
            "/home/User/Repo"
        );
    }
    assert!(paths_overlap("/a/b", "/a/b/c") && paths_overlap("/a/b/c", "/a/b"));
    assert!(!paths_overlap("/a/b", "/a/bc"));
    assert!(paths_overlap("c:/", "c:/src") && paths_overlap("/src", "/"));
    if cfg!(windows) {
        assert_eq!(
            plain_path(Path::new(r"\\?\C:\Temp\natsu-worker-1")),
            Path::new(r"C:\Temp\natsu-worker-1")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\host\share\x")),
            Path::new(r"\\host\share\x")
        );
        let volume = r"\\?\Volume{0}\x";
        assert_eq!(plain_path(Path::new(volume)), Path::new(volume));
    } else {
        assert_eq!(plain_path(Path::new(r"\\?\x")), Path::new(r"\\?\x"));
    }
    assert!(!paths_overlap("c:/", "d:/src"));
}

#[test]
fn worktree_mode_lets_the_lead_checkout_work_while_merges_and_shared_leads_guard_it() {
    let mut inner = Inner::default();
    inner
        .enable(
            "lead",
            "/repo".into(),
            "/repo".into(),
            RunKind::Swarm,
            false,
            None,
        )
        .unwrap();
    // Worktree mode: independent writes in the lead checkout are allowed.
    inner
        .authorize_turn("outsider", "/repo".into(), false, false)
        .unwrap();
    // A merge refuses while an unrelated session writes there.
    let error = inner.begin_merge("/repo").unwrap_err();
    assert!(error.contains("outsider"), "{error}");
    inner.active.remove("outsider");
    inner.begin_merge("/repo").unwrap();
    assert!(inner.begin_merge("/repo").is_err());
    let error = inner
        .authorize_turn("outsider", "/repo/src".into(), false, false)
        .unwrap_err();
    assert!(
        error.contains("merge into this checkout is in progress"),
        "{error}"
    );
    inner
        .authorize_turn("planner", "/repo".into(), true, false)
        .unwrap();
    inner.merging.clear();

    // A second lead cannot take an overlapping checkout.
    let error = inner
        .enable(
            "other",
            "/repo/src".into(),
            "/repo/src".into(),
            RunKind::Orchestrator,
            false,
            None,
        )
        .unwrap_err();
    assert_eq!(
        error,
        "This checkout already has an active swarm in another session"
    );

    // Shared-folder mode blocks other writers but allows Plan turns and its members.
    let mut shared = Inner::default();
    shared
        .authorize_turn("busy", "/folder".into(), false, false)
        .unwrap();
    let error = shared
        .enable(
            "lead",
            "/folder".into(),
            "/folder".into(),
            RunKind::Swarm,
            true,
            None,
        )
        .unwrap_err();
    assert!(error.contains("Stop it before starting a swarm"), "{error}");
    shared.active.clear();
    shared
        .enable(
            "lead",
            "/folder".into(),
            "/folder".into(),
            RunKind::Swarm,
            true,
            Some("Refactor parser".into()),
        )
        .unwrap();
    let error = shared
        .authorize_turn("outsider", "/folder/a".into(), false, false)
        .unwrap_err();
    assert!(error.contains("controlled by an active swarm"), "{error}");
    assert!(error.contains("Refactor parser"), "{error}");
    assert!(error.contains("/folder"), "{error}");
    shared
        .authorize_turn("outsider", "/folder/a".into(), true, false)
        .unwrap();
    shared.attach_worker("lead", "member", None).unwrap();
    shared
        .authorize_turn("member", "/folder".into(), false, false)
        .unwrap();
    shared
        .authorize_turn("lead", "/folder".into(), false, false)
        .unwrap();
}

#[test]
fn ambient_turns_bypass_swarm_locks_and_do_not_block_swarm_operations() {
    let mut inner = Inner::default();
    // Active ambient turn in home directory must not block Swarm enable,
    // member worktree attachment, or merge in subdirectories under home.
    inner
        .authorize_turn("mono", "/home/user".into(), false, true)
        .unwrap();
    // Same-session re-entrancy guard still applies to ambient turns.
    assert!(inner
        .authorize_turn("mono", "/home/user".into(), false, true)
        .is_err());
    inner
        .enable(
            "lead",
            "/home/user/proj".into(),
            "/home/user/proj".into(),
            RunKind::Swarm,
            true,
            Some("Ship release".into()),
        )
        .unwrap();
    inner
        .attach_worker(
            "lead",
            "worker-1",
            Some((
                "/home/user/proj-worktrees/w1".into(),
                "/home/user/proj-worktrees/w1".into(),
            )),
        )
        .unwrap();
    inner.begin_merge("/home/user/proj").unwrap();

    // Another ambient turn in home succeeds even while exclusive_lead,
    // member worktree, and merge are all active underneath home.
    inner
        .authorize_turn("mono-habit", "/home/user".into(), false, true)
        .unwrap();

    // Ordinary project sessions (ambient = false) in same, parent, or child
    // directories are still strictly blocked and receive Swarm title + path.
    inner.merging.clear();
    for path in ["/home/user/proj", "/home/user", "/home/user/proj/sub"] {
        let err = inner
            .authorize_turn("ordinary", path.into(), false, false)
            .unwrap_err();
        assert!(err.contains("Ship release"), "path={path}, err={err}");
        assert!(err.contains("/home/user/proj"), "path={path}, err={err}");
    }
    let wt_err = inner
        .authorize_turn(
            "ordinary-wt",
            "/home/user/proj-worktrees/w1".into(),
            true,
            false,
        )
        .unwrap_err();
    assert!(wt_err.contains("Ship release"), "{wt_err}");
    assert!(wt_err.contains("/home/user/proj-worktrees/w1"), "{wt_err}");

    // protected_checkouts lists both the shared lead and the exclusive worker worktree.
    let protected = inner.protected_checkouts();
    assert_eq!(
        protected,
        vec![
            ProtectedCheckout {
                kind: RunKind::Swarm,
                label: Some("Ship release".into()),
                cwd: "/home/user/proj".into(),
                role: ProtectedCheckoutRole::SharedLead,
            },
            ProtectedCheckout {
                kind: RunKind::Swarm,
                label: Some("Ship release".into()),
                cwd: "/home/user/proj-worktrees/w1".into(),
                role: ProtectedCheckoutRole::WorkerWorktree,
            },
        ]
    );
}

#[test]
fn the_merge_guard_releases_on_drop() {
    let (host, _requests) = ControlHost::start().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let cwd = folder.path().to_string_lossy().into_owned();
    let guard = host.acquire_merge_lock(&cwd).unwrap();
    assert!(host.acquire_merge_lock(&cwd).is_err());
    drop(guard);
    host.acquire_merge_lock(&cwd).unwrap();
}
