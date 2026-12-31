#!/usr/bin/env python3
"""Build the landing page (vibewatching.xyz) for a published version.

Copies site/ to a new folder, fills in {{version}}, the release the page names
and links to, and adds ?v=<digest> to the address of every script, style and
image, so that browsers fetch the changed ones and keep the rest. Builds nothing
while site/ is ahead of that version: a release PR brings the page for the next
one to main before the release is out.
"""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import tomllib

from versioning import parse_release

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
# A file of the page's own, as its pages name it: beside the page, from the root,
# or in full for the pictures that other sites show.
LOCAL_FILE = re.compile(r"(?<=[\"\s])(\.\./|/|https://vibewatching\.xyz/|)((?:assets|images)/[\w./-]+\.\w+)(?=[\"\s])")


def require_stable(version):
    release = parse_release(version)
    if not release or release[0] != "stable":
        raise SystemExit(f"The landing page offers stable releases only, not {version!r}")


def ahead_of(version, workspace, site=SITE):
    """The version the page is written for, if it is a later one than `version`."""
    def numbers(text):
        return tuple(int(part) for part in text.split("."))
    if parse_release(workspace)[0] == "stable" and numbers(workspace) > numbers(version):
        return workspace
    series = re.search(r'<span class="ver">([\d.]+)</span>', (site / "index.html").read_text(encoding="utf-8"))[1]
    return series if numbers(series) > numbers(version)[:2] else None


def with_digests(text, page, site):
    """`text` with the digest of each file under assets/ and images/ in its address."""
    def address(match):
        prefix, path = match.groups()
        file = (page.parent if prefix in ("", "../") else site) / (prefix if prefix == "../" else "") / path
        return f"{match.group(0)}?v={hashlib.sha256(file.read_bytes()).hexdigest()[:10]}"
    return LOCAL_FILE.sub(address, text)


def build(version, output, site=SITE):
    require_stable(version)
    shutil.copytree(site, output)
    for page in sorted(output.rglob("*.html")):
        text = page.read_text(encoding="utf-8").replace("{{version}}", version)
        page.write_text(with_digests(text, page, output), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version", help="published stable version, with or without the v prefix")
    parser.add_argument("output", type=Path, help="folder to create")
    arguments = parser.parse_args()
    version = arguments.version.removeprefix("v")
    require_stable(version)
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    later = ahead_of(version, manifest["workspace"]["package"]["version"])
    if later:
        print(f"::notice::The page is for {later}, which is not released yet (latest: {version}): not built")
    else:
        build(version, arguments.output)
