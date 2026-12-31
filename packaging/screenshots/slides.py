#!/usr/bin/env python3
"""Draws the title slides of the fictional lectures: slides.py OUT_DIR

HTML drawn by headless Chrome, 1920x1080 PNG each, in OUT_DIR/{en,zh}/NAME.png.
The seven slides of the eigenvalue lecture are not drawn here: slides/{en,zh}/eigen-N.png
are the ones the website shows.
"""
import math, pathlib, random, sys

import chrome

INK, PAPER, NIGHT = "#1f2430", "#fcfbf7", "#0e1525"

def text(x, y, s, size=30, fill=INK, style="italic", weight=400, family="Times New Roman, STIX Two Text, serif", more=""):
    return f'<text x="{x}" y="{y}" text-anchor="middle" font-family="{family}" font-style="{style}" font-weight="{weight}" font-size="{size}" fill="{fill}" {more}>{s}</text>'

def line(x1, y1, x2, y2, c, w=3, dash="", more=""):
    return f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="{c}" stroke-width="{w}" stroke-dasharray="{dash}" stroke-linecap="round" {more}/>'

def circle(x, y, r, fill="none", c="none", w=3, more=""):
    return f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r}" fill="{fill}" stroke="{c}" stroke-width="{w}" {more}/>'

def path(d, c, w=4, dash="", more=""):
    return f'<path d="{d}" fill="none" stroke="{c}" stroke-width="{w}" stroke-dasharray="{dash}" stroke-linecap="round" stroke-linejoin="round" {more}/>'

def marker(name, c):
    return f'<marker id="{name}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="{c}"/></marker>'

def gradient():
    out = [f'<g transform="rotate(-18 970 360)">']
    for i, r in enumerate((26, 62, 100, 140, 182, 222)):
        out.append(f'<ellipse cx="970" cy="360" rx="{r}" ry="{r*.68:.0f}" fill="none" stroke="#22b8cf" stroke-width="2.4" opacity="{.95-.12*i:.2f}"/>')
    out.append("</g>")
    steps = [(1144, 206), (1080, 282), (1030, 316), (994, 340), (970, 360)]
    out.append(path("M" + "L".join(f"{x} {y}" for x, y in steps), "#34d399", 5))
    out += [circle(x, y, 8, "#34d399") for x, y in steps[:-1]] + [circle(970, 360, 11, "#6ee7b7")]
    return "".join(out)

def bayes():
    return (circle(905, 360, 148, "#f9731633", "#ea6a1f", 3.5) + circle(1050, 360, 148, "#38bdf840", "#2590cf", 3.5)
            + text(842, 371, "A", 38, "#c2410c") + text(1112, 371, "B", 38, "#0369a1") + text(978, 370, "A ∩ B", 28, INK, "normal"))

def network():
    layers = [(850, [210, 310, 410, 510]), (1000, [180, 270, 360, 450, 540]), (1150, [240, 360, 480])]
    out = []
    for (x1, a), (x2, b) in zip(layers, layers[1:]):
        out += [line(x1, p, x2, q, "#94a3b8", 1.4, more='opacity=".38"') for p in a for q in b]
    out += [line(*seg, "#8b5cf6", 5) for seg in ((850, 310, 1000, 270), (1000, 270, 1150, 360), (1000, 450, 1150, 360))]
    lit = {(1000, 270), (1000, 450), (1150, 360)}
    for x, ys in layers:
        out += [circle(x, y, 19, "#8b5cf6" if (x, y) in lit else "#1e293b", "#a78bfa" if (x, y) in lit else "#7487a3", 3) for y in ys]
    return "".join(out)

def ring():
    points = [(980 + 122 * math.sin(math.radians(a)), 388 - 122 * math.cos(math.radians(a))) for a in range(0, 360, 60)]
    return (marker("g", "#16a34a") + path("M" + "L".join(f"{x:.1f} {y:.1f}" for x, y in points) + "Z", "#15803d", 5)
            + circle(980, 388, 72, "none", "#16a34a", 4, 'stroke-dasharray="11 9"') + line(980, 266, 980, 196, "#15803d", 5)
            + text(980, 180, "OH", 40, "#15803d", "normal", 700, "Helvetica Neue, Arial")
            + path("M1118 322 Q1158 392 1118 462", "#16a34a", 5, "", 'marker-end="url(#g)"'))

def market():
    return (path("M850 190V535H1200", INK, 5) + line(886, 236, 1166, 492, "#dc2626", 6) + line(886, 492, 1166, 236, "#2563eb", 6)
            + line(850, 364, 1026, 364, "#64748b", 3, "4 9") + line(1026, 364, 1026, 535, "#64748b", 3, "4 9") + circle(1026, 364, 11, INK)
            + text(1190, 240, "S", 34, "#2563eb", "normal", 700, "Helvetica Neue, Arial") + text(1190, 508, "D", 34, "#dc2626", "normal", 700, "Helvetica Neue, Arial"))

def surface():
    def at(u, v):
        z = 118 * math.exp(-(u * u + v * v) / 1.5)
        return 985 + (u - v) * 88, 440 + (u + v) * 42 - z * 1.75
    halo = f'stroke="{PAPER}" stroke-width="10" paint-order="stroke"'
    grid = [i / 10 - 1.6 for i in range(33)]
    out = []
    for k in range(0, 33, 4):
        c = grid[k]
        out += [path("M" + "L".join("%.1f %.1f" % at(c, v) for v in grid), "#0284c7", 2.6, more='opacity=".55"'),
                path("M" + "L".join("%.1f %.1f" % at(u, c) for u in grid), "#0284c7", 2.6, more='opacity=".55"')]
    x, y = at(.8, 0)
    out += [marker("o", "#ea580c"), marker("b", INK), path(f"M{x:.0f} {y:.0f}L{x+104:.0f} {y+64:.0f}", "#ea580c", 6, more='marker-end="url(#o)"'),
            path(f"M{x:.0f} {y:.0f}L{x-112:.0f} {y+44:.0f}", INK, 6, more='marker-end="url(#b)"'), circle(x, y, 9, INK),
            text(x + 126, y + 104, "∂f/∂x", 30, "#ea580c", more=halo), text(x - 142, y + 78, "∂f/∂y", 30, more=halo)]
    return "".join(out)

def spring():
    coil = "M850 330H872" + "".join(f"L{884+i*20} {304 if i % 2 == 0 else 356}" for i in range(8)) + "L1036 330H1056"
    wave = "M850 520" + "".join(f"L{850+i*4} {520-46*math.sin(i/88*4*math.pi):.1f}" for i in range(1, 89))
    return (line(850, 268, 850, 392, INK, 6) + path(coil, "#64748b", 5) + f'<rect x="1056" y="284" width="92" height="92" rx="12" fill="#f9731633" stroke="#ea580c" stroke-width="5"/>'
            + text(1102, 341, "m", 36, "#c2410c") + line(850, 379, 1202, 379, "#cbd5e1", 3) + path(wave, "#ea580c", 5) + line(850, 520, 1202, 520, "#cbd5e1", 2, "5 8"))

def chain():
    c = [(812, "x", INK, PAPER), (982, "g(x)", "#2563eb", "#e8effc"), (1152, "f(g(x))", "#6d4ae0", "#eeebfd")]
    out = [marker("u", "#2563eb"), marker("p", "#6d4ae0"), marker("s", "#64748b"),
           path("M844 306Q894 252 949 303", "#2563eb", 4.5, "", 'marker-end="url(#u)"'), path("M1014 306Q1064 252 1119 303", "#6d4ae0", 4.5, "", 'marker-end="url(#p)"'),
           path("M838 422Q982 482 1124 424", "#64748b", 3.5, "9 9", 'marker-end="url(#s)"'), text(896, 262, "g", 32, "#2563eb"), text(1066, 262, "f", 32, "#6d4ae0")]
    for x, s, ink, fill in c:
        out += [circle(x, 362, 60, fill, ink, 4), text(x, 373, s, 34 if len(s) < 5 else 30, ink)]
    return "".join(out)

def gas():
    rng, out, placed = random.Random(7), [f'<rect x="830" y="230" width="340" height="250" rx="12" fill="none" stroke="#475569" stroke-width="5"/>', line(1000, 250, 1000, 460, "#94a3b8", 3, "4 10")], []
    while len(placed) < 30:
        x, y = rng.uniform(856, 1144), rng.uniform(256, 454)
        if abs(x - 1000) > 14 and all(math.hypot(x - a, y - b) > 34 for a, b in placed):
            placed.append((x, y))
            hot = rng.random() < (.78 if x < 1000 else .3)
            out.append(circle(x, y, 9.5, "#e23b3b" if hot else "#2563eb"))
    return f'<g transform="translate(0 -45)">{"".join(out)}</g>'

# name: accent, dark?, drawing, (en eyebrow, title, line), (zh eyebrow, title, line)
SLIDES = {
    "gradient": ("#06b6d4", True, gradient, ("Machine Learning · Week 3", "Gradient Descent", "Walking downhill on a loss surface"), ("机器学习 · 第 3 周", "梯度下降", "沿着损失曲面一路下坡")),
    "bayes": ("#ea580c", False, bayes, ("Probability · Lecture 4", "Bayes’ Theorem", "Updating beliefs with evidence"), ("概率论 · 第 4 讲", "贝叶斯定理", "用证据更新信念")),
    "backprop": ("#8b5cf6", True, network, ("Deep Learning · Session 5", "Backpropagation", "The chain rule, applied layer by layer"), ("深度学习 · 第 5 讲", "反向传播", "逐层应用链式法则")),
    "organic": ("#16a34a", False, ring, ("Organic Chemistry · Unit 2", "Reaction<br>Mechanisms", "Following the electrons"), ("有机化学 · 第 2 单元", "反应机理", "追踪电子的去向")),
    "market": ("#dc2626", False, market, ("Microeconomics · Chapter 3", "Supply and<br>Demand", "How markets find a price"), ("微观经济学 · 第 3 章", "供给与需求", "市场如何形成价格")),
    "partial": ("#0284c7", False, surface, ("Multivariable Calculus · Lecture 6", "Partial<br>Derivatives", "Slopes along each axis"), ("多元微积分 · 第 6 讲", "偏导数与梯度", "沿每个坐标轴的斜率")),
    "harmonic": ("#ea580c", False, spring, ("Classical Mechanics · Lecture 8", "Harmonic<br>Motion", "Springs, phases and energy"), ("经典力学 · 第 8 讲", "简谐运动", "弹簧、相位与能量")),
    "chain": ("#2563eb", False, chain, ("Calculus · Lecture 5", "The Chain Rule<br>Explained", "Differentiating functions inside functions"), ("微积分 · 第 5 讲", "链式法则详解", "复合函数如何求导")),
    "thermo": ("#dc2626", False, gas, ("Thermodynamics · Lecture 11", "Entropy and the<br>Second Law", "Why heat flows one way"), ("热力学 · 第 11 讲", "熵与第二定律", "为什么热量只朝一个方向流动")),
}

PAGE = """<!doctype html><html lang="{lang}"><meta charset="utf-8"><style>
*{{margin:0;box-sizing:border-box}}body{{width:1280px;height:720px;background:{bg};position:relative;overflow:hidden;font-family:"Avenir Next","PingFang SC",sans-serif}}
i{{position:absolute;left:0;top:0;width:15px;height:720px;background:{accent}}}
div{{position:absolute;left:88px;top:0;height:640px;display:flex;flex-direction:column;justify-content:center;width:640px}}
p{{color:{accent};font-weight:700;font-size:26px;letter-spacing:{space};text-transform:uppercase}}
h1{{color:{ink};font-weight:700;font-size:{size}px;line-height:1.14;margin:20px 0 26px;letter-spacing:-.01em;white-space:nowrap}}
span{{color:{soft};font-size:30px;font-weight:500}}svg{{position:absolute;inset:0}}
</style><i></i><div><p>{eyebrow}</p><h1>{title}</h1><span>{sub}</span></div><svg width="1280" height="720" viewBox="0 0 1280 720">{art}</svg></html>"""

def main():
    out = pathlib.Path(sys.argv[1]).resolve()
    for name, (accent, dark, art, en, zh) in SLIDES.items():
        for lang, (eyebrow, title, sub) in (("en", en), ("zh", zh)):
            folder = out / lang
            folder.mkdir(parents=True, exist_ok=True)
            page = folder / f"{name}.html"
            page.write_text(PAGE.format(lang=lang, bg=NIGHT if dark else PAPER, accent=accent, ink="#f8fafc" if dark else INK, soft="#94a3b8" if dark else "#6b6a72",
                                        size=68 if lang == "zh" else 64, space=".02em" if lang == "en" else ".04em", eyebrow=eyebrow, title=title, sub=sub, art=art()))
            chrome.shoot(page, folder / f"{name}.png", 1280, 720, 1.5)
            page.unlink()

main()
