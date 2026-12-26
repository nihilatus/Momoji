use momoji_test_support::replay::{
    load_checkpoint_manifest, load_replay_steps, verify_directory_fat32_cross_os_hygiene, ReplayOp,
    VALID_PROVENANCES,
};
use momoji_test_support::replay_path;
use std::collections::{BTreeMap, HashSet};

const SCENARIO_FILES: &[(&str, &str)] = &[
    (
        "01_vertical_novel_typesetting",
        "01_vertical_novel_typesetting.jsonl",
    ),
    (
        "02_ime_two_stage_and_homophones",
        "02_ime_two_stage_and_homophones.jsonl",
    ),
    (
        "03_horizontal_and_typography",
        "03_horizontal_and_typography.jsonl",
    ),
    (
        "04_five_tab_menu_and_four_orientations",
        "04_five_tab_menu_and_four_orientations.jsonl",
    ),
    (
        "05_modals_recovery_and_pairing",
        "05_modals_recovery_and_pairing.jsonl",
    ),
    (
        "06_sleep_and_exit_screens",
        "06_sleep_and_exit_screens.jsonl",
    ),
    (
        "07_workspace_outline_split_diff",
        "07_workspace_outline_split_diff.jsonl",
    ),
    ("08_ruby_and_lexicon", "08_ruby_and_lexicon.jsonl"),
];

#[test]
fn replay_directory_satisfies_fat32_cross_os_hygiene() {
    let replay_root = replay_path("README.md")
        .parent()
        .expect("replay root")
        .to_path_buf();
    verify_directory_fat32_cross_os_hygiene(&replay_root);
}

#[test]
fn checkpoints_manifest_and_scenario_jsonl_streams_match_one_to_one() {
    let manifest = load_checkpoint_manifest("checkpoints.jsonl");
    assert_eq!(
        manifest.len(),
        43,
        "checkpoints.jsonl must contain exactly 43 runtime checkpoints"
    );

    let mut seen_manifest_ids = HashSet::new();
    let mut manifest_by_scenario: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for entry in &manifest {
        assert!(
            seen_manifest_ids.insert(entry.checkpoint_id.clone()),
            "duplicate checkpoint_id {:?}",
            entry.checkpoint_id
        );
        assert!(
            VALID_PROVENANCES.contains(&entry.provenance.as_str()),
            "invalid provenance {:?} for {:?}",
            entry.provenance,
            entry.checkpoint_id
        );
        assert!(
            !entry.source_ref.trim().is_empty(),
            "empty source_ref for {:?}",
            entry.checkpoint_id
        );
        manifest_by_scenario
            .entry(entry.scenario.clone())
            .or_default()
            .push((entry.frame_index, entry.checkpoint_id.clone()));
    }

    let expected_scenarios: HashSet<&str> = SCENARIO_FILES.iter().map(|&(id, _)| id).collect();
    assert_eq!(
        manifest_by_scenario.len(),
        expected_scenarios.len(),
        "manifest scenario count mismatch"
    );
    for scenario in manifest_by_scenario.keys() {
        assert!(
            expected_scenarios.contains(scenario.as_str()),
            "unexpected scenario {:?} in checkpoints.jsonl",
            scenario
        );
    }

    let mut seen_stream_ids = HashSet::new();
    for &(scenario_id, file_name) in SCENARIO_FILES {
        let steps = load_replay_steps(file_name);
        let mut prev_seq = None;
        let mut stream_checkpoints = Vec::new();
        for step in &steps {
            if let Some(prev) = prev_seq {
                assert!(
                    step.seq > prev,
                    "seq in {} must be strictly increasing ({} <= {})",
                    file_name,
                    step.seq,
                    prev
                );
            }
            prev_seq = Some(step.seq);

            if let ReplayOp::Checkpoint { id, .. } = &step.op {
                assert!(
                    seen_stream_ids.insert(id.clone()),
                    "duplicate checkpoint op id {:?} across JSONL streams",
                    id
                );
                let frame_index = stream_checkpoints.len() + 1;
                stream_checkpoints.push((frame_index, id.clone()));
            }
        }

        let manifest_for_scenario = manifest_by_scenario
            .get(scenario_id)
            .unwrap_or_else(|| panic!("missing manifest entries for {scenario_id:?}"));
        assert_eq!(
            &stream_checkpoints, manifest_for_scenario,
            "checkpoint mismatch between {file_name} and checkpoints.jsonl"
        );
    }

    assert_eq!(
        seen_stream_ids, seen_manifest_ids,
        "checkpoint IDs in scenario JSONL streams and checkpoints.jsonl must match 1-to-1"
    );
}

#[test]
fn scenario_02_seed_file_preserves_exact_tab_and_newline_bytes() {
    let steps = load_replay_steps("02_ime_two_stage_and_homophones.jsonl");
    let seed = steps.iter().find_map(|step| match &step.op {
        ReplayOp::SeedFile { rel_path, content } if rel_path == "dict/user_dict.tsv" => {
            Some(content.as_str())
        }
        _ => None,
    });
    assert_eq!(seed, Some("あおい\t葵\t人名\t主人公・姉\n"));
}

#[test]
fn app_replay_streams_have_strictly_increasing_seq_and_valid_schema() {
    for file_name in [
        "app_display_retry_and_recovery.jsonl",
        "app_bt_lifecycle_adoption.jsonl",
        "app_persistence_and_recovery.jsonl",
    ] {
        let steps = momoji_test_support::app_replay::load_app_replay_steps(file_name);
        let mut prev_seq = None;
        for step in &steps {
            if let Some(prev) = prev_seq {
                assert!(
                    step.seq > prev,
                    "seq in {file_name} must be strictly increasing ({} <= {prev})",
                    step.seq
                );
            }
            prev_seq = Some(step.seq);
        }
    }
}
