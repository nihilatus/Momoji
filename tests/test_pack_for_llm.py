import contextlib
import io
import re
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

import pack_for_llm as pf  # noqa: E402


def make_entry(
    path: str, text: str, module: str = "app", kind: str = "source"
) -> pf.SourceEntry:
    return pf.SourceEntry(
        relative_path=path,
        module=module,
        kind=kind,
        topic="",
        text=text,
        raw_lines=pf.line_count(text),
        chars=len(text),
    )


def make_block(path: str, chars: int) -> pf.RenderedBlock:
    block = path + "x" * max(0, chars - len(path))
    return pf.RenderedBlock(
        relative_path=path,
        block=block,
        lines=1,
        chars=len(block),
        start_line=1,
        end_line=1,
    )


class RustMaskTests(unittest.TestCase):
    def test_nested_comment_raw_string_and_literals(self):
        text = (
            "/* outer /* inner */ still */\n"
            'let raw = r#"{ not code }"#;\n'
            'let byte = b"bytes { }";\n'
            "let ch = '{';\n"
            "let code = 1;\n"
        )
        mask = pf.rust_code_mask(text)
        comment = text.index("/* outer")
        self.assertFalse(mask[comment])
        self.assertFalse(mask[text.index("still")])
        self.assertFalse(mask[text.index("r#")])
        self.assertFalse(mask[text.index('b"')])
        self.assertFalse(mask[text.index("'{'")])
        self.assertTrue(mask[text.index("let code")])
        code_only = "".join(c if m else " " for c, m in zip(text, mask))
        self.assertNotIn("{ not code }", code_only)

    def test_char_literal_brace_does_not_change_depth(self):
        text = "fn a() { let c = '}'; }\n"
        mask = pf.rust_code_mask(text)
        balance = sum(
            1 if c == "{" else -1 for c, m in zip(text, mask) if m and c in "{}"
        )
        self.assertEqual(balance, 0)


class StripInlineTests(unittest.TestCase):
    def test_mod_tests_removed(self):
        source = (
            "fn before() {}\n\n"
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\n"
            "fn after() {}\n"
        )
        output = pf.strip_inline_tests(source)
        self.assertNotIn("fn t()", output)
        self.assertNotIn("mod tests {", output)
        self.assertIn("fn before", output)
        self.assertIn("fn after", output)
        self.assertIn("omitted", output)

    def test_not_test_is_kept(self):
        source = "#[cfg(not(test))]\nfn real() {}\n#[cfg(test)]\nfn fake() {}\n"
        output = pf.strip_inline_tests(source)
        self.assertIn("fn real", output)
        self.assertNotIn("fn fake", output)

    def test_non_item_attribute_keeps_target(self):
        source = "struct S {\n    x: u8,\n    #[cfg(test)]\n    y: u8,\n}\n"
        output = pf.strip_inline_tests(source)
        self.assertIn("y: u8", output)
        self.assertIn("attribute (target kept)", output)
        self.assertEqual(output.count("{"), output.count("}"))

    def test_inner_attribute_top_level(self):
        source = "#![cfg(test)]\nfn a() {}\nfn b() {}\n"
        output = pf.strip_inline_tests(source)
        self.assertNotIn("fn a", output)
        self.assertNotIn("fn b", output)
        self.assertIn("inner #![cfg(test)]", output)

    def test_inner_attribute_inside_module(self):
        source = "mod tests {\n#![cfg(test)]\nfn a() {}\n}\nfn b() {}\n"
        output = pf.strip_inline_tests(source)
        self.assertNotIn("fn a", output)
        self.assertIn("fn b", output)
        self.assertEqual(output.count("{"), output.count("}"))

    def test_macro_rules_removed(self):
        source = (
            "#[cfg(test)]\nmacro_rules! helper {\n    () => {};\n}\n"
            "fn kept() {}\n"
        )
        output = pf.strip_inline_tests(source)
        self.assertNotIn("macro_rules! helper", output)
        self.assertIn("fn kept", output)

    def test_attribute_group_does_not_merge_inner_and_outer(self):
        cases = [
            (
                "#![allow(dead_code)]\n#[cfg(test)]\nfn f() {}\n",
                ["#![allow(dead_code)]"],
            ),
            (
                "#[allow(dead_code)]\n#![cfg(test)]\nfn f() {}\n",
                ["#[allow(dead_code)]"],
            ),
        ]
        for source, expected in cases:
            with self.subTest(source=source):
                end, attributes = pf.attribute_group(
                    source, pf.rust_code_mask(source), 0
                )
                self.assertEqual(attributes, expected)
                self.assertEqual(end, len(expected[0]))

    def test_attribute_group_merges_same_kind_attributes(self):
        cases = [
            (
                "#[derive(Debug)]\n#[cfg(test)]\nfn f() {}\n",
                ["#[derive(Debug)]", "#[cfg(test)]"],
            ),
            (
                "#![allow(dead_code)]\n#![cfg(test)]\nfn f() {}\n",
                ["#![allow(dead_code)]", "#![cfg(test)]"],
            ),
        ]
        for source, expected in cases:
            with self.subTest(source=source):
                _, attributes = pf.attribute_group(
                    source, pf.rust_code_mask(source), 0
                )
                self.assertEqual(attributes, expected)

    def test_inner_allow_kept_when_outer_cfg_test_follows(self):
        source = (
            "#![allow(dead_code)]\n"
            "#[cfg(test)]\n"
            "fn fake() {}\n"
            "fn real() {}\n"
        )
        output = pf.strip_inline_tests(source)
        self.assertIn("#![allow(dead_code)]", output)
        self.assertNotIn("fn fake", output)
        self.assertIn("fn real", output)

    def test_cfg_test_const_unsafe_fn_removed(self):
        for source_text in (
            "pub const unsafe fn f() {}\n",
            'pub const unsafe extern "C" fn f() {}\n',
        ):
            with self.subTest(source=source_text):
                self.assertEqual(
                    pf.item_keyword(
                        source_text, pf.rust_code_mask(source_text), 0
                    ),
                    "fn",
                )
        source = (
            "#[cfg(test)]\n"
            "pub const unsafe fn fake() {\n"
            "    body();\n"
            "}\n"
            "fn real() {}\n"
        )
        output = pf.strip_inline_tests(source)
        self.assertNotIn("fn fake", output)
        self.assertNotIn("body()", output)
        self.assertIn("fn real", output)


class OutlineTests(unittest.TestCase):
    def test_const_fn(self):
        source = "pub const fn answer() -> u8 {\n    42\n}\n"
        output = pf.outline_rust(source)
        self.assertIn("pub const fn answer() -> u8 {", output)
        self.assertNotIn("42", output)
        self.assertEqual(output.count("{"), output.count("}"))

    def test_async_unsafe_fn(self):
        source = "pub async unsafe fn run() {\n    work().await;\n}\n"
        output = pf.outline_rust(source)
        self.assertIn("pub async unsafe fn run() {", output)
        self.assertNotIn("work()", output)

    def test_const_unsafe_fn(self):
        source = (
            "pub const unsafe fn dangerous() {\n    body();\n}\n"
            'pub const unsafe extern "C" fn also_dangerous() {\n'
            "    other_body();\n"
            "}\n"
        )
        output = pf.outline_rust(source)
        self.assertIn("pub const unsafe fn dangerous() {", output)
        self.assertIn('pub const unsafe extern "C" fn also_dangerous() {', output)
        self.assertNotIn("body()", output)
        self.assertNotIn("other_body()", output)
        self.assertEqual(output.count("{"), output.count("}"))

    def test_extern_fn_and_block(self):
        source = (
            'extern "C" fn callback() {\n    body();\n}\n'
            'extern "C" {\n    fn ffi();\n}\n'
        )
        output = pf.outline_rust(source)
        self.assertIn('extern "C" fn callback() {', output)
        self.assertNotIn("body()", output)
        self.assertIn("fn ffi();", output)

    def test_macro_rules_outline(self):
        source = "macro_rules! make {\n    () => { 1 };\n}\n"
        output = pf.outline_rust(source)
        self.assertIn("macro_rules! make {", output)
        self.assertNotIn("=> { 1 }", output)

    def test_nested_impl_and_trait(self):
        source = (
            "impl Foo {\n"
            "    fn a(&self) -> u8 {\n        1\n    }\n"
            "    fn b(&self) {\n        self.a();\n    }\n"
            "}\n"
            "trait Bar {\n"
            "    fn required(&self);\n"
            "    fn provided(&self) -> u8 {\n        2\n    }\n"
            "}\n"
        )
        output = pf.outline_rust(source)
        for signature in (
            "impl Foo {",
            "fn a(&self) -> u8 {",
            "fn b(&self) {",
            "trait Bar {",
            "fn required(&self);",
            "fn provided(&self) -> u8 {",
        ):
            self.assertIn(signature, output)
        self.assertNotIn("self.a();", output)
        self.assertEqual(output.count("{"), output.count("}"))


class DependencyHintTests(unittest.TestCase):
    def test_normal_group_and_ignored_context(self):
        entries = [
            make_entry("app/a.rs", "use crate::ime::controller::X;\n", module="app"),
            make_entry(
                "app/b.rs",
                "use crate::{writer, ui::menu};\n",
                module="app",
            ),
            make_entry(
                "app/c.rs",
                '// crate::render is a comment\nlet s = "crate::render";\n',
                module="app",
            ),
        ]
        hints = pf.dependency_hints(entries, {"app"})
        self.assertEqual(hints["ime"], 1)
        self.assertEqual(hints["writer"], 1)
        self.assertEqual(hints["ui"], 1)
        self.assertEqual(hints["render"], 0)

    def test_selected_modules_are_excluded(self):
        entries = [make_entry("app/a.rs", "use crate::ime::X;\n", module="app")]
        hints = pf.dependency_hints(entries, {"app", "ime"})
        self.assertEqual(hints["ime"], 0)

    def test_nested_group_imports_only_top_level(self):
        entries = [
            make_entry(
                "app/a.rs",
                "use crate::{foo::{bar, input}, writer};\n",
                module="app",
            ),
            make_entry(
                "app/b.rs",
                "use crate::{foo::{input, ime}, ui};\n",
                module="app",
            ),
        ]
        hints = pf.dependency_hints(entries, {"app"})
        self.assertEqual(hints["writer"], 1)
        self.assertEqual(hints["ui"], 1)
        # `input`/`ime` are nested under `foo`, not top-level `crate::` items.
        self.assertEqual(hints["input"], 0)
        self.assertEqual(hints["ime"], 0)

    def test_only_in_stripped_cfg_test_is_marked(self):
        entries = [
            make_entry(
                "app/a.rs",
                "use crate::ime::X;\n"
                "#[cfg(test)]\n"
                "mod tests {\n    use crate::render::Y;\n}\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"})
        self.assertEqual(hints["ime"], 1)
        self.assertEqual(hints["render"], 1)
        self.assertEqual(hints.test_only, {"render"})
        self.assertIn("render(1, test-only)", pf.format_dependency_hints(hints))
        self.assertIn("ime(1)", pf.format_dependency_hints(hints))

    def test_group_import_inside_cfg_test_is_test_only(self):
        entries = [
            make_entry(
                "app/a.rs",
                "#[cfg(test)]\nuse crate::{render, ui};\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"})
        self.assertEqual(hints["render"], 1)
        self.assertEqual(hints["ui"], 1)
        self.assertEqual(hints.test_only, {"render", "ui"})

    def test_mixed_prod_and_test_refs_are_not_test_only(self):
        entries = [
            make_entry(
                "app/a.rs",
                "use crate::render::X;\n"
                "#[cfg(test)]\nmod tests { use crate::render::Y; }\n",
                module="app",
            ),
            make_entry(
                "app/b.rs",
                "#[cfg(test)]\nuse crate::render::Z;\n",
                module="app",
            ),
        ]
        hints = pf.dependency_hints(entries, {"app"})
        # One prod-bearing file plus one test-only file: overall not test-only.
        self.assertEqual(hints["render"], 2)
        self.assertEqual(hints.test_only, set())

    def test_include_tests_disables_test_only_marking(self):
        entries = [
            make_entry(
                "app/a.rs",
                "#[cfg(test)]\nuse crate::render::X;\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"}, include_tests=True)
        self.assertEqual(hints["render"], 1)
        self.assertEqual(hints.test_only, set())
        self.assertEqual(pf.format_dependency_hints(hints), "render(1)")

    def test_kept_refs_are_not_test_only(self):
        cases = [
            # #[cfg(not(test))] items are kept by the stripper.
            "#[cfg(not(test))]\nuse crate::render::X;\n",
            # Attribute-only removal keeps the target (and its reference).
            "struct S {\n    #[cfg(test)]\n    y: crate::render::Foo,\n}\n",
        ]
        for source in cases:
            with self.subTest(source=source):
                entries = [make_entry("app/a.rs", source, module="app")]
                hints = pf.dependency_hints(entries, {"app"})
                self.assertEqual(hints["render"], 1)
                self.assertEqual(hints.test_only, set())

    def test_inner_cfg_test_file_refs_are_test_only(self):
        entries = [
            make_entry(
                "app/a.rs",
                "#![cfg(test)]\nuse crate::render::X;\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"})
        self.assertEqual(hints["render"], 1)
        self.assertEqual(hints.test_only, {"render"})

    def test_plain_counter_formats_without_test_only(self):
        hints = pf.Counter({"render": 2})
        self.assertEqual(pf.format_dependency_hints(hints), "render(2)")

    def test_menu_marks_test_only(self):
        entries = [
            make_entry(
                "app/a.rs",
                "#[cfg(test)]\nuse crate::render::X;\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"})
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            pf.print_menu(
                ["app"],
                {"app": (1, 1, 10, 3)},
                {},
                pf.Selection(modules={"app"}),
                hints,
            )
        self.assertIn("render(1, test-only)", output.getvalue())

    def test_index_marks_test_only_and_explains(self):
        entries = [
            make_entry(
                "app/a.rs",
                "#[cfg(test)]\nuse crate::render::X;\n",
                module="app",
            )
        ]
        hints = pf.dependency_hints(entries, {"app"})
        with mock.patch.object(pf, "git_snapshot_lines", return_value=[]):
            index = pf.render_index(
                [], [], 0, 0, {}, {}, [], hints, {}, set(), "git diff HEAD", "h", 1000
            )
        self.assertIn("`render` (1, test-only cross-module references)", index)
        self.assertIn("stripped `#[cfg(test)]` code", index)
        self.assertIn("--include-tests", index)

    def test_outline_deps_skips_test_only_unless_tests_included(self):
        def run(include_tests: bool) -> str:
            entries = [
                make_entry(
                    "app/a.rs",
                    "#[cfg(test)]\nuse crate::render::X;\nfn real() {}\n",
                    module="app",
                ),
                make_entry(
                    "render/b.rs", "pub fn r() {}\n", module="render"
                ),
            ]
            selection = pf.Selection(
                modules={"app"},
                include_tests=include_tests,
                outline_deps=True,
                dry_run=True,
            )
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                pf.pack_selection(
                    entries, ["app", "render"], selection, {}, [], False
                )
            return output.getvalue()

        self.assertNotIn("render/b.rs", run(False))
        self.assertIn("render/b.rs", run(True))


class SplitBundleTests(unittest.TestCase):
    def test_near_budget_uses_safe_header_bound(self):
        blocks = [make_block("a.rs", 100), make_block("b.rs", 100)]
        head, scope, size = "h", "x", "S"
        small = len(pf.bundle_header(1, 1, ["a.rs", "b.rs"], scope, size, 0, head))
        big = len(pf.bundle_header(999, 999, ["a.rs", "b.rs"], scope, size, 0, head))
        self.assertGreater(big, small)
        budget = small + 205
        self.assertGreater(big + 200, budget)
        bundles = pf.split_bundles(blocks, budget, scope, size, head)
        self.assertEqual(len(bundles), 2)
        for part, bundle in enumerate(bundles, start=1):
            header = pf.bundle_header(
                part,
                len(bundles),
                [block.relative_path for block in bundle],
                scope,
                size,
                budget,
                head,
            )
            self.assertLessEqual(len(header) + sum(b.chars for b in bundle), budget)


class SelectEntryTests(unittest.TestCase):
    def test_changed_does_not_filter_explicit_files(self):
        entries = [
            make_entry("a.rs", "fn a() {}\n"),
            make_entry("b.rs", "fn b() {}\n"),
            make_entry("c.rs", "fn c() {}\n"),
        ]
        selection = pf.Selection(files=["a.rs"], changed=True)
        selected, _, _ = pf.select_entries(entries, selection, ["b.rs"])
        paths = {entry.relative_path for entry in selected}
        self.assertIn("a.rs", paths)
        self.assertIn("b.rs", paths)
        self.assertNotIn("c.rs", paths)

    def test_agents_md_root_and_module_auto_added(self):
        entries = [
            make_entry("momoji/src/app/main.rs", "fn main() {}\n", module="app"),
            make_entry("AGENTS.md", "# root\n", module="docs", kind="instruction"),
            make_entry(
                "momoji/src/app/AGENTS.md", "# app\n", module="app", kind="instruction"
            ),
        ]
        selection = pf.Selection(modules={"app"})
        selected, _, _ = pf.select_entries(entries, selection, None)
        paths = {entry.relative_path for entry in selected}
        self.assertIn("AGENTS.md", paths)
        self.assertIn("momoji/src/app/AGENTS.md", paths)

    def test_untracked_extra_path_is_collected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "tracked.rs").write_text("fn tracked() {}\n", encoding="utf-8")
            (root / "new.rs").write_text("fn new() {}\n", encoding="utf-8")
            with mock.patch.object(pf, "ROOT", root), mock.patch.object(
                pf, "tracked_files", return_value=["tracked.rs"]
            ):
                entries, skipped, omitted = pf.collect_entries(extra_paths=["new.rs"])
            paths = {entry.relative_path for entry in entries}
            self.assertEqual(paths, {"tracked.rs", "new.rs"})
            self.assertEqual(skipped, {})
            self.assertEqual(omitted, [])


class TokenEstimateTests(unittest.TestCase):
    def test_ascii_vs_cjk(self):
        self.assertEqual(pf.estimate_tokens("hello world"), 3)
        self.assertEqual(pf.estimate_tokens("日本語"), 4)
        self.assertEqual(pf.estimate_tokens("a日"), 1)
        self.assertGreater(
            pf.estimate_tokens("日本語"), pf.estimate_tokens("abc")
        )


class LineNumberTests(unittest.TestCase):
    SOURCE = (
        "".join(f"fn f{i}() {{\n    let x = {i};\n}}\n" for i in range(1, 16))
        + "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n"
        + "".join(f"fn g{i}() {{}}\n" for i in range(1, 6))
    )

    def render(self, mode: str) -> str:
        entry = make_entry("momoji/src/app/demo.rs", self.SOURCE)
        selection = pf.Selection(line_numbers=mode)
        blocks = pf.render_entry(entry, selection)
        return "\n".join(block.block for block in blocks)

    def test_all_mode_tracks_original_lines(self):
        text = self.render("all")
        prefixed = [
            int(value)
            for value in re.findall(r"^L\s*(\d+)\| ", text, flags=re.M)
        ]
        self.assertTrue(prefixed)
        self.assertEqual(prefixed, sorted(prefixed))
        placeholder = re.search(
            r"omitted \d+ lines of #\[cfg\(test\)\] code \(orig L(\d+)-L(\d+)\)",
            text,
        )
        self.assertIsNotNone(placeholder)
        end = int(placeholder.group(2))
        after = [value for value in prefixed if value > end]
        self.assertTrue(after)
        self.assertEqual(after[0], end + 1)

    def test_anchors_mode_marks_after_placeholder_and_every_25(self):
        text = self.render("anchors")
        anchors = [int(value) for value in re.findall(r"// @L(\d+)", text)]
        self.assertTrue(anchors)
        self.assertTrue(any(b - a >= 25 for a, b in zip(anchors, anchors[1:])))
        end = int(
            re.search(
                r"omitted \d+ lines of #\[cfg\(test\)\] code \(orig L\d+-L(\d+)\)",
                text,
            ).group(1)
        )
        self.assertIn(end + 1, anchors)

    def test_none_mode_has_no_markers(self):
        text = self.render("none")
        self.assertNotIn("// @L", text)
        self.assertIsNone(re.search(r"^L\s*\d+\| ", text, flags=re.M))

    def test_short_file_gets_no_anchors(self):
        entry = make_entry("momoji/src/app/short.rs", "fn a() {}\nfn b() {}\n")
        blocks = pf.render_entry(entry, pf.Selection(line_numbers="anchors"))
        text = "".join(block.block for block in blocks)
        self.assertNotIn("// @L", text)

    def test_anchors_after_consecutive_placeholders(self):
        annotated = [
            (1, "fn a() {}\n"),
            (None, "// [pack_for_llm] omitted 1\n"),
            (None, "// [pack_for_llm] omitted 2\n"),
            (50, "fn b() {}\n"),
        ]
        output = pf.apply_line_numbers(
            annotated, "anchors", transformed=True, split=False, raw_lines=100
        )
        lines = [line for _, line in output]
        # The anchor must come after both placeholders, not between them.
        self.assertEqual(
            lines,
            [
                "fn a() {}\n",
                "// [pack_for_llm] omitted 1\n",
                "// [pack_for_llm] omitted 2\n",
                "// @L50\n",
                "fn b() {}\n",
            ],
        )

    def test_anchor_not_inserted_inside_string_raw_string_or_comment(self):
        cases = [
            (
                "multiline string",
                [
                    (1, 'let s = "abc\n'),
                    (None, "// placeholder\n"),
                    (2, "def\n"),
                    (3, 'ghi";\n'),
                    (4, "fn after() {}\n"),
                ],
                "// @L2\n",
            ),
            (
                "raw string",
                [
                    (1, 'let s = r#"abc\n'),
                    (None, "// placeholder\n"),
                    (2, "def\n"),
                    (3, 'ghi"#;\n'),
                    (4, "fn after() {}\n"),
                ],
                "// @L2\n",
            ),
            (
                "block comment",
                [
                    (1, "/* start\n"),
                    (None, "// placeholder\n"),
                    (2, "middle\n"),
                    (3, "end */\n"),
                    (4, "fn after() {}\n"),
                ],
                "// @L2\n",
            ),
        ]
        for name, annotated, forbidden_anchor in cases:
            with self.subTest(name=name):
                output = pf.apply_line_numbers(
                    annotated, "anchors", transformed=True, split=False, raw_lines=100
                )
                lines = [line for _, line in output]
                self.assertNotIn(forbidden_anchor, lines)
                # Delayed to the first safe code line, with that line's orig.
                self.assertLess(lines.index("// @L4\n"), lines.index("fn after() {}\n"))
                self.assertEqual(lines.index("// @L4\n") + 1, lines.index("fn after() {}\n"))

    def test_interval_anchor_delayed_until_safe_code_line(self):
        annotated = [
            (1, 'let s = "abc\n'),
            (30, "def\n"),
            (31, 'ghi";\n'),
            (32, "fn after() {}\n"),
        ]
        output = pf.apply_line_numbers(
            annotated, "anchors", transformed=True, split=False, raw_lines=100
        )
        lines = [line for _, line in output]
        self.assertNotIn("// @L30\n", lines)
        self.assertEqual(
            lines,
            [
                'let s = "abc\n',
                "def\n",
                'ghi";\n',
                "// @L32\n",
                "fn after() {}\n",
            ],
        )

    def test_all_mode_numbered_length_triggers_split(self):
        source = "".join(
            f"fn f{i}() {{\n    let x = {i};\n}}\n" for i in range(40)
        )
        entry = make_entry("momoji/src/app/demo.rs", source)
        plain_len = len(pf.file_block(entry.relative_path, source))
        # `L{orig:4d}| ` adds 7 chars per line in `all` mode.
        numbered_len = plain_len + 7 * pf.line_count(source)
        budget = (plain_len + numbered_len) // 2
        self.assertLess(plain_len, budget)
        self.assertLess(budget, numbered_len)
        blocks = pf.render_entry(
            entry, pf.Selection(line_numbers="all", max_chars=budget)
        )
        self.assertGreater(len(blocks), 1)
        for block in blocks:
            self.assertLessEqual(block.chars, budget)

    def test_bundle_header_notes_line_markers_refer_to_original_lines(self):
        header = pf.bundle_header(1, 1, ["a.rs"], "x", "M", 1000, "h")
        self.assertIn("// @L<n>", header)
        self.assertIn("L<n>|", header)
        self.assertIn("original-file line numbers", header)


class ClassifyAndArchPresetTests(unittest.TestCase):
    def test_classify_standalone_unit_test_files(self):
        cases = {
            "momoji/src/sys_util/tests.rs": ("sys_util", "unit-test", ""),
            "momoji/src/ui/writer_view/tests.rs": (
                "ui",
                "unit-test",
                "writer_view",
            ),
            "momoji/src/writer/layout/tests/layout.rs": (
                "writer",
                "unit-test",
                "layout/tests",
            ),
            "momoji/src/ime/tests/viterbi_dp.rs": (
                "ime",
                "unit-test",
                "tests",
            ),
            "xtask/src/sim/tests.rs": ("xtask", "unit-test", "src/sim"),
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual(pf.classify(path), expected)

    def test_classify_production_and_integration_files_unchanged(self):
        cases = {
            "momoji/src/writer/layout/model.rs": ("writer", "source", "layout"),
            # "tests" as a substring of a file name is not a test directory.
            "momoji/src/app/contest.rs": ("app", "source", ""),
            "momoji/src/config.rs": ("config", "source", ""),
            "momoji/src/lib.rs": ("core", "source", ""),
            "momoji/tests/arch_deps.rs": ("tests", "integration-test", ""),
            "tests/support/src/rust_lex.rs": ("tests", "integration-test", "support"),
            "xtask/src/verify.rs": ("xtask", "source", "src"),
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.assertEqual(pf.classify(path), expected)

    def test_unit_test_kind_gated_by_include_tests_but_explicit_wins(self):
        entries = [
            make_entry("momoji/src/writer/mod.rs", "pub fn w() {}\n", module="writer"),
            make_entry(
                "momoji/src/writer/tests.rs",
                "#[test] fn t() {}\n",
                module="writer",
                kind="unit-test",
            ),
        ]

        def selected_paths(selection):
            selected, _, _ = pf.select_entries(entries, selection, None)
            return {entry.relative_path for entry in selected}

        self.assertEqual(
            selected_paths(pf.Selection(modules={"writer"})),
            {"momoji/src/writer/mod.rs"},
        )
        self.assertEqual(
            selected_paths(
                pf.Selection(modules={"writer"}, include_tests=True)
            ),
            {"momoji/src/writer/mod.rs", "momoji/src/writer/tests.rs"},
        )
        # An explicit --files entry bypasses the kind gate, like other kinds.
        self.assertEqual(
            selected_paths(
                pf.Selection(
                    modules={"writer"},
                    files=["momoji/src/writer/tests.rs"],
                )
            ),
            {"momoji/src/writer/mod.rs", "momoji/src/writer/tests.rs"},
        )

    def test_arch_preset_files_exist(self):
        for path in pf.PRESETS["arch"].files:
            with self.subTest(path=path):
                self.assertTrue((ROOT / path).is_file(), path)

    def test_arch_preset_includes_all_repo_hygiene_guard_files(self):
        on_disk = {
            f"momoji/tests/repo_hygiene/{path.name}"
            for path in (ROOT / "momoji/tests/repo_hygiene").glob("*.rs")
        }
        self.assertLessEqual(on_disk, set(pf.PRESETS["arch"].files))

    def test_unit_test_file_keeps_outline_and_dependency_behaviour(self):
        source = (
            "use crate::render::Canvas;\n"
            "fn helper() {\n    let x = 1;\n}\n"
        )
        test_entry = make_entry(
            "momoji/src/app/tests/helper.rs",
            source,
            module="app",
            kind="unit-test",
        )
        # Explicitly included unit-test files still obey --outline.
        blocks = pf.render_entry(
            test_entry,
            pf.Selection(
                files=[test_entry.relative_path],
                include_tests=True,
                outline=True,
            ),
        )
        text = "".join(block.block for block in blocks)
        self.assertIn("// …", text)
        self.assertIn("fn helper()", text)

        # Test-only references stay out of hints unless tests are included.
        prod_entry = make_entry(
            "momoji/src/app/mod.rs",
            "use crate::ime::Foo;\n",
            module="app",
        )
        entries = [prod_entry, test_entry]
        excluded = pf.dependency_hints(entries, {"app"}, include_tests=False)
        self.assertEqual(set(excluded), {"ime"})
        included = pf.dependency_hints(entries, {"app"}, include_tests=True)
        self.assertEqual(set(included), {"ime", "render"})

    def test_arch_preset_selects_guards_and_ssot_not_unit_tests_or_logs(self):
        entries = []
        for path in pf.PRESETS["arch"].files:
            module, kind, _ = pf.classify(path)
            entries.append(make_entry(path, "x\n", module=module, kind=kind))
        extra = [
            ("momoji/src/writer/mod.rs", "writer", "source"),
            ("momoji/src/writer/tests.rs", "writer", "unit-test"),
            ("momoji/src/ui/writer_view/tests.rs", "ui", "unit-test"),
            (
                "docs/hardware/logs/2026-01-01_root-shell_example.md",
                "docs",
                "doc",
            ),
            ("xtask/src/ime_eval.rs", "xtask", "source"),
            ("tests/fixtures/ime/eval_corpus.tsv", "tests", "fixture"),
            ("momoji/tests/app_replay.rs", "tests", "integration-test"),
        ]
        for path, module, kind in extra:
            entries.append(make_entry(path, "x\n", module=module, kind=kind))

        selection = pf.Selection()
        pf.apply_preset(selection, list(pf.MODULE_ORDER), "arch")
        self.assertEqual(
            selection.modules,
            set(pf.MODULE_ORDER) - {"docs", "tests", "xtask"},
        )
        self.assertFalse(selection.include_tests)
        self.assertFalse(selection.include_fixtures)
        self.assertFalse(selection.include_meta)
        self.assertFalse(selection.outline)

        selected, _, _ = pf.select_entries(entries, selection, None)
        paths = {entry.relative_path for entry in selected}
        for expected in (
            "AGENTS.md",
            "docs/decisions.md",
            "docs/developer-map.md",
            "docs/environment.md",
            "docs/ime-mozc-oss-limitations.md",
            "docs/hardware/kobo-clara-bw.md",
            "docs/hardware/kobo-clara-bw-acceptance-matrix.md",
            "momoji/tests/arch_deps.rs",
            "momoji/tests/repo_hygiene/main.rs",
            "momoji/tests/repo_hygiene/source_guards.rs",
            "xtask/src/main.rs",
            "xtask/src/verify.rs",
            "tests/support/src/rust_lex.rs",
            "rust-toolchain.toml",
            ".github/workflows/build-kobo.yml",
            ".gitattributes",
            ".gitignore",
            "momoji/src/writer/mod.rs",
        ):
            self.assertIn(expected, paths)
        for excluded in (
            "momoji/src/writer/tests.rs",
            "momoji/src/ui/writer_view/tests.rs",
            "docs/hardware/logs/2026-01-01_root-shell_example.md",
            "xtask/src/ime_eval.rs",
            "tests/fixtures/ime/eval_corpus.tsv",
            "momoji/tests/app_replay.rs",
        ):
            self.assertNotIn(excluded, paths)


if __name__ == "__main__":
    unittest.main()
