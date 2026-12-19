use super::*;

#[test]
fn resolve_diff_target_pos_covers_current_containing_and_fallback() {
    let containing = |pos: usize, at_start: bool| DiffAnchor::Containing { pos, at_start };
    let cases = [
        (true, DiffAnchor::Current(0), Ok(1)),
        (true, DiffAnchor::Current(2), Err(BoundaryEdge::Last)),
        (false, DiffAnchor::Current(2), Ok(1)),
        (false, DiffAnchor::Current(0), Err(BoundaryEdge::First)),
        (true, containing(1, true), Ok(1)),
        (true, containing(1, false), Ok(2)),
        (true, containing(2, false), Err(BoundaryEdge::Last)),
        (false, containing(1, false), Ok(1)),
        (false, containing(1, true), Ok(0)),
        (false, containing(0, true), Err(BoundaryEdge::First)),
        (true, DiffAnchor::Fallback(Some(0)), Ok(0)),
        (true, DiffAnchor::Fallback(Some(2)), Ok(2)),
        (true, DiffAnchor::Fallback(None), Err(BoundaryEdge::Last)),
        (false, DiffAnchor::Fallback(Some(0)), Ok(0)),
        (false, DiffAnchor::Fallback(None), Err(BoundaryEdge::First)),
    ];
    for (forward, anchor, expected) in cases {
        assert_eq!(resolve_diff_target_pos(3, forward, anchor), expected);
    }
    // Single diff hunk: it is both the first and the last boundary.
    let single_cases = [
        (true, DiffAnchor::Current(0), Err(BoundaryEdge::Last)),
        (false, DiffAnchor::Current(0), Err(BoundaryEdge::First)),
        (true, containing(0, true), Ok(0)),
        (true, containing(0, false), Err(BoundaryEdge::Last)),
        (false, containing(0, true), Err(BoundaryEdge::First)),
        (false, containing(0, false), Ok(0)),
        (true, DiffAnchor::Fallback(Some(0)), Ok(0)),
        (false, DiffAnchor::Fallback(Some(0)), Ok(0)),
        (true, DiffAnchor::Fallback(None), Err(BoundaryEdge::Last)),
        (false, DiffAnchor::Fallback(None), Err(BoundaryEdge::First)),
    ];
    for (forward, anchor, expected) in single_cases {
        assert_eq!(resolve_diff_target_pos(1, forward, anchor), expected);
    }
}
