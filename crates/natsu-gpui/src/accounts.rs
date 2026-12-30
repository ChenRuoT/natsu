//! Shared provider accounts, identities and per-account subscription snapshots.
pub(crate) mod claude_quota;
pub(crate) mod failover;
mod masked;
pub(crate) mod resets;
mod signin;
pub(crate) mod ui;
use crate::{
    input::{self, Input},
    runtime::{Database, locked},
};
use gpui::{
    App, Context, Entity, EventEmitter, Focusable, Global, Subscription, Task, Window, prelude::*,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::{
    accounts::{self, Account, AuthAction, Book, Profile},
    provider::Kind,
    usage::{self, FetchError, Snapshot},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) struct Shared(pub Entity<Accounts>);
impl Global for Shared {}
pub(crate) fn get(cx: &App) -> Option<Entity<Accounts>> {
    cx.try_global::<Shared>().map(|s| s.0.clone())
}

/// An account's display name; the default account's persisted name is a fixed English one.
pub(crate) fn account_label(account: &Account) -> String {
    if account.id == accounts::DEFAULT && account.label == "Default account" {
        tr("Default account").into()
    } else {
        account.label.clone()
    }
}

/// Translates known English provider/CLI/usage error messages from `natsu-core`
/// at the UI boundary; unknown dynamic errors pass through unchanged.
pub(crate) fn error_text(message: &str) -> String {
    use natsu_core::usage::{antigravity as agy, claude_query};
    let exact = match message {
        agy::CLI_UNAVAILABLE => Some(tr("Install or update the Antigravity CLI, then refresh.")),
        agy::SIGN_IN_REQUIRED => Some(tr("Run agy acp --login in your terminal, then refresh.")),
        agy::TIMED_OUT => Some(tr(
            "Quota check timed out. Check your sign-in with agy acp --login and try again.",
        )),
        agy::UNAVAILABLE => Some(tr("The CLI did not report quota for this account.")),
        agy::ERROR => Some(tr("Could not check Antigravity quota. Try refreshing.")),
        claude_query::NOT_TOKEN => Some(tr(claude_query::NOT_TOKEN)),
        claude_query::LOGIN_UNKNOWN => Some(tr(claude_query::LOGIN_UNKNOWN)),
        claude_query::TIMED_OUT => Some(tr(claude_query::TIMED_OUT)),
        claude_query::NO_FIGURES => Some(tr(claude_query::NO_FIGURES)),
        "Sign in with claude auth login, then refresh usage." => {
            Some(tr("Sign in with claude auth login, then refresh usage."))
        }
        "Claude is not signed in." => Some(tr("Claude is not signed in.")),
        "Claude usage is unavailable for this account." => {
            Some(tr("Claude usage is unavailable for this account."))
        }
        "Could not reach Claude usage. Try refreshing again." => {
            Some(tr("Could not reach Claude usage. Try refreshing again."))
        }
        "Could not read Claude usage response." => {
            Some(tr("Could not read Claude usage response."))
        }
        "Claude usage response was not JSON." => Some(tr("Claude usage response was not JSON.")),
        "Claude usage response was unexpected." => {
            Some(tr("Claude usage response was unexpected."))
        }
        "Claude usage unavailable" => Some(tr("Claude usage unavailable")),
        "Claude CLI status unknown" => Some(tr("Claude CLI status unknown")),
        "Claude usage updates after your next Claude message." => {
            Some(tr("Claude usage updates after your next Claude message."))
        }
        "Claude sign-in expired. Run claude auth login, then refresh." => Some(tr(
            "Claude sign-in expired. Run claude auth login, then refresh.",
        )),
        "No Claude subscription usage available for this account." => Some(tr(
            "No Claude subscription usage available for this account.",
        )),
        "Sign in with codex login, then refresh usage." => {
            Some(tr("Sign in with codex login, then refresh usage."))
        }
        "No Codex subscription usage available for this account." => Some(tr(
            "No Codex subscription usage available for this account.",
        )),
        "Devin CLI version unknown" => Some(tr("Devin CLI version unknown")),
        "Devin not signed in" => Some(tr("Devin not signed in")),
        "Devin usage unavailable" => Some(tr("Devin usage unavailable")),
        "Devin usage response was unexpected" => Some(tr("Devin usage response was unexpected")),
        "Devin sign-in expired" => Some(tr("Devin sign-in expired")),
        "OpenCode Go not connected" => Some(tr("OpenCode Go not connected")),
        "OpenCode Go usage unavailable" => Some(tr("OpenCode Go usage unavailable")),
        "OpenCode Go response was not JSON" => Some(tr("OpenCode Go response was not JSON")),
        "OpenCode Go usage response was unexpected" => {
            Some(tr("OpenCode Go usage response was unexpected"))
        }
        "No OpenCode Go subscription" => Some(tr("No OpenCode Go subscription")),
        "OpenCode Go sign-in expired" => Some(tr("OpenCode Go sign-in expired")),
        "Subscription usage is unavailable for this Pi model" => {
            Some(tr("Subscription usage is unavailable for this Pi model"))
        }
        "Pi usage needs an absolute configuration directory. Check PI_CODING_AGENT_DIR." => Some(
            tr("Pi usage needs an absolute configuration directory. Check PI_CODING_AGENT_DIR."),
        ),
        "Could not read Pi configuration. Check its file permissions." => Some(tr(
            "Could not read Pi configuration. Check its file permissions.",
        )),
        "Pi configuration is too large or unreadable." => {
            Some(tr("Pi configuration is too large or unreadable."))
        }
        "Pi configuration contains invalid JSON." => {
            Some(tr("Pi configuration contains invalid JSON."))
        }
        "Usage is unavailable for custom Pi authentication or endpoints." => Some(tr(
            "Usage is unavailable for custom Pi authentication or endpoints.",
        )),
        "Subscription usage is unavailable for Pi API keys." => {
            Some(tr("Subscription usage is unavailable for Pi API keys."))
        }
        "Sign in to this provider through Pi, then refresh usage." => Some(tr(
            "Sign in to this provider through Pi, then refresh usage.",
        )),
        "Pi credentials are invalid. Sign in through Pi again." => {
            Some(tr("Pi credentials are invalid. Sign in through Pi again."))
        }
        "Pi sign-in expired. Resume or sign in through Pi, then refresh usage." => Some(tr(
            "Pi sign-in expired. Resume or sign in through Pi, then refresh usage.",
        )),
        "Pi's Codex account could not be identified. Sign in through Pi again." => Some(tr(
            "Pi's Codex account could not be identified. Sign in through Pi again.",
        )),
        "Pi credentials changed. Refresh usage to read the current account." => Some(tr(
            "Pi credentials changed. Refresh usage to read the current account.",
        )),
        "Pi sign-in expired. Sign in through Pi, then refresh usage." => Some(tr(
            "Pi sign-in expired. Sign in through Pi, then refresh usage.",
        )),
        "Usage is unavailable for this Pi account." => {
            Some(tr("Usage is unavailable for this Pi account."))
        }
        "Could not fetch Pi usage. Try refreshing." => {
            Some(tr("Could not fetch Pi usage. Try refreshing."))
        }
        "Pi usage response was too large or unreadable." => {
            Some(tr("Pi usage response was too large or unreadable."))
        }
        "Pi usage response was unexpected. Try refreshing." => {
            Some(tr("Pi usage response was unexpected. Try refreshing."))
        }
        "Provider request timed out" => Some(tr("Provider request timed out")),
        "Provider output exceeded its limit" => Some(tr("Provider output exceeded its limit")),
        "Sign-in cancelled" => Some(tr("Sign-in cancelled")),
        "This provider does not offer a single browser sign-in flow" => Some(tr(
            "This provider does not offer a single browser sign-in flow",
        )),
        _ => None,
    };
    if let Some(text) = exact {
        return text.to_owned();
    }
    if let Some(provider) = message.strip_suffix(" CLI not found") {
        return tr_fmt("{provider} CLI not found", &[("provider", &provider)]);
    }
    if let Some(provider) = message.strip_suffix(" CLI not installed") {
        return tr_fmt("{provider} CLI not installed", &[("provider", &provider)]);
    }
    if let Some(provider) = message
        .strip_prefix("No subscription usage is available for ")
        .and_then(|s| s.strip_suffix('.'))
    {
        return tr_fmt(
            "No subscription usage is available for {provider}.",
            &[("provider", &provider)],
        );
    }
    if let Some(provider) = message.strip_suffix(" sign-in timed out. Please try again.") {
        return tr_fmt(
            "{provider} sign-in timed out. Please try again.",
            &[("provider", &provider)],
        );
    }
    if let Some(provider) = message.strip_suffix(" sign-in exited unexpectedly") {
        return tr_fmt(
            "{provider} sign-in exited unexpectedly",
            &[("provider", &provider)],
        );
    }
    if let Some(status) = message
        .strip_prefix("Claude usage request failed (")
        .and_then(|s| s.strip_suffix(")."))
    {
        return tr_fmt(
            "Claude usage request failed ({status}).",
            &[("status", &status)],
        );
    }
    if let Some(status) = message
        .strip_prefix("Devin usage request failed (")
        .and_then(|s| s.strip_suffix(')'))
    {
        return tr_fmt(
            "Devin usage request failed ({status})",
            &[("status", &status)],
        );
    }
    if let Some(status) = message
        .strip_prefix("OpenCode Go usage request failed (")
        .and_then(|s| s.strip_suffix(')'))
    {
        return tr_fmt(
            "OpenCode Go usage request failed ({status})",
            &[("status", &status)],
        );
    }
    message.to_owned()
}
pub(crate) fn install(store: Database, cx: &mut App) {
    if get(cx).is_some() {
        return;
    }
    let mut restored = false;
    let (root, book) = locked(&store)
        .map(|s| {
            restored = claude_quota::restore(&s, usage::now_ms());
            (
                s.data_dir().map(Path::to_path_buf),
                s.provider_accounts().unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    let root = root.unwrap_or_else(|| {
        std::env::temp_dir().join(format!(
            "natsu-test-accounts-{}",
            natsu_core::mono::new_id()
        ))
    });
    let center = cx.new(|cx| Accounts::new(root, book, store, cx));
    if restored {
        // A saved reading shows once the login is known to be a token; this
        // only checks that, and sends nothing.
        center.update(cx, |center, cx| {
            center.refresh(center.claude_key(), false, cx);
        });
    }
    cx.set_global(Shared(center));
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub kind: Kind,
    pub profile: Profile,
    pub billing: String,
}
impl Key {
    pub(crate) fn new(kind: Kind, profile: Profile, model: Option<&str>) -> Self {
        let billing = if kind == Kind::Pi {
            model
                .unwrap_or("")
                .trim_start_matches("pi:")
                .split('/')
                .next()
                .unwrap_or("")
                .into()
        } else {
            String::new()
        };
        Self {
            kind,
            profile,
            billing,
        }
    }
    fn model(&self) -> Option<String> {
        (!self.billing.is_empty()).then(|| format!("{}/", self.billing))
    }
}
#[derive(Clone, Default)]
pub(crate) struct Cached {
    temporary_failures: u8,
    pub snapshot: Option<Snapshot>,
    pub fetching: bool,
    pub error: Option<FetchError>,
    pub attempted: Option<Instant>,
    pub generation: u64,
    pub queued: bool,
}
impl Cached {
    fn retry_after_turn(&mut self) -> bool {
        if self.fetching || self.temporary_failures == 0 {
            return false;
        }
        // Keep the last attempt time. Several chats finishing together must
        // not bypass the one-minute floor or force a second request.
        self.temporary_failures = 1;
        true
    }

    pub(crate) fn begin_refresh(&mut self, force: bool, now: Instant) -> bool {
        let reset = self.snapshot.as_ref().is_some_and(|s| {
            s.windows.iter().any(|w| {
                w.resets_at
                    .is_some_and(|at| at > s.updated_at && at <= usage::now_ms())
            })
        });
        let normal = if reset { 300 } else { 900 };
        let retry = match self.temporary_failures {
            1 => 60,
            2 => 120,
            3 => 240,
            4 => 480,
            _ => normal,
        };
        let interval = Duration::from_secs(normal.min(retry));
        if self.fetching
            || (!force
                && self
                    .attempted
                    .is_some_and(|at| now.saturating_duration_since(at) < interval))
        {
            return false;
        }
        if force {
            self.temporary_failures = 0;
        }
        self.fetching = true;
        self.attempted = Some(now);
        true
    }

    pub(crate) fn complete(&mut self, result: Result<Snapshot, FetchError>) {
        self.fetching = false;
        match result {
            Ok(snapshot) => {
                self.temporary_failures = 0;
                self.snapshot = Some(snapshot);
                self.error = None;
            }
            Err(error) => {
                if error.unavailable || error.signed_out() {
                    self.snapshot = None;
                    self.temporary_failures = 0;
                } else {
                    self.temporary_failures = self.temporary_failures.saturating_add(1);
                }
                self.error = Some(error);
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Ready,
    Low,
    Exhausted,
    Checking,
    Unknown,
}
#[derive(Clone)]
pub(crate) struct Status {
    pub tone: Tone,
    pub label: String,
    pub detail: Option<String>,
}
#[derive(Clone)]
pub(crate) enum AccountEvent {
    Updated,
    AuthStarted,
    PickerDismiss,
    Manage,
    ViewLimits,
    Authenticated(Kind, String),
    Removing(Kind, String),
    Select {
        kind: Kind,
        id: String,
        project: String,
        session: Option<i64>,
    },
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Surface {
    Settings,
    InlineSettings,
    Footer,
}
struct Editor {
    kind: Kind,
    id: Option<String>,
    input: Entity<Input>,
    surface: Surface,
    previous_focus: Option<gpui::FocusHandle>,
    _submit: Subscription,
    _changed: Subscription,
}
struct SignIn {
    kind: Kind,
    profile: Profile,
    action: AuthAction,
    surface: Surface,
    cancel: Arc<AtomicBool>,
    complete: bool,
    error: Option<String>,
    adding: Option<Account>,
    started: Instant,
}
struct Picker {
    kind: Kind,
    project: String,
    session: Option<i64>,
    index: usize,
}
pub(crate) struct Accounts {
    pub book: Book,
    pub root: PathBuf,
    pub usage: HashMap<Key, Cached>,
    pub reset_actions: HashMap<Key, resets::ResetAction>,
    pub failover: failover::CooldownTable,
    claude_query: claude_quota::QuotaQuery,
    pub identities: HashMap<(Kind, String), accounts::Identity>,
    identity_loading: std::collections::HashSet<(Kind, String)>,
    identity_generation: HashMap<(Kind, String), u64>,
    store: Database,
    pub(crate) sample_revision: u64,
    editor: Option<Editor>,
    signin: Option<SignIn>,
    pub error: Option<String>,
    working: bool,
    pub mask_emails: bool,
    pub show_remaining: bool,
    revealed: std::collections::HashSet<(Kind, String)>,
    dialog_focus: gpui::FocusHandle,
    dialog_presented: bool,
    previous_focus: Option<gpui::FocusHandle>,
    picker_focus: gpui::FocusHandle,
    picker: Option<Picker>,
    _clock: Task<()>,
}
impl EventEmitter<AccountEvent> for Accounts {}
impl Accounts {
    fn new(root: PathBuf, book: Book, store: Database, cx: &mut Context<Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            for tick in 1u64.. {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this
                    .update(cx, |this, cx| {
                        let synced = this.sync_claude_token_windows(cx);
                        if tick % 6 == 0 {
                            let keys: Vec<_> = this.usage.keys().cloned().collect();
                            for key in keys {
                                this.refresh(key, false, cx);
                            }
                            cx.notify();
                        } else if synced {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            book,
            root,
            store,
            sample_revision: 0,
            usage: HashMap::new(),
            reset_actions: HashMap::new(),
            failover: failover::CooldownTable::default(),
            claude_query: Default::default(),
            identities: HashMap::new(),
            identity_loading: Default::default(),
            identity_generation: Default::default(),
            editor: None,
            signin: None,
            error: None,
            working: false,
            mask_emails: true,
            show_remaining: false,
            revealed: Default::default(),
            dialog_focus: cx.focus_handle(),
            dialog_presented: false,
            previous_focus: None,
            picker_focus: cx.focus_handle(),
            picker: None,
            _clock: clock,
        }
    }
    /// A default Claude account signed in with a token gets its plan windows
    /// only from the CLI's own stream; copy the latest into its snapshot.
    fn sync_claude_token_windows(&mut self, cx: &mut Context<Self>) -> bool {
        let key = Key::new(Kind::Claude, self.profile(accounts::DEFAULT), None);
        let Some(snapshot) = self
            .usage
            .get_mut(&key)
            .and_then(|state| state.snapshot.as_mut())
            .filter(|s| s.claude_auth == Some(usage::ClaudeAuth::OauthToken))
        else {
            return false;
        };
        let (windows, updated_at) = usage::claude_token_windows(usage::now_ms());
        let newer = updated_at > snapshot.updated_at;
        if windows == snapshot.windows && !newer {
            return false;
        }
        snapshot.windows = windows;
        if updated_at > 0 {
            snapshot.updated_at = updated_at;
        }
        let snapshot = snapshot.clone();
        if newer {
            // A session's reading answers what the failed query asked.
            self.close_quota_notice(cx);
        }
        self.persist_samples(&key, &snapshot, cx);
        true
    }
    /// The identity to show for an account. A default Claude account that
    /// signs in without claude.ai has none: the CLI's saved profile may
    /// belong to an older browser login.
    pub(crate) fn shown_identity(&self, kind: Kind, id: &str) -> Option<&accounts::Identity> {
        let other_login = kind == Kind::Claude
            && self
                .usage
                .get(&Key::new(kind, self.profile(id), None))
                .and_then(|state| state.snapshot.as_ref())
                .is_some_and(|s| s.claude_auth.is_some());
        if other_login {
            return None;
        }
        self.identities.get(&(kind, id.to_owned()))
    }
    pub(crate) fn profile(&self, id: &str) -> Profile {
        Profile::new(id, &self.root)
    }
    pub(crate) fn hide_emails(&mut self) {
        self.revealed.clear();
    }
    pub(crate) fn open_picker(
        &mut self,
        kind: Kind,
        selected: &str,
        project: &str,
        session: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = Some(Picker {
            kind,
            project: project.into(),
            session,
            index: self
                .book
                .list(kind)
                .iter()
                .position(|a| a.id == selected)
                .unwrap_or_default(),
        });
        window.focus(&self.picker_focus, cx);
        cx.notify();
    }
    fn picker_key(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let rows = self.book.list(picker.kind);
        if rows.is_empty() {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => picker.index = (picker.index + 1) % rows.len(),
            "up" => picker.index = (picker.index + rows.len() - 1) % rows.len(),
            "home" => picker.index = 0,
            "end" => picker.index = rows.len() - 1,
            "enter" | "space" => {
                let (kind, project, session) =
                    (picker.kind, picker.project.clone(), picker.session);
                let id = rows[picker.index.min(rows.len() - 1)].id.clone();
                self.choose(kind, id, project, session, cx);
            }
            "escape" | "tab" => cx.emit(AccountEvent::PickerDismiss),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    pub(crate) fn account_label(&self, kind: Kind, id: &str) -> String {
        self.book
            .list(kind)
            .into_iter()
            .find(|a| a.id == id)
            .map(|a| a.label)
            .unwrap_or_else(|| {
                if id == accounts::DEFAULT {
                    "Default account".into()
                } else {
                    id.to_owned()
                }
            })
    }
    pub(crate) fn allow_probe_for_account(&mut self, kind: Kind, id: &str, cx: &mut Context<Self>) {
        if self
            .failover
            .allow_probe_for_account(kind, id, usage::now_ms())
        {
            cx.notify();
        }
    }
    pub(crate) fn failover_account_candidate(
        &mut self,
        kind: Kind,
        selected: &str,
        allowed_accounts: Option<&[String]>,
        tried_accounts: &[String],
        now_ms: i64,
    ) -> Option<(Account, Option<u64>)> {
        let mut candidates: Vec<(Account, f64)> = self
            .book
            .list(kind)
            .into_iter()
            .filter(|a| a.id != selected)
            .filter(|a| !tried_accounts.iter().any(|id| id == &a.id))
            .filter(|a| allowed_accounts.is_none_or(|allowed| allowed.iter().any(|id| id == &a.id)))
            .filter(|a| !self.failover.is_blocked(kind, &a.id, None, now_ms))
            .filter_map(|a| {
                let headroom = self
                    .usage
                    .get(&Key::new(kind, self.profile(&a.id), None))?
                    .snapshot
                    .as_ref()?
                    .headroom(now_ms)?;
                (headroom > 20.).then_some((a, headroom))
            })
            .collect();
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (account, _) in candidates {
            let decision = self.failover.try_acquire(kind, &account.id, None, now_ms);
            if decision.is_usable() {
                return Some((account, decision.probe_token()));
            }
        }
        None
    }
    pub(crate) fn suggestion(&self, kind: Kind, selected: &str) -> Option<Account> {
        let now = usage::now_ms();
        let room = |id: &str| {
            self.usage
                .get(&Key::new(kind, self.profile(id), None))?
                .snapshot
                .as_ref()?
                .headroom(now)
        };
        if room(selected)? > 20. {
            return None;
        }
        self.book
            .list(kind)
            .into_iter()
            .filter(|a| a.id != selected)
            .filter(|a| !self.failover.is_blocked(kind, &a.id, None, now))
            .filter_map(|a| {
                let n = room(&a.id)?;
                (n > 20.).then_some((a, n))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(a, _)| a)
    }
    pub(crate) fn selected(&self, kind: Kind, project: &str) -> Profile {
        self.profile(&self.book.selected(kind, project))
    }
    /// React's `accountStatus`: a tone, a word, and an optional detail.
    pub(crate) fn status(&self, kind: Kind, id: &str) -> Status {
        let key = Key::new(kind, self.profile(id), None);
        let checking = Status {
            tone: Tone::Checking,
            label: tr("Checking…").into(),
            detail: None,
        };
        let Some(state) = self.usage.get(&key) else {
            return checking;
        };
        if let Some(error) = state.error.as_ref().filter(|e| e.signed_out()) {
            return Status {
                tone: Tone::Unknown,
                label: error_text(&error.message),
                detail: None,
            };
        }
        let now = usage::now_ms();
        if let Some(snapshot) = &state.snapshot
            && let Some(headroom) = snapshot.headroom(now)
        {
            if headroom <= 0. {
                return Status {
                    tone: Tone::Exhausted,
                    label: tr("Exhausted").into(),
                    detail: snapshot.exhausted_reset().filter(|at| *at > now).map(|at| {
                        tr_fmt(
                            "back in {duration}",
                            &[("duration", &usage::duration(at - now))],
                        )
                    }),
                };
            }
            if headroom <= 20. {
                return Status {
                    tone: Tone::Low,
                    label: tr("Running low").into(),
                    detail: Some(tr_fmt(
                        "{percent}% left",
                        &[("percent", &format!("{headroom:.0}"))],
                    )),
                };
            }
            return Status {
                tone: Tone::Ready,
                label: tr("Ready").into(),
                detail: None,
            };
        }
        if let Some(auth) = state.snapshot.as_ref().and_then(|s| s.claude_auth) {
            return Status {
                tone: Tone::Ready,
                label: tr(auth.label()).into(),
                detail: None,
            };
        }
        if state.fetching || (state.snapshot.is_none() && state.error.is_none()) {
            return checking;
        }
        Status {
            tone: Tone::Unknown,
            label: state
                .error
                .as_ref()
                .map(|e| error_text(&e.message))
                .unwrap_or_else(|| tr("Usage unavailable").into()),
            detail: None,
        }
    }
    /// Read-only summary of cached quota states for the bottom-left rail badge.
    pub(crate) fn limits_rail_summary(&self, now: i64) -> (Option<usage::forecast::Risk>, bool) {
        let mut worst: Option<usage::forecast::Risk> = None;
        let mut has_error = false;
        for (key, state) in &self.usage {
            if !key.kind.quota_probe() {
                continue;
            }
            // A provider that was never connected needs no attention.
            if state.error.as_ref().is_some_and(|e| !e.unavailable) {
                has_error = true;
            }
            if let Some(snapshot) = &state.snapshot
                && let Some(risk) = usage::forecast::worst_risk(snapshot, now)
            {
                worst = Some(worst.map_or(risk, |cur| cur.max(risk)));
            }
        }
        (worst, has_error)
    }

    pub(crate) fn retry_after_turn(&mut self, key: Key, cx: &mut Context<Self>) {
        if self
            .usage
            .get_mut(&key)
            .is_some_and(Cached::retry_after_turn)
        {
            self.refresh(key, false, cx);
        }
    }

    pub(crate) fn store(&self) -> Database {
        self.store.clone()
    }

    fn persist_samples(&self, key: &Key, snapshot: &Snapshot, cx: &mut Context<Self>) {
        if cfg!(test) {
            return;
        }
        let records =
            usage::snapshot_samples(key.kind.id(), &key.profile.id, &key.billing, snapshot);
        if records.is_empty() {
            return;
        }
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move {
            match locked(&store) {
                Ok(store) => match store.record_quota_samples(&records) {
                    Ok(changed) => changed,
                    Err(err) => {
                        eprintln!("Failed to persist quota samples: {err}");
                        0
                    }
                },
                Err(err) => {
                    eprintln!("Failed to lock store for quota samples: {err}");
                    0
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let changed = work.await;
            if changed > 0 {
                let _ = this.update(cx, |this, cx| {
                    this.sample_revision = this.sample_revision.wrapping_add(1);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn refresh(&mut self, key: Key, force: bool, cx: &mut Context<Self>) {
        if force {
            self.failover
                .allow_probe_for_account(key.kind, &key.profile.id, usage::now_ms());
        }
        if cfg!(test) {
            return;
        }
        if !force && natsu_core::catalog::is_auth_in_progress(key.kind, &key.profile) {
            return;
        }
        let state = self.usage.entry(key.clone()).or_default();
        if !state.begin_refresh(force, Instant::now()) {
            // Only an in-flight check can defer a forced refresh.
            state.queued |= force;
            return;
        }
        let generation = state.generation;
        let request = key.clone();
        let work = cx.background_executor().spawn(async move {
            usage::fetch_for(request.kind, &request.profile, request.model().as_deref())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if key.profile.id != accounts::DEFAULT
                    && !this.book.exists(key.kind, &key.profile.id)
                {
                    return;
                }
                let state = this.usage.entry(key.clone()).or_default();
                if state.generation != generation {
                    return;
                }
                let queued = std::mem::take(&mut state.queued);
                let refreshed = result.is_ok();
                state.complete(result);
                this.settle_footer_signin(&key);
                let state = this.usage.entry(key.clone()).or_default();
                let persisted_snapshot = refreshed.then(|| state.snapshot.clone()).flatten();
                if refreshed
                    && let Some(action) = this.reset_actions.get_mut(&key)
                    && !action.applying()
                {
                    action.row = None;
                }
                if let Some(identity) = state.snapshot.as_ref().and_then(|s| s.identity.clone()) {
                    this.identities
                        .insert((key.kind, key.profile.id.clone()), identity);
                }
                if let Some(snapshot) = persisted_snapshot {
                    this.persist_samples(&key, &snapshot, cx);
                }
                if queued {
                    this.refresh(key, true, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn load_provider(&mut self, kind: Kind, force: bool, cx: &mut Context<Self>) {
        for account in self.book.list(kind) {
            self.refresh(Key::new(kind, self.profile(&account.id), None), force, cx);
            if force {
                self.identities.remove(&(kind, account.id.clone()));
                self.identity_loading.remove(&(kind, account.id.clone()));
                *self
                    .identity_generation
                    .entry((kind, account.id.clone()))
                    .or_default() += 1;
            }
            self.identity(kind, &account.id, cx);
        }
    }
    fn identity(&mut self, kind: Kind, id: &str, cx: &mut Context<Self>) {
        let key = (kind, id.to_owned());
        if cfg!(test)
            || self.identities.contains_key(&key)
            || !self.identity_loading.insert(key.clone())
        {
            return;
        }
        let profile = self.profile(id);
        let generation = *self.identity_generation.entry(key.clone()).or_default();
        let work = cx
            .background_executor()
            .spawn(async move { profile.identity(kind) });
        cx.spawn(async move |this, cx| {
            let identity = work.await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .identity_generation
                    .get(&key)
                    .copied()
                    .unwrap_or_default()
                    != generation
                    || !this.book.exists(key.0, &key.1)
                {
                    this.identity_loading.remove(&key);
                    return;
                }
                if let Some(identity) = identity {
                    this.identities.insert(key, identity);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn persist(&mut self, book: Book, cx: &mut Context<Self>) {
        self.working = true;
        if let Some(editor) = &self.editor {
            editor
                .input
                .update(cx, |input, _| input.set_read_only(true));
        }
        self.error = None;
        let store = self.store.clone();
        let saved = book.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.save_provider_accounts(&saved) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                if let Some(editor) = &this.editor {
                    editor
                        .input
                        .update(cx, |input, _| input.set_read_only(false));
                }
                match result {
                    Ok(()) => {
                        let added: Vec<_> = book
                            .accounts
                            .iter()
                            .filter(|a| !this.book.exists(Kind::from_id(&a.provider), &a.id))
                            .cloned()
                            .collect();
                        this.book = book;
                        this.editor = None;
                        for account in added {
                            this.invalidate(Kind::from_id(&account.provider), &account.id, cx);
                        }
                        cx.emit(AccountEvent::Updated);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(crate) fn choose(
        &mut self,
        kind: Kind,
        id: String,
        project: String,
        session: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if self.working || !self.book.exists(kind, &id) {
            return;
        }
        let mut book = self.book.clone();
        if let Err(error) = book.select(kind, &project, &id) {
            self.error = Some(error);
            return;
        }
        self.persist(book, cx);
        cx.emit(AccountEvent::Select {
            kind,
            id,
            project,
            session,
        });
    }
    pub(crate) fn start_edit(
        &mut self,
        kind: Kind,
        id: Option<String>,
        surface: Surface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.working {
            return;
        }
        let value = id
            .as_ref()
            .and_then(|id| self.book.list(kind).into_iter().find(|a| a.id == *id))
            .map(|a| a.label)
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = Input::field(
                if id.is_some() {
                    tr_fmt("Rename {provider} account", &[("provider", &kind.label())])
                } else {
                    tr_fmt("New {provider} account", &[("provider", &kind.label())])
                },
                tr("Work or Personal"),
                crate::theme::content(0.25),
                cx,
            );
            input.set_font_size(12.);
            input.set_max_chars(48);
            input
        });
        input.update(cx, |input, cx| input.set_text(value, cx));
        let submit = cx.subscribe_in(&input, window, |this, _, _: &input::Submitted, _, cx| {
            this.submit_editor(cx)
        });
        let changed = cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify());
        let previous_focus = window.focused(cx);
        window.focus(&input.read(cx).focus_handle(cx), cx);
        self.editor = Some(Editor {
            kind,
            id,
            input,
            surface,
            previous_focus,
            _submit: submit,
            _changed: changed,
        });
        self.error = None;
        cx.notify();
    }
    fn submit_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        if self.working {
            return;
        }
        let label = editor.input.read(cx).content.to_string();
        if label.trim().is_empty() {
            return;
        }
        let kind = editor.kind;
        let id = editor.id.clone();
        let mut book = self.book.clone();
        if let Some(id) = id {
            match book.rename(kind, &id, &label) {
                Ok(()) => self.persist(book, cx),
                Err(error) => {
                    self.error = Some(error);
                    cx.notify();
                }
            }
        } else {
            match book.add(kind, &label) {
                Ok(account) => self.begin_auth(
                    kind,
                    &account.id.clone(),
                    AuthAction::SignIn,
                    Some(account),
                    cx,
                ),
                Err(error) => {
                    self.error = Some(error);
                    cx.notify();
                }
            }
        }
    }
    pub(crate) fn begin_auth(
        &mut self,
        kind: Kind,
        id: &str,
        action: AuthAction,
        adding: Option<Account>,
        cx: &mut Context<Self>,
    ) {
        let surface = self
            .editor
            .as_ref()
            .filter(|_| adding.is_some())
            .map_or(Surface::Settings, |editor| editor.surface);
        self.start_auth(kind, id, action, adding, surface, cx);
    }
    pub(crate) fn begin_footer_auth(&mut self, kind: Kind, id: &str, cx: &mut Context<Self>) {
        self.start_auth(kind, id, AuthAction::SignIn, None, Surface::Footer, cx);
    }
    fn start_auth(
        &mut self,
        kind: Kind,
        id: &str,
        action: AuthAction,
        adding: Option<Account>,
        surface: Surface,
        cx: &mut Context<Self>,
    ) {
        if self.working
            || self
                .signin
                .as_ref()
                .is_some_and(|s| !s.complete && s.error.is_none())
        {
            return;
        }
        let surface = if surface == Surface::Settings && adding.is_some() {
            Surface::InlineSettings
        } else {
            surface
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let request = cancel.clone();
        if surface != Surface::Footer || adding.is_some() {
            self.working = true;
        }
        self.error = None;
        let profile = self.profile(id);
        if self.signin.is_none() {
            self.dialog_presented = false;
        }
        if action == AuthAction::SignOut {
            cx.emit(AccountEvent::Removing(kind, id.into()));
        }
        self.signin = Some(SignIn {
            kind,
            profile: profile.clone(),
            action,
            surface,
            cancel: cancel.clone(),
            complete: false,
            error: None,
            adding,
            started: Instant::now(),
        });
        if self.has_modal_auth() {
            cx.emit(AccountEvent::AuthStarted);
        }
        if let Some(editor) = &self.editor {
            editor
                .input
                .update(cx, |input, _| input.set_read_only(true));
        }
        let work = cx.background_executor().spawn(async move {
            if action == AuthAction::SignOut {
                accounts::stop_processes(kind, &profile);
            }
            let result = accounts::authenticate(kind, &profile, action, cancel);
            natsu_core::catalog::invalidate(kind, &profile);
            result
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(signin) = &mut this.signin else {
                    return;
                };
                let kind = signin.kind;
                let id = signin.profile.id.clone();
                if !Arc::ptr_eq(&signin.cancel, &request) || signin.cancel.load(Ordering::Relaxed) {
                    return;
                }
                if signin.surface != Surface::Footer || signin.adding.is_some() {
                    this.working = false;
                }
                if let Some(editor) = &this.editor {
                    editor
                        .input
                        .update(cx, |input, _| input.set_read_only(false));
                }
                match result {
                    Err(error) => {
                        signin.error = Some(error.clone());
                        if signin.adding.is_some() {
                            this.error = Some(error);
                        }
                    }
                    Ok(()) => {
                        signin.complete = true;
                        let adding = signin.adding.take();
                        if let Some(account) = adding {
                            let mut book = this.book.clone();
                            book.accounts.push(account);
                            this.persist(book, cx);
                        }
                        this.invalidate(kind, &id, cx);
                        cx.emit(AccountEvent::Authenticated(kind, id));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn invalidate(&mut self, kind: Kind, id: &str, cx: &mut Context<Self>) {
        if kind == Kind::Claude && id == accounts::DEFAULT {
            usage::clear_claude_token_windows();
            self.claude_query = Default::default();
        }
        self.reset_actions
            .retain(|key, _| key.kind != kind || key.profile.id != id);
        self.identities.remove(&(kind, id.to_owned()));
        self.identity_loading.remove(&(kind, id.to_owned()));
        *self
            .identity_generation
            .entry((kind, id.to_owned()))
            .or_default() += 1;
        for (key, state) in &mut self.usage {
            if key.kind == kind && key.profile.id == id {
                state.generation += 1;
                state.fetching = false;
                state.snapshot = None;
                state.error = None;
                state.attempted = None;
                state.temporary_failures = 0;
            }
        }
        self.refresh(Key::new(kind, self.profile(id), None), true, cx);
        self.identity(kind, id, cx);
    }
    fn remove(&mut self, account: Account, window: &mut Window, cx: &mut Context<Self>) {
        if self.working || account.is_default() {
            return;
        }
        let label = account_label(&account);
        let answer=window.prompt(gpui::PromptLevel::Critical,&tr_fmt("Remove “{label}”?", &[("label", &label)]),Some(tr("Its stored credentials will be deleted and any running turns for this account will stop. Existing conversations stay in history, but cannot continue until you switch accounts.")),&crate::modal::confirm_buttons(tr("Remove account")),cx);
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let kind = Kind::from_id(&account.provider);
                let profile = this.profile(&account.id);
                let mut book = this.book.clone();
                if book.remove(kind, &account.id).is_err() {
                    return;
                }
                this.working = true;
                cx.emit(AccountEvent::Removing(kind, account.id.clone()));
                let store = this.store.clone();
                let saved = book.clone();
                let work = cx.background_executor().spawn(async move {
                    accounts::stop_processes(kind, &profile);
                    profile.remove_credentials(kind)?;
                    locked(&store)?.save_provider_accounts(&saved)
                });
                cx.spawn(async move |this, cx| {
                    let result = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.working = false;
                        match result {
                            Ok(()) => {
                                this.book = book;
                                this.usage.retain(|key, _| {
                                    key.kind != kind || key.profile.id != account.id
                                });
                                this.reset_actions.retain(|key, _| {
                                    key.kind != kind || key.profile.id != account.id
                                });
                                this.identities.remove(&(kind, account.id));
                                cx.emit(AccountEvent::Updated);
                            }
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            });
        })
        .detach();
    }
}
impl Accounts {
    /// Natsu came back to the front while a browser sign-in is still
    /// waiting. A finished login reaches the CLI within a second or two, so if
    /// it is still waiting after a short grace the browser was closed or
    /// abandoned: reset to Sign in instead of waiting out the CLI's 10 minutes.
    pub(crate) fn app_reactivated(&mut self, cx: &mut Context<Self>) {
        let Some(signin) = &self.signin else {
            return;
        };
        if signin.complete
            || signin.error.is_some()
            || signin.action != AuthAction::SignIn
            || signin.started.elapsed() < Duration::from_secs(2)
        {
            return;
        }
        let attempt = signin.cancel.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                let waiting = this.signin.as_ref().is_some_and(|s| {
                    Arc::ptr_eq(&s.cancel, &attempt) && !s.complete && s.error.is_none()
                });
                if waiting {
                    this.cancel_auth(cx);
                }
            });
        })
        .detach();
    }
}
impl Drop for Accounts {
    fn drop(&mut self) {
        if let Some(signin) = &self.signin {
            signin.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_usage_failures_back_off_until_success_or_manual_refresh() {
        let offline = || {
            Err(FetchError {
                message: "offline".into(),
                unavailable: false,
            })
        };
        let mut state = Cached::default();
        let mut now = Instant::now();
        assert!(state.begin_refresh(false, now));
        for seconds in [60, 120, 240, 480, 900, 900] {
            state.complete(offline());
            now += Duration::from_secs(seconds);
            assert!(!state.begin_refresh(false, now - Duration::from_secs(1)));
            assert!(state.begin_refresh(false, now));
            assert!(!state.begin_refresh(true, now));
        }
        state.complete(offline());
        assert!(state.begin_refresh(true, now));
        state.complete(offline());
        now += Duration::from_secs(60);
        assert!(state.begin_refresh(false, now));
        state.complete(Ok(Snapshot::default()));
        assert!(!state.begin_refresh(false, now + Duration::from_secs(899)));
        now += Duration::from_secs(900);
        assert!(state.begin_refresh(false, now));
        state.complete(offline());
        assert!(state.begin_refresh(false, now + Duration::from_secs(60)));
        state.complete(Err(FetchError {
            message: "signed out".into(),
            unavailable: true,
        }));
        assert!(!state.begin_refresh(false, now + Duration::from_secs(959)));
        assert!(state.begin_refresh(false, now + Duration::from_secs(960)));
    }

    #[test]
    fn a_clean_turn_only_shortens_temporary_backoff_and_respects_the_floor() {
        let mut state = Cached::default();
        let now = Instant::now();
        assert!(!state.retry_after_turn());
        for _ in 0..5 {
            state.complete(Err(FetchError {
                message: "offline".into(),
                unavailable: false,
            }));
        }
        state.attempted = Some(now);
        assert!(state.retry_after_turn());
        assert!(!state.begin_refresh(false, now + Duration::from_secs(59)));
        assert!(state.retry_after_turn());
        assert!(state.begin_refresh(false, now + Duration::from_secs(60)));
        assert!(!state.retry_after_turn());
        state.complete(Err(FetchError {
            message: "signed out".into(),
            unavailable: true,
        }));
        assert!(!state.retry_after_turn());
        assert!(!state.begin_refresh(false, now + Duration::from_secs(120)));
    }

    #[gpui::test]
    fn a_completed_turn_only_shortens_its_own_usage_key(cx: &mut gpui::TestAppContext) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| install(store, cx));
        let center = cx.update(|cx| get(cx).unwrap());
        center.update(cx, |center, cx| {
            let profile = center.profile(accounts::DEFAULT);
            let used = Key::new(Kind::Pi, profile.clone(), Some("pi:anthropic/a"));
            let other = Key::new(Kind::Pi, profile, Some("openai-codex/b"));
            let second = Key::new(Kind::Pi, center.profile("second"), Some("anthropic/c"));
            for key in [&used, &other, &second] {
                let state = center.usage.entry(key.clone()).or_default();
                for _ in 0..3 {
                    state.complete(Err(FetchError {
                        message: "offline".into(),
                        unavailable: false,
                    }));
                }
            }
            center.retry_after_turn(used.clone(), cx);
            assert_eq!(center.usage[&used].temporary_failures, 1);
            assert_eq!(center.usage[&other].temporary_failures, 3);
            assert_eq!(center.usage[&second].temporary_failures, 3);
        });
    }

    #[test]
    fn an_elapsed_reset_keeps_its_five_minute_refresh_ceiling() {
        let now = Instant::now();
        let mut state = Cached::default();
        state.complete(Ok(Snapshot {
            updated_at: 1,
            windows: vec![usage::Window {
                used_percent: 100.,
                minutes: 300,
                resets_at: Some(2),
            }],
            ..Default::default()
        }));
        state.attempted = Some(now);
        for _ in 0..5 {
            state.complete(Err(FetchError {
                message: "offline".into(),
                unavailable: false,
            }));
        }
        assert!(state.snapshot.is_some());
        assert!(!state.begin_refresh(false, now + Duration::from_secs(299)));
        assert!(state.begin_refresh(false, now + Duration::from_secs(300)));
    }

    #[test]
    fn usage_cache_preserves_stale_data_on_errors_and_separates_accounts_and_pi_billing() {
        let snapshot = Snapshot {
            windows: vec![usage::Window {
                used_percent: 40.,
                minutes: 300,
                resets_at: None,
            }],
            ..Default::default()
        };
        let mut state = Cached::default();
        state.complete(Ok(snapshot));
        state.complete(Err(FetchError {
            message: "Offline".into(),
            unavailable: false,
        }));
        assert_eq!(
            state.snapshot.as_ref().unwrap().windows[0].used_percent,
            40.
        );
        state.complete(Err(FetchError {
            message: "Not signed in".into(),
            unavailable: true,
        }));
        assert!(state.snapshot.is_none());
        assert_ne!(
            Key::new(Kind::Codex, Profile::new("a", Path::new("/fixture")), None),
            Key::new(Kind::Codex, Profile::new("b", Path::new("/fixture")), None)
        );
        assert_eq!(
            Key::new(Kind::Pi, Profile::default(), Some("anthropic/model-a")),
            Key::new(Kind::Pi, Profile::default(), Some("pi:anthropic/model-b"))
        );
        assert_ne!(
            Key::new(Kind::Pi, Profile::default(), Some("anthropic/model")),
            Key::new(Kind::Pi, Profile::default(), Some("openai-codex/model"))
        );
    }
    #[gpui::test]
    fn claude_token_logins_show_their_method_instead_of_a_sign_in(cx: &mut gpui::TestAppContext) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| install(store, cx));
        let center = cx.update(|cx| get(cx).unwrap());
        center.update(cx, |center, cx| {
            center.identities.insert(
                (Kind::Claude, accounts::DEFAULT.into()),
                accounts::Identity {
                    email: Some("old@example.com".into()),
                    ..Default::default()
                },
            );
            let key = Key::new(Kind::Claude, center.profile(accounts::DEFAULT), None);
            assert!(
                center
                    .shown_identity(Kind::Claude, accounts::DEFAULT)
                    .is_some()
            );
            center
                .usage
                .entry(key.clone())
                .or_default()
                .complete(Ok(Snapshot {
                    claude_auth: Some(usage::ClaudeAuth::ApiKey),
                    ..Default::default()
                }));
            let status = center.status(Kind::Claude, accounts::DEFAULT);
            assert!(status.tone == Tone::Ready);
            assert_eq!(status.label, "Using API key");
            assert!(
                center
                    .shown_identity(Kind::Claude, accounts::DEFAULT)
                    .is_none()
            );
            // Only a token login takes streamed windows.
            assert!(!center.sync_claude_token_windows(cx));
            center
                .usage
                .get_mut(&key)
                .unwrap()
                .snapshot
                .as_mut()
                .unwrap()
                .claude_auth = Some(usage::ClaudeAuth::OauthToken);
            assert_eq!(
                center.status(Kind::Claude, accounts::DEFAULT).label,
                "Signed in with Claude token"
            );
        });
    }

    #[gpui::test]
    fn codex_auth_expiry_overrides_stale_snapshot_and_stops_retry_backoff(
        cx: &mut gpui::TestAppContext,
    ) {
        let store = Arc::new(std::sync::Mutex::new(
            natsu_core::store::Store::open(Path::new(":memory:")).unwrap(),
        ));
        cx.update(|cx| install(store, cx));
        let center = cx.update(|cx| get(cx).unwrap());
        let expiry = "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.";

        center.update(cx, |center, _cx| {
            let key = Key::new(Kind::Codex, center.profile(accounts::DEFAULT), None);
            let snapshot = Snapshot {
                windows: vec![usage::Window {
                    used_percent: 30.,
                    minutes: 10080,
                    resets_at: None,
                }],
                updated_at: usage::now_ms(),
                ..Default::default()
            };

            // 1. Even if a stale snapshot with >20% headroom coexists with an auth error,
            //    Accounts::status must not report Tone::Ready.
            let state = center.usage.entry(key.clone()).or_default();
            state.snapshot = Some(snapshot.clone());
            state.error = Some(FetchError {
                message: expiry.into(),
                unavailable: false,
            });
            let status = center.status(Kind::Codex, accounts::DEFAULT);
            assert!(status.tone == Tone::Unknown);
            assert_eq!(status.label, expiry);

            // 2. Completing a refresh with a Codex auth-expiry error clears the stale snapshot
            //    and disables short-interval retry backoff.
            let now = Instant::now();
            let state = center.usage.get_mut(&key).unwrap();
            state.attempted = Some(now);
            state.complete(Ok(snapshot.clone()));
            assert!(center.status(Kind::Codex, accounts::DEFAULT).tone == Tone::Ready);

            let state = center.usage.get_mut(&key).unwrap();
            state.complete(Err(FetchError {
                message: "Offline".into(),
                unavailable: false,
            }));
            assert!(state.snapshot.is_some());
            assert_eq!(state.temporary_failures, 1);
            assert!(center.status(Kind::Codex, accounts::DEFAULT).tone == Tone::Ready);

            let state = center.usage.get_mut(&key).unwrap();
            state.attempted = Some(now);
            state.complete(Err(FetchError {
                message: expiry.into(),
                unavailable: false,
            }));
            assert!(state.snapshot.is_none());
            assert_eq!(state.temporary_failures, 0);
            assert!(!state.retry_after_turn());
            assert!(!state.begin_refresh(false, now + Duration::from_secs(60)));
            assert!(center.status(Kind::Codex, accounts::DEFAULT).tone == Tone::Unknown);
        });
    }

    #[test]
    fn account_label_translates_default_and_preserves_custom_names() {
        use natsu_core::i18n::{Locale, locale, set_locale};
        let prev = locale();
        let default = Account {
            id: accounts::DEFAULT.into(),
            provider: "codex".into(),
            label: "Default account".into(),
        };
        let renamed = Account {
            id: accounts::DEFAULT.into(),
            provider: "codex".into(),
            label: "Work".into(),
        };
        set_locale(Locale::ZhCn);
        assert_eq!(account_label(&default), "默认账号");
        assert_eq!(account_label(&renamed), "Work");
        set_locale(Locale::En);
        assert_eq!(account_label(&default), "Default account");
        assert_eq!(account_label(&renamed), "Work");
        set_locale(prev);
    }

    #[test]
    fn error_text_translates_known_provider_errors_and_keeps_unknown_raw() {
        use natsu_core::i18n::{Locale, locale, set_locale};
        use natsu_core::usage::{antigravity as agy, claude_query};
        let prev = locale();
        set_locale(Locale::ZhCn);
        for message in [
            agy::CLI_UNAVAILABLE,
            agy::SIGN_IN_REQUIRED,
            agy::TIMED_OUT,
            agy::UNAVAILABLE,
            agy::ERROR,
            claude_query::NOT_TOKEN,
            claude_query::LOGIN_UNKNOWN,
            claude_query::TIMED_OUT,
            claude_query::NO_FIGURES,
            "Sign in with claude auth login, then refresh usage.",
            "Sign in with codex login, then refresh usage.",
            "Claude is not signed in.",
            "Claude sign-in expired. Run claude auth login, then refresh.",
            "Claude usage request failed (503).",
            "Devin CLI not found",
            "Codex CLI not installed",
            "Devin not signed in",
            "Devin usage request failed (500)",
            "OpenCode Go not connected",
            "OpenCode Go usage request failed (502)",
            "Sign in to this provider through Pi, then refresh usage.",
            "No subscription usage is available for Grok.",
            "Provider request timed out",
            "Sign-in cancelled",
        ] {
            let translated = error_text(message);
            assert_ne!(
                translated, message,
                "expected Chinese translation for {message:?}"
            );
        }
        assert!(
            error_text("Sign in with claude auth login, then refresh usage.")
                .contains("claude auth login")
        );
        assert!(
            error_text("Sign in with codex login, then refresh usage.").contains("codex login")
        );
        assert_eq!(error_text("Devin CLI not found"), "未找到 Devin CLI");
        assert_eq!(error_text("Offline"), "Offline");

        set_locale(Locale::En);
        assert_eq!(error_text("Devin CLI not found"), "Devin CLI not found");
        assert_eq!(
            error_text("Sign in with codex login, then refresh usage."),
            "Sign in with codex login, then refresh usage."
        );
        set_locale(prev);
    }
}
