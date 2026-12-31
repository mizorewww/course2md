# Demo screenshots of the desktop app

They are in `docs/images` (README) and `site/images` (landing page): copy
`out/docs` to `docs/images`, `out/site` to `site/images/app` and `out/og*.png` to `site/images`.

Everything shown is invented: lectures, channels, video links and transcripts.

```sh
packaging/screenshots/slides.py packaging/screenshots/slides   # only after changing a slide: title slides, by headless Chrome
packaging/screenshots/shots.sh raw           # all pictures as the app draws them, 2280x1560, for phones 1440x1756 (about 8 minutes)
packaging/screenshots/finish.sh raw out      # out/docs (README, 1600x1095) and out/site (website sizes)
packaging/screenshots/og.py raw out          # out/og.png and out/og-zh.png
```

Needs macOS with a 2x display (the picture has the display's scale), Python 3, ImageMagick,
`pngquant`, `oxipng`, `avifenc`, uutils (`uu-timeout`), `trash` and Chrome.

- The app is `target/debug/course2md-desktop`, or the one `APP` names. Build it with
  `cargo build -p course2md-desktop --features capture`: the window size
  (`COURSE2MD_VALIDATION_WINDOW`) is only read by a debug build.
- `content/{en,zh}.py` is the text: notes, folders, dates, the eigenvalue transcript.
- `slides/{en,zh}/eigen-N.png` are the slides the website shows (`site/images/slides`), with
  the accent bar of the first one drawn to the bottom. The rest come from `slides.py`.
- `seed.py en DIR` writes a profile; `capture.sh DIR en paper "library=/tmp/a.png"` takes one
  picture of it (pages: `desktop/src/capture.rs`). Every folder the app uses, `HOME` included,
  is inside the profile, and `bin/yt-dlp` refuses the network.
- `bin/course2md` stands in for the engine and holds one conversion at a fixed point,
  `DEMO_PHASE`. The Tasks picture uses `both` (a measured bar). Home uses `speech` (a spinner),
  because 3.0.4 still draws the end dot on Home's bar. It previews the lecture that the
  other pictures show as a note (`seed.py … before`). `raw/*/home-bar-*.png` is Home with
  the bar: once the app hides that dot, use it by taking `home` from the `both` run.
- The dates are of the current year, so no year is shown. Before 26 October some of them
  fall in the last year and show it: change the dates in `content/` then.
