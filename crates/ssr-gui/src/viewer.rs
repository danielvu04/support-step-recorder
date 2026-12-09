//! Screenshot viewer: fit to view by default, wheel (or pinch) zooms around
//! the pointer, dragging pans, double-click toggles fit / actual pixels.

use egui::{
    pos2, vec2, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureHandle, Ui,
    Vec2,
};
use ssr_core::redact::Region;

use crate::icons::Icon;
use crate::theme::{self, pal};
use crate::widgets::{self, Kind};

/// Zoom relative to "fit", at most this many times larger.
const MAX_ZOOM: f32 = 12.0;

#[derive(Clone, Debug)]
pub struct Viewer {
    /// The texture this state belongs to; another one resets the view.
    for_texture: Option<egui::TextureId>,
    /// Multiplier of the fit scale (1 = fit to view).
    zoom: f32,
    /// Offset of the image centre from the canvas centre, in points.
    pan: Vec2,
    /// How far "fit" may enlarge a small screenshot (1 = never upscale).
    max_fit: f32,
    /// Black-out mode: a drag selects an area instead of panning.
    redact: bool,
    /// Click-marker mode: a click puts the red ring there instead of
    /// panning. Never on together with `redact`.
    marker: bool,
    /// The area being dragged, as two corners in **image pixels** (so it
    /// stays right if the view zooms or pans meanwhile).
    drag: Option<(Vec2, Vec2)>,
    /// A redaction was just asked for: the next texture is the same view of
    /// the redacted image, so zoom and pan are kept.
    keep_view: bool,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            for_texture: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            max_fit: 1.0,
            redact: false,
            marker: false,
            drag: None,
            keep_view: false,
        }
    }
}

/// What the toolbar asked for.
#[derive(Default)]
pub struct ToolbarActions {
    pub enlarge: bool,
    /// An area to black out, in image pixels (the drag was released).
    pub redact: Option<Region>,
    /// The image pixel to draw the click ring on (the image was clicked).
    pub marker: Option<(u32, u32)>,
}

impl Viewer {
    /// A viewer whose "fit" also enlarges small screenshots (the full-window view).
    pub fn enlarging() -> Self {
        Self {
            max_fit: 3.0,
            ..Self::default()
        }
    }

    pub fn fit(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    /// The zoom/fit toolbar, then the canvas filling the rest of `ui`.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        tex: &TextureHandle,
        lang: ssr_core::Lang,
        can_enlarge: bool,
        can_redact: bool,
    ) -> ToolbarActions {
        let mut actions = ToolbarActions::default();
        if self.for_texture == Some(tex.id()) {
            // The redaction was refused: nothing changed, nothing to keep.
            self.keep_view = false;
        } else if self.keep_view {
            // The redacted image replaced this one: same view.
            self.for_texture = Some(tex.id());
            self.keep_view = false;
            self.drag = None;
        } else {
            *self = Self {
                for_texture: Some(tex.id()),
                max_fit: self.max_fit,
                ..Self::default()
            };
        }
        if !can_redact {
            self.redact = false;
            self.marker = false;
            self.drag = None;
        }

        // The canvas size is needed for the percentage, so measure it first.
        let toolbar_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let canvas_size = ui.available_size() - vec2(0.0, toolbar_h);
        let fit = fit_scale(tex.size_vec2(), canvas_size, self.max_fit);
        let ppp = ui.ctx().pixels_per_point();

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if widgets::icon_button(
                ui,
                Icon::Minus,
                lang.pick("Dézoomer", "Zoom out", "Reducir zoom"),
            )
            .clicked()
            {
                self.zoom_by(1.0 / 1.25);
            }
            let pct = format!("{:.0} %", fit * self.zoom * ppp * 100.0);
            let p = pal(ui.ctx());
            ui.add_sized(
                vec2(56.0, ui.spacing().interact_size.y),
                egui::Label::new(widgets_text(&pct, p.text_muted)),
            )
            .on_hover_text(lang.pick(
                "Taille réelle de la capture, en pixels",
                "Size relative to the screenshot's actual pixels",
                "Tamaño real de la captura, en píxeles",
            ));
            if widgets::icon_button(
                ui,
                Icon::Plus,
                lang.pick("Zoomer", "Zoom in", "Aumentar zoom"),
            )
            .clicked()
            {
                self.zoom_by(1.25);
            }
            ui.add_space(6.0);
            if widgets::icon_button(
                ui,
                Icon::Fit,
                lang.pick("Ajuster à la vue", "Fit to view", "Ajustar a la vista"),
            )
            .clicked()
            {
                self.fit();
            }
            if can_enlarge
                && widgets::icon_button(
                    ui,
                    Icon::Expand,
                    lang.pick(
                        "Agrandir (Échap pour fermer)",
                        "Enlarge (Esc to close)",
                        "Ampliar (Esc para cerrar)",
                    ),
                )
                .clicked()
            {
                actions.enlarge = true;
            }
            if can_redact {
                ui.add_space(6.0);
                let kind = if self.redact {
                    Kind::Primary
                } else {
                    Kind::Ghost
                };
                let label = lang.pick("Masquer une zone", "Black out area", "Ocultar zona");
                if widgets::button(ui, kind, Some(Icon::Redact), label)
                    .on_hover_text(lang.pick(
                        "Tracez un rectangle sur la capture : il est rempli de noir, définitivement, dans l'image. Annulable avec Annuler.",
                        "Drag a rectangle on the screenshot: it is filled with black, for good, in the image itself. Undo brings it back.",
                        "Arrastra un rectángulo sobre la captura: se rellena de negro, de forma definitiva, en la imagen. Deshacer lo recupera.",
                    ))
                    .clicked()
                {
                    self.redact = !self.redact;
                    self.marker = false;
                    self.drag = None;
                }
                let kind = if self.marker {
                    Kind::Primary
                } else {
                    Kind::Ghost
                };
                let label = lang.pick("Marquer le clic", "Mark the click", "Marcar el clic");
                if widgets::button(ui, kind, Some(Icon::ClickMarker), label)
                    .on_hover_text(lang.pick(
                        "Cliquez sur la capture à l'endroit du clic : l'anneau rouge y est dessiné, comme sur une capture enregistrée. Annulable avec Annuler.",
                        "Click the screenshot where the click happened: the red ring is drawn there, like on a recorded screenshot. Undo removes it.",
                        "Haz clic en la captura donde ocurrió el clic: se dibuja el anillo rojo, como en una captura grabada. Deshacer lo quita.",
                    ))
                    .clicked()
                {
                    self.marker = !self.marker;
                    self.redact = false;
                    self.drag = None;
                }
            }
            ui.add_space(8.0);
            let p = pal(ui.ctx());
            let hint = if self.marker {
                lang.pick(
                    "Clic : poser l'anneau rouge · molette : zoom",
                    "Click: place the red ring · wheel: zoom",
                    "Clic: poner el anillo rojo · rueda: zoom",
                )
            } else if self.redact {
                lang.pick(
                    "Glisser : masquer une zone · molette : zoom",
                    "Drag: black out an area · wheel: zoom",
                    "Arrastrar: ocultar una zona · rueda: zoom",
                )
            } else {
                lang.pick(
                    "Molette : zoom · glisser : déplacer · double-clic : 1:1",
                    "Wheel: zoom · drag: pan · double-click: 1:1",
                    "Rueda: zoom · arrastrar: mover · doble clic: 1:1",
                )
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(hint)
                    .size(theme::SIZE_SMALL)
                    .color(p.text_faint),
                )
                .truncate(),
            );
        });

        let size = ui.available_size().max(vec2(40.0, 40.0));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        (actions.redact, actions.marker) = self.canvas(ui, rect, &resp, tex);
        actions
    }

    /// Paint the image in `rect` and react to the pointer on `resp`. Returns
    /// the area to black out when a black-out drag was just released, and the
    /// image pixel clicked in click-marker mode.
    pub fn canvas(
        &mut self,
        ui: &Ui,
        rect: Rect,
        resp: &Response,
        tex: &TextureHandle,
    ) -> (Option<Region>, Option<(u32, u32)>) {
        let p = pal(ui.ctx());
        let img = tex.size_vec2();
        let fit = fit_scale(img, rect.size(), self.max_fit);
        let ppp = ui.ctx().pixels_per_point();

        // Zoom around the pointer: the image point under it stays put.
        if resp.hovered() {
            let (scroll, pinch, pointer) = ui.input(|i| {
                (
                    i.smooth_scroll_delta.y,
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                )
            });
            let factor = (scroll * 0.0025).exp() * pinch;
            if (factor - 1.0).abs() > 1e-4 {
                if let Some(at) = pointer {
                    self.zoom_at(factor, at, rect, fit);
                }
            }
        }
        let editing = self.redact || self.marker;
        if resp.dragged() && !editing {
            self.pan += resp.drag_delta();
        }
        if resp.double_clicked() && !editing {
            let actual = 1.0 / (fit * ppp);
            if (self.zoom - 1.0).abs() < 1e-3 && (actual - 1.0).abs() > 1e-3 {
                if let Some(at) = resp.interact_pointer_pos() {
                    self.zoom_at(actual / self.zoom, at, rect, fit);
                }
            } else {
                self.fit();
            }
        }

        let scale = fit * self.zoom;
        let shown = img * scale;
        self.clamp_pan(shown, rect.size());
        let image_rect = image_rect(rect, self.pan, img, scale);
        let redaction = if self.redact {
            self.drag_area(ui, resp, image_rect, img)
        } else {
            self.drag = None;
            None
        };
        let marker = if self.marker && resp.clicked() {
            let point = resp
                .interact_pointer_pos()
                .and_then(|p| marker_point(screen_to_image(p, image_rect, img), img));
            self.keep_view = point.is_some();
            point
        } else {
            None
        };

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_SMALL), p.canvas);
        painter.image(
            tex.id(),
            image_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        painter.rect_stroke(
            image_rect,
            0.0,
            Stroke::new(1.0, p.border),
            StrokeKind::Outside,
        );
        if let Some((a, b)) = self.drag {
            // Feedback only: the pixels change when the drag is released.
            let to_screen = |v: Vec2| image_rect.min + v * (image_rect.size() / img);
            let area = Rect::from_two_pos(to_screen(a), to_screen(b)).intersect(image_rect);
            if area.is_positive() {
                painter.rect_filled(area, 0.0, egui::Color32::from_black_alpha(200));
                painter.rect_stroke(
                    area,
                    0.0,
                    Stroke::new(1.0, egui::Color32::WHITE),
                    StrokeKind::Inside,
                );
            }
        }
        if editing {
            resp.clone().on_hover_cursor(egui::CursorIcon::Crosshair);
        } else if self.zoom > 1.0 + 1e-3 {
            resp.clone().on_hover_cursor(if resp.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        (redaction, marker)
    }

    /// Follow a black-out drag; the area is returned when it is released.
    fn drag_area(
        &mut self,
        ui: &Ui,
        resp: &Response,
        image_rect: Rect,
        img: Vec2,
    ) -> Option<Region> {
        if resp.drag_started() {
            // Where the button went down, not where the drag was recognised.
            if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                let q = screen_to_image(p, image_rect, img);
                self.drag = Some((q, q));
            }
        }
        if resp.dragged() {
            if let (Some((a, _)), Some(p)) = (self.drag, resp.interact_pointer_pos()) {
                self.drag = Some((a, screen_to_image(p, image_rect, img)));
            }
        }
        if resp.drag_stopped() {
            let (a, b) = self.drag.take()?;
            let region = region_from_points(a, b, img);
            self.keep_view = region.is_some();
            return region;
        }
        None
    }

    fn zoom_by(&mut self, factor: f32) {
        let z = (self.zoom * factor).clamp(1.0 / MAX_ZOOM, MAX_ZOOM);
        self.pan *= z / self.zoom;
        self.zoom = z;
    }

    fn zoom_at(&mut self, factor: f32, at: egui::Pos2, rect: Rect, fit: f32) {
        let old = fit * self.zoom;
        let z = (self.zoom * factor).clamp(1.0 / MAX_ZOOM, MAX_ZOOM);
        let new = fit * z;
        let center = rect.center() + self.pan;
        let image_point = (at - center) / old;
        let new_center = at - image_point * new;
        self.pan = new_center - rect.center();
        self.zoom = z;
    }

    /// Keep the image on screen: centred when smaller than the canvas, its
    /// edges no further in than the canvas edges otherwise.
    fn clamp_pan(&mut self, shown: Vec2, canvas: Vec2) {
        let limit = ((shown - canvas) / 2.0).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
    }
}

/// Where the image sits in `canvas`: centred, moved by `pan`, drawn at
/// `scale` points per image pixel.
fn image_rect(canvas: Rect, pan: Vec2, img: Vec2, scale: f32) -> Rect {
    Rect::from_center_size(canvas.center() + pan, img * scale)
}

/// The image pixel (fractional, unclamped) under the screen point `p`, for an
/// image of `img` pixels drawn in `image_rect`. Independent of zoom, pan and
/// the display's pixels-per-point: the rectangle already carries them.
fn screen_to_image(p: Pos2, image_rect: Rect, img: Vec2) -> Vec2 {
    let size = image_rect.size();
    if size.x <= 0.0 || size.y <= 0.0 {
        return Vec2::ZERO;
    }
    (p - image_rect.min) / size * img
}

/// The whole image pixel containing `v` (image pixels, fractional); `None`
/// when `v` is outside the image: a click beside it places nothing.
fn marker_point(v: Vec2, img: Vec2) -> Option<(u32, u32)> {
    let inside = v.x >= 0.0 && v.y >= 0.0 && v.x < img.x && v.y < img.y;
    inside.then_some((v.x as u32, v.y as u32))
}

/// The whole-pixel rectangle covering the drag from `a` to `b` (image
/// pixels, any direction), cut to the image; `None` when nothing is left.
/// Rounded outward: a pixel the drag touches is blacked out.
fn region_from_points(a: Vec2, b: Vec2, img: Vec2) -> Option<Region> {
    let (w, h) = (img.x.max(0.0).round(), img.y.max(0.0).round());
    // A point within EPS of a whole pixel is on that boundary: f32 error at a
    // small zoom must not pull in the neighbouring pixel.
    const EPS: f32 = 1e-3;
    let lo = |v: f32, max: f32| (v + EPS).floor().clamp(0.0, max);
    let hi = |v: f32, max: f32| (v - EPS).ceil().clamp(0.0, max);
    let (x0, x1) = (lo(a.x.min(b.x), w), hi(a.x.max(b.x), w));
    let (y0, y1) = (lo(a.y.min(b.y), h), hi(a.y.max(b.y), h));
    (x1 > x0 && y1 > y0)
        .then(|| Region::new(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// The scale that fits `img` in `canvas`, at most `max`.
fn fit_scale(img: Vec2, canvas: Vec2, max: f32) -> f32 {
    if img.x <= 0.0 || img.y <= 0.0 {
        return 1.0;
    }
    (canvas.x / img.x)
        .min(canvas.y / img.y)
        .clamp(0.01, max.max(0.01))
}

fn widgets_text(text: &str, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(text)
        .size(theme::SIZE_SMALL)
        .color(color)
        .monospace()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_respects_its_cap() {
        assert_eq!(fit_scale(vec2(100.0, 50.0), vec2(800.0, 600.0), 1.0), 1.0);
        assert_eq!(fit_scale(vec2(1600.0, 800.0), vec2(800.0, 600.0), 1.0), 0.5);
        assert_eq!(fit_scale(vec2(100.0, 100.0), vec2(800.0, 600.0), 3.0), 3.0);
    }

    /// The region a drag from screen point `a` to `b` gives, for an image of
    /// `img` pixels shown at `scale` points per pixel and panned by `pan`.
    fn drag(a: Pos2, b: Pos2, img: Vec2, scale: f32, pan: Vec2) -> Option<Region> {
        let canvas = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
        let rect = image_rect(canvas, pan, img, scale);
        region_from_points(
            screen_to_image(a, rect, img),
            screen_to_image(b, rect, img),
            img,
        )
    }

    #[test]
    fn a_drag_gives_image_pixels_whatever_the_zoom_and_the_pan() {
        let img = vec2(400.0, 300.0);
        // The image pixel (100, 50)..(180, 130), seen at several scales and
        // pans: the screen points move, the region must not.
        for (scale, pan) in [
            (1.0, Vec2::ZERO),
            (0.5, Vec2::ZERO),
            (2.0, vec2(37.0, -21.0)),
            (3.7, vec2(-150.0, 90.0)),
            (0.0833, vec2(5.0, 5.0)),
        ] {
            let canvas = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
            let rect = image_rect(canvas, pan, img, scale);
            let at = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
            let got = drag(at(100.0, 50.0), at(180.0, 130.0), img, scale, pan);
            assert_eq!(got, Some(Region::new(100, 50, 80, 80)), "scale {scale}");
        }
    }

    #[test]
    fn a_drag_works_in_every_direction_and_is_cut_to_the_image() {
        let img = vec2(100.0, 80.0);
        let p = |x: f32, y: f32| vec2(x, y);
        let want = Some(Region::new(10, 20, 30, 10));
        // Four directions of the same rectangle.
        assert_eq!(region_from_points(p(10.0, 20.0), p(40.0, 30.0), img), want);
        assert_eq!(region_from_points(p(40.0, 30.0), p(10.0, 20.0), img), want);
        assert_eq!(region_from_points(p(40.0, 20.0), p(10.0, 30.0), img), want);
        assert_eq!(region_from_points(p(10.0, 30.0), p(40.0, 20.0), img), want);
        // Starts and ends outside the image: cut to its edges.
        assert_eq!(
            region_from_points(p(-50.0, -9.0), p(500.0, 900.0), img),
            Some(Region::new(0, 0, 100, 80))
        );
        assert_eq!(
            region_from_points(p(90.0, 70.0), p(130.0, 95.0), img),
            Some(Region::new(90, 70, 10, 10))
        );
    }

    #[test]
    fn a_fractional_drag_is_rounded_outward() {
        let img = vec2(100.0, 100.0);
        assert_eq!(
            region_from_points(vec2(10.2, 20.9), vec2(15.1, 25.0), img),
            Some(Region::new(10, 20, 6, 5))
        );
    }

    #[test]
    fn an_empty_or_outside_drag_gives_nothing() {
        let img = vec2(100.0, 80.0);
        let p = vec2(30.0, 30.0);
        assert_eq!(region_from_points(p, p, img), None, "a click, no area");
        assert_eq!(region_from_points(p, vec2(30.0, 60.0), img), None, "a line");
        assert_eq!(
            region_from_points(vec2(120.0, 10.0), vec2(160.0, 50.0), img),
            None,
            "entirely right of the image"
        );
        assert_eq!(
            region_from_points(vec2(10.0, -40.0), vec2(50.0, -2.0), img),
            None,
            "entirely above the image"
        );
        // A zero-sized image rectangle cannot divide by zero.
        let flat = Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0));
        assert_eq!(screen_to_image(pos2(5.0, 5.0), flat, img), Vec2::ZERO);
    }

    #[test]
    fn the_whole_image_can_be_selected() {
        let img = vec2(64.0, 40.0);
        assert_eq!(
            region_from_points(vec2(0.0, 0.0), vec2(64.0, 40.0), img),
            Some(Region::new(0, 0, 64, 40))
        );
    }

    #[test]
    fn a_click_gives_the_image_pixel_under_it_whatever_the_zoom_and_the_pan() {
        let img = vec2(400.0, 300.0);
        for (scale, pan) in [
            (1.0, Vec2::ZERO),
            (0.5, vec2(3.0, -4.0)),
            (3.7, vec2(-150.0, 90.0)),
        ] {
            let canvas = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
            let rect = image_rect(canvas, pan, img, scale);
            // The middle of image pixel (123, 45).
            let at = rect.min + vec2(123.5, 45.5) * scale;
            assert_eq!(
                marker_point(screen_to_image(at, rect, img), img),
                Some((123, 45)),
                "scale {scale}"
            );
        }
    }

    #[test]
    fn a_click_beside_the_image_places_no_marker() {
        let img = vec2(100.0, 80.0);
        assert_eq!(marker_point(vec2(0.0, 0.0), img), Some((0, 0)));
        assert_eq!(marker_point(vec2(99.9, 79.9), img), Some((99, 79)));
        for v in [
            vec2(-0.1, 10.0),
            vec2(10.0, -0.1),
            vec2(100.0, 10.0),
            vec2(10.0, 80.0),
        ] {
            assert_eq!(marker_point(v, img), None, "{v:?}");
        }
    }

    #[test]
    fn zoom_at_keeps_the_point_under_the_pointer() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let mut v = Viewer::default();
        let at = pos2(600.0, 200.0);
        let fit = 0.5;
        let before = (at - (rect.center() + v.pan)) / (fit * v.zoom);
        v.zoom_at(2.0, at, rect, fit);
        let after = (at - (rect.center() + v.pan)) / (fit * v.zoom);
        assert!((before - after).length() < 1e-3);
    }
}
