//! Offline compiler for optional `momoji_zhuyin.bin` (`MMZY` v1).

pub mod corpus;
pub mod mmzy_writer;
pub mod pinyin;
pub mod tables;
pub mod unihan;

use corpus::build_corpus;
use mmzy_writer::{build_mmzy_v1_bytes, write_mmzy_v1_atomic};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use unihan::{build_syllable_buckets, ensure_unihan_zip};

const DEFAULT_MOZC_DIR: &str = "target/asset-cache/mozc";
const DEFAULT_OUT_PATH: &str = "target/momoji-assets/lexicon/momoji_zhuyin.bin";
const DEFAULT_CACHE_DIR: &str = "target/asset-cache";

pub fn run_cli(args: &[String]) {
    let mut unihan_zip: Option<PathBuf> = None;
    let mut mozc_dir = PathBuf::from(DEFAULT_MOZC_DIR);
    let mut lexicon_path: Option<PathBuf> = None;
    let mut out_path = PathBuf::from(DEFAULT_OUT_PATH);
    let mut cache_dir = PathBuf::from(DEFAULT_CACHE_DIR);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_usage();
                return;
            }
            "--unihan" => {
                unihan_zip = Some(take_arg(args, i, "--unihan"));
                i += 2;
            }
            "--mozc-dir" => {
                mozc_dir = take_arg(args, i, "--mozc-dir");
                i += 2;
            }
            "--lexicon" => {
                lexicon_path = Some(take_arg(args, i, "--lexicon"));
                i += 2;
            }
            "--out" => {
                out_path = take_arg(args, i, "--out");
                i += 2;
            }
            "--cache-dir" => {
                cache_dir = take_arg(args, i, "--cache-dir");
                i += 2;
            }
            other => {
                eprintln!("[zhuyin-compiler] unknown argument: {other}");
                print_usage();
                std::process::exit(1);
            }
        }
    }

    if let Err(err) = compile_and_write(
        unihan_zip.as_deref(),
        &mozc_dir,
        lexicon_path.as_deref(),
        &out_path,
        &cache_dir,
    ) {
        eprintln!("[zhuyin-compiler] failed: {err}");
        std::process::exit(1);
    }
}

fn take_arg(args: &[String], idx: usize, flag: &str) -> PathBuf {
    let Some(val) = args.get(idx + 1) else {
        eprintln!("[zhuyin-compiler] missing value for {flag}");
        print_usage();
        std::process::exit(1);
    };
    PathBuf::from(val)
}

fn compile_and_write(
    unihan_zip: Option<&Path>,
    mozc_dir: &Path,
    lexicon_path: Option<&Path>,
    out_path: &Path,
    cache_dir: &Path,
) -> io::Result<()> {
    let zip_path = ensure_unihan_zip(cache_dir, unihan_zip)?;
    let (skeletons, corpus_stats) = build_corpus(mozc_dir, lexicon_path)?;

    let mut needed_kanji = HashSet::new();
    for skel in &skeletons {
        for ch in skel.skeleton.chars() {
            needed_kanji.insert(ch);
        }
    }

    let (buckets, unihan_stats) = build_syllable_buckets(&zip_path, &needed_kanji)?;
    let bytes = build_mmzy_v1_bytes(&buckets, &skeletons)?;
    write_mmzy_v1_atomic(out_path, &bytes)?;

    let size = bytes.len();
    println!(
        "[zhuyin-compiler] unihan: buckets={} kanji_entries={} covered_kanji={} missing_kanji={}",
        unihan_stats.bucket_count,
        unihan_stats.bucket_kanji_entries,
        unihan_stats.covered_kanji,
        unihan_stats.missing_kanji
    );
    println!(
        "[zhuyin-compiler] corpus: mozc_kept={} lex_seen={} lex_fused={} lex_only={} skeletons={} entries={}",
        corpus_stats.mozc_entries_kept,
        corpus_stats.lexicon_entries_seen,
        corpus_stats.lexicon_fused_hits,
        corpus_stats.lexicon_only_added,
        corpus_stats.skeleton_count,
        corpus_stats.entry_count
    );
    println!(
        "[zhuyin-compiler] wrote {} ({size} bytes, {:.1} KiB, {:.2} MiB)",
        out_path.display(),
        size as f64 / 1024.0,
        size as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

fn print_usage() {
    eprintln!("Usage:");
    eprintln!(
        "  cargo run -p xtask -- compile-zhuyin [--unihan <zip>] [--mozc-dir <dir>] [--lexicon <path>] [--out <path>] [--cache-dir <dir>]"
    );
    eprintln!("  Default --mozc-dir:  {DEFAULT_MOZC_DIR}");
    eprintln!("  Default --out:       {DEFAULT_OUT_PATH}");
    eprintln!("  Default --cache-dir: {DEFAULT_CACHE_DIR}");
}

#[cfg(test)]
mod tests {
    use super::corpus::build_corpus;
    use super::mmzy_writer::{build_mmzy_v1_bytes, write_mmzy_v1_atomic};
    use super::pinyin::pinyin_to_zhuyin;
    use super::tables::{SHINJITAI_TO_KYUJITAI, TAIWAN_MANDARIN_OVERRIDES};
    use super::unihan::build_syllable_buckets;
    use crate::lexicon_compiler::mmlx_writer::{
        build_mmlx_v2_bytes, write_mmlx_v2_atomic, CompiledEntry,
    };
    use momoji::lexicon::zhuyin::{
        format_zhuyin, parse_zhuyin_str, ZhuyinStore, ZhuyinSyllable, ZHUYIN_FLAG_HAS_OKURIGANA,
        ZHUYIN_FLAG_IN_LEXICON,
    };
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("momoji_zhuyin_compiler_{tag}_{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut cd = Vec::new();
        for &(name, data) in entries {
            let local_off = buf.len() as u32;
            let len = data.len() as u32;
            let name_len = name.len() as u16;
            buf.extend_from_slice(b"PK\x03\x04");
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&name_len.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(name.as_bytes());
            buf.extend_from_slice(data);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&len.to_le_bytes());
            cd.extend_from_slice(&len.to_le_bytes());
            cd.extend_from_slice(&name_len.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name.as_bytes());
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
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf
    }

    #[test]
    fn pinyin_conversion_covers_mandarin_spelling_and_tone_rules() {
        let cases = [
            ("zhī", "ㄓ"),
            ("chí", "ㄔˊ"),
            ("shǐ", "ㄕˇ"),
            ("rì", "ㄖˋ"),
            ("zi1", "ㄗ"),
            ("ci2", "ㄘˊ"),
            ("si3", "ㄙˇ"),
            ("jū", "ㄐㄩ"),
            ("qú", "ㄑㄩˊ"),
            ("xǔ", "ㄒㄩˇ"),
            ("ju4", "ㄐㄩˋ"),
            ("jue2", "ㄐㄩㄝˊ"),
            ("juan3", "ㄐㄩㄢˇ"),
            ("jun4", "ㄐㄩㄣˋ"),
            ("nü3", "ㄋㄩˇ"),
            ("nv3", "ㄋㄩˇ"),
            ("lü4", "ㄌㄩˋ"),
            ("lv4", "ㄌㄩˋ"),
            ("lüè", "ㄌㄩㄝˋ"),
            ("nue4", "ㄋㄩㄝˋ"),
            ("liú", "ㄌㄧㄡˊ"),
            ("cuì", "ㄘㄨㄟˋ"),
            ("chūn", "ㄔㄨㄣ"),
            ("dōng", "ㄉㄨㄥ"),
            ("xióng", "ㄒㄩㄥˊ"),
            ("bō", "ㄅㄛ"),
            ("pó", "ㄆㄛˊ"),
            ("mǒ", "ㄇㄛˇ"),
            ("fó", "ㄈㄛˊ"),
            ("yī", "ㄧ"),
            ("ya", "ㄧㄚ˙"),
            ("yě", "ㄧㄝˇ"),
            ("yào", "ㄧㄠˋ"),
            ("yǒu", "ㄧㄡˇ"),
            ("yán", "ㄧㄢˊ"),
            ("yīn", "ㄧㄣ"),
            ("yáng", "ㄧㄤˊ"),
            ("yīng", "ㄧㄥ"),
            ("yō", "ㄧㄛ"),
            ("yái", "ㄧㄞˊ"),
            ("wū", "ㄨ"),
            ("wā", "ㄨㄚ"),
            ("wǒ", "ㄨㄛˇ"),
            ("wài", "ㄨㄞˋ"),
            ("wéi", "ㄨㄟˊ"),
            ("wán", "ㄨㄢˊ"),
            ("wén", "ㄨㄣˊ"),
            ("wáng", "ㄨㄤˊ"),
            ("wēng", "ㄨㄥ"),
            ("yú", "ㄩˊ"),
            ("yuè", "ㄩㄝˋ"),
            ("yuán", "ㄩㄢˊ"),
            ("yún", "ㄩㄣˊ"),
            ("ěr", "ㄦˇ"),
            ("ế", "ㄝˊ"),
            ("ề", "ㄝˋ"),
            ("CUÌ", "ㄘㄨㄟˋ"),
            ("de", "ㄉㄜ˙"),
        ];
        for (input, expected) in cases {
            let (base, tone) = pinyin_to_zhuyin(input).unwrap_or_else(|| panic!("failed: {input}"));
            assert_eq!(format_zhuyin(base, tone), expected, "input={input}");
        }
        assert_eq!(pinyin_to_zhuyin(""), None);
        assert_eq!(pinyin_to_zhuyin("123"), None);
        assert_eq!(pinyin_to_zhuyin("mā4"), None);
        assert_eq!(pinyin_to_zhuyin("ń"), None);
        assert_eq!(pinyin_to_zhuyin("ḿ"), None);
        assert_eq!(pinyin_to_zhuyin("fi"), None);
    }

    #[test]
    fn static_tables_are_unique_and_valid_zhuyin() {
        let mut seen_shin = HashSet::new();
        for &(shin, kyus) in SHINJITAI_TO_KYUJITAI {
            assert!(seen_shin.insert(shin), "duplicate shinjitai key: {shin}");
            assert!(!kyus.is_empty(), "empty kyujitai list for {shin}");
            for &kyu in kyus {
                assert_ne!(shin, kyu, "identity mapping in table: {shin}");
            }
        }
        for required in ['鉄', '払', '蔵', '桜', '駅', '辺', '沢', '広', '転', '働'] {
            assert!(
                seen_shin.contains(&required),
                "missing required shinjitai key: {required}"
            );
        }

        let mut seen_ov = HashSet::new();
        for &(ch, readings) in TAIWAN_MANDARIN_OVERRIDES {
            assert!(seen_ov.insert(ch), "duplicate override key: {ch}");
            assert!(!readings.is_empty(), "empty override readings for {ch}");
            for &zh in readings {
                assert!(
                    parse_zhuyin_str(zh).is_some(),
                    "invalid Zhuyin '{zh}' for '{ch}'"
                );
            }
        }
    }

    #[test]
    fn unihan_corpus_fusion_and_mmzy_round_trip() {
        let dir = make_temp_dir("roundtrip");
        let mozc_dir = dir.join("mozc");
        fs::create_dir_all(&mozc_dir).unwrap();

        let id_def = "\
1 名詞,一般,*,*,*,*,*
2 名詞,固有名詞,人名,*,*,*,*
3 動詞,自立,*,*,五段・ラ行,基本形,*
4 動詞,自立,*,*,五段・ラ行,連用形,*
5 動詞,非自立,*,*,一段,基本形,*
6 副詞,一般,*,*,*,*,*
";
        fs::write(mozc_dir.join("id.def"), id_def).unwrap();
        let dict0 = "\
ぜいじゃく\t1\t1\t4200\t脆弱
たなか\t2\t2\t2000\t田中
ゆれる\t3\t3\t3000\t揺れる
ゆれ\t4\t4\t2000\t揺れ
いる\t5\t5\t1000\t居る
てつなべ\t1\t1\t5000\t鉄鍋
てつびん\t1\t1\t9000\t鉄瓶
どうぞ\t6\t6\t1000\t何卒
おちゃ\t1\t1\t3500\tお茶
";
        fs::write(mozc_dir.join("dictionary00.txt"), dict0).unwrap();
        for idx in 1..10 {
            fs::write(mozc_dir.join(format!("dictionary{idx:02}.txt")), "").unwrap();
        }

        let mmlx_entries = [
            CompiledEntry {
                headword: "脆弱".to_string(),
                reading: "ぜいじゃく".to_string(),
                brief_note: "もろい".to_string(),
                definition: "もろく弱いこと。".to_string(),
            },
            CompiledEntry {
                headword: "働".to_string(),
                reading: "はたらく".to_string(),
                brief_note: "労働".to_string(),
                definition: "仕事をする。".to_string(),
            },
        ];
        let mmlx_bytes = build_mmlx_v2_bytes(&mmlx_entries, &[], &[]).unwrap();
        let lex_path = dir.join("momoji_lexicon.bin");
        write_mmlx_v2_atomic(&lex_path, &mmlx_bytes).unwrap();

        let (skeletons, cstats) = build_corpus(&mozc_dir, Some(&lex_path)).unwrap();
        assert_eq!(cstats.lexicon_only_added, 1);
        assert!(skeletons.iter().any(|s| s.skeleton == "脆弱"));
        assert!(skeletons.iter().any(|s| s.skeleton == "揺"));
        assert!(skeletons.iter().any(|s| s.skeleton == "鉄鍋"));
        assert!(skeletons.iter().any(|s| s.skeleton == "茶"));
        assert!(skeletons.iter().any(|s| s.skeleton == "働"));
        assert!(!skeletons.iter().any(|s| s.skeleton == "田中"));
        assert!(!skeletons.iter().any(|s| s.skeleton == "鉄瓶"));
        assert!(!skeletons.iter().any(|s| s.skeleton == "居"));

        let yao_entry = skeletons
            .iter()
            .find(|s| s.skeleton == "揺")
            .unwrap()
            .entries
            .iter()
            .find(|e| e.surface == "揺れる")
            .unwrap();
        assert_eq!(
            yao_entry.flags & ZHUYIN_FLAG_HAS_OKURIGANA,
            ZHUYIN_FLAG_HAS_OKURIGANA
        );

        let weak_entry = skeletons
            .iter()
            .find(|s| s.skeleton == "脆弱")
            .unwrap()
            .entries
            .iter()
            .find(|e| e.surface == "脆弱")
            .unwrap();
        assert_eq!(
            weak_entry.flags & ZHUYIN_FLAG_IN_LEXICON,
            ZHUYIN_FLAG_IN_LEXICON
        );
        assert!(weak_entry.rank < 4200);

        let readings = "\
U+4F55\tkMandarin\thé
U+6416\tkMandarin\tyáo
U+934B\tkMandarin\tguō
U+9435\tkMandarin\ttiě
U+52D5\tkMandarin\tdòng
U+8336\tkHanyuPinyin\t53220.010:chá,tú,zhà
U+5352\tkXHC1983\t1481.030:zú 0186.010:cù
";
        let variants = "\
U+63FA\tkTraditionalVariant\tU+6416
U+934B\tkSimplifiedVariant\tU+9505
U+67D0\tkSemanticVariant\tU+6416<kMatthews
";
        let zip_bytes = build_stored_zip(&[
            ("Unihan_Readings.txt", readings.as_bytes()),
            ("Unihan_Variants.txt", variants.as_bytes()),
        ]);
        let zip_path = dir.join("Unihan.zip");
        fs::write(&zip_path, zip_bytes).unwrap();

        let mut needed = HashSet::new();
        for skel in &skeletons {
            for ch in skel.skeleton.chars() {
                needed.insert(ch);
            }
        }
        let (buckets, ustats) = build_syllable_buckets(&zip_path, &needed).unwrap();
        assert_eq!(ustats.missing_kanji, 0);

        let mmzy_bytes = build_mmzy_v1_bytes(&buckets, &skeletons).unwrap();
        let mmzy_path = dir.join("momoji_zhuyin.bin");
        write_mmzy_v1_atomic(&mmzy_path, &mmzy_bytes).unwrap();

        let store = ZhuyinStore::open(&mmzy_path).unwrap();
        let cui4 = parse_zhuyin_str("ㄘㄨㄟˋ").unwrap();
        let ruo4 = parse_zhuyin_str("ㄖㄨㄛˋ").unwrap();
        let hits = store.search(
            &[
                ZhuyinSyllable::new(cui4.0, 4),
                ZhuyinSyllable::new(ruo4.0, 4),
            ],
            5,
        );
        assert_eq!(hits[0].surface, "脆弱");
        assert!(hits[0].in_lexicon);

        let tie3 = parse_zhuyin_str("ㄊㄧㄝˇ").unwrap();
        let guo1 = parse_zhuyin_str("ㄍㄨㄛ").unwrap();
        let pot = store.search(
            &[
                ZhuyinSyllable::new(tie3.0, 3),
                ZhuyinSyllable::new(guo1.0, 1),
            ],
            5,
        );
        assert_eq!(pot[0].surface, "鉄鍋");

        let yao2 = parse_zhuyin_str("ㄧㄠˊ").unwrap();
        let sway = store.search(&[ZhuyinSyllable::new(yao2.0, 2)], 5);
        assert_eq!(sway[0].surface, "揺れる");
        assert!(sway[0].has_okurigana);

        let dong4 = parse_zhuyin_str("ㄉㄨㄥˋ").unwrap();
        let work = store.search(&[ZhuyinSyllable::new(dong4.0, 4)], 5);
        assert_eq!(work[0].surface, "働");
        assert!(work[0].in_lexicon);

        let _ = fs::remove_dir_all(&dir);
    }
}
