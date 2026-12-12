"""Le logo « sidetty » pixelisé, le même que dans la version terminal (`tui/src/ui/logo.rs`) :
« side » en violet, « tty » en orange, en blocs, avec une ombre en double trait (style
ANSI Shadow). Affiché dans les espaces vides."""

from gi.repository import Adw, Gtk

SIDE = (0x8B / 255, 0x5C / 255, 0xF6 / 255)
TTY = (0xF9 / 255, 0x73 / 255, 0x16 / 255)

# Même dessin que `BIG` dans tui/src/ui/logo.rs (vérifié par tests/test_logo.py) : les blocs
# pleins sont la face, les traits doubles l'ombre en relief.
BIG = (
    "███████╗██╗██████╗ ███████╗████████╗████████╗██╗   ██╗",
    "██╔════╝██║██╔══██╗██╔════╝╚══██╔══╝╚══██╔══╝╚██╗ ██╔╝",
    "███████╗██║██║  ██║█████╗     ██║      ██║    ╚████╔╝ ",
    "╚════██║██║██║  ██║██╔══╝     ██║      ██║     ╚██╔╝  ",
    "███████║██║██████╔╝███████╗   ██║      ██║      ██║   ",
    "╚══════╝╚═╝╚═════╝ ╚══════╝   ╚═╝      ╚═╝      ╚═╝   ",
)
# Colonnes de « side » (le reste est « tty »).
BIG_SPLIT = 27

# Traits doubles : directions reliées au centre de la case (gauche, droite, haut, bas).
_LINES = {
    "═": (True, True, False, False),
    "║": (False, False, True, True),
    "╔": (False, True, False, True),
    "╗": (True, False, False, True),
    "╚": (False, True, True, False),
    "╝": (True, False, True, False),
}


def _double_line(cr, ch, x, y, w, h, gap, thick):
    """Trace un caractère de traits doubles dans la case (x, y, w, h), en rectangles pleins."""
    left, right, up, down = _LINES[ch]
    cx, cy = x + w / 2, y + h / 2

    # Positions arrondies au pixel : des traits nets.
    def hbar(x0, x1, yy):
        a, b = round(min(x0, x1)), round(max(x0, x1))
        cr.rectangle(a, round(yy - thick / 2), b - a, thick)

    def vbar(y0, y1, xx):
        a, b = round(min(y0, y1)), round(max(y0, y1))
        cr.rectangle(round(xx - thick / 2), a, thick, b - a)

    if (left and right) and not (up or down):
        for off in (-gap, gap):
            hbar(x, x + w, cy + off)
    elif (up and down) and not (left or right):
        for off in (-gap, gap):
            vbar(y, y + h, cx + off)
    else:
        # Coin : `hd` = côté horizontal relié (-1 gauche, +1 droite), `vd` = côté vertical.
        hd = 1 if right else -1
        vd = 1 if down else -1
        edge_x = x + w if right else x
        edge_y = y + h if down else y
        for sign in (-1, 1):  # trait extérieur, puis intérieur
            yy = cy + sign * vd * gap
            xx = cx + sign * hd * gap
            hbar(edge_x, xx, yy)
            vbar(yy, edge_y, xx)
            # Raccord du coin.
            cr.rectangle(round(xx - thick / 2), round(yy - thick / 2), thick, thick)


class LogoArea(Gtk.DrawingArea):
    __gtype_name__ = "SidettyLogo"

    def __init__(self, size=72, faded=False):
        super().__init__()
        self.size = size
        self.faded = faded
        self.set_can_target(False)
        self.set_halign(Gtk.Align.CENTER)
        self.set_valign(Gtk.Align.CENTER)
        self.set_content_width(int(size * 4.4))
        self.set_content_height(int(size * 1.1))
        self.set_draw_func(self._draw)

    def _draw(self, _area, cr, width, height):
        cols, rows = len(BIG[0]), len(BIG)
        # Une case de terminal fait un de large pour deux de haut. Unité entière quand c'est
        # possible : des pixels nets.
        unit = min(width * 0.96 / cols, height * 0.96 / (2 * rows))
        if unit >= 2:
            unit = float(int(unit))
        if unit <= 0:
            return
        cw, ch = unit, 2 * unit
        x0 = round((width - cols * cw) / 2)
        y0 = round((height - rows * ch) / 2)
        dark = Adw.StyleManager.get_default().get_dark()
        shadow = (0.95, 0.95, 0.95) if dark else (0.24, 0.22, 0.27)
        gap = max(1.0, round(unit * 0.3))
        thick = max(1.0, round(unit * 0.2))
        if self.faded:
            cr.push_group()
        # Ombre d'abord, puis les faces : un seul remplissage par couleur.
        for color, want_face in ((shadow, False), (SIDE, True), (TTY, True)):
            cr.set_source_rgb(*color)
            for r, row in enumerate(BIG):
                for c, glyph in enumerate(row):
                    x, y = x0 + c * cw, y0 + r * ch
                    if glyph == "█":
                        if want_face and (color is SIDE) == (c < BIG_SPLIT):
                            cr.rectangle(x, y, cw, ch)
                    elif glyph in _LINES and not want_face:
                        _double_line(cr, glyph, x, y, cw, ch, gap, thick)
            cr.fill()
        if self.faded:
            cr.pop_group_to_source()
            cr.paint_with_alpha(0.22)
