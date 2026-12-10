#!/usr/bin/env python3
"""Check Terra's Markdown links, anchors and indexes.

Usage:
    python3 scripts/check_docs.py
    python3 scripts/check_docs.py --strict

The checker uses only the Python standard library and makes no network access.
It discovers every non-ignored Markdown file with ``git ls-files`` when the root
is a Git work tree, falling back to a directory walk with build-directory pruning
elsewhere. That includes the uncommitted ``docs/`` and ``PLAN/`` trees but not
``target/``, ``build/`` or anything else excluded by ``.gitignore``.

Checks:

* every relative link and image target resolves, including inline links,
  reference-style links (``[text][label]`` and ``[label]``), reference
  definitions and raw ``<a href>``/``<img src>`` attributes;
* every ``#anchor`` exists in its target Markdown file, using GitHub heading
  slugs for ATX and setext headings and explicit HTML anchors (duplicate
  headings get ``-1``, ``-2`` suffixes);
* every top-level ``docs/*.md`` page is linked from ``docs/README.md``;
* every ``docs/decisions/NNNN-*.md`` ADR is linked from
  ``docs/decisions/README.md``;
* ``AGENTS.md`` is at most 200 lines, with a warning above 150.

A missing target is a warning when the source or the target lives under
``PLAN/``: that tree is intentionally uncommitted, so a clean checkout would not
contain it. ``--strict`` turns those warnings into errors for when ``PLAN/`` is
committed. All other missing targets fail.

Exit code is 1 when there are errors, 0 otherwise. The self-tests live in
``scripts/test_check_docs.py``.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote

PRUNE_DIRS = {
    ".git",
    ".gradle",
    ".idea",
    ".kotlin",
    ".venv",
    "__pycache__",
    "build",
    "node_modules",
    "out",
    "target",
}

AGENTS_HARD_LIMIT = 200
AGENTS_WARN_LIMIT = 150

FENCE_RE = re.compile(r"^[ \t]{0,3}(```|~~~).*?^[ \t]{0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)
HTML_COMMENT_RE = re.compile(r"<!--.*?-->", re.DOTALL)
INLINE_CODE_RE = re.compile(r"`+[^`\n]*`+")
HEADING_RE = re.compile(r"^[ \t]{0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$", re.MULTILINE)
SETEXT_RE = re.compile(
    r"^[ \t]{0,3}([^\n]+)\n[ \t]{0,3}(=+|-+)[ \t]*$",
    re.MULTILINE,
)
LINK_RE = re.compile(
    r"!?\[[^\]]*\]\(\s*(<[^<>]*>|[^)\s<>]+)(?:\s+(?:\"[^\"]*\"|'[^']*'|\([^)]*\)))?\s*\)",
    re.DOTALL,
)
REF_LINK_RE = re.compile(r"!?\[([^\]]*)\]\[([^\]]*)\]")
SHORTCUT_REF_RE = re.compile(r"!?\[([^\]]+)\]")
REF_DEF_RE = re.compile(
    r"^[ \t]{0,3}\[([^\]]+)\]:[ \t]*(<[^<>]*>|\S+)"
    r"(?:[ \t]+(?:\"[^\"]*\"|'[^']*'|\([^)]*\)))?[ \t]*$",
    re.MULTILINE,
)
HTML_LINK_RE = re.compile(
    r"<(?:a|img)\b[^>]*?\b(?:href|src)\s*=\s*([\"'])(.*?)\1",
    re.IGNORECASE | re.DOTALL,
)
SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
HTML_ANCHOR_RE = re.compile(
    r"<a\s+[^>]*(?:name|id)\s*=\s*([\"'])(.*?)\1",
    re.IGNORECASE,
)


def blank(text: str) -> str:
    """Replace every character except newlines with a space, preserving offsets."""
    return "".join("\n" if char == "\n" else " " for char in text)


def mask_code(text: str) -> str:
    """Blank fenced blocks, inline code and HTML comments so examples are not links."""
    text = FENCE_RE.sub(lambda match: blank(match.group(0)), text)
    text = HTML_COMMENT_RE.sub(lambda match: blank(match.group(0)), text)
    text = INLINE_CODE_RE.sub(lambda match: blank(match.group(0)), text)
    return text


def heading_text(raw: str) -> str:
    """Strip inline Markdown from a heading so its slug matches GitHub."""
    text = re.sub(r"!\[([^\]]*)\]\([^)]*\)", r"\1", raw)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"\[([^\]]*)\]\[[^\]]*\]", r"\1", text)
    text = re.sub(r"`([^`]*)`", r"\1", text)
    text = re.sub(r"<[^>]+>", "", text)
    text = re.sub(r"(\*\*|__)(.*?)\1", r"\2", text)
    text = re.sub(r"(\*|_)(.*?)\1", r"\2", text)
    text = text.replace("~~", "")
    return text


def slugify(text: str) -> str:
    """GitHub-style heading slug: lowercase, drop punctuation, spaces to hyphens."""
    slug = []
    for char in heading_text(text).lower():
        if char.isalnum() or char in "-_":
            slug.append(char)
        elif char in " \t":
            slug.append("-")
    return "".join(slug)


def anchors_of(text: str) -> set[str]:
    """Return the anchors GitHub generates for a Markdown document."""
    body = FENCE_RE.sub(lambda match: blank(match.group(0)), text)
    headings: list[tuple[int, str]] = [
        (match.start(), match.group(2)) for match in HEADING_RE.finditer(body)
    ]
    for match in SETEXT_RE.finditer(body):
        raw = match.group(1)
        # An ATX heading above a rule stays an ATX heading; the rule is not a
        # setext underline.
        if raw.lstrip().startswith("#"):
            continue
        headings.append((match.start(), raw))
    anchors: set[str] = set()
    seen: dict[str, int] = {}
    for _position, raw in sorted(headings):
        base = slugify(raw)
        if not base:
            continue
        count = seen.get(base, 0)
        anchors.add(base if count == 0 else f"{base}-{count}")
        seen[base] = count + 1
    anchors.update(match.group(2) for match in HTML_ANCHOR_RE.finditer(body))
    return anchors


def walk_markdown(root: Path) -> list[Path]:
    """Fallback discovery: walk the tree and prune known generated directories."""
    files: list[Path] = []
    for directory, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(
            name
            for name in dirnames
            if name not in PRUNE_DIRS and not name.startswith(".")
        )
        for name in sorted(filenames):
            if name.lower().endswith(".md"):
                files.append(Path(directory) / name)
    return sorted(files)


def discover(root: Path) -> list[Path]:
    """All non-ignored Markdown files in the tree.

    When ``root`` is a Git work tree, ask Git for tracked plus untracked
    non-ignored files so a new generated directory in ``.gitignore`` is excluded
    without editing ``PRUNE_DIRS``. Anywhere else (a fixture tree, a source
    archive, or no Git binary) fall back to a pruned directory walk.
    """
    try:
        top = subprocess.run(
            ["git", "-C", str(root), "rev-parse", "--show-toplevel"],
            capture_output=True,
            text=True,
            check=False,
        )
        if top.returncode == 0 and Path(top.stdout.strip()).resolve() == root.resolve():
            listing = subprocess.run(
                [
                    "git",
                    "-C",
                    str(root),
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                ],
                capture_output=True,
                check=False,
            )
            if listing.returncode == 0:
                files: list[Path] = []
                for name in listing.stdout.decode("utf-8", "surrogateescape").split("\0"):
                    if name.lower().endswith(".md"):
                        path = root / name
                        if path.is_file():
                            files.append(path)
                return sorted(set(files))
    except OSError:
        pass
    return walk_markdown(root)


def blank_spans(text: str, spans: list[tuple[int, int]]) -> str:
    """Blank the given character ranges, preserving newlines and offsets."""
    chars = list(text)
    for start, end in spans:
        for index in range(start, end):
            if chars[index] != "\n":
                chars[index] = " "
    return "".join(chars)


class Checker:
    def __init__(self, root: Path, strict: bool = False) -> None:
        self.root = root.resolve()
        self.strict = strict
        self.errors: list[str] = []
        self.warnings: list[str] = []
        self.files = 0
        self.links = 0
        self.anchor_cache: dict[Path, set[str]] = {}

    # Paths ---------------------------------------------------------------

    def relative(self, path: Path) -> str:
        try:
            return path.relative_to(self.root).as_posix()
        except ValueError:
            return str(path)

    def in_plan(self, path: Path) -> bool:
        try:
            return path.relative_to(self.root).parts[0] == "PLAN"
        except ValueError:
            return False

    # Reporting -----------------------------------------------------------

    def add(self, message: str, *, plan_exempt: bool = False) -> None:
        if plan_exempt and not self.strict:
            self.warnings.append(message)
        else:
            self.errors.append(message)

    # Links ---------------------------------------------------------------

    def links_in(self, text: str):
        """Yield (line, target) for inline, reference and raw HTML links."""
        masked = mask_code(text)
        definitions: dict[str, str] = {}
        definition_spans: list[tuple[int, int]] = []
        for match in REF_DEF_RE.finditer(masked):
            label = match.group(1).strip().lower()
            raw = match.group(2).strip()
            if raw.startswith("<") and raw.endswith(">"):
                raw = raw[1:-1].strip()
            if not raw:
                continue
            definitions.setdefault(label, raw)
            definition_spans.append((match.start(), match.end()))
            line = masked.count("\n", 0, match.start()) + 1
            yield line, raw

        spans = list(definition_spans)
        for match in LINK_RE.finditer(masked):
            raw = match.group(1).strip()
            if raw.startswith("<") and raw.endswith(">"):
                raw = raw[1:-1].strip()
            if not raw:
                continue
            spans.append((match.start(), match.end()))
            line = masked.count("\n", 0, match.start()) + 1
            yield line, raw

        scan = blank_spans(masked, spans)
        reference_spans: list[tuple[int, int]] = []
        for match in REF_LINK_RE.finditer(scan):
            label = (match.group(2) or match.group(1)).strip().lower()
            target = definitions.get(label)
            if target is None:
                continue
            reference_spans.append((match.start(), match.end()))
            line = masked.count("\n", 0, match.start()) + 1
            yield line, target

        scan = blank_spans(scan, reference_spans)
        for match in SHORTCUT_REF_RE.finditer(scan):
            target = definitions.get(match.group(1).strip().lower())
            if target is None:
                continue
            line = masked.count("\n", 0, match.start()) + 1
            yield line, target

        for match in HTML_LINK_RE.finditer(masked):
            raw = match.group(2).strip()
            if not raw:
                continue
            line = masked.count("\n", 0, match.start()) + 1
            yield line, raw

    def resolve(self, source: Path, target: str):
        """Return (destination, anchor) or None for external links."""
        if SCHEME_RE.match(target) or target.startswith("//"):
            return None
        path_part, _, anchor = target.partition("#")
        path_part = unquote(path_part)
        anchor = unquote(anchor)
        if not path_part:
            return source, anchor
        if path_part.startswith("/"):
            destination = (self.root / path_part.lstrip("/")).resolve()
        else:
            destination = (source.parent / path_part).resolve()
        return destination, anchor

    def check_links(self, source: Path) -> None:
        """Check every link in one file."""
        text = source.read_text(encoding="utf-8", errors="replace")
        for line, target in self.links_in(text):
            self.links += 1
            result = self.resolve(source, target)
            if result is None:
                continue
            destination, anchor = result
            site = f"{self.relative(source)}:{line}"
            exempt = self.in_plan(source) or self.in_plan(destination)

            try:
                destination.relative_to(self.root)
            except ValueError:
                self.add(
                    f"{site}: link target leaves the repository: {target}",
                    plan_exempt=exempt,
                )
                continue

            if not destination.exists():
                self.add(
                    f"{site}: link target does not exist: {target}",
                    plan_exempt=exempt,
                )
                continue

            if anchor and destination.is_file():
                self.check_anchor(site, target, destination, anchor, exempt)

    def check_anchor(
        self, site: str, target: str, destination: Path, anchor: str, exempt: bool
    ) -> None:
        if destination.suffix.lower() != ".md":
            return
        if destination not in self.anchor_cache:
            text = destination.read_text(encoding="utf-8", errors="replace")
            self.anchor_cache[destination] = anchors_of(text)
        if anchor not in self.anchor_cache[destination]:
            self.add(
                f"{site}: anchor not found in {self.relative(destination)}: {target}",
                plan_exempt=exempt,
            )

    # Indexes and size ----------------------------------------------------

    def check_indexes(self) -> None:
        self.check_index(
            self.root / "docs" / "README.md",
            sorted((self.root / "docs").glob("*.md")),
            skip={(self.root / "docs" / "README.md").resolve()},
            label="docs page",
        )
        self.check_index(
            self.root / "docs" / "decisions" / "README.md",
            sorted((self.root / "docs" / "decisions").glob("[0-9]*.md")),
            skip=set(),
            label="ADR",
        )

    def check_index(
        self, index: Path, pages: list[Path], *, skip: set[Path], label: str
    ) -> None:
        if not index.exists():
            self.errors.append(f"{self.relative(index)}: index file is missing")
            return
        text = index.read_text(encoding="utf-8", errors="replace")
        linked: set[Path] = set()
        for _line, target in self.links_in(text):
            result = self.resolve(index, target)
            if result is not None:
                linked.add(result[0])
        for page in pages:
            if page.resolve() in skip:
                continue
            if page.resolve() not in linked:
                self.errors.append(
                    f"{self.relative(index)}: {label} is not indexed: {self.relative(page)}"
                )

    def check_agents_size(self) -> None:
        agents = self.root / "AGENTS.md"
        if not agents.exists():
            self.errors.append("AGENTS.md: file is missing")
            return
        lines = len(agents.read_text(encoding="utf-8", errors="replace").splitlines())
        if lines > AGENTS_HARD_LIMIT:
            self.errors.append(
                f"AGENTS.md: {lines} lines exceeds the {AGENTS_HARD_LIMIT}-line limit"
            )
        elif lines > AGENTS_WARN_LIMIT:
            self.warnings.append(
                f"AGENTS.md: {lines} lines exceeds the {AGENTS_WARN_LIMIT}-line warning"
            )

    # Entry point ---------------------------------------------------------

    def run(self) -> int:
        files = discover(self.root)
        self.files = len(files)
        for source in files:
            try:
                self.check_links(source)
            except OSError as error:
                self.errors.append(f"{self.relative(source)}: cannot read file: {error}")
        self.check_indexes()
        self.check_agents_size()
        self.report()
        return 1 if self.errors else 0

    def report(self) -> None:
        for message in self.warnings:
            print(f"WARN {message}")
        for message in self.errors:
            print(f"ERROR {message}")
        print(
            f"checked {self.files} files, {self.links} links: "
            f"{len(self.errors)} errors, {len(self.warnings)} warnings"
        )


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        description="Check Markdown links, anchors and documentation indexes.",
        epilog=(
            "Missing targets under PLAN/ are warnings because that tree is "
            "intentionally uncommitted; --strict makes them errors."
        ),
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="treat missing PLAN/ links as errors instead of warnings",
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="repository root (default: parent of this script)",
    )
    args = parser.parse_args(argv)

    root = args.root.resolve()
    if not (root / "AGENTS.md").is_file():
        print(f"ERROR {root}: not a Terra repository root (AGENTS.md missing)")
        return 1
    return Checker(root, strict=args.strict).run()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
