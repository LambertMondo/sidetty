"""Le logo « sidetty » en relief : « side » en violet, « tty » en orange, une
extrusion blanche en perspective. Affiché dans les espaces vides."""

import cairo
from gi.repository import Adw, Gtk, Pango, PangoCairo

SIDE = (0x8B / 255, 0x5C / 255, 0xF6 / 255)
TTY = (0xF9 / 255, 0x73 / 255, 0x16 / 255)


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
        self.set_content_height(int(size * 1.45))
        self.set_draw_func(self._draw)

    def _layout(self, cr, text, size):
        layout = PangoCairo.create_layout(cr)
        options = cairo.FontOptions()
        options.set_antialias(cairo.ANTIALIAS_GRAY)  # pas de franges colorées (sous-pixel)
        PangoCairo.context_set_font_options(layout.get_context(), options)
        layout.context_changed()
        font = Pango.FontDescription.from_string("Sans")
        font.set_weight(Pango.Weight.ULTRAHEAVY)
        font.set_absolute_size(size * Pango.SCALE)
        layout.set_font_description(font)
        layout.set_text(text, -1)
        return layout

    def _draw(self, _area, cr, width, height):
        size = self.size
        side = self._layout(cr, "side", size)
        tty = self._layout(cr, "tty", size)
        (_, side_rect), (_, tty_rect) = side.get_pixel_extents(), tty.get_pixel_extents()
        depth = max(3, int(size / 9))
        text_w = side_rect.width + tty_rect.width + depth
        text_h = max(side_rect.height, tty_rect.height) + depth
        scale = min(1.0, width * 0.92 / max(text_w, 1), height * 0.92 / max(text_h, 1))
        if self.faded:
            cr.push_group()
        cr.translate(width / 2, height / 2)
        cr.scale(scale, scale)
        cr.translate(-text_w / 2, -text_h / 2)
        dark = Adw.StyleManager.get_default().get_dark()
        # Extrusion : couches décalées vers le bas à droite, du plus sombre au plus clair.
        for i in range(depth, 0, -1):
            t = i / depth
            if dark:
                shade = 0.98 - 0.30 * t
            else:
                shade = 0.86 - 0.22 * t
            cr.set_source_rgb(shade, shade, shade * 1.01)
            for layout, x0 in ((side, -side_rect.x), (tty, side_rect.width - tty_rect.x)):
                cr.move_to(x0 + i, i - side_rect.y)
                PangoCairo.show_layout(cr, layout)
        # Faces colorées.
        for layout, x0, color in ((side, -side_rect.x, SIDE), (tty, side_rect.width - tty_rect.x, TTY)):
            cr.set_source_rgb(*color)
            cr.move_to(x0, -side_rect.y)
            PangoCairo.show_layout(cr, layout)
        if self.faded:
            cr.pop_group_to_source()
            cr.paint_with_alpha(0.22)
