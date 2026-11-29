"""Font work for design/readme/build.mjs: glyph widths, outlines, and small embedded subsets.

Reads one JSON request on stdin and writes one JSON answer on stdout. Needs fontTools with brotli.
"""

import base64
import io
import json
import sys

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

FONTS = {}


def font(path):
    if path not in FONTS:
        FONTS[path] = TTFont(path)
    return FONTS[path]


def kerning(f, left, right):
    """The pair adjustment between two glyphs from the font's GPOS pair lookups, in font units."""
    if 'GPOS' not in f:
        return 0
    total = 0
    for lookup in f['GPOS'].table.LookupList.Lookup:
        if lookup.LookupType != 2:
            continue
        for sub in lookup.SubTable:
            if left not in sub.Coverage.glyphs:
                continue
            if sub.Format == 1:
                index = sub.Coverage.glyphs.index(left)
                for record in sub.PairSet[index].PairValueRecord:
                    if record.SecondGlyph == right and record.Value1 is not None:
                        total += getattr(record.Value1, 'XAdvance', 0) or 0
                        break
            else:
                c1 = sub.ClassDef1.classDefs.get(left, 0)
                c2 = sub.ClassDef2.classDefs.get(right, 0)
                value = sub.Class1Record[c1].Class2Record[c2].Value1
                if value is not None:
                    total += getattr(value, 'XAdvance', 0) or 0
            break
    return total


def metrics(path):
    f = font(path)
    cmap = f.getBestCmap()
    hmtx = f['hmtx']
    return {
        'upm': f['head'].unitsPerEm,
        'ascent': f['hhea'].ascent,
        'cap': f['OS/2'].sCapHeight,
        'xheight': f['OS/2'].sxHeight,
        'advances': {chr(c): hmtx[g][0] for c, g in cmap.items() if c < 0x2100},
    }


def outline(path, text, size):
    """The text as one path, baseline at y 0 and y pointing down, kerned as the font says."""
    f = font(path)
    cmap = f.getBestCmap()
    glyphs = f.getGlyphSet()
    scale = size / f['head'].unitsPerEm
    names = [cmap[ord(c)] for c in text]
    pen = SVGPathPen(glyphs, lambda v: ('%.2f' % v).rstrip('0').rstrip('.'))
    x = 0
    for i, name in enumerate(names):
        glyphs[name].draw(TransformPen(pen, (scale, 0, 0, -scale, x * scale, 0)))
        x += f['hmtx'][name][0]
        if i + 1 < len(names):
            x += kerning(f, name, names[i + 1])
    return {'d': pen.getCommands(), 'width': x * scale}


def subset(path, text):
    options = Options()
    options.flavor = 'woff2'
    options.layout_features = ['kern', 'liga', 'calt']
    options.name_IDs = []
    options.notdef_outline = True
    sub = Subsetter(options)
    sub.populate(text=text)
    # Keeping the font's own timestamp makes every build give the same bytes.
    f = TTFont(path, recalcTimestamp=False)
    sub.subset(f)
    out = io.BytesIO()
    f.save(out)
    return base64.b64encode(out.getvalue()).decode('ascii')


def main():
    request = json.load(sys.stdin)
    answer = {}
    if 'metrics' in request:
        answer['metrics'] = {p: metrics(p) for p in request['metrics']}
    if 'outlines' in request:
        answer['outlines'] = [outline(o['font'], o['text'], o['size']) for o in request['outlines']]
    if 'subsets' in request:
        answer['subsets'] = [subset(s['font'], s['text']) for s in request['subsets']]
    json.dump(answer, sys.stdout)


main()
