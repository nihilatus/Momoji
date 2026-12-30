mod ime_eval;
mod lexicon_compiler;
mod sim;
mod verify;
mod zhuyin_compiler;

use momoji::assets::{
    AssetId, FONTS_SUBDIR, IME_SUBDIR, MOZC_CONN_MAGIC, MOZC_DICT_MAGIC, MOZC_DICT_VERSION,
};
use momoji::ime::user_dict::{MOZC_USER_DICT_MAX_POS_ID, MOZC_USER_DICT_POS_CHECKS};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const FONTS_COMMIT: &str = "1179807583d55291a13604e30b6affd988d08bb4";
const FONT_SPECS: &[(&str, &str, &str)] = &[
    (
        AssetId::FontMincho.spec().file_name,
        "ofl/notoserifjp/NotoSerifJP%5Bwght%5D.ttf",
        "2fd527ba12b6a44ec30d796d633360da0aeba6c5d4af1304ce12bb4dc15a7dfc",
    ),
    (
        AssetId::FontGothic.spec().file_name,
        "ofl/notosansjp/NotoSansJP%5Bwght%5D.ttf",
        "c2f3b4d463500a2ddcd3849cded1fceeb9fd6d1c32e6cbecd568453ba50fc68f",
    ),
    (
        AssetId::FontKyokasho.spec().file_name,
        "ofl/kleeone/KleeOne-Regular.ttf",
        "bf4063f030cc2ae6adf0a11424a1888e5c0eb4438f1f6d02f52294af868e9b3a",
    ),
];

const MOZC_COMMIT: &str = "2b9916deb8204f121a91e6ddad7bf88f0567d706";
const MOZC_FILES: &[(&str, &str)] = &[
    (
        "id.def",
        "07a05a268c3783b7e02b36e4aa591555a2dd19a1f3c93891576740761c154f2d",
    ),
    (
        "connection_single_column.txt",
        "07aa59453223ecbff74739b5219da7bfdc6a3691a6f8a13a56fc2d4d509432c5",
    ),
    (
        "dictionary00.txt",
        "039b20a4b438ab7093b5ac4cef156dac0b14b1a9085eaa8e2f1fb22be7c25e69",
    ),
    (
        "dictionary01.txt",
        "520eff6061e4c5e353c9be3e5c1a15045073cf9f0a923dddac49a9ad326c1271",
    ),
    (
        "dictionary02.txt",
        "179724de6225d211ccaff4b9cffc77bb3c0efdb741b8048d732cc21f5732c2f1",
    ),
    (
        "dictionary03.txt",
        "ce17e3b0bcc99e93f62bfffce2a90b949cbddd1888ae39f8eed5ce1e39db8886",
    ),
    (
        "dictionary04.txt",
        "344ffdeb3e47da57bd61f205d44c7e603a3133c650efbe6fb2ebf1ba1d2cb85e",
    ),
    (
        "dictionary05.txt",
        "9b19fc5846dd7cb99ce8c042b4323221c612fe7a4ad74dae76d8709b3f3a188f",
    ),
    (
        "dictionary06.txt",
        "81fdbd1c2c43be71c9fb29008be4816f2b67077a19c3ce9360c6f7a9b0de983b",
    ),
    (
        "dictionary07.txt",
        "22313f1e26bf6c79ae01e1097f64a610014025e3ae3de3ff9f0687084ec7f835",
    ),
    (
        "dictionary08.txt",
        "65bb3f78f21dbe07597dbf484cdbf36a3d8a287c7eb02e32bdbb0523679d21bb",
    ),
    (
        "dictionary09.txt",
        "4de999526072040953294b2b326db4a0064a2e896213246f6eb0969caf7cf5ce",
    ),
];

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");

    if cmd == "sim" {
        sim::run_cli(&args[1..]);
        return;
    }

    if cmd == "verify" {
        verify::run_cli(&args[1..]);
        return;
    }

    if cmd == "ime-eval" {
        ime_eval::run_cli(&args[1..]);
        return;
    }

    if cmd == "compile-lexicon" {
        lexicon_compiler::run_cli(&args[1..]);
        return;
    }

    if cmd == "compile-zhuyin" {
        zhuyin_compiler::run_cli(&args[1..]);
        return;
    }

    let mut out_dir = PathBuf::from("target/momoji-assets");
    let mut cache_dir = PathBuf::from("target/asset-cache");

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out-dir" if i + 1 < args.len() => {
                out_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--cache-dir" if i + 1 < args.len() => {
                cache_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            _ => i += 1,
        }
    }

    match cmd {
        "prepare-assets" => {
            prepare_fonts(&out_dir.join(FONTS_SUBDIR)).expect("failed preparing fonts");
            compile_mozc_dictionary(&out_dir.join(IME_SUBDIR), &cache_dir.join("mozc"))
                .expect("failed compiling Mozc dictionary");
            println!("[xtask] Assets ready in {}", out_dir.display());
        }
        "prepare-fonts" => {
            prepare_fonts(&out_dir.join(FONTS_SUBDIR)).expect("failed preparing fonts");
        }
        "compile-mozc" => {
            compile_mozc_dictionary(&out_dir.join(IME_SUBDIR), &cache_dir.join("mozc"))
                .expect("failed compiling Mozc dictionary");
        }
        _ => {
            eprintln!("Usage:");
            eprintln!(
                "  cargo run -p xtask -- prepare-assets [--out-dir <dir>] [--cache-dir <dir>]"
            );
            eprintln!("  cargo run -p xtask -- prepare-fonts  [--out-dir <dir>]");
            eprintln!(
                "  cargo run -p xtask -- compile-mozc   [--out-dir <dir>] [--cache-dir <dir>]"
            );
            eprintln!(
                "  cargo run -p xtask -- compile-lexicon --meikyo <zip> --thesaurus <zip> --out <path>"
            );
            eprintln!(
                "  cargo run -p xtask -- compile-zhuyin [--unihan <zip>] [--mozc-dir <dir>] [--lexicon <bin>] [--out <path>]"
            );
            eprintln!("  cargo xtask sim [options]            (pass --help for simulator options)");
            eprintln!(
                "  cargo xtask verify [--fast|--host|--ci]  (default: --fast; pass --help for details)"
            );
            eprintln!(
                "  cargo xtask ime-eval [options]       (pass --help for IME open-set eval options)"
            );
            std::process::exit(1);
        }
    }
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{:02x}", b);
    }
    Ok(out)
}

pub(crate) fn download_verified(
    url: &str,
    dest: &Path,
    expected_sha: &str,
    label: &str,
) -> std::io::Result<()> {
    if dest.exists() {
        if let Ok(actual) = sha256_hex(dest) {
            if actual.eq_ignore_ascii_case(expected_sha) {
                return Ok(());
            }
        }
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("tmp");
    println!("[xtask] Downloading {}...", label);
    let status = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "--retry-delay", "2", "-o"])
        .arg(&tmp)
        .arg(url)
        .status()?;
    if !status.success() {
        let _ = fs::remove_file(&tmp);
        return Err(std::io::Error::other(format!(
            "curl failed for {} (exit {:?})",
            label,
            status.code()
        )));
    }
    let actual = sha256_hex(&tmp)?;
    if !actual.eq_ignore_ascii_case(expected_sha) {
        let _ = fs::remove_file(&tmp);
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                label, expected_sha, actual
            ),
        ));
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn prepare_fonts(fonts_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(fonts_dir)?;
    for &(file_name, rel_path, expected_sha) in FONT_SPECS {
        let url = format!(
            "https://raw.githubusercontent.com/google/fonts/{}/{}",
            FONTS_COMMIT, rel_path
        );
        let target = fonts_dir.join(file_name);
        download_verified(&url, &target, expected_sha, file_name)?;
    }
    println!("[xtask] Fonts verified in {}", fonts_dir.display());
    Ok(())
}

struct ReadingBucket {
    yomi_bytes: Vec<u8>,
    tokens: Vec<TokenEntry>,
}

#[derive(Clone, Copy)]
struct TokenEntry {
    surface_ref: i32,
    lid: u16,
    rid: u16,
    cost: i16,
}

impl ReadingBucket {
    fn new(yomi: &str) -> Self {
        Self {
            yomi_bytes: yomi.as_bytes().to_vec(),
            tokens: Vec::with_capacity(4),
        }
    }

    fn add_or_update(&mut self, surface_ref: i32, lid: u16, rid: u16, cost: i16) {
        for existing in &mut self.tokens {
            if existing.surface_ref == surface_ref && existing.lid == lid && existing.rid == rid {
                if cost < existing.cost {
                    existing.cost = cost;
                }
                return;
            }
        }
        self.tokens.push(TokenEntry {
            surface_ref,
            lid,
            rid,
            cost,
        });
    }
}

fn compile_mozc_dictionary(ime_dir: &Path, cache_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(ime_dir)?;
    fs::create_dir_all(cache_dir)?;

    let dict_out = ime_dir.join(AssetId::MozcDict.spec().file_name);
    let conn_out = ime_dir.join(AssetId::MozcConn.spec().file_name);

    if dict_out.exists()
        && fs::metadata(&dict_out).map(|m| m.len()).unwrap_or(0) > 5_000_000
        && conn_out.exists()
        && fs::metadata(&conn_out).map(|m| m.len()).unwrap_or(0) > 1_000_000
    {
        println!("[xtask] Mozc binary dictionary and connection matrix already up-to-date.");
        return Ok(());
    }

    let fetch = |name: &str| -> std::io::Result<PathBuf> {
        let expected_sha = MOZC_FILES
            .iter()
            .find(|&&(n, _)| n == name)
            .map(|&(_, s)| s)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("unknown Mozc file {}", name),
                )
            })?;
        let url = format!(
            "https://raw.githubusercontent.com/google/mozc/{}/src/data/dictionary_oss/{}",
            MOZC_COMMIT, name
        );
        let dst = cache_dir.join(name);
        download_verified(&url, &dst, expected_sha, name)?;
        Ok(dst)
    };

    // 1. Parse id.def -> POS roles (0=CONTENT, 1=FUNCTIONAL, 2=PREFIX)
    let id_def_path = fetch("id.def")?;
    let mut role_map: HashMap<usize, u8> = HashMap::with_capacity(4096);
    let mut verified_user_dict_pos = [false; MOZC_USER_DICT_POS_CHECKS.len()];
    {
        let reader = BufReader::new(File::open(&id_def_path)?);
        for line in reader.lines() {
            let raw = line?;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let sep = trimmed.find([' ', '\t']);
            let Some(sp) = sep else { continue };
            let Ok(id) = trimmed[..sp].parse::<usize>() else {
                continue;
            };
            let desc = trimmed[sp + 1..].trim();
            if let Some((index, &(_, expected_prefix))) = MOZC_USER_DICT_POS_CHECKS
                .iter()
                .enumerate()
                .find(|(_, &(pos_id, _))| pos_id == id)
            {
                if !desc.starts_with(expected_prefix) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("Mozc POS ID {} is no longer {}", id, expected_prefix),
                    ));
                }
                verified_user_dict_pos[index] = true;
            }
            let role: u8 = if desc.starts_with("接頭詞,") {
                2
            } else if desc.starts_with("助詞,")
                || desc.starts_with("助動詞,")
                || desc.starts_with("記号,")
                || desc.contains(",接尾,")
                || desc.starts_with("動詞,非自立,")
                || desc.starts_with("形容詞,非自立,")
            {
                1
            } else {
                0
            };
            role_map.insert(id, role);
        }
        if verified_user_dict_pos.iter().any(|verified| !verified) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Mozc id.def is missing a POS ID used by the user dictionary",
            ));
        }
    }

    // 2. Parse connection_single_column.txt -> raw mmap-ready Int16 matrix (momoji_conn.bin)
    let conn_raw_path = fetch("connection_single_column.txt")?;
    let pos_count: usize;
    {
        let mut reader = BufReader::with_capacity(65536, File::open(&conn_raw_path)?);
        let mut first_line = String::new();
        reader.read_line(&mut first_line)?;
        pos_count = first_line.trim().parse::<usize>().map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("bad pos_count: {}", e),
            )
        })?;
        if pos_count <= MOZC_USER_DICT_MAX_POS_ID {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Mozc connection matrix is missing user dictionary POS IDs",
            ));
        }
        let total_cells = pos_count * pos_count;
        println!(
            "[xtask] Compiling mmap-ready Mozc connection matrix: {}x{} ({} transitions)",
            pos_count, pos_count, total_cells
        );

        let conn_tmp = ime_dir.join(format!("{}.tmp", AssetId::MozcConn.spec().file_name));
        {
            let mut out = BufWriter::with_capacity(131_072, File::create(&conn_tmp)?);
            out.write_all(MOZC_CONN_MAGIC)?;
            out.write_all(&(pos_count as u32).to_le_bytes())?;
            let mut line = String::new();
            for idx in 0..total_cells {
                line.clear();
                let n = reader.read_line(&mut line)?;
                if n == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        format!(
                            "unexpected EOF in connection matrix at {}/{}",
                            idx, total_cells
                        ),
                    ));
                }
                let val: i32 = line.trim().parse().map_err(|e| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("bad conn cost at {}: {}", idx, e),
                    )
                })?;
                let clamped = val.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                out.write_all(&clamped.to_le_bytes())?;
            }
            out.flush()?;
        }
        fs::rename(&conn_tmp, &conn_out)?;
    }

    let mut pos_roles = vec![0u8; pos_count];
    for (&id, &role) in &role_map {
        if id < pos_count {
            pos_roles[id] = role;
        }
    }

    // 3. Parse dictionary00..09.txt into grouped reading buckets
    let mut surface_offsets: HashMap<String, i32> = HashMap::with_capacity(524_288);
    let mut surface_pool: Vec<u8> = Vec::with_capacity(8 * 1024 * 1024);
    let mut buckets_map: HashMap<String, ReadingBucket> = HashMap::with_capacity(450_000);

    for idx in 0..10 {
        let dict_name = format!("dictionary{:02}.txt", idx);
        let path = fetch(&dict_name)?;
        let reader = BufReader::with_capacity(65536, File::open(&path)?);
        for line in reader.lines() {
            let line = line?;
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split('\t');
            let Some(yomi) = parts.next() else { continue };
            let Some(lid_s) = parts.next() else { continue };
            let Some(rid_s) = parts.next() else { continue };
            let Some(cost_s) = parts.next() else { continue };
            let Some(surface) = parts.next() else {
                continue;
            };

            if yomi.is_empty() || surface.is_empty() {
                continue;
            }
            let Ok(lid) = lid_s.parse::<usize>() else {
                continue;
            };
            let Ok(rid) = rid_s.parse::<usize>() else {
                continue;
            };
            let Ok(cost_i32) = cost_s.parse::<i32>() else {
                continue;
            };
            if lid >= pos_count || rid >= pos_count {
                continue;
            }

            let surface_ref = if surface == yomi {
                -1i32
            } else if let Some(&off) = surface_offsets.get(surface) {
                off
            } else {
                let bytes = surface.as_bytes();
                if bytes.len() > u16::MAX as usize {
                    -1i32
                } else {
                    let off = surface_pool.len() as i32;
                    surface_pool.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
                    surface_pool.extend_from_slice(bytes);
                    surface_offsets.insert(surface.to_string(), off);
                    off
                }
            };

            let cost = cost_i32.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            buckets_map
                .entry(yomi.to_string())
                .or_insert_with(|| ReadingBucket::new(yomi))
                .add_or_update(surface_ref, lid as u16, rid as u16, cost);
        }
    }

    let mut sorted_buckets: Vec<ReadingBucket> = buckets_map.into_values().collect();
    sorted_buckets.sort_by(|a, b| a.yomi_bytes.cmp(&b.yomi_bytes));

    let mut total_tokens: usize = 0;
    let mut yomi_blob_size: usize = 0;
    for b in &mut sorted_buckets {
        b.tokens.sort_by_key(|t| t.cost);
        total_tokens += b.tokens.len();
        yomi_blob_size += b.yomi_bytes.len();
    }

    let reading_count = sorted_buckets.len();
    let surface_blob_size = surface_pool.len();
    let aligned_pos_size = (pos_count + 3) & !3;

    println!(
        "[xtask] Writing Mozc binary dictionary: {} readings, {} tokens, yomi={}KB, surface={}KB",
        reading_count,
        total_tokens,
        yomi_blob_size / 1024,
        surface_blob_size / 1024
    );

    let dict_tmp = ime_dir.join(format!("{}.tmp", AssetId::MozcDict.spec().file_name));
    {
        let mut out = BufWriter::with_capacity(131_072, File::create(&dict_tmp)?);
        // 32-byte Header ("KDMD" v1)
        out.write_all(MOZC_DICT_MAGIC)?;
        out.write_all(&MOZC_DICT_VERSION.to_le_bytes())?;
        out.write_all(&(reading_count as u32).to_le_bytes())?;
        out.write_all(&(total_tokens as u32).to_le_bytes())?;
        out.write_all(&(pos_count as u32).to_le_bytes())?;
        out.write_all(&(yomi_blob_size as u32).to_le_bytes())?;
        out.write_all(&(surface_blob_size as u32).to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;

        // Section 1: posRoles (padded to 4-byte boundary)
        out.write_all(&pos_roles)?;
        for _ in pos_count..aligned_pos_size {
            out.write_all(&[0u8])?;
        }

        // Section 2: readingYomiOffsets ((readingCount + 1) * 4)
        let mut cur_yomi_off: u32 = 0;
        for b in &sorted_buckets {
            out.write_all(&cur_yomi_off.to_le_bytes())?;
            cur_yomi_off += b.yomi_bytes.len() as u32;
        }
        out.write_all(&cur_yomi_off.to_le_bytes())?;

        // Section 3: readingTokenOffsets ((readingCount + 1) * 4)
        let mut cur_tok_off: u32 = 0;
        for b in &sorted_buckets {
            out.write_all(&cur_tok_off.to_le_bytes())?;
            cur_tok_off += b.tokens.len() as u32;
        }
        out.write_all(&cur_tok_off.to_le_bytes())?;

        // Section 4: tokens (totalTokens * 12)
        for b in &sorted_buckets {
            for t in &b.tokens {
                out.write_all(&t.surface_ref.to_le_bytes())?;
                out.write_all(&t.lid.to_le_bytes())?;
                out.write_all(&t.rid.to_le_bytes())?;
                out.write_all(&t.cost.to_le_bytes())?;
                out.write_all(&0u16.to_le_bytes())?;
            }
        }

        // Section 5: yomiBlob
        for b in &sorted_buckets {
            out.write_all(&b.yomi_bytes)?;
        }

        // Section 6: surfaceBlob
        out.write_all(&surface_pool)?;
        out.flush()?;
    }
    fs::rename(&dict_tmp, &dict_out)?;
    println!(
        "[xtask] Compiled: dict={}KB, conn={}KB",
        fs::metadata(&dict_out)?.len() / 1024,
        fs::metadata(&conn_out)?.len() / 1024
    );
    Ok(())
}
