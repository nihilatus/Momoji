use crate::ime::{
    CandidateNoteProvider, JapaneseImeController, KkcDictionary, UserDictionaryStore,
    ViterbiKkcEngine,
};
use crate::lexicon::{LexiconQuery, StaticHomophoneLexicon};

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

/// Default IME note provider backed by the built-in static homophone tables.
pub fn default_ime_note_provider() -> Box<dyn CandidateNoteProvider> {
    Box::new(LexiconNoteAdapter::new(StaticHomophoneLexicon))
}

/// Constructs a [`JapaneseImeController`] wired with the default `lexicon`
/// note provider.
pub fn build_ime_controller(
    dictionary: Box<dyn KkcDictionary + Send + Sync>,
    user_store: UserDictionaryStore,
) -> JapaneseImeController {
    JapaneseImeController::new(ViterbiKkcEngine::with_note_provider(
        dictionary,
        user_store,
        default_ime_note_provider(),
    ))
}
