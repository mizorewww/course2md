"""The landing page builds for a release and says what the release offers."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import shutil
import tempfile
import tomllib
import unittest
from urllib.parse import urlsplit

from build_site import SITE, ahead_of, build
from test_readme_downloads import GUI_ASSETS
from versioning import parse_release

ROOT = Path(__file__).resolve().parents[1]
PAGES = ("index.html", "zh/index.html")


class Links(HTMLParser):
    def __init__(self, text):
        super().__init__()
        self.found, self.ids = [], set()
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        self.ids.add(attrs.get("id"))
        self.found += [attrs[name] for name in ("href", "src") if attrs.get(name)]
        if attrs.get("srcset"):
            self.found += [part.split()[0] for part in attrs["srcset"].split(",")]


class BuildSiteTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "site"

    def test_pages_name_the_version_and_load_what_exists(self):
        build("9.8.7", self.output)
        for name in (*PAGES, "404.html"):
            page = self.output / name
            text = page.read_text(encoding="utf-8")
            if name in PAGES:
                self.assertEqual(set(re.findall(r'releases/tag/([^"]+)', text)), {"v9.8.7"})
                self.assertIn('"softwareVersion": "9.8.7"', text)
            self.assertNotIn("{{", text)
            for block in re.findall(r'(?s)<script type="application/(?:ld\+)?json"[^>]*>(.*?)</script>', text):
                json.loads(block)
            links = Links(text)
            for link in links.found:
                url = urlsplit(link)
                if url.scheme or url.netloc:
                    continue
                with self.subTest(page=name, link=link):
                    if not url.path:
                        self.assertIn(url.fragment, links.ids)
                        continue
                    if url.path.lstrip("./").startswith(("assets/", "images/")):
                        self.assertRegex(url.query, r"^v=[0-9a-f]{10}$")
                    base = self.output if url.path.startswith("/") else page.parent
                    target = base / url.path.lstrip("/")
                    self.assertTrue((target / "index.html" if target.is_dir() else target).is_file())

    def test_downloads_are_the_release_assets(self):
        for name in PAGES:
            text = (SITE / name).read_text(encoding="utf-8")
            downloads = re.findall(r'releases/latest/download/([^"\s]+)', text)
            with self.subTest(page=name):
                self.assertEqual(set(downloads), GUI_ASSETS)

    def test_an_address_changes_with_the_file(self):
        def addresses(output):
            page = (output / "zh/index.html").read_text(encoding="utf-8")
            return set(re.findall(r'[^\s"]*(?:assets|images)/[^\s"]+', page))
        build("9.8.7", self.output)
        before = addresses(self.output)
        self.assertTrue(all(re.search(r"\?v=[0-9a-f]{10}$", address) for address in before), before)
        source, changed = (self.output.with_name(name) for name in ("source", "changed"))
        shutil.copytree(SITE, source)
        (source / "assets/site.css").write_text("body {}", encoding="utf-8")
        build("9.8.8", changed, site=source)
        self.assertEqual({address.split("?")[0] for address in before - addresses(changed)},
                         {"../assets/site.css"})

    def test_only_stable_releases_are_offered(self):
        for version in ("3.1.0-alpha.1", "latest", ""):
            with self.subTest(version=version), self.assertRaises(SystemExit):
                build(version, self.output)
            self.assertFalse(self.output.exists())

    def test_a_page_ahead_of_the_release_waits(self):
        site = self.output.with_name("source")
        site.mkdir()
        (site / "index.html").write_text('<span class="ver">3.1</span>', encoding="utf-8")
        self.assertEqual(ahead_of("3.0.4", "3.1.0", site), "3.1.0")
        self.assertEqual(ahead_of("3.1.9", "3.1.10", site), "3.1.10")
        # Written during the prereleases of its version.
        self.assertEqual(ahead_of("3.0.4", "3.1.0-rc.1", site), "3.1")
        self.assertIsNone(ahead_of("3.1.0", "3.1.0", site))
        # The next prereleases have begun, or a release was tagged apart from main.
        self.assertIsNone(ahead_of("3.1.0", "3.2.0-alpha.1", site))
        self.assertIsNone(ahead_of("3.1.1", "3.1.0", site))

    def test_whats_new_is_about_the_current_series(self):
        """A release PR for a new x.y rewrites the paragraph on what is new."""
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        version = manifest["workspace"]["package"]["version"]
        if parse_release(version)[0] != "stable":
            self.skipTest("the page describes stable releases")
        series = ".".join(version.split(".")[:2])
        for name in PAGES:
            with self.subTest(page=name):
                self.assertIn(f'<span class="ver">{series}</span>',
                              (SITE / name).read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
