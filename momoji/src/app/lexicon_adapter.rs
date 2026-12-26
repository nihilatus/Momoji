use crate::ime::{
    CandidateNoteProvider, JapaneseImeController, KkcDictionary, UserDictionaryStore,
    ViterbiKkcEngine,
};
use crate::lexicon::{CompositeLexicon, LexiconQuery, LexiconStore, StaticHomophoneLexicon};
use std::path::Path;
use std::sync::Arc;

/// Adapts any [`LexiconQuery`] implementation into the IME's read-only
/// [`CandidateNoteProvider`] interface so `ime` and `lexicon` stay decoupled.
pub struct LexiconNoteAdapter<L = StaticHomophoneLexicon> {
    lexicon: L,
}

impl<L> LexiconNoteAdapter<L> {
    pub fn new(lexicon: L) -> Self {
        Self { lexicon }
    }
}

impl<L: LexiconQuery> CandidateNoteProvider for LexiconNoteAdapter<L> {
    fn lookup_note(&self, yomi: &str, surface: &str) -> Option<String> {
        self.lexicon.lookup_brief_note(yomi, surface)
    }
}

/// Loads the optional `MMLX` v1 lexicon via `mmap`, falling back cleanly to
/// [`CompositeLexicon::static_only`] when absent or unreadable.
///
/// Accepts either a direct `.bin` file path or a Momoji base directory
/// (passed to [`LexiconStore::open_optional`]).
pub fn load_composite_lexicon(path: Option<&Path>) -> Arc<CompositeLexicon> {
    let Some(path) = path else {
        return Arc::new(CompositeLexicon::static_only());
    };
    let loaded = if path.is_file() {
        LexiconStore::open(path).map(Some)
    } else {
        LexiconStore::open_optional(path)
    };
    match loaded {
        Ok(Some(store)) => {
            eprintln!(
                "[lexicon] mmap-loaded optional lexicon ({} entries, {} synonym groups)",
                store.entry_count(),
                store.synonym_group_count()
            );
            Arc::new(CompositeLexicon::new(Some(store)))
        }
        Ok(None) => Arc::new(CompositeLexicon::static_only()),
        Err(err) => {
            eprintln!(
                "[lexicon] Optional lexicon unavailable at {} ({err}); falling back to static homophones",
                path.display()
            );
            Arc::new(CompositeLexicon::static_only())
        }
    }
}

/// Default IME note provider backed by the built-in static homophone tables.
pub fn default_ime_note_provider() -> Box<dyn CandidateNoteProvider> {
    Box::new(LexiconNoteAdapter::new(StaticHomophoneLexicon))
}

/// IME note provider backed by a shared [`CompositeLexicon`] so IME candidate
/// glosses and `WriterApp` share a single `mmap`.
pub fn lexicon_ime_note_provider(lexicon: Arc<CompositeLexicon>) -> Box<dyn CandidateNoteProvider> {
    Box::new(LexiconNoteAdapter::new(lexicon))
}

/// Constructs a [`JapaneseImeController`] sharing an existing
/// `Arc<CompositeLexicon>` for candidate-note lookups.
pub fn build_ime_controller_with_lexicon(
    dictionary: Box<dyn KkcDictionary + Send + Sync>,
    user_store: UserDictionaryStore,
    lexicon: Arc<CompositeLexicon>,
) -> JapaneseImeController {
    JapaneseImeController::new(ViterbiKkcEngine::with_note_provider(
        dictionary,
        user_store,
        lexicon_ime_note_provider(lexicon),
    ))
}

/// Constructs a [`JapaneseImeController`] wired with the default `lexicon`
/// note provider.
pub fn build_ime_controller(
    dictionary: Box<dyn KkcDictionary + Send + Sync>,
    user_store: UserDictionaryStore,
) -> JapaneseImeController {
    build_ime_controller_with_lexicon(
        dictionary,
        user_store,
        Arc::new(CompositeLexicon::static_only()),
    )
}
