"""Headless Chrome to PNG, shared by slides.py and og.py."""
import glob, os, pathlib, subprocess, tempfile

def browser():
    shells = sorted(glob.glob(os.path.expanduser("~/Library/Caches/ms-playwright/chromium_headless_shell-*/*/*headless*shell")))
    return shells[-1] if shells else "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"

def shoot(html, png, width, height, scale=1.0):
    """Draws the page `html` (a file's path) at width x height CSS pixels into `png`."""
    png = pathlib.Path(png)
    png.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
        done = subprocess.run([browser(), "--headless", "--disable-gpu", "--hide-scrollbars", "--no-first-run", "--allow-file-access-from-files", f"--user-data-dir={profile}",
                               f"--force-device-scale-factor={scale}", f"--window-size={width},{height}", f"--screenshot={png}", pathlib.Path(html).resolve().as_uri()],
                              capture_output=True, text=True, timeout=90)
    # Chrome can fail while closing, after it wrote the picture: the picture decides.
    if not png.is_file():
        raise SystemExit(f"Chrome drew nothing for {html}: {done.stderr[-800:]}")
