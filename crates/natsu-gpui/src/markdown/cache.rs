//! Prepared text is shared across fade frames and bounded to the viewport's
//! working set. Font metrics and colors remain owned by GPUI/the current theme.
use super::*;
use crate::markdown_model::InlineStyle;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub(crate) const PATH_CACHE_CAPACITY: usize = 4096;
pub(crate) const PATH_CACHE_TTL: Duration = Duration::from_secs(8);

struct PathCacheEntry {
    exists: bool,
    checked_at: Instant,
    last_used: u64,
}

pub(crate) struct PathExistenceCache {
    entries: HashMap<String, PathCacheEntry>,
    tick: u64,
    saturated: Option<Instant>,
    in_flight: HashSet<String>,
    queued_keys: HashSet<String>,
    queued_paths: Vec<(String, String)>,
    capacity: usize,
    ttl: Duration,
}

impl Default for PathExistenceCache {
    fn default() -> Self {
        Self::with_limits(PATH_CACHE_CAPACITY, PATH_CACHE_TTL)
    }
}

impl PathExistenceCache {
    pub(crate) fn with_limits(capacity: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            saturated: None,
            in_flight: HashSet::new(),
            queued_keys: HashSet::new(),
            queued_paths: Vec::new(),
            capacity: capacity.max(1),
            ttl,
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::with_limits(self.capacity, self.ttl);
    }

    // Estimate allocated slots and string buffers. Background task payloads
    // have separate lifetimes and are not owned by this cache.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<(String, PathCacheEntry)>()
            + self.entries.keys().map(String::capacity).sum::<usize>()
            + (self.in_flight.capacity() + self.queued_keys.capacity()) * size_of::<String>()
            + self
                .in_flight
                .iter()
                .chain(&self.queued_keys)
                .map(String::capacity)
                .sum::<usize>()
            + self.queued_paths.capacity() * size_of::<(String, String)>()
            + self
                .queued_paths
                .iter()
                .map(|(k, raw)| k.capacity() + raw.capacity())
                .sum::<usize>()
    }

    pub(crate) fn lookup_or_queue(&mut self, path: &str, now: Instant) -> PathExistence {
        let key = natsu_core::files::path_key(path);
        if let Some(entry) = self.entries.get_mut(&key) {
            if now.saturating_duration_since(entry.checked_at) <= self.ttl {
                self.tick = self.tick.wrapping_add(1);
                entry.last_used = self.tick;
                return if entry.exists {
                    PathExistence::Exists
                } else {
                    PathExistence::Missing
                };
            }
            self.entries.remove(&key);
        }
        if !self.in_flight.contains(&key) && !self.queued_keys.contains(&key) {
            if self.entries.len() + self.in_flight.len() + self.queued_keys.len() >= self.capacity {
                if self.saturated.is_some_and(|t| {
                    now.saturating_duration_since(t) < self.ttl.min(Duration::from_secs(1))
                }) {
                    return PathExistence::Missing;
                }
                self.prune_for_insert(now);
                if self.entries.len() + self.in_flight.len() + self.queued_keys.len()
                    >= self.capacity
                {
                    self.saturated = Some(now);
                    // Excess chips stay plain. Don't churn on every redraw of a huge report.
                    return PathExistence::Missing;
                }
            }
            self.queued_keys.insert(key.clone());
            self.queued_paths.push((key, path.to_owned()));
        }
        PathExistence::Pending
    }

    pub(crate) fn has_queued(&self) -> bool {
        self.in_flight.is_empty() && !self.queued_paths.is_empty()
    }

    pub(crate) fn take_pending_batch(&mut self) -> Vec<(String, String)> {
        if !self.has_queued() {
            return Vec::new();
        }
        let count = self.queued_paths.len().min(256);
        let batch: Vec<_> = self.queued_paths.drain(..count).collect();
        for (key, _) in &batch {
            self.queued_keys.remove(key);
            self.in_flight.insert(key.clone());
        }
        if self.queued_paths.is_empty() && self.queued_paths.capacity() > 256 {
            self.queued_keys = HashSet::new();
            self.queued_paths = Vec::new();
        }
        batch
    }

    pub(crate) fn apply_results(
        &mut self,
        results: Vec<(String, bool)>,
        now: Instant,
    ) -> (HashSet<String>, HashSet<String>) {
        let mut existed = HashSet::new();
        let mut missing = HashSet::new();
        if results.is_empty() {
            return (existed, missing);
        }
        for (key, exists) in results {
            if !self.in_flight.remove(&key) {
                continue;
            }
            if exists {
                existed.insert(key.clone());
            } else {
                missing.insert(key.clone());
            }
            self.tick = self.tick.wrapping_add(1);
            self.entries.insert(
                key,
                PathCacheEntry {
                    exists,
                    checked_at: now,
                    last_used: self.tick,
                },
            );
        }
        (existed, missing)
    }

    fn prune_for_insert(&mut self, now: Instant) {
        // Amortize eviction across a burst instead of scanning 4096
        // entries per path. Protect just-completed results from redraw loops.
        let mut candidates: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                now.saturating_duration_since(e.checked_at) >= self.ttl.min(Duration::from_secs(1))
            })
            .map(|(k, e)| (e.last_used, k))
            .collect();
        candidates.sort_unstable_by_key(|(tick, _)| *tick);
        let victims: Vec<_> = candidates
            .into_iter()
            .take((self.capacity / 8).max(1))
            .map(|(_, k)| k.clone())
            .collect();
        for key in victims {
            self.entries.remove(&key);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

pub(super) struct PreparedRun {
    pub range: Range<usize>,
    pub style: InlineStyle,
    pub word_start: usize,
    pub words: usize,
    pub pieces: Vec<(Range<usize>, Option<usize>)>,
}
pub(super) struct PreparedInline {
    pub text: SharedString,
    pub runs: Vec<PreparedRun>,
    pub fonts: Vec<(Range<usize>, SharedString)>,
    pub links: Vec<Range<usize>>,
    pub urls: Vec<String>,
}
impl PreparedInline {
    pub fn new(runs: &[InlineRun], heading: bool) -> Self {
        let mut text = String::new();
        let mut prepared = Vec::new();
        let mut fonts = Vec::new();
        let mut links = Vec::new();
        let mut urls = Vec::new();
        let mut word = 0;
        for run in runs {
            let start = text.len();
            let mut style = run.style.clone();
            style.bold |= heading;
            if let Some(task) = &style.task {
                text.push_str(if task.checked { "☑ " } else { "☐ " });
            }
            let mut cursor = text.len();
            text.push_str(&run.text);
            let range = start..text.len();
            let word_start = word;
            let mut pieces = Vec::new();
            if !style.code && !style.math && style.link.is_none() {
                for piece in run.text.split_inclusive(char::is_whitespace) {
                    let index = (!piece.trim().is_empty()).then(|| {
                        let index = word;
                        word += 1;
                        index
                    });
                    pieces.push((cursor..cursor + piece.len(), index));
                    cursor += piece.len();
                }
            }
            if style.code || style.math {
                fonts.push((range.clone(), crate::fonts::mono().into()));
            }
            if let Some(url) = &style.link {
                links.push(range.clone());
                urls.push(url.clone());
            }
            prepared.push(PreparedRun {
                range,
                style,
                word_start,
                words: word - word_start,
                pieces,
            });
        }
        Self {
            text: text.into(),
            runs: prepared,
            fonts,
            links,
            urls,
        }
    }
}

pub(crate) struct PreparedRow {
    pub row: Arc<MarkdownRow>,
    pub selection: SharedString,
    pub(super) inline: Option<PreparedInline>,
}
struct Entry {
    context: Arc<crate::file_editor::FileContext>,
    source: Arc<MarkdownRow>,
    prepared: Arc<PreparedRow>,
    access_seq: u64,
    bytes: usize,
    checked_at: Option<Instant>,
    pending_paths: Vec<String>,
}
#[derive(Default)]
pub(crate) struct RenderCache {
    entries: HashMap<(usize, usize), Entry>,
    access_seq: u64,
    retained_bytes: usize,
    bases: Vec<String>,
    search: Option<(usize, String)>,
}
const CACHE_ROWS: usize = 128;
const CACHE_BYTES: usize = 2 * 1024 * 1024;
fn runs_bytes(runs: &[InlineRun]) -> usize {
    std::mem::size_of_val(runs)
        + runs
            .iter()
            .map(|run| {
                run.text.capacity()
                    + run
                        .style
                        .file
                        .as_ref()
                        .map_or(0, |file| file.payload_bytes())
                    + run.style.link.as_ref().map_or(0, String::capacity)
            })
            .sum::<usize>()
}
fn row_bytes(row: &MarkdownRow) -> usize {
    std::mem::size_of::<MarkdownRow>()
        + row.marker.as_ref().map_or(0, String::capacity)
        + match &row.part {
            Part::Text { runs, .. } => runs_bytes(runs),
            Part::Table {
                cells,
                align,
                columns,
                ..
            } => {
                std::mem::size_of_val(columns.as_ref())
                    + cells.capacity() * size_of::<Vec<Vec<InlineRun>>>()
                    + cells
                        .iter()
                        .map(|r| r.capacity() * size_of::<Vec<InlineRun>>())
                        .sum::<usize>()
                    + cells
                        .iter()
                        .flatten()
                        .map(|runs| runs_bytes(runs))
                        .sum::<usize>()
                    + std::mem::size_of_val(align.as_slice())
            }
            Part::Math(text) => text.capacity(),
            Part::Visual { id, caption } => id.capacity() + caption.capacity(),
            Part::Mermaid { fence } | Part::Code { fence, .. } => {
                fence.code.len()
                    + fence.lines.capacity() * size_of::<Range<usize>>()
                    + fence.language.capacity()
                    + fence.label.capacity()
                    + fence.path.as_ref().map_or(0, String::capacity)
            }
            Part::Rule => 0,
        }
}
impl RenderCache {
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }

    /// Starts a new frame. Returns `true` if `bases` changed.
    pub fn begin_frame(&mut self, bases: &[String], search: &Option<(usize, String)>) -> bool {
        let bases_changed = self.bases.as_slice() != bases;
        if bases_changed || &self.search != search {
            self.entries.clear();
            self.retained_bytes = 0;
            self.bases.clear();
            self.bases.extend_from_slice(bases);
            self.search.clone_from(search);
        }
        bases_changed
    }

    /// Invalidates cached rows waiting on any newly-existing path, and trims
    /// resolved-missing paths from remaining entries' pending sets.
    pub fn resolve_probed_paths(
        &mut self,
        existed: &HashSet<String>,
        missing: &HashSet<String>,
    ) -> usize {
        let mut invalidated = 0;
        let mut retained_bytes = self.retained_bytes;
        self.entries.retain(|_, entry| {
            if entry.pending_paths.is_empty() {
                return true;
            }
            if !existed.is_empty() && entry.pending_paths.iter().any(|p| existed.contains(p)) {
                retained_bytes = retained_bytes.saturating_sub(entry.bytes);
                invalidated += 1;
                return false;
            }
            if !missing.is_empty() {
                entry.pending_paths.retain(|p| {
                    if missing.contains(p) {
                        entry.bytes -= p.capacity();
                        retained_bytes -= p.capacity();
                        false
                    } else {
                        true
                    }
                });
            }
            true
        });
        self.retained_bytes = retained_bytes;
        invalidated
    }

    #[cfg(test)]
    fn get(&mut self, key: (usize, usize), source: &Arc<MarkdownRow>) -> Arc<PreparedRow> {
        let mut path_cache = PathExistenceCache::default();
        self.get_in(
            key,
            source,
            Arc::new(crate::file_editor::FileContext::new(
                self.bases.first().map(String::as_str).unwrap_or(""),
            )),
            &mut path_cache,
            Instant::now(),
        )
    }

    pub fn get_in(
        &mut self,
        key: (usize, usize),
        source: &Arc<MarkdownRow>,
        context: Arc<crate::file_editor::FileContext>,
        path_cache: &mut PathExistenceCache,
        now: Instant,
    ) -> Arc<PreparedRow> {
        if let Some(entry) = self.entries.get_mut(&key)
            && entry
                .checked_at
                .is_none_or(|at| now.saturating_duration_since(at) <= path_cache.ttl)
            && entry.context == context
            && (Arc::ptr_eq(&entry.source, source) || entry.source == *source)
        {
            self.access_seq = self.access_seq.wrapping_add(1);
            entry.access_seq = self.access_seq;
            return entry.prepared.clone();
        }
        let mut pending_paths = HashSet::new();
        let mut checked_at: Option<Instant> = None;
        let row = if !context.root.is_empty()
            || !context.dirs.is_empty()
            || !context.candidates.is_empty()
            || self.search.is_some()
        {
            let mut row = (**source).clone();
            let _ = bind_file_links_with(&mut row, &context, |path| {
                let state = path_cache.lookup_or_queue(path, now);
                let norm = natsu_core::files::path_key(path);
                let at = path_cache.entries.get(&norm).map_or(now, |e| e.checked_at);
                checked_at = Some(checked_at.map_or(at, |old| old.min(at)));
                if state == PathExistence::Pending {
                    pending_paths.insert(norm);
                }
                state
            });
            if let Some((at, query)) = &self.search {
                mark_row(&mut row, query, *at == key.0);
            }
            Arc::new(row)
        } else {
            source.clone()
        };
        let inline = match &row.part {
            Part::Text { runs, heading }
                if !runs.iter().any(|run| run.style.code || run.style.math) =>
            {
                Some(PreparedInline::new(runs, *heading > 0))
            }
            _ => None,
        };
        let prepared = Arc::new(PreparedRow {
            selection: if matches!(row.part, Part::Code { .. }) {
                SharedString::default()
            } else {
                selection_text(&row).into()
            },
            row,
            inline,
        });
        let pending_paths: Vec<_> = pending_paths.into_iter().collect();
        let bytes = size_of::<Entry>()
            + size_of::<PreparedRow>()
            + row_bytes(source)
            + pending_paths.capacity() * size_of::<String>()
            + pending_paths.iter().map(String::capacity).sum::<usize>()
            + prepared.selection.len()
            + prepared.inline.as_ref().map_or(0, |inline| {
                inline.text.len()
                    + inline.runs.capacity() * std::mem::size_of::<PreparedRun>()
                    + inline
                        .runs
                        .iter()
                        .map(|run| {
                            run.pieces.capacity()
                                * std::mem::size_of::<(Range<usize>, Option<usize>)>()
                        })
                        .sum::<usize>()
                    + inline.urls.iter().map(String::capacity).sum::<usize>()
                    + inline
                        .runs
                        .iter()
                        .map(|run| run.style.link.as_ref().map_or(0, String::capacity))
                        .sum::<usize>()
                    + inline.fonts.capacity() * std::mem::size_of::<(Range<usize>, SharedString)>()
                    + inline.links.capacity() * std::mem::size_of::<Range<usize>>()
            })
            + if Arc::ptr_eq(source, &prepared.row) {
                0
            } else {
                row_bytes(&prepared.row)
            };
        if let Some(old) = self.entries.remove(&key) {
            self.retained_bytes = self.retained_bytes.saturating_sub(old.bytes);
        }
        if bytes > CACHE_BYTES {
            return prepared;
        }
        while self.entries.len() >= CACHE_ROWS || self.retained_bytes + bytes > CACHE_BYTES {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.access_seq)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.retained_bytes = self.retained_bytes.saturating_sub(removed.bytes);
            }
        }
        self.access_seq = self.access_seq.wrapping_add(1);
        self.retained_bytes += bytes;
        self.entries.insert(
            key,
            Entry {
                context,
                source: source.clone(),
                prepared: prepared.clone(),
                checked_at,
                access_seq: self.access_seq,
                bytes,
                pending_paths,
            },
        );
        prepared
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> Arc<MarkdownRow> {
        Arc::new(
            rows(&Block::Paragraph {
                runs: vec![InlineRun {
                    text: text.into(),
                    style: Default::default(),
                }],
            })
            .remove(0),
        )
    }

    #[test]
    fn prepared_text_is_reused_across_frames_and_content_changes_invalidate_it() {
        let mut cache = RenderCache::default();
        cache.begin_frame(&[], &None);
        let source = row("already here café");
        let first = cache.get((1, 16), &source);
        assert_eq!(&*first.inline.as_ref().unwrap().text, "already here café");
        cache.begin_frame(&[], &None);
        assert!(Arc::ptr_eq(&first, &cache.get((1, 16), &source)));
        let changed = cache.get((1, 16), &row("new text"));
        assert!(!Arc::ptr_eq(&first, &changed));
        // Bounded LRU keeps recently used rows across multiple off-screen frames.
        cache.begin_frame(&[], &None);
        cache.begin_frame(&[], &None);
        cache.begin_frame(&[], &None);
        assert!(Arc::ptr_eq(&changed, &cache.get((1, 16), &row("new text"))));
        // Changing search or bases clears retained entries.
        assert!(cache.begin_frame(&["/tmp".into()], &None));
        assert!(cache.entries.is_empty());
        assert_eq!(cache.retained_bytes(), 0);
    }

    #[test]
    fn prepared_cache_respects_memory_and_row_limits_and_resolves_new_searches() {
        let mut cache = RenderCache::default();
        cache.begin_frame(&[], &None);
        for n in 0..500 {
            cache.get((n, 16), &row(&"many words ".repeat(150)));
            assert!(cache.entries.len() <= CACHE_ROWS);
            assert!(cache.retained_bytes() <= CACHE_BYTES);
            assert_eq!(
                cache.retained_bytes(),
                cache.entries.values().map(|e| e.bytes).sum::<usize>()
            );
        }
        cache.begin_frame(&[], &Some((2, "café".into())));
        let prepared = cache.get((2, 16), &row("read café"));
        assert!(
            prepared
                .inline
                .as_ref()
                .unwrap()
                .runs
                .iter()
                .any(|run| run.style.search == Some(true))
        );
    }

    #[test]
    fn lru_eviction_preserves_hot_rows_instead_of_clearing_table() {
        let mut cache = RenderCache::default();
        cache.begin_frame(&[], &None);
        let sources: Vec<_> = (0..=CACHE_ROWS)
            .map(|i| row(&format!("row number {i}")))
            .collect();
        let first = cache.get((0, 0), &sources[0]);
        for (i, source) in sources.iter().enumerate().take(CACHE_ROWS).skip(1) {
            cache.get((i, 0), source);
        }
        // Touch row 0 so row 1 becomes the least recently used.
        assert!(Arc::ptr_eq(&first, &cache.get((0, 0), &sources[0])));
        // Inserting one more row evicts only row 1, keeping row 0 and 2..CACHE_ROWS.
        cache.get((CACHE_ROWS, 0), &sources[CACHE_ROWS]);
        assert_eq!(cache.entries.len(), CACHE_ROWS);
        assert!(cache.entries.contains_key(&(0, 0)));
        assert!(!cache.entries.contains_key(&(1, 0)));
        assert!(cache.entries.contains_key(&(2, 0)));
        assert!(cache.entries.contains_key(&(CACHE_ROWS, 0)));
    }

    #[test]
    fn path_existence_cache_deduplicates_coalesces_expires_and_caps_capacity() {
        let now = Instant::now();
        let mut cache = PathExistenceCache::with_limits(4, Duration::from_secs(5));
        assert_eq!(
            cache.lookup_or_queue("/tmp/demo/Cargo.toml", now),
            PathExistence::Pending
        );
        // Trailing slash / duplicate path normalizes to same key and does not duplicate.
        assert_eq!(
            cache.lookup_or_queue("/tmp/demo/Cargo.toml/", now),
            PathExistence::Pending
        );
        let batch = cache.take_pending_batch();
        assert_eq!(batch.len(), 1);
        // While in-flight, another lookup does not re-queue.
        assert_eq!(
            cache.lookup_or_queue("/tmp/demo/Cargo.toml", now),
            PathExistence::Pending
        );
        assert!(!cache.has_queued());

        let key = batch[0].0.clone();
        let (existed, missing) = cache.apply_results(vec![(key.clone(), true)], now);
        assert!(existed.contains(&key));
        assert!(missing.is_empty());
        assert_eq!(
            cache.lookup_or_queue("/tmp/demo/Cargo.toml", now + Duration::from_secs(4)),
            PathExistence::Exists
        );
        // After TTL expires, it transitions back to Pending and queues re-probe.
        assert_eq!(
            cache.lookup_or_queue("/tmp/demo/Cargo.toml", now + Duration::from_secs(6)),
            PathExistence::Pending
        );
        assert_eq!(cache.take_pending_batch().len(), 1);

        let later = now + Duration::from_secs(7);
        for i in 0..10 {
            cache.lookup_or_queue(&format!("/tmp/{i}.rs"), later);
        }
        assert_eq!(cache.queued_paths.len(), 3);
        assert!(cache.take_pending_batch().is_empty());
        cache.apply_results(vec![(key, false)], later);
        let batch = cache.take_pending_batch();
        cache.apply_results(batch.into_iter().map(|(k, _)| (k, true)).collect(), later);
        assert_eq!(cache.len(), 4);
        cache.lookup_or_queue("/tmp/extra.rs", later + Duration::from_secs(2));
        assert_eq!(cache.len(), 3);
        assert!(cache.has_queued());
        cache.clear();
        assert_eq!(cache.retained_bytes(), 0);
    }

    #[test]
    fn resolve_probed_paths_only_invalidates_rows_waiting_on_existing_files() {
        let root = std::env::temp_dir().join(format!(
            "natsu-targeted-inv-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();

        let base = root.to_string_lossy().into_owned();
        let context = Arc::new(crate::file_editor::FileContext::new(&base));
        let mut cache = RenderCache::default();
        let mut path_cache = PathExistenceCache::default();
        let now = Instant::now();
        cache.begin_frame(std::slice::from_ref(&base), &None);

        let plain = row("just plain text");
        let existing_chip = Arc::new(
            rows(&Block::Paragraph {
                runs: vec![InlineRun {
                    text: "Cargo.toml".into(),
                    style: InlineStyle {
                        code: true,
                        ..Default::default()
                    },
                }],
            })
            .remove(0),
        );
        let missing_chip = Arc::new(
            rows(&Block::Paragraph {
                runs: vec![InlineRun {
                    text: "nope.rs".into(),
                    style: InlineStyle {
                        code: true,
                        ..Default::default()
                    },
                }],
            })
            .remove(0),
        );

        let p_plain = cache.get_in((0, 0), &plain, context.clone(), &mut path_cache, now);
        let p_existing = cache.get_in(
            (1, 0),
            &existing_chip,
            context.clone(),
            &mut path_cache,
            now,
        );
        let p_missing = cache.get_in((2, 0), &missing_chip, context.clone(), &mut path_cache, now);
        // Before background probe completes, neither bare chip is linked.
        let Part::Text { runs, .. } = &p_existing.row.part else {
            panic!()
        };
        assert_eq!(runs[0].style.link, None);

        let batch = path_cache.take_pending_batch();
        assert_eq!(batch.len(), 2);
        let results: Vec<_> = batch
            .into_iter()
            .map(|(k, raw)| (k, std::path::Path::new(&raw).is_file()))
            .collect();
        let (existed, missing) = path_cache.apply_results(results, now);
        let invalidated = cache.resolve_probed_paths(&existed, &missing);
        assert_eq!(
            invalidated, 1,
            "only the row with Cargo.toml is invalidated"
        );
        assert_eq!(
            cache.retained_bytes(),
            cache.entries.values().map(|e| e.bytes).sum::<usize>()
        );

        // Plain row and missing-only row remain cached (identical Arc).
        assert!(Arc::ptr_eq(
            &p_plain,
            &cache.get_in((0, 0), &plain, context.clone(), &mut path_cache, now)
        ));
        assert!(Arc::ptr_eq(
            &p_missing,
            &cache.get_in((2, 0), &missing_chip, context.clone(), &mut path_cache, now)
        ));
        // Existing chip row is re-bound and now clickable.
        let p_existing_after = cache.get_in(
            (1, 0),
            &existing_chip,
            context.clone(),
            &mut path_cache,
            now,
        );
        assert!(!Arc::ptr_eq(&p_existing, &p_existing_after));
        let Part::Text { runs, .. } = &p_existing_after.row.part else {
            panic!()
        };
        assert!(runs[0].style.link.is_some());
        let later = now + PATH_CACHE_TTL + Duration::from_millis(1);
        for (ix, chip) in [(1, &existing_chip), (2, &missing_chip)] {
            let pending = cache.get_in((ix, 0), chip, context.clone(), &mut path_cache, later);
            let Part::Text { runs, .. } = &pending.row.part else {
                panic!()
            };
            assert!(runs[0].style.link.is_none());
        }
        assert_eq!(path_cache.take_pending_batch().len(), 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn streaming_100_chunks_and_60_row_scroll_dedupes_stats_and_hits_lru_cache() {
        let root = std::env::temp_dir().join(format!(
            "natsu-stream-scroll-bench-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut dirs = Vec::new();
        for d in 0..8 {
            let dir = root.join(format!("dir-{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            dirs.push(dir.to_string_lossy().into_owned());
        }
        // Create 10 existing files in dir-3; 10 remain missing.
        for f in 0..10 {
            std::fs::write(
                root.join("dir-3").join(format!("file_{f}.rs")),
                "fn main() {}\n",
            )
            .unwrap();
        }
        let mut context = crate::file_editor::FileContext::new(&dirs[0]);
        context.dirs = dirs.clone();
        let context = Arc::new(context);

        let make_chip_runs = |suffix: &str| {
            let mut runs: Vec<InlineRun> = (0..20)
                .map(|f| InlineRun {
                    text: format!("file_{f}.rs"),
                    style: InlineStyle {
                        code: true,
                        ..Default::default()
                    },
                })
                .collect();
            runs.push(InlineRun {
                text: suffix.into(),
                style: Default::default(),
            });
            Arc::new(rows(&Block::Paragraph { runs }).remove(0))
        };

        let mut render_cache = RenderCache::default();
        let mut path_cache = PathExistenceCache::default();
        let now = Instant::now();
        let mut bg_stat_calls = 0usize;

        // 100 streaming chunk updates on the same row key with M=20 chips and K=8 dirs.
        for chunk in 0..100 {
            render_cache.begin_frame(&dirs, &None);
            let source = make_chip_runs(&format!(" chunk-{chunk}"));
            let prepared =
                render_cache.get_in((1, 0), &source, context.clone(), &mut path_cache, now);
            if chunk == 0 {
                let Part::Text { runs, .. } = &prepared.row.part else {
                    panic!()
                };
                assert!(
                    runs.iter().take(20).all(|r| r.style.link.is_none()),
                    "initial frame must not synchronously stat bare chips"
                );
            }
            if path_cache.has_queued() {
                let batch = path_cache.take_pending_batch();
                bg_stat_calls += batch.len();
                let results: Vec<_> = batch
                    .into_iter()
                    .map(|(k, raw)| (k, std::path::Path::new(&raw).is_file()))
                    .collect();
                let (existed, missing) = path_cache.apply_results(results, now);
                render_cache.resolve_probed_paths(&existed, &missing);
            }
        }
        // Without deduplication/caching, 100 * 20 * 8 = 16,000 stats; with TTL cache <= 160.
        assert_eq!(bg_stat_calls, 160);

        // Verify final streamed row has exact multi-root confirm semantics for existing files
        // and no links for missing files.
        render_cache.begin_frame(&dirs, &None);
        let final_source = make_chip_runs(" chunk-99");
        let final_prepared =
            render_cache.get_in((1, 0), &final_source, context.clone(), &mut path_cache, now);
        let Part::Text { runs, .. } = &final_prepared.row.part else {
            panic!()
        };
        for run in runs.iter().take(10) {
            let link = run.style.file.as_ref().expect("existing file linked");
            assert_eq!(link.choices.len(), 1);
            assert!(link.confirm && link.single().is_none());
        }
        for run in runs.iter().take(20).skip(10) {
            assert_eq!(run.style.link, None, "missing file stays unlinked");
        }

        // 60-row scroll back-and-forth across frames: bounded LRU keeps the working set warm.
        let scroll_rows: Vec<_> = (0..60)
            .map(|i| make_chip_runs(&format!(" history-row-{i}")))
            .collect();
        let mut first_pass = Vec::with_capacity(60);
        for window_start in (0..60).step_by(15) {
            render_cache.begin_frame(&dirs, &None);
            for (i, row_src) in scroll_rows
                .iter()
                .enumerate()
                .take((window_start + 15).min(60))
                .skip(window_start)
            {
                first_pass.push(render_cache.get_in(
                    (100 + i, 0),
                    row_src,
                    context.clone(),
                    &mut path_cache,
                    now,
                ));
            }
        }
        // Scroll back across all 60 rows: every single row hits RenderCache and queues 0 probes.
        let mut hits = 0usize;
        for window_start in (0..60).step_by(15).rev() {
            render_cache.begin_frame(&dirs, &None);
            for i in window_start..(window_start + 15).min(60) {
                let again = render_cache.get_in(
                    (100 + i, 0),
                    &scroll_rows[i],
                    context.clone(),
                    &mut path_cache,
                    now,
                );
                if Arc::ptr_eq(&first_pass[i], &again) {
                    hits += 1;
                }
            }
        }
        assert_eq!(
            hits, 60,
            "all 60 scrolled rows should hit bounded LRU cache"
        );
        assert!(
            !path_cache.has_queued(),
            "no new probes needed during scroll"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
