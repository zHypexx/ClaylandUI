"""Crea l'icona e le risorse Windows (icona, manifest, informazioni di versione) come file
oggetto COFF da collegare all'eseguibile, senza bisogno di windres o rc.exe.

Uso: python tools/make_res.py  ->  res/icon.ico, res/resources.o
"""
import io
import os
import struct
import sys

from PIL import Image, ImageDraw

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "res")
# versione presa da Cargo.toml, così file e programma dicono la stessa cosa
import pathlib as _pl, re as _re
_cargo = (_pl.Path(__file__).resolve().parent.parent / "Cargo.toml").read_text(encoding="utf-8")
VERSION = tuple(int(x) for x in _re.search(r'^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"', _cargo, _re.M).groups()) + (0,)


def draw_icon(size=1024):
    """Icona di ClaylandUI: un'isola d'argilla sospesa nel cielo e sopra un omino col caschetto
    che la modella col piccone (schegge e scintille: ci sta lavorando)."""
    import math
    from PIL import ImageFilter, ImageChops
    S = size
    k = S / 1024.0

    def P(x, y):
        return (x * S, y * S)

    def box(cx, cy, rx, ry):
        return (cx * S - rx * S, cy * S - ry * S, cx * S + rx * S, cy * S + ry * S)

    def rect(x0, y0, x1, y1):
        return (x0 * S, y0 * S, x1 * S, y1 * S)

    INK = (30, 32, 52, 255)
    OL = max(2, int(14 * k))

    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # cielo: riquadro arrotondato azzurro
    mask = Image.new("L", (S, S), 0)
    m = int(S * 0.05)
    ImageDraw.Draw(mask).rounded_rectangle((m, m, S - m, S - m), radius=int(S * 0.24), fill=255)
    sky = Image.new("RGBA", (S, S))
    sp = sky.load()
    top, bot = (126, 200, 255), (70, 120, 235)
    for y in range(S):
        t = y / S
        c = tuple(int(a + (b - a) * t) for a, b in zip(top, bot)) + (255,)
        for x in range(S):
            sp[x, y] = c
    img.paste(sky, (0, 0), mask)
    d = ImageDraw.Draw(img)
    # due nuvolette
    for cx, cy, s in ((0.24, 0.20, 1.0), (0.80, 0.15, 0.75)):
        for dx, dy, r in ((-0.05, 0.01, 0.04), (0.0, -0.01, 0.055), (0.055, 0.012, 0.038)):
            d.ellipse(box(cx + dx * s, cy + dy * s, r * s, r * s), fill=(255, 255, 255, 255))

    # --- isola d'argilla
    isl = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    idr = ImageDraw.Draw(isl)
    x0, x1, ytop = 0.13, 0.87, 0.66
    pts = []
    for i in range(121):
        t = i / 120
        x = x0 + (x1 - x0) * t
        depth = 0.25 * (math.sin(math.pi * t) ** 1.35) + 0.012 * math.sin(t * math.pi * 7)
        pts.append(P(x, ytop + depth))
    under = [P(x0, ytop)] + pts + [P(x1, ytop)]
    idr.polygon(under, fill=(196, 92, 58, 255))
    # sfumatura scura verso la punta
    shade = Image.new("L", (S, S), 0)
    ImageDraw.Draw(shade).polygon(under, fill=255)
    grad = Image.new("L", (S, S))
    gp = grad.load()
    for y in range(S):
        v = int(max(0.0, min(1.0, (y / S - ytop) / 0.25)) * 110)
        for x in range(S):
            gp[x, y] = v
    shade = ImageChops.multiply(shade, grad)
    isl.alpha_composite(Image.merge("RGBA", (Image.new("L", (S, S), 90), Image.new("L", (S, S), 30), Image.new("L", (S, S), 20), shade)))
    idr = ImageDraw.Draw(isl)
    idr.line(under + [under[0]], fill=INK, width=OL, joint="curve")
    # strati dell'argilla e impronte di dita
    for j, yy in enumerate((0.72, 0.79)):
        idr.arc(box(0.5, yy - 0.06, 0.30 - j * 0.08, 0.06), 20, 160, fill=(150, 62, 40, 255), width=int(9 * k))
    for cx, cy in ((0.33, 0.75), (0.62, 0.80)):
        for r in (0.018, 0.032):
            idr.arc(box(cx, cy, r, r * 0.8), 200, 340, fill=(232, 130, 92, 255), width=int(6 * k))
    # superficie in cima (più chiara)
    idr.ellipse(box(0.5, ytop, 0.37, 0.085), fill=(246, 160, 118, 255), outline=INK, width=OL)
    idr.ellipse(box(0.42, ytop - 0.015, 0.22, 0.035), fill=(252, 186, 150, 255))
    # il blocco d'argilla su cui lavora
    idr.ellipse(box(0.69, ytop - 0.035, 0.085, 0.055), fill=(226, 118, 80, 255), outline=INK, width=OL)
    idr.ellipse(box(0.67, ytop - 0.055, 0.035, 0.016), fill=(250, 170, 130, 255))
    # ombra morbida sotto l'isola
    sh = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sh.putalpha(isl.getchannel("A").point(lambda v: int(v * 0.35)))
    sh = ImageChops.offset(sh, 0, int(S * 0.035)).filter(ImageFilter.GaussianBlur(S * 0.025))
    img.alpha_composite(sh)
    img.alpha_composite(isl)
    d = ImageDraw.Draw(img)

    # --- omino col caschetto
    fx = 0.40
    feet = ytop + 0.005
    for dx in (-0.028, 0.028):
        d.rounded_rectangle(rect(fx + dx - 0.02, feet - 0.085, fx + dx + 0.02, feet), radius=int(14 * k), fill=(48, 60, 110, 255), outline=INK, width=OL)
    d.rounded_rectangle(rect(fx - 0.07, 0.44, fx + 0.07, feet - 0.06), radius=int(40 * k), fill=(64, 110, 232, 255), outline=INK, width=OL)
    d.rounded_rectangle(rect(fx - 0.035, 0.47, fx + 0.035, 0.53), radius=int(10 * k), fill=(92, 140, 250, 255))
    # linee del colpo, dietro al piccone
    for r, w_ in ((0.215, 12), (0.25, 8)):
        d.arc(box(fx + 0.085, 0.43, r, r), -125, -75, fill=(255, 255, 255, 255), width=int(w_ * k))
    # braccio e piccone alzato, pronto a colpire il blocco
    hand = (fx + 0.085, 0.43)
    d.line([P(fx + 0.04, 0.48), P(*hand)], fill=INK, width=int(46 * k))
    d.line([P(fx + 0.04, 0.48), P(*hand)], fill=(255, 210, 176, 255), width=int(24 * k))
    ang = math.radians(-50)
    hx, hy = hand[0] + 0.15 * math.cos(ang), hand[1] + 0.15 * math.sin(ang)
    base = P(hand[0] - 0.03 * math.cos(ang), hand[1] - 0.03 * math.sin(ang))
    d.line([base, P(hx, hy)], fill=INK, width=int(40 * k))
    d.line([base, P(hx, hy)], fill=(150, 96, 52, 255), width=int(20 * k))
    # testa del piccone: mezzaluna di metallo con le punte
    perp = ang + math.pi / 2
    outer, inner = [], []
    for i in range(41):
        t = (i / 40) * 2 - 1
        along = 0.125 * t
        bo = 0.055 * (1 - t * t) ** 0.8
        bi = -0.005 + 0.02 * (1 - t * t)
        outer.append(P(hx + along * math.cos(perp) + bo * math.cos(ang), hy + along * math.sin(perp) + bo * math.sin(ang)))
        inner.append(P(hx + along * math.cos(perp) + bi * math.cos(ang), hy + along * math.sin(perp) + bi * math.sin(ang)))
    head = outer + inner[::-1]
    d.polygon(head, fill=(150, 162, 180, 255))
    d.line(head + [head[0]], fill=INK, width=int(12 * k), joint="curve")
    shine = [P(hx + 0.09 * t * math.cos(perp) + (0.03 * (1 - t * t)) * math.cos(ang), hy + 0.09 * t * math.sin(perp) + (0.03 * (1 - t * t)) * math.sin(ang)) for t in [j / 10 - 1 for j in range(0, 21)]]
    d.line(shine, fill=(222, 230, 240, 255), width=int(8 * k), joint="curve")
    d.ellipse(box(hand[0], hand[1], 0.022, 0.022), fill=(255, 210, 176, 255), outline=INK, width=int(10 * k))
    # testa
    d.ellipse(box(fx, 0.355, 0.075, 0.075), fill=(255, 214, 180, 255), outline=INK, width=OL)
    d.ellipse(box(fx + 0.02, 0.36, 0.009, 0.012), fill=INK)
    d.ellipse(box(fx + 0.05, 0.36, 0.009, 0.012), fill=INK)
    d.arc(box(fx + 0.035, 0.375, 0.022, 0.018), 20, 160, fill=INK, width=int(8 * k))
    d.ellipse(box(fx + 0.062, 0.385, 0.014, 0.009), fill=(255, 150, 140, 200))
    # caschetto giallo
    d.chord(box(fx, 0.335, 0.082, 0.07), 180, 360, fill=(255, 201, 60, 255), outline=INK, width=OL)
    d.rounded_rectangle(rect(fx - 0.10, 0.325, fx + 0.10, 0.345), radius=int(10 * k), fill=(255, 185, 30, 255), outline=INK, width=int(10 * k))
    d.rounded_rectangle(rect(fx - 0.012, 0.268, fx + 0.012, 0.33), radius=int(8 * k), fill=(255, 220, 110, 255))

    # --- al lavoro: schegge d'argilla e scintille
    for cx, cy, r in ((0.80, 0.53, 0.016), (0.84, 0.585, 0.012), (0.76, 0.50, 0.010)):
        d.ellipse(box(cx, cy, r, r), fill=(226, 118, 80, 255), outline=INK, width=int(6 * k))

    def star(cx, cy, r, col):
        pts = []
        for i in range(8):
            rr = r if i % 2 == 0 else r * 0.35
            a = i * math.pi / 4 - math.pi / 2
            pts.append(P(cx + rr * math.cos(a), cy + rr * math.sin(a)))
        d.polygon(pts, fill=col, outline=INK)

    star(0.79, 0.455, 0.035, (255, 214, 64, 255))
    star(0.86, 0.50, 0.022, (255, 240, 160, 255))
    return img


def build_ico(path):
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    logo = os.path.join(OUT, "logo.png")
    if os.path.exists(logo):
        # logo di ClaylandUI (isola con la chiave inglese)
        big = Image.open(logo).convert("RGBA")
        # anche come pixel pronti per Direct2D (BGRA premoltiplicato, 128x128): barra delle Impostazioni
        px = big.resize((128, 128), Image.LANCZOS)
        raw = bytearray()
        for r, g, b, a in px.getdata():
            raw += bytes((b * a // 255, g * a // 255, r * a // 255, a))
        open(os.path.join(OUT, "logo128.bgra"), "wb").write(raw)
    else:
        big = draw_icon()
    frames = [big.resize((s, s), Image.LANCZOS) for s in sizes]
    frames[-1].save(path, format="ICO", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    return open(path, "rb").read()


def parse_ico(data):
    _, _, count = struct.unpack_from("<HHH", data, 0)
    out = []
    for i in range(count):
        w, h, cc, res, planes, bits, size, off = struct.unpack_from("<BBBBHHII", data, 6 + i * 16)
        out.append(((w, h, cc, res, planes, bits), data[off:off + size]))
    return out


MANIFEST = b"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="ClaylandUI" version="1.0.0.0"/>
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
  </windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
</assembly>
"""


def pad4(b):
    return b + b"\0" * ((4 - len(b) % 4) % 4)


def wstr(s):
    return (s + "\0").encode("utf-16-le")


def vblock(key, value=b"", children=(), wtype=1, value_len=None):
    """Blocco di VS_VERSIONINFO: header, chiave, valore e figli, tutti allineati a 4 byte."""
    head_rest = pad4(struct.pack("<HHH", 0, 0, 0) + wstr(key))[6:]
    body = head_rest + pad4(value) + b"".join(pad4(c) for c in children)
    if value_len is None:
        value_len = len(value) // 2 if wtype == 1 else len(value)
    total = 6 + len(body)
    # la lunghezza non comprende il riempimento finale dell'ultimo figlio
    blk = struct.pack("<HHH", total, value_len, wtype) + body
    return blk


def version_info():
    v = VERSION
    ms = (v[0] << 16) | v[1]
    ls = (v[2] << 16) | v[3]
    fixed = struct.pack("<13I", 0xFEEF04BD, 0x00010000, ms, ls, ms, ls, 0x3F, 0, 0x40004, 1, 0, 0, 0)
    vs = ".".join(map(str, v))
    strings = [
        ("CompanyName", "ClaylandUI"),
        ("FileDescription", "ClaylandUI"),
        ("FileVersion", vs),
        ("InternalName", "ClaylandUI"),
        ("LegalCopyright", "Uso libero"),
        ("OriginalFilename", "ClaylandUI.exe"),
        ("ProductName", "ClaylandUI"),
        ("ProductVersion", vs),
    ]
    items = [vblock(k, wstr(val), wtype=1, value_len=len(val) + 1) for k, val in strings]
    table = vblock("040904B0", children=items, wtype=1, value_len=0)
    sfi = vblock("StringFileInfo", children=[table], wtype=1, value_len=0)
    var = vblock("Translation", struct.pack("<HH", 0x0409, 0x04B0), wtype=0, value_len=4)
    vfi = vblock("VarFileInfo", children=[var], wtype=1, value_len=0)
    return vblock("VS_VERSION_INFO", fixed, [sfi, vfi], wtype=0, value_len=len(fixed))


def build_rsrc(resources):
    """resources: {type_id: {name_id: bytes}} -> (dati della sezione, offset da rilocare)"""
    types = sorted(resources)
    # 1) calcolo delle posizioni
    dirs = []  # (offset, entries)
    off = 0
    root_size = 16 + 8 * len(types)
    off += root_size
    type_dirs = {}
    for t in types:
        names = sorted(resources[t])
        type_dirs[t] = off
        off += 16 + 8 * len(names)
    lang_dirs = {}
    for t in types:
        for n in sorted(resources[t]):
            lang_dirs[(t, n)] = off
            off += 16 + 8
    data_entries = {}
    for t in types:
        for n in sorted(resources[t]):
            data_entries[(t, n)] = off
            off += 16
    blobs = {}
    for t in types:
        for n in sorted(resources[t]):
            off = (off + 7) & ~7
            blobs[(t, n)] = off
            off += len(resources[t][n])
    buf = bytearray(off)

    def dir_header(at, n_ids):
        struct.pack_into("<IIHHHH", buf, at, 0, 0, 0, 0, 0, n_ids)

    dir_header(0, len(types))
    for i, t in enumerate(types):
        struct.pack_into("<II", buf, 16 + 8 * i, t, 0x80000000 | type_dirs[t])
    relocs = []
    lang = 0x0409
    for t in types:
        names = sorted(resources[t])
        dir_header(type_dirs[t], len(names))
        for i, n in enumerate(names):
            struct.pack_into("<II", buf, type_dirs[t] + 16 + 8 * i, n, 0x80000000 | lang_dirs[(t, n)])
            ld = lang_dirs[(t, n)]
            dir_header(ld, 1)
            struct.pack_into("<II", buf, ld + 16, lang, data_entries[(t, n)])
            de = data_entries[(t, n)]
            data = resources[t][n]
            struct.pack_into("<IIII", buf, de, blobs[(t, n)], len(data), 0, 0)
            relocs.append(de)
            buf[blobs[(t, n)]:blobs[(t, n)] + len(data)] = data
    return bytes(buf), relocs


def coff_object(section, relocs):
    n_sec = 1
    hdr_size = 20 + 40 * n_sec
    raw_ptr = hdr_size
    rel_ptr = raw_ptr + len(section)
    sym_ptr = rel_ptr + 10 * len(relocs)
    file_hdr = struct.pack("<HHIIIHH", 0x8664, n_sec, 0, sym_ptr, 1, 0, 0)
    sec_hdr = struct.pack("<8sIIIIIIHHI", b".rsrc", 0, 0, len(section), raw_ptr, rel_ptr, 0, len(relocs), 0, 0x40000040)
    rel = b"".join(struct.pack("<IIH", r, 0, 3) for r in relocs)  # IMAGE_REL_AMD64_ADDR32NB sul simbolo 0
    sym = struct.pack("<8sIhHBB", b".rsrc", 0, 1, 0, 3, 0)
    strtab = struct.pack("<I", 4)
    return file_hdr + sec_hdr + section + rel + sym + strtab


def main():
    os.makedirs(OUT, exist_ok=True)
    ico = build_ico(os.path.join(OUT, "icon.ico"))
    frames = parse_ico(ico)
    res = {3: {}, 14: {}, 16: {1: version_info()}, 24: {1: MANIFEST}}
    grp = struct.pack("<HHH", 0, 1, len(frames))
    for i, ((w, h, cc, r, planes, bits), data) in enumerate(frames, start=1):
        res[3][i] = data
        grp += struct.pack("<BBBBHHIH", w, h, cc, r, planes or 1, bits or 32, len(data), i)
    res[14][1] = grp
    section, relocs = build_rsrc(res)
    with open(os.path.join(OUT, "resources.o"), "wb") as f:
        f.write(coff_object(section, relocs))
    print("ok:", len(frames), "immagini,", len(section), "byte di risorse")


if __name__ == "__main__":
    sys.exit(main())
