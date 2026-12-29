//! What the first message after a switch tells the incoming provider.
use super::*;
use natsu_core::agent::{Handoff, ProviderSwitch};
use std::path::Path;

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
