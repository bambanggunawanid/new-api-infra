"""Cuts the tighter faces from the static ones in this folder: `python3 cut.py`, with fontTools.

The website sets large type and code tighter with `letter-spacing`. The window toolkit knows no letter spacing, so it is
part of the faces here: every glyph is as it was, only the space behind it is smaller.
"""
from fontTools.ttLib import TTFont

CUTS = [
    # source, target, family, style name, thousandths of the type size
    ("FamiljenGrotesk-Bold", "FamiljenGroteskDisplay-Bold", "Familjen Grotesk Display", 45),
    ("FamiljenGrotesk-Bold", "FamiljenGroteskTitle-Bold", "Familjen Grotesk Title", 20),
    ("FamiljenGrotesk-SemiBold", "FamiljenGroteskTitle-SemiBold", "Familjen Grotesk Title", 20),
    ("AtkinsonHyperlegibleMono-Regular", "AtkinsonHyperlegibleMonoTight-Regular", "Atkinson Hyperlegible Mono Tight", 20),
    ("AtkinsonHyperlegibleMono-SemiBold", "AtkinsonHyperlegibleMonoTight-SemiBold", "Atkinson Hyperlegible Mono Tight", 20),
    ("AtkinsonHyperlegibleMono-Italic", "AtkinsonHyperlegibleMonoTight-Italic", "Atkinson Hyperlegible Mono Tight", 20),
]

for source, target, family, less in CUTS:
    font = TTFont(source + ".ttf")
    less = round(font["head"].unitsPerEm * less / 1000)
    widths = font["hmtx"].metrics
    for glyph, (wide, left) in widths.items():
        if wide > less:
            widths[glyph] = (wide - less, left)
    font["OS/2"].xAvgCharWidth -= less
    font["hhea"].advanceWidthMax -= less
    names = font["name"]
    old = names.getBestFamilyName()
    for record in list(names.names):
        text = record.toUnicode()
        if record.nameID in (1, 3, 4, 16):
            names.setName(text.replace(old, family), record.nameID, record.platformID, record.platEncID, record.langID)
        elif record.nameID == 6:
            names.setName(target, 6, record.platformID, record.platEncID, record.langID)
    # Tables that would tell the old widths.
    for tag in ("HVAR", "hdmx", "LTSH", "VDMX"):
        if tag in font:
            del font[tag]
    font.save(target + ".ttf")
