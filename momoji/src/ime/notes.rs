/// Read-only candidate gloss provider injected into [`super::ViterbiKkcEngine`].
///
/// Keeps `ime` strictly decoupled from `lexicon`: `ime` handles candidate
/// ranking and user-dictionary custom comments, while `app/` wires an adapter
/// backed by `lexicon` when richer homophone notes are desired.
pub trait CandidateNoteProvider: Send + Sync {
    fn lookup_note(&self, yomi: &str, surface: &str) -> Option<String>;
}

/// Default note provider that returns no static glosses.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopNoteProvider;

impl CandidateNoteProvider for NoopNoteProvider {
    fn lookup_note(&self, _yomi: &str, _surface: &str) -> Option<String> {
        None
    }
}
