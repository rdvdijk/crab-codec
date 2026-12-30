"""Draws the figures of docs/how-crab-works.md from the recorded steps of the codec."""

import csv
import math
from html import escape

STYLE = """
.ink{fill:#191919}.dim{fill:#666}.a{fill:#257de0}.b{fill:#d1600a}.c{fill:#1c8a6a}.none{fill:none}
.pa{fill:#257de022}.pb{fill:#d1600a22}.pc{fill:#1c8a6a22}.pn{fill:#8883}
.sa{stroke:#257de0}.sb{stroke:#d1600a}.sc{stroke:#1c8a6a}.sn{stroke:#8f8f8f}.sg{stroke:#8884}
text{font:13px system-ui,-apple-system,"Segoe UI",sans-serif}.small{font-size:12px}.bold{font-weight:600}
.mono{font:14px ui-monospace,Consolas,monospace}
@media(prefers-color-scheme:dark){.ink{fill:#efefef}.dim{fill:#a5a5a5}
.a{fill:#4f9df2}.b{fill:#ee8434}.c{fill:#37b28c}.sa{stroke:#4f9df2}.sb{stroke:#ee8434}.sc{stroke:#37b28c}
.pa{fill:#4f9df233}.pb{fill:#ee843433}.pc{fill:#37b28c33}}
"""
WIDTH = 760


class Drawing:
    def __init__(self, height, description):
        self.height, self.description, self.parts = height, description, []

    def add(self, name, css, content="", **attributes):
        fields = "".join(
            f' {key.replace("_", "-")}="{round(v, 2) if isinstance(v, float) else v}"'
            for key, v in attributes.items()
        )
        self.parts.append(f'<{name} class="{css}"{fields}>{content}</{name}>')

    def text(self, x, y, content, css="ink", anchor="start"):
        self.add("text", css, escape(str(content)), x=x, y=y, text_anchor=anchor)

    def box(self, x, y, width, height, css="pn", radius=6):
        self.add("rect", css, x=x, y=y, width=max(width, 0.5), height=max(height, 0), rx=radius)

    def line(self, points, css="sn", width=1.5, dash=None):
        extra = {"stroke_dasharray": dash} if dash else {}
        joined = " ".join(f"{x:.1f},{y:.1f}" for x, y in points)
        self.add("polyline", f"none {css}", points=joined, stroke_width=width, **extra)

    def dot(self, x, y, css="a", radius=3.0):
        self.add("circle", css, cx=x, cy=y, r=radius)

    def arrow(self, x1, y1, x2, y2, css="n", width=1.5):
        angle = math.atan2(y2 - y1, x2 - x1)
        back = [(x2 - 8 * math.cos(angle + s), y2 - 8 * math.sin(angle + s)) for s in (-0.45, 0.45)]
        end = (x2 - 6 * math.cos(angle), y2 - 6 * math.sin(angle))
        self.line([(x1, y1), end], f"s{css}", width)
        points = " ".join(f"{x:.1f},{y:.1f}" for x, y in [(x2, y2), *back])
        self.add("polygon", "dim" if css == "n" else css, points=points)

    def labelled_box(self, x, y, width, height, lines, css="pn"):
        self.box(x, y, width, height, css)
        top = y + height / 2 - (len(lines) - 1) * 8.5 + 4.5
        for i, content in enumerate(lines):
            style = "ink bold" if i == 0 else "dim small"
            self.text(x + width / 2, top + i * 17, content, style, "middle")

    def svg(self):
        return (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {self.height}" '
            f'role="img" aria-label="{escape(self.description)}"><style>{STYLE}</style>'
            + "\n".join(self.parts)
            + "</svg>\n"
        )


def scale(low, high, start, end):
    return lambda x: start + (x - low) / (high - low) * (end - start)


def left_channel(trace, start, count):
    return trace["samples"][2 * start : 2 * (start + count) : 2]


def samples(trace):
    d = Drawing(300, "A smooth sound wave with evenly spaced dots that mark the samples")
    values = left_channel(trace, 52_000, 45)
    top = max(map(abs, values)) * 1.15
    x, y = scale(0, len(values) - 1, 70, 740), scale(-top, top, 250, 20)
    d.line([(70, y(0)), (740, y(0))])
    curve = []
    for i in range(len(values) - 1):
        p = [values[max(min(j, len(values) - 1), 0)] for j in range(i - 1, i + 3)]
        for k in range(8):
            t = k / 8
            v = p[1] + 0.5 * t * (
                p[2] - p[0] + t * (2 * p[0] - 5 * p[1] + 4 * p[2] - p[3] + t * (3 * (p[1] - p[2]) + p[3] - p[0]))
            )
            curve.append((x(i + t), y(v)))
    for i, v in enumerate(values):
        d.line([(x(i), y(0)), (x(i), y(v))], "sg", 1)
    d.line(curve, "sn", 2)
    for i, v in enumerate(values):
        d.dot(x(i), y(v), radius=3.5)
    loudest = max(range(5, 40), key=lambda i: values[i])
    d.text(x(loudest) - 9, y(values[loudest]) - 8, f"one sample: {values[loudest]:,}", "a bold", "end")
    for v in (-5000, -2500, 0, 2500, 5000):
        d.text(62, y(v) + 4, f"{v:,}", "dim small", "end")
    d.text(70, 282, "0", "dim small", "middle")
    d.text(740, 282, f"{(len(values) - 1) / 44.1:.1f} ms", "dim small", "end")
    d.text(405, 282, "time", "dim small", "middle")
    return d


def pipeline(_):
    d = Drawing(330, "The steps of the encoder from left to right, and the same steps back for the decoder")
    steps = [
        (["Audio", "samples"], "pn"),
        (["Frames", "2 seconds each"], "pn"),
        (["Predict", "from the past"], "pa"),
        (["Subtract", "keep the errors"], "pb"),
        (["Shorten", "entropy coding"], "pc"),
        ([".crab file"], "pn"),
    ]
    d.text(10, 22, "Encoding", "ink bold")
    d.text(10, 192, "Decoding", "ink bold")
    for i, (lines, css) in enumerate(steps):
        d.labelled_box(10 + i * 126, 36, 108, 62, lines, css)
        if i:
            d.arrow(10 + i * 126 - 17, 67, 10 + i * 126 - 1, 67)
    back = [
        ([".crab file"], "pn"),
        (["Read errors", "entropy coding"], "pc"),
        (["Predict", "exactly the same"], "pa"),
        (["Add", "error + prediction"], "pb"),
        (["Join frames"], "pn"),
        (["Audio", "identical samples"], "pn"),
    ]
    for i, (lines, css) in enumerate(back):
        d.labelled_box(10 + i * 126, 206, 112, 62, lines, css)
        if i:
            d.arrow(10 + i * 126 - 13, 237, 10 + i * 126 - 1, 237)
    d.line([(442, 98), (442, 124), (316, 124), (316, 104)], "sn", 1.5, "4 3")
    d.arrow(316, 112, 316, 100)
    d.text(379, 142, "each sample, once it is known, helps to predict the next", "dim small", "middle")
    d.line([(444, 268), (444, 294), (318, 294), (318, 276)], "sn", 1.5, "4 3")
    d.arrow(318, 284, 318, 270)
    d.text(381, 312, "the decoder has the same past, so it makes the same prediction", "dim small", "middle")
    return d


def frames(trace):
    d = Drawing(300, "Five seconds of audio, cut into frames of two seconds that each go to another processor core")
    values = left_channel(trace, 0, 220_500)
    x, y = scale(0, 220_500, 10, 750), scale(-21_000, 21_000, 160, 20)
    colours = "abc"
    for n, start in enumerate(range(0, 220_500, 88_200)):
        end = min(start + 88_200, 220_500)
        d.box(x(start) + 2, 12, x(end) - x(start) - 4, 156, f"p{colours[n]}")
        points = []
        for at in range(start + 600, end - 600, 420):
            piece = values[at : at + 420]
            points += [(x(at), y(max(piece))), (x(at), y(min(piece)))]
        d.line(points, f"s{colours[n]}", 1)
        middle = (x(start) + x(end)) / 2
        d.text(middle, 188, f"frame {n}", "ink bold", "middle")
        d.text(middle, 205, f"{start / 44_100:g} to {end / 44_100:g} s", "dim small", "middle")
        d.arrow(middle, 214, middle, 238, colours[n])
        d.labelled_box(middle - 62, 242, 124, 44, [f"Core {n + 1}", "on its own"], f"p{colours[n]}")
    return d


def prediction(trace):
    d = Drawing(330, "A stretch of audio, and below it what is left after the prediction, which is much smaller")
    steps = trace["adaptive"]["steps"][1][12_000:12_441]
    top = max(abs(s["sample"]) for s in steps) * 1.05
    x = scale(0, len(steps) - 1, 70, 745)
    for middle, key, css, name in (
        (90, "sample", "a", "The samples"),
        (245, "residual", "b", "What is left after the prediction, on the same scale"),
    ):
        y = scale(-top, top, middle + 65, middle - 65)
        d.line([(70, y(0)), (745, y(0))], "sg", 1)
        d.line([(x(i), y(s[key])) for i, s in enumerate(steps)], f"s{css}", 1.8)
        d.text(70, middle - 74, name, f"{css} bold")
        for v in (-round(top, -3) // 2 * 1, 0, round(top, -3) // 2 * 1):
            d.text(62, y(v) + 4, f"{int(v):,}", "dim small", "end")
    d.text(745, 326, "10 ms", "dim small", "end")
    d.text(70, 326, "0", "dim small")
    return d


def scatter(trace):
    values = trace["samples"][2 * 60_000 + 1 : 2 * 60_260 + 1 : 2]
    pairs = list(zip(values, values[1:]))
    slope = sum(a * b for a, b in pairs) / sum(a * a for a, _ in pairs)
    d = Drawing(380, "Each dot is a sample plotted against the one before it. The dots lie close to a line")
    top = max(map(abs, values)) * 1.08
    x, y = scale(-top, top, 90, 470), scale(-top, top, 340, 12)
    d.line([(90, y(0)), (470, y(0))], "sg", 1)
    d.line([(x(0), 12), (x(0), 340)], "sg", 1)
    chosen = sorted(pairs, key=lambda p: -abs(p[1] - slope * p[0]))[:60:4]
    for a, b in pairs:
        d.dot(x(a), y(b), "a", 2.2)
    d.line([(x(-top), y(-top * slope)), (x(top), y(top * slope))], "sn", 2)
    for a, b in chosen:
        d.line([(x(a), y(b)), (x(a), y(slope * a))], "sb", 1.8)
    d.text(280, 366, "the previous sample", "dim small", "middle")
    d.add("text", "dim small", "this sample", x=0, y=0, text_anchor="middle", transform="translate(70 176) rotate(-90)")
    d.text(500, 60, "One dot for each sample", "a bold")
    d.text(500, 100, "The best line through them:", "ink bold")
    d.text(500, 119, f"prediction = {slope:.3f} × previous", "ink")
    d.text(500, 159, "Some of the errors", "b bold")
    d.text(500, 178, "Least squares makes the sum of", "dim small")
    d.text(500, 194, "all squared errors the smallest", "dim small")
    d.text(500, 210, "that any line can give.", "dim small")
    return d


def orders(trace):
    d = Drawing(310, "The average error drops steeply with the first few coefficients and slowly after that")
    alone, both = trace["orders"]["alone"], trace["orders"]["both"]
    x = scale(0, 24, 70, 600)
    y = scale(math.log2(50), math.log2(1600), 255, 20)
    for v in (50, 100, 200, 400, 800, 1600):
        d.line([(70, y(math.log2(v))), (600, y(math.log2(v)))], "sg", 1)
        d.text(62, y(math.log2(v)) + 4, v, "dim small", "end")
    for values, css, name, dy in ((alone, "b", "only this channel", -8), (both, "a", "both channels", 5)):
        d.line([(x(i), y(math.log2(v))) for i, v in enumerate(values)], f"s{css}", 2)
        for i, v in enumerate(values):
            d.dot(x(i), y(math.log2(v)), css, 3)
        i = len(values) - 1
        d.text(x(i) + 10, y(math.log2(values[i])) + dy, f"{name}: {values[i]:.0f}", f"{css} bold")
    d.text(x(0) + 9, y(math.log2(alone[0])) + 12, f"no prediction: {alone[0]:,.0f}", "ink")
    for n in range(0, 25, 4):
        d.text(x(n), 275, n, "dim small", "middle")
    d.text(335, 299, "number of coefficients", "dim small", "middle")
    return d


def pair(_):
    d = Drawing(265, "Which samples of both channels each prediction uses")
    for block, (title, target, last) in enumerate(
        (("First channel of the pair", 0, 0), ("Second channel of the pair", 1, 1))
    ):
        left = 10 + block * 385
        d.text(left, 20, title, "ink bold")
        for channel in range(2):
            y = 60 + channel * 70
            d.text(left, y + 5, ("left", "right")[channel], "dim small")
            for i in range(9):
                x = left + 52 + i * 34
                own = channel == target
                if i < 8 and own or not own and 4 <= i < 8 + last:
                    d.box(x - 12, y - 12, 24, 24, "pa" if own else "pc", 5)
                    d.dot(x, y, "a" if own else "c", 4.5)
                elif i == 8 and own:
                    d.box(x - 14, y - 14, 28, 28, "pb", 5)
                    d.text(x, y + 5, "?", "b bold", "middle")
                else:
                    d.dot(x, y, "pn", 4.5)
        d.text(left + 52 + 8 * 34, 176, "now", "dim small", "middle")
        d.arrow(left + 52, 172, left + 52 + 6.9 * 34, 172)
        d.text(left + 52, 192, "time", "dim small")
    d.dot(20, 228, "a", 5)
    d.text(32, 232, "past samples of the channel itself")
    d.dot(270, 228, "c", 5)
    d.text(282, 232, "samples of the other channel, half as many")
    d.text(580, 232, "?", "b bold")
    d.text(594, 232, "predicted")
    d.text(10, 256, "Drawn with 8 + 4 samples. The second channel also sees the current sample of the first.", "dim small")
    return d


def memory(_):
    d = Drawing(290, "How much older blocks count for a solver with a long memory and one with a short memory")
    for row, (name, shift, css) in enumerate(
        (("16 + 8 coefficients, long memory", 4, "a"), ("8 + 4 coefficients, short memory", 2, "c"))
    ):
        base = 125 + row * 125
        d.text(10, base - 98, name, f"{css} bold")
        for i in range(30):
            weight = (1 - 0.5**shift) ** i
            d.box(705 - i * 23.5, base - 80 * weight, 19, 80 * weight, css, 2)
        d.line([(10, base), (728, base)], "sn", 1)
    d.text(728, 270, "latest block", "dim small", "end")
    d.arrow(640, 266, 30, 266)
    d.text(30, 286, "older blocks of 128 samples (2.9 ms at 44.1 kHz)", "dim small")
    return d


def adaptive_filter(_):
    d = Drawing(330, "A filter multiplies recent inputs by weights and adds them, and its error adjusts the weights")
    heights = [6, -14, 20, -9, -22, 17, 26, -18]
    weights = [2, -4, 5, 3, -9, 8, -17, 24]
    d.text(10, 20, "Latest inputs", "a bold")
    d.text(10, 128, "Weights", "c bold")
    for i in range(8):
        x = 130 + i * 46
        d.line([(x - 15, 50), (x + 15, 50)], "sg", 1)
        d.box(x - 9, 50 - max(heights[i], 0), 18, abs(heights[i]), "a", 2)
        d.text(x, 98, "×", "dim", "middle")
        d.line([(x - 15, 130), (x + 15, 130)], "sg", 1)
        d.box(x - 9, 130 - max(weights[i], 0), 18, abs(weights[i]), "c", 2)
        d.line([(x, 158), (291, 184)], "sn", 1)
    d.arrow(291, 184, 291, 198)
    d.labelled_box(226, 200, 130, 46, ["Add up", "the prediction"], "pc")
    d.arrow(356, 223, 432, 223)
    d.labelled_box(436, 200, 130, 46, ["Compare", "with the real one"], "pb")
    d.labelled_box(620, 200, 130, 46, ["Error", "to the next filter"], "pb")
    d.arrow(566, 223, 616, 223)
    d.line([(501, 200), (501, 130), (486, 130)], "sb", 1.8)
    d.arrow(520, 130, 478, 130, "b")
    d.text(524, 124, "nudge every weight a little,", "b bold")
    d.text(524, 142, "so that the error would have", "b bold")
    d.text(524, 160, "been smaller", "b bold")
    d.arrow(501, 284, 501, 250)
    d.text(501, 302, "the real input", "ink", "middle")
    return d


def cascade(trace):
    d = Drawing(200, "The average size of what is left after each step")
    steps = trace["adaptive"]["steps"][1][2_000:]
    mean = lambda f: sum(abs(f(s)) for s in steps) / len(steps)  # noqa: E731
    rows = [
        ("The samples", mean(lambda s: s["sample"]), "a"),
        ("After the solvers", mean(lambda s: s["sample"] - s["first"]), "c"),
        ("After the filters", mean(lambda s: s["residual"]), "b"),
    ]
    x = scale(0, rows[0][1], 0, 500)
    for i, (name, value, css) in enumerate(rows):
        y = 16 + i * 56
        d.text(150, y + 24, name, "ink", "end")
        d.box(162, y, x(value), 38, css, 4)
        d.text(172 + x(value), y + 24, f"{value:,.0f}", "ink bold")
    d.text(162, 192, "average distance from zero, in steps of a 16-bit sample", "dim small")
    return d


def histogram(trace):
    d = Drawing(290, "Prediction errors are concentrated around zero, and samples are spread out")
    steps = trace["adaptive"]["steps"][1][2_000:]
    size = 20
    x = scale(-600, 600, 40, 740)
    for key, css in (("sample", "a"), ("residual", "b")):
        counts = {}
        for s in steps:
            n = s[key] // size
            counts[n] = counts.get(n, 0) + 1
        shares = {n: 100 * c / len(steps) for n, c in counts.items()}
        points = [(x(-600), 240)]
        for n in range(-600 // size, 600 // size):
            y = 240 - shares.get(n, 0) * 13
            points += [(x(n * size), y), (x((n + 1) * size), y)]
        points.append((x(600), 240))
        joined = " ".join(f"{a:.1f},{b:.1f}" for a, b in points)
        d.add("polygon", f"p{css} s{css}", points=joined, stroke_width=1.5)
    d.line([(40, 240), (740, 240)], "sn", 1)
    for v in (-600, -300, 0, 300, 600):
        d.text(x(v), 260, v, "dim small", "middle")
    d.text(x(75), 60, "prediction errors: mostly small", "b bold")
    d.text(740, 206, "samples: spread over", "a bold", "end")
    d.text(740, 223, "thousands of values", "a bold", "end")
    d.text(390, 282, "value", "dim small", "middle")
    return d


def split(trace):
    step = trace["adaptive"]["steps"][1][6_001]
    residual, low = step["residual"], step["split"]
    number = 2 * residual if residual >= 0 else -2 * residual - 1
    bits = f"{number:010b}"
    d = Drawing(230, "A prediction error becomes a number whose highest bits are modelled and whose low bits are not")
    d.labelled_box(10, 20, 150, 52, ["Prediction error", str(residual)], "pb")
    d.arrow(160, 46, 206, 46)
    d.labelled_box(210, 20, 150, 52, ["As a number", str(number)], "pn")
    d.arrow(360, 46, 406, 46)
    for i, bit in enumerate(bits):
        high = i < len(bits) - low
        d.box(410 + i * 33, 24, 29, 44, "pa" if high else "pn", 5)
        d.text(424 + i * 33, 51, bit, "ink mono", "middle")
    middle = 410 + (len(bits) - low) * 33
    d.line([(410, 82), (410, 90), (middle - 5, 90), (middle - 5, 82)], "sa", 1.8)
    d.line([(middle, 82), (middle, 90), (736, 90), (736, 82)], "sn", 1.8)
    d.arrow((405 + middle) / 2, 92, (405 + middle) / 2 - 70, 134, "a")
    d.arrow((middle + 736) / 2, 92, (middle + 736) / 2 + 5, 134)
    d.labelled_box(290, 138, 215, 62, [f"Quotient: {number >> low}", f"learned probabilities, {step['bits'] - low:.1f} bits"], "pa")
    d.labelled_box(530, 138, 215, 62, [f"Low bits: {number % 2**low}", f"practically random, {low} bits"], "pn")
    d.text(10, 160, f"In total {step['bits']:.1f} bits", "ink bold")
    d.text(10, 179, "instead of 16", "dim")
    return d


def intervals(_):
    d = Drawing(265, "A range is divided again and again, by the probability of each symbol")
    shares = [("A", 0.5), ("B", 0.25), ("C", 0.25)]
    low, high = 0.0, 1.0
    for row, chosen in enumerate("ACB"):
        y = 34 + row * 78
        x = scale(low, high, 130, 740)
        d.text(10, y + 22, ("First: A", "Then: C", "Then: B")[row], "ink bold")
        start = low
        for name, share in shares:
            end = start + share * (high - low)
            picked = name == chosen
            d.box(x(start) + 1, y, x(end) - x(start) - 2, 34, "a" if picked else "pn", 4)
            d.text((x(start) + x(end)) / 2, y + 22, f"{name}  {share:.0%}", "ink bold" if picked else "dim", "middle")
            if picked:
                following = (start, end)
            start = end
        d.text(x(low) + 5, y - 6, f"{low:g}", "dim small")
        d.text(x(high) - 5, y - 6, f"{high:g}", "dim small", "end")
        if row < 2:
            d.line([(x(following[0]), y + 34), (130, y + 78)], "sa", 1, "3 3")
            d.line([(x(following[1]), y + 34), (740, y + 78)], "sa", 1, "3 3")
        low, high = following
    d.text(130, 252, f"Any number from {low:g} to {high:g} means “ACB”. Its size, 1/{1 / (high - low):.0f}, costs {math.log2(1 / (high - low)):.0f} bits.", "ink")
    return d


def blocks(trace):
    d = Drawing(390, "How the encoder divided the first frame into blocks, and the coefficients of one block")
    stored = trace["stored"]
    d.text(10, 20, "The first frame of the recording, as the encoder divided it", "ink bold")
    x = scale(0, stored["samples"], 10, 750)
    values = left_channel(trace, 0, stored["samples"])
    y = scale(-21_000, 21_000, 130, 32)
    points = []
    for at in range(0, len(values), 240):
        points += [(x(at), y(max(values[at : at + 240]))), (x(at), y(min(values[at : at + 240])))]
    d.line(points, "sa", 1)
    at = 0
    for i, block in enumerate(stored["blocks"]):
        width = x(at + block["length"]) - x(at)
        d.box(x(at) + 0.7, 138, width - 1.4, 20, "pb" if i % 2 else "b", 2)
        at += block["length"]
    for part in range(0, stored["samples"], 16_384):
        d.line([(x(part), 30), (x(part), 168)], "sn", 1, "3 3")
    d.text(10, 184, "Dashed lines: parts of 16,384 samples. Blocks have 1,024 to 16,384.", "dim small")
    chosen = stored["blocks"][5]["predictions"][0]
    d.text(10, 222, "The coefficients of the sixth block for the left channel, newest sample first", "ink bold")
    high = max(map(abs, chosen["own"])) / 2 ** chosen["shift"]
    y = scale(-high, high, 352, 238)
    for name, values, css, start, step in (("own past samples", chosen["own"], "a", 60, 14), ("other channel", chosen["other"], "c", 556, 11)):
        d.line([(start - 8, y(0)), (start + len(values) * step, y(0))], "sg", 1)
        for i, c in enumerate(values):
            height = y(0) - y(c / 2 ** chosen["shift"])
            d.box(start + i * step, y(0) - max(height, 0), step - 4, abs(height), css, 1)
        d.text(start - 6, 372, name, f"{css} bold")
    for v in (-2, 0, 2):
        d.text(44, y(v) + 4, v, "dim small", "end")
    return d


def lanes(_):
    d = Drawing(210, "Two lanes take turns to read words from one stream")
    for lane, css in ((0, "a"), (1, "c")):
        y = 24 + lane * 60
        d.labelled_box(10, y, 128, 42, [("Lane 0, left", "Lane 1, right")[lane]], f"p{css}")
        for i in range(8):
            x = 176 + i * 72
            d.labelled_box(x, y, 52, 42, [f"{('L', 'R')[lane]}{i + 1}"], f"p{css}")
            if i:
                d.arrow(x - 18, y + 21, x - 2, y + 21)
        d.arrow(138, y + 21, 172, y + 21)
    d.text(10, 176, "In the file", "ink bold")
    order = [0, 1, 1, 0, 1, 0, 0, 1]
    for i, lane in enumerate(order):
        d.box(176 + i * 60, 156, 54, 30, ("pa", "pc")[lane], 4)
        d.text(203 + i * 60, 176, "4 bytes", "dim small", "middle")
    d.text(176, 206, "Each lane takes the next 4 bytes when it runs low.", "dim small")
    return d


def file_layout(trace):
    payload = trace["file_bytes"] / 5 * 2 / 1000
    d = Drawing(230, "The parts of a CRAB file from start to end")
    parts = [
        (92, ["Summary", "128 bytes"], "pn"),
        (76, ["Header", "24 bytes"], "pn"),
        (112, ["Metadata", "tags, pictures"], "pc"),
        (100, ["Frame 0"], "pa"),
        (100, ["Frame 1"], "pa"),
        (44, ["…"], "pa"),
        (100, ["Last frame"], "pa"),
        (96, ["Footer", "index, hash"], "pb"),
    ]
    x = 4
    for width, lines, css in parts:
        d.labelled_box(x, 14, width, 60, lines, css)
        x += width + 3
    d.line([(293, 76), (10, 118)], "sa", 1, "3 3")
    d.line([(393, 76), (560, 118)], "sa", 1, "3 3")
    x = 10
    inside = [
        (78, ["Marker", "4 bytes"]),
        (78, ["Number", "4 bytes"]),
        (78, ["Samples", "4 bytes"]),
        (78, ["Size", "4 bytes"]),
        (102, ["Checksums", "3 × 4 bytes"]),
        (124, ["Payload", "coded audio"]),
    ]
    for width, lines in inside:
        d.labelled_box(x, 122, width, 60, lines, "pa")
        x += width + 2.4
    d.text(580, 148, "Inside each frame", "ink bold")
    d.text(580, 167, "28 bytes, then the audio", "dim small")
    d.text(10, 214, f"Not to scale: a payload of this recording takes about {payload:.0f} kB.", "dim small")
    return d


def trade_off(folder):
    d = Drawing(390, "Size against decoding speed of CRAB and other lossless codecs")
    tab = lambda name: list(csv.DictReader((folder / name).open(), delimiter="\t"))  # noqa: E731
    speeds = {row["name"]: float(row["decode_1"]) for row in tab("codecs.tsv")}
    rows = [row for row in tab("sizes.tsv") if row["set"] == "heldout"]
    total = lambda name: sum(int(row[name]) for row in rows)  # noqa: E731
    reference = total("flac -8 -e -p")
    x = scale(math.log2(12), math.log2(1100), 60, 735)
    y = scale(5, -7, 20, 325)
    for v in (4, 2, 0, -2, -4, -6):
        d.line([(60, y(v)), (735, y(v))], "sg", 1)
        d.text(52, y(v) + 4, f"{v:+d}%" if v else "0%", "dim small", "end")
    for v in (16, 32, 64, 128, 256, 512, 1024):
        d.text(x(math.log2(v)), 345, f"{v}×", "dim small", "middle")
    names = {
        "crab fast": ("CRAB fast", 0, 20),
        "crab normal": ("CRAB normal", 24, 20),
        "crab max": ("CRAB max", 28, -11),
        "flac -8 -e -p": ("FLAC, smallest", 0, 20),
        "flac -5 (default)": ("FLAC, default", 0, -11),
        "wavpack (default)": ("WavPack", 0, -11),
        "wavpack -hh -x3": ("WavPack, extra", 0, 20),
        "mac extra high": ("Monkey's Audio, extra high", 0, -11),
        "ofr 2 (default)": ("OptimFROG", 0, 20),
        "ofr 10": ("OptimFROG 10", 16, 20),
    }
    for name, (shown, dx, dy) in names.items():
        size = 100 * (total(name) / reference - 1)
        at = (x(math.log2(speeds[name])), y(size))
        own = name.startswith("crab")
        d.dot(*at, "a" if own else "dim", 6 if own else 4.5)
        d.text(at[0] + dx, at[1] + dy, f"{shown} {f'{size:+.1f}%' if size else '0%'}", "a bold" if own else "ink small", "middle")
    d.text(398, 370, "decoding speed on one core, as a multiple of playing speed", "dim small", "middle")
    d.text(70, y(4) - 7, "larger files", "dim small")
    d.text(70, y(-4) + 15, "smaller files", "dim small")
    return d


FIGURES = {
    "samples": samples,
    "pipeline": pipeline,
    "frames": frames,
    "prediction": prediction,
    "scatter": scatter,
    "orders": orders,
    "pair": pair,
    "memory": memory,
    "filter": adaptive_filter,
    "cascade": cascade,
    "histogram": histogram,
    "split": split,
    "intervals": intervals,
    "blocks": blocks,
    "lanes": lanes,
    "file": file_layout,
}


def draw_all(trace, latest_run):
    drawn = {name: draw(trace).svg() for name, draw in FIGURES.items()}
    drawn["trade-off"] = trade_off(latest_run).svg()
    return drawn
