#!/usr/bin/env python3
"""Build the selfmail website: a landing page plus the docs.

Docs are GitHub-flavoured Markdown in docs/src, so they read fine on GitHub
too. pandoc turns each page into HTML; this script adds the layout, the
sidebar, previous/next links and a search index. Standard library only.

    python3 docs/build.py            # writes _site/
    python3 docs/build.py --out dir  # somewhere else
"""

import argparse
import html
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

DOCS = Path(__file__).resolve().parent
REPO_URL = "https://github.com/Clanker-Labs/selfmail"

# The sidebar, in reading order. (file in docs/src without .md, sidebar label)
NAV = [
    ("Get started", [
        ("index", "Introduction"),
        ("install", "Install"),
        ("quickstart", "Quickstart"),
    ]),
    ("Guides", [
        ("sending", "Sending email"),
        ("templates", "Templates"),
        ("domains", "Domains and DNS"),
        ("delivery", "Relay or direct delivery"),
        ("receiving", "Receiving email"),
        ("broadcasts", "Audiences and broadcasts"),
        ("webhooks", "Webhooks"),
        ("platform", "The platform"),
    ]),
    ("Reference", [
        ("api", "API reference"),
        ("configuration", "Configuration"),
        ("deployment", "Deployment"),
        ("architecture", "How it works"),
        ("upgrading", "Upgrading from 0.1"),
    ]),
]

PAGES = [(slug, label) for _, items in NAV for slug, label in items]


def pandoc(markdown: str) -> tuple[str, str]:
    """Return (table of contents, body) as HTML fragments."""
    template = DOCS / "theme" / "fragment.html"
    out = subprocess.run(
        [
            "pandoc", "--from=gfm", "--to=html5", "--toc", "--toc-depth=3",
            "--wrap=none", "--metadata=pagetitle:doc", f"--template={template}",
        ],
        input=markdown, capture_output=True, text=True, check=True,
    ).stdout
    toc, _, body = out.partition("<!--END-TOC-->")
    return toc.strip(), body.strip()


def polish(body: str) -> str:
    # Links between pages are written as `page.md` so they work on GitHub.
    body = re.sub(r'href="([a-z0-9-]+)\.md(#[^"]*)?"', r'href="\1.html\2"', body)
    # Wide tables scroll on their own instead of pushing the page sideways.
    body = body.replace("<table>", '<div class="table-wrap"><table>').replace("</table>", "</table></div>")
    # Anchor links on headings, so a section can be shared.
    body = re.sub(
        r'<h([23]) id="([^"]+)">(.*?)</h\1>',
        r'<h\1 id="\2"><a class="anchor" href="#\2" aria-label="Link to this section">#</a>\3</h\1>',
        body,
    )
    return body


def text_of(fragment: str) -> str:
    fragment = re.sub(r"<(script|style)[^>]*>.*?</\1>", " ", fragment, flags=re.S)
    return re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", " ", fragment))).strip()


def sections(slug: str, title: str, body: str) -> list[dict]:
    """Split a page at its h2/h3 headings for the search index."""
    parts = re.split(r'(<h[23] id="[^"]+">.*?</h[23]>)', body, flags=re.S)
    found = [{"p": title, "h": "", "u": f"{slug}.html", "x": text_of(parts[0])[:400]}]
    for i in range(1, len(parts), 2):
        anchor = re.search(r'id="([^"]+)"', parts[i]).group(1)
        heading = text_of(parts[i]).lstrip("# ").strip()
        found.append({"p": title, "h": heading, "u": f"{slug}.html#{anchor}", "x": text_of(parts[i + 1])[:400]})
    return found


def nav_html(current: str) -> str:
    out = []
    for group, items in NAV:
        out.append(f'<div class="nav-group">{html.escape(group)}</div>')
        for slug, label in items:
            cls = ' class="on" aria-current="page"' if slug == current else ""
            out.append(f'<a href="{slug}.html"{cls}>{html.escape(label)}</a>')
    return "\n".join(out)


def build(out: Path) -> None:
    if shutil.which("pandoc") is None:
        sys.exit("pandoc is required: https://pandoc.org/installing.html")
    if out.exists():
        shutil.rmtree(out)
    shutil.copytree(DOCS / "static", out)
    (out / "docs").mkdir()

    layout = (DOCS / "theme" / "layout.html").read_text()
    index = []
    for i, (slug, label) in enumerate(PAGES):
        source = (DOCS / "src" / f"{slug}.md").read_text()
        first, _, rest = source.partition("\n")
        if not first.startswith("# "):
            sys.exit(f"docs/src/{slug}.md must start with a '# Title' line")
        title = first[2:].strip()
        toc, body = pandoc(rest)
        body = polish(body)
        index += sections(slug, title, body)

        prev = PAGES[i - 1] if i > 0 else None
        nxt = PAGES[i + 1] if i + 1 < len(PAGES) else None
        pager = ""
        if prev:
            pager += f'<a class="prev" href="{prev[0]}.html"><span>Previous</span>{html.escape(prev[1])}</a>'
        if nxt:
            pager += f'<a class="next" href="{nxt[0]}.html"><span>Next</span>{html.escape(nxt[1])}</a>'

        page = (
            layout.replace("{{title}}", html.escape(title))
            .replace("{{description}}", html.escape(text_of(body)[:155]))
            .replace("{{nav}}", nav_html(slug))
            .replace("{{toc}}", toc if toc.count("<li") > 1 else "")
            .replace("{{pager}}", pager)
            .replace("{{edit}}", f"{REPO_URL}/edit/master/docs/src/{slug}.md")
            .replace("{{repo}}", REPO_URL)
            .replace("{{body}}", body)
        )
        (out / "docs" / f"{slug}.html").write_text(page)

    (out / "docs" / "search.json").write_text(json.dumps(index, separators=(",", ":")))
    broken = check_links(out)
    if broken:
        sys.exit("broken links:\n  " + "\n  ".join(broken))
    print(f"built {len(PAGES)} pages into {out}")


def check_links(out: Path) -> list[str]:
    """Every local link must point at a file that exists and, with a #fragment,
    at an id on that page. Catches renamed headings and mistyped page names."""
    ids, links = {}, []
    for f in out.rglob("*.html"):
        text = f.read_text()
        ids[f.resolve()] = set(re.findall(r'\sid="([^"]+)"', text))
        for href in re.findall(r'\shref="([^"]+)"', text):
            if not re.match(r"[a-z]+:|/|#$", href):
                links.append((f, href))
    broken = []
    for f, href in links:
        path, _, frag = href.partition("#")
        target = (f.parent / path).resolve() if path else f.resolve()
        if not target.exists():
            broken.append(f"{f.relative_to(out)}: {href}")
        elif frag and target.suffix == ".html" and frag not in ids.get(target, set()):
            broken.append(f"{f.relative_to(out)}: {href} (no such section)")
    return sorted(set(broken))


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", type=Path, default=DOCS.parent / "_site")
    build(ap.parse_args().out)
