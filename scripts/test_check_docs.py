#!/usr/bin/env python3
"""Self-tests for ``scripts/check_docs.py``.

Run from the repository root:

    python3 scripts/test_check_docs.py

Each test builds a throwaway Markdown tree under the system temporary directory,
so the repository is never touched. The suite covers inline, reference-style and
raw HTML links, anchors, the handbook and ADR indexes, the ``PLAN/`` warning and
``--strict`` behaviour, the ``AGENTS.md`` size limits, ignored code examples and
Git-aware file discovery.
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import shutil
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("check_docs.py")
SPEC = importlib.util.spec_from_file_location("check_docs", SCRIPT)
check_docs = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(check_docs)


def write(root: Path, relative: str, text: str) -> Path:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def make_tree(root: Path) -> None:
    write(root, "AGENTS.md", "# Agent map\n\nSee [docs](docs/README.md).\n")
    write(root, "docs/README.md", "# Docs\n\n- [Page](01-page.md)\n- [Decisions](decisions/README.md)\n")
    write(root, "docs/01-page.md", "# Page\n\nText.\n")
    write(root, "docs/decisions/README.md", "# ADR index\n\n| [0001](0001-test.md) |\n")
    write(root, "docs/decisions/0001-test.md", "# 0001 — Test\n\n**Status:** Accepted\n")


def run_check(root: Path, strict: bool = False):
    checker = check_docs.Checker(root, strict=strict)
    with contextlib.redirect_stdout(io.StringIO()):
        code = checker.run()
    return checker, code


class CheckDocsTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory(prefix="terra-check-docs-")
        self.root = Path(self.temporary.name)
        make_tree(self.root)

    def tearDown(self) -> None:
        self.temporary.cleanup()

    def test_clean_tree_passes(self) -> None:
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)
        self.assertEqual(checker.errors, [])

    def test_reference_and_html_links_resolve(self) -> None:
        write(
            self.root,
            "docs/01-page.md",
            "# Page\n\n"
            "A [full reference][home], [collapsed][], [shortcut], "
            '<a href="README.md#docs">html</a> and <img src="01-page.md">.\n\n'
            "[home]: README.md\n"
            "[collapsed]: 01-page.md\n"
            "[shortcut]: 01-page.md\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)

    def test_broken_reference_and_html_targets_fail(self) -> None:
        write(
            self.root,
            "docs/01-page.md",
            "# Page\n\n[bad][missing] <a href='no-such.md'>bad</a>\n\n"
            "[missing]: no-such.md\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 1)
        messages = "\n".join(checker.errors)
        self.assertIn("no-such.md", messages)
        self.assertGreaterEqual(len(checker.errors), 2, messages)

    def test_broken_anchor_fails(self) -> None:
        write(self.root, "docs/01-page.md", "# Page\n\n[bad](01-page.md#missing)\n")
        checker, code = run_check(self.root)
        self.assertEqual(code, 1)
        self.assertIn("anchor not found", "\n".join(checker.errors))

    def test_setext_headings_and_single_quoted_html_anchor_resolve(self) -> None:
        write(
            self.root,
            "docs/01-page.md",
            "Title\n=====\n\nSub\n---\n\n"
            "<a name='custom'></a>\n\n"
            "[title](01-page.md#title) [sub](01-page.md#sub) "
            "[custom](01-page.md#custom)\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)

    def test_duplicate_heading_anchor_resolves(self) -> None:
        write(
            self.root,
            "docs/01-page.md",
            "# Page\n\n## Repeat\n\n## Repeat\n\n[second](01-page.md#repeat-1)\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)

    def test_code_examples_are_ignored(self) -> None:
        write(
            self.root,
            "docs/01-page.md",
            "# Page\n\n```sh\n[x](no-such.md)\n```\n\n"
            "Inline `[x](no-such.md)` is an example.\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)

    def test_unindexed_docs_page_is_detected(self) -> None:
        write(self.root, "docs/02-extra.md", "# Extra\n")
        checker, code = run_check(self.root)
        self.assertEqual(code, 1)
        self.assertIn("docs page is not indexed", "\n".join(checker.errors))

        write(
            self.root,
            "docs/README.md",
            "# Docs\n\n- [Page](01-page.md)\n- [Extra](02-extra.md)\n"
            "- [Decisions](decisions/README.md)\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)

    def test_unindexed_adr_is_detected(self) -> None:
        write(self.root, "docs/decisions/0002-extra.md", "# 0002 — Extra\n")
        checker, code = run_check(self.root)
        self.assertEqual(code, 1)
        self.assertIn("ADR is not indexed", "\n".join(checker.errors))

    def test_plan_links_warn_by_default_and_fail_strict(self) -> None:
        write(
            self.root,
            "docs/README.md",
            "# Docs\n\n- [Page](01-page.md)\n- [Decisions](decisions/README.md)\n"
            "- [Plan](../PLAN/missing.md)\n",
        )
        checker, code = run_check(self.root)
        self.assertEqual(code, 0)
        self.assertEqual(checker.errors, [])
        self.assertEqual(len(checker.warnings), 1, checker.warnings)

        checker, code = run_check(self.root, strict=True)
        self.assertEqual(code, 1)
        self.assertIn("PLAN/missing.md", "\n".join(checker.errors))

    def test_agents_size_warns_at_151_and_fails_at_201(self) -> None:
        body = "# Agent map\n\nSee [docs](docs/README.md).\n"
        write(self.root, "AGENTS.md", body + "line\n" * (151 - len(body.splitlines())))
        checker, code = run_check(self.root)
        self.assertEqual(code, 0, checker.errors)
        self.assertIn("exceeds the 150-line warning", "\n".join(checker.warnings))

        write(self.root, "AGENTS.md", body + "line\n" * (201 - len(body.splitlines())))
        checker, code = run_check(self.root)
        self.assertEqual(code, 1)
        self.assertIn("exceeds the 200-line limit", "\n".join(checker.errors))

    def test_walk_fallback_prunes_build_directories(self) -> None:
        write(self.root, "build/generated/bad.md", "[x](no-such.md)\n")
        files = {path.relative_to(self.root).as_posix() for path in check_docs.walk_markdown(self.root)}
        self.assertNotIn("build/generated/bad.md", files)
        self.assertIn("docs/README.md", files)

    @unittest.skipUnless(shutil.which("git"), "git is not installed")
    def test_git_discovery_respects_gitignore(self) -> None:
        write(self.root, ".gitignore", "generated/\n")
        write(self.root, "generated/bad.md", "[x](no-such.md)\n")
        import subprocess

        subprocess.run(
            ["git", "-C", str(self.root), "init", "-q"],
            check=True,
            capture_output=True,
        )
        files = {path.relative_to(self.root).as_posix() for path in check_docs.discover(self.root)}
        self.assertNotIn("generated/bad.md", files)
        self.assertIn("docs/README.md", files)


if __name__ == "__main__":
    unittest.main(verbosity=2)
