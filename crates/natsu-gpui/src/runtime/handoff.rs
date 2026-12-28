//! App.tsx / handoffTurn.ts's bounded recap from the outgoing bound provider.
use super::*;
use natsu_core::agent::{AccessMode, Decision, Handoff, ProviderSwitch, SwitchReason};
use std::{path::Path, sync::mpsc, time::Instant};

pub(super) fn prepare(
    session: i64,
    source: &ProviderSwitch,
    cwd: &str,
    user_request: &str,
    rows: &[Row],
    root: Option<std::path::PathBuf>,
    user_cancel: Arc<AtomicBool>,
) -> Handoff {
    let kind = Kind::from_id(&source.from);
    let cwd = if source.cwd.is_empty() {
        cwd
    } else {
        &source.cwd
    };
    let mut brief = String::new();
    let mut binding = source.provider_id.clone();
    let has_edits = rows.iter().filter(|row| row.role == "tool").any(|row| {
        serde_json::from_str::<natsu_core::tool::ToolCall>(&row.text)
            .ok()
            .is_some_and(|tool| {
                matches!(
                    tool.summary().0.as_str(),
                    "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
                )
            })
    });
    let ended_in_error_or_limit = rows.last().is_some_and(|last| {
        last.role == "error" || natsu_core::response::is_handoff_error_text(&last.text)
    });
    if !source.skip_outgoing_recap
        && source.reason == SwitchReason::ManualSwitch
        && !ended_in_error_or_limit
        && source.provider_id.is_some()
        && has_edits
        && !user_cancel.load(Ordering::Relaxed)
        && let Some(binary) = provider::resolve(kind)
    {
        let cancel = Arc::new(AtomicBool::new(false));
        let timer_cancel = cancel.clone();
        let (settled, settlement) = mpsc::channel();
        let timer = std::thread::spawn(move || {
            let started = Instant::now();
            loop {
                if user_cancel.load(Ordering::Relaxed)
                    || started.elapsed() >= Duration::from_secs(45)
                {
                    timer_cancel.store(true, Ordering::Relaxed);
                    break;
                }
                match settlement.recv_timeout(Duration::from_millis(25)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        let mut account = source.account.clone();
        if account.id != natsu_core::accounts::DEFAULT && account.root.is_none() {
            account.root = root;
        }
        let request = Request {
            kind,
            binary,
            cwd: cwd.into(),
            prompt: natsu_core::response::outgoing_handoff_prompt(user_request),
            provider_id: source.provider_id.clone(),
            model: source.model.clone(),
            settings: Settings {
                account,
                model: source.model.clone(),
                model_settings: source.model_settings.clone(),
                effort: source.effort.clone(),
                fast: source.fast,
                service_tier: source.service_tier.clone(),
                thinking: source.thinking,
                access: AccessMode::Supervised,
                ..Default::default()
            },
        };
        let (controls, control_rx) = mpsc::channel();
        let mut usage_limited = false;
        let run_result = natsu_core::process::owned_by(session, || {
            provider::run_with_controls(request, cancel.clone(), Some(control_rx), |events| {
                for event in events {
                    match event {
                        Event::Text(text) => {
                            // The retained packet is at most 1,800 characters.
                            // Ignore an unhelpful oversized recap without
                            // introducing another provider failure condition.
                            if brief.len() < 64 * 1024 {
                                let mut end = text.len().min(64 * 1024 - brief.len());
                                while !text.is_char_boundary(end) {
                                    end -= 1;
                                }
                                brief.push_str(&text[..end]);
                            }
                        }
                        Event::SessionId(id) => binding = Some(id),
                        Event::UsageLimited(_) => usage_limited = true,
                        Event::Approval(request) => {
                            let _ = controls.send(Control {
                                id: request.id,
                                decision: Decision::Deny,
                            });
                        }
                        Event::Question(request) => {
                            let _ = controls.send(Control {
                                id: request.id,
                                decision: Decision::Deny,
                            });
                        }
                        _ => {}
                    }
                }
                Ok(())
            })
        });
        let _ = settled.send(());
        let _ = timer.join();
        if run_result.is_err()
            || usage_limited
            || cancel.load(Ordering::Relaxed)
            || natsu_core::response::is_handoff_error_text(&brief)
        {
            brief.clear();
        }
    }
    forget_source(source, cwd);
    if let Some(id) = binding.filter(|id| Some(id) != source.provider_id.as_ref()) {
        provider::forget_session(kind, &id, &source.account.id, Path::new(cwd));
    }
    Handoff {
        from: source.from.clone(),
        brief: natsu_core::response::choose_handoff_brief(&brief, rows),
        reason: source.reason,
        ..Default::default()
    }
}

/// The switch is final once a message is sent, so the outgoing thread goes.
pub(super) fn forget_source(source: &ProviderSwitch, cwd: &str) {
    let cwd = if source.cwd.is_empty() {
        cwd
    } else {
        &source.cwd
    };
    if let Some(id) = &source.provider_id {
        let kind = Kind::from_id(&source.from);
        provider::forget_session(kind, id, &source.account.id, Path::new(cwd));
    }
}

/// What the provider gets around the user's message when its session knows
/// nothing of this chat yet: the handoff the card showed, or else the recent
/// history. A closed card means neither.
pub(super) fn with_earlier_work(
    prompt: String,
    handoff: Option<&Handoff>,
    earlier: &[Row],
) -> String {
    match handoff {
        Some(handoff) if handoff.dismissed => prompt,
        Some(handoff) => natsu_core::response::wrap_handoff_prompt(
            &handoff.from,
            handoff.reason,
            &handoff.brief,
            &prompt,
        ),
        None if earlier.is_empty() => prompt,
        None => {
            let mut history = String::new();
            for row in earlier
                .iter()
                .rev()
                .filter(|r| matches!(r.role.as_str(), "user" | "assistant"))
            {
                if history.len() + row.text.len() > 32_000 {
                    break;
                }
                history = format!("{}: {}\n\n{history}", row.role, row.text);
            }
            format!(
                "Continue this conversation, using the prior messages as context.\n\n{history}\nCurrent user message:\n{prompt}"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_provider_gets_what_the_card_showed_and_nothing_once_it_is_closed() {
        let mut transcript = Transcript::default();
        transcript.begin("user");
        transcript.append("Refactor the parser");
        transcript.begin("assistant");
        transcript.append("Parser done.");
        let mut handoff = Handoff {
            from: "claude".into(),
            brief: natsu_core::response::handoff(&transcript.rows),
            ..Default::default()
        };
        let shown = handoff.brief.clone();
        assert!(shown.contains("Parser done."));
        let prompt = |handoff: Option<&Handoff>, rows: &[Row]| {
            with_earlier_work("Now the lexer".into(), handoff, rows)
        };
        let sent = prompt(Some(&handoff), &transcript.rows);
        assert!(sent.contains(&format!("<handoff>\n{shown}\n</handoff>")));

        handoff.dismissed = true;
        assert_eq!(prompt(Some(&handoff), &transcript.rows), "Now the lexer");

        // Without any handoff, a lost session still gets its history.
        assert!(prompt(None, &transcript.rows).contains("assistant: Parser done."));
        assert_eq!(prompt(None, &[]), "Now the lexer");
    }
}
