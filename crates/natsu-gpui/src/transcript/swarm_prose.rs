//! The plan editor owns the structured proposal. Keep surrounding prose and
//! a short receipt in the transcript, including when reopening a saved lead.
use super::TranscriptView;
use natsu_core::i18n::{tr, tr_fmt};

const OPEN: &str = "<natsu_proposal>";
const CLOSE: &str = "</natsu_proposal>";

impl TranscriptView {
    pub(crate) fn attach_swarm(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.swarm_attached {
            self.swarm_attached = true;
            // Hydration can finish after the first history paint.
            if let Some(start) = self
                .source
                .iter()
                .position(|row| row.role == "assistant" && row.text.contains(OPEN))
            {
                let start = self.source[..=start]
                    .iter()
                    .rposition(|r| r.first)
                    .unwrap_or(0);
                self.rebuild(start, cx);
            }
        }
    }
}

pub(super) fn display(mut text: String, streaming: bool) -> String {
    let Some(start) = text.find(OPEN) else {
        if streaming
            && let Some(at) = text.rfind('<')
            && OPEN.starts_with(&text[at..])
        {
            text.truncate(at);
        }
        return text;
    };
    // Leave inline examples and fenced code alone.
    let prefix = &text[..start];
    if !prefix
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .trim()
        .is_empty()
        || !prefix.matches("```").count().is_multiple_of(2)
        || !prefix.matches("~~~").count().is_multiple_of(2)
    {
        return text;
    }
    let body = &text[start + OPEN.len()..];
    let Some((json, tail)) = body.split_once(CLOSE) else {
        if streaming {
            text.truncate(start);
            text.push_str(tr("Planning the swarm…"));
        }
        return text;
    };
    // Do not swallow diagnostics, incomplete plans or unrelated XML.
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return text;
    };
    let Some(members) = value["members"].as_array() else {
        return text;
    };
    if !value["title"].is_string() || !value["summary"].is_string() || members.is_empty() {
        return text;
    }
    let n = members.len();
    let count = if n == 1 {
        tr_fmt("· {n} member", &[("n", &n)])
    } else {
        tr_fmt("· {n} members", &[("n", &n)])
    };
    format!("{prefix}**Swarm** {count}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposal_preview_preserves_prose_examples_and_diagnostics() {
        let json = r#"{"title":"Atlas","summary":"Plan","members":[{"name":"review"}]}"#;
        let plan = format!("{OPEN}{json}{CLOSE}");
        let text = format!("Before\n{plan}\nAfter");
        let visible = display(text, false);
        assert!(
            visible.starts_with("Before\n")
                && visible.ends_with("\nAfter")
                && !visible.contains(json)
        );
        for raw in [
            format!("```xml\n{plan}\n```"),
            format!("Example: {plan}"),
            format!("{OPEN}oops{CLOSE}"),
            format!("{OPEN}{json}"),
        ] {
            assert_eq!(display(raw.clone(), false), raw);
        }
        assert_eq!(display("Before\n<natsu_prop".into(), true), "Before\n");
        assert!(!display(format!("{OPEN}{json}"), true).contains(json));
    }
}
