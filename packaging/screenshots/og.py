#!/usr/bin/env python3
"""The website's social cards: og.py RAW OUT, from RAW/{en,zh}/reader-light.png to OUT/og.png and OUT/og-zh.png."""
import base64, pathlib, sys, tempfile

import chrome

RAW, OUT = map(pathlib.Path, sys.argv[1:3])
ICON = pathlib.Path(__file__).resolve().parent / "icon.png"  # desktop/assets/icon.png
CARDS = {
    "en": ("og.png", "Turn lecture videos into<br>illustrated notes", "Free desktop app for macOS, Windows and Linux", "system-ui, BlinkMacSystemFont", "57px/66px", "-1.6px", "44px 0 25px"),
    "zh": ("og-zh.png", "把课程视频变成图文笔记", "免费开源桌面应用 · macOS、Windows、Linux", '"PingFang SC"', "49px/66px", "0", "38px 0 26px"),
}
PAGE = """<!doctype html><html lang="{lang}"><meta charset="utf-8"><style>
*{{margin:0;box-sizing:border-box}}body{{width:1200px;height:630px;overflow:hidden;position:relative;background:#edf1f8;color:#1f2430;font-family:{font},sans-serif;-webkit-font-smoothing:antialiased}}
header{{position:absolute;left:72px;top:64px;display:flex;align-items:center;gap:16px;font-size:35px;font-weight:500;letter-spacing:-.3px}}header img{{width:64px;height:64px;display:block}}
main{{position:absolute;left:72px;top:128px;white-space:nowrap}}h1{{font:500 {size} {font},sans-serif;letter-spacing:{tight};margin:{margin}}}p{{font-size:24px;font-weight:500;color:#5f6b7a}}
figure{{position:absolute;left:640px;top:80px;width:1062px;height:726px;border-radius:20px;overflow:hidden;box-shadow:0 0 0 1px #dfe3ea,0 18px 50px #1f243026}}figure img{{width:100%;display:block}}
</style><header><img src="{icon}">course2md</header><main><h1>{title}</h1><p>{line}</p></main><figure><img src="{shot}"></figure></html>"""

data = lambda path: "data:image/png;base64," + base64.b64encode(path.read_bytes()).decode()
for lang, (name, title, line, font, size, tight, margin) in CARDS.items():
    with tempfile.TemporaryDirectory() as folder:
        page = pathlib.Path(folder) / "card.html"
        page.write_text(PAGE.format(lang=lang, title=title, line=line, font=font, size=size, tight=tight, margin=margin, icon=data(ICON), shot=data(RAW / lang / "reader-light.png")))
        chrome.shoot(page, OUT.resolve() / name, 1200, 630)
