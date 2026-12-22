#!/usr/bin/env python3
"""Build a zero-bias modern-kana Aozora Bunko open-set IME evaluation corpus.

Pure Python 3 stdlib only. Sources:
- 11 distinct modern-kana ("新字新仮名") adult NDC 913 fiction authors from
  the National Diet Library Aozora Furigana Corpus (`ndl-lab/huriganacorpus-aozora`),
  cross-referenced against the official Aozora Bunko catalog CSV (`収集率 >= 0.98`,
  `入力文字数 >= 10000`). Non-kanji tokens use surface text directly (eliminating
  Braille `は→わ` / `へ→え` artifacts); kanji tokens expand Braille `ー` into
  modern IME orthography and reject `漢数字` / fuzzy-alignment glitches.
- 1 distinct native Aozora full-ruby control author (`057901` 大下宇陀児
  「金魚は死んでいた」, `source=aozora_ruby`, native ruby coverage 96.6%).

Total default: 12 distinct adult authors x 50 sentences = 600 sentences
(with 200 stratified `audit_subset=1` sentences).
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import random
import re
import sys
import time
import urllib.error
import urllib.request
import zipfile
from dataclasses import dataclass
from pathlib import Path

CATALOG_URLS = (
    "https://www.aozora.gr.jp/index_pages/list_person_all_extended_utf8.zip",
    "https://raw.githubusercontent.com/aozorabunko/aozorabunko/master/index_pages/list_person_all_extended_utf8.zip",
)
GITHUB_CARDS_BASE = (
    "https://raw.githubusercontent.com/aozorabunko/aozorabunko/master/cards/"
)
NDL_METADATA_URL = (
    "https://raw.githubusercontent.com/ndl-lab/huriganacorpus-aozora/main/aozora_metadata.csv"
)
NDL_DATASET_URL = (
    "https://lab.ndl.go.jp/dataset/huriganacorpus/aozora_dataset.zip"
)

CONTROL_WORK_ID = "057901"

DIVIDER_RE = re.compile(r"^-{20,}\s*$")
NOTE_RE = re.compile(r"［＃[^］]*］")
ANY_RUBY_RE = re.compile(
    r"｜([^｜《》\n]+)《([^《》\n]+)》"
    r"|([\u4e00-\u9fff々ヶ〆]+|[ァ-ヶー・]+)《([^《》\n]+)》"
)
KATA_RUN_RE = re.compile(r"[ァ-ヶー]+")
KANJI_RE = re.compile(r"[\u4e00-\u9fff々ヶ〆]")
KANJI_CORE_RE = re.compile(r"[\u4e00-\u9fff]")

FORBIDDEN_PLAIN_CHARS = frozenset(
    "※ゐゑヰヱゝゞヽヾ〱〲〳〴〵〻《》｜［］=|\t"
)
ALLOWED_RUBY_READING_RE = re.compile(r"^[\u3041-\u3096\u30a1-\u30f6ーゔヴ]+$")
ARCHAIC_RUBY_CHARS = frozenset("ゐゑヰヱ")
ASCII_ALNUM_RE = re.compile(r"[A-Za-z0-9]")

SENTENCE_ENDINGS = frozenset("。！？")
MIN_SENTENCE_CHARS = 12
MAX_SENTENCE_CHARS = 65
MIN_KANJI_CHARS = 2
SKIP_LEADING_SENTENCES = 10
MIN_NDL_COVERAGE = 0.98
MIN_NDL_CHARS = 10_000
MIN_WORK_SENTENCES = 60

# Vowel row mapping for deterministic Braille `ー` -> modern IME hiragana expansion.
A_ROW = frozenset("あかがさざただなはばぱまやらわぁゃ")
I_ROW = frozenset("いきぎしじちぢにひびぴみりぃ")
U_ROW = frozenset("うくぐすずつづぬふぶぷむゆるゔぅゅ")
E_ROW = frozenset("えけげせぜてでねへべぺめれぇ")
O_ROW = frozenset("おこごそぞとどのほぼぽもよろをぉょ")

# Closed 現代仮名遣い kun-yomi exception set where Braille `o-row + ー` expands to `+ お`.
OO_EXCEPTIONS: tuple[tuple[str, str], ...] = (
    ("おー", "大"),
    ("おー", "多"),
    ("おー", "狼"),
    ("おー", "覆"),
    ("おー", "公"),
    ("おー", "凡"),
    ("おー", "仰"),
    ("おー", "蔽"),
    ("とー", "遠"),
    ("とー", "通"),
    ("とー", "十"),
    ("とー", "融"),
    ("どー", "通"),
    ("どー", "滞"),
    ("どー", "憤"),
    ("こー", "氷"),
    ("こー", "凍"),
    ("こー", "滞"),
    ("こー", "蟋"),
    ("ごー", "氷"),
    ("ごー", "凍"),
    ("ほー", "頬"),
    ("ほー", "頰"),
    ("ほー", "炎"),
    ("ほー", "酸"),
    ("のー", "炎"),
    ("よー", "催"),
)

# Guard against NDL fuzzy-alignment glitches in kanji readings.
# Note: legitimate words like 困難 (こんなん) or 案内 (あんない) contain `ん` followed by `な`/`に`,
# NOT `んん` or `っっ`.
NDL_GLITCH_RE = re.compile(r"(んん|っっ|ーー|^[っんー])")
NDL_ALLOWED_TAGS = frozenset({"漢字", "ひらがな", "カタカナ", "記号", "分かち書き"})


@dataclass(frozen=True)
class ParsedSentence:
    yomi: str
    surface: str
    spans: list[tuple[str, str]]
    flags: tuple[str, ...]


@dataclass
class AcceptedWork:
    work_id: str
    author: str
    title: str
    ndc: str
    source: str
    coverage: float
    artifact_sha256: str
    sentences: list[ParsedSentence]


def is_katakana_char(ch: str) -> bool:
    return "\u30a1" <= ch <= "\u30f6" or ch == "ヴ"


def katakana_to_hiragana(text: str) -> str:
    out: list[str] = []
    for ch in text:
        code = ord(ch)
        if 0x30A1 <= code <= 0x30F6:
            out.append(chr(code - 0x60))
        elif ch == "ヴ":
            out.append("ゔ")
        else:
            out.append(ch)
    return "".join(out)


def expand_braille_long_vowels(surface: str, reading: str) -> str | None:
    """Expand Braille `ー` inside a kanji token reading to modern IME hiragana.

    Returns None if `ー` appears without a valid preceding kana vowel row.
    """
    if "ー" not in reading:
        return reading
    out: list[str] = []
    for idx, ch in enumerate(reading):
        if ch != "ー":
            out.append(ch)
            continue
        if not out:
            return None
        prev = out[-1]
        if prev in A_ROW:
            out.append("あ")
        elif prev in I_ROW:
            out.append("い")
        elif prev in U_ROW:
            out.append("う")
        elif prev in E_ROW:
            out.append("え" if "姉" in surface else "い")
        elif prev in O_ROW:
            pair = prev + "ー"
            # Special case: おー can mean `王`/`応` (おう) even inside a compound containing `大`?
            # Apply exception when (pair, kanji) matches the closed 現代仮名遣い kun-yomi table.
            use_o = any(p == pair and k in surface for p, k in OO_EXCEPTIONS)
            if not use_o and pair in ("おー", "ごー") and idx == 1 and "お" == prev:
                use_o = False
            out.append("お" if use_o else "う")
        else:
            return None
    return "".join(out)


def strip_aozora_header_footer(raw_text: str) -> str:
    """Strip Aozora metadata header, editorial footer, and ［＃...］ notes."""
    text = raw_text.replace("\r\n", "\n").replace("\r", "\n")
    lines = text.split("\n")

    dividers: list[int] = []
    for idx, line in enumerate(lines[:40]):
        if DIVIDER_RE.match(line):
            dividers.append(idx)
            if len(dividers) == 2:
                break
    if len(dividers) == 2:
        lines = lines[dividers[1] + 1 :]

    body_lines: list[str] = []
    for line in lines:
        if line.startswith("底本："):
            break
        body_lines.append(line)

    body = "\n".join(body_lines)
    body = NOTE_RE.sub("", body)
    return body


def split_candidate_sentences(body: str) -> list[str]:
    """Split cleaned body into candidate sentences preserving closing 」."""
    sentences: list[str] = []
    for para in body.split("\n"):
        para = para.strip(" \t\u3000")
        if not para:
            continue
        start = 0
        i = 0
        n = len(para)
        while i < n:
            ch = para[i]
            if ch in SENTENCE_ENDINGS:
                end = i + 1
                if end < n and para[end] == "」" and "「" in para[start:end]:
                    end += 1
                seg = para[start:end].strip(" \t\u3000")
                if seg:
                    sentences.append(seg)
                start = end
                i = end
                continue
            i += 1
        tail = para[start:].strip(" \t\u3000")
        if tail:
            sentences.append(tail)
    return sentences


def count_work_ruby_coverage(body: str) -> tuple[int, int]:
    """Return (ruby_kanji, total_kanji) across the cleaned body text."""
    ruby_kanji = 0
    total_kanji = 0
    pos = 0
    for m in ANY_RUBY_RE.finditer(body):
        plain = body[pos : m.start()]
        total_kanji += len(KANJI_CORE_RE.findall(plain))
        base = m.group(1) if m.group(1) is not None else m.group(3)
        k_count = len(KANJI_CORE_RE.findall(base))
        total_kanji += k_count
        ruby_kanji += k_count
        pos = m.end()
    total_kanji += len(KANJI_CORE_RE.findall(body[pos:]))
    return ruby_kanji, total_kanji


def _emit_plain_segment(segment: str, spans: list[tuple[str, str]]) -> bool:
    """Validate and emit a non-ruby/non-kanji segment into atomic spans."""
    if not segment:
        return True
    if KANJI_RE.search(segment):
        return False
    if ASCII_ALNUM_RE.search(segment):
        return False
    for ch in segment:
        if ch in FORBIDDEN_PLAIN_CHARS:
            return False

    pos = 0
    for m in KATA_RUN_RE.finditer(segment):
        before = segment[pos : m.start()]
        for ch in before:
            spans.append((ch, ch))
        kata = m.group(0)
        if kata == "ー":
            spans.append(("ー", "ー"))
        else:
            spans.append((kata, katakana_to_hiragana(kata)))
        pos = m.end()
    for ch in segment[pos:]:
        spans.append((ch, ch))
    return True


def _finalize_sentence(
    spans: list[tuple[str, str]],
    flags: set[str],
) -> ParsedSentence | None:
    if not spans:
        return None
    surface = "".join(sf for sf, _ in spans)
    yomi = "".join(y for _, y in spans)

    if not (MIN_SENTENCE_CHARS <= len(surface) <= MAX_SENTENCE_CHARS):
        return None
    if len(KANJI_CORE_RE.findall(surface)) < MIN_KANJI_CHARS:
        return None
    if any(ch in surface or ch in yomi for ch in ("\t", "\n", "\r", "=", "|")):
        return None
    if surface.count("「") != surface.count("」"):
        return None
    if surface.count("『") != surface.count("』"):
        return None

    if "「" in surface:
        flags.add("dialogue")

    return ParsedSentence(
        yomi=yomi,
        surface=surface,
        spans=spans,
        flags=tuple(sorted(flags)),
    )


def parse_sentence(raw_sentence: str) -> ParsedSentence | None:
    """Parse one native Aozora ruby sentence into validated atomic spans."""
    s = raw_sentence.strip(" \t\u3000")
    if not s:
        return None
    spans: list[tuple[str, str]] = []
    flags: set[str] = set()
    pos = 0

    for m in ANY_RUBY_RE.finditer(s):
        plain = s[pos : m.start()]
        if not _emit_plain_segment(plain, spans):
            return None

        if m.group(1) is not None:
            base = m.group(1)
            reading = m.group(2)
        else:
            base = m.group(3)
            reading = m.group(4)

        if not base or not reading:
            return None
        if any(ch in FORBIDDEN_PLAIN_CHARS for ch in base):
            return None
        if ASCII_ALNUM_RE.search(base):
            return None
        if any(ch in ARCHAIC_RUBY_CHARS for ch in reading):
            return None
        if not ALLOWED_RUBY_READING_RE.match(reading):
            return None

        has_kata = any(is_katakana_char(ch) for ch in reading)
        if has_kata:
            flags.add("katakana_ruby")
            yomi_reading = katakana_to_hiragana(reading)
        else:
            yomi_reading = reading

        if has_kata and KANJI_CORE_RE.search(base):
            flags.add("possible_ateji")
        elif len(base) <= 2 and KANJI_CORE_RE.search(base) and len(yomi_reading) >= 6:
            flags.add("possible_ateji")

        spans.append((base, yomi_reading))
        pos = m.end()

    if not _emit_plain_segment(s[pos:], spans):
        return None

    return _finalize_sentence(spans, flags)


def parse_ndl_block(rows: list[tuple[str, str, str]]) -> ParsedSentence | None:
    """Parse one NDL furigana corpus sentence block into atomic spans.

    - Non-kanji tokens NEVER use the Braille reading column (prevents は→わ / へ→え).
    - Kanji tokens expand Braille `ー` into modern IME orthography and reject glitches.
    - Blocks containing `漢数字`, unknown tags, or mismatch markers are rejected.
    """
    input_sentence: str | None = None
    spans: list[tuple[str, str]] = []
    flags: set[str] = set()

    for surf, reading, tag in rows:
        if tag == "[入力文]":
            input_sentence = surf
            continue
        if tag == "[入力 読み]":
            continue
        if tag == "分かち書き":
            continue
        if tag not in NDL_ALLOWED_TAGS:
            # Rejects 漢数字 (Arabic digit readings), mismatch rows, or unknown tags.
            return None
        if not surf:
            return None
        if not KANJI_RE.search(surf):
            if not _emit_plain_segment(surf, spans):
                return None
            continue

        # Kanji-bearing token: validate reading and expand Braille long vowels.
        if any(ch in FORBIDDEN_PLAIN_CHARS for ch in surf):
            return None
        if ASCII_ALNUM_RE.search(surf):
            return None
        if not reading:
            return None
        if any(ch in ARCHAIC_RUBY_CHARS for ch in reading):
            return None
        if not ALLOWED_RUBY_READING_RE.match(reading):
            return None

        has_kata = any(is_katakana_char(ch) for ch in reading)
        hira_reading = katakana_to_hiragana(reading)
        if has_kata:
            flags.add("katakana_ruby")
            if KANJI_CORE_RE.search(surf):
                flags.add("possible_ateji")

        if NDL_GLITCH_RE.search(hira_reading):
            return None

        expanded = expand_braille_long_vowels(surf, hira_reading)
        if expanded is None or NDL_GLITCH_RE.search(expanded):
            return None
        if len(surf) <= 2 and KANJI_CORE_RE.search(surf) and len(expanded) >= 6:
            flags.add("possible_ateji")

        spans.append((surf, expanded))

    # Trim leading/trailing full-width spaces around the sentence.
    while spans and spans[0][0] in (" ", "\u3000"):
        spans.pop(0)
    while spans and spans[-1][0] in (" ", "\u3000"):
        spans.pop()

    # Cross-check reconstructed surface matches NDL's [入力文] (ignoring outer whitespace).
    if input_sentence is not None:
        recon_surface = "".join(sf for sf, _ in spans)
        if recon_surface != input_sentence.strip(" \t\u3000"):
            return None

    return _finalize_sentence(spans, flags)


def parse_ndl_txt(text: str) -> list[ParsedSentence]:
    """Parse an entire NDL furigana corpus `.txt` file into valid unique sentences."""
    valid: list[ParsedSentence] = []
    seen_yomi: set[str] = set()
    cur_rows: list[tuple[str, str, str]] = []
    in_block = False

    def flush() -> None:
        nonlocal cur_rows
        if not cur_rows:
            return
        parsed = parse_ndl_block(cur_rows)
        cur_rows = []
        if parsed is not None and parsed.yomi not in seen_yomi:
            seen_yomi.add(parsed.yomi)
            valid.append(parsed)

    for line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        if line.startswith("行番号:"):
            flush()
            in_block = True
            continue
        if not in_block or not line:
            continue
        parts = line.split("\t")
        if len(parts) < 3:
            # Malformed line invalidates current block
            cur_rows.append(("", "", "__INVALID__"))
            continue
        cur_rows.append((parts[0], parts[1], parts[2]))
    flush()
    return valid


def format_spans(spans: list[tuple[str, str]]) -> str:
    return "|".join(f"{surf}={yomi}" for surf, yomi in spans)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def download_bytes(url: str, timeout: float = 30.0) -> bytes:
    req = urllib.request.Request(
        url,
        headers={"User-Agent": "Momoji-IME-Eval/1.0 (offline research benchmark)"},
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def github_fallback_url(aozora_zip_url: str) -> str | None:
    marker = "/cards/"
    idx = aozora_zip_url.find(marker)
    if idx < 0:
        return None
    return GITHUB_CARDS_BASE + aozora_zip_url[idx + len(marker) :]


def fetch_cached_file(
    urls: tuple[str, ...],
    dest: Path,
    delay_sec: float = 0.2,
) -> bytes:
    if dest.exists() and dest.stat().st_size > 0:
        return dest.read_bytes()
    dest.parent.mkdir(parents=True, exist_ok=True)
    last_err: Exception | None = None
    for url in urls:
        try:
            data = download_bytes(url)
            if not data:
                raise RuntimeError(f"empty response from {url}")
            tmp = dest.with_suffix(dest.suffix + ".tmp")
            tmp.write_bytes(data)
            tmp.replace(dest)
            if delay_sec > 0:
                time.sleep(delay_sec)
            return data
        except (urllib.error.URLError, TimeoutError, OSError, RuntimeError) as exc:
            last_err = exc
    raise RuntimeError(f"failed downloading {dest.name} from {urls}: {last_err}")


def extract_text_from_zip(zip_bytes: bytes) -> str:
    with zipfile.ZipFile(io.BytesIO(zip_bytes)) as zf:
        txt_names = [n for n in zf.namelist() if n.lower().endswith(".txt")]
        if not txt_names:
            raise RuntimeError("no .txt inside work ZIP")
        raw = zf.read(txt_names[0])
    try:
        return raw.decode("cp932")
    except UnicodeDecodeError:
        return raw.decode("utf-8", errors="strict")


def load_aozora_adult_index(catalog_zip_bytes: bytes) -> dict[tuple[str, str], dict[str, str]]:
    """Index modern-kana adult NDC 913 Aozora works by (author, title)."""
    with zipfile.ZipFile(io.BytesIO(catalog_zip_bytes)) as zf:
        csv_names = [n for n in zf.namelist() if n.endswith(".csv")]
        if not csv_names:
            raise RuntimeError("no CSV inside Aozora catalog ZIP")
        raw_csv = zf.read(csv_names[0]).decode("utf-8-sig")

    index: dict[tuple[str, str], dict[str, str]] = {}
    for row in csv.DictReader(io.StringIO(raw_csv)):
        if (row.get("文字遣い種別") or "").strip() != "新字新仮名":
            continue
        if (row.get("作品著作権フラグ") or "").strip() != "なし":
            continue
        role = (row.get("役割フラグ") or "").strip()
        if role and role != "著者":
            continue
        ndc_tokens = (row.get("分類番号") or "").split()
        if not any(t == "913" or t.startswith("913.") for t in ndc_tokens):
            continue
        author = ((row.get("姓") or "").strip() + (row.get("名") or "").strip()).strip()
        title = (row.get("作品名") or "").strip()
        if author and title:
            index[(author, title)] = row
    return index


def load_control_ruby_work(
    catalog_zip_bytes: bytes,
    cache_dir: Path,
    work_id: str,
) -> AcceptedWork | None:
    """Load the cached native Aozora full-ruby control work (057901)."""
    with zipfile.ZipFile(io.BytesIO(catalog_zip_bytes)) as zf:
        csv_names = [n for n in zf.namelist() if n.endswith(".csv")]
        raw_csv = zf.read(csv_names[0]).decode("utf-8-sig")
    row = next(
        (r for r in csv.DictReader(io.StringIO(raw_csv)) if r.get("作品ID") == work_id),
        None,
    )
    if row is None:
        return None
    zip_path = cache_dir / "works" / f"{work_id}.zip"
    urls: list[str] = [row["テキストファイルURL"]]
    fb = github_fallback_url(row["テキストファイルURL"])
    if fb:
        urls.append(fb)
    zip_bytes = fetch_cached_file(tuple(urls), zip_path, delay_sec=0.2)
    body = strip_aozora_header_footer(extract_text_from_zip(zip_bytes))
    rk, tk = count_work_ruby_coverage(body)
    coverage = rk / tk if tk else 0.0
    valid: list[ParsedSentence] = []
    seen: set[str] = set()
    for raw_sent in split_candidate_sentences(body):
        parsed = parse_sentence(raw_sent)
        if parsed is not None and parsed.yomi not in seen:
            seen.add(parsed.yomi)
            valid.append(parsed)
    if len(valid) <= SKIP_LEADING_SENTENCES:
        return None
    valid = valid[SKIP_LEADING_SENTENCES:]
    author = ((row.get("姓") or "").strip() + (row.get("名") or "").strip()).strip()
    return AcceptedWork(
        work_id=work_id,
        author=author,
        title=(row.get("作品名") or "").strip(),
        ndc=(row.get("分類番号") or "").strip(),
        source="aozora_ruby",
        coverage=coverage,
        artifact_sha256=sha256_bytes(zip_bytes),
        sentences=valid,
    )


def select_hybrid_works_and_sample(
    cache_dir: Path,
    target_works: int,
    total: int,
    audit: int,
    seed: int,
) -> tuple[list[AcceptedWork], list[tuple[AcceptedWork, ParsedSentence, bool]]]:
    catalog_bytes = fetch_cached_file(
        CATALOG_URLS,
        cache_dir / "list_person_all_extended_utf8.zip",
        delay_sec=0.2,
    )
    aozora_idx = load_aozora_adult_index(catalog_bytes)

    ndl_meta_bytes = fetch_cached_file(
        (NDL_METADATA_URL,),
        cache_dir / "ndl_aozora_metadata.csv",
        delay_sec=0.1,
    )
    ndl_zip_path = cache_dir / "ndl_aozora_dataset.zip"
    ndl_zip_bytes = fetch_cached_file((NDL_DATASET_URL,), ndl_zip_path, delay_sec=0.0)
    ndl_zip_sha = sha256_bytes(ndl_zip_bytes)

    selected: list[AcceptedWork] = []
    used_authors: set[str] = set()

    # 1. Include native Aozora full-ruby control work first.
    control = load_control_ruby_work(catalog_bytes, cache_dir, CONTROL_WORK_ID)
    if control is not None:
        selected.append(control)
        used_authors.add(control.author)
        print(
            f"[corpus] control work {control.work_id} {control.author}「{control.title}」 "
            f"source=aozora_ruby cov={control.coverage:.1%} valid={len(control.sentences)}",
            file=sys.stderr,
        )

    # 2. Cross-reference NDL metadata with strictly modern-kana adult NDC 913 catalog entries.
    ndl_meta_rows = list(csv.DictReader(io.StringIO(ndl_meta_bytes.decode("utf-8-sig"))))
    by_author: dict[str, list[tuple[dict[str, str], dict[str, str]]]] = {}
    for m in ndl_meta_rows:
        norm_author = m["著者名"].replace("_", "").replace(" ", "").replace("\u3000", "")
        norm_title = m["作品名"].strip()
        if norm_author in used_authors:
            continue
        cov = float(m["収集率"] or 0.0)
        nchars = int(m["入力文字数"] or 0)
        if cov < MIN_NDL_COVERAGE or nchars < MIN_NDL_CHARS:
            continue
        ar = aozora_idx.get((norm_author, norm_title))
        if ar is None:
            continue
        by_author.setdefault(norm_author, []).append((m, ar))

    rng = random.Random(seed)
    authors = sorted(by_author.keys())
    rng.shuffle(authors)
    print(
        f"[corpus] matched {sum(len(v) for v in by_author.values())} NDL 新字新仮名 NDC 913 works "
        f"across {len(authors)} distinct authors (excluding control)",
        file=sys.stderr,
    )

    with zipfile.ZipFile(io.BytesIO(ndl_zip_bytes)) as zf:
        txt_lookup: dict[tuple[str, str], str] = {}
        for name in zf.namelist():
            if not name.endswith(".txt"):
                continue
            parts = name.split("/")
            if len(parts) >= 4:
                txt_lookup[(parts[1], parts[2])] = name

        for author in authors:
            if len(selected) >= target_works:
                break
            works = list(by_author[author])
            rng.shuffle(works)
            for m, ar in works:
                entry = txt_lookup.get((m["著者名"], m["作品名"]))
                if entry is None:
                    continue
                raw_txt = zf.read(entry).decode("utf-8", errors="replace")
                valid = parse_ndl_txt(raw_txt)
                if len(valid) <= SKIP_LEADING_SENTENCES:
                    continue
                valid = valid[SKIP_LEADING_SENTENCES:]
                if len(valid) < MIN_WORK_SENTENCES:
                    continue
                aw = AcceptedWork(
                    work_id=ar["作品ID"],
                    author=author,
                    title=m["作品名"].strip(),
                    ndc=(ar.get("分類番号") or "").strip(),
                    source="ndl_hurigana",
                    coverage=float(m["収集率"]),
                    artifact_sha256=ndl_zip_sha,
                    sentences=valid,
                )
                selected.append(aw)
                used_authors.add(author)
                print(
                    f"[corpus] accepted {len(selected)}/{target_works}: "
                    f"{aw.work_id} {aw.author}「{aw.title}」 "
                    f"source=ndl_hurigana cov={aw.coverage:.1%} valid={len(aw.sentences)}",
                    file=sys.stderr,
                )
                break

    if len(selected) < 10:
        raise RuntimeError(f"only {len(selected)} qualifying distinct authors found; need >=10")

    # 3. Stratified sampling across accepted works with deterministic RNG seed.
    n_works = len(selected)
    base_quota = total // n_works
    rem = total % n_works
    audit_clamped = min(audit, total)
    audit_base = audit_clamped // n_works
    audit_rem = audit_clamped % n_works

    global_seen_yomi: set[str] = set()
    rows: list[tuple[AcceptedWork, ParsedSentence, bool]] = []
    for idx, aw in enumerate(selected):
        quota = base_quota + (1 if idx < rem else 0)
        audit_quota = audit_base + (1 if idx < audit_rem else 0)
        pool = [s for s in aw.sentences if s.yomi not in global_seen_yomi]
        if len(pool) < quota:
            raise RuntimeError(
                f"work {aw.work_id} ({aw.author}/{aw.title}) has only {len(pool)} unique sentences (< quota {quota})"
            )
        chosen = rng.sample(pool, quota)
        for s in chosen:
            global_seen_yomi.add(s.yomi)
        audit_indices = set(rng.sample(range(len(chosen)), min(audit_quota, len(chosen))))
        for s_idx, s in enumerate(chosen):
            rows.append((aw, s, s_idx in audit_indices))

    return selected, rows


def write_corpus_tsv(
    out_path: Path,
    selected: list[AcceptedWork],
    rows: list[tuple[AcceptedWork, ParsedSentence, bool]],
    seed: int,
    audit_count: int,
) -> None:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    lines: list[str] = [
        "# Aozora Bunko modern-kana (新字新仮名) open-set IME evaluation corpus",
        f"# seed={seed} total={len(rows)} audit={audit_count} works={len(selected)}",
        "# Sources: ndl_hurigana (NDL Aozora Furigana Corpus, surface-only non-kanji + Braille long-vowel expansion) + aozora_ruby control",
        "# Work manifest: work_id | source | author | title | ndc | coverage | valid_sentences | artifact_sha256",
    ]
    for aw in selected:
        lines.append(
            f"# work\t{aw.work_id}\t{aw.source}\t{aw.author}\t{aw.title}\t"
            f"{aw.ndc}\t{aw.coverage:.4f}\t{len(aw.sentences)}\t{aw.artifact_sha256}"
        )
    lines.append(
        "# columns: id\twork_id\tauthor\ttitle\tsource\taudit_subset\tflags\tyomi\tsurface\tspans"
    )

    for idx, (aw, sent, is_audit) in enumerate(rows, start=1):
        row_id = f"az{idx:04d}"
        flags_str = ",".join(sent.flags) if sent.flags else ""
        spans_str = format_spans(sent.spans)
        assert "".join(y for _, y in sent.spans) == sent.yomi
        assert "".join(sf for sf, _ in sent.spans) == sent.surface
        lines.append(
            "\t".join(
                [
                    row_id,
                    aw.work_id,
                    aw.author,
                    aw.title,
                    aw.source,
                    "1" if is_audit else "0",
                    flags_str,
                    sent.yomi,
                    sent.surface,
                    spans_str,
                ]
            )
        )

    out_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def run_self_test() -> int:
    # 1. Header/footer and note stripping
    sample_doc = (
        "題名\n"
        "著者\n"
        "-------------------------------------------------------\n"
        "【テキスト中に現れる記号について】\n"
        "《》：ルビ\n"
        "-------------------------------------------------------\n"
        "　｜今日《きょう》は［＃「今日」に傍点］いい天気《てんき》です。\n"
        "底本：「テスト文庫」\n"
    )
    body = strip_aozora_header_footer(sample_doc)
    assert "【テキスト中" not in body
    assert "底本" not in body
    assert "［＃" not in body
    assert len(split_candidate_sentences(body)) == 1

    # 2. Explicit + implicit ruby parsing and 1-char hiragana splitting
    clean = parse_sentence("「｜今日《きょう》はコーヒーを飲《の》みに行《い》ったのだ。」")
    assert clean is not None
    assert clean.surface == "「今日はコーヒーを飲みに行ったのだ。」"
    assert clean.yomi == "「きょうはこーひーをのみにいったのだ。」"
    assert ("今日", "きょう") in clean.spans
    assert ("コーヒー", "こーひー") in clean.spans
    assert ("は", "は") in clean.spans
    assert ("行", "い") in clean.spans
    assert "dialogue" in clean.flags

    # 3. Katakana ruby flag & conversion
    kata = parse_sentence("私《ワタシ》は静《しず》かに本《ほん》を読《よ》んだのだ。")
    assert kata is not None
    assert "katakana_ruby" in kata.flags
    assert "possible_ateji" in kata.flags
    assert kata.yomi == "わたしはしずかにほんをよんだのだ。"

    # 4. Strict rejection of unannotated kanji & forbidden chars
    assert parse_sentence("今日《きょう》はいい天気です。") is None
    assert parse_sentence("※私《わたし》は歩《ある》いていたのだ。") is None
    assert parse_sentence("私《わたし》はゐない場所《ばしょ》にいた。") is None
    assert parse_sentence("私《わたし》はAという人《ひと》を知《し》る。") is None

    # 5. Coverage calculation & quote preservation
    assert count_work_ruby_coverage("今日《きょう》は天気がいい。") == (2, 4)
    assert split_candidate_sentences("「行《い》くよ。」彼《かれ》は言《い》った。") == [
        "「行《い》くよ。」",
        "彼《かれ》は言《い》った。",
    ]

    # 6. Braille long vowel expansion rules
    cases = [
        ("当時", "とーじ", "とうじ"),
        ("東京", "とーきょー", "とうきょう"),
        ("先生", "せんせー", "せんせい"),
        ("大きい", "おーきい", "おおきい"),
        ("遠い", "とーい", "とおい"),
        ("通る", "とーる", "とおる"),
        ("姉さん", "ねーさん", "ねえさん"),
        ("急", "きゅー", "きゅう"),
        ("外灯", "がいとー", "がいとう"),
        ("氷", "こーり", "こおり"),
        ("炎", "ほのー", "ほのお"),
    ]
    for surf, br, expected in cases:
        got = expand_braille_long_vowels(surf, br)
        assert got == expected, f"{surf}/{br}: expected {expected}, got {got}"

    # 7. NDL block parsing: non-kanji uses surface (`は/わ` -> `は=は`), glitches & 漢数字 rejected
    ndl_sample = "\n".join(
        [
            "行番号: 1\t\t",
            "名前はまだ無いが、東京は遠かった。\t\t[入力文]",
            "\tなまえわ まだ ないが、 とーきょーわ とーかった。\t[入力 読み]",
            "名前\tなまえ\t漢字",
            "は\tわ\tひらがな",
            "\t \t分かち書き",
            "まだ\tまだ\tひらがな",
            "\t \t分かち書き",
            "無\tな\t漢字",
            "い\tい\tひらがな",
            "が\tが\tひらがな",
            "、\t、\t記号",
            "東京\tとーきょー\t漢字",
            "は\tわ\tひらがな",
            "遠\tとー\t漢字",
            "かった\tかった\tひらがな",
            "。\t。\t記号",
            "行番号: 2\t\t",
            "金田一はまだ来ないと言ったのだ。\t\t[入力文]",
            "\tきんんだいちわ\t[入力 読み]",
            "金田一\tきんんだいち\t漢字",
            "は\tわ\tひらがな",
            "まだ\tまだ\tひらがな",
            "来\tこ\t漢字",
            "ない\tない\tひらがな",
            "と言ったのだ。\tといったのだ。\tひらがな",
            "行番号: 3\t\t",
            "五分もたたないうちに霧が来たのだ。\t\t[入力文]",
            "\t5ふん\t[入力 読み]",
            "五\t5\t漢数字",
            "分\tふん\t漢字",
            "もたたないうちに\tもたたないうちに\tひらがな",
            "霧\tきり\t漢字",
            "が\tが\tひらがな",
            "来\tき\t漢字",
            "たのだ。\tたのだ。\tひらがな",
        ]
    )
    parsed_ndl = parse_ndl_txt(ndl_sample)
    assert len(parsed_ndl) == 1, parsed_ndl
    s = parsed_ndl[0]
    assert s.surface == "名前はまだ無いが、東京は遠かった。"
    assert s.yomi == "なまえはまだないが、とうきょうはとおかった。"
    assert ("名前", "なまえ") in s.spans
    assert ("は", "は") in s.spans
    assert ("東京", "とうきょう") in s.spans
    assert ("遠", "とお") in s.spans

    print("[corpus] self-test passed (7/7 checks)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Build modern-kana Aozora Bunko open-set IME evaluation corpus."
    )
    parser.add_argument(
        "--out",
        default="target/ime-eval/aozora_open_set.tsv",
        help="Output TSV path (default: target/ime-eval/aozora_open_set.tsv)",
    )
    parser.add_argument(
        "--cache-dir",
        default="target/ime-eval-cache",
        help="Cache directory (default: target/ime-eval-cache)",
    )
    parser.add_argument("--total", type=int, default=600, help="Total sentences")
    parser.add_argument("--audit", type=int, default=200, help="Audit subset sentences")
    parser.add_argument(
        "--target-works",
        type=int,
        default=12,
        help="Target number of distinct authors/works (default: 12)",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=20261222,
        help="Deterministic RNG seed (default: 20261222)",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run built-in unit tests without network access",
    )
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    selected, rows = select_hybrid_works_and_sample(
        cache_dir=Path(args.cache_dir),
        target_works=args.target_works,
        total=args.total,
        audit=args.audit,
        seed=args.seed,
    )
    audit_actual = sum(1 for _, _, is_audit in rows if is_audit)
    write_corpus_tsv(
        out_path=Path(args.out),
        selected=selected,
        rows=rows,
        seed=args.seed,
        audit_count=audit_actual,
    )
    total_chars = sum(len(s.surface) for _, s, _ in rows)
    katakana_rows = sum(1 for _, s, _ in rows if "katakana_ruby" in s.flags)
    ateji_rows = sum(1 for _, s, _ in rows if "possible_ateji" in s.flags)
    dialogue_rows = sum(1 for _, s, _ in rows if "dialogue" in s.flags)
    n_ruby = sum(1 for aw in selected if aw.source == "aozora_ruby")
    n_ndl = sum(1 for aw in selected if aw.source == "ndl_hurigana")
    print(
        f"[corpus] wrote {len(rows)} sentences ({total_chars} chars, audit={audit_actual}) "
        f"from {len(selected)} distinct authors (ndl_hurigana={n_ndl}, aozora_ruby={n_ruby}) "
        f"flags: dialogue={dialogue_rows}, katakana_ruby={katakana_rows}, possible_ateji={ateji_rows} "
        f"-> {args.out}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
