pub mod homophone;
pub mod model;
pub mod store;

pub use homophone::{
    lookup_homophone_note, lookup_homophone_note_with_comment, static_homophone_entries,
};
pub use model::{
    CompositeLexicon, LexiconEntry, LexiconQuery, StaticHomophoneLexicon, SynonymGroup,
};
pub use store::LexiconStore;
