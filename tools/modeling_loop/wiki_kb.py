"""The knowledge base as a folder of linked markdown pages (`--kb-mode wiki`), instead of the docmem CLI.

The folder is a `docmem vault` (one page per document, every section verified when the vault was written,
`[[Page#Heading]]` links, a `Related:` line of similar sections under each section). The model gets three
read-only tools on it: `wiki_list`, `wiki_read` and `wiki_grep`, and cites `<page path> (line N)`.

Nothing here writes to the folder. Paths outside it are refused.
"""

from __future__ import annotations

import re
import shutil
import subprocess
from pathlib import Path

READ_LINES = 400        # lines one wiki_read returns at most
OUTPUT_CHARS = 24000    # characters one tool result returns at most
GREP_HITS = 60

WIKI_GUIDE = """## The knowledge base: a wiki folder

The sources are a folder of markdown pages, one page per source document, at `@ROOT@`. Every section's text
was read back from its source and checked when the folder was written. Pages link to each other:

- `[[Page]]`, `[[Page#Heading]]` or `[[Page#Heading|label]]` is a link to the page file `Page.md` (in any
  sub-folder) and a heading in it. `wiki_read` takes the link target as it is: `wiki_read("Page#Heading")`.
- `Related: [[...]] (0.81) · ...` under a section lists the most similar sections of *other* pages (by meaning,
  with the similarity). Similar is not the same as stating the same fact: read before you use it.
- `_index/` holds index pages (identifiers, topics), and `<scope> index.md` lists every page.

Tools (read-only):
- `wiki_list(path)`: the files and folders under `path` ("" is the root).
- `wiki_read(path, start, end)`: lines `start`..`end` of a page, each prefixed with its line number. `path` is a
  file path relative to the root, or a link target (`Page`, `Page#Heading`), which starts at that heading.
- `wiki_grep(pattern, path)`: lines matching a regular expression (case-insensitive), as `file:line: text`.
  Use it for exact names, identifiers and numbers.

Cite a fact as `/// Source: <file path relative to the root> (line N): "<verbatim quote>"`, with the path and
line number exactly as `wiki_read` or `wiki_grep` printed them, and only from lines you have read.
"""

RELATED_PASS = """
**Related pass (required):** the `Related:` lines are how this wiki shows what other pages say about the same
thing. After your first reads, and again before `plan_product_line`, follow the `Related:` links of the sections
you are modeling from whose labels name a part, a variant, a product or a mission you have not read yet:
`wiki_read("<link target>")`, one hop. Model what they add (a part a product has, a variant, a count, a value).
"""

_TOOL_DEFS = [
    ("wiki_list", "List the files and folders under a path of the knowledge-base wiki (\"\" is the root).",
     {"path": {"type": "string"}}, []),
    ("wiki_read", "Read lines of a wiki page with their line numbers. `path`: a file path relative to the root, "
     "or a link target such as `Page#Heading` (starts at the heading). Default: from the start (or the heading), "
     f"{READ_LINES} lines.",
     {"path": {"type": "string"}, "start": {"type": "integer"}, "end": {"type": "integer"}}, ["path"]),
    ("wiki_grep", "Search wiki pages for a regular expression (case-insensitive); returns `file:line: text`. "
     "`path` limits the search to a file or folder.",
     {"pattern": {"type": "string"}, "path": {"type": "string"}}, ["pattern"]),
]
WIKI_TOOLS = [{"type": "function", "function": {
    "name": n, "description": d, "parameters": {"type": "object", "properties": p, "required": r}}}
    for n, d, p, r in _TOOL_DEFS]
WIKI_TOOL_NAMES = {n for n, *_ in _TOOL_DEFS}

HEADING = re.compile(r"^(#{1,6})\s+(.+?)\s*$")
RELATED_LINK = re.compile(r"\[\[([^\]|]+)(?:\|[^\]]*)?\]\] \((\d\.\d+)\)")


def prompt_rules(text: str) -> str:
    """The loop's research and citation rules, said for the wiki instead of the docmem CLI."""
    text = re.sub(r"- `read` at most 3 handles per call;[^\n]*\n", "", text)
    text = re.sub(r"- `next-fact` is a \*targeted\* extractor:[^\n]*\n", "", text)
    for old, new in (
        ("with `run_docmem`", "with `wiki_list` / `wiki_read` / `wiki_grep`"),
        ("<section path exactly as docmem prints it>", "<wiki file path exactly as wiki_read printed it>"),
        ("<path exactly as docmem printed it>", "<wiki file path exactly as wiki_read printed it>"),
        ("(via `read H1 H2 ...` or `next-fact --scope`)", "(with `wiki_read` or `wiki_grep`)"),
        ("`/// Provenance: <doc> › <section>`", "`/// Provenance: <wiki file> › <heading>`"),
    ):
        text = text.replace(old, new)
    return text


def _around(line: str, rx: re.Pattern, width: int = 400) -> str:
    """A long line (a wide table row) cut around its match, not at its start."""
    if len(line) <= width:
        return line
    m = rx.search(line)
    lo = max(0, (m.start() if m else 0) - width // 3)
    return ("…" if lo else "") + line[lo:lo + width] + ("…" if lo + width < len(line) else "")


VISION_CALLOUT = re.compile(r">\s*\[!warning\]\s*AI-generated description", re.I)


class Wiki:
    def __init__(self, root: Path):
        self.root = Path(root).resolve()
        self.pages = sorted(p for p in self.root.rglob("*.md") if p.is_file())

    def rel(self, p: Path) -> str:
        return p.relative_to(self.root).as_posix()

    def _inside(self, path: str) -> Path | None:
        p = (self.root / (path or "").lstrip("/")).resolve()
        return p if p == self.root or self.root in p.parents else None

    def resolve(self, target: str) -> tuple[Path | None, str]:
        """(file, heading) for a file path or a link target `Page#Heading` / `Page#Parent#Heading`."""
        target = (target or "").strip().removeprefix("[[").removesuffix("]]").split("|")[0].strip()
        direct = self._inside(target)
        if direct is not None and direct.is_file():
            return direct, ""
        name, _, heading = target.partition("#")
        name = name.removesuffix(".md")
        direct = self._inside(name + ".md")
        if direct is not None and direct.is_file():
            return direct, heading
        hits = [p for p in self.pages if self.rel(p)[:-3].casefold().endswith(name.casefold())
                and (self.rel(p)[:-3].casefold() == name.casefold()
                     or self.rel(p)[:-3].casefold().endswith("/" + name.casefold()))]
        return (hits[0] if len(hits) == 1 else None), heading

    def list(self, path: str = "") -> str:
        d = self._inside(path)
        if d is None or not d.is_dir():
            return f"ERROR: no folder `{path}` in the wiki."
        out = []
        for p in sorted(d.iterdir()):
            if p.name.startswith("."):
                continue
            out.append(self.rel(p) + ("/" if p.is_dir() else f"  ({p.stat().st_size} bytes)"))
        return "\n".join(out) or "(empty)"

    def read(self, path: str, start: int | None = None, end: int | None = None) -> tuple[str, str, list[str]]:
        """(output, file path, the lines shown without numbers)."""
        f, heading = self.resolve(path)
        if f is None:
            close = [self.rel(p) for p in self.pages if (path or "").split("#")[0].casefold() in self.rel(p).casefold()][:8]
            return (f"ERROR: no page `{path}`." + (f" Did you mean: {', '.join(close)}?" if close else "")), "", []
        lines = f.read_text(encoding="utf-8").splitlines()
        if heading and not start:
            last = heading.split("#")[-1].strip().casefold()
            at = next((i for i, ln in enumerate(lines)
                       if (m := HEADING.match(ln)) and m.group(2).strip().casefold() == last), None)
            if at is None:
                return f"ERROR: no heading `{heading}` in {self.rel(f)}.", "", []
            start = at + 1
        s = max(1, int(start or 1))
        e = min(len(lines), int(end) if end else s + READ_LINES - 1)
        shown, used, text = [], 0, []
        for i in range(s, e + 1):
            row = f"{i:>5}| {lines[i - 1]}"
            if used + len(row) > OUTPUT_CHARS:
                e = i - 1
                break
            shown.append(row)
            text.append(lines[i - 1])
            used += len(row) + 1
        head = f"{self.rel(f)} (lines {s}-{e} of {len(lines)})"
        more = f"\n[more: wiki_read(\"{self.rel(f)}\", start={e + 1})]" if e < len(lines) else ""
        return head + "\n" + "\n".join(shown) + more, self.rel(f), text

    def grep(self, pattern: str, path: str = "") -> tuple[str, list[tuple[str, str]]]:
        """(output, [(file path, matching line text)])."""
        try:
            rx = re.compile(pattern, re.I)
        except re.error as exc:
            return f"ERROR: bad regular expression: {exc}", []
        base = self._inside(path)
        if base is None or not base.exists():
            return f"ERROR: no file or folder `{path}` in the wiki.", []
        files = [base] if base.is_file() else [p for p in self.pages if base == self.root or base in p.parents]
        files = self._rg_files(pattern, base, files)
        hits, total = [], 0
        for p in files:
            for i, ln in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
                if rx.search(ln):
                    total += 1
                    if len(hits) < GREP_HITS:
                        hits.append((self.rel(p), i, ln))
        out = "\n".join(f"{r}:{i}: {_around(ln, rx)}" for r, i, ln in hits) or "(no match)"
        if total > len(hits):
            out += f"\n[{total} matches; first {len(hits)} shown: narrow the pattern or the path]"
        return out[:OUTPUT_CHARS], [(r, ln) for r, _, ln in hits]

    def _rg_files(self, pattern: str, base: Path, files: list[Path]) -> list[Path]:
        """The files of `files` that ripgrep says match, when `rg` is installed and takes the pattern; else all of
        them. ripgrep only picks the files: the lines are still numbered here exactly as `read` numbers them, so a
        citation from a grep hit is the line `wiki_read` shows. Patterns ripgrep's regex dialect refuses
        (look-around, backreferences) fall back to Python's search of every file."""
        rg = shutil.which("rg")
        if not rg or len(files) < 2:
            return files
        cmd = [rg, "--files-with-matches", "--ignore-case", "--no-config", "--no-ignore", "--hidden",
               "--glob", "*.md", "--regexp", pattern, "--", str(base)]
        try:
            run = subprocess.run(cmd, capture_output=True, timeout=60)
        except (OSError, subprocess.TimeoutExpired):
            return files
        if run.returncode not in (0, 1):  # 2: ripgrep refused the pattern (or failed): search in Python
            return files
        found = {Path(ln).resolve() for ln in run.stdout.decode("utf-8", "replace").splitlines() if ln}
        return [p for p in files if p in found]

    def _front_matter(self, meta: list[str]) -> tuple[str | None, list[str]]:
        """docmem's note header: `revision_status` (superseded, draft) and `same_as` (the same document in another
        format), as page paths."""
        revision, same, in_same = None, [], False
        for ln in meta:
            m = re.match(r"revision_status:\s*(\S+)", ln)
            if m:
                revision = m.group(1).strip("'\"")
            in_same = ln.startswith("same_as:") or (in_same and ln.startswith("- "))
            link = re.search(r"\[\[([^\]|#]+)", ln) if in_same else None
            if link:
                f, _ = self.resolve(link.group(1))
                if f is not None:
                    same.append(self.rel(f))
        return revision, same

    def sections(self) -> list[dict]:
        """Every page section with text, as the coverage check takes them: path (the page file), title, heading,
        passages (paragraphs with their line numbers), its line range, and its `Related:` links as
        [(link target, similarity)]. Index pages are left out, and `Related:` lines are not passages. The folder
        does not change during a run, so the result is kept."""
        if getattr(self, "_sections", None) is not None:
            return self._sections
        out = self._sections = []
        for p in self.pages:
            rel = self.rel(p)
            if "/_index/" in f"/{rel}" or rel.endswith((" index.md", " coverage.md")):
                continue
            lines = p.read_text(encoding="utf-8").splitlines()
            i = 0
            if lines and lines[0] == "---":
                i = next((k for k in range(1, len(lines)) if lines[k] == "---"), 0) + 1
            revision, same_as = self._front_matter(lines[1:max(i - 1, 1)])
            cur = {"heading": p.stem, "start": i + 1, "passages": [], "related": []}
            para, para_line = [], 0

            def flush_para():
                if para:
                    cur["passages"].append({"line": para_line, "text": " ".join(para)})
                para.clear()

            def flush_section(end):
                flush_para()
                if cur["passages"]:
                    out.append({"path": rel, "title": p.stem, "doc_title": p.stem, "heading": cur["heading"],
                                "text": "\n".join(x["text"] for x in cur["passages"]),
                                "passages": list(cur["passages"]), "lines": (cur["start"], end),
                                "related": list(cur["related"]), "vision": cur.get("vision", False),
                                "revision": revision, "same_as": same_as})

            for k in range(i, len(lines)):
                ln = lines[k]
                m = HEADING.match(ln)
                if m:
                    flush_section(k)
                    cur = {"heading": m.group(2), "start": k + 1, "passages": [], "related": []}
                elif ln.startswith("Related: "):
                    flush_para()
                    cur["related"] += [(t, float(sc)) for t, sc in RELATED_LINK.findall(ln)]
                elif not ln.strip() or ln.startswith(">"):  # callouts: source box, link lists
                    flush_para()
                    if VISION_CALLOUT.match(ln):  # docmem's flag: a model described a figure; not source text
                        cur["vision"] = True
                else:
                    if not para:
                        para_line = k + 1
                    para.append(ln.strip())
            flush_section(len(lines))
        return out

    def related_queue(self, sections: list[dict], reads: dict[str, list[tuple[int, int]]]) -> list[dict]:
        """The sections the `Related:` links of the read sections point to, not read themselves, most similar
        first, each once (its best link). ``reads``: {page path: [(first line, last line) shown]}. Each returned
        section is a copy with ``via`` = (the read section's "page › heading", similarity)."""
        def was_read(sec):
            a, b = sec["lines"]
            return any(s <= b and e >= a for s, e in reads.get(sec["path"], []))

        by_key = {}
        first = {}
        for sec in sections:
            by_key.setdefault((sec["path"], sec["heading"].strip().casefold()), sec)
            first.setdefault(sec["path"], sec)
        best = {}
        for sec in sections:
            if not sec.get("related") or not was_read(sec):
                continue
            for target, score in sec["related"]:
                f, heading = self.resolve(target)
                if f is None:
                    continue
                rel = self.rel(f)
                dst = (by_key.get((rel, heading.split("#")[-1].strip().casefold())) if heading else None) or first.get(rel)
                if dst is None or was_read(dst):
                    continue
                k = (dst["path"], dst["heading"])
                if k not in best or score > best[k][1]:
                    best[k] = (dst, score, f"{sec['path'][:-3]} › {sec['heading']}")
        ranked = sorted(best.values(), key=lambda x: -x[1])
        return [{**dst, "via": (src, score)} for dst, score, src in ranked]
