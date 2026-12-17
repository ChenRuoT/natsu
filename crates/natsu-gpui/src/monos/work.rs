//! Read selected Mono work metadata in the background, once per source revision.
use super::*;
use natsu_core::i18n::{tr, tr_fmt};
type Revision = (u64, u64, u64);
#[derive(Default)]
pub(super) struct Cache {
    revisions: HashMap<String, Revision>,
    pending: HashSet<String>,
    pub(super) checked: HashMap<String, std::time::Instant>,
    pub(super) documents: HashMap<String, mono::Document>,
    pub(super) loading_documents: HashSet<String>,
    document_generations: HashMap<String, u64>,
    loading_generations: HashMap<String, u64>,
}
impl Cache {
    pub(super) fn document_generation(&self, id: &str) -> u64 {
        self.document_generations.get(id).copied().unwrap_or(0)
    }
    pub(super) fn bump_document_generation(&mut self, id: &str) -> u64 {
        let next = self.document_generation(id).wrapping_add(1);
        self.document_generations.insert(id.to_owned(), next);
        next
    }
}
/// Whether `id` is a document `mono`'s chat projection carries whole, rather
/// than one read from the shared store.
pub(super) fn inline_document(mono: &Mono, id: &str) -> bool {
    mono.documents.iter().any(|d| {
        d.id == id
            && (d.kind == "visual" || !mono.desktop_document_ids.iter().any(|source| source == id))
    })
}
fn shared_metadata_changed(old: Option<&mono::Document>, new: &mono::Document) -> bool {
    old.is_none_or(|old| {
        old.kind != new.kind
            || old.title != new.title
            || old.created_at != new.created_at
            || old.updated_at != new.updated_at
    })
}
fn inline_body_changed(old: Option<&mono::Document>, new: &mono::Document) -> bool {
    old.is_none_or(|old| old.kind != new.kind || old.body != new.body)
}
impl Monos {
    pub(super) fn evict_document_readers(&mut self, id: &str) {
        self.documents.remove(id);
        self.html_documents.remove(id);
        self.visual_documents.remove(id);
    }
    fn sync_loaded_document(&mut self, id: &str, document: mono::Document) -> bool {
        let changed = self.work.documents.get(id) != Some(&document);
        let reader_changed = self
            .work
            .documents
            .get(id)
            .is_none_or(|old| old.kind != document.kind || old.body != document.body);
        self.work.documents.insert(id.to_owned(), document);
        if reader_changed {
            self.documents.remove(id);
            self.html_documents.remove(id);
        }
        changed
    }
    pub(super) fn finish_document_load(
        &mut self,
        id: &str,
        generation: u64,
        result: Result<Option<mono::Document>, String>,
        cx: &mut Context<Self>,
    ) {
        if self.work.loading_generations.get(id) == Some(&generation) {
            self.work.loading_generations.remove(id);
            self.work.loading_documents.remove(id);
        }
        // Ignore late reads from older document revisions or deleted documents.
        if self.work.document_generation(id) != generation {
            return;
        }
        match result {
            Ok(Some(document)) => {
                self.sync_loaded_document(id, document);
            }
            Ok(None) => {
                self.forget_document(id, cx);
                self.error = Some(tr("Document unavailable. It may have been deleted.").into());
            }
            Err(error) => {
                self.error = Some(tr_fmt(
                    "Could not open this document: {error}",
                    &[("error", &error)],
                ))
            }
        }
        cx.notify();
    }
    /// The shared store no longer has `id`: drop its cached body and readers,
    /// and send any page or remembered view showing it back to the Documents
    /// list. The chat's reference to it can outlive the record.
    pub(super) fn forget_document(&mut self, id: &str, cx: &mut Context<Self>) {
        self.work.bump_document_generation(id);
        self.work.loading_generations.remove(id);
        self.work.loading_documents.remove(id);
        self.work.documents.remove(id);
        self.evict_document_readers(id);
        let route = Some(Route::Document(id.into()));
        if self.route == route {
            self.route = None;
            self.overview_tab = OverviewTab::Documents;
        }
        for view in self.panel_views.values_mut() {
            if view.route == route {
                view.route = None;
                view.tab = OverviewTab::Documents;
            }
        }
        cx.notify();
    }
    pub(super) fn open_document(&mut self, id: &str, cx: &mut Context<Self>) {
        // Visual documents carry their whole body from the chat projection.
        if self.current().is_some_and(|mono| inline_document(mono, id)) {
            return;
        }
        let generation = self.work.document_generation(id);
        if self.work.loading_generations.get(id) == Some(&generation) {
            return;
        }
        self.work.loading_documents.insert(id.into());
        self.work.loading_generations.insert(id.into(), generation);
        let store = self.store.clone();
        let id = id.to_owned();
        let target = id.clone();
        let task = cx
            .background_executor()
            .spawn(async move { locked(&store)?.mono_document(&target) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_document_load(&id, generation, result, cx);
            });
        })
        .detach();
    }
    pub(super) fn refresh_work(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.work.pending.contains(id)
            || self
                .work
                .checked
                .get(id)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let Some(mono) = self.roster.get(id) else {
            return;
        };
        let Some(session) = mono.session_id else {
            return;
        };
        let cached_docs: Vec<(String, u64)> = mono
            .desktop_document_ids
            .iter()
            .filter(|doc_id| {
                !inline_document(mono, doc_id) && self.work.documents.contains_key(*doc_id)
            })
            .map(|doc_id| (doc_id.clone(), self.work.document_generation(doc_id)))
            .collect();
        self.work.pending.insert(id.into());
        self.work
            .checked
            .insert(id.into(), std::time::Instant::now());
        let previous = self.work.revisions.get(id).copied();
        let store = self.store.clone();
        let id = id.to_owned();
        let work = cx.background_executor().spawn(async move {
            let db = locked(&store)?;
            let revision = db.mono_work_revision(session)?;
            if revision.is_some() && revision != previous {
                let data = db.mono_work(session)?;
                let mut refreshed_bodies = Vec::with_capacity(cached_docs.len());
                if data.is_some() {
                    for (doc_id, generation) in cached_docs {
                        let body = db.mono_document(&doc_id)?;
                        refreshed_bodies.push((doc_id, generation, body));
                    }
                }
                Ok::<_, String>((revision, data, refreshed_bodies))
            } else {
                Ok((revision, None, Vec::new()))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work.pending.remove(&id);
                let (revision, data, refreshed_bodies) = match result {
                    Ok(value) => value,
                    Err(error) => {
                        this.error = Some(tr_fmt(
                            "Could not refresh this Mono’s work: {error}",
                            &[("error", &error)],
                        ));
                        cx.notify();
                        return;
                    }
                };
                if let Some(revision) = revision {
                    this.work.revisions.insert(id.clone(), revision);
                }
                let Some((documents, launches)) = data else {
                    return;
                };
                let (changed, previous_docs, current_docs, inline_ids) = {
                    let Some(mono) = this
                        .roster
                        .get_mut(&id)
                        .filter(|m| m.session_id == Some(session))
                    else {
                        return;
                    };
                    let previous_docs: HashMap<String, mono::Document> = mono
                        .documents
                        .iter()
                        .map(|doc| (doc.id.clone(), doc.clone()))
                        .collect();
                    let changed = mono.apply_work(documents, launches).unwrap_or(false);
                    let current_docs: HashMap<String, mono::Document> = mono
                        .documents
                        .iter()
                        .map(|doc| (doc.id.clone(), doc.clone()))
                        .collect();
                    let inline_ids: HashSet<String> = mono
                        .documents
                        .iter()
                        .filter(|doc| inline_document(mono, &doc.id))
                        .map(|doc| doc.id.clone())
                        .collect();
                    (changed, previous_docs, current_docs, inline_ids)
                };

                let mut body_changed = false;
                let mut checked_ids = HashSet::new();
                for (doc_id, captured_generation, fetched) in refreshed_bodies {
                    if this.work.document_generation(&doc_id) != captured_generation {
                        continue;
                    }
                    checked_ids.insert(doc_id.clone());
                    if !current_docs.contains_key(&doc_id) || inline_ids.contains(&doc_id) {
                        continue;
                    }
                    match fetched {
                        Some(fresh) => {
                            if this.sync_loaded_document(&doc_id, fresh) {
                                this.work.bump_document_generation(&doc_id);
                                body_changed = true;
                            }
                        }
                        None => {
                            body_changed = true;
                            if this.active.as_deref() == Some(&id)
                                && this.route == Some(Route::Document(doc_id.clone()))
                            {
                                this.forget_document(&doc_id, cx);
                                this.error = Some(
                                    tr("Document unavailable. It may have been deleted.").into(),
                                );
                            } else {
                                this.work.bump_document_generation(&doc_id);
                                this.work.documents.remove(&doc_id);
                                this.evict_document_readers(&doc_id);
                            }
                        }
                    }
                }

                if changed {
                    for old_id in previous_docs.keys() {
                        if !current_docs.contains_key(old_id) {
                            if this.active.as_deref() == Some(&id)
                                && this.route == Some(Route::Document(old_id.clone()))
                            {
                                this.forget_document(old_id, cx);
                            } else {
                                this.work.bump_document_generation(old_id);
                                this.work.documents.remove(old_id);
                                this.evict_document_readers(old_id);
                            }
                        }
                    }
                    for (doc_id, new_doc) in &current_docs {
                        let old_doc = previous_docs.get(doc_id);
                        if inline_ids.contains(doc_id) {
                            if inline_body_changed(old_doc, new_doc) {
                                this.work.bump_document_generation(doc_id);
                                this.work.documents.remove(doc_id);
                                this.evict_document_readers(doc_id);
                            }
                        } else if !checked_ids.contains(doc_id)
                            && shared_metadata_changed(old_doc, new_doc)
                        {
                            this.work.bump_document_generation(doc_id);
                            this.work.documents.remove(doc_id);
                            this.evict_document_readers(doc_id);
                            if this.active.as_deref() == Some(&id)
                                && this.route == Some(Route::Document(doc_id.clone()))
                            {
                                this.open_document(doc_id, cx);
                            }
                        }
                    }
                    this.configure_chat(&id, cx);
                    this.refresh_cards(cx);
                    cx.emit(Changed);
                    cx.notify();
                } else if body_changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
