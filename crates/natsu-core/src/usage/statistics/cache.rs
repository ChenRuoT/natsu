//! What cached input costs when the reader typed no cache rate, as a share of
//! the model's input rate.
//!
//! From the vendors' price lists on 2026-12-23:
//! - <https://platform.claude.com/docs/en/about-claude/pricing>
//! - <https://developers.openai.com/api/docs/pricing>
//! - <https://aistudio.google.com/docs/pricing>
//! - <https://api-docs.deepseek.com/quick_start/pricing>

/// Multiples of the input rate for tokens read from and written to a cache.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Multipliers {
    pub read: f64,
    pub write: f64,
}

/// `model` is the id a turn recorded, such as `claude:claude-opus-5-5` or
/// `codex:gpt-6.1-sol`. An alias without a version (`claude:opus`) counts as
/// its family's current model. Unlisted models get the most common discount.
pub(super) fn multipliers(provider: &str, model: &str, subagent: bool) -> Multipliers {
    let model = model.to_ascii_lowercase();
    let since = |family: &str, first: (u32, u32)| {
        model
            .split_once(family)
            .map(|(_, rest)| version(rest).is_none_or(|found| found >= first))
    };
    let read = if since("fable", (5, 1))
        .or_else(|| since("mythos", (5, 1)))
        .unwrap_or(false)
    {
        0.025
    } else if since("opus", (5, 5))
        .or_else(|| since("sonnet", (5, 5)))
        .or_else(|| since("gpt", (6, 1)))
        .or_else(|| since("gemini", (4, 0)))
        .unwrap_or(false)
    {
        0.05
    } else if model.contains("deepseek") && model.contains("flash") {
        0.02
    } else if model.contains("deepseek") {
        1. / 30.
    } else {
        0.1
    };
    // Claude Code's main conversation writes one-hour caches (2x) and its
    // subagents five-minute ones (1.25x), which is also what the other
    // vendors' writes cost.
    let write = if provider == "claude" && !subagent {
        2.
    } else {
        1.25
    };
    Multipliers { read, write }
}

/// The version right after a family name: `-5-5`, `-6.1-sol`, `-4-neon`. A
/// date (`-5-20260101`) is not a minor version.
fn version(rest: &str) -> Option<(u32, u32)> {
    let mut parts = rest.trim_start_matches('-').split(['-', '.']);
    let mut number = || parts.next()?.parse::<u32>().ok().filter(|n| *n < 100);
    let major = number()?;
    Some((major, number().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_reads_follow_each_vendors_price_list() {
        for (provider, model, read, write) in [
            ("claude", "claude:claude-opus-5-6", 0.05, 2.),
            ("claude", "claude:claude-opus-5-5", 0.05, 2.),
            ("claude", "claude:claude-opus-5", 0.1, 2.),
            ("claude", "claude:claude-opus-4-8", 0.1, 2.),
            ("claude", "claude:opus", 0.05, 2.),
            ("claude", "claude:claude-sonnet-5-20260101", 0.1, 2.),
            ("claude", "claude:claude-haiku-5-5", 0.1, 2.),
            ("claude", "claude:claude-fable-5-2", 0.025, 2.),
            ("claude", "claude:claude-fable-5", 0.1, 2.),
            ("pi", "pi:opencode-go/claude-haiku-5-5", 0.1, 1.25),
            ("antigravity", "antigravity:claude-opus-5-5", 0.05, 1.25),
            ("antigravity", "antigravity:gemini-helium", 0.05, 1.25),
            ("antigravity", "antigravity:gemini-4-neon", 0.05, 1.25),
            ("codex", "codex:gpt-6.1-sol", 0.05, 1.25),
            ("codex", "codex:gpt-6-astra", 0.1, 1.25),
            ("pi", "pi:opencode-go/deepseek-v4.1-flash", 0.02, 1.25),
            ("pi", "pi:some/local-model", 0.1, 1.25),
        ] {
            assert_eq!(
                multipliers(provider, model, false),
                Multipliers { read, write },
                "{model}"
            );
        }
        let subagent = multipliers("claude", "claude:claude-haiku-5-5", true);
        assert_eq!(
            subagent,
            Multipliers {
                read: 0.1,
                write: 1.25
            }
        );
    }
}
