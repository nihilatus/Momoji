#!/usr/bin/env python3
"""Bundle Git-tracked text files into Markdown documents for LLM context.

The packer is tuned for browser chat LLMs: bundles are split by a character
budget (a token approximation), inline `#[cfg(test)]` code is stripped by
default, and a small INDEX file maps every tracked file to its bundle and line
range so a conversation can start with the index and pull parts on demand.

`--zip` instead packs the working tree unmodified, for chats that can unzip
and search files.
"""

from __future__ import annotations

import argparse
import bisect
import fnmatch
import math
import re
import shlex
import subprocess
import sys
import zipfile
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath


ROOT = Path(__file__).resolve().parent
OUTPUT_DIR = ROOT / "target"
EXCLUDED_FILES = {"pack_for_llm.py", "tests/test_pack_for_llm.py"}
SKIPPED_DIRECTORIES = {"build", "dist", "downloads", "target", "vendor"}

# Character budgets per part. Size stays character-based for compatibility;
# token estimates use CJK-aware weighting (see estimate_tokens).
SIZE_BUDGETS = {"s": 230_000, "m": 460_000, "l": 920_000}
DEFAULT_SIZE = "m"
INDEX_NAME = "00-INDEX"
LINE_NUMBER_MODES = ("none", "anchors", "all")
ANCHOR_INTERVAL = 25

MODULE_ORDER = [
    "kernel",
    "sys_util",
    "assets",
    "locale",
    "display",
    "hardware",
    "input",
    "bluetooth",
    "config",
    "render",
    "writer",
    "ime",
    "lexicon",
    "ui",
    "app",
    "runtime",
    "core",
    "xtask",
    "tests",
    "docs",
]
MODULE_DESCRIPTIONS = {
    "kernel": "Layer 0 純領域型別與核心 Trait (momoji/src/kernel)",
    "sys_util": "無狀態原子寫入、env registry、mmap 與 LRU 工具 (momoji/src/sys_util)",
    "assets": "Layer 1 純宣告式資產 Manifest 與魔數常數 (momoji/src/assets)",
    "locale": "Layer 1 編譯期靜態 UI 文案表與純格式化函式 (momoji/src/locale)",
    "display": "Framebuffer 與 MTK hwtcon 電子紙刷新 (momoji/src/display)",
    "hardware": "Kobo 前光 LM3630A、電量遙測與休眠底層 (momoji/src/hardware)",
    "input": "evdev 觸控/鍵盤偵測與熱插拔監控 (momoji/src/input)",
    "bluetooth": "MTK Bluedroid 控制與配對 Agent (momoji/src/bluetooth)",
    "config": "AppConfig 手寫解析、畫面與 IME 偏好擁有者 (momoji/src/config.rs, config/)",
    "render": "灰階畫布、字型光柵化與 Dirty-Rect (momoji/src/render)",
    "writer": "原稿緩衝區、禁則排版與草稿庫 (momoji/src/writer)",
    "ime": "日文輸入法、Mozc mmap 辭典與 Viterbi (momoji/src/ime)",
    "lexicon": "Layer 3 獨立離線詞意/同義詞與靜態同音短註 (momoji/src/lexicon)",
    "ui": "純唯讀原稿視圖、選單與 Hit-Test (momoji/src/ui)",
    "app": "WriterApp 狀態機、事件路由與排程 (momoji/src/app)",
    "runtime": "Layer 6 preflight、主迴圈、休眠/喚醒與退出碼編排 (momoji/src/runtime)",
    "core": "主程式進入點、Cargo.toml 與 Kobo 啟動腳本 (momoji/src/{lib,main}.rs, scripts)",
    "xtask": "離線字型與 Mozc 辭典建置工具 (xtask)",
    "tests": "整合測試、Fixtures 與 Replay 資料 (tests, momoji/tests)",
    "docs": "文件、專案設定與 Meta (docs, AGENTS.md, CI, Cargo.*)",
}
KIND_LABELS = {
    "source": "原始碼",
    "unit-test": "單元測試",
    "integration-test": "整合測試",
    "fixture": "測試 Fixtures",
    "replay": "Replay 資料",
    "doc": "文件",
    "config": "設定檔",
    "script": "腳本",
    "instruction": "指引 (AGENTS.md)",
    "meta": "Meta (LICENSE, Cargo.lock)",
}
# Rust source-tree kinds that get inline-test stripping, outlining and item
# splitting when their kind is enabled.
MODULE_SOURCE_KINDS = frozenset({"source", "unit-test"})
META_FILES = {"Cargo.lock", "LICENSE", "THIRD_PARTY_NOTICES.md"}

LANGUAGES = {
    ".c": "c",
    ".cpp": "cpp",
    ".h": "c",
    ".html": "html",
    ".js": "javascript",
    ".json": "json",
    ".jsonl": "json",
    ".lock": "toml",
    ".md": "markdown",
    ".rs": "rust",
    ".sh": "bash",
    ".toml": "toml",
    ".ts": "typescript",
    ".tsv": "text",
    ".txt": "text",
    ".xml": "xml",
    ".yaml": "yaml",
    ".yml": "yaml",
}


# ---------------------------------------------------------------------------
# Git helpers
# ---------------------------------------------------------------------------


def _git(arguments: list[str], *, check: bool = True) -> bytes:
    try:
        result = subprocess.run(
            ["git", "-C", str(ROOT), *arguments],
            check=False,
            capture_output=True,
        )
    except FileNotFoundError as exc:
        raise RuntimeError("Git is required for this project.") from exc
    if check and result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"git {' '.join(arguments)} failed: {detail or result.returncode}")
    return result.stdout


def tracked_files() -> list[str]:
    try:
        paths = _git(["ls-files", "-z"]).decode("utf-8").split("\0")
    except UnicodeDecodeError as exc:
        raise RuntimeError("A tracked file path is not valid UTF-8.") from exc
    return sorted(path for path in paths if path)


def git_head() -> str:
    try:
        return _git(["rev-parse", "--short", "HEAD"], check=False).decode(
            "utf-8", errors="replace"
        ).strip() or "unknown"
    except RuntimeError:
        return "unknown"


def git_changed_files() -> list[str]:
    tracked = _git(["diff", "--name-only", "-z", "HEAD"]).decode(
        "utf-8", errors="replace"
    ).split("\0")
    return sorted({path for path in tracked + git_untracked_files() if path})


def git_untracked_files() -> list[str]:
    untracked = _git(["ls-files", "--others", "--exclude-standard", "-z"]).decode(
        "utf-8", errors="replace"
    ).split("\0")
    return sorted(path for path in untracked if path)


def git_diff_names(reference: str) -> list[str]:
    names = _git(["diff", "--name-only", "-z", reference]).decode(
        "utf-8", errors="replace"
    ).split("\0")
    return sorted(path for path in names if path)


def git_diff_text(paths: list[str] | None, reference: str = "HEAD") -> str:
    arguments = ["diff", reference, "--"]
    if paths:
        arguments.extend(paths)
    return _git(arguments, check=False).decode("utf-8", errors="replace")


def git_snapshot_lines() -> list[str]:
    branch = _git(["rev-parse", "--abbrev-ref", "HEAD"], check=False).decode(
        "utf-8", errors="replace"
    ).strip() or "unknown"
    head = git_head()
    status = [
        line
        for line in _git(["status", "--short"], check=False)
        .decode("utf-8", errors="replace")
        .splitlines()
        if line.strip()
    ]
    log = [
        line
        for line in _git(["log", "--oneline", "-n", "5"], check=False)
        .decode("utf-8", errors="replace")
        .splitlines()
        if line.strip()
    ]
    lines = ["## Repo snapshot", "", f"- Branch: {inline_code(branch)} @ {inline_code(head)}"]
    if status:
        lines.append(f"- Working tree: {len(status)} changed file(s)")
        lines.extend(f"  - {inline_code(line)}" for line in status[:10])
        if len(status) > 10:
            lines.append(f"  - … {len(status) - 10} more")
    else:
        lines.append("- Working tree: clean")
    lines.append("- Recent commits:")
    if log:
        lines.extend(f"  - {inline_code(line)}" for line in log)
    else:
        lines.append("  - (no commits)")
    lines.append("")
    return lines


# ---------------------------------------------------------------------------
# Markdown helpers
# ---------------------------------------------------------------------------


def inline_code(value: str) -> str:
    longest = 0
    current = 0
    for character in value:
        if character == "`":
            current += 1
            longest = max(longest, current)
        else:
            current = 0
    delimiter = "`" * (longest + 1)
    return f"{delimiter}{value}{delimiter}"


def code_fence(text: str) -> str:
    longest = 0
    current = 0
    for character in text:
        if character == "`":
            current += 1
            longest = max(longest, current)
        else:
            current = 0
    return "`" * max(3, longest + 1)


def line_count(text: str) -> int:
    return len(text.splitlines())


def estimate_tokens(text: str) -> int:
    """Approximate LLM tokens: ASCII 0.25 each, non-ASCII (CJK) 1.2 each."""
    ascii_chars = sum(1 for character in text if ord(character) < 128)
    other_chars = len(text) - ascii_chars
    return math.floor(ascii_chars * 0.25 + other_chars * 1.2 + 0.5)


def language_for(relative_path: str) -> str:
    return LANGUAGES.get(PurePosixPath(relative_path).suffix.lower(), "")


def file_block(relative_path: str, text: str, title_suffix: str = "") -> str:
    fence = code_fence(text)
    block = f"### {inline_code(relative_path)}{title_suffix}\n\n"
    block += f"{fence}{language_for(relative_path)}\n"
    block += text
    if text and not text.endswith("\n"):
        block += "\n"
    block += f"{fence}\n\n"
    return block


# ---------------------------------------------------------------------------
# Classification and collection
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class SourceEntry:
    relative_path: str
    module: str
    kind: str
    topic: str
    text: str
    raw_lines: int
    chars: int


def _is_unit_test_file(parts: tuple[str, ...]) -> bool:
    """True for standalone unit-test files under a crate's `src/` tree.

    Covers the two Rust conventions used in this repo: a `tests.rs`
    sibling module and sources under a `tests/` directory. Only call
    this for `src/` paths; `momoji/tests/` and `tests/support/` are
    integration tests and are classified separately.
    """
    return parts[-1] == "tests.rs" or "tests" in parts[:-1]


def classify(relative_path: str) -> tuple[str, str, str]:
    """Return (module, kind, topic) for a tracked path."""
    parts = PurePosixPath(relative_path).parts
    name = parts[-1]
    lower = name.lower()

    if relative_path in META_FILES:
        return "docs", "meta", ""
    if name == "AGENTS.md":
        if parts[0] == "momoji" and len(parts) >= 4 and parts[1] == "src":
            return parts[2], "instruction", ""
        return "docs", "instruction", ""
    if lower.endswith(".md"):
        if parts[0] == "tests":
            return "tests", "doc", ""
        return "docs", "doc", ""
    if parts[0] == "momoji":
        if len(parts) >= 4 and parts[1] == "src":
            kind = "unit-test" if _is_unit_test_file(parts) else "source"
            return parts[2], kind, "/".join(parts[3:-1])
        if len(parts) == 3 and parts[1] == "src" and parts[2] == "config.rs":
            return "config", "source", ""
        if len(parts) >= 2 and parts[1] == "src":
            kind = "unit-test" if _is_unit_test_file(parts) else "source"
            return "core", kind, ""
        if len(parts) >= 2 and parts[1] == "tests":
            return "tests", "integration-test", ""
        if len(parts) >= 2 and parts[1] == "scripts":
            return "core", "script", ""
        return "core", "config", ""
    if parts[0] == "xtask":
        if lower.endswith(".toml"):
            kind = "config"
        elif len(parts) >= 3 and parts[1] == "src" and _is_unit_test_file(parts):
            kind = "unit-test"
        else:
            kind = "source"
        return "xtask", kind, "/".join(parts[1:-1])
    if parts[0] == "tests":
        if len(parts) >= 2 and parts[1] == "fixtures":
            return "tests", "fixture", "fixtures"
        if len(parts) >= 2 and parts[1] == "replay":
            return "tests", "replay", "replay"
        if len(parts) >= 2 and parts[1] == "support":
            kind = "config" if lower.endswith(".toml") else "integration-test"
            return "tests", kind, "support"
        return "tests", "fixture", ""
    if parts[0] == "docs":
        return "docs", "doc", ""
    return "docs", "config", ""


def load_entry(relative_path: str) -> tuple[SourceEntry | None, str | None]:
    """Load one path with the same guards used for tracked files."""
    posix_path = PurePosixPath(relative_path)
    if any(part in SKIPPED_DIRECTORIES for part in posix_path.parts[:-1]):
        return None, "generated directory"

    source_path = ROOT.joinpath(*posix_path.parts)
    if source_path.is_symlink():
        return None, "symbolic link"
    if not source_path.is_file():
        return None, "missing file"
    try:
        resolved_path = source_path.resolve(strict=True)
        resolved_path.relative_to(ROOT)
    except ValueError:
        return None, "path outside repository"
    except OSError as exc:
        raise RuntimeError(f"Could not resolve {relative_path}: {exc}") from exc

    try:
        content = resolved_path.read_bytes()
    except OSError as exc:
        raise RuntimeError(f"Could not read {relative_path}: {exc}") from exc
    if b"\0" in content:
        return None, "binary file"
    try:
        text = content.decode("utf-8")
    except UnicodeDecodeError:
        return None, "non-UTF-8 file"

    module, kind, topic = classify(relative_path)
    return (
        SourceEntry(
            relative_path=relative_path,
            module=module,
            kind=kind,
            topic=topic,
            text=text,
            raw_lines=line_count(text),
            chars=len(text),
        ),
        None,
    )


def collect_entries(
    extra_paths: list[str] | None = None,
) -> tuple[list[SourceEntry], dict[str, int], list[tuple[str, str]]]:
    files = tracked_files()
    seen = set(files)
    for raw in extra_paths or []:
        path = raw.replace("\\", "/")
        while path.startswith("./"):
            path = path[2:]
        if path and path not in seen:
            files.append(path)
            seen.add(path)

    entries: list[SourceEntry] = []
    skipped: dict[str, int] = {}
    omitted_items: list[tuple[str, str]] = []
    for relative_path in files:
        if relative_path in EXCLUDED_FILES:
            omitted_items.append((relative_path, "excluded tool"))
            continue
        entry, reason = load_entry(relative_path)
        if reason is not None:
            skipped[reason] = skipped.get(reason, 0) + 1
            omitted_items.append((relative_path, reason))
            continue
        entries.append(entry)
    return entries, skipped, omitted_items


def ordered_modules(entries: list[SourceEntry]) -> list[str]:
    present = {entry.module for entry in entries}
    preferred = [name for name in MODULE_ORDER if name in present]
    extras = sorted(present - set(preferred))
    return preferred + extras


def module_stats(
    entries: list[SourceEntry], modules: list[str]
) -> dict[str, tuple[int, int, int, int]]:
    stats = {module: [0, 0, 0, 0] for module in modules}
    for entry in entries:
        count, lines, chars, tokens = stats[entry.module]
        stats[entry.module] = [
            count + 1,
            lines + entry.raw_lines,
            chars + entry.chars,
            tokens + estimate_tokens(entry.text),
        ]
    return {
        module: (vals[0], vals[1], vals[2], vals[3]) for module, vals in stats.items()
    }


def kind_stats(entries: list[SourceEntry]) -> dict[str, tuple[int, int, int, int]]:
    stats: dict[str, list[int]] = {}
    for entry in entries:
        count, lines, chars, tokens = stats.get(entry.kind, [0, 0, 0, 0])
        stats[entry.kind] = [
            count + 1,
            lines + entry.raw_lines,
            chars + entry.chars,
            tokens + estimate_tokens(entry.text),
        ]
    return {kind: (vals[0], vals[1], vals[2], vals[3]) for kind, vals in stats.items()}


# ---------------------------------------------------------------------------
# Rust lexing: code mask, attributes, items
# ---------------------------------------------------------------------------


def _raw_string_end(text: str, i: int) -> int | None:
    n = len(text)
    if i > 0 and (text[i - 1].isalnum() or text[i - 1] == "_"):
        return None
    if text.startswith("r", i):
        j = i + 1
    elif text.startswith("br", i) or text.startswith("cr", i):
        j = i + 2
    else:
        return None
    hashes = 0
    while j < n and text[j] == "#":
        hashes += 1
        j += 1
    if j >= n or text[j] != '"':
        return None
    closing = '"' + "#" * hashes
    found = text.find(closing, j + 1)
    return n if found == -1 else found + len(closing)


def rust_code_mask(text: str) -> list[bool]:
    """Return a mask where True means the character is Rust code.

    Characters inside strings, raw strings, char literals and (nested) block or
    line comments are False, so structural scans can ignore braces they contain.
    """
    n = len(text)
    mask = [True] * n

    def hide(start: int, end: int) -> None:
        for index in range(start, min(end, n)):
            mask[index] = False

    i = 0
    while i < n:
        character = text[i]
        following = text[i + 1] if i + 1 < n else ""
        if character == "/" and following == "/":
            end = text.find("\n", i)
            end = n if end == -1 else end
            hide(i, end)
            i = end
            continue
        if character == "/" and following == "*":
            depth = 1
            j = i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth += 1
                    j += 2
                elif text.startswith("*/", j):
                    depth -= 1
                    j += 2
                else:
                    j += 1
            hide(i, j)
            i = j
            continue
        raw_end = _raw_string_end(text, i)
        if raw_end is not None:
            hide(i, raw_end)
            i = raw_end
            continue
        if character == '"' or (character in "bc" and following == '"'):
            start = i
            j = i + 1 if character == '"' else i + 2
            while j < n:
                if text[j] == "\\":
                    j += 2
                elif text[j] == '"':
                    j += 1
                    break
                else:
                    j += 1
            hide(start, j)
            i = j
            continue
        if character == "'" or (character == "b" and following == "'"):
            start = i
            j = i + 1 if character == "'" else i + 2
            k = j
            is_char = False
            if k < n and text[k] == "\\":
                k += 2
                if k < n and text[k - 1] == "u" and text[k] == "{":
                    closing = text.find("}", k)
                    k = n if closing == -1 else closing + 1
                if k < n and text[k] == "'":
                    is_char = True
                    k += 1
            elif k + 1 < n and text[k + 1] == "'":
                is_char = True
                k += 2
            if is_char:
                hide(start, k)
                i = k
            else:
                i += 1
            continue
        i += 1
    return mask


def match_bracket(text: str, mask: list[bool], open_index: int) -> int:
    pairs = {"[": "]", "(": ")", "{": "}"}
    opener = text[open_index]
    closer = pairs[opener]
    depth = 0
    for i in range(open_index, len(text)):
        if not mask[i]:
            continue
        if text[i] == opener:
            depth += 1
        elif text[i] == closer:
            depth -= 1
            if depth == 0:
                return i
    return len(text) - 1


def attribute_group(text: str, mask: list[bool], pos: int) -> tuple[int, list[str]]:
    i = pos
    end = pos
    attributes: list[str] = []
    # Inner (#![...]) and outer (#[...]) attributes form separate groups so a
    # file-level #![allow(...)] is never merged with a following #[cfg(test)].
    group_is_inner: bool | None = None
    while i < len(text):
        while i < len(text) and text[i].isspace():
            i += 1
        if i >= len(text) or text[i] != "#":
            break
        j = i + 1
        while j < len(text) and text[j] in " \t":
            j += 1
        is_inner = False
        if j < len(text) and text[j] == "!":
            is_inner = True
            j += 1
        while j < len(text) and text[j] in " \t":
            j += 1
        if j >= len(text) or text[j] != "[":
            break
        if group_is_inner is None:
            group_is_inner = is_inner
        elif group_is_inner != is_inner:
            break
        close = match_bracket(text, mask, j)
        attributes.append(text[i : close + 1])
        end = close + 1
        i = end
    return end, attributes


def is_cfg_test(attributes: list[str]) -> bool:
    for attribute in attributes:
        match = re.match(r"#\s*!?\s*\[\s*cfg\s*\((.*)\)\s*\]\s*$", attribute, re.S)
        if not match:
            continue
        inner = match.group(1)
        if re.search(r"\bnot\s*\(\s*test\s*\)", inner):
            continue
        if re.search(r"\btest\b", inner):
            return True
    return False


def _next_code_word(text: str, mask: list[bool], pos: int) -> tuple[str | None, int]:
    n = len(text)
    i = pos
    while i < n and (not mask[i] or text[i].isspace()):
        i += 1
    if i >= n:
        return "", n
    if text[i] == "(":
        return None, match_bracket(text, mask, i) + 1
    match = re.match(r"[A-Za-z_][A-Za-z0-9_]*", text[i:])
    if not match:
        return text[i], i + 1
    word = match.group(0)
    end = i + len(word)
    if word == "macro_rules" and end < n and text[end] == "!":
        return "macro_rules!", end + 1
    return word, end


def item_keyword(text: str, mask: list[bool], pos: int) -> str:
    keyword, index = _next_code_word(text, mask, pos)
    while keyword in {"pub", "unsafe", "async", "default", "auto"} or keyword is None:
        keyword, index = _next_code_word(text, mask, index)
    if keyword == "extern":
        following, index = _next_code_word(text, mask, index)
        if following == "crate":
            return "extern"
        if following == "fn":
            return "fn"
        if following == "{":
            return "extern"
        keyword = following
    if keyword == "const":
        following, following_index = _next_code_word(text, mask, index)
        while following in {"unsafe", "extern"}:
            following, following_index = _next_code_word(text, mask, following_index)
        if following == "fn":
            return "fn"
    return keyword or ""


def rust_item_end(text: str, mask: list[bool], pos: int, keyword: str) -> int:
    n = len(text)
    i = pos
    paren = bracket = brace = 0
    semicolon_items = {"const", "static", "use", "type"}
    for i in range(pos, n):
        if not mask[i]:
            continue
        character = text[i]
        if character == "(":
            paren += 1
        elif character == ")":
            paren = max(0, paren - 1)
        elif character == "[":
            bracket += 1
        elif character == "]":
            bracket = max(0, bracket - 1)
        elif character == "{":
            if keyword in semicolon_items:
                brace += 1
            elif paren == 0 and bracket == 0 and brace == 0:
                return match_bracket(text, mask, i) + 1
            else:
                brace += 1
        elif character == "}":
            brace = max(0, brace - 1)
        elif character == ";" and paren == 0 and bracket == 0 and brace == 0:
            return i + 1
    return n


AnnotatedLine = tuple[int | None, str]


def annotate_lines(text: str, line_offset: int = 0) -> list[AnnotatedLine]:
    return [
        (line_offset + index + 1, line)
        for index, line in enumerate(text.splitlines(keepends=True))
    ]


def join_annotated(lines: list[AnnotatedLine]) -> str:
    return "".join(line for _, line in lines)


def _line_start_offsets(text: str) -> list[int]:
    starts = [0]
    for index, character in enumerate(text):
        if character == "\n":
            starts.append(index + 1)
    return starts


def _is_inner_test(attributes: list[str]) -> bool:
    return any(
        re.match(r"#\s*!\s*\[", attribute) and is_cfg_test([attribute])
        for attribute in attributes
    )


def _brace_stack(text: str, mask: list[bool], pos: int) -> list[int]:
    stack: list[int] = []
    for index in range(pos):
        if not mask[index]:
            continue
        if text[index] == "{":
            stack.append(index)
        elif text[index] == "}" and stack:
            stack.pop()
    return stack


def strip_inline_tests_annotated(
    text: str, line_offset: int = 0
) -> list[AnnotatedLine]:
    """Remove #[cfg(test)] code and keep original line numbers per output line."""
    mask = rust_code_mask(text)
    item_keywords = {
        "fn",
        "struct",
        "enum",
        "union",
        "trait",
        "impl",
        "type",
        "const",
        "static",
        "mod",
        "use",
        "macro_rules!",
        "extern",
    }
    ranges: list[tuple[int, int, str]] = []
    i = 0
    n = len(text)
    while i < n:
        if mask[i] and text[i] == "#":
            group_end, attributes = attribute_group(text, mask, i)
            if attributes and is_cfg_test(attributes):
                start = text.rfind("\n", 0, i) + 1
                if text[start:i].strip():
                    start = i
                if _is_inner_test(attributes):
                    stack = _brace_stack(text, mask, i)
                    if stack:
                        close = match_bracket(text, mask, stack[-1])
                        end = close
                        note = "inner #![cfg(test)]"
                    else:
                        end = n
                        note = "inner #![cfg(test)]"
                    ranges.append((start, end, note))
                    i = max(end, group_end)
                    continue

                keyword = item_keyword(text, mask, group_end)
                full = False
                if keyword in item_keywords:
                    item_end = rust_item_end(text, mask, group_end, keyword)
                    full = True
                elif keyword == "{":
                    j = group_end
                    while j < n and (not mask[j] or text[j] != "{"):
                        j += 1
                    item_end = match_bracket(text, mask, j) + 1 if j < n else n
                    full = True
                else:
                    item_end = group_end
                end = item_end
                while end < n and text[end] in " \t":
                    end += 1
                if end < n and text[end] == "\n":
                    end += 1
                note = "#[cfg(test)]" if full else "attribute"
                ranges.append((start, end, note))
                i = end
                continue
            i = max(group_end, i + 1)
            continue
        i += 1

    ranges.sort(key=lambda item: item[0])
    merged: list[tuple[int, int, str]] = []
    for start, end, note in ranges:
        if merged and start < merged[-1][1]:
            continue
        merged.append((start, end, note))

    starts = _line_start_offsets(text)
    pieces: list[tuple[int, int, str | None]] = []
    cursor = 0
    for start, end, note in merged:
        if start > cursor:
            pieces.append((cursor, start, None))
        start_line = bisect.bisect_right(starts, start) + line_offset
        removed = text[start:end]
        removed_lines = removed.count("\n") + (0 if removed.endswith("\n") else 1)
        end_line = start_line + removed_lines - 1
        if note == "#[cfg(test)]":
            label = f"omitted {removed_lines} lines of #[cfg(test)] code"
        elif note == "attribute":
            label = "removed #[cfg(test)] attribute (target kept)"
        else:
            label = f"omitted {removed_lines} lines of {note} code"
        placeholder = f"// [pack_for_llm] {label} (orig L{start_line}-L{end_line})\n"
        pieces.append((start, end, placeholder))
        cursor = end
    if cursor < n:
        pieces.append((cursor, n, None))

    annotated: list[AnnotatedLine] = []
    for start, end, placeholder in pieces:
        if placeholder is not None:
            annotated.append((None, placeholder))
            continue
        segment = text[start:end]
        local_offset = 0
        for line in segment.splitlines(keepends=True):
            absolute = start + local_offset
            annotated.append((bisect.bisect_right(starts, absolute) + line_offset, line))
            local_offset += len(line)
    return annotated


def strip_inline_tests(text: str, line_offset: int = 0) -> str:
    """Remove items marked #[cfg(test)] and leave a one-line placeholder."""
    return join_annotated(strip_inline_tests_annotated(text, line_offset))


# ---------------------------------------------------------------------------
# Outline mode
# ---------------------------------------------------------------------------

ITEM_RE = re.compile(
    r"^(?P<indent>[ \t]*)"
    r"(?:(?:pub(?:\([^)]*\))?|unsafe|async|default|auto)\s+)*"
    r"(?P<kw>(?:(?:fn|struct|enum|union|trait|impl|type|const|static|mod|use|extern)\b"
    r"|macro_rules!(?=\s)))"
)


def line_start_depths(text: str, mask: list[bool]) -> list[int]:
    depths: list[int] = []
    depth = 0
    offset = 0
    for line in text.splitlines(keepends=True):
        depths.append(depth)
        for index, character in enumerate(line):
            if mask[offset + index]:
                if character == "{":
                    depth += 1
                elif character == "}":
                    depth -= 1
        offset += len(line)
    return depths


def _line_masks(text: str, mask: list[bool]) -> list[list[bool]]:
    result: list[list[bool]] = []
    offset = 0
    for line in text.splitlines(keepends=True):
        result.append(mask[offset : offset + len(line)])
        offset += len(line)
    return result


def _signature_end(
    lines: list[str], masks: list[list[bool]], start: int, *, stop_at_brace: bool = True
) -> tuple[int, bool]:
    paren = bracket = brace = 0
    for index in range(start, len(lines)):
        for character, is_code in zip(lines[index], masks[index]):
            if not is_code:
                continue
            if character == "(":
                paren += 1
            elif character == ")":
                paren = max(0, paren - 1)
            elif character == "[":
                bracket += 1
            elif character == "]":
                bracket = max(0, bracket - 1)
            elif character == "{" and not stop_at_brace:
                brace += 1
            elif character == "}" and not stop_at_brace:
                brace = max(0, brace - 1)
            elif paren == 0 and bracket == 0 and brace == 0:
                if character == "{" and stop_at_brace:
                    return index, True
                if character == ";":
                    return index, False
    return len(lines) - 1, False


def _block_end(lines: list[str], masks: list[list[bool]], start: int) -> int:
    balance = 0
    seen = False
    for index in range(start, len(lines)):
        for character, is_code in zip(lines[index], masks[index]):
            if not is_code:
                continue
            if character == "{":
                balance += 1
                seen = True
            elif character == "}":
                balance -= 1
        if seen and balance <= 0:
            return index
    return len(lines) - 1


def _resolve_outline_keyword(
    text: str, mask: list[bool], line_offset: int, match: re.Match[str]
) -> str:
    keyword = match.group("kw")
    if keyword == "macro_rules!":
        return keyword
    position = line_offset + match.end()
    if keyword == "const":
        following, following_index = _next_code_word(text, mask, position)
        while following in {"unsafe", "extern"}:
            following, following_index = _next_code_word(text, mask, following_index)
        return "fn" if following == "fn" else keyword
    if keyword == "extern":
        following, _ = _next_code_word(text, mask, position)
        if following == "fn":
            return "fn"
        return "extern"
    return keyword


def outline_rust_annotated(annotated: list[AnnotatedLine]) -> list[AnnotatedLine]:
    """Keep item signatures and module structure, eliding function bodies."""
    if not annotated:
        return []
    lines = [line for _, line in annotated]
    text = "".join(lines)
    mask = rust_code_mask(text)
    masks = _line_masks(text, mask)
    depths = line_start_depths(text, mask)
    line_offsets: list[int] = []
    offset = 0
    for line in lines:
        line_offsets.append(offset)
        offset += len(line)

    allowed: Counter[int] = Counter({0: 1})
    stack: list[tuple[int, int]] = []
    output: list[AnnotatedLine] = []
    cursor = 0
    i = 0
    while i < len(lines):
        if stack and i == stack[-1][1]:
            depth, _ = stack.pop()
            allowed[depth] -= 1
            output.append(annotated[i])
            i += 1
            cursor = i
            continue
        line = lines[i]
        depth = depths[i]
        if allowed[depth] <= 0:
            i += 1
            continue
        match = ITEM_RE.match(line)
        if not match:
            i += 1
            continue
        start = i
        while start > cursor:
            previous = lines[start - 1].lstrip()
            if previous.startswith(("#[", "///", "//!", "//")):
                start -= 1
            else:
                break
        output.extend(annotated[start : i + 1])
        keyword = _resolve_outline_keyword(text, mask, line_offsets[i], match)
        indent = match.group("indent")
        stop_at_brace = keyword not in {"const", "static", "type", "use"}
        sig_end, has_body = _signature_end(
            lines, masks, i, stop_at_brace=stop_at_brace
        )
        if sig_end > i:
            output.extend(annotated[i + 1 : sig_end + 1])
        if not has_body:
            i = sig_end + 1
            cursor = i
            continue
        if keyword in {"struct", "enum", "union"}:
            end = _block_end(lines, masks, sig_end)
            output.extend(annotated[sig_end + 1 : end + 1])
            i = end + 1
            cursor = i
            continue
        if keyword in {"impl", "trait", "mod", "extern"}:
            end = _block_end(lines, masks, sig_end)
            if end > sig_end:
                allowed[depth + 1] += 1
                stack.append((depth + 1, end))
                i = sig_end + 1
                cursor = i
                continue
            i = sig_end + 1
            cursor = i
            continue
        end = _block_end(lines, masks, sig_end)
        if end <= sig_end:
            i = sig_end + 1
            cursor = i
            continue
        omitted = end - sig_end
        output.append((None, f"{indent}    // … {omitted} lines omitted (outline)\n"))
        output.append(annotated[end])
        i = end + 1
        cursor = i
    return output


def outline_rust(text: str) -> str:
    """Keep item signatures and module structure, eliding function bodies."""
    return join_annotated(outline_rust_annotated(annotate_lines(text)))


# ---------------------------------------------------------------------------
# Splitting large files
# ---------------------------------------------------------------------------


def _is_attr_or_doc(line: str) -> bool:
    stripped = line.lstrip()
    return stripped.startswith(("#[", "///", "//!"))


def top_level_item_spans(text: str) -> list[tuple[int, int]]:
    lines = text.splitlines(keepends=True)
    if not lines:
        return [(0, 0)]
    mask = rust_code_mask(text)
    depths = line_start_depths(text, mask)
    starts: list[int] = []
    for index, line in enumerate(lines):
        if depths[index] != 0 or not ITEM_RE.match(line):
            continue
        start = index
        while start > 0 and _is_attr_or_doc(lines[start - 1]):
            start -= 1
        if not starts or start > starts[-1]:
            starts.append(start)
    if not starts:
        return [(0, len(lines))]
    spans: list[tuple[int, int]] = []
    for position, start in enumerate(starts):
        end = starts[position + 1] if position + 1 < len(starts) else len(lines)
        spans.append((0 if position == 0 else start, end))
    return spans


def apply_line_numbers(
    annotated: list[AnnotatedLine],
    mode: str,
    *,
    transformed: bool,
    split: bool,
    raw_lines: int,
) -> list[AnnotatedLine]:
    """Add original-file line markers without changing code semantics."""
    if mode == "none" or not annotated:
        return list(annotated)
    if mode == "all":
        return [
            (orig, line if orig is None else f"L{orig:4d}| {line}")
            for orig, line in annotated
        ]
    if not transformed and not split:
        return list(annotated)
    if raw_lines < ANCHOR_INTERVAL and not split:
        return list(annotated)

    # An anchor is inserted *before* a line, so that line's first character
    # must be real code: inside a multi-line string / raw string / block
    # comment an inserted "// @L..." line would corrupt the literal (or be
    # swallowed by the comment). Compute the mask over the joined text and
    # the start offset of each annotated line to check safety per line.
    joined = join_annotated(annotated)
    mask = rust_code_mask(joined)
    line_starts: list[int] = []
    offset = 0
    for _, line in annotated:
        line_starts.append(offset)
        offset += len(line)

    def line_is_safe(index: int) -> bool:
        start = line_starts[index]
        if start >= len(mask):
            return True
        return mask[start]

    output: list[AnnotatedLine] = []
    last_anchor: int | None = None
    need_anchor = False
    for index, (orig, line) in enumerate(annotated):
        if orig is None:
            # Placeholder(s): do not anchor yet -- emitting here would place
            # the anchor before any following placeholder. Wait until the
            # next real line at a safe code position.
            output.append((None, line))
            need_anchor = True
            continue
        safe = line_is_safe(index)
        if need_anchor:
            if safe:
                if orig != last_anchor:
                    output.append((None, f"// @L{orig}\n"))
                    last_anchor = orig
                need_anchor = False
            # Unsafe: keep need_anchor set and delay to the next safe line,
            # which will then emit its own orig number.
        elif safe:
            if last_anchor is None:
                last_anchor = orig
            elif orig - last_anchor >= ANCHOR_INTERVAL:
                output.append((None, f"// @L{orig}\n"))
                last_anchor = orig
        output.append((orig, line))
    return output


def annotated_orig_range(
    annotated: list[AnnotatedLine], fallback_end: int
) -> tuple[int, int]:
    values = [orig for orig, _ in annotated if orig is not None]
    if not values:
        return 1, max(fallback_end, 1)
    return min(values), max(values)


def _split_annotated_by_budget(
    annotated: list[AnnotatedLine], budget: int
) -> list[list[AnnotatedLine]]:
    text = join_annotated(annotated)
    spans = top_level_item_spans(text)
    lines = [line for _, line in annotated]
    chunks: list[list[AnnotatedLine]] = []
    current_start = spans[0][0]
    current_chars = 0
    for start, end in spans:
        segment_chars = len("".join(lines[start:end]))
        if current_chars and current_chars + segment_chars > budget:
            chunks.append(annotated[current_start:start])
            current_start = start
            current_chars = segment_chars
        else:
            current_chars += segment_chars
    chunks.append(annotated[current_start:])
    return chunks


# ---------------------------------------------------------------------------
# Selection
# ---------------------------------------------------------------------------


@dataclass
class Selection:
    modules: set[str] = field(default_factory=set)
    include_tests: bool = False
    include_fixtures: bool = False
    include_meta: bool = False
    outline: bool = False
    outline_deps: bool = False
    line_numbers: str = "anchors"
    grep: str | None = None
    files: list[str] = field(default_factory=list)
    pathspecs: list[str] = field(default_factory=list)
    changed: bool = False
    since: str | None = None
    diff: bool = False
    split_large: bool = True
    no_agents: bool = False
    dry_run: bool = False
    size: str = DEFAULT_SIZE
    max_chars: int | None = None
    preset_name: str | None = None

    def budget(self) -> int:
        return self.max_chars or SIZE_BUDGETS[self.size]

    def size_label(self) -> str:
        return "custom" if self.max_chars else self.size.upper()

    def has_content(self) -> bool:
        return bool(
            self.modules
            or self.files
            or self.pathspecs
            or self.grep
            or self.changed
            or self.since
        )


def kind_allowed(kind: str, selection: Selection) -> bool:
    if kind in {"integration-test", "unit-test"}:
        return selection.include_tests
    if kind in {"fixture", "replay"}:
        return selection.include_fixtures
    if kind == "meta":
        return selection.include_meta
    return True


def resolve_explicit_files(all_paths: list[str], requested: list[str]) -> list[str]:
    resolved: list[str] = []
    for raw in requested:
        wanted = raw.replace("\\", "/")
        while wanted.startswith("./"):
            wanted = wanted[2:]
        if wanted in all_paths:
            resolved.append(wanted)
            continue
        candidates = [
            path
            for path in all_paths
            if path.endswith("/" + wanted) or path == wanted
        ]
        if len(candidates) == 1:
            resolved.append(candidates[0])
            continue
        if not candidates:
            raise RuntimeError(f"找不到檔案: {raw}")
        raise RuntimeError(
            f"檔案名稱不明確: {raw}（候選: {', '.join(candidates)}）"
        )
    return resolved


def grep_hits(text: str, pattern: re.Pattern[str]) -> list[int]:
    return [number for number, line in enumerate(text.splitlines(), start=1) if pattern.search(line)]


def select_entries(
    entries: list[SourceEntry],
    selection: Selection,
    changed_paths: list[str] | None,
) -> tuple[list[SourceEntry], dict[str, str], dict[str, list[int]]]:
    explicit = set(selection.files)
    changed = set(changed_paths or [])
    pattern: re.Pattern[str] | None = None
    if selection.grep:
        try:
            pattern = re.compile(selection.grep, re.IGNORECASE)
        except re.error as exc:
            raise RuntimeError(f"無效的 grep 樣式: {exc}") from exc

    selected: list[SourceEntry] = []
    reasons: dict[str, str] = {}
    hits: dict[str, list[int]] = {}
    explicit_mode = bool(selection.files or selection.pathspecs)
    for entry in entries:
        path = entry.relative_path
        is_explicit = path in explicit or any(
            fnmatch.fnmatchcase(path, spec) for spec in selection.pathspecs
        )
        if selection.modules:
            if entry.module not in selection.modules and not is_explicit:
                reasons[path] = f"未勾選模組: {entry.module}"
                continue
        elif explicit_mode and not is_explicit and not selection.changed:
            reasons[path] = "未在 --files/--pathspec 中"
            continue
        if selection.changed and path not in changed and not is_explicit:
            reasons[path] = "未變更"
            continue
        if pattern is not None:
            found = grep_hits(entry.text, pattern)
            if not found and not is_explicit:
                reasons[path] = "grep 未命中"
                continue
        if not is_explicit and not kind_allowed(entry.kind, selection):
            reasons[path] = f"未開啟 kind: {entry.kind}"
            continue
        if pattern is not None:
            hits[path] = found
        selected.append(entry)

    if not selection.no_agents and selected:
        present = {entry.relative_path for entry in selected}
        by_path = {entry.relative_path: entry for entry in entries}
        covered_modules = {entry.module for entry in selected} | selection.modules
        candidates = ["AGENTS.md"]
        candidates.extend(
            f"momoji/src/{module}/AGENTS.md" for module in sorted(covered_modules)
        )
        for agents_path in candidates:
            if agents_path in present:
                continue
            agents_entry = by_path.get(agents_path)
            if agents_entry is not None:
                selected.append(agents_entry)
                present.add(agents_path)
    selected.sort(
        key=lambda entry: (
            MODULE_ORDER.index(entry.module) if entry.module in MODULE_ORDER else 99,
            entry.relative_path,
        )
    )
    return selected, reasons, hits


class DependencyHints(Counter[str]):
    """Cross-module reference counts with `test_only` targets marked.

    Subclasses Counter so existing `hints[module]` / `most_common()`
    callers keep working; `test_only` holds targets whose references all
    lie in stripped `#[cfg(test)]` code (see dependency_hints).
    """

    def __init__(self, *args, test_only: set[str] | None = None) -> None:
        super().__init__(*args)
        self.test_only: set[str] = set(test_only or ())


def _crate_module_names(code: str) -> set[str]:
    """First segments of `crate::` paths in masked code.

    `code` has comments/strings/literals blanked out by the caller.
    """
    identifier = r"[A-Za-z_][A-Za-z0-9_]*"
    normal_re = re.compile(r"\bcrate::(" + identifier + r")")
    group_re = re.compile(r"\bcrate::\{")
    names: set[str] = set()
    group_spans: list[tuple[int, int]] = []
    for match in group_re.finditer(code):
        opening = match.end() - 1
        closing = match_bracket(code, [True] * len(code), opening)
        group_spans.append((match.start(), closing + 1))
        # Split only on top-level commas: in
        # `crate::{foo::{bar, input}, writer}` the inner `input` belongs
        # to `foo`, not to `crate` itself.
        inner = code[opening + 1 : closing]
        parts: list[str] = []
        depth = 0
        part_start = 0
        for position, character in enumerate(inner):
            if character == "{":
                depth += 1
            elif character == "}":
                depth -= 1
            elif character == "," and depth == 0:
                parts.append(inner[part_start:position])
                part_start = position + 1
        parts.append(inner[part_start:])
        for part in parts:
            first = re.match(identifier, part.strip())
            if first:
                names.add(first.group(0))
    for match in normal_re.finditer(code):
        if any(start <= match.start() < end for start, end in group_spans):
            continue
        names.add(match.group(1))
    return names


def dependency_hints(
    entries: list[SourceEntry],
    selected_modules: set[str],
    include_tests: bool = False,
) -> DependencyHints:
    """Count per-file `crate::<module>` references from selected modules.

    A target is marked in `test_only` when every counted reference
    disappears after `strip_inline_tests` -- i.e. it occurs only in
    `#[cfg(test)]` code that packing strips away, so suggesting it as a
    companion module would mislead bundle readers. Classification reuses
    the stripper itself, so attribute-only removals whose target (and
    reference) is kept, and `#[cfg(not(test))]` items, stay non-test-only.
    With `include_tests=True` nothing is stripped, so nothing is test-only.
    """
    mapping = {
        "main": "core",
        "lib": "core",
    }
    known = set(MODULE_ORDER)
    counts = DependencyHints()
    prod_counts: Counter[str] = Counter()

    def targets_for(names: set[str], source_module: str) -> set[str]:
        targets: set[str] = set()
        for name in names:
            target = mapping.get(name, name)
            if (
                target in known
                and target != source_module
                and target not in selected_modules
            ):
                targets.add(target)
        return targets

    def masked_code(text: str) -> str:
        mask = rust_code_mask(text)
        return "".join(
            character if visible else " "
            for character, visible in zip(text, mask)
        )

    for entry in entries:
        if entry.kind not in MODULE_SOURCE_KINDS or entry.module not in selected_modules:
            continue
        # Without `include_tests`, standalone unit-test files are stripped
        # from the bundle and must not contribute hints at all.
        if entry.kind == "unit-test" and not include_tests:
            continue
        targets = targets_for(
            _crate_module_names(masked_code(entry.text)), entry.module
        )
        if not targets:
            continue
        for target in targets:
            counts[target] += 1
        if include_tests or language_for(entry.relative_path) != "rust":
            for target in targets:
                prod_counts[target] += 1
            continue
        stripped_targets = targets_for(
            _crate_module_names(masked_code(strip_inline_tests(entry.text))),
            entry.module,
        )
        for target in stripped_targets:
            prod_counts[target] += 1
    if not include_tests:
        counts.test_only = {
            target for target in counts if not prod_counts[target]
        }
    return counts


def format_dependency_hint(
    module: str, count: int, test_only: bool = False
) -> str:
    if test_only:
        return f"{module}({count}, test-only)"
    return f"{module}({count})"


def format_dependency_hints(hints: Counter[str]) -> str:
    test_only = getattr(hints, "test_only", set())
    return ", ".join(
        format_dependency_hint(name, count, name in test_only)
        for name, count in hints.most_common()
    )


# ---------------------------------------------------------------------------
# Presets
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class Preset:
    description: str
    modules: tuple[str, ...] | str = ()
    files: tuple[str, ...] = ()
    include_tests: bool = False
    include_fixtures: bool = False
    include_meta: bool = False
    outline: bool = False
    changed: bool = False
    diff: bool = False


PRESETS = {
    "arch": Preset(
        description=(
            "架構審核：17 個產品模組原始碼（去單元/整合測試）"
            "+ SSOT 文件、守門測試與建置設定"
        ),
        modules=(
            "kernel",
            "sys_util",
            "assets",
            "locale",
            "display",
            "hardware",
            "input",
            "bluetooth",
            "config",
            "render",
            "writer",
            "ime",
            "lexicon",
            "ui",
            "app",
            "runtime",
            "core",
        ),
        files=(
            "AGENTS.md",
            "docs/decisions.md",
            "docs/developer-map.md",
            "docs/environment.md",
            "docs/ime-mozc-oss-limitations.md",
            "docs/hardware/kobo-clara-bw.md",
            "docs/hardware/kobo-clara-bw-acceptance-matrix.md",
            "momoji/tests/arch_deps.rs",
            "momoji/tests/repo_hygiene/common.rs",
            "momoji/tests/repo_hygiene/deps_toolchain.rs",
            "momoji/tests/repo_hygiene/docs_scripts.rs",
            "momoji/tests/repo_hygiene/file_hygiene.rs",
            "momoji/tests/repo_hygiene/layer_guards.rs",
            "momoji/tests/repo_hygiene/main.rs",
            "momoji/tests/repo_hygiene/parser_tests_files.rs",
            "momoji/tests/repo_hygiene/parser_tests_source.rs",
            "momoji/tests/repo_hygiene/ratchets.rs",
            "momoji/tests/repo_hygiene/source_guards.rs",
            "xtask/src/main.rs",
            "xtask/src/verify.rs",
            "tests/support/src/rust_lex.rs",
            "Cargo.toml",
            "momoji/Cargo.toml",
            "xtask/Cargo.toml",
            "tests/support/Cargo.toml",
            "clippy.toml",
            "rust-toolchain.toml",
            ".cargo/config.toml",
            ".github/workflows/build-kobo.yml",
            ".gitattributes",
            ".gitignore",
        ),
    ),
    "bt-debug": Preset(
        description="藍牙除錯：bluetooth + input 與呼叫端檔案",
        modules=("bluetooth", "input"),
        files=(
            "momoji/src/app/keyboard/mod.rs",
            "momoji/src/ui/pairing_dialog.rs",
            "momoji/src/ui/overlay_menu/tab_bluetooth.rs",
        ),
    ),
    "ime": Preset(
        description="IME 除錯：ime 模組 + 鍵盤呼叫端",
        modules=("ime",),
        files=(
            "momoji/src/app/keyboard/mod.rs",
            "momoji/src/app/keyboard/ime_bridge.rs",
            "momoji/src/app/lexicon_adapter.rs",
        ),
    ),
    "display": Preset(
        description="顯示/硬體除錯：display + render + hardware + 硬體文件",
        modules=("display", "render", "hardware"),
        files=(
            "momoji/src/app/display/mod.rs",
            "momoji/src/app/display/scene.rs",
            "momoji/src/app/display/flush.rs",
            "docs/hardware/kobo-clara-bw.md",
        ),
    ),
    "writer": Preset(
        description="Writer 開發：writer + 字型與原稿視圖",
        modules=("writer",),
        files=(
            "momoji/src/render/font/mod.rs",
            "momoji/src/ui/writer_view/mod.rs",
            "momoji/src/app/display/frame_prep.rs",
        ),
    ),
    "review": Preset(
        description="Code review：工作區變更檔案全文 + git diff",
        changed=True,
        diff=True,
    ),
    "tests": Preset(
        description="測試/Fixtures/Replay 全打包",
        modules=("tests",),
        include_tests=True,
        include_fixtures=True,
    ),
}


def apply_preset(selection: Selection, modules: list[str], name: str) -> None:
    preset = PRESETS[name]
    if preset.modules == "all":
        selection.modules = set(modules)
    else:
        selection.modules = set(preset.modules)
    selection.files = list(preset.files)
    selection.include_tests = preset.include_tests
    selection.include_fixtures = preset.include_fixtures
    selection.include_meta = preset.include_meta
    selection.outline = preset.outline
    selection.changed = preset.changed
    selection.diff = preset.diff
    selection.preset_name = name


# ---------------------------------------------------------------------------
# Rendering
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class RenderedBlock:
    relative_path: str
    block: str
    lines: int
    chars: int
    start_line: int
    end_line: int


def render_entry(
    entry: SourceEntry, selection: Selection, forced_outline: bool = False
) -> list[RenderedBlock]:
    budget = selection.budget()
    is_rust = language_for(entry.relative_path) == "rust"
    dep_suffix = " (outline dep)" if forced_outline else ""

    annotated = annotate_lines(entry.text)
    transformed = False
    if is_rust and not selection.include_tests:
        stripped = strip_inline_tests_annotated(entry.text)
        transformed = len(stripped) != len(annotated) or any(
            orig is None for orig, _ in stripped
        )
        annotated = stripped
    if (
        (selection.outline or forced_outline)
        and entry.kind in MODULE_SOURCE_KINDS
        and is_rust
    ):
        outlined = outline_rust_annotated(annotated)
        transformed = transformed or outlined != annotated
        annotated = outlined

    def finish(
        lines: list[AnnotatedLine], suffix: str, split: bool
    ) -> RenderedBlock:
        numbered = lines
        if is_rust:
            numbered = apply_line_numbers(
                lines,
                selection.line_numbers,
                transformed=transformed,
                split=split,
                raw_lines=entry.raw_lines,
            )
        block = file_block(entry.relative_path, join_annotated(numbered), title_suffix=suffix)
        start, end = annotated_orig_range(lines, entry.raw_lines)
        return RenderedBlock(
            relative_path=entry.relative_path,
            block=block,
            lines=line_count(block),
            chars=len(block),
            start_line=start,
            end_line=end,
        )

    # Decide splitting on the fully numbered block: `--line-numbers all`
    # (or anchors) can push a plainly-fitting file over the budget.
    unsplit = finish(annotated, dep_suffix, False)
    if (
        not selection.split_large
        or len(unsplit.block) <= budget
        or entry.kind not in MODULE_SOURCE_KINDS
        or not is_rust
    ):
        return [unsplit]

    scale = 0.9 if selection.line_numbers == "all" else 0.97
    chunk_budget = max(500, int((budget - 800) * scale))
    chunks = _split_annotated_by_budget(annotated, chunk_budget)
    if len(chunks) <= 1:
        return [finish(annotated, dep_suffix, False)]

    merged: list[list[AnnotatedLine]] = []
    for chunk in chunks:
        if not any(orig is not None for orig, _ in chunk) and merged:
            merged[-1].extend(chunk)
        else:
            merged.append(chunk)

    rendered: list[RenderedBlock] = []
    for part, chunk in enumerate(merged, start=1):
        start, end = annotated_orig_range(chunk, entry.raw_lines)
        suffix = f" (part {part}/{len(merged)}, L{start}-L{end})"
        if forced_outline:
            suffix = f" (outline dep, part {part}/{len(merged)}, L{start}-L{end})"
        rendered.append(finish(chunk, suffix, True))
    return rendered


def diff_block(diff_text: str, label: str = "git diff HEAD") -> RenderedBlock | None:
    if not diff_text.strip():
        return None
    block = file_block(label, diff_text)
    return RenderedBlock(
        relative_path=label,
        block=block,
        lines=line_count(block),
        chars=len(block),
        start_line=1,
        end_line=line_count(diff_text),
    )


# ---------------------------------------------------------------------------
# Bundling
# ---------------------------------------------------------------------------


def bundle_header(
    part: int,
    parts: int,
    included_paths: list[str],
    scope_label: str,
    size_label: str,
    budget: int,
    head: str,
) -> str:
    total_text = f" ({part}/{parts})" if parts > 1 else ""
    header = (
        f"# Momoji — LLM Context Bundle [{scope_label}]{total_text}\n\n"
        f"> Generated by `pack_for_llm.py` at Git `{head}`; size {size_label} "
        f"(≤{budget:,} chars per part, CJK-aware est. tokens).\n"
        "> Do not edit this generated file. Cite files as `path:Lx-Ly`.\n"
        "> Rust line markers `// @L<n>` and `L<n>|` both refer to original-file line numbers.\n\n"
        "## Included files\n\n"
    )
    header += "".join(f"- {inline_code(path)}\n" for path in included_paths)
    if included_paths:
        header += "\n"
    header += "## File contents\n\n"
    return header


def split_bundles(
    blocks: list[RenderedBlock],
    budget: int,
    scope_label: str,
    size_label: str,
    head: str,
) -> list[list[RenderedBlock]]:
    bundles: list[list[RenderedBlock]] = []
    remaining = list(blocks)
    while remaining:
        count = 1
        while count < len(remaining):
            trial = remaining[: count + 1]
            header = bundle_header(
                999,
                999,
                [block.relative_path for block in trial],
                scope_label,
                size_label,
                budget,
                head,
            )
            if len(header) + sum(block.chars for block in trial) > budget:
                break
            count += 1
        bundles.append(remaining[:count])
        remaining = remaining[count:]
    return bundles


def output_prefix_for_selection(
    selection: Selection, all_modules: list[str]
) -> tuple[str, str, bool]:
    is_all = (
        selection.modules == set(all_modules)
        and not selection.files
        and not selection.pathspecs
        and not selection.grep
        and not selection.changed
        and not selection.since
    )
    size = selection.size_label()
    if selection.since:
        slug = re.sub(r"[^a-z0-9]+", "-", selection.since.lower()).strip("-")[:30]
        return (
            f"llm-context-since-{slug or 'ref'}-{size}",
            f"since:{selection.since}",
            False,
        )
    if selection.preset_name:
        return f"llm-context-{selection.preset_name}-{size}", selection.preset_name, False
    if is_all:
        return f"llm-context-all-{size}", "all", True
    if selection.grep:
        slug = re.sub(r"[^a-z0-9]+", "-", selection.grep.lower()).strip("-")[:24] or "grep"
        return f"llm-context-grep-{slug}-{size}", f"grep:{selection.grep}", False
    if selection.changed:
        return f"llm-context-changed-{size}", "changed", False
    if selection.modules:
        ordered = [module for module in all_modules if module in selection.modules]
        scope = "+".join(ordered)
        slug = "-".join(ordered) if len(ordered) <= 4 else f"{'-'.join(ordered[:3])}-plus{len(ordered) - 3}"
        return f"llm-context-{slug}-{size}", scope, False
    return f"llm-context-files-{size}", "files", False


def clean_stale_outputs(prefix: str, is_all: bool, clean_all: bool) -> None:
    stale: set[Path] = {OUTPUT_DIR / "llm-context.md"}
    if clean_all:
        stale.update(OUTPUT_DIR.glob("llm-context-*.md"))
    else:
        stale.update(OUTPUT_DIR.glob(f"{prefix}.md"))
        stale.update(OUTPUT_DIR.glob(f"{prefix}-[0-9]*.md"))
        if is_all:
            stale.update(OUTPUT_DIR.glob("llm-context-[0-9]*.md"))
            stale.update(
                {
                    OUTPUT_DIR / "llm-context-cargo-lock.md",
                    OUTPUT_DIR / "llm-context-third-party-notices.md",
                }
            )
    for path in stale:
        if path.is_file():
            path.unlink()


def compute_locations(
    header: str, blocks: list[RenderedBlock], bundle_name: str
) -> dict[str, list[tuple[str, int, int]]]:
    locations: dict[str, list[tuple[str, int, int]]] = defaultdict(list)
    current = line_count(header) + 1
    for block in blocks:
        end = current + block.lines - 1
        locations[block.relative_path].append((bundle_name, current, end))
        current = end + 1
    return dict(locations)


def _compress_lines(numbers: list[int]) -> str:
    """Compress line numbers into `L1-L5, L8` ranges."""
    if not numbers:
        return ""
    ranges: list[str] = []
    start = previous = numbers[0]
    for number in numbers[1:]:
        if number == previous + 1:
            previous = number
            continue
        ranges.append(f"L{start}" if start == previous else f"L{start}-L{previous}")
        start = previous = number
    ranges.append(f"L{start}" if start == previous else f"L{start}-L{previous}")
    return ", ".join(ranges)


def render_index(
    entries: list[SourceEntry],
    selected: list[SourceEntry],
    rendered_chars: int,
    rendered_tokens: int,
    locations: dict[str, list[tuple[str, int, int]]],
    omitted_reasons: dict[str, str],
    bundle_names: list[str],
    hints: Counter[str],
    grep_notes: dict[str, list[int]],
    outline_dep_paths: set[str],
    diff_label: str,
    head: str,
    budget: int,
) -> str:
    lines = [
        "# Momoji — LLM Context Index",
        "",
        f"> Generated by `pack_for_llm.py` at Git `{head}`; budget {budget:,} chars/part "
        "(CJK-aware est. tokens). Do not edit this generated file.",
        f"> Command: {inline_code('python3 pack_for_llm.py ' + shlex.join(sys.argv[1:] or ['(interactive)']))}",
        "",
    ]
    lines.extend(git_snapshot_lines())
    lines += [
        "## How to use",
        "",
        "1. Upload this INDEX first, then the bundles in order (`-001`, `-002`, …).",
        "2. Ask the model to cite `path:Lx-Ly`; line ranges below are block ranges.",
        "3. If a file is missing, rerun with `--files <path>`, `--include-tests`, "
        "`--include-fixtures` or `--include-meta`.",
        "",
        "## Bundles",
        "",
    ]
    for name in bundle_names:
        lines.append(f"- {inline_code(name)}")
    if not bundle_names:
        lines.append("- (none)")
    lines += [
        "",
        "## Summary",
        "",
        "| Kind | Files | Source lines | Source chars | Est. tokens |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    selected_stats = kind_stats(selected)
    for kind in sorted(selected_stats):
        files, source_lines, source_chars, source_tokens = selected_stats[kind]
        lines.append(
            f"| {KIND_LABELS.get(kind, kind)} | {files} | {source_lines:,} | "
            f"{source_chars:,} | {source_tokens:,} |"
        )
    total_files = sum(value[0] for value in selected_stats.values())
    total_lines = sum(value[1] for value in selected_stats.values())
    total_source_chars = sum(value[2] for value in selected_stats.values())
    total_source_tokens = sum(value[3] for value in selected_stats.values())
    lines.append(
        f"| **Total** | {total_files} | {total_lines:,} | "
        f"{total_source_chars:,} | {total_source_tokens:,} |"
    )
    lines += [
        "",
        f"Selected {len(selected)} files; source {total_source_chars:,} chars "
        f"(≈ {total_source_tokens:,} tokens), rendered {rendered_chars:,} chars "
        f"(≈ {rendered_tokens:,} tokens), "
        f"saved {max(0, total_source_chars - rendered_chars):,} chars.",
        "",
    ]
    if hints:
        lines += ["## Companion hints", ""]
        test_only = getattr(hints, "test_only", set())
        for module, count in hints.most_common():
            description = MODULE_DESCRIPTIONS.get(module, module)
            mark = ", test-only" if module in test_only else ""
            lines.append(
                f"- {inline_code(module)} ({count}{mark} cross-module references): {description}"
            )
        if test_only:
            lines.append(
                "- `test-only`: every reference is inside stripped "
                "`#[cfg(test)]` code; rerun with `--include-tests` to see it."
            )
        lines.append("- Add with `-m <module>` if the question crosses that boundary.")
        lines.append("")
    if grep_notes:
        lines += ["## Grep matches", ""]
        for path in sorted(grep_notes):
            numbers = grep_notes[path]
            lines.append(f"- {inline_code(path)}: {len(numbers)} lines ({_compress_lines(numbers)})")
        lines.append("")

    lines += ["## File directory", ""]
    all_paths = sorted({entry.relative_path for entry in entries} | set(omitted_reasons))
    for path in all_paths:
        if path in locations:
            ranges = "; ".join(
                f"{inline_code(name)} L{start}-L{end}"
                for name, start, end in locations[path]
            )
            suffix = " (outline dep)" if path in outline_dep_paths else ""
            lines.append(f"- {inline_code(path)} -> {ranges}{suffix}")
        else:
            reason = omitted_reasons.get(path, "未收錄")
            lines.append(f"- {inline_code(path)} -> 未收錄 ({reason})")
    for name, start, end in locations.get(diff_label, []):
        lines.append(
            f"- {inline_code(diff_label)} -> {inline_code(name)} L{start}-L{end}"
        )
    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Packing
# ---------------------------------------------------------------------------


def _print_dry_run(
    rendered: list[tuple[Path, str, str, list[RenderedBlock]]],
    blocks: list[RenderedBlock],
    budget: int,
) -> None:
    print(
        f"Dry run: {len(rendered)} bundle(s), budget {budget:,} chars/part; "
        "target/ was not modified."
    )
    for path, _, content, _ in rendered:
        print(
            f"- {path.name}: {len(content):,} chars "
            f"≈ {estimate_tokens(content):,} tokens"
        )
    texts: dict[str, str] = defaultdict(str)
    for block in blocks:
        texts[block.relative_path] += block.block
    ranked = sorted(
        ((len(text), path, estimate_tokens(text)) for path, text in texts.items()),
        reverse=True,
    )[:5]
    if ranked:
        print("Top 5 files by size:")
        for chars, path, tokens in ranked:
            print(f"- {path}: {chars:,} chars ≈ {tokens:,} tokens")


def pack_selection(
    entries: list[SourceEntry],
    all_modules: list[str],
    selection: Selection,
    skipped: dict[str, int],
    omitted_items: list[tuple[str, str]],
    clean_all: bool,
) -> int:
    head = git_head()
    budget = selection.budget()
    omitted_reasons: dict[str, str] = {path: reason for path, reason in omitted_items}

    changed_paths: list[str] | None = None
    untracked: list[str] = []
    diff_reference = "HEAD"
    if selection.since:
        diff_reference = selection.since
        changed_paths = git_diff_names(selection.since)
        if ".." not in selection.since:
            untracked = git_untracked_files()
            changed_paths = sorted(set(changed_paths) | set(untracked))
        selection.changed = True
    elif selection.changed:
        changed_paths = git_changed_files()
        untracked = git_untracked_files()
    if selection.changed and not changed_paths:
        scope = f" --since {selection.since}" if selection.since else ""
        raise RuntimeError(f"目前沒有可打包的變更{scope}。")

    present = {entry.relative_path for entry in entries}
    for relative_path in untracked:
        if relative_path in present:
            continue
        if relative_path in EXCLUDED_FILES:
            omitted_reasons[relative_path] = "excluded tool"
            continue
        extra_entry, reason = load_entry(relative_path)
        if reason is not None:
            omitted_reasons[relative_path] = reason
        else:
            entries.append(extra_entry)
            present.add(relative_path)

    selection.files = resolve_explicit_files(
        [entry.relative_path for entry in entries], selection.files
    )
    selected, selection_reasons, grep_notes = select_entries(
        entries, selection, changed_paths
    )
    omitted_reasons.update(selection_reasons)
    known_paths = {entry.relative_path for entry in entries}
    for path in changed_paths or []:
        if path not in known_paths and path not in omitted_reasons:
            omitted_reasons[path] = "已刪除或不存在"

    if not selected and not selection.diff:
        raise RuntimeError(
            "沒有可打包的檔案；請確認模組、kind 開關（--include-tests/--include-fixtures/--include-meta）或 --grep。"
        )

    outline_dep_paths: set[str] = set()
    if selection.outline_deps:
        selected_paths = {entry.relative_path for entry in selected}
        hints = dependency_hints(
            entries,
            {entry.module for entry in selected},
            include_tests=selection.include_tests,
        )
        for module in hints:
            # Stripped test-only refs must not pull in outline deps.
            if module in hints.test_only:
                continue
            for entry in entries:
                if (
                    entry.module == module
                    and entry.kind == "source"
                    and entry.relative_path.endswith(".rs")
                    and entry.relative_path not in selected_paths
                ):
                    selected.append(entry)
                    outline_dep_paths.add(entry.relative_path)
                    selected_paths.add(entry.relative_path)
        selected.sort(
            key=lambda entry: (
                MODULE_ORDER.index(entry.module) if entry.module in MODULE_ORDER else 99,
                entry.relative_path,
            )
        )

    blocks: list[RenderedBlock] = []
    diff_label = f"git diff {diff_reference}"
    if selection.diff:
        diff_text = git_diff_text(
            sorted(changed_paths) if changed_paths else None, diff_reference
        )
        rendered_diff = diff_block(diff_text, diff_label)
        if rendered_diff:
            blocks.append(rendered_diff)
        elif selection.changed:
            omitted_reasons[diff_label] = "無 diff 內容（可能只有未追蹤檔案）"
    for entry in selected:
        blocks.extend(
            render_entry(
                entry, selection, forced_outline=entry.relative_path in outline_dep_paths
            )
        )

    prefix, scope_label, is_all = output_prefix_for_selection(selection, all_modules)
    size_label = selection.size_label()
    bundles = split_bundles(blocks, budget, scope_label, size_label, head)
    parts = len(bundles)

    part_paths: list[Path] = []
    for part in range(1, parts + 1):
        if parts == 1:
            part_paths.append(OUTPUT_DIR / f"{prefix}.md")
        else:
            part_paths.append(OUTPUT_DIR / f"{prefix}-{part:03d}.md")

    rendered_bundles: list[tuple[Path, str, str, list[RenderedBlock]]] = []
    for part, (bundle, path) in enumerate(zip(bundles, part_paths), start=1):
        header = bundle_header(
            part,
            parts,
            [block.relative_path for block in bundle],
            scope_label,
            size_label,
            budget,
            head,
        )
        content = header + "".join(block.block for block in bundle)
        if len(content) > budget and len(bundle) > 1:
            raise RuntimeError(
                f"內部錯誤：{path.name} 超過 {budget:,} 字元預算 ({len(content):,})。"
            )
        rendered_bundles.append((path, header, content, bundle))

    if selection.dry_run:
        _print_dry_run(rendered_bundles, blocks, budget)
        return 0

    OUTPUT_DIR.mkdir(parents=True, exist_ok=True)
    clean_stale_outputs(prefix, is_all, clean_all)

    locations: dict[str, list[tuple[str, int, int]]] = {}
    written: list[Path] = []
    for path, header, content, bundle in rendered_bundles:
        for name, ranges in compute_locations(header, bundle, path.name).items():
            locations.setdefault(name, []).extend(ranges)
        path.write_text(content, encoding="utf-8", newline="\n")
        written.append(path)

    index_name = f"{prefix}-{INDEX_NAME}.md"
    index_path = OUTPUT_DIR / index_name
    rendered_tokens = sum(estimate_tokens(block.block) for block in blocks)
    index_text = render_index(
        entries,
        selected,
        sum(block.chars for block in blocks),
        rendered_tokens,
        locations,
        omitted_reasons,
        [path.name for path in part_paths],
        dependency_hints(
            entries,
            {entry.module for entry in selected},
            include_tests=selection.include_tests,
        ),
        grep_notes,
        outline_dep_paths,
        diff_label,
        head,
        budget,
    )
    index_path.write_text(index_text, encoding="utf-8", newline="\n")
    written.insert(0, index_path)

    print(
        f"Packed {len(selected)} files [{scope_label}]"
        f"{' + diff' if selection.diff else ''} into {parts} bundle(s) "
        f"({budget:,} chars/part) under {OUTPUT_DIR.relative_to(ROOT)}."
    )
    for output_path in written:
        print(f"- {output_path.relative_to(ROOT)}")
    if grep_notes:
        total_hits = sum(len(hits) for hits in grep_notes.values())
        print(f"grep: {len(grep_notes)} files / {total_hits} matching lines.")
    if skipped:
        summary = ", ".join(f"{count} {reason}" for reason, count in sorted(skipped.items()))
        print(f"Skipped: {summary}.", file=sys.stderr)
    return 0


# ---------------------------------------------------------------------------
# Interactive menu
# ---------------------------------------------------------------------------


def format_chars(chars: int, tokens: int) -> str:
    return f"{chars:,} chars ≈ {tokens:,} tokens"


def print_menu(
    modules: list[str],
    stats: dict[str, tuple[int, int, int, int]],
    kinds: dict[str, tuple[int, int, int, int]],
    selection: Selection,
    hints: Counter[str],
) -> None:
    total_files = sum(value[0] for value in stats.values())
    total_lines = sum(value[1] for value in stats.values())
    total_chars = sum(value[2] for value in stats.values())
    total_tokens = sum(value[3] for value in stats.values())
    print("\n=== Momoji LLM Context 打包選項 ===")
    print(
        f"  [0] 全部 (all)   — {total_files:2d} files, {total_lines:6,d} lines, "
        f"{format_chars(total_chars, total_tokens)}"
    )
    print("  --- 個別模組（可複選）---")
    for index, module in enumerate(modules, start=1):
        mark = "x" if module in selection.modules else " "
        files, lines, chars, tokens = stats[module]
        desc = MODULE_DESCRIPTIONS.get(module, "")
        print(
            f"  [{mark}] {index:2d}. {module:<10s} "
            f"({files:2d} files, {lines:5,d} lines, {tokens:6,d} tokens)  {desc}"
        )
    print("  --- 檔案類型 ---")
    for kind in sorted(kinds):
        files, lines, chars, tokens = kinds[kind]
        print(
            f"    {kind:<17s} {files:3d} files {lines:6,d} lines {tokens:6,d} tokens"
        )
    print("  --- 開關 ---")
    print(
        f"  tests={'on' if selection.include_tests else 'off'} "
        f"fixtures={'on' if selection.include_fixtures else 'off'} "
        f"meta={'on' if selection.include_meta else 'off'} "
        f"outline={'on' if selection.outline else 'off'} "
        f"outline-deps={'on' if selection.outline_deps else 'off'} "
        f"line-numbers={selection.line_numbers} "
        f"size={selection.size.upper()} ({selection.budget():,} chars) "
        f"grep={selection.grep or '(none)'}"
    )
    if hints:
        print(f"  相依提示: {format_dependency_hints(hints)}")
    print(
        "  指令: t/f/m/o/u 切換, n 行號模式, s 尺寸, g [樣式] grep, p [preset], "
        "d 相依提示, c 清除, 0 全選, Enter 打包, q 離開"
    )


def parse_toggle_tokens(raw: str, modules: list[str]) -> tuple[bool, set[str], list[str]]:
    tokens = [token for token in re.split(r"[\s,]+", raw.strip()) if token]
    toggled: set[str] = set()
    invalid: list[str] = []
    for token in tokens:
        lower = token.lower()
        if lower in {"0", "a", "all"}:
            return True, set(), []
        range_match = re.fullmatch(r"(\d+)-(\d+)", token)
        if range_match:
            start, end = int(range_match.group(1)), int(range_match.group(2))
            if 1 <= start <= len(modules) and 1 <= end <= len(modules):
                for index in range(min(start, end), max(start, end) + 1):
                    toggled.add(modules[index - 1])
                continue
            invalid.append(token)
            continue
        if token.isdigit():
            index = int(token)
            if 1 <= index <= len(modules):
                toggled.add(modules[index - 1])
            else:
                invalid.append(token)
            continue
        if lower in modules:
            toggled.add(lower)
            continue
        invalid.append(token)
    return False, toggled, invalid


def prompt_selection(
    modules: list[str],
    stats: dict[str, tuple[int, int, int, int]],
    kinds: dict[str, tuple[int, int, int, int]],
    entries: list[SourceEntry],
    selection: Selection,
) -> Selection | None:
    while True:
        print_menu(
            modules,
            stats,
            kinds,
            selection,
            dependency_hints(
                entries, selection.modules, include_tests=selection.include_tests
            ),
        )
        try:
            answer = input("> ").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            return None
        if not answer:
            if selection.has_content():
                return selection
            print("尚未勾選任何模組，請輸入 0（全部）或模組編號。")
            continue
        lower = answer.lower()
        first, _, rest = answer.partition(" ")
        command = first.lower()
        if command in {"q", "quit", "exit"}:
            return None
        if command in {"c", "clear"}:
            selection.modules.clear()
            continue
        if command == "t":
            selection.include_tests = not selection.include_tests
            continue
        if command == "f":
            selection.include_fixtures = not selection.include_fixtures
            continue
        if command == "m":
            selection.include_meta = not selection.include_meta
            continue
        if command == "o":
            selection.outline = not selection.outline
            continue
        if command == "u":
            selection.outline_deps = not selection.outline_deps
            continue
        if command == "n":
            order = list(LINE_NUMBER_MODES)
            selection.line_numbers = order[
                (order.index(selection.line_numbers) + 1) % len(order)
            ]
            continue
        if command == "s":
            order = ["s", "m", "l"]
            selection.size = order[(order.index(selection.size) + 1) % len(order)]
            selection.max_chars = None
            continue
        if command == "g":
            if rest.strip():
                selection.grep = rest.strip()
            else:
                try:
                    pattern = input("grep 樣式（空白清除）> ").strip()
                except (EOFError, KeyboardInterrupt):
                    print()
                    return None
                selection.grep = pattern or None
            continue
        if command == "d":
            hints = dependency_hints(
                entries, selection.modules, include_tests=selection.include_tests
            )
            if hints:
                print("  相依提示: " + format_dependency_hints(hints))
            else:
                print("  沒有跨模組相依提示。")
            continue
        if command == "p":
            name = rest.strip()
            if not name:
                print("  可用 preset: " + ", ".join(PRESETS))
                try:
                    name = input("preset 名稱（空白取消）> ").strip()
                except (EOFError, KeyboardInterrupt):
                    print()
                    return None
            if not name:
                continue
            if name not in PRESETS:
                print(f"  未知 preset: {name}")
                continue
            apply_preset(selection, modules, name)
            print(f"  已套用 preset: {name} ({PRESETS[name].description})")
            continue
        select_all, toggled, invalid = parse_toggle_tokens(answer, modules)
        if select_all:
            selection.modules = set(modules)
            continue
        if invalid:
            print(f"無效的選項: {', '.join(invalid)}")
        for module in toggled:
            if module in selection.modules:
                selection.modules.remove(module)
            else:
                selection.modules.add(module)


# ---------------------------------------------------------------------------
# Zip mode
# ---------------------------------------------------------------------------

# Flags that are either meaningful with --zip or already implied by it.
ZIP_COMPATIBLE = {
    "zip", "changed", "since", "dry_run", "diff", "all", "everything",
    "include_tests", "include_fixtures", "include_meta",
}


def module_doc(relative_path: str, data: bytes) -> str:
    """Return the first non-empty `//!` line of a Rust file, if any."""
    if not relative_path.endswith(".rs"):
        return ""
    for line in data.decode("utf-8", errors="replace").splitlines():
        if line.startswith("//!") and line[3:].strip():
            return line[3:].strip()
    return ""


def pack_zip(args: argparse.Namespace) -> int:
    """Zip the working tree unmodified, for chats that can unzip and search.

    Unread files cost no context there, so nothing is stripped or split.
    """
    unsupported = [
        "--" + name.replace("_", "-")
        for name, value in vars(args).items()
        if name not in ZIP_COMPATIBLE and value not in (None, False, [])
    ]
    if unsupported:
        raise RuntimeError(f"--zip 不支援: {', '.join(unsupported)}")

    delta = bool(args.changed or args.since)
    reference = args.since or "HEAD"
    is_range = ".." in reference
    untracked = set() if is_range else set(git_untracked_files())
    names = set(tracked_files()) | untracked
    if delta:
        names &= set(git_diff_names(reference)) | untracked

    included: list[tuple[str, bytes]] = []
    omitted: list[tuple[str, str]] = []
    for name in sorted(names):
        path = ROOT / name
        if any(part in SKIPPED_DIRECTORIES for part in PurePosixPath(name).parts[:-1]):
            omitted.append((name, "generated directory"))
        elif path.is_symlink():
            omitted.append((name, "symbolic link"))
        elif not path.is_file():
            omitted.append((name, "missing file"))
        elif not path.resolve().is_relative_to(ROOT):
            omitted.append((name, "path outside repository"))
        else:
            included.append((name, path.read_bytes()))
    diff_text = git_diff_text(None, reference)
    if delta and not included and not diff_text.strip():
        raise RuntimeError("目前沒有可打包的變更。")

    present = {classify(name)[0] for name, _ in included}
    lines = ["# Momoji — 打包索引", "", "> 檔案原樣打包（測試沒剝、沒切分），行號就是真實行號。"]
    if delta:
        lines.append(f"> 增量包：只含相對 {inline_code(reference)} 有變動的檔案。")
    lines.append("")
    lines.extend(git_snapshot_lines())
    zip_modules = [module for module in MODULE_ORDER if module in present]
    zip_modules.extend(sorted(present - set(zip_modules)))
    lines += ["## 模組", ""]
    lines += [
        f"- {inline_code(module)}：{MODULE_DESCRIPTIONS.get(module, module)}"
        for module in zip_modules
    ]
    lines += ["", "## 檔案", ""]
    for name, data in included:
        size = f"binary {len(data):,} B" if b"\0" in data else f"{len(data.splitlines()):,} 行"
        note = "（未追蹤）" if name in untracked else ""
        doc = module_doc(name, data)
        lines.append(f"- {inline_code(name)} {size}{note}" + (f" — {doc}" if doc else ""))
    if omitted:
        lines += ["", "## 沒打包", ""]
        lines += [f"- {inline_code(name)} ({reason})" for name, reason in omitted]

    dirty = "-dirty" if _git(["status", "--porcelain"]).strip() else ""
    zip_path = OUTPUT_DIR / f"momoji-{git_head()}{dirty}{'-delta' if delta else ''}.zip"
    total = sum(len(data) for _, data in included)
    print(
        f"{'Dry run: ' if args.dry_run else ''}{len(included)} files, "
        f"{total:,} bytes -> {zip_path.relative_to(ROOT)}"
    )
    for name, _ in included:
        if name in untracked:
            print(f"  未追蹤，也打包了: {name}")
    if args.dry_run:
        return 0

    OUTPUT_DIR.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("00-INDEX.md", "\n".join(lines) + "\n")
        if diff_text.strip():
            archive.writestr("changes.diff", diff_text)
        for name, _ in included:
            archive.write(ROOT / name, name)
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "將 Momoji 專案的 Git 追蹤文字檔打包為供 LLM 使用的 Markdown 脈絡檔。"
            "預設依字元預算分卷、剝除內嵌 #[cfg(test)]、並產生 INDEX。"
        )
    )
    parser.add_argument("-a", "--all", action="store_true", help="打包全部模組（預設 kind 開關）。")
    parser.add_argument(
        "-m",
        "--modules",
        nargs="+",
        metavar="MOD",
        help="指定模組（支援空白或逗號分隔，例如 -m ime writer）。",
    )
    parser.add_argument("-l", "--list", action="store_true", help="列出模組、kind 統計與 preset 後離開。")
    parser.add_argument("--clean", action="store_true", help="打包前清除 target/ 下所有舊的 llm-context-*.md。")
    parser.add_argument("--preset", choices=sorted(PRESETS), help="套用預設集（見 --list）。")
    parser.add_argument("--files", nargs="+", metavar="PATH", help="明確納入的檔案（無視模組與 kind 開關）。")
    parser.add_argument("--pathspec", action="append", default=[], metavar="GLOB", help="以 glob 納入檔案（可重複）。")
    parser.add_argument("--grep", metavar="REGEX", help="只打包命中樣式的檔案，並在 INDEX 記錄命中行。")
    parser.add_argument("--include-tests", action="store_true", help="保留內嵌 #[cfg(test)]、單元測試與整合測試。")
    parser.add_argument("--include-fixtures", action="store_true", help="包含 tests fixtures 與 replay 資料。")
    parser.add_argument("--include-meta", action="store_true", help="包含 LICENSE、Cargo.lock 等 Meta 檔。")
    parser.add_argument("--everything", action="store_true", help="全部模組 + 全部 kind（舊 -a 行為）。")
    parser.add_argument("--outline", action="store_true", help="Rust 原始碼只保留簽名與結構。")
    parser.add_argument(
        "--outline-deps",
        action="store_true",
        help="把 1-hop 相依模組的 .rs 檔以 outline 方式附帶打包。",
    )
    parser.add_argument(
        "--line-numbers",
        choices=list(LINE_NUMBER_MODES),
        default=None,
        help="Rust 行號標記：none / anchors（預設）/ all。",
    )
    parser.add_argument("--no-split-large", action="store_true", help="不要依 item 邊界切分超大檔案。")
    parser.add_argument("--no-agents", action="store_true", help="不要自動附帶 AGENTS.md 指引。")
    parser.add_argument("--changed", action="store_true", help="只打包工作區變更（含未追蹤）檔案。")
    parser.add_argument(
        "--since",
        metavar="GIT_REF",
        help="打包自 GIT_REF 起的變更（支援 main..HEAD；工作區模式會含未追蹤檔）。",
    )
    parser.add_argument("--diff", action="store_true", help="額外嵌入 git diff（HEAD 或 --since 的 ref）。")
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="完整計算但不清理、不寫入 target/；印出每卷大小與前 5 大檔案。",
    )
    parser.add_argument(
        "--size",
        choices=sorted(SIZE_BUDGETS),
        default=None,
        help="單包字元預算：s=230k, m=460k（預設）, l=920k。",
    )
    parser.add_argument("--max-chars", type=int, metavar="N", help="自訂單包字元預算（覆寫 --size）。")
    parser.add_argument(
        "--zip",
        action="store_true",
        help="工作區原樣打包成單一 zip（給能解壓搜尋的對話）；可搭配 --changed / --since / --dry-run。",
    )
    return parser.parse_args(argv)


def initial_selection(
    args: argparse.Namespace, modules: list[str]
) -> tuple[Selection, bool]:
    selection = Selection()
    if args.preset:
        apply_preset(selection, modules, args.preset)
    if args.size:
        selection.size = args.size
    if args.max_chars:
        selection.max_chars = args.max_chars
    if args.include_tests:
        selection.include_tests = True
    if args.include_fixtures:
        selection.include_fixtures = True
    if args.include_meta:
        selection.include_meta = True
    if args.outline:
        selection.outline = True
    if args.outline_deps:
        selection.outline_deps = True
    if args.line_numbers:
        selection.line_numbers = args.line_numbers
    if args.no_split_large:
        selection.split_large = False
    if args.no_agents:
        selection.no_agents = True
    if args.grep:
        selection.grep = args.grep
    if args.files:
        selection.files.extend(args.files)
    if args.pathspec:
        selection.pathspecs.extend(args.pathspec)
    if args.changed:
        selection.changed = True
    if args.since:
        selection.since = args.since
        selection.changed = True
    if args.diff:
        selection.diff = True
    if args.dry_run:
        selection.dry_run = True
    if args.everything:
        selection.modules = set(modules)
        selection.include_tests = True
        selection.include_fixtures = True
        selection.include_meta = True
    if args.all:
        selection.modules = set(modules)
    if args.modules:
        requested: list[str] = []
        for raw in args.modules:
            for item in raw.split(","):
                name = item.strip().lower()
                if name:
                    requested.append(name)
        if "all" in requested:
            selection.modules = set(modules)
        else:
            unknown = [name for name in requested if name not in modules]
            if unknown:
                raise RuntimeError(
                    f"未知的模組: {', '.join(unknown)}。可用模組: {', '.join(modules)}"
                )
            selection.modules = set(requested)

    explicit_mode = any(
        [
            args.all,
            args.modules,
            args.files,
            args.pathspec,
            args.grep,
            args.changed,
            args.since,
            args.everything,
            args.preset,
        ]
    )
    return selection, not explicit_mode


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.zip:
        return pack_zip(args)
    entries, skipped, omitted_items = collect_entries()
    modules = ordered_modules(entries)
    stats = module_stats(entries, modules)
    kinds = kind_stats(entries)

    if args.list:
        print_menu(modules, stats, kinds, Selection(), Counter())
        print("\n=== Presets ===")
        known_paths = {entry.relative_path for entry in entries} | {
            path for path, _ in omitted_items
        }
        for name, preset in PRESETS.items():
            print(f"  {name:<10s} {preset.description}")
            missing = [path for path in preset.files if path not in known_paths]
            if missing:
                print(f"    [WARN] preset {name} 含不存在路徑: {', '.join(missing)}")
        print()
        return 0

    selection, needs_prompt = initial_selection(args, modules)
    if needs_prompt:
        prompted = prompt_selection(modules, stats, kinds, entries, selection)
        if prompted is None:
            print("已取消打包。")
            return 0
        selection = prompted

    return pack_selection(
        entries,
        modules,
        selection,
        skipped,
        omitted_items,
        clean_all=args.clean,
    )


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (OSError, RuntimeError) as exc:
        print(f"Error: {exc}", file=sys.stderr)
        raise SystemExit(1) from exc