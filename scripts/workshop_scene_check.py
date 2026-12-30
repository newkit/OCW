"""Whether the workshop's page really shows something (spec 14 Phase 4, 4T;
spec 11.4): used by scripts/test-workshop-web.py and
scripts/race-number-check.py on their pictures and the page's log.

A page whose shaders failed still answers every press: on 2026-12-29 the
browser tests passed with no bike, no rider and no small picture on the
screen. So the log must have no shader error, every small picture must have
something on it, and the rider and the bike must change with their colour.
"""

# What the page logs when a shader or a pipeline fails.
SHADER_ERRORS = ("failed to process shader", "has no declaration", "Shader compilation", "ShaderModule",
                 "Error matching ShaderStages", "In a CreateRenderPipeline")
# A small picture is empty when its grey values stay this close together
# (standard deviation; the cards' plain ground has 0 - 2, a tyre 12).
EMPTY_DEVIATION = 4.0
# A card with a picture is at least this high (a colour square is not).
CARD_MIN_H = 60
# A grey value that changed, not the compression's noise.
CHANGED = 14


def shader_errors(lines):
    """The log lines that tell of a failed shader."""
    return [l for l in lines if any(e in l for e in SHADER_ERRORS)]


def _part(gray, box):
    """The grey values of `box` (left, top, width, height) of (w, h, bytes)."""
    w, h, px = gray
    x0, y0 = max(int(box[0]), 0), max(int(box[1]), 0)
    x1, y1 = min(int(box[0] + box[2]), w), min(int(box[1] + box[3]), h)
    return [px[y * w + x0:y * w + x1] for y in range(y0, y1)] if x1 > x0 else []


def deviation(gray, box, trim=0):
    """The standard deviation of the grey values in `box`. With `trim`,
    discard that share of the darkest and lightest pixels first."""
    v = [x for row in _part(gray, box) for x in row]
    if not v:
        return 0.0
    n = int(len(v) * trim)
    if n:
        v = sorted(v)[n:-n]
    mean = sum(v) / len(v)
    return (sum((x - mean) ** 2 for x in v) / len(v)) ** 0.5


def cards(targets, size=None):
    """The cards among the page's targets. With a viewport size, require
    the whole sample above the name to fit in the picture."""
    def visible(x, y, w, h):
        return (size is None or (0 <= x + 0.2 * w and x + 0.8 * w <= size[0]
                                 and 0 <= y + 0.1 * h and y + 0.5 * h <= size[1]))
    return {n: r for n, r in (targets or {}).items()
            if n.startswith("choice:") and r[3] >= CARD_MIN_H and visible(*r)}


def empty_cards(gray, targets):
    """The cards whose small picture shows nothing. Looked at is the
    picture above the name. The three loading dots alone cover less
    than 5 percent of the sample. Keep the centre for narrow subjects."""
    return sorted(n for n, (x, y, w, h) in cards(targets, gray[:2]).items()
                  if deviation(gray, (x + 0.2 * w, y + 0.1 * h, 0.6 * w, 0.4 * h), trim=0.05)
                  < EMPTY_DEVIATION)


def changed(a, b, box):
    """The share of `box` that differs between two pictures of one size."""
    pa, pb = _part(a, box), _part(b, box)
    n = sum(len(r) for r in pa)
    if a[:2] != b[:2] or not n:
        return 0.0
    return sum(abs(x - y) > CHANGED for ra, rb in zip(pa, pb) for x, y in zip(ra, rb)) / n
