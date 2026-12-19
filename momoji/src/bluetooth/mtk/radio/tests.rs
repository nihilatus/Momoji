use super::*;

fn temp_root(test_name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "momoji-mtk-radio-{}-{}",
        test_name,
        std::process::id()
    ))
}

fn add_proc(root: &Path, entry: &str, comm: &str, stat: Option<&str>) {
    let dir = root.join(entry);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("comm"), comm).unwrap();
    if let Some(stat) = stat {
        fs::write(dir.join("stat"), stat).unwrap();
    }
}

#[test]
fn processes_named_matches_only_numeric_mtk_daemons() {
    let root = temp_root("numeric-daemons");
    let _ = fs::remove_dir_all(&root);
    for (entry, comm) in [
        ("4101", "mtkbtd\n"),
        ("4102", "btservice\n"),
        ("4103", "nickel\n"),
        ("self", "mtkbtd\n"),
    ] {
        add_proc(&root, entry, comm, None);
    }
    assert_eq!(processes_named(&root, &MTK_PROCESSES), vec![4101, 4102]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn processes_named_ignores_zombie_and_dead_processes() {
    let root = temp_root("process-states");
    let _ = fs::remove_dir_all(&root);
    add_proc(
        &root,
        "5101",
        "btservice\n",
        Some("5101 (btservice (worker)) Z 1 2 3\n"),
    );
    add_proc(&root, "5102", "mtkbtd\n", Some("5102 (mtkbtd) X 1 2 3\n"));
    add_proc(
        &root,
        "5103",
        "btservice\n",
        Some("5103 (bt service) helper) x 1 2 3\n"),
    );
    add_proc(
        &root,
        "5104",
        "btservice\n",
        Some("5104 (btservice) S 1 2 3\n"),
    );
    add_proc(&root, "5105", "mtkbtd\n", Some("5105 (mtkbtd) R 1 2 3\n"));
    add_proc(&root, "5106", "btservice\n", None);
    add_proc(&root, "5107", "nickel\n", Some("5107 (nickel) S 1 2 3\n"));

    assert_eq!(
        processes_named(&root, &MTK_PROCESSES),
        vec![5104, 5105, 5106]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn wmt_launcher_state_distinguishes_none_single_and_duplicate() {
    let root = temp_root("launcher-state");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    assert_eq!(wmt_launcher_state(&root), WmtLauncherState::None);

    add_proc(&root, "5201", "wmt_launcher\n", None);
    add_proc(
        &root,
        "5202",
        "wmt_launcher\n",
        Some("5202 (wmt_launcher) Z 1 2 3\n"),
    );
    add_proc(&root, "5203", "nickel\n", Some("5203 (nickel) S 1 2 3\n"));
    add_proc(&root, "self", "wmt_launcher\n", None);
    assert_eq!(wmt_launcher_state(&root), WmtLauncherState::Single(5201));

    add_proc(
        &root,
        "5204",
        "wmt_launcher\n",
        Some("5204 (wmt_launcher) S 1 2 3\n"),
    );
    add_proc(
        &root,
        "5205",
        "wmt_launcher\n",
        Some("5205 (wmt_launcher) R 1 2 3\n"),
    );
    assert_eq!(
        wmt_launcher_state(&root),
        WmtLauncherState::Duplicate(vec![5201, 5204, 5205])
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn enable_wmt_wifi_writes_zero_on_drop_only_when_enable_succeeded() {
    let root = temp_root("wifi-off-guard");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let path = root.join("wmtWifi");
    fs::write(&path, "").unwrap();
    let guard = enable_wmt_wifi(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "1\n");
    drop(guard);
    assert_eq!(fs::read_to_string(&path).unwrap(), "0\n");

    let missing_parent = root.join("missing").join("wmtWifi");
    let failed = enable_wmt_wifi(&missing_parent);
    assert!(failed.is_err());
    assert!(!missing_parent.exists());
    assert!(!root.join("missing").exists());
    let _ = fs::remove_dir_all(&root);
}
