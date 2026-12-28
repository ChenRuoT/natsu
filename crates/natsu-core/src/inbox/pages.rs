//! GitHub CLI list commands paginate internally, but expose a limit and no
//! offset. Grow the prefix only for a list the user explicitly expands.
use super::*;

#[derive(Clone, Debug)]
struct List {
    project: PathBuf,
    repo: String,
    kind: String,
    assigned: bool,
    state: String,
    limit: u32,
}

impl List {
    fn visible(&self, filters: &Filters) -> bool {
        !filters.hidden_kinds.contains(&self.kind)
            && !filters
                .hidden_projects
                .iter()
                .any(|p| self.project.to_string_lossy() == p.as_str())
    }

    fn fetch(&self, limit: u32) -> Result<Vec<Item>, String> {
        convert(github::git_github_work_items_for(
            &self.project,
            &self.repo,
            &self.kind,
            self.assigned,
            &self.state,
            "",
            limit,
        )?)
    }
    fn read_with(
        mut self,
        fetch: impl FnOnce(&List, u32) -> Result<Vec<Item>, String>,
    ) -> Result<(Vec<Item>, Option<List>), String> {
        // Probe one row beyond the boundary so an exactly full last page
        // does not retain a misleading "more" button.
        let mut rows = fetch(&self, self.limit.saturating_add(1))?;
        for row in &mut rows {
            row.provider = "github".into();
            row.project_path = self.project.to_string_lossy().into_owned();
        }
        let next = if rows.len() > self.limit as usize {
            rows.truncate(self.limit as usize);
            self.limit = self.limit.saturating_add(100);
            Some(self)
        } else {
            None
        };
        Ok((rows, next))
    }
}

/// Older rows are display-only. The notification tracker and badge count
/// continue to read only Snapshot::items, even after a manual expansion.
#[derive(Clone, Debug, Default)]
pub struct GitHubPages {
    more: Vec<List>,
    pub items: Vec<Item>,
}

impl GitHubPages {
    pub(super) fn first_all(
        &mut self,
        checkouts: &[(&PathBuf, String)],
        filters: &Filters,
        limit: u32,
    ) -> Result<Vec<Item>, String> {
        self.first_all_with(checkouts, filters, limit, List::fetch)
    }

    fn first_all_with(
        &mut self,
        checkouts: &[(&PathBuf, String)],
        filters: &Filters,
        limit: u32,
        fetch: impl Fn(&List, u32) -> Result<Vec<Item>, String> + Sync,
    ) -> Result<Vec<Item>, String> {
        let mut lists = Vec::with_capacity(checkouts.len() * 2);
        let state = filters.fetch_state();
        for (project, repo) in checkouts {
            for kind in ["issue", "pr"] {
                lists.push(List {
                    project: (*project).clone(),
                    repo: repo.clone(),
                    kind: kind.into(),
                    assigned: filters.assigned_to_me,
                    state: state.into(),
                    limit,
                });
            }
        }
        let results = try_map_bounded(lists, MAX_CONCURRENT_REQUESTS, |list| {
            list.read_with(&fetch)
        })?;
        let mut items = Vec::new();
        for (rows, next) in results {
            items.extend(rows);
            if let Some(next) = next {
                self.more.push(next);
            }
        }
        Ok(items)
    }

    fn read(
        &mut self,
        list: List,
        fetch: impl FnOnce(&List, u32) -> Result<Vec<Item>, String>,
    ) -> Result<Vec<Item>, String> {
        let (rows, next) = list.read_with(fetch)?;
        if let Some(next) = next {
            self.more.push(next);
        }
        Ok(rows)
    }

    pub fn has_more(&self, filters: &Filters) -> bool {
        self.more.iter().any(|list| list.visible(filters))
    }

    pub fn load_more(self, filters: &Filters) -> Result<Self, String> {
        self.expand(filters, List::fetch)
    }

    fn expand(
        mut self,
        filters: &Filters,
        mut fetch: impl FnMut(&List, u32) -> Result<Vec<Item>, String>,
    ) -> Result<Self, String> {
        for list in std::mem::take(&mut self.more) {
            if !list.visible(filters) {
                self.more.push(list);
                continue;
            }
            self.items
                .retain(|i| i.kind != list.kind || i.repo != list.repo);
            let rows = self.read(list, &mut fetch)?;
            self.items.extend(rows);
        }
        Ok(self)
    }
}

impl Snapshot {
    /// A periodic poll can keep the expanded view if the same lists still
    /// have the same first page. Reset when a repository or boundary moves.
    pub fn keep_github_history(&mut self, previous: &mut Snapshot) {
        if previous.github.items.is_empty() {
            return;
        }
        let keys = |snapshot: &Snapshot| {
            snapshot
                .items
                .iter()
                .filter(|item| item.provider == "github")
                .map(|item| (item.project_path.clone(), item.key()))
                .collect::<HashSet<_>>()
        };
        if self.errors.contains_key("github")
            || (!self.github.more.is_empty() && keys(self) == keys(previous))
        {
            self.github = std::mem::take(&mut previous.github);
        }
    }

    pub fn install_github_pages(&mut self, mut pages: GitHubPages) {
        // Rows can shift between requests. Keep the polled copy of any
        // overlapping item, and never skip by a stale numeric offset.
        let mut seen: HashSet<_> = self.items.iter().map(Item::key).collect();
        pages.items.retain(|row| seen.insert(row.key()));
        self.github = pages;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(kind: &str) -> List {
        List {
            project: "/work/app".into(),
            repo: "org/app".into(),
            kind: kind.into(),
            state: "open".into(),
            assigned: true,
            limit: 40,
        }
    }

    fn rows(list: &List, limit: u32) -> Result<Vec<Item>, String> {
        assert!(list.assigned);
        assert_eq!(list.state, "open");
        let oldest = if list.kind == "pr" { 9001 } else { 7001 };
        Ok((0..limit.min(41))
            .rev()
            .map(|n| Item {
                repo: list.repo.clone(),
                kind: list.kind.clone(),
                state: "open".into(),
                number: oldest + i64::from(n),
                updated_at: "2026-10-21T10:00:00Z".into(),
                ..Default::default()
            })
            .collect())
    }

    #[test]
    fn both_oldest_rows_are_searchable_without_becoming_new_work() {
        let mut snapshot = Snapshot::default();
        for kind in ["issue", "pr"] {
            snapshot
                .items
                .extend(snapshot.github.read(list(kind), rows).unwrap());
        }
        let mut tracker = NotificationTracker::default();
        let filters = Filters {
            status: StatusFilter {
                open: true,
                ..Default::default()
            },
            assigned_to_me: true,
            ..Default::default()
        };
        let mut polled = snapshot.clone();
        assert_eq!(snapshot.items.len(), 80);
        assert!(snapshot.github.has_more(&filters));
        assert!(tracker.observe(&snapshot, "scope".into()).is_empty());
        let next = snapshot.github.clone().expand(&filters, rows).unwrap();
        snapshot.install_github_pages(next);
        assert!(!snapshot.github.has_more(&filters));
        assert_eq!(snapshot.github.items.len(), 2);
        for (kind, query) in [("issue", "7001"), ("pr", "9001")] {
            let item = snapshot
                .github
                .items
                .iter()
                .find(|i| filters.matches(i, "github", query))
                .unwrap();
            assert_eq!(item.kind, kind);
            assert_eq!(item.project_path, "/work/app");
        }
        assert!(tracker.observe(&snapshot, "scope".into()).is_empty());
        let mut changed = polled.clone();
        polled.keep_github_history(&mut snapshot);
        assert_eq!(polled.github.items.len(), 2);
        changed.items[0].number += 100;
        changed.keep_github_history(&mut polled);
        assert!(changed.github.items.is_empty());
        assert!(changed.github.has_more(&filters));
    }

    #[test]
    fn retry_after_partial_failure_keeps_both_requests_and_skips_hidden_lists() {
        let mut pages = GitHubPages::default();
        for kind in ["issue", "pr"] {
            pages.read(list(kind), rows).unwrap();
        }
        let result = pages.clone().expand(&Filters::default(), |list, limit| {
            if list.kind == "pr" {
                Err("offline".into())
            } else {
                rows(list, limit)
            }
        });
        assert!(result.is_err());
        let filters = Filters {
            hidden_kinds: vec!["pr".into()],
            ..Default::default()
        };
        let next = pages
            .expand(&filters, |list, limit| {
                assert_eq!(list.kind, "issue");
                assert_eq!(limit, 141);
                rows(list, limit)
            })
            .unwrap();
        assert!(!next.has_more(&filters));
        assert!(next.has_more(&Filters::default()));
        let mut exact = list("pr");
        exact.limit = 41;
        let mut last = GitHubPages::default();
        assert_eq!(last.read(exact, rows).unwrap().len(), 41);
        assert!(!last.has_more(&Filters::default()));
    }

    #[test]
    fn first_all_fetches_concurrently_within_cap_and_matches_sequential() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let projects: Vec<PathBuf> = (0..3)
            .map(|i| PathBuf::from(format!("/work/app-{i}")))
            .collect();
        let checkouts: Vec<(&PathBuf, String)> = projects
            .iter()
            .enumerate()
            .map(|(i, p)| (p, format!("org/app-{i}")))
            .collect();
        let filters = Filters {
            status: StatusFilter {
                open: true,
                ..Default::default()
            },
            assigned_to_me: true,
            ..Default::default()
        };

        let mut sequential_pages = GitHubPages::default();
        let mut sequential_items = Vec::new();
        for (project, repo) in &checkouts {
            for kind in ["issue", "pr"] {
                sequential_items.extend(
                    sequential_pages
                        .read(
                            List {
                                project: (*project).clone(),
                                repo: repo.clone(),
                                kind: kind.into(),
                                assigned: filters.assigned_to_me,
                                state: filters.fetch_state().into(),
                                limit: 40,
                            },
                            rows,
                        )
                        .unwrap(),
                );
            }
        }

        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let mut concurrent_pages = GitHubPages::default();
        let concurrent_items = concurrent_pages
            .first_all_with(&checkouts, &filters, 40, |list, limit| {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(30));
                active.fetch_sub(1, Ordering::SeqCst);
                rows(list, limit)
            })
            .unwrap();

        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak >= 2,
            "expected concurrent GitHub fetches, peak was {observed_peak}"
        );
        assert!(
            observed_peak <= MAX_CONCURRENT_REQUESTS,
            "peak concurrency {observed_peak} exceeded cap {MAX_CONCURRENT_REQUESTS}"
        );
        assert_eq!(concurrent_items, sequential_items);
        assert_eq!(concurrent_pages.more.len(), sequential_pages.more.len());
        for (left, right) in concurrent_pages
            .more
            .iter()
            .zip(sequential_pages.more.iter())
        {
            assert_eq!(
                (&left.project, &left.repo, &left.kind, left.limit),
                (&right.project, &right.repo, &right.kind, right.limit)
            );
        }
    }
}
