use crate::ime::{
    CandidateNoteProvider, JapaneseImeController, KkcDictionary, UserDictionaryStore,
    ViterbiKkcEngine,
};
use crate::lexicon::{
    CompositeLexicon, LexiconQuery, LexiconStore, StaticHomophoneLexicon, ZhuyinStore,
};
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

/// Loads the optional `MMLX` v2 lexicon and optional `MMZY` v1 Zhuyin index via
/// `mmap`, falling back cleanly when absent or unreadable.
///
/// Accepts either a direct `.bin` file path (lexicon only) or a Momoji base
/// directory (passed to [`LexiconStore::open_optional`] and
/// [`ZhuyinStore::open_optional`]).
pub fn load_composite_lexicon(path: Option<&Path>) -> Arc<CompositeLexicon> {
    let Some(path) = path else {
        return Arc::new(CompositeLexicon::static_only());
    };
    let (lex_loaded, zhuyin_loaded) = if path.is_file() {
        (LexiconStore::open(path).map(Some), Ok(None))
    } else {
        (
            LexiconStore::open_optional(path),
            ZhuyinStore::open_optional(path),
        )
    };
    let store = match lex_loaded {
        Ok(Some(store)) => {
            eprintln!(
                "[lexicon] mmap-loaded optional lexicon ({} entries, {} synonym groups)",
                store.entry_count(),
                store.synonym_group_count()
            );
            Some(store)
        }
        Ok(None) => None,
        Err(err) => {
            eprintln!(
                "[lexicon] Optional lexicon unavailable at {} ({err}); falling back to static homophones",
                path.display()
            );
            None
        }
    };
    let zhuyin = match zhuyin_loaded {
        Ok(Some(zh)) => {
            eprintln!(
                "[lexicon] mmap-loaded optional Zhuyin index ({} buckets, {} skeletons, {} entries)",
                zh.syllable_bucket_count(),
                zh.skeleton_count(),
                zh.entry_count()
            );
            Some(zh)
        }
        Ok(None) => None,
        Err(err) => {
            eprintln!(
                "[lexicon] Optional Zhuyin index unavailable at {} ({err})",
                path.display()
            );
            None
        }
    };
    Arc::new(CompositeLexicon::new_with_zhuyin(store, zhuyin))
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
