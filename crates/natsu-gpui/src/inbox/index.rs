//! Pre-built session lookup index and visible-item index cache for [`super::Inbox`].

use natsu_core::{
    inbox::{Filters, Item, Snapshot},
    store::Session,
};
use std::{
    borrow::Borrow,
    collections::HashMap,
    hash::{Hash, Hasher},
};

trait SessionRefKeyRef {
    fn parts(&self) -> (&str, u64, &str);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionRefKey {
    kind: String,
    number: u64,
    repo_lower: String,
}

impl SessionRefKeyRef for SessionRefKey {
    fn parts(&self) -> (&str, u64, &str) {
        (&self.kind, self.number, &self.repo_lower)
    }
}

struct SessionRefLookup<'a>(&'a str, u64, &'a str);

impl SessionRefKeyRef for SessionRefLookup<'_> {
    fn parts(&self) -> (&str, u64, &str) {
        (self.0, self.1, self.2)
    }
}

impl<'a> Borrow<dyn SessionRefKeyRef + 'a> for SessionRefKey {
    fn borrow(&self) -> &(dyn SessionRefKeyRef + 'a) {
        self
    }
}

impl PartialEq for dyn SessionRefKeyRef + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for dyn SessionRefKeyRef + '_ {}

impl Hash for dyn SessionRefKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

impl Hash for SessionRefKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

/// Dual-key index over `Inbox::sessions` for O(1) related-session lookups.
///
/// Mirrors the exact match semantics of `related_sessions`:
/// - Non-empty `work_item.url` exact match, OR
/// - `(work_item.kind, work_item.number, work_item.repo.to_ascii_lowercase())` match.
///
/// Stored index vectors are strictly ascending so union count and deduplicated
/// iteration preserve the original `sessions` order without hashing.
#[derive(Default)]
pub(super) struct SessionIndex {
    by_url: HashMap<String, Vec<usize>>,
    by_ref: HashMap<SessionRefKey, Vec<usize>>,
    by_identifier: HashMap<(String, String), Vec<usize>>,
}

impl SessionIndex {
    pub(super) fn build(sessions: &[Session]) -> Self {
        let mut by_url: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_ref: HashMap<SessionRefKey, Vec<usize>> = HashMap::new();
        let mut by_identifier: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (ix, session) in sessions.iter().enumerate() {
            let Some(work) = session.work_item.as_ref() else {
                continue;
            };
            if !work.url.is_empty() {
                by_url.entry(work.url.clone()).or_default().push(ix);
            }
            by_ref
                .entry(SessionRefKey {
                    kind: work.kind.clone(),
                    number: work.number,
                    repo_lower: work.repo.to_ascii_lowercase(),
                })
                .or_default()
                .push(ix);
            if let Some(identifier) = work
                .identifier
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                by_identifier
                    .entry((
                        work.resolved_provider().to_ascii_lowercase(),
                        identifier.to_ascii_lowercase(),
                    ))
                    .or_default()
                    .push(ix);
            }
        }
        Self {
            by_url,
            by_ref,
            by_identifier,
        }
    }

    fn lookup_slices<'a>(&'a self, item: &Item) -> (&'a [usize], &'a [usize], &'a [usize]) {
        let url_matches = if item.url.is_empty() {
            &[]
        } else {
            self.by_url.get(&item.url).map_or(&[][..], Vec::as_slice)
        };
        let number = item.number.max(0) as u64;
        let ref_matches = if item.repo.bytes().all(|b| !b.is_ascii_uppercase()) {
            let lookup = SessionRefLookup(&item.kind, number, &item.repo);
            self.by_ref
                .get(&lookup as &dyn SessionRefKeyRef)
                .map_or(&[][..], Vec::as_slice)
        } else {
            let repo_lower = item.repo.to_ascii_lowercase();
            let lookup = SessionRefLookup(&item.kind, number, &repo_lower);
            self.by_ref
                .get(&lookup as &dyn SessionRefKeyRef)
                .map_or(&[][..], Vec::as_slice)
        };
        let id_matches = if item.identifier.trim().is_empty() {
            &[]
        } else {
            let key = (
                if item.provider.trim().is_empty() {
                    "github".to_string()
                } else {
                    item.provider.to_ascii_lowercase()
                },
                item.identifier.trim().to_ascii_lowercase(),
            );
            self.by_identifier.get(&key).map_or(&[][..], Vec::as_slice)
        };
        (url_matches, ref_matches, id_matches)
    }

    pub(super) fn count_for(&self, item: &Item) -> usize {
        let (a, b, c) = self.lookup_slices(item);
        if c.is_empty() {
            return union_len(a, b);
        }
        if a.is_empty() {
            return union_len(b, c);
        }
        if b.is_empty() {
            return union_len(a, c);
        }
        self.indices_for(item).len()
    }

    pub(super) fn indices_for(&self, item: &Item) -> Vec<usize> {
        let (a, b, c) = self.lookup_slices(item);
        let ab = merge_sorted(a, b);
        if c.is_empty() {
            ab
        } else {
            merge_sorted(&ab, c)
        }
    }
}

fn union_len(a: &[usize], b: &[usize]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let (mut i, mut j, mut count) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
        count += 1;
    }
    count + (a.len() - i) + (b.len() - j)
}

fn merge_sorted(a: &[usize], b: &[usize]) -> Vec<usize> {
    if a.is_empty() {
        return b.to_vec();
    }
    if b.is_empty() {
        return a.to_vec();
    }
    let mut merged = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                merged.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                merged.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    merged.extend_from_slice(&a[i..]);
    merged.extend_from_slice(&b[j..]);
    merged
}

/// Lightweight index into either `snapshot.items` or `snapshot.github.items`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VisibleItemRef {
    Primary(usize),
    GitHubHistory(usize),
}

impl VisibleItemRef {
    pub(super) fn resolve(self, snapshot: &Snapshot) -> Option<&Item> {
        match self {
            Self::Primary(ix) => snapshot.items.get(ix),
            Self::GitHubHistory(ix) => snapshot.github.items.get(ix),
        }
    }

    pub(super) fn is_github_history(self) -> bool {
        matches!(self, Self::GitHubHistory(_))
    }
}

/// Filter/source/search scope used to decide whether to reset or splice list scroll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VisibleScopeKey {
    source: String,
    assigned_to_me: bool,
    hidden_projects: Vec<String>,
    hidden_linear_projects: Vec<String>,
    hidden_kinds: Vec<String>,
    time: String,
    status_open: bool,
    status_draft: bool,
    status_closed: bool,
    status_merged: bool,
    hidden_linear_teams: Vec<String>,
    search: String,
}

impl VisibleScopeKey {
    pub(super) fn capture(
        source: &str,
        filters: &Filters,
        hidden_linear_teams: &[String],
        search: &str,
    ) -> Self {
        Self {
            source: source.to_owned(),
            assigned_to_me: filters.assigned_to_me,
            hidden_projects: filters.hidden_projects.clone(),
            hidden_linear_projects: filters.hidden_linear_projects.clone(),
            hidden_kinds: filters.hidden_kinds.clone(),
            time: filters.time.clone(),
            status_open: filters.status.open,
            status_draft: filters.status.draft,
            status_closed: filters.status.closed,
            status_merged: filters.status.merged,
            hidden_linear_teams: hidden_linear_teams.to_vec(),
            search: search.to_owned(),
        }
    }

    pub(super) fn matches(
        &self,
        source: &str,
        filters: &Filters,
        hidden_linear_teams: &[String],
        search: &str,
    ) -> bool {
        self.source == source
            && self.assigned_to_me == filters.assigned_to_me
            && self.hidden_projects == filters.hidden_projects
            && self.hidden_linear_projects == filters.hidden_linear_projects
            && self.hidden_kinds == filters.hidden_kinds
            && self.time == filters.time
            && self.status_open == filters.status.open
            && self.status_draft == filters.status.draft
            && self.status_closed == filters.status.closed
            && self.status_merged == filters.status.merged
            && self.hidden_linear_teams == hidden_linear_teams
            && self.search == search
    }
}

struct VisibleItemsKey {
    snapshot_revision: u64,
    items_ptr: usize,
    items_len: usize,
    github_ptr: usize,
    github_len: usize,
    scope: VisibleScopeKey,
    time_bucket: i64,
}

impl VisibleItemsKey {
    #[allow(clippy::too_many_arguments)]
    fn matches(
        &self,
        snapshot_revision: u64,
        snapshot: &Snapshot,
        source: &str,
        filters: &Filters,
        hidden_linear_teams: &[String],
        search: &str,
        time_bucket: i64,
    ) -> bool {
        self.snapshot_revision == snapshot_revision
            && self.items_ptr == snapshot.items.as_ptr() as usize
            && self.items_len == snapshot.items.len()
            && self.github_ptr == snapshot.github.items.as_ptr() as usize
            && self.github_len == snapshot.github.items.len()
            && self.time_bucket == time_bucket
            && self
                .scope
                .matches(source, filters, hidden_linear_teams, search)
    }
}

#[derive(Default)]
pub(super) struct VisibleItemsCache {
    key: Option<VisibleItemsKey>,
    pub(super) entries: Vec<VisibleItemRef>,
    pub(super) generation: u64,
    #[cfg(test)]
    pub(super) rebuilds: u64,
}

impl VisibleItemsCache {
    pub(super) fn scope(&self) -> Option<&VisibleScopeKey> {
        self.key.as_ref().map(|key| &key.scope)
    }

    pub(super) fn ensure(
        &mut self,
        snapshot_revision: u64,
        snapshot: &Snapshot,
        source: &str,
        filters: &Filters,
        hidden_linear_teams: &[String],
        search: &str,
    ) {
        let time_bucket = if filters.time == "all" {
            0
        } else {
            chrono::Utc::now().timestamp() / 60
        };
        if self.key.as_ref().is_some_and(|key| {
            key.matches(
                snapshot_revision,
                snapshot,
                source,
                filters,
                hidden_linear_teams,
                search,
                time_bucket,
            )
        }) {
            return;
        }

        let mut entries: Vec<VisibleItemRef> = snapshot
            .items
            .iter()
            .enumerate()
            .map(|(ix, item)| (VisibleItemRef::Primary(ix), item))
            .chain(
                snapshot
                    .github
                    .items
                    .iter()
                    .enumerate()
                    .map(|(ix, item)| (VisibleItemRef::GitHubHistory(ix), item)),
            )
            .filter(|(_, item)| filters.matches(item, source, search))
            .filter(|(_, item)| {
                item.provider != "linear" || !hidden_linear_teams.contains(&item.team_id)
            })
            .map(|(entry, _)| entry)
            .collect();

        if !snapshot.github.items.is_empty() {
            let mut keyed: Vec<(i64, VisibleItemRef)> = entries
                .into_iter()
                .map(|entry| {
                    let updated_ms = entry.resolve(snapshot).map_or(0, Item::updated_ms);
                    (updated_ms, entry)
                })
                .collect();
            keyed.sort_by_key(|(updated_ms, _)| std::cmp::Reverse(*updated_ms));
            entries = keyed.into_iter().map(|(_, entry)| entry).collect();
        }

        self.entries = entries;
        self.key = Some(VisibleItemsKey {
            snapshot_revision,
            items_ptr: snapshot.items.as_ptr() as usize,
            items_len: snapshot.items.len(),
            github_ptr: snapshot.github.items.as_ptr() as usize,
            github_len: snapshot.github.items.len(),
            scope: VisibleScopeKey::capture(source, filters, hidden_linear_teams, search),
            time_bucket,
        });
        self.generation += 1;
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
    }
}
