pub mod json;
pub mod meikyo;
pub mod mmlx_writer;
pub mod thesaurus;
pub mod zip_reader;

use meikyo::parse_meikyo_zip;
use mmlx_writer::{build_mmlx_v2_bytes, write_mmlx_v2_atomic};
use std::io;
use std::path::{Path, PathBuf};
use thesaurus::parse_thesaurus_zip;

const DEFAULT_OUT_PATH: &str = "target/momoji-assets/lexicon/momoji_lexicon.bin";

pub fn run_cli(args: &[String]) {
    let mut meikyo_zip: Option<PathBuf> = None;
    let mut thesaurus_zip: Option<PathBuf> = None;
    let mut out_path = PathBuf::from(DEFAULT_OUT_PATH);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return;
            }
            "--meikyo" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("[lexicon-compiler] missing value for --meikyo");
                    print_usage();
                    std::process::exit(1);
                };
                meikyo_zip = Some(PathBuf::from(val));
                i += 2;
            }
            "--thesaurus" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("[lexicon-compiler] missing value for --thesaurus");
                    print_usage();
                    std::process::exit(1);
                };
                thesaurus_zip = Some(PathBuf::from(val));
                i += 2;
            }
            "--out" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("[lexicon-compiler] missing value for --out");
                    print_usage();
                    std::process::exit(1);
                };
                out_path = PathBuf::from(val);
                i += 2;
            }
            other => {
                eprintln!("[lexicon-compiler] unknown argument: {other}");
                print_usage();
                std::process::exit(1);
            }
        }
    }

    if meikyo_zip.is_none() && thesaurus_zip.is_none() {
        eprintln!("[lexicon-compiler] specify at least one of --meikyo or --thesaurus");
        print_usage();
        std::process::exit(1);
    }

    if let Err(err) = compile_and_write(meikyo_zip.as_deref(), thesaurus_zip.as_deref(), &out_path)
    {
        eprintln!("[lexicon-compiler] failed: {err}");
        std::process::exit(1);
    }
}

fn compile_and_write(
    meikyo_zip: Option<&Path>,
    thesaurus_zip: Option<&Path>,
    out_path: &Path,
) -> io::Result<()> {
    let entries = if let Some(path) = meikyo_zip {
        let (parsed, stats) = parse_meikyo_zip(path)?;
        println!(
            "[lexicon-compiler] meikyo: entries={} empty_readings_normalized={} gaiji_mapped={} gaiji_fallback={} unknown_classes={}",
            stats.compiled_entries,
            stats.empty_readings_normalized,
            stats.gaiji_mapped,
            stats.gaiji_fallback,
            stats.unknown_classes.len()
        );
        if !stats.unknown_classes.is_empty() {
            let list: Vec<&str> = stats.unknown_classes.iter().map(String::as_str).collect();
            println!(
                "[lexicon-compiler] meikyo unknown classes: {}",
                list.join(", ")
            );
        }
        parsed
    } else {
        Vec::new()
    };

    let (groups, links) = if let Some(path) = thesaurus_zip {
        let (parsed_groups, parsed_links, stats) = parse_thesaurus_zip(path)?;
        println!(
            "[lexicon-compiler] thesaurus: raw_entries={} unique_groups={} total_members={} headword_links={} max_groups_per_word={} unknown_sections={}",
            stats.raw_entries,
            stats.unique_groups,
            stats.total_members,
            stats.headword_links,
            stats.max_groups_per_word,
            stats.unknown_sections.len()
        );
        if !stats.unknown_sections.is_empty() {
            let list: Vec<&str> = stats.unknown_sections.iter().map(String::as_str).collect();
            println!(
                "[lexicon-compiler] thesaurus unknown sections: {}",
                list.join(", ")
            );
        }
        (parsed_groups, parsed_links)
    } else {
        (Vec::new(), Vec::new())
    };

    let bytes = build_mmlx_v2_bytes(&entries, &groups, &links)?;
    write_mmlx_v2_atomic(out_path, &bytes)?;
    let size = bytes.len();
    println!(
        "[lexicon-compiler] wrote {} ({size} bytes, {:.1} KiB, {:.2} MiB)",
        out_path.display(),
        size as f64 / 1024.0,
        size as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

fn print_usage() {
    eprintln!("Usage:");
    eprintln!(
        "  cargo run -p xtask -- compile-lexicon [--meikyo <zip>] [--thesaurus <zip>] [--out <path>]"
    );
    eprintln!("  Default --out: {DEFAULT_OUT_PATH}");
}

#[cfg(test)]
mod tests {
    use super::json::{parse_json, JsonValue};
    use super::meikyo::{parse_meikyo_term_bank, MeikyoStats};
    use super::mmlx_writer::{build_mmlx_v2_bytes, write_mmlx_v2_atomic};
    use super::thesaurus::{parse_thesaurus_term_bank, ThesaurusBuilder};
    use super::zip_reader::ZipArchive;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use momoji::lexicon::{LexiconQuery, LexiconStore};
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct SyntheticZipEntry<'a> {
        name: &'a str,
        data: &'a [u8],
        deflate: bool,
        use_data_descriptor: bool,
    }

    fn build_synthetic_zip(entries: &[SyntheticZipEntry<'_>], comment: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut cd = Vec::new();
        for entry in entries {
            let local_off = buf.len() as u32;
            let (compressed, method) = if entry.deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(entry.data).unwrap();
                (enc.finish().unwrap(), 8u16)
            } else {
                (entry.data.to_vec(), 0u16)
            };
            let flags = if entry.use_data_descriptor {
                0x0008u16
            } else {
                0u16
            };
            let comp_len = compressed.len() as u32;
            let raw_len = entry.data.len() as u32;
            let (lh_comp, lh_raw) = if entry.use_data_descriptor {
                (0u32, 0u32)
            } else {
                (comp_len, raw_len)
            };

            buf.extend_from_slice(b"PK\x03\x04");
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&flags.to_le_bytes());
            buf.extend_from_slice(&method.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&lh_comp.to_le_bytes());
            buf.extend_from_slice(&lh_raw.to_le_bytes());
            buf.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(entry.name.as_bytes());
            buf.extend_from_slice(&compressed);
            if entry.use_data_descriptor {
                buf.extend_from_slice(b"PK\x07\x08");
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&comp_len.to_le_bytes());
                buf.extend_from_slice(&raw_len.to_le_bytes());
            }

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&flags.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&comp_len.to_le_bytes());
            cd.extend_from_slice(&raw_len.to_le_bytes());
            cd.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(entry.name.as_bytes());
        }

        let cd_off = buf.len() as u32;
        let cd_size = cd.len() as u32;
        buf.extend_from_slice(&cd);
        buf.extend_from_slice(b"PK\x05\x06");
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_off.to_le_bytes());
        buf.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        buf.extend_from_slice(comment);
        buf
    }

    #[test]
    fn zip_reader_handles_stored_deflate_descriptor_and_rejects_zip64() {
        let zip_bytes = build_synthetic_zip(
            &[
                SyntheticZipEntry {
                    name: "index.json",
                    data: br#"{"title":"t"}"#,
                    deflate: false,
                    use_data_descriptor: false,
                },
                SyntheticZipEntry {
                    name: "term_bank_10.json",
                    data: b"[10]",
                    deflate: false,
                    use_data_descriptor: false,
                },
                SyntheticZipEntry {
                    name: "sub/term_bank_2.json",
                    data: br#"["hello","hello","hello"]"#,
                    deflate: true,
                    use_data_descriptor: true,
                },
            ],
            b"trailing zip comment",
        );
        let archive = ZipArchive::from_bytes(zip_bytes).unwrap();
        assert_eq!(archive.entry_names().len(), 3);
        assert_eq!(
            archive.list_term_banks(),
            vec!["sub/term_bank_2.json", "term_bank_10.json"]
        );
        assert_eq!(archive.read_entry("term_bank_10.json").unwrap(), b"[10]");
        assert_eq!(
            archive.read_entry("sub/term_bank_2.json").unwrap(),
            br#"["hello","hello","hello"]"#
        );

        let mut zip64 = vec![0u8; 22];
        zip64[0..4].copy_from_slice(b"PK\x05\x06");
        zip64[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
        let err = ZipArchive::from_bytes(zip64).err().unwrap();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(ZipArchive::from_bytes(b"bad".to_vec()).is_err());
    }

    #[test]
    fn json_parser_supports_rfc8259_escapes_surrogates_and_duplicates() {
        let raw = " \t\r\n{\"a\":1,\"a\":2,\"b\":-3.5e2,\"c\":true,\"d\":false,\"e\":null,\"s\":\"\\u3042\\uD83D\\uDE00\\\"\\\\\\/\\b\\f\\n\\r\\t\",\"arr\":[0,42]}\n";
        let val = parse_json(raw).unwrap();
        assert_eq!(val.get("a").and_then(JsonValue::as_i64), Some(2));
        assert_eq!(val.as_object().unwrap().len(), 8);
        assert_eq!(val.get("b"), Some(&JsonValue::Float(-350.0)));
        assert_eq!(val.get("c"), Some(&JsonValue::Bool(true)));
        assert_eq!(val.get("d"), Some(&JsonValue::Bool(false)));
        assert_eq!(val.get("e"), Some(&JsonValue::Null));
        assert_eq!(
            val.get("s").and_then(JsonValue::as_str),
            Some("あ😀\"\\/\u{0008}\u{000C}\n\r\t")
        );
        assert_eq!(
            val.get("arr").and_then(JsonValue::as_array).unwrap().len(),
            2
        );
        assert!(parse_json(r#""\uD83D""#).is_err());
        assert!(parse_json("01").is_err());
        assert!(parse_json("{} trailing").is_err());
    }

    #[test]
    fn meikyo_parser_normalizes_gaiji_children_examples_and_duplicates() {
        let mut children = Vec::new();
        for i in 1..=14 {
            children.push(format!(
                r#"{{"tag":"div","data":{{"child-item":"1"}},"content":[{{"tag":"div","data":{{"class":"head"}},"content":"SKIP_CHILD_HEAD"}},{{"tag":"span","data":{{"class":"子見出し"}},"content":["⦿子{i}",{{"tag":"rt","content":"ルビ"}}]}},{{"tag":"div","data":{{"class":"body"}},"content":"HIDDEN_BODY_{i}"}}]}}"#
            ));
        }
        let bank = format!(
            r#"[
  ["テスト・ー","", "", "", 0, [{{"type":"structured-content","content":[
    {{"tag":"div","data":{{"class":"head"}},"content":"SKIP_HEAD"}},
    {{"tag":"div","data":{{"class":"level1"}},"content":[
      "［名］❶",
      {{"tag":"span","data":{{"class":"gaiji"}},"content":[{{"tag":"img","path":"gaiji/bs一.svg","data":{{"alt":"3分の2"}}}}]}},
      {{"tag":"img","path":"gaiji/ws一.svg","data":{{"alt":"3分の2"}}}},
      {{"tag":"img","path":"gaiji/triangle.svg"}},
      {{"tag":"img","path":"gaiji/注意.svg"}},
      {{"tag":"img","path":"gaiji/custom.svg","data":{{"alt":"★"}}}},
      {{"tag":"span","data":{{"class":"注意"}},"content":[{{"tag":"img","path":"gaiji/注意.svg"}},"注意"]}},
      "確認",
      {{"tag":"ruby","content":["漢字",{{"tag":"rt","content":"かんじ"}}]}},
      "のためのとてもとてもとてもとても長い説明文です。二文目。"
    ]}},
    {{"tag":"div","data":{{"class":"mystery"}},"content":"x"}},
    {{"tag":"details","content":[
      {{"tag":"summary","content":"例文１件"}},
      {{"tag":"div","data":{{"example":"1"}},"content":"テスト  の  例。"}}
    ]}},
    {{"tag":"div","data":{{"child-items":"1"}},"content":[{}]}}
  ]}}], 1, ""],
  ["Wi-Fi","", "", "", 0, [{{"type":"structured-content","content":"無線LAN。"}}], 2, ""],
  ["テスト・ー","", "", "", 0, [{{"type":"structured-content","content":"二件目。"}}], 3, ""]
]"#,
            children.join(",")
        );

        let mut entries = Vec::new();
        let mut stats = MeikyoStats::default();
        parse_meikyo_term_bank(&bank, &mut entries, &mut stats).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(stats.empty_readings_normalized, 2);
        assert_eq!(stats.gaiji_mapped, 5);
        assert_eq!(stats.gaiji_fallback, 1);
        assert!(stats.unknown_classes.contains("mystery"));

        let first = &entries[0];
        assert_eq!(first.reading, "てすと・ー");
        assert!(!first.definition.contains("SKIP_HEAD"));
        assert!(!first.definition.contains("かんじ"));
        assert!(!first.definition.contains("3分の2"));
        assert!(!first.definition.contains("HIDDEN_BODY_1"));
        assert!(!first.definition.contains("例文１件"));
        assert!(first
            .definition
            .contains("【一】〔一〕△［注意］★【注意】 確認漢字"));
        assert!(first.definition.contains("\n  例: テスト の 例。"));
        assert!(first.definition.contains(
            "子見出し: 子1／子2／子3／子4／子5／子6／子7／子8／子9／子10／子11／子12 ほか2件"
        ));
        assert!(first.brief_note.ends_with('…'));
        assert_eq!(first.brief_note.chars().count(), 36);
        assert_eq!(entries[1].reading, "");
        assert_eq!(entries[1].brief_note, "無線LAN");
        assert_eq!(entries[2].brief_note, "二件目");
    }

    #[test]
    fn thesaurus_parser_and_mmlx_v2_round_trip() {
        let thesaurus_json = r#"[
  ["体","からだ","","",0,[{"type":"structured-content","content":[
    {"tag":"div","data":{"name":"header"},"content":"体"},
    {"tag":"div","data":{"name":"共通する意味"},"content":[{"tag":"span","content":"共通する意味"},"人のからだ。"]},
    {"tag":"div","data":{"name":"使い方"},"content":{"tag":"ul","content":[
      {"tag":"li","content":[{"tag":"a","content":"体"},{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"},"\u00a0▽体が痛い"]},
      {"tag":"li","content":[{"tag":"a","content":"身体"},{"tag":"span","style":{"verticalAlign":"super"},"content":"(しんたい)"},"\u00a0▽身体を鍛える"]}
    ]}},
    {"tag":"div","data":{"name":"使い分け"},"content":[{"tag":"span","content":"使い分け"},{"tag":"ol","content":[
      {"tag":"li","content":["「体",{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"},"」は日常語。"]},
      {"tag":"li","content":["睨",{"tag":"span","style":{"verticalAlign":"super"},"content":"(にら)"},"む様子。"]}
    ]}]},
    {"tag":"div","data":{"name":"補足"},"content":[{"tag":"span","content":"補足"},"補足説明。"]},
    {"tag":"div","data":{"name":"反対語"},"content":[{"tag":"span","content":"反対語"},"心"]},
    {"tag":"div","data":{"name":"関連語"},"content":[{"tag":"span","content":"関連語"},{"tag":"ul","content":[
      {"tag":"li","content":"肉体\u00a0物質的なからだ"}
    ]}]},
    {"tag":"div","data":{"name":"類語対比表"},"content":{"tag":"table","content":[
      {"tag":"tr","content":[{"tag":"th","content":""},{"tag":"th","content":"痛い"},{"tag":"th","content":"欠ける"}]},
      {"tag":"tr","content":[{"tag":"td","content":["体",{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"}]},{"tag":"td","content":"○"},{"tag":"td","content":"－"}]},
      {"tag":"tr","content":[{"tag":"td","content":"身体"},{"tag":"td","content":"－"},{"tag":"td","content":"－"}]}
    ]}},
    {"tag":"div","data":{"name":"未知欄"},"content":"ignored"}
  ]}],1,""],
  ["身体","しんたい","","",0,[{"type":"structured-content","content":[
    {"tag":"div","data":{"name":"共通する意味"},"content":[{"tag":"span","content":"共通する意味"},"人のからだ。"]},
    {"tag":"div","data":{"name":"使い方"},"content":{"tag":"ul","content":[
      {"tag":"li","content":[{"tag":"a","content":"体"},{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"},"\u00a0▽体が痛い"]},
      {"tag":"li","content":[{"tag":"a","content":"身体"},{"tag":"span","style":{"verticalAlign":"super"},"content":"(しんたい)"},"\u00a0▽身体を鍛える"]}
    ]}},
    {"tag":"div","data":{"name":"使い分け"},"content":[{"tag":"span","content":"使い分け"},{"tag":"ol","content":[
      {"tag":"li","content":["「体",{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"},"」は日常語。"]},
      {"tag":"li","content":["睨",{"tag":"span","style":{"verticalAlign":"super"},"content":"(にら)"},"む様子。"]}
    ]}]},
    {"tag":"div","data":{"name":"補足"},"content":[{"tag":"span","content":"補足"},"補足説明。"]},
    {"tag":"div","data":{"name":"反対語"},"content":[{"tag":"span","content":"反対語"},"心"]},
    {"tag":"div","data":{"name":"関連語"},"content":[{"tag":"span","content":"関連語"},{"tag":"ul","content":[
      {"tag":"li","content":"肉体\u00a0物質的なからだ"}
    ]}]},
    {"tag":"div","data":{"name":"類語対比表"},"content":{"tag":"table","content":[
      {"tag":"tr","content":[{"tag":"th","content":""},{"tag":"th","content":"痛い"},{"tag":"th","content":"欠ける"}]},
      {"tag":"tr","content":[{"tag":"td","content":["体",{"tag":"span","style":{"verticalAlign":"super"},"content":"(からだ)"}]},{"tag":"td","content":"○"},{"tag":"td","content":"－"}]},
      {"tag":"tr","content":[{"tag":"td","content":"身体"},{"tag":"td","content":"－"},{"tag":"td","content":"－"}]}
    ]}}
  ]}],2,""],
  ["体","からだ","","",0,[{"type":"structured-content","content":[
    {"tag":"div","data":{"name":"意味"},"content":[{"tag":"span","content":"意味"},"物事の中心。"]}
  ]}],3,""]
]"#;

        let mut builder = ThesaurusBuilder::new();
        parse_thesaurus_term_bank(thesaurus_json, &mut builder).unwrap();
        let (groups, links, stats) = builder.finish();
        assert_eq!(stats.raw_entries, 3);
        assert_eq!(stats.unique_groups, 2);
        assert_eq!(stats.total_members, 2);
        assert_eq!(stats.max_groups_per_word, 2);
        assert!(stats.unknown_sections.contains("未知欄"));

        let g0 = &groups[0];
        assert_eq!(g0.label, "人のからだ。");
        assert_eq!(g0.members[0].surface, "体");
        assert_eq!(g0.members[0].reading, "からだ");
        assert_eq!(g0.members[0].usage, "▽体が痛い");
        assert!(g0.usage_notes.contains("1. 「体(からだ)」は日常語。"));
        assert!(g0.usage_notes.contains("2. 睨(にら)む様子。"));
        assert!(g0.usage_notes.contains("［補足］ 補足説明。"));
        assert!(g0.usage_notes.contains("［反対語］ 心"));
        assert!(g0.usage_notes.contains("［関連語］\n・肉体 物質的なからだ"));
        assert!(g0.usage_notes.contains("・痛い: 体(からだ)○"));
        assert!(!g0.usage_notes.contains("・痛い: 体(からだ)○ / 身体－"));
        assert!(g0.usage_notes.contains("・欠ける: 体(からだ)－ / 身体－"));

        let meikyo_json = r#"[
  ["体","からだ","","",0,[{"type":"structured-content","content":"［名］①人の胴。"}],1,""],
  ["体","からだ","","",0,[{"type":"structured-content","content":"［名］②姿かたち。"}],2,""]
]"#;
        let mut entries = Vec::new();
        let mut mstats = MeikyoStats::default();
        parse_meikyo_term_bank(meikyo_json, &mut entries, &mut mstats).unwrap();

        let bytes = build_mmlx_v2_bytes(&entries, &groups, &links).unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_path = std::env::temp_dir().join(format!("momoji_lexicon_v2_test_{nonce}.bin"));
        write_mmlx_v2_atomic(&tmp_path, &bytes).unwrap();
        let store = LexiconStore::open(&tmp_path).unwrap();
        let _ = std::fs::remove_file(&tmp_path);

        assert_eq!(store.entry_count(), 2);
        assert_eq!(store.synonym_group_count(), 2);
        let found = store.lookup_entries("体");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].brief_note, "人の胴");
        assert_eq!(found[1].brief_note, "姿かたち");
        assert_eq!(store.lookup_by_reading("からだ").len(), 2);
        assert_eq!(
            store.lookup_brief_note("からだ", "体").as_deref(),
            Some("人の胴")
        );
        assert_eq!(store.lookup_synonyms("体").len(), 2);
        assert_eq!(store.lookup_synonyms("身体").len(), 1);
    }
}
