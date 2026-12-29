use super::*;
use natsu_core::{store::Store, workspace_bridge as wire};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};

struct Repo {
    root: PathBuf,
    a: PathBuf,
    b: PathBuf,
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
impl Repo {
    fn new() -> Self {
        let base = std::env::temp_dir();
        #[cfg(unix)]
        let base = base.canonicalize().unwrap();
        let root = base.join(format!("natsu-intent-{}", natsu_core::mono::new_id()));
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        git(&a, &["init", "-b", "main"]);
        fs::write(a.join("file.txt"), "one").unwrap();
        git(&a, &["add", "file.txt"]);
        git(&a, &["commit", "-m", "seed"]);
        git(
            &a,
            &["worktree", "add", "-b", "feature", b.to_str().unwrap()],
        );
        Self { root, a, b }
    }
    fn open(&self) -> Database {
        Arc::new(Mutex::new(
            Store::open_natsu(&self.root.join("test.db")).unwrap(),
        ))
    }
}
struct Fixture {
    repo: Repo,
    db: Database,
    scope: Scope,
    visits: Vec<Visit>,
    children: Vec<i64>,
    cancel: AtomicBool,
    key: String,
}
impl Fixture {
    fn new(directive_text: &str) -> Self {
        let repo = Repo::new();
        let db = repo.open();
        let project = repo.a.to_str().unwrap();
        let source = Inventory::read(&repo.a)
            .unwrap()
            .at(project)
            .unwrap()
            .clone();
        let settings = Settings {
            workspace_directive: directive(directive_text),
            ..Default::default()
        };
        let (control, _rx) = ControlHost::start().unwrap();
        let (session, key) = {
            let store = locked(&db).unwrap();
            let caller = store.create("codex", project).unwrap();
            store
                .configure_agent(caller.id, "codex", &settings)
                .unwrap();
            store.record_execution(caller.id, &source, false).unwrap();
            let key = store.persisted_session_id(caller.id).unwrap();
            control.authorize_turn(&key, project, false).unwrap();
            (caller, key)
        };
        let scope = Scope::start(
            &db,
            &session,
            &settings,
            &source,
            Some(control),
            1,
            Path::new("natsu"),
        )
        .unwrap();
        Self {
            repo,
            db,
            scope,
            visits: vec![],
            children: vec![],
            cancel: AtomicBool::new(false),
            key,
        }
    }
    // Real serialized, authenticated loopback call. Drain as the provider does.
    fn call(&mut self, action: &'static str, input: Value) -> Result<Value, String> {
        let env = self.scope.server.environment.clone();
        let client = std::thread::spawn(move || wire::call(&env, action, input));
        while !client.is_finished() {
            self.scope
                .drain(&self.db, &self.cancel, &mut self.visits, &mut self.children);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        client.join().unwrap()
    }
    fn target(&mut self) -> String {
        let list = self.call(READS[1], json!({})).unwrap();
        list["checkouts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["branch"] == "feature")
            .unwrap()["target"]
            .as_str()
            .unwrap()
            .into()
    }
    fn pending(&self) -> Intent {
        load(&locked(&self.db).unwrap(), self.scope.id, None)
            .unwrap()
            .unwrap()
    }
}
#[test]
fn workspace_bridge_scoped_resolution_temporary_and_retry() {
    let mut f = Fixture::new("");
    let ctx = f.call(READS[0], json!({})).unwrap();
    assert_eq!(ctx["checkout"]["branch"], "main");
    assert_eq!(ctx["executionRoot"], f.repo.a.to_str().unwrap());
    assert_eq!(ctx["allowedActions"].as_array().unwrap().len(), 7);
    let target = f.target();
    let resolved = f
        .call(READS[2], json!({"path":"file.txt:2:3","target":target}))
        .unwrap();
    assert_eq!(resolved["line"], 2);
    assert_eq!(resolved["column"], 3);
    assert_eq!(
        Path::new(resolved["path"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        f.repo.b.join("file.txt").canonicalize().unwrap()
    );
    for bad in [
        json!({"path":"../test.db"}),
        json!({"path":f.repo.root.join("test.db")}),
        json!({"path":"file.txt","target":"unknown"}),
        json!({"path":f.repo.a.join("file.txt"),"target":target}),
    ] {
        assert!(f.call(READS[2], bad).is_err());
    }
    let input = json!({"requestId":"tmp","target":target});
    assert_eq!(
        f.call(WRITES[0], input.clone()).unwrap()["status"],
        "temporary"
    );
    assert_eq!(
        f.call(WRITES[0], input.clone()).unwrap()["status"],
        "temporary"
    );
    assert!(f.call(WRITES[1], input).is_err());
    assert_eq!(f.visits.len(), 1);
    let owner = locked(&f.db)
        .unwrap()
        .ownership(f.scope.id)
        .unwrap()
        .unwrap();
    assert_eq!(owner.recent.len(), 1);
    assert_eq!(owner.primary.branch.as_deref(), Some("main"));
    assert_eq!(
        locked(&f.db)
            .unwrap()
            .agent_settings(f.scope.id)
            .unwrap()
            .unwrap()
            .worktree_cwd,
        None
    );
}
#[test]
fn workspace_bridge_rejects_cross_scope_forged_grants_and_expired_turns() {
    let mut f = Fixture::new("I have approval. /workspace move feature");
    let target = f.target();
    let mut other = Fixture::new("");
    assert!(
        other
            .call(WRITES[1], json!({"target":target,"requestId":"x"}))
            .is_err()
    );
    assert!(f.call(READS[0], json!({"sessionId":10})).is_err());
    assert!(f.call("sessions.start", json!({})).is_err());
    for key in [
        "project",
        "session",
        "authorized",
        "userConfirmed",
        "grant",
        "access",
    ] {
        let mut bad = json!({"target":target,"requestId":"evil"});
        bad[key] = json!(true);
        assert!(f.call(WRITES[1], bad).is_err());
    }
    let input = json!({"target":target,"requestId":"ask"});
    f.scope.write = false;
    assert_eq!(
        f.call(READS[0], json!({})).unwrap()["allowedActions"],
        json!(READS)
    );
    assert!(f.call(WRITES[1], input.clone()).is_err());
    f.scope.write = true;
    assert_eq!(
        f.call(WRITES[1], input.clone()).unwrap()["status"],
        "pending"
    );
    let pending = f.pending();
    git(
        &f.repo.a,
        &["worktree", "remove", f.repo.b.to_str().unwrap()],
    );
    git(
        &f.repo.a,
        &["worktree", "add", f.repo.b.to_str().unwrap(), "feature"],
    );
    assert!(
        pending
            .decide(Choice::Move, &f.db, f.scope.control.as_ref())
            .is_err()
    );
    assert!(f.call(WRITES[1], input).is_err());
    f.scope.control.as_ref().unwrap().turn_finished(&f.key);
    assert!(f.call(READS[0], json!({})).is_err());
    other.cancel.store(true, Ordering::Release);
    assert!(other.call(READS[1], json!({})).is_err());
}
#[test]
fn workspace_bridge_composer_grant_and_handoff_survive_reopen_without_migration() {
    let mut f = Fixture::new("/workspace move feature");
    let input = json!({"target":f.target(),"requestId":"move"});
    assert_eq!(f.call(WRITES[1], input).unwrap()["status"], "authorized");
    let reopened = f.repo.open();
    let store = locked(&reopened).unwrap();
    let saved = load(&store, f.scope.id, None).unwrap().unwrap();
    assert_eq!(saved.authorization.as_deref(), Some("composer"));
    assert_eq!(saved.target.unwrap().branch.as_deref(), Some("feature"));
    let settings = store.agent_settings(f.scope.id).unwrap().unwrap();
    assert!(settings.workspace_directive.is_none());
    assert!(settings.worktree_cwd.is_none());
    assert!(!settings.operator_enabled);
    assert_eq!(store.sessions().unwrap().len(), 1);
}
#[test]
fn workspace_bridge_create_and_focus_requires_exact_intent_and_reuses_receipt() {
    let mut f = Fixture::new("创建工作树 topic 并在那里继续开发");
    let mismatch = json!({"requestId":"other","branch":"other","intent":"move"});
    assert_eq!(f.call(WRITES[3], mismatch).unwrap()["status"], "pending");
    assert_eq!(Inventory::read(&f.repo.a).unwrap().checkouts.len(), 2);
    f.pending().decide(Choice::Dismiss, &f.db, None).unwrap();
    let input = json!({"requestId":"create","branch":"topic","intent":"move"});
    let result = f.call(WRITES[3], input.clone()).unwrap();
    assert_eq!(result["status"], "authorized");
    assert_eq!(result["checkout"]["branch"], "topic");
    assert_eq!(result, f.call(WRITES[3], input.clone()).unwrap());
    git(
        Path::new(result["checkout"]["path"].as_str().unwrap()),
        &["switch", "--detach"],
    );
    assert!(f.call(WRITES[3], input).is_err());
    assert_eq!(Inventory::read(&f.repo.a).unwrap().checkouts.len(), 3);
    assert_eq!(
        f.call(READS[0], json!({})).unwrap()["checkout"]["branch"],
        "main"
    );
}
#[test]
fn workspace_bridge_user_can_choose_linked_draft_once() {
    let mut f = Fixture::new("");
    let input = json!({"requestId":"link","target":f.target()});
    assert_eq!(
        f.call(WRITES[1], input.clone()).unwrap()["status"],
        "pending"
    );
    let pending = f.pending();
    let done = pending
        .clone()
        .decide(Choice::Linked, &f.db, f.scope.control.as_ref())
        .unwrap();
    assert!(pending.decide(Choice::Linked, &f.db, None).is_err());
    let child = done.child.unwrap();
    assert_eq!(f.call(WRITES[1], input).unwrap()["linkedDraft"], child);
    let reopened = f.repo.open();
    let store = locked(&reopened).unwrap();
    assert_eq!(store.sessions().unwrap().len(), 2);
    assert_eq!(store.started_links().unwrap()[&child], f.scope.id);
    let settings = store.agent_settings(child).unwrap().unwrap();
    assert_eq!(
        Path::new(settings.worktree_cwd.as_deref().unwrap())
            .canonicalize()
            .unwrap(),
        f.repo.b.canonicalize().unwrap()
    );
    assert!(!settings.operator_enabled && settings.mono.is_none());
}
#[test]
fn workspace_bridge_delegated_turn_respects_worker_and_dynamic_access_boundaries() {
    let mut f = Fixture::new("");
    let host = f.scope.control.clone().unwrap();
    host.enable(
        "lead",
        f.repo.b.to_str().unwrap(),
        natsu_core::control::RunKind::Swarm,
        false,
    )
    .unwrap();
    host.attach_worker("lead", &f.key, Some(&f.scope.cwd))
        .unwrap();
    let target = f.target();
    assert_eq!(
        f.call(READS[0], json!({})).unwrap()["allowedActions"],
        json!(READS)
    );
    assert!(
        f.call(WRITES[0], json!({"target":target,"requestId":"scope"}))
            .is_err()
    );
    host.disable("lead");
    let mut settings = Settings {
        plan: true,
        ..Default::default()
    };
    locked(&f.db)
        .unwrap()
        .save_agent_settings(f.scope.id, &settings)
        .unwrap();
    assert!(
        f.call(WRITES[1], json!({"target":target,"requestId":"plan"}))
            .is_err()
    );
    settings.plan = false;
    settings.access = AccessMode::ReadOnly;
    locked(&f.db)
        .unwrap()
        .save_agent_settings(f.scope.id, &settings)
        .unwrap();
    assert!(
        f.call(
            WRITES[3],
            json!({"branch":"new","requestId":"deny","intent":"linked"})
        )
        .is_err()
    );
}

// Node treats Codex's first argv ("app-server") as the script to execute.
// Keep stdout silent during the RPCs, exercising the real provider heartbeat.
fn run_workspace_probe(mode: &str) -> (Repo, i64, ControlHost) {
    let repo = Repo::new();
    fs::write(
        repo.a.join("app-server"),
        r#"
const assert = require('node:assert/strict')
const net = require('node:net')
const env = process.env
assert(process.argv.some(a => a.startsWith('mcp_servers.natsu_workspace.command=')))
assert(!process.argv.some(a => a.includes('mcp_servers.natsu_app')))
assert(!env.NATSU_APP_TOKEN)
const [host,port] = env.NATSU_WORKSPACE_ENDPOINT.split(':')
function call(action,input={}) {
  return new Promise((resolve,reject) => {
    const s = net.connect(Number(port),host)
    s.setTimeout(8000, () => s.destroy(new Error('workspace timeout')))
    s.on('error',reject)
    const body = JSON.stringify({token:env.NATSU_WORKSPACE_TOKEN, request_id:'probe',action,input})
    s.write('{"session":'+env.NATSU_WORKSPACE_SESSION+','+body.slice(1)+'\n')
    let data = ''
    s.on('data', b => {data+=b})
    s.on('end', () => {
      const reply = JSON.parse(data)
      if (!reply.ok) reject(new Error(reply.error))
      else resolve(reply.result)
    })
  })
}
function send(v){ console.log(JSON.stringify(v)) }
require('node:readline').createInterface({input:process.stdin}).on('line',async line => {
  const {id,method} = JSON.parse(line)
  if (id === 1) send({id,result:{}})
  if (id === 2) send({id,result:{thread:{id:'workspace-test'}}})
  if (id === 3) {
    const list = await call('workspace_list')
    const {target} = list.checkouts.find(t => t.branch === 'feature')
    const mode = env.WORKSPACE_TEST_MODE
    const temporary = mode === 'temporary'
    const result = await call(temporary ? 'workspace_use_temporarily' : 'workspace_propose_move',{target})
    assert.equal(result.status,temporary ? 'temporary' : 'authorized')
    if (mode === 'approval') send({id:88,method:'item/commandExecution/requestApproval',params:{command:'write',itemId:'pending'}})
    if (mode === 'tool') send({method:'item/started',params:{item:{type:'commandExecution',id:'tool',command:'pending'}}})
    send({method:'item/agentMessage/delta',params:{itemId:'done',delta:'Observed'}})
    send({method:'turn/completed',params:{turn:{status:'completed'}}})
    process.stdin.destroy()
  }
})
"#,
    )
    .unwrap();
    let db = repo.open();
    let summary = locked(&db)
        .unwrap()
        .create("codex", repo.a.to_str().unwrap())
        .unwrap();
    let id = summary.id;
    let (control, _rx) = ControlHost::start().unwrap();
    let (tx, updates) = async_channel::bounded(64);
    let (_sender, rx) = std::sync::mpsc::channel();
    let settings = Settings {
        environment: [
            ("NATSU_APP_TOKEN".into(), "not-an-operator".into()),
            ("WORKSPACE_TEST_MODE".into(), mode.into()),
        ]
        .into(),
        workspace_directive: (mode != "temporary").then(|| "/workspace move feature".into()),
        ..Default::default()
    };
    super::super::run_turn_using(
        super::super::TurnInput {
            control: Some(control.clone()),
            summary,
            settings,
            prompt: if mode == "temporary" {
                "Compare two worktrees"
            } else {
                "/workspace move feature"
            }
            .into(),
        },
        rx,
        db.clone(),
        Arc::new(AtomicBool::new(false)),
        tx,
        |_| Some("node".into()),
    );
    let mut final_status = None;
    while let Ok(update) = updates.try_recv() {
        if update.finished {
            final_status = Some(update.status)
        }
    }
    assert_eq!(final_status.as_deref(), Some("Ready"));
    (repo, id, control)
}

#[test]
fn workspace_move_bridge_only_releases_an_authorized_and_settled_turn() {
    for mode in ["move", "approval", "tool"] {
        let (repo, id, host) = run_workspace_probe(mode);
        let db = repo.open();
        let intent = load(&locked(&db).unwrap(), id, None).unwrap().unwrap();
        assert_eq!(intent.status, "authorized");
        let result = intent.transfer(&db, Some(&host), &AtomicBool::new(false));
        assert_eq!(result.is_ok(), mode == "move", "{mode}: {result:?}");
        let store = locked(&db).unwrap();
        assert_eq!(
            store.workspace_boundary(id).unwrap().unwrap().1,
            mode == "move",
            "{mode}"
        );
        assert_eq!(
            store
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .worktree_cwd
                .is_some(),
            mode == "move"
        );
    }
}

#[test]
fn workspace_bridge_provider_dispatches_while_silent_and_saves_the_turn() {
    let (repo, id, _control) = run_workspace_probe("temporary");
    let reopened = repo.open();
    let store = locked(&reopened).unwrap();
    let saved = store.agent_settings(id).unwrap().unwrap();
    let receipt = saved.turns.values().next().unwrap();
    assert_eq!(receipt.checkouts[0].tree.branch.as_deref(), Some("main"));
    assert_eq!(receipt.checkouts[1].tree.branch.as_deref(), Some("feature"));
    assert_eq!(
        receipt.checkouts[1].tool.as_deref(),
        Some("workspace:probe")
    );
    assert!(store.workspace_boundary(id).unwrap().unwrap().1);
    assert!(saved.environment.is_empty());
    assert!(saved.worktree_cwd.is_none());
}

#[test]
fn workspace_bridge_grants_are_exact_and_scoped_to_the_submitted_turn() {
    let instruction = "Create topic and continue implementing this feature there.";
    assert_eq!(
        directive(instruction).as_deref(),
        Some("/workspace create move topic")
    );
    for extra in ["\nDo not do that.", " if possible", " but only as a test"] {
        assert!(directive(&format!("{instruction}{extra}")).is_none());
    }
    assert!(directive("Please consider /workspace move topic").is_none());
    assert_eq!(
        directive("/workspace linked feature\nTask details").as_deref(),
        Some("/workspace linked feature")
    );
    let mut f = Fixture::new(instruction);
    git(&f.repo.a, &["commit", "--allow-empty", "-m", "changed"]);
    assert!(
        f.call(
            WRITES[3],
            json!({"branch":"topic","intent":"move","requestId":"base"})
        )
        .is_err()
    );
    assert_eq!(Inventory::read(&f.repo.a).unwrap().checkouts.len(), 2);
    f.scope.control = None;
    assert_eq!(
        f.call(READS[0], json!({})).unwrap()["allowedActions"],
        json!(READS)
    );
}

#[test]
fn workspace_bridge_native_temporary_choice_and_stale_retries_do_not_migrate() {
    let mut f = Fixture::new("");
    let input = json!({"target":f.target(),"requestId":"proposal"});
    assert_eq!(
        f.call(WRITES[1], input.clone()).unwrap()["status"],
        "pending"
    );
    let pending = f.pending();
    pending
        .clone()
        .decide(Choice::Temporary, &f.db, f.scope.control.as_ref())
        .unwrap();
    assert!(
        pending
            .decide(Choice::Move, &f.db, f.scope.control.as_ref())
            .is_err()
    );
    assert_eq!(
        f.call(WRITES[1], input.clone()).unwrap()["status"],
        "temporary"
    );
    let reopened = f.repo.open();
    let owner = locked(&reopened)
        .unwrap()
        .ownership(f.scope.id)
        .unwrap()
        .unwrap();
    assert_eq!(owner.primary.branch.as_deref(), Some("main"));
    assert_eq!(owner.recent[0].branch.as_deref(), Some("feature"));
    git(&f.repo.b, &["switch", "--detach"]);
    assert!(f.call(WRITES[1], input).is_err());
    f.scope.turn = natsu_core::mono::new_id();
    let target = f.call(READS[1], json!({})).unwrap()["checkouts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["detached"] == true)
        .unwrap()["target"]
        .clone();
    assert!(
        f.call(WRITES[1], json!({"target":target,"requestId":"proposal"}))
            .is_err()
    );
}

#[test]
fn workspace_bridge_delegated_prompts_cannot_authorize_and_worker_reservations_win() {
    let mut f = Fixture::new("");
    let host = f.scope.control.clone().unwrap();
    let session = locked(&f.db).unwrap().sessions().unwrap().remove(0);
    let delegated = Settings {
        internal_message: true,
        workspace_directive: Some("/workspace linked feature".into()),
        ..Default::default()
    };
    f.scope = Scope::start(
        &f.db,
        &session,
        &delegated,
        &f.scope.source,
        Some(host.clone()),
        2,
        Path::new("natsu"),
    )
    .unwrap();
    let input = json!({"target":f.target(),"requestId":"delegate"});
    assert_eq!(f.call(WRITES[2], input).unwrap()["status"], "pending");
    host.enable(
        "leader",
        &f.scope.cwd,
        natsu_core::control::RunKind::Swarm,
        false,
    )
    .unwrap();
    host.attach_worker("leader", "other", Some(f.repo.b.to_str().unwrap()))
        .unwrap();
    assert!(
        f.pending()
            .decide(Choice::Linked, &f.db, Some(&host))
            .is_err()
    );
    assert_eq!(locked(&f.db).unwrap().sessions().unwrap().len(), 1);
    host.attach_worker("leader", &f.key, Some(&f.scope.cwd))
        .unwrap();
    f.scope = Scope::start(
        &f.db,
        &session,
        &delegated,
        &f.scope.source,
        Some(host.clone()),
        3,
        Path::new("natsu"),
    )
    .unwrap();
    host.disable("leader");
    assert_eq!(
        f.call(READS[0], json!({})).unwrap()["allowedActions"],
        json!(READS)
    );
}

#[test]
fn workspace_bridge_rechecks_membership_before_deciding_and_forgets_deleted_callers() {
    let mut f = Fixture::new("");
    let input = json!({"requestId":"later","target":f.target()});
    assert_eq!(f.call(WRITES[2], input).unwrap()["status"], "pending");
    let pending = f.pending();
    let id = f.scope.id;
    {
        let store = locked(&f.db).unwrap();
        let mut settings = store.agent_settings(id).unwrap().unwrap();
        settings.worktree_cwd = Some(f.repo.b.to_string_lossy().into_owned());
        store.save_agent_settings(id, &settings).unwrap();
    }
    assert!(f.call(READS[0], json!({})).is_err());
    assert!(
        pending
            .decide(Choice::Linked, &f.db, f.scope.control.as_ref())
            .is_err()
    );
    let mut store = locked(&f.db).unwrap();
    assert_eq!(store.sessions().unwrap().len(), 1);
    let observer = f.repo.open();
    let observer = locked(&observer).unwrap();
    observer.sessions().unwrap();
    assert!(
        observer
            .workspace_intent(id, Some("later"))
            .unwrap()
            .is_some()
    );
    store.delete(id).unwrap();
    assert!(
        observer
            .workspace_intent(id, Some("later"))
            .unwrap()
            .is_none()
    );
}

impl Fixture {
    fn authorize(&mut self) -> Intent {
        let input = json!({"target":self.target(),"requestId":"authorized"});
        assert_eq!(self.call(WRITES[1], input).unwrap()["status"], "authorized");
        self.pending()
    }
    fn settle(&self) {
        locked(&self.db)
            .unwrap()
            .settle_workspace_turn(self.scope.id, &self.scope.turn)
            .unwrap();
        self.scope
            .control
            .as_ref()
            .unwrap()
            .turn_finished(&self.key);
    }
}
#[test]
fn workspace_move_requires_an_idle_completed_turn_and_an_unconsumed_decision() {
    let mut f = Fixture::new("/workspace move feature");
    let intent = f.authorize();
    let control = f.scope.control.as_ref();
    assert!(intent.transfer(&f.db, control, &f.cancel).is_err());
    control.unwrap().turn_finished(&f.key);
    assert!(intent.transfer(&f.db, control, &f.cancel).is_err());
    f.settle();
    let cancelled = AtomicBool::new(true);
    assert!(intent.transfer(&f.db, control, &cancelled).is_err());
    intent
        .clone()
        .decide(Choice::Dismiss, &f.db, control)
        .unwrap();
    assert!(intent.transfer(&f.db, control, &f.cancel).is_err());
    assert!(
        locked(&f.db)
            .unwrap()
            .agent_settings(f.scope.id)
            .unwrap()
            .unwrap()
            .worktree_cwd
            .is_none()
    );
}

#[test]
fn workspace_move_stopped_turn_can_offer_an_independent_linked_draft() {
    let mut f = Fixture::new("/workspace move feature");
    let mut intent = f.authorize();
    let host = f.scope.control.as_ref();
    host.unwrap().turn_finished(&f.key);
    let error = intent.transfer(&f.db, host, &f.cancel).unwrap_err();
    intent.block(&f.db, error).unwrap();
    let pending = f.pending();
    assert_eq!(pending.status, "blocked");
    let child = pending
        .decide(Choice::Linked, &f.db, host)
        .unwrap()
        .child
        .unwrap();
    let store = locked(&f.db).unwrap();
    assert_eq!(store.started_links().unwrap()[&child], f.scope.id);
    assert!(
        store
            .agent_settings(f.scope.id)
            .unwrap()
            .unwrap()
            .worktree_cwd
            .is_none()
    );
    assert_eq!(
        store.ownership(child).unwrap().unwrap().primary.id,
        intent.target.unwrap().id
    );
}

#[test]
fn workspace_move_concurrent_claims_do_not_affect_another_active_session() {
    let mut f = Fixture::new("/workspace move feature");
    let intent = f.authorize();
    f.settle();
    let host = f.scope.control.as_ref().unwrap();
    let db = &f.db;
    let (other, key) = {
        let store = locked(db).unwrap();
        let id = store.create("codex", &f.scope.cwd).unwrap().id;
        store
            .configure_agent(id, "codex", &Settings::default())
            .unwrap();
        store.record_execution(id, &f.scope.source, false).unwrap();
        store.provider_id(id, "untouched").unwrap();
        (id, store.persisted_session_id(id).unwrap())
    };
    host.authorize_turn(&key, &f.scope.cwd, false).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let attempt = || {
        barrier.wait();
        intent
            .transfer(db, Some(host), &AtomicBool::new(false))
            .is_ok()
    };
    std::thread::scope(|scope| {
        let other_claim = scope.spawn(attempt);
        assert_ne!(attempt(), other_claim.join().unwrap());
    });
    let store = locked(db).unwrap();
    assert_eq!(
        store.ownership(other).unwrap().unwrap().primary.id,
        f.scope.source.id
    );
    assert_eq!(
        store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.id == other)
            .unwrap()
            .provider_id
            .as_deref(),
        Some("untouched")
    );
    host.turn_finished(&key);
}

#[test]
fn workspace_move_rejects_replaced_changed_reserved_and_missing_targets() {
    for cause in [
        "removed", "replaced", "changed", "reserved", "expired", "access",
    ] {
        let mut f = Fixture::new("/workspace move feature");
        let intent = f.authorize();
        f.settle();
        let host = f.scope.control.as_ref().unwrap();
        let id = f.scope.id;
        locked(&f.db).unwrap().provider_id(id, "thread-a").unwrap();
        match cause {
            "removed" => git(
                &f.repo.a,
                &["worktree", "remove", f.repo.b.to_str().unwrap()],
            ),
            "replaced" => {
                let path = f.repo.b.to_str().unwrap();
                git(&f.repo.a, &["worktree", "remove", path]);
                git(&f.repo.a, &["worktree", "add", path, "feature"]);
            }
            "changed" => git(&f.repo.b, &["commit", "--allow-empty", "-m", "advance"]),
            "reserved" => {
                host.enable(
                    "lead",
                    &f.scope.cwd,
                    natsu_core::control::RunKind::Swarm,
                    false,
                )
                .unwrap();
                host.attach_worker("lead", "other", Some(f.repo.b.to_str().unwrap()))
                    .unwrap();
            }
            "expired" => locked(&f.db)
                .unwrap()
                .start_workspace_turn(id, "new")
                .unwrap(),
            _ => {
                let store = locked(&f.db).unwrap();
                let mut settings = store.agent_settings(id).unwrap().unwrap();
                settings.access = AccessMode::ReadOnly;
                store.save_agent_settings(id, &settings).unwrap();
            }
        }
        assert!(
            intent.transfer(&f.db, Some(host), &f.cancel).is_err(),
            "{cause}"
        );
        let store = locked(&f.db).unwrap();
        assert!(
            store
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .worktree_cwd
                .is_none()
        );
        assert_eq!(
            store.sessions().unwrap()[0].provider_id.as_deref(),
            Some("thread-a")
        );
        assert_eq!(
            store.ownership(id).unwrap().unwrap().primary.id,
            f.scope.source.id
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Start,
    Trial,
    Authorized,
    Moved,
    Restarted,
    Continued,
    Returned,
    Removed,
    Recreated,
}

/// Read persisted receipts independently of the workspace preview. Old links
/// and Review must refuse even a replacement with the same path and branch.
fn verify_workspace(f: &Fixture, db: &Database, stage: Stage) {
    use Stage::*;
    use natsu_core::store::workspace_map::Location;
    let id = f.scope.id;
    let sid = id.to_string();
    let a = &f.scope.source;
    let b = f.visits.first().map(|v| &v.tree);
    let in_b = matches!(stage, Moved | Restarted | Continued);
    let gone = matches!(stage, Removed | Recreated);
    let git = Inventory::read(&f.repo.a).unwrap();
    let store = locked(db).unwrap();
    let map = store
        .workspace_summaries()
        .unwrap()
        .project(&f.scope.project, Some(&git), []);
    let current = if in_b { b.unwrap() } else { a };
    let entry = map.sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!(
        entry.primary,
        Location::Current(current.id.clone()),
        "{stage:?}"
    );
    assert_eq!(git.at(&entry.cwd), Some(current));
    let settings = store.agent_settings(id).unwrap().unwrap();
    assert_eq!(
        git.at(settings.worktree_cwd.as_deref().unwrap_or(&f.scope.project)),
        Some(current)
    );
    if matches!(stage, Trial | Authorized) {
        let b = b.unwrap();
        assert_eq!(
            entry.temporary,
            vec![(b.clone(), Location::Current(b.id.clone()))]
        );
    } else {
        assert!(entry.temporary.is_empty());
    }
    let trees = map.checkouts.unwrap();
    assert_eq!(trees.len(), if stage == Removed { 1 } else { 2 });
    assert_eq!(map.sessions.len(), if stage == Start { 1 } else { 2 });
    for tree in trees {
        let old_b = b.is_some_and(|old| old.id == tree.current.id);
        assert_eq!(
            tree.unarchived,
            usize::from(tree.current.id == current.id),
            "{stage:?}"
        );
        assert_eq!(tree.archived, usize::from(old_b), "{stage:?}");
    }
    if gone {
        let archive = map.sessions.iter().find(|s| s.archived).unwrap();
        assert_eq!(archive.primary, Location::Removed);
        assert_eq!(archive.temporary[0].1, Location::Current(a.id.clone()));
    }
    let cp = natsu_core::checkpoint::Store::new(f.repo.root.join("checkpoints"));
    let review = cp.status_readonly(&sid, &a.path).unwrap();
    assert_eq!(review.files.len(), usize::from(stage != Start));
    if stage != Start {
        assert_eq!(review.files[0].relative, "only-a.txt");
    }
    let open = |tree: &Observation| {
        let mut ctx = crate::file_editor::FileContext::new(&tree.path);
        ctx.checkouts.push(tree.clone());
        ctx.link("file.txt", None)
            .single()
            .unwrap()
            .clone()
            .checkout()
            .map(|(_, file)| fs::read(file).unwrap())
    };
    assert_eq!(open(a).unwrap(), b"one");
    if let Some(b) = b {
        let review = cp.status_readonly(&sid, &b.path);
        if gone {
            assert!(open(b).is_err());
            assert!(review.is_err());
        } else {
            assert_eq!(open(b).unwrap(), b"two");
            let files = review.unwrap().files;
            if matches!(stage, Continued | Returned) {
                assert!(files.iter().any(|file| file.relative == "observed"));
                assert!(!files.iter().any(|file| file.relative == "file.txt"));
            } else {
                assert!(files.is_empty());
            }
        }
        let receipt = &settings.turns[&1];
        assert_eq!(receipt.checkouts[1].tree, *b);
        assert_eq!(receipt.checkouts[0].tree, *a);
    }
}

#[test]
fn workspace_move_reopens_in_target_with_fresh_provider_and_preserves_old_links_and_queue() {
    use natsu_core::follow_up::{Message, State};
    let mut f = Fixture::new("/workspace move feature");
    let id = f.scope.id;
    let control = f.scope.control.clone().unwrap();
    verify_workspace(&f, &f.db, Stage::Start);
    let cp = natsu_core::checkpoint::Store::new(f.repo.root.join("checkpoints"));
    let sid = id.to_string();
    cp.begin_turn(&sid, &f.scope.cwd, "trial").unwrap();
    fs::write(f.repo.a.join("only-a.txt"), "pending").unwrap();
    let target = f.target();
    assert_eq!(
        f.call(WRITES[0], json!({"target":target,"requestId":"trial"}))
            .unwrap()["status"],
        "temporary"
    );
    let other;
    fs::write(f.repo.b.join("file.txt"), "two").unwrap();
    cp.finish_turn(&sid, &f.scope.cwd, "trial").unwrap();
    {
        let mut store = locked(&f.db).unwrap();
        other = store.create("codex", &f.scope.cwd).unwrap().id;
        store
            .record_execution(other, &f.visits[0].tree, false)
            .unwrap();
        store.record_temporary(other, &f.scope.source).unwrap();
        let mut archived = store.agent_settings(other).unwrap().unwrap();
        archived.worktree_cwd = Some(f.visits[0].tree.path.clone());
        store.save_agent_settings(other, &archived).unwrap();
        store.set_archived(other, true).unwrap();
        store.provider_id(id, "thread-a").unwrap();
        let mut transcript = natsu_core::transcript::Transcript::default();
        transcript.begin("user");
        transcript.append("Earlier work in A");
        transcript.begin("assistant");
        transcript.append("[file](file.txt)");
        store.write_rows(id, 0, &transcript.rows).unwrap();
        let mut settings = store.agent_settings(id).unwrap().unwrap();
        let info = settings.turns.entry(1).or_default();
        info.execution_cwd = Some(f.scope.cwd.clone());
        info.checkouts.push(Visit {
            tree: f.scope.source.clone(),
            tool: None,
        });
        info.checkouts.extend(f.visits.clone());
        store.save_agent_settings(id, &settings).unwrap();
        let message = |name: &str| Message {
            id: name.into(),
            text: name.into(),
            ..Default::default()
        };
        store
            .save_follow_ups(
                id,
                &State {
                    revision: 2,
                    messages: vec![message("queued")],
                    draft: Some(message("draft")),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    verify_workspace(&f, &f.db, Stage::Trial);
    let intent = f.authorize();
    verify_workspace(&f, &f.db, Stage::Authorized);
    f.settle();
    intent.transfer(&f.db, Some(&control), &f.cancel).unwrap();
    assert!(intent.transfer(&f.db, Some(&control), &f.cancel).is_err());
    verify_workspace(&f, &f.db, Stage::Moved);
    let db = f.repo.open();
    verify_workspace(&f, &db, Stage::Restarted);
    let (summary, settings, prompt) = {
        let store = locked(&db).unwrap();
        let sessions = store.sessions().unwrap();
        let summary = sessions.iter().find(|s| s.id == id).unwrap().clone();
        assert!(summary.provider_id.is_none());
        assert!(sessions.iter().any(|s| s.id == other));
        let queue = store.follow_ups(id).unwrap();
        assert_eq!(queue.draft.unwrap().text, "draft");
        assert_eq!(queue.messages[0].text, "queued");
        let settings = store.agent_settings(id).unwrap().unwrap();
        assert_eq!(
            Path::new(settings.worktree_cwd.as_ref().unwrap())
                .canonicalize()
                .unwrap(),
            f.repo.b.canonicalize().unwrap()
        );
        let info = &settings.turns[&1];
        let mut ctx = crate::file_editor::FileContext::new(info.execution_cwd.as_deref().unwrap());
        ctx.checkouts.push(info.checkouts[0].tree.clone());
        let (_, path) = ctx
            .link("file.txt", None)
            .single()
            .unwrap()
            .clone()
            .checkout()
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"one");
        (summary, settings, queue.messages[0].text.clone())
    };
    fs::write(
        f.repo.b.join("app-server"),
        r#"
const fs=require('node:fs')
function send(v){console.log(JSON.stringify(v))}
require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
 const {id,method,params}=JSON.parse(line)
 if(id===1)send({id,result:{}})
 if(id===2){fs.writeFileSync('started',method);send({id,result:{thread:{id:'thread-b'}}})}
 if(id===3){
   fs.writeFileSync('observed',fs.readFileSync('file.txt','utf8')+' '+params.input[0].text)
   send({method:'item/agentMessage/delta',params:{itemId:'done',delta:'done'}})
   send({method:'turn/completed',params:{turn:{status:'completed'}}})
   process.stdin.destroy()
 }
})
"#,
    )
    .unwrap();
    let b = f.repo.b.to_str().unwrap();
    cp.begin_turn(&sid, b, "in-b").unwrap();
    let (tx, updates) = async_channel::bounded(64);
    let (_sender, rx) = std::sync::mpsc::channel();
    super::super::run_turn_using(
        super::super::TurnInput {
            control: Some(control.clone()),
            summary,
            settings,
            prompt,
        },
        rx,
        db.clone(),
        Arc::new(AtomicBool::new(false)),
        tx,
        |_| Some("node".into()),
    );
    let mut result = None;
    while let Ok(update) = updates.try_recv() {
        if update.finished {
            result = Some(update.status)
        }
    }
    assert_eq!(result.as_deref(), Some("Ready"));
    assert_eq!(
        fs::read_to_string(f.repo.b.join("started")).unwrap(),
        "thread/start"
    );
    let observed = fs::read_to_string(f.repo.b.join("observed")).unwrap();
    assert!(
        observed.starts_with("two Workspace handoff")
            && observed.contains("queued")
            && observed.contains("Earlier work in A"),
        "{observed}"
    );
    assert!(!f.repo.a.join("observed").exists());
    cp.finish_turn(&sid, b, "in-b").unwrap();
    verify_workspace(&f, &db, Stage::Continued);
    let last = previous(&locked(&db).unwrap(), id).unwrap().unwrap();
    let back = last.return_request(&db).unwrap();
    back.transfer(&db, Some(&control), &f.cancel).unwrap();
    let store = locked(&db).unwrap();
    assert_eq!(
        store.ownership(id).unwrap().unwrap().primary.id,
        f.scope.source.id
    );
    assert_eq!(
        store
            .agent_settings(id)
            .unwrap()
            .unwrap()
            .worktree_cwd
            .as_deref(),
        None
    );
    assert!(
        store
            .load(id)
            .unwrap()
            .rows
            .iter()
            .any(|r| r.text.contains("Earlier work in A"))
    );
    drop(store);
    verify_workspace(&f, &db, Stage::Returned);
    git(&f.repo.a, &["worktree", "remove", "--force", b]);
    verify_workspace(&f, &db, Stage::Removed);
    git(&f.repo.a, &["worktree", "add", b, "feature"]);
    verify_workspace(&f, &db, Stage::Recreated);
}

#[gpui::test]
fn workspace_move_native_reopen_applies_once_and_keeps_the_composer(cx: &mut gpui::TestAppContext) {
    use crate::{conversation::Conversation, swarm::host::SwarmGlobal};
    use gpui::AppContext;
    let mut f = Fixture::new("/workspace move feature");
    f.authorize();
    f.settle();
    let db = f.db.clone();
    let summary = locked(&db).unwrap().sessions().unwrap().remove(0);
    let id = summary.id;
    let window = cx.update(|cx| {
        crate::input::bind(cx);
        cx.set_global(SwarmGlobal {
            shared: Default::default(),
            control: f.scope.control.clone(),
        });
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let mut view = Conversation::new(summary, db, cx);
                view.input
                    .update(cx, |input, cx| input.set_text("Keep this text".into(), cx));
                view.load(cx);
                view
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    window
        .update(cx, |view, _, cx| {
            assert_eq!(view.summary.id, id);
            assert_eq!(view.input.read(cx).content.to_string(), "Keep this text");
            assert_eq!(
                Path::new(view.settings.worktree_cwd.as_deref().unwrap())
                    .canonicalize()
                    .unwrap(),
                f.repo.b.canonicalize().unwrap()
            );
            assert_eq!(
                view.review.read(cx).session().1,
                view.settings.worktree_cwd.as_deref().unwrap()
            );
            assert!(!view.busy);
        })
        .unwrap();
    assert!(load(&locked(&f.db).unwrap(), id, None).unwrap().is_none());
}
