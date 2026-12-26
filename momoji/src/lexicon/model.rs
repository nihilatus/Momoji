use crate::lexicon::homophone;
use crate::lexicon::store::LexiconStore;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconEntry {
    pub headword: String,
    pub reading: String,
    pub brief_note: String,
    pub definition: String,
    pub synonym_group_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynonymGroup {
    pub group_id: u32,
    pub label: String,
    pub members: Vec<String>,
}

/// Read-only offline lexicon query interface for meanings, brief glosses,
/// and synonym groups.
pub trait LexiconQuery: Send + Sync {
    fn lookup_brief_note(&self, reading: &str, surface: &str) -> Option<String>;
    fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry>;
    fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry>;
    fn lookup_synonyms(&self, headword: &str) -> Vec<SynonymGroup>;
}

impl<L: LexiconQuery + ?Sized> LexiconQuery for Arc<L> {
    fn lookup_brief_note(&self, reading: &str, surface: &str) -> Option<String> {
        (**self).lookup_brief_note(reading, surface)
    }

    fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry> {
        (**self).lookup_entries(headword)
    }

    fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry> {
        (**self).lookup_by_reading(reading)
    }

    fn lookup_synonyms(&self, headword: &str) -> Vec<SynonymGroup> {
        (**self).lookup_synonyms(headword)
    }
}

/// Built-in read-only homophone gloss provider backed by the static literary
/// and common-usage tables.
#[derive(Debug, Default, Clone, Copy)]
pub struct StaticHomophoneLexicon;

impl LexiconQuery for StaticHomophoneLexicon {
    fn lookup_brief_note(&self, reading: &str, surface: &str) -> Option<String> {
        homophone::lookup_homophone_note(reading, surface)
    }

    fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry> {
        if headword.is_empty() {
            return Vec::new();
        }
        homophone::static_homophone_entries()
            .filter(|&(_, surface, _)| surface == headword)
            .map(|(yomi, surface, note)| LexiconEntry {
                headword: surface.to_string(),
                reading: yomi.to_string(),
                brief_note: note.to_string(),
                definition: note.to_string(),
                synonym_group_id: None,
            })
            .collect()
    }

    fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry> {
        if reading.is_empty() {
            return Vec::new();
        }
        homophone::static_homophone_entries()
            .filter(|&(yomi, _, _)| yomi == reading)
            .map(|(yomi, surface, note)| LexiconEntry {
                headword: surface.to_string(),
                reading: yomi.to_string(),
                brief_note: note.to_string(),
                definition: note.to_string(),
                synonym_group_id: None,
            })
            .collect()
    }

    fn lookup_synonyms(&self, _headword: &str) -> Vec<SynonymGroup> {
        Vec::new()
    }
}

/// Queries an optional `mmap`-backed [`LexiconStore`] first and falls back to
/// the built-in [`StaticHomophoneLexicon`] when the store is absent or misses.
pub struct CompositeLexicon {
    store: Option<LexiconStore>,
}

impl CompositeLexicon {
    pub fn new(store: Option<LexiconStore>) -> Self {
        Self { store }
    }

    pub fn static_only() -> Self {
        Self { store: None }
    }

    pub fn store(&self) -> Option<&LexiconStore> {
        self.store.as_ref()
    }
}

impl LexiconQuery for CompositeLexicon {
    fn lookup_brief_note(&self, reading: &str, surface: &str) -> Option<String> {
        if let Some(store) = &self.store {
            if let Some(note) = store.lookup_brief_note(reading, surface) {
                return Some(note);
            }
        }
        StaticHomophoneLexicon.lookup_brief_note(reading, surface)
    }

    fn lookup_entries(&self, headword: &str) -> Vec<LexiconEntry> {
        if let Some(store) = &self.store {
            let entries = store.lookup_entries(headword);
            if !entries.is_empty() {
                return entries;
            }
        }
        StaticHomophoneLexicon.lookup_entries(headword)
    }

    fn lookup_by_reading(&self, reading: &str) -> Vec<LexiconEntry> {
        if let Some(store) = &self.store {
            let entries = store.lookup_by_reading(reading);
            if !entries.is_empty() {
                return entries;
            }
        }
        StaticHomophoneLexicon.lookup_by_reading(reading)
    }

    fn lookup_synonyms(&self, headword: &str) -> Vec<SynonymGroup> {
        if let Some(store) = &self.store {
            return store.lookup_synonyms(headword);
        }
        Vec::new()
    }
}
