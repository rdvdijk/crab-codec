"""Draws the figures of docs/implementation-guide.md from the recorded frame."""

import math
import re

import figures
from figures import scale

RIGHT = 1
AT = 50_047


class Drawing(figures.Drawing):
    def text(self, x, y, content, css="ink", anchor="start"):
        super().text(x, y, re.sub(r"(?<!\w)-(?=\d)", "−", str(content)), css, anchor)


def arrows(d, points, css="n"):
    """A line through all points, with an arrow at the end."""
    if len(points) > 2:
        d.line(points[:-1], f"s{css}")
    d.arrow(*points[-2], *points[-1], css)


def mono(d, x, y, content, css="ink", anchor="start"):
    d.text(x, y, content, f"mono {css}", anchor)


def bars(d, values, x, base, height, width, css, top=None):
    top = top or max(map(abs, values))
    for i, value in enumerate(values):
        size = height * abs(value) / top
        d.box(x + i * width, base - size if value > 0 else base, width * 0.8, size, css, 1)


def route(trace):
    d = Drawing(690, "The path of a frame through the encoder, with the function that does each step")
    rows = [
        ("1", "Fill a frame", "Encoder::write", "2 s of packed samples", "pn"),
        ("2", "Look for easy frames", "encode_frame", "constant? then stop here", "pn"),
        ("3", "Find changes", "find_changes", "Changes: gaps, copies, gain", "pn"),
        ("4", "Write the settings", "encode_adaptive", "4,096 samples at a time", "pn"),
        ("5", "Predict with solvers", "LeastSquares::predict", "first prediction, 1/256 steps", "pa"),
        ("6", "Predict with filters", "Cascade::predict", "what the solvers will miss", "pa"),
        ("7", "Round and subtract", "CodeWindows::run", "residual, a whole number", "pb"),
        ("8", "Choose probabilities", "ResidualModel::code", "a symbol and low bits", "pc"),
        ("9", "Write bits", "RangeEncoder::symbol", "bytes of the payload", "pc"),
        ("10", "Learn", "Predictor::update", "new weights and coefficients", "pa"),
        ("11", "Finish", "FrameHeader::new", "header, checksums, payload", "pn"),
    ]
    d.box(28, 246, 716, 356, "pn", 10)
    d.text(734, 264, "for every sample of both channels", "dim small", "end")
    y = 10
    centres = []
    for i, (number, name, function, result, css) in enumerate(rows):
        if i == 4:
            y += 26
        if i == 10:
            y += 22
        d.box(60, y, 230, 42, css)
        d.text(74, y + 26, number, "dim bold")
        d.text(100, y + 26, name, "ink bold")
        mono(d, 310, y + 26, function)
        d.text(530, y + 26, result, "dim small")
        centres.append(y)
        y += 57
    for i, (a, b) in enumerate(zip(centres, centres[1:])):
        d.arrow(175, a + 42, 175, b - 1)
    top, bottom = centres[4] + 21, centres[9] + 21
    arrows(d, [(60, bottom), (42, bottom), (42, top), (58, top)], "a")
    return d


def stream(trace):
    d = Drawing(342, "Samples fill a buffer, frames are encoded on several threads, and written in order")
    d.labelled_box(10, 40, 130, 56, ["Encoder::write", "pieces of any size"])
    d.arrow(140, 68, 172, 68)
    d.labelled_box(176, 40, 140, 56, ["pending", "one packed frame"], "pa")
    d.arrow(316, 68, 348, 68)
    d.labelled_box(352, 40, 140, 56, ["start_frame", "once it is full"])
    d.arrow(422, 96, 422, 134)
    d.labelled_box(352, 138, 140, 50, ["AudioHasher", "BLAKE3, in order"], "pc")
    d.arrow(492, 68, 548, 68)
    d.text(560, 24, "ThreadPool", "ink bold")
    for i, name in enumerate(("frame 0", "frame 1", "frame 2")):
        y = 34 + i * 54
        d.box(552, y, 198, 46, "pb")
        d.text(564, y + 20, name, "ink bold")
        d.text(564, y + 37, "encode_frame + CRC-32", "dim small")
        if i:
            arrows(d, [(520, 68), (520, y + 23), (548, y + 23)])
    d.labelled_box(552, 226, 198, 50, ["OrderedResults", "waits for the oldest frame"])
    d.arrow(651, 188, 651, 222)
    d.arrow(552, 251, 496, 251)
    d.labelled_box(352, 226, 140, 50, ["write_frame", "header, payload"])
    d.arrow(352, 251, 320, 251)
    d.labelled_box(176, 226, 140, 50, ["Output", "the .crab file"], "pa")
    d.text(10, 312, "The frames don't need each other, so they can be encoded at the same time.", "dim small")
    d.text(10, 330, "The file does not depend on the number of threads.", "dim small")
    return d


def choices(trace):
    d = Drawing(376, "Which questions the encoder asks about a frame, and which kind of frame follows")
    d.labelled_box(10, 14, 250, 50, ["Every moment the same?", "encode_frame"], "pb")
    d.arrow(260, 39, 418, 39)
    d.text(338, 32, "yes", "dim small", "middle")
    d.labelled_box(422, 14, 328, 50, ["CONSTANT", "one value for each channel, 3 bytes each"])
    d.arrow(135, 64, 135, 90)
    d.text(143, 82, "no", "dim small")
    d.box(10, 94, 740, 150, "pn", 10)
    d.text(24, 114, "find_changes", "ink bold")
    questions = [
        ("Low bits always 0?", "all channels together", "unused_bits", "shift them out"),
        ("Copy of the last one?", "compare all samples", "COPIED", "store nothing"),
        ("Values never used?", "UsedValues::find", "SPARSE", "number only used values"),
        ("Amplified?", "amplified::find", "AMPLIFIED", "divide by the factor"),
    ]
    for i, (question, how, kind, what) in enumerate(questions):
        x = 22 + i * 181
        d.labelled_box(x, 126, 173, 46, [question, how], "pb")
        d.arrow(x + 86, 172, x + 86, 190)
        d.text(x + 86, 206, kind, "ink bold", "middle")
        d.text(x + 86, 223, what, "dim small", "middle")
    d.arrow(135, 244, 135, 270)
    d.text(143, 262, "choose takes the best Changes. In our frame nothing was found: DENSE", "dim small")
    d.labelled_box(10, 274, 250, 50, ["encode", "steps 4 to 10"], "pa")
    d.arrow(260, 299, 418, 299)
    d.text(338, 292, "not larger", "dim small", "middle")
    d.labelled_box(422, 274, 328, 50, ["ADAPTIVE", "our frame: 163,583 bytes instead of 352,800"], "pa")
    arrows(d, [(135, 324), (135, 350), (418, 350)])
    d.text(338, 343, "larger than the samples", "dim small", "middle")
    d.text(426, 354, "VERBATIM: the samples as they are", "ink")
    return d


def settings_bytes(trace):
    d = Drawing(146, "The 30 bytes at the start of the payload")
    data = bytes.fromhex(trace["settings"])
    assert len(data) == 30
    groups = [
        (1, "kind", "adaptive", "pn"), (1, "unused", "0 bits", "pn"), (1, "solvers", "2", "pa"),
        (3, "solver A", "16, 128, 4", "pa"), (3, "solver B", "8, 128, 2", "pa"),
        (1, "filters", "3", "pc"), (6, "filter 1", "512, 128, 5500", "pc"),
        (6, "filter 2", "256, 32, 5500", "pc"), (6, "filter 3", "16, 0, 2949", "pc"),
        (2, "channels", "both dense", "pb"),
    ]
    at = 0
    for size, name, value, css in groups:
        first_row = at < 10
        width = 74 if first_row else 37
        x, y = 10 + (at if first_row else at - 10) * width, 10 if first_row else 80
        d.box(x + 1, y, size * width - 3, 26, css, 4)
        for i in range(size):
            mono(d, x + (i + 0.5) * width, y + 18, f"{data[at + i]:02x}", "ink", "middle")
        d.text(x + size * width / 2, y + 41, name, "ink small", "middle")
        d.text(x + size * width / 2, y + 55, value, "dim small", "middle")
        at += size
    return d


def window(trace):
    d = Drawing(250, "The windows of a channel, and one of them in detail. It starts with the last 33 samples of the one before it")
    d.text(10, 22, "All samples of one channel", "ink bold")
    d.box(10, 32, 740, 28, "pn", 4)
    count, size = len(trace["samples"][RIGHT]), 4096
    x = scale(0, count, 10, 750)
    ours = AT // size
    d.box(x(ours * size), 32, x(size) - x(0), 28, "a", 1)
    for start in range(size, count, size):
        d.line([(x(start), 32), (x(start), 60)], "sg", 1)
    d.text(x((ours + 0.5) * size), 22, f"window {ours + 1} of {math.ceil(count / size)}", "a bold", "middle")
    d.line([(x(ours * size), 60), (100, 104)], "sg", 1)
    d.line([(x((ours + 1) * size), 60), (750, 104)], "sg", 1)
    d.box(10, 104, 90, 40, "pn", 4)
    d.box(100, 104, 650, 40, "pa", 4)
    d.text(55, 128, "33 old", "ink", "middle")
    d.text(425, 128, "4,096 new samples", "ink bold", "middle")
    d.text(10, 164, "Windows::advance keeps these", "dim small")
    d.text(425, 164, "Changes::apply adds these, as i32", "dim small", "middle")
    d.text(10, 200, "Prediction at the first new sample already needs older ones: 16 in normal, and up to 32 in max.", "dim small")
    d.text(10, 218, "One more is needed for the shortcut of step 10. Before the start of a frame, all 33 are 0.", "dim small")
    return d


def order(trace):
    d = Drawing(268, "The order in which the samples of two channels are coded, and what the newest one can use")
    for row, name in enumerate(("left", "right")):
        d.text(10, 65 + row * 92, name, "ink bold")
    x = lambda t: 130 + t * 130  # noqa: E731
    for t in range(5):
        for row in range(2):
            y = 60 + row * 92
            number = 2 * t + row + 1
            now, later = number == 8, number > 8
            d.box(x(t) - 24, y - 20, 48, 40, "pb" if now else "pn" if later else "pa" if row else "pc", 6)
            d.text(x(t), y + 5, number, "b bold" if now else "dim" if later else "ink", "middle")
        d.text(x(t), 204, ("t − 3", "t − 2", "t − 1", "t", "t + 1")[t], "dim small", "middle")
        if t < 4:
            d.line([(x(t), 82), (x(t), 126)], "sn", 1.5)
            d.arrow(x(t), 122, x(t), 130)
            d.arrow(x(t) + 25, 140, x(t + 1) - 25, 74)
    d.text(10, 236, "Number 8 is predicted from past samples of the right channel, and from the left one including number 7.", "dim small")
    d.text(10, 254, "Number 7 could not use number 8. It had to do with number 6 and older ones of the right channel.", "dim small")
    return d


def one_sample(trace):
    e = trace["example"]
    learned = e["learned"]
    d = Drawing(560, "The numbers of one sample, from the known past to the bits, and back to the predictors")
    d.labelled_box(10, 30, 170, 50, ["Right channel", f"past samples, last {e['own'][-1]}"], "pa")
    d.labelled_box(10, 92, 170, 50, ["Left channel", f"past samples, last {e['other'][-1]}"], "pc")
    for i, solver in enumerate(e["solvers"]):
        y = 30 + i * 62
        d.labelled_box(240, y, 170, 50, [f"Solver {('A (16 + 8)', 'B (8 + 4)')[i]}", f"{solver['prediction'] / 256:.2f}"], "pa")
        for source in (55, 117):
            d.arrow(180, source, 238, y + 25)
        d.arrow(410, y + 25, 452, 86)
    d.labelled_box(456, 60, 156, 52, ["Weighted average", f"{e['first'] / 256:.2f}"], "pa")
    d.arrow(612, 86, 648, 86)
    d.labelled_box(10, 190, 170, 50, ["Errors of the solvers", "of both channels"], "pc")
    names = ["Filter 1", "Filter 2", "Filter 3"]
    for i, f in enumerate(e["filters"]):
        x = 240 + i * 126
        d.labelled_box(x, 184, 112, 62, [names[i], f"{f['p'] / 256:.2f}", f"× {f['m']:.3f}"], "pa")
        d.arrow(x + 56, 246, x + 56, 274)
        if i:
            d.arrow(x - 14, 215, x - 1, 215)
    d.arrow(180, 207, 238, 207)
    arrows(d, [(180, 223), (210, 223), (210, 172), (422, 172), (422, 182)])
    d.labelled_box(240, 278, 364, 34, [f"Sum: {e['second'] / 256:.2f}"], "pa")
    d.labelled_box(652, 60, 98, 52, ["Add", f"{(e['first'] + e['second']) / 256:.2f}"], "pb")
    arrows(d, [(604, 295), (701, 295), (701, 114)])
    d.labelled_box(622, 0, 128, 36, [f"Round up: {e['prediction']}"], "pb")
    d.arrow(701, 60, 701, 38)
    d.labelled_box(10, 350, 200, 50, ["Real sample − prediction", f"{e['sample']} − ({e['prediction']}) = {e['residual']}"], "pb")
    d.arrow(210, 375, 246, 375)
    number = 2 * e["residual"]
    low = e["log"][1]
    d.labelled_box(250, 350, 220, 50, [f"Number {number} = {number >> low[2]} × {1 << low[2]} + {low[0]}", "quotient and low bits"], "pc")
    d.arrow(470, 375, 506, 375)
    bits = 15 - math.log2(e["log"][0][1])
    d.labelled_box(510, 350, 240, 50, [f"{bits:.2f} + {low[2]} = {bits + low[2]:.2f} bits", "added to the payload"], "pc")
    d.text(10, 440, "Then everything learns from the real sample:", "ink bold")
    d.labelled_box(10, 452, 236, 62, ["Mix", "→ " + ", ".join(f"{m:.3f}" for m in learned["mix"])], "pa")
    d.labelled_box(256, 452, 236, 62, ["Filter weights", "944 small steps"], "pa")
    d.labelled_box(502, 452, 248, 62, ["Solver coefficients", "24 + 12 new ones, every 128 samples"], "pa")
    d.text(10, 540, f"Right channel, sample {AT:,} of the frame. Predictions are shown in sample steps; the code counts in units of 1/256.", "dim small")
    return d


def coefficients(trace):
    e = trace["example"]
    d = Drawing(300, "The coefficients of solver A for past samples of both channels")
    c = [x / 2**24 for x in e["solvers"][0]["c"]]
    top = max(map(abs, c))
    base, height = 140, 100
    d.line([(10, base), (750, base)], "sn", 1)
    for i, value in enumerate(c):
        own = i < 16
        x = 12 + i * 29 + (0 if own else 40)
        size = height * abs(value) / top
        d.box(x, base - size if value > 0 else base, 23, size, "a" if own else "c", 2)
        back = 16 - i if own else 23 - i
        d.text(x + 11, 264, f"−{back}" if back else "now", "dim small", "middle")
        if abs(value) > 0.7:
            d.text(x + 11, base - size - 6 if value > 0 else base + size + 14, f"{value:.2f}", "ink small", "middle")
    d.text(12, 20, "16 past samples of the right channel", "a bold")
    d.text(516, 20, "8 samples of the left channel", "c bold")
    d.text(12, 290, "how many samples back", "dim small")
    return d


def cascade(trace):
    e = trace["example"]
    left_over = e["learned"]["left_over"]
    d = Drawing(396, "Each filter predicts what is left after the one before it, and its error goes to the next one")
    d.labelled_box(10, 120, 118, 56, ["Left over by", "the solvers", f"{left_over / 256:.2f}"], "pb")
    value = left_over
    for i, f in enumerate(e["filters"]):
        x = 176 + i * 196
        d.arrow(x - 48 if i == 0 else x - 74, 148, x - 4, 148)
        taps = " + ".join(map(str, f["parts"]))
        d.labelled_box(x, 112, 118, 72, [f"Filter {i + 1}", f"{taps} taps", f"predicts {f['p'] / 256:.2f}"], "pa")
        value -= f["p"]
        if i == 2:
            d.text(x + 128, 156, "is left", "dim small")
        d.text(x + 157 if i < 2 else x + 128, 138, f"{value / 256:.2f}", "b bold", "middle" if i < 2 else "start")
        if i < 2:
            d.line([(x + 118, 148), (x + 124, 148)], "sn")
        d.arrow(x + 59, 112, x + 59, 74)
        d.text(x + 66, 98, f"× {f['m']:.3f}", "dim small")
        if len(f["parts"]) > 1:
            d.arrow(x + 59, 224, x + 59, 188)
    d.labelled_box(176, 224, 314, 44, ["Errors of the solvers of the left channel", f"the newest is {e['other_error'] / 256:.2f}"], "pc")
    d.box(176, 40, 510, 32, "pc")
    d.text(431, 61, f"Cascade::predict adds them up: {e['combined'] / 256:.2f}", "ink bold", "middle")
    d.text(10, 292, "While the prediction is made, the numbers in orange don't exist yet. The filters predict from older inputs.", "dim small")
    d.text(10, 310, "Once the sample is known, Cascade::update passes the numbers in orange from filter to filter, and every filter learns.", "dim small")
    d.text(10, 346, f"The solvers missed by {left_over / 256:.2f}. The filters expected {e['combined'] / 256:.2f} of that, so {(left_over - e['combined']) / 256:.2f} is left.", "ink")
    d.text(10, 366, f"The prediction can only be a whole number, so the residual becomes {e['residual']}.", "ink")
    return d


def weights(trace):
    own, other = trace["example"]["weights"]
    d = Drawing(300, "The 512 and 128 weights of the first filter, which are largest for the newest inputs")
    top = max(map(abs, own + other))
    for values, base, css, name in ((own, 90, "a", "512 inputs from the right channel itself"), (other, 220, "c", "128 inputs from the left channel")):
        width = 740 / 512
        start = 750 - len(values) * width
        d.line([(start, base), (750, base)], "sg", 1)
        x = scale(0, len(values) - 1, start, 750)
        y = scale(-top, top, base + 60, base - 60)
        d.line([(x(i), y(v)) for i, v in enumerate(values)], f"s{css}", 1.4)
        d.text(10, base - 62 if css == "a" else base + 4, name, f"{css} bold")
    d.text(750, 292, "newest input", "dim small", "end")
    d.text(10, 292, "512 inputs ago (11.6 ms)", "dim small")
    return d


def split(trace):
    e = trace["example"]
    residual = e["residual"]
    number, low_bits = 2 * residual, e["log"][1][2]
    d = Drawing(250, "The residual becomes a number without a sign, and its bits are split in two parts")
    d.text(10, 22, "First: number the residuals from small to large", "ink bold")
    for i, value in enumerate((0, -1, 1, -2, 2, -3, 3)):
        d.box(10 + i * 52, 34, 46, 44, "pn", 4)
        d.text(33 + i * 52, 52, f"{value}".replace("-", "−"), "ink", "middle")
        d.text(33 + i * 52, 70, i, "dim small", "middle")
    d.text(386, 60, "…", "ink")
    d.box(410, 34, 56, 44, "pb", 4)
    d.text(438, 52, residual, "ink bold", "middle")
    d.text(438, 70, number, "b small", "middle")
    d.text(486, 52, "the residual", "dim small")
    d.text(486, 70, "its number", "dim small")
    d.text(10, 118, f"Then: split the number after {low_bits} bits", "ink bold")
    digits = f"{number:08b}"
    for i, digit in enumerate(digits):
        high = i < 8 - low_bits
        x = 10 + i * 40 + (0 if high else 16)
        d.box(x, 130, 36, 38, "pa" if high else "pc", 4)
        mono(d, x + 18, 154, digit, "ink bold", "middle")
    d.text(86, 190, f"quotient {number >> low_bits}", "a bold", "middle")
    d.text(262, 190, f"low bits {number % (1 << low_bits)}", "c bold", "middle")
    d.text(86, 208, "coded with probabilities", "dim small", "middle")
    d.text(262, 208, "copied as they are", "dim small", "middle")
    d.text(386, 146, "The split follows the average size of recent", "dim small")
    d.text(386, 163, "residuals. So the quotient is mostly small, and", "dim small")
    d.text(386, 180, "the low bits are practically random.", "dim small")
    return d


def tables(trace):
    e = trace["example"]
    d = Drawing(330, "The probabilities of the 16 quotients in both tables, and their average")
    chances = lambda ends: [b - a for a, b in zip([0, *ends], ends)]  # noqa: E731
    symbol = 1
    for row, (ends, css, name) in enumerate(
        ((e["tables"][0], "a", "Table 1"), (e["tables"][1], "c", "Table 2"), (e["ends"], "b", "Average"))
    ):
        left, base = 10 + row * 252, 170
        d.text(left, 22, name, f"{css} bold")
        values = [v / 32_768 for v in chances(ends)]
        for i, v in enumerate(values):
            d.box(left + i * 14.6, base - v * 380, 12, v * 380, css if row < 2 or i == symbol else "pb", 1)
        d.line([(left, base), (left + 234, base)], "sn", 1)
        d.text(left + 6, base + 16, "0", "dim small", "middle")
        d.text(left + 225, base + 16, "15", "dim small", "middle")
        d.text(left + 234, 44, f"quotient {symbol}: {values[symbol]:.1%}", "ink small", "end")
    d.text(10, 222, "The average, as one line of 32,768 parts:", "ink bold")
    x = scale(0, 32_768, 10, 750)
    start = 0
    for i, end in enumerate(e["ends"]):
        d.box(x(start), 234, x(end) - x(start) - 1, 34, "b" if i == symbol else "pb", 1)
        if x(end) - x(start) > 24:
            d.text((x(start) + x(end)) / 2, 256, i, "ink bold", "middle")
        start = end
    first, last = e["ends"][symbol - 1], e["ends"][symbol]
    d.text(x(first), 286, f"{first:,}", "dim small", "middle")
    d.text(x(last), 286, f"{last:,}", "dim small", "middle")
    d.text(10, 316, f"Quotient {symbol} gets {last - first:,} of the {32_768:,} parts, which costs log2(32,768 / {last - first:,}) = {15 - math.log2(last - first):.2f} bits.", "ink")
    return d


def interval(trace):
    e = trace["example"]
    d = Drawing(330, "The range of the coder becomes the part that belongs to the symbol, and then the part of the low bits")
    x = lambda f: 10 + 740 * f  # noqa: E731
    symbol, low = e["log"]
    ends = [0, *e["ends"]]
    d.text(10, 20, "The range before this sample, divided by the table", "ink bold")
    for a, b in zip(ends, ends[1:]):
        chosen = a == symbol[0]
        d.box(x(a / 32_768), 30, x(b / 32_768) - x(a / 32_768) - 1, 34, "b" if chosen else "pb", 1)
    a, b = symbol[0] / 32_768, (symbol[0] + symbol[1]) / 32_768
    d.line([(x(a), 64), (x(0), 112)], "sg", 1.2)
    d.line([(x(b), 64), (x(1), 112)], "sg", 1.2)
    count = 1 << low[2]
    for i in range(count):
        d.box(x(i / count), 112, 740 / count - 2, 34, "c" if i == low[0] else "pc", 1)
        d.text(x((i + 0.5) / count), 134, i, "ink small", "middle")
    d.text(10, 164, f"The part of quotient 1, divided into {count} equal parts for the low bits", "ink bold")
    d.line([(x(low[0] / count), 172), (x(0), 196)], "sg", 1.2)
    d.line([(x((low[0] + 1) / count), 172), (x(1), 196)], "sg", 1.2)
    d.box(10, 196, 740, 34, "c", 1)
    d.text(10, 248, "What is left is the range for the next sample", "ink bold")
    before, after = int(e["coder"][0]["range"]), int(e["coder"][-1]["after_range"])
    for i, (name, value) in enumerate((("before", before), ("after", after))):
        d.text(10, 278 + i * 20, f"range {name}", "ink")
        mono(d, 320, 278 + i * 20, f"{value:,}", "ink", "end")
    d.text(350, 288, f"smaller by 2 to the power {math.log2(before / after):.2f}: that is the cost in bits", "dim small")
    return d


def matrix(trace):
    e = trace["example"]["learned"]["solvers"][0]
    d = Drawing(400, "The sums of products of solver A, as a triangle of 24 inputs, with the row for the target below it")
    size, left, top = 13.2, 70, 34
    diagonal = [e["s"][i][i] for i in range(24)]
    def cell(row, column, value, css):
        d.add("rect", css, x=left + column * size, y=top + row * size, width=size - 1, height=size - 1,
              fill_opacity=round(0.08 + 0.92 * abs(value) ** 1.5, 2))
    for i in range(24):
        for j in range(i + 1):
            css = "a" if i < 16 else "c" if j >= 16 else "b"
            cell(i, j, e["s"][i][j] / math.sqrt(diagonal[i] * diagonal[j]), css)
    for j in range(24):
        cell(24.8, j, e["t"][j] / math.sqrt(e["e"] * diagonal[j]), "a" if j < 16 else "b")
    d.text(62, top + 8 * size, "right", "a bold", "end")
    d.text(62, top + 20 * size, "left", "c bold", "end")
    d.text(62, top + 25.6 * size, "target", "ink bold", "end")
    d.text(left + 8 * size, 24, "16 of the right channel", "a bold", "middle")
    d.text(left + 20 * size, 24, "8 of the left", "c bold", "middle")
    x = 420
    for i, (css, name, what) in enumerate((
        ("a", "own", "right × right"), ("b", "cross", "right × left"), ("c", "other", "left × left"),
    )):
        d.box(x, 60 + i * 34, 22, 22, css, 3)
        d.text(x + 32, 76 + i * 34, name, "ink bold")
        d.text(x + 82, 76 + i * 34, what, "dim small")
    for i, line in enumerate((
        "Each square is the sum of the products of two inputs",
        "over the recent past. The colour compares it with how",
        "loud both inputs are. Stronger: they move more alike,",
        "or exactly opposite.",
        "The last row has the products with the sample that",
        "should have been predicted.",
        "Only one half is needed, because input 3 times input 5",
        "is the same as input 5 times input 3.",
    )):
        d.text(x, 184 + i * 18, line, "dim small")
    return d


def shift_trick(trace):
    d = Drawing(258, "The sum for two inputs one sample further back differs in only two products")
    x = lambda i: 150 + i * 46  # noqa: E731
    d.text(10, 26, "Known sum", "ink bold")
    d.text(10, 43, "inputs −1 and −3", "dim small")
    d.text(10, 126, "Wanted sum", "ink bold")
    d.text(10, 143, "inputs −2 and −4", "dim small")
    for row, y in enumerate((36, 136)):
        for i in range(12):
            inside = (1 <= i <= 11) if row == 0 else (0 <= i <= 10)
            if inside:
                css = "pc" if 1 <= i <= 10 else "pb"
                d.box(x(i), y - 22, 42, 36, css, 4)
                d.text(x(i) + 21, y + 1, f"p{i}", "ink", "middle")
    d.text(x(5) + 21, 82, "these products are the same, so they are not calculated again", "c bold", "middle")
    d.arrow(x(0) + 21, 190, x(0) + 21, 156, "b")
    d.text(x(0), 206, "add this one", "b bold")
    d.arrow(x(11) + 21, 88, x(11) + 21, 54, "b")
    d.text(x(11) + 42, 104, "subtract this one", "b bold", "end")
    d.text(10, 246, "Drawn with 11 products. In the real sums there are 128, so 2 multiplications do the work of 128.", "dim small")
    return d


def delay(trace):
    d = Drawing(330, "What happens in the filter just after our sample, with the old step, the old inputs and the sum for the next sample")
    columns = (("the sample before", "n"), ("our sample", "b"), ("the next sample", "a"))
    for i, (name, css) in enumerate(columns):
        x = 90 + i * 226
        d.text(x + 95, 18, name, "ink bold" if css == "n" else f"{css} bold", "middle")
        d.labelled_box(x, 30, 190, 34, ["its inputs"], "pc" if i == 0 else "pn")
        d.arrow(x + 95, 64, x + 95, 86)
        d.labelled_box(x, 90, 190, 34, ["prediction"], "pa" if i == 2 else "pn")
        if i < 2:
            d.arrow(x + 95, 124, x + 95, 146)
            d.labelled_box(x, 150, 190, 34, ["error, then step"], "pc" if i == 0 else "pn")
    d.box(60, 224, 692, 56, "pb")
    d.text(80, 247, "Filter::update, just after our sample", "ink bold")
    d.text(80, 266, "each weight += old step × old input, and sum += new weight × next input", "dim small")
    arrows(d, [(90, 47), (72, 47), (72, 222)], "c")
    d.arrow(185, 184, 185, 222, "c")
    d.text(195, 208, "old step", "c small")
    d.text(421, 204, "this step waits", "dim small", "middle")
    d.arrow(637, 224, 637, 128, "a")
    d.text(647, 180, "the sum", "a small")
    d.text(10, 312, "So the prediction of the next sample has learned from all errors up to the sample before ours.", "dim small")
    return d


STAGES = [
    ("The samples", "sample", "pn"), ("After solver A alone", "long", "pa"), ("After solver B alone", "short", "pa"),
    ("After their average", "first", "a"), ("After filter 1", "f1", "c"), ("After filter 2", "f2", "c"),
    ("After filter 3", "f3", "c"), ("The residual", "residual", "b"),
]


def stages(trace):
    d = Drawing(330, "The average size of what is left after each step for the right channel")
    totals, count = trace["totals"][RIGHT], len(trace["samples"][RIGHT])
    x = scale(0, 62, 0, 480)
    for i, (name, key, css) in enumerate(STAGES):
        y = 12 + i * 36
        value = totals[key] / count
        d.text(170, y + 19, name, "ink bold" if css in "acb" else "ink", "end")
        shown = min(value, 66)
        d.box(182, y, x(shown), 27, css, 3)
        d.text(194 + x(shown), y + 19, f"{value:,.0f}" if value > 100 else f"{value:.1f}", "ink bold")
        if value > 66:
            d.line([(660, y - 3), (650, y + 30)], "sn", 2)
            d.line([(668, y - 3), (658, y + 30)], "sn", 2)
    d.text(182, 318, "average distance from 0, in steps of a 16-bit sample", "dim small")
    return d


def timeline(trace):
    d = Drawing(400, "The size of the samples, the residual and the bits per sample during the two seconds of the frame")
    blocks = [b for b in trace["blocks"][RIGHT] if b["count"] == 1024]
    x = scale(0, len(blocks) - 1, 60, 620)
    mean = lambda key: [b[key] / b["count"] for b in blocks]  # noqa: E731
    d.text(10, 18, "Average size (each line is 4 times the one below it)", "ink bold")
    y = scale(math.log2(16), math.log2(8192), 230, 30)
    for v in (16, 64, 256, 1024, 4096):
        d.line([(60, y(math.log2(v))), (620, y(math.log2(v)))], "sg", 1)
        d.text(52, y(math.log2(v)) + 4, f"{v:,}", "dim small", "end")
    for key, css, name in (("sample", "n", "samples"), ("first", "a", "after the solvers"), ("residual", "b", "residual")):
        values = mean(key)
        d.line([(x(i), y(math.log2(v))) for i, v in enumerate(values)], f"s{css}", 2)
        shift = {"sample": 4, "first": -3, "residual": 11}[key]
        d.text(628, y(math.log2(values[-1])) + shift, name, "ink bold" if css == "n" else f"{css} bold")
    d.text(10, 262, "Bits per sample", "ink bold")
    y = scale(5, 10, 370, 275)
    for v in (6, 8, 10):
        d.line([(60, y(v)), (620, y(v))], "sg", 1)
        d.text(52, y(v) + 4, v, "dim small", "end")
    values = mean("bits")
    d.line([(x(i), y(v)) for i, v in enumerate(values)], "sc", 2)
    d.text(x(0) + 8, y(values[0]) + 4, f"{values[0]:.1f} at the start", "c bold")
    d.text(60, 392, "0 s", "dim small", "middle")
    d.text(620, 392, "2 s", "dim small", "middle")
    return d


def mirror(trace):
    d = Drawing(330, "Encoder and decoder run the same loop with the same state, and differ only in one step")
    for side, (left, name) in enumerate(((10, "Encoder"), (400, "Decoder"))):
        d.text(left, 20, name, "ink bold")
        d.labelled_box(left, 34, 350, 42, ["The same past samples, weights and tables"], "pa")
        d.arrow(left + 175, 76, left + 175, 94)
        d.labelled_box(left, 98, 350, 42, ["The same prediction: −541"], "pa")
        d.arrow(left + 175, 140, left + 175, 158)
        lines = ["−529 − (−541) = 12, write 12", "read 12, −541 + 12 = −529"][side]
        d.labelled_box(left, 162, 350, 42, [lines], "pb")
        d.arrow(left + 175, 204, left + 175, 222)
        d.labelled_box(left, 226, 350, 42, ["Learn from −529"], "pa")
        edge = left - 0 + 350
        d.line([(edge - 14, 268), (edge - 14, 284), (left + 14, 284), (left + 14, 268)], "sa", 1.5, "4 3")
        d.text(left + 175, 302, "the same state for the next sample", "dim small", "middle")
    d.arrow(362, 183, 398, 183, "b", 2)
    d.text(380, 172, "file", "b small", "middle")
    return d


FIGURES = {
    "guide-route": route, "guide-stream": stream, "guide-choices": choices, "guide-settings": settings_bytes,
    "guide-window": window, "guide-order": order, "guide-one-sample": one_sample,
    "guide-coefficients": coefficients, "guide-cascade": cascade, "guide-weights": weights,
    "guide-split": split, "guide-tables": tables, "guide-interval": interval, "guide-matrix": matrix,
    "guide-shift": shift_trick, "guide-delay": delay, "guide-stages": stages, "guide-timeline": timeline, "guide-mirror": mirror,
}


def draw_all(trace):
    return {name: draw(trace).svg() for name, draw in FIGURES.items()}
