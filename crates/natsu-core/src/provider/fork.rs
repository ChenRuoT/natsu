//! Non-destructive native provider session fork with automatic portable fallback.
//! Never calls `thread/revert` and never discards the parent session's warm process.
use super::*;

pub fn supports_native_fork(kind: Kind) -> bool {
    matches!(kind, Kind::Pi | Kind::Omp | Kind::OpenCode)
}

/// Which turn of the parent conversation is being forked *after*.
/// `user_position` holds `{ index, total }` of the target turn's user message
/// among all user messages in the parent chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ForkTarget<'a> {
    /// Provider turn ID of the user message immediately *after* the fork point,
    /// when forking at an earlier turn.
    pub next_user_turn_id: Option<&'a str>,
    /// Position of the target turn's user message (0-based `index`, `total` user messages).
    pub user_position: Option<UserPosition>,
}

impl ForkTarget<'_> {
    /// Whether the fork point is at the end of the latest turn (no subsequent user turn).
    pub fn is_latest(&self) -> bool {
        self.user_position.is_none_or(|at| at.index + 1 >= at.total)
    }

    /// Position of the next user message (the first message excluded from the fork),
    /// when forking at an earlier turn.
    pub fn next_user_position(&self) -> Option<UserPosition> {
        let at = self.user_position?;
        if at.index + 1 < at.total {
            Some(UserPosition {
                index: at.index + 1,
                total: at.total,
            })
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForkOutcome {
    Native { provider_id: String },
    PortableFallback { reason: String },
}

/// Select the Pi/Omp `entryId` from `get_fork_messages` for `target`.
pub(super) fn select_pi_fork_entry<'e>(
    entries: &'e [String],
    target: ForkTarget<'_>,
) -> Result<&'e str, String> {
    if let Some(next) = target.next_user_position() {
        if entries.len() != next.total {
            return Err(format!(
                "The provider's history has {} user messages and this chat has {}, so an earlier turn cannot be matched safely.",
                entries.len(),
                next.total
            ));
        }
        return entries
            .get(next.index)
            .map(String::as_str)
            .ok_or_else(|| "Target fork message not found in provider history".into());
    }
    entries
        .last()
        .map(String::as_str)
        .ok_or_else(|| "Provider has no forkable messages".into())
}

pub(super) fn pi_fork_params(entry_id: &str) -> Value {
    json!({ "entryId": entry_id })
}

/// Non-destructive native provider fork. Returns the newly created child
/// `provider_id`, leaving the parent session and its warm process untouched.
pub fn fork_session(request: Request, target: ForkTarget<'_>) -> Result<String, String> {
    if !supports_native_fork(request.kind) || request.settings.text_only {
        return Err(format!(
            "{} does not support native session forking",
            request.kind.label()
        ));
    }
    if request.kind == Kind::OpenCode {
        return super::opencode::fork(&request, target);
    }
    let session = request
        .provider_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or("The conversation has no saved provider session to fork")?;
    // Strictly non-destructive: do NOT call parked::discard_session(&request).
    // Spawn an ephemeral RPC process solely to branch a new session ID.
    let mut command = Command::new(&request.binary);
    super::child_environment(&mut command, &request.settings.environment);
    request.settings.account.apply(request.kind, &mut command)?;
    pi::configure(&mut command, &request, false);
    command
        .current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    process::isolate(&mut command);
    let mut wire = parked::Wire::spawn(&mut command, &request)?;
    let mut rpc = PiForkRpc {
        wire: &mut wire,
        serial: 200,
    };
    let state = rpc.call("get_state", json!({}))?;
    if rewind::pi_binding(&state).as_deref() != Some(session) {
        return Err("Pi resumed a different session; parent session was preserved".into());
    }
    if state["isStreaming"] == true || state["isCompacting"] == true {
        return Err("Stop the current turn before forking this session".into());
    }
    let messages = rpc.call("get_fork_messages", json!({}))?;
    let entries = rewind::fork_entries(&messages);
    let entry = select_pi_fork_entry(&entries, target)?;
    let fork = rpc.call("fork", pi_fork_params(entry))?;
    if fork["cancelled"] == true {
        return Err("Provider fork was cancelled".into());
    }
    let state = rpc.call("get_state", json!({}))?;
    let forked_id = rewind::pi_binding(&state)
        .ok_or_else(|| "Provider did not expose the forked session ID".to_owned())?;
    if forked_id == session {
        return Err("Provider returned the parent session ID instead of a new branch".into());
    }
    Ok(forked_id)
}

/// Prefer native provider fork when supported and bound; otherwise (or on any
/// non-fatal native fork error) fall back cleanly to portable history mode.
pub fn fork_session_or_fallback(request: Request, target: ForkTarget<'_>) -> ForkOutcome {
    if !supports_native_fork(request.kind) || request.settings.text_only {
        return ForkOutcome::PortableFallback {
            reason: format!(
                "{} does not support native session forking",
                request.kind.label()
            ),
        };
    }
    if request
        .provider_id
        .as_deref()
        .is_none_or(|id| id.trim().is_empty())
    {
        return ForkOutcome::PortableFallback {
            reason: "The conversation has no saved provider session yet".into(),
        };
    }
    match fork_session(request, target) {
        Ok(provider_id) => ForkOutcome::Native { provider_id },
        Err(reason) => ForkOutcome::PortableFallback { reason },
    }
}

struct PiForkRpc<'a> {
    wire: &'a mut parked::Wire,
    serial: u64,
}

impl PiForkRpc<'_> {
    fn call(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        self.serial += 1;
        let id = json!(format!("native-fork-{}", self.serial));
        params["id"] = id.clone();
        params["type"] = method.into();
        write_json(&mut self.wire.stdin, params)?;
        let started = Instant::now();
        let timeout = Duration::from_secs(if method == "get_state" { 45 } else { 15 });
        loop {
            if started.elapsed() > timeout {
                return Err(format!(
                    "Provider did not confirm {method}; parent session was preserved"
                ));
            }
            match self.wire.rx.recv_timeout(TICK) {
                Ok(Ok((_, line))) => {
                    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                        continue;
                    };
                    if value["id"] != id || value["type"] != "response" {
                        continue;
                    }
                    if value["success"] != true {
                        return Err(value["error"]
                            .as_str()
                            .unwrap_or("Provider rejected fork")
                            .into());
                    }
                    return Ok(value["data"].clone());
                }
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!(
                        "Provider exited before confirming {method}; parent session was preserved"
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pi_omp_and_opencode_advertise_native_fork() {
        for kind in Kind::ALL {
            assert_eq!(
                supports_native_fork(kind),
                matches!(kind, Kind::Pi | Kind::Omp | Kind::OpenCode),
                "unexpected native fork support for {kind:?}"
            );
        }
    }

    #[test]
    fn pi_fork_entry_selection_matches_earlier_and_latest_turns() {
        let entries = vec!["e0".into(), "e1".into(), "e2".into()];
        // Forking after turn 0 (of 3) branches before user message 1 ("e1").
        let earlier = ForkTarget {
            next_user_turn_id: None,
            user_position: Some(UserPosition { index: 0, total: 3 }),
        };
        assert_eq!(select_pi_fork_entry(&entries, earlier).unwrap(), "e1");
        assert_eq!(pi_fork_params("e1"), json!({ "entryId": "e1" }));

        // Forking after the latest turn picks the latest entry.
        let latest = ForkTarget {
            next_user_turn_id: None,
            user_position: Some(UserPosition { index: 2, total: 3 }),
        };
        assert_eq!(select_pi_fork_entry(&entries, latest).unwrap(), "e2");

        // History mismatch on earlier turn fails cleanly so caller falls back.
        let mismatched = ForkTarget {
            next_user_turn_id: None,
            user_position: Some(UserPosition { index: 0, total: 4 }),
        };
        assert!(select_pi_fork_entry(&entries, mismatched).is_err());

        // Empty provider history fails cleanly.
        assert!(select_pi_fork_entry(&[], ForkTarget::default()).is_err());
    }

    #[test]
    fn unsupported_providers_and_unbound_sessions_fall_back_to_portable_history() {
        let make_request = |kind: Kind, provider_id: Option<&str>| Request {
            kind,
            binary: PathBuf::from("/nonexistent-natsu-fork-binary"),
            cwd: PathBuf::from("/tmp"),
            prompt: String::new(),
            provider_id: provider_id.map(str::to_owned),
            model: None,
            settings: Settings::default(),
        };

        // Unsupported providers (e.g. Claude, Codex, Cursor, Grok) always downgrade.
        for kind in [
            Kind::Claude,
            Kind::Codex,
            Kind::Cursor,
            Kind::Grok,
            Kind::Fx,
            Kind::Hermes,
            Kind::Antigravity,
            Kind::Devin,
            Kind::Dsh,
        ] {
            let outcome =
                fork_session_or_fallback(make_request(kind, Some("sess-1")), ForkTarget::default());
            assert!(
                matches!(outcome, ForkOutcome::PortableFallback { .. }),
                "{kind:?} should fall back to portable history"
            );
        }

        // Supported provider with no provider_id downgrades without spawning.
        let unbound = fork_session_or_fallback(make_request(Kind::Pi, None), ForkTarget::default());
        assert!(matches!(unbound, ForkOutcome::PortableFallback { .. }));

        // Supported provider whose native binary fails to spawn downgrades cleanly.
        let spawn_err = fork_session_or_fallback(
            make_request(Kind::Pi, Some("sess-1")),
            ForkTarget::default(),
        );
        assert!(matches!(spawn_err, ForkOutcome::PortableFallback { .. }));
    }
}
