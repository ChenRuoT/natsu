//! Built-in automation example templates.
//!
//! Kept as static Rust strings so every user-facing field (`name`,
//! `description`, `trigger_label`, and `prompt`) can pass through `tr(...)`
//! cleanly in both English and Simplified Chinese.

use natsu_core::automations::AutomationTrigger;

#[derive(Clone, Copy)]
pub(super) struct TemplateTrigger {
    pub(super) kind: &'static str,
    pub(super) event: &'static str,
    pub(super) time: Option<&'static str>,
    pub(super) day_of_week: Option<i64>,
    pub(super) minute: Option<i64>,
}

impl TemplateTrigger {
    pub(super) fn to_automation_trigger(self) -> AutomationTrigger {
        let mut trigger = AutomationTrigger::new(self.kind, self.event);
        if let Some(time) = self.time {
            trigger.time = time.into();
        }
        if let Some(day_of_week) = self.day_of_week {
            trigger.day_of_week = day_of_week;
        }
        if let Some(minute) = self.minute {
            trigger.minute = minute;
        }
        trigger
    }
}

#[derive(Clone, Copy)]
pub(super) struct Template {
    pub(super) id: &'static str,
    pub(super) category: &'static str,
    pub(super) popular: bool,
    pub(super) icon: &'static str,
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) trigger: TemplateTrigger,
    pub(super) trigger_label: &'static str,
    pub(super) prompt: &'static str,
}

pub(super) const TEMPLATES: &[Template] = &[
    Template {
        id: "find-critical-bugs",
        category: "review",
        popular: true,
        icon: "alert",
        name: "Find critical bugs",
        description: "Analyze recent commits for high-severity correctness bugs and submit safe fixes",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekdays",
            time: Some("09:00"),
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Weekdays at 09:00",
        prompt: "Review recent git history in this repo for high-severity correctness bugs.\n\nFocus on:\n- Logic errors, race conditions, and data loss\n- Broken error handling that can fail silently in production\n- Regressions introduced in the last few days of commits\n\nOnly report issues you can validate from the current code. If a fix is clearly safe and local, implement it. Skip style nits and speculative issues.\n\nAt the end, summarize what you found, what you changed, and anything that still needs a human.",
    },
    Template {
        id: "scan-vulnerabilities",
        category: "security",
        popular: true,
        icon: "search",
        name: "Scan codebase for vulnerabilities",
        description: "Review the full repository on a schedule and alert on validated high-impact security issues",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("10:00"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 10:00",
        prompt: "Perform a security review of this repository.\n\nLook for:\n- Injection, XSS, SSRF, and auth/authz bypasses\n- Secrets, tokens, or credentials committed to the repo\n- Unsafe deserialization, path traversal, and command injection\n- Dependency or config issues that meaningfully increase risk\n\nOnly report issues you can validate with concrete evidence. Do not invent CVEs. Rank findings by impact and include the file path, why it is exploitable, and a recommended fix. Implement safe, local remediations when the change is clearly correct.",
    },
    Template {
        id: "generate-docs",
        category: "research",
        popular: true,
        icon: "file",
        name: "Generate docs",
        description: "Create and update developer documentation for recently changed or under-documented code",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("09:00"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 09:00",
        prompt: "Update developer documentation for this repo based on recent changes.\n\n- Find APIs, modules, and workflows that are new, renamed, or under-documented\n- Prefer editing existing docs over creating new files\n- Keep the writing concise and accurate; do not invent behavior\n- Include setup, how to run, and the main entry points if those are missing\n\nOpen a concise summary of what docs you changed and why.",
    },
    Template {
        id: "add-test-coverage",
        category: "review",
        popular: true,
        icon: "check",
        name: "Add test coverage",
        description: "Review recent changes and add tests for high-risk logic that lacks adequate coverage",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekdays",
            time: Some("11:00"),
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Weekdays at 11:00",
        prompt: "Look at recent commits and add tests for high-risk logic that is missing coverage.\n\n- Prefer the project's existing test runner and style\n- Target correctness, edge cases, and regressions — not coverage for its own sake\n- Do not rewrite production code unless a test reveals a clear bug\n- Run the relevant tests and fix anything you break\n\nSummarize which tests you added and which gaps remain.",
    },
    Template {
        id: "review-pull-requests",
        category: "review",
        popular: false,
        icon: "pr",
        name: "Review pull requests",
        description: "When a pull request is opened, review the diff for bugs, regressions, and missing tests",
        trigger: TemplateTrigger {
            kind: "github",
            event: "pull_request_opened",
            time: None,
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Pull request opened",
        prompt: "Review the newly opened pull request.\n\nCheck for:\n- Correctness bugs and regressions\n- Missing tests for the changed behavior\n- Security or data-loss risks\n- API / contract breakage\n\nLeave a structured review: blockers first, then suggestions. Do not nitpick formatting. If the change is good, say so briefly and note residual risk.",
    },
    Template {
        id: "review-draft-prs",
        category: "review",
        popular: false,
        icon: "pr",
        name: "Review draft PRs",
        description: "Give early feedback when a draft pull request is opened so issues are caught before review",
        trigger: TemplateTrigger {
            kind: "github",
            event: "draft_opened",
            time: None,
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Draft opened",
        prompt: "A draft pull request was opened. Give early, high-signal feedback.\n\nFocus on direction, missing tests, and likely bugs — not polish. Call out anything that will be expensive to change later. Keep the review short and specific to the diff.",
    },
    Template {
        id: "dependency-audit",
        category: "security",
        popular: false,
        icon: "lock",
        name: "Audit dependencies",
        description: "Check lockfiles and manifests for vulnerable, abandoned, or unexpectedly upgraded packages",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("09:30"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 09:30",
        prompt: "Audit this repo's dependencies.\n\n- Inspect lockfiles and package manifests for vulnerable, unused, or unexpectedly upgraded packages\n- Confirm findings against the project's current tooling (npm, cargo, etc.)\n- Only propose upgrades or removals you can justify\n- Do not bump majors unless the current version is unsafe and the upgrade is clearly required\n\nReport what is risky, what you changed, and what still needs a human.",
    },
    Template {
        id: "secret-scan",
        category: "security",
        popular: false,
        icon: "lock",
        name: "Scan for secrets",
        description: "Search the working tree and recent history for committed credentials, tokens, and keys",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("09:30"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 09:30",
        prompt: "Scan the working tree and recent git history for secrets.\n\nLook for API keys, tokens, private keys, .env files, and credentials in config. If you find a real secret, do not echo the full value. Report the file and a redacted snippet, explain why it is sensitive, and recommend rotation plus a git-history cleanup if it was committed.",
    },
    Template {
        id: "triage-github-issues",
        category: "incidents",
        popular: false,
        icon: "inbox",
        name: "Triage GitHub issues",
        description: "When a GitHub issue is opened, inspect the repo and add a concrete reproduction or next step",
        trigger: TemplateTrigger {
            kind: "github",
            event: "issue_opened",
            time: None,
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Issue opened",
        prompt: "A new GitHub issue was opened. Triage it against this repo.\n\n- Reproduce or locate the relevant code if the report is specific enough\n- Label the severity in your summary (blocker / bug / request / unclear)\n- Add a concrete next step: file paths, likely cause, or the missing information\n- Do not implement a large fix unless the issue is clearly a small, validated bug",
    },
    Template {
        id: "triage-new-issues",
        category: "incidents",
        popular: false,
        icon: "inbox",
        name: "Triage new issues",
        description: "When a Linear issue is created, inspect the repo and add a concrete reproduction or next step",
        trigger: TemplateTrigger {
            kind: "linear",
            event: "issue_created",
            time: None,
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Issue created",
        prompt: "A new Linear issue was created. Triage it against this repo.\n\n- Reproduce or locate the relevant code if the report is specific enough\n- Label the severity in your summary (blocker / bug / request / unclear)\n- Add a concrete next step: file paths, likely cause, or the missing information\n- Do not implement a large fix unless the issue is clearly a small, validated bug",
    },
    Template {
        id: "failing-ci-watch",
        category: "incidents",
        popular: false,
        icon: "alert",
        name: "Watch failing checks",
        description: "On a weekday morning, run the project's tests and diagnose anything that is already red",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekdays",
            time: Some("08:30"),
            day_of_week: None,
            minute: None,
        },
        trigger_label: "Weekdays at 08:30",
        prompt: "Run the project's existing test / lint / typecheck commands.\n\nIf something fails:\n- Identify the first real failure, not the cascade\n- Fix it if the cause is local and obvious\n- Otherwise write a short diagnosis with the command, the error, and the suspected file\n\nDo not add new test infrastructure. Do not \"fix\" flakes by weakening assertions.",
    },
    Template {
        id: "weekly-changelog",
        category: "research",
        popular: false,
        icon: "note",
        name: "Weekly changelog",
        description: "Summarize the week's commits into a changelog humans can actually read",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("16:00"),
            day_of_week: Some(5),
            minute: None,
        },
        trigger_label: "Friday at 16:00",
        prompt: "Write a concise changelog for this repo covering the last 7 days of commits.\n\nGroup by user-facing changes, fixes, and internal work. Skip noise (formatting, lockfile-only, merge commits). Use the project's existing changelog or docs style if one exists; otherwise write a short markdown summary. Do not invent features that are not in the commits.",
    },
    Template {
        id: "repo-health",
        category: "environment",
        popular: false,
        icon: "gauge",
        name: "Repo health check",
        description: "Inspect the working tree, stale branches, and obvious project-setup drift on a schedule",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("09:00"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 09:00",
        prompt: "Do a repo health check.\n\n- Working tree cleanliness and leftover build artifacts that should be gitignored\n- README / setup instructions that no longer match the project\n- Obvious CI, lint, or typecheck config drift\n- Stale or broken scripts in package.json / Makefile / justfile\n\nFix the small, clearly correct issues. Report the rest with file paths. Do not do a broad refactor.",
    },
    Template {
        id: "install-doctor",
        category: "environment",
        popular: false,
        icon: "terminal",
        name: "Environment doctor",
        description: "Verify the project still installs and boots from a clean working copy",
        trigger: TemplateTrigger {
            kind: "time",
            event: "weekly",
            time: Some("10:00"),
            day_of_week: Some(1),
            minute: None,
        },
        trigger_label: "Monday at 10:00",
        prompt: "Verify this project still sets up cleanly.\n\nFollow the README / documented install steps as closely as possible. Note any missing prerequisites, broken scripts, or docs that don't match reality. Fix small doc or script issues. Do not change application architecture.\n\nEnd with a pass/fail and the exact commands you ran.",
    },
];

#[cfg(test)]
mod tests {
    use super::TEMPLATES;
    use natsu_core::i18n::{Locale, has_chinese, locale, set_locale, tr};

    #[test]
    fn every_automation_template_is_translated() {
        assert_eq!(TEMPLATES.len(), 14);
        for template in TEMPLATES {
            assert!(
                has_chinese(template.name),
                "missing zh-CN name for {}",
                template.id
            );
            assert!(
                has_chinese(template.description),
                "missing zh-CN description for {}",
                template.id
            );
            assert!(
                has_chinese(template.trigger_label),
                "missing zh-CN trigger_label for {}",
                template.id
            );
            assert!(
                has_chinese(template.prompt),
                "missing zh-CN prompt for {}",
                template.id
            );
        }
    }

    #[test]
    fn template_translations_switch_between_english_and_chinese() {
        let prev = locale();
        let first = TEMPLATES[0];
        set_locale(Locale::En);
        assert_eq!(tr(first.name), "Find critical bugs");
        assert_eq!(tr(first.trigger_label), "Weekdays at 09:00");

        set_locale(Locale::ZhCn);
        assert_eq!(tr(first.name), "查找严重缺陷");
        assert_eq!(tr(first.trigger_label), "工作日 09:00");
        assert_ne!(tr(first.prompt), first.prompt);

        set_locale(prev);
    }
}
