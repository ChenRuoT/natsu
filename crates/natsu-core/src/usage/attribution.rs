//! What used a quota window: the turns Natsu saved during it, by model and by
//! project. Tokens only rank them. Providers do not publish how tokens turn
//! into quota, and use outside Natsu is not here, so this never states a share
//! of the quota itself.
use super::{
    statistics::{count, unique_turns, Counted, Totals, UsageTurn},
    QuotaSampleKey,
};
use std::collections::HashMap;

/// One model or project and its turns in the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Share {
    /// Tells rows apart and finds the same model or project in another
    /// window: a name can be spelled differently or belong to two providers.
    pub key: String,
    /// The providers its turns ran on, in the order they appear.
    pub providers: Vec<String>,
    /// The model without its provider prefix, or the project's folder. `None`
    /// for turns saved without one.
    pub name: Option<String>,
    pub totals: Totals,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attribution {
    pub total: Totals,
    /// Most tokens first.
    pub models: Vec<Share>,
    pub projects: Vec<Share>,
}

/// The model families a window covers: all of them for `None`. The inner list
/// is empty for a scoped window whose name Natsu cannot match to models.
fn families(window_id: &str) -> Option<Vec<&'static str>> {
    let scope = window_id.strip_prefix("group:")?.to_lowercase();
    Some(
        [
            "gemini", "claude", "gpt", "opus", "sonnet", "haiku", "fable",
        ]
        .into_iter()
        .filter(|family| scope.contains(family))
        .collect(),
    )
}

/// Whether Natsu can tell which turns count toward this window.
pub fn attributable(key: &QuotaSampleKey) -> bool {
    families(&key.window_id).is_none_or(|families| !families.is_empty())
}

fn counts_toward(
    turn: &UsageTurn,
    key: &QuotaSampleKey,
    families: Option<&[&str]>,
    sole_account: bool,
) -> bool {
    if turn.provider != key.provider
        // A session on another machine uses the login of that machine.
        || crate::remote::parse_remote_path(&turn.project).is_some()
    {
        return false;
    }
    let account = match &turn.account {
        Some(account) => *account == key.account_id,
        None => sole_account,
    };
    if !account {
        return false;
    }
    let model = model_name(turn).unwrap_or_default().to_lowercase();
    // OpenCode's windows are its Go plan's; Pi's belong to one login.
    let plan = match (key.provider.as_str(), key.billing.as_str()) {
        ("opencode", _) => Some("opencode-go"),
        (_, "") => None,
        (_, billing) => Some(billing),
    };
    if plan.is_some_and(|plan| {
        model
            .strip_prefix(plan)
            .is_none_or(|rest| !rest.starts_with('/'))
    }) {
        return false;
    }
    families.is_none_or(|families| families.iter().any(|family| model.contains(family)))
}

fn model_name(turn: &UsageTurn) -> Option<&str> {
    let model = turn.model.as_deref()?;
    let name = model
        .strip_prefix(turn.provider.as_str())
        .and_then(|rest| rest.strip_prefix(':'))
        .unwrap_or(model);
    (!name.is_empty()).then_some(name)
}

/// Collects shares, keeping the first spelling of a name.
#[derive(Default)]
struct Ranking {
    index: HashMap<String, usize>,
    shares: Vec<Share>,
}
impl Ranking {
    fn add(&mut self, key: String, name: Option<&str>, turn: &UsageTurn, counted: &Counted) {
        let at = *self.index.entry(key).or_insert_with_key(|key| {
            self.shares.push(Share {
                key: key.clone(),
                name: name.map(str::to_owned),
                ..Default::default()
            });
            self.shares.len() - 1
        });
        let share = &mut self.shares[at];
        if !share.providers.contains(&turn.provider) {
            share.providers.push(turn.provider.clone());
        }
        share.totals.add(counted);
    }
    fn ranked(mut self) -> Vec<Share> {
        self.shares
            .sort_by(|a, b| b.totals.tokens().total_cmp(&a.totals.tokens()));
        self.shares
    }
}

/// The turns that started in `[start, end)` and count toward `key`'s window.
/// A turn whose account was not saved counts when the provider has only one.
pub fn attribute(
    turns: &[UsageTurn],
    key: &QuotaSampleKey,
    sole_account: bool,
    start: i64,
    end: i64,
) -> Attribution {
    let families = families(&key.window_id);
    collect(turns, start, end, |turn| {
        counts_toward(turn, key, families.as_deref(), sole_account)
    })
}

/// The turns of `providers` that started in `[start, end)`, whichever quota
/// they count toward. Those on another machine use the login of that machine.
pub fn recorded(
    turns: &[UsageTurn],
    providers: impl Fn(&str) -> bool,
    start: i64,
    end: i64,
) -> Attribution {
    collect(turns, start, end, |turn| {
        providers(&turn.provider) && crate::remote::parse_remote_path(&turn.project).is_none()
    })
}

fn collect(
    turns: &[UsageTurn],
    start: i64,
    end: i64,
    counts: impl Fn(&UsageTurn) -> bool,
) -> Attribution {
    let mut total = Totals::default();
    let (mut models, mut projects) = (Ranking::default(), Ranking::default());
    for turn in unique_turns(turns) {
        if turn.at < start || turn.at >= end || !counts(turn) {
            continue;
        }
        let counted = count(turn, None);
        total.add(&counted);
        let model = model_name(turn);
        let key = format!("{}:{}", turn.provider, model.unwrap_or_default());
        models.add(key, model, turn, &counted);
        let project = (!turn.project.is_empty()).then_some(turn.project.as_str());
        let key = crate::files::path_key(&turn.project);
        projects.add(key, project, turn, &counted);
    }
    Attribution {
        total,
        models: models.ranked(),
        projects: projects.ranked(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::statistics::Metrics;

    fn turn(at: i64, provider: &str, model: &str, project: &str, tokens: f64) -> UsageTurn {
        UsageTurn {
            id: Some(format!("{at}-{provider}-{model}")),
            at,
            provider: provider.into(),
            model: (!model.is_empty()).then(|| format!("{provider}:{model}")),
            metrics: Metrics {
                input_tokens: Some(tokens),
                ..Default::default()
            },
            project: project.into(),
            account: Some("default".into()),
            ..Default::default()
        }
    }
    fn names(shares: &[Share]) -> Vec<(Option<&str>, f64)> {
        shares
            .iter()
            .map(|share| (share.name.as_deref(), share.totals.tokens()))
            .collect()
    }

    #[test]
    fn ranks_the_windows_turns_by_model_and_project() {
        let key = QuotaSampleKey::summary("claude", "default", "", 300);
        let mut cached = turn(120, "claude", "opus", "/b", 10.);
        cached.metrics.cache_read_tokens = Some(90.);
        let turns = [
            turn(99, "claude", "opus", "/a", 1_000.),
            turn(100, "claude", "haiku", "/a", 30.),
            cached.clone(),
            // A fork keeps the original turn; it is counted once.
            cached,
            turn(130, "claude", "", "/a/", 5.),
            turn(140, "codex", "gpt", "/a", 1_000.),
            turn(150, "claude", "opus", "remote://box/a", 1_000.),
            turn(200, "claude", "opus", "/a", 1_000.),
        ];
        let result = attribute(&turns, &key, false, 100, 200);
        assert_eq!(result.total.turns, 3);
        assert_eq!(result.total.tokens(), 135.);
        assert_eq!(result.total.reads, 90.);
        assert_eq!(
            names(&result.models),
            [(Some("opus"), 100.), (Some("haiku"), 30.), (None, 5.)]
        );
        assert_eq!(
            names(&result.projects),
            [(Some("/b"), 100.), (Some("/a"), 35.)]
        );
        assert_eq!(
            attribute(&turns, &key, false, 300, 400),
            Attribution::default()
        );
    }

    #[test]
    fn keeps_accounts_apart_and_guesses_only_with_one() {
        let mut work = turn(1, "codex", "gpt", "/a", 10.);
        work.account = Some("work".into());
        let mut unknown = turn(2, "codex", "gpt", "/a", 5.);
        unknown.account = None;
        let turns = [work, unknown, turn(3, "codex", "gpt", "/a", 1.)];
        let tokens = |account: &str, sole| {
            let key = QuotaSampleKey::summary("codex", account, "", 300);
            attribute(&turns, &key, sole, 0, 10).total.tokens()
        };
        assert_eq!(tokens("work", false), 10.);
        assert_eq!(tokens("default", false), 1.);
        assert_eq!(tokens("default", true), 6.);
    }

    #[test]
    fn a_period_lists_every_asked_provider_and_keeps_their_models_apart() {
        let turns = [
            turn(1, "codex", "auto", "C:/Work", 10.),
            turn(2, "claude", "auto", "c:\\work\\", 5.),
            turn(3, "cursor", "auto", "C:/Work", 100.),
            turn(4, "claude", "auto", "remote://box/a", 100.),
            turn(9, "claude", "auto", "C:/Work", 100.),
        ];
        let result = recorded(&turns, |provider| provider != "cursor", 0, 9);
        assert_eq!(result.total.tokens(), 15.);
        let keys: Vec<_> = result.models.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["codex:auto", "claude:auto"]);
        assert_eq!(names(&result.projects), [(Some("C:/Work"), 15.)]);
        assert_eq!(result.projects[0].providers, ["codex", "claude"]);
    }

    #[test]
    fn a_scoped_window_takes_only_its_models() {
        let turns = [
            turn(1, "antigravity", "gemini-3.5-pro", "/a", 1.),
            turn(2, "antigravity", "claude-opus-5-6", "/a", 10.),
            turn(3, "antigravity", "gpt-oss-120b", "/a", 100.),
            turn(4, "antigravity", "", "/a", 1_000.),
            turn(5, "claude", "claude-opus-5-6", "/a", 7.),
            turn(6, "claude", "claude-sonnet-5-6", "/a", 70.),
            turn(7, "opencode", "opencode-go/glm", "/a", 3.),
            turn(8, "opencode", "anthropic/claude", "/a", 30.),
        ];
        let tokens = |key: &QuotaSampleKey| attribute(&turns, key, true, 0, 10).total.tokens();
        let agy =
            |group| QuotaSampleKey::grouped("antigravity", "default", "", group, "weekly", 10_080);
        assert_eq!(tokens(&agy("Gemini Models")), 1.);
        assert_eq!(tokens(&agy("Claude and GPT models")), 110.);
        let claude = |id| {
            QuotaSampleKey::grouped("claude", "default", "", "Model weekly limits", id, 10_080)
        };
        assert_eq!(tokens(&claude("seven_day_opus")), 7.);
        assert!(attributable(&claude("seven_day_opus")));
        // A scope that names no model is not guessed at.
        assert!(!attributable(&claude("seven_day_cowork")));
        assert_eq!(tokens(&claude("seven_day_cowork")), 0.);
        // Only the Go plan's models count toward OpenCode's windows.
        let go = QuotaSampleKey::summary("opencode", "default", "", 300);
        assert!(attributable(&go));
        assert_eq!(tokens(&go), 3.);
    }
}
