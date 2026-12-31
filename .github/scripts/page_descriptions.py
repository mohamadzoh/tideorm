"""Give each page of the built book its own description and a link to its Markdown.

mdBook writes the book's description into every page. A page's own is the first
paragraph of its source, which search engines and AI tools show or read.

Usage: python3 .github/scripts/page_descriptions.py docs site
"""

import html
import pathlib
import re
import sys

LONGEST = 300


def description(markdown):
    for paragraph in markdown.replace("\r\n", "\n").split("\n\n")[1:]:
        text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", paragraph).replace("`", "").replace("**", "")
        text = " ".join(text.split())
        # A module's page opens with the cargo feature it needs.
        if text and not text.lstrip("> ").startswith("Requires the"):
            break
    if len(text) <= LONGEST:
        return text
    sentences = text[:LONGEST].rfind(". ")
    return text[: sentences + 1] if sentences > 0 else text[:LONGEST].rsplit(" ", 1)[0] + "..."


def main(docs, site):
    for source in sorted(pathlib.Path(docs).glob("*.md")):
        page = pathlib.Path(site, source.stem + ".html")
        if source.name == "SUMMARY.md":
            continue
        own = html.escape(description(source.read_text(encoding="utf-8")))
        tags = (
            f'<meta name="description" content="{own}">\n        '
            f'<link rel="alternate" type="text/markdown" href="{source.name}">'
        )
        text, replaced = re.subn(
            r'<meta name="description" content="[^"]*">',
            lambda _: tags,
            page.read_text(encoding="utf-8"),
        )
        if replaced != 1:
            sys.exit(f"{page}: expected one description, found {replaced}")
        page.write_text(text, encoding="utf-8", newline="\n")


main(*sys.argv[1:])
