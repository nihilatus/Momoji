use super::*;

#[test]
fn processes_named_matches_only_numeric_mtk_daemons() {
    let root = std::env::temp_dir().join(format!("momoji-mtk-procs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for (entry, comm) in [
        ("4101", "mtkbtd\n"),
        ("4102", "btservice\n"),
        ("4103", "nickel\n"),
        ("self", "mtkbtd\n"),
    ] {
        let dir = root.join(entry);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("comm"), comm).unwrap();
    }
    assert_eq!(processes_named(&root, &MTK_PROCESSES), vec![4101, 4102]);
    let _ = fs::remove_dir_all(&root);
}
