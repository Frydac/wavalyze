//! The Spectrum window: one plot of level against frequency with a curve per track (the selected
//! tracks, or else the visible ones) over the waveform selection, or else the visible range. The
//! curves follow the selection; the method (average, average + max, whole range) is a setting.
//! Frequency axis and dB range as in the spectrogram settings, until zoomed.

mod scroll_bar;
mod zoom;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use egui::{Color32, FontId, Pos2, Rect, Shape, Stroke};

use crate::{
    audio::{
        spectrogram::{Band, FrequencyScale, pixel_sources},
        spectrum::{MAX_WHOLE, Method, Spectrum},
    },
    model::{Model, config::NavigationConfig, spectrum::Key, track::TrackId},
    view::{
        frequency_axis::{fixed, frequency_ticks, hz_readout, nice_step},
        track::{TrackScrollAction, track_scroll_action},
        util::zoom_delta_to_scroll_delta,
    },
};
use scroll_bar::{Change, Direction};
use zoom::{Axes, Zoom, zoomed_part};

/// Curve colors, in track order (Tableau 10).
const PALETTE: [Color32; 10] = [
    Color32::from_rgb(0x4e, 0x79, 0xa7),
    Color32::from_rgb(0xf2, 0x8e, 0x2b),
    Color32::from_rgb(0xe1, 0x57, 0x59),
    Color32::from_rgb(0x76, 0xb7, 0xb2),
    Color32::from_rgb(0x59, 0xa1, 0x4f),
    Color32::from_rgb(0xed, 0xc9, 0x48),
    Color32::from_rgb(0xb0, 0x7a, 0xa1),
    Color32::from_rgb(0xff, 0x9d, 0xa7),
    Color32::from_rgb(0x9c, 0x75, 0x5f),
    Color32::from_rgb(0xba, 0xb0, 0xac),
];

/// Room around the plot for the axis labels and the scroll bars.
const LEFT: f32 = 40.0;
const BOTTOM: f32 = 20.0 + scroll_bar::THICKNESS;
const TOP: f32 = 6.0;
const RIGHT: f32 = 6.0 + scroll_bar::THICKNESS;

/// A zoom rectangle narrower or lower than this leaves that axis as it is.
const MIN_DRAG: f32 = 8.0;

/// Ctrl+Q is egui's: it closes the window with the focus. Not mentioned on macOS, where the app
/// menu's Cmd+Q quits everything.
const CLOSE_HELP: &str = if cfg!(target_os = "macos") {
    "Close the Spectrum window; pinned curves are kept"
} else {
    "Close the Spectrum window (Ctrl+Q); pinned curves are kept"
};

const ZOOM_HELP: &str = "Zoom and pan in the plot:

• Drag: zoom to the rectangle (a flat or narrow one: only frequency or only level)
• Ctrl+wheel: zoom frequency; Alt+Ctrl+wheel: zoom level
• Shift+wheel: pan frequency; Alt+Shift+wheel: pan level
• Right-drag: pan both
• Scroll bars: drag to pan, drag an end to zoom, double-click to show all
• Double-click: reset
• Esc or right-click while dragging a rectangle: cancel it";

/// A curve brought down to one level per pixel column, for one plot width and axis.
#[derive(Debug, Clone, PartialEq)]
struct Columns {
    key: Key,
    width: usize,
    scale: FrequencyScale,
    band: Band,
    /// Average and max per column, up to the curve's Nyquist frequency.
    average: Vec<f32>,
    max: Vec<f32>,
}

/// A curve in the window: a track's live curve, or a pinned one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CurveId {
    Track(TrackId),
    Pin(u64),
}

/// A curve kept from an earlier range or track, drawn dashed.
#[derive(Debug, Clone)]
struct Pin {
    id: u64,
    label: String,
    color: Color32,
    key: Key,
    spectrum: Arc<Spectrum>,
}

#[derive(Debug, Default)]
pub struct SpectrumWindow {
    pub open: bool,
    /// Curves switched off in the list.
    hidden: HashSet<CurveId>,
    columns: HashMap<CurveId, Columns>,
    pins: Vec<Pin>,
    next_pin: u64,
    zoom: Zoom,
    zoom_drag: ZoomDrag,
    /// Counts the openings: each one gets its own viewport, as egui keeps a closed viewport's
    /// close request and would close a reopened one with the same id at once.
    openings: u64,
    was_open: bool,
}

/// A drag of a zoom rectangle.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum ZoomDrag {
    #[default]
    None,
    /// Being dragged, from here.
    From(Pos2),
    /// Cancelled; nothing happens until the buttons are released.
    Cancelled,
}

/// One curve to list and draw.
struct Curve {
    id: CurveId,
    label: String,
    color: Color32,
    computing: bool,
    /// The last computed spectrum and what it is of; `None` until the first is done.
    data: Option<(Key, Arc<Spectrum>)>,
}

impl Curve {
    fn pinned(&self) -> bool {
        matches!(self.id, CurveId::Pin(_))
    }
}

impl SpectrumWindow {
    /// Show the window when open: its own OS window where the platform allows (native), else
    /// a window inside the main one (web).
    pub fn ui(&mut self, ctx: &egui::Context, model: &mut Model) {
        if self.open && !self.was_open {
            self.openings += 1;
        }
        self.was_open = self.open;
        if !self.open {
            return;
        }
        if ctx.embed_viewports() {
            let mut open = self.open;
            egui::Window::new("Spectrum")
                .open(&mut open)
                .resizable(true)
                .default_size([720.0, 420.0])
                .show(ctx, |ui| self.contents(ui, model, false));
            self.open = open;
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("Spectrum")
            .with_inner_size([820.0, 460.0])
            .with_min_inner_size([400.0, 240.0]);
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(("spectrum_window", self.openings)),
            builder,
            |ui, _class| {
                // Not on Esc: that cancels a zoom rectangle, and is easily pressed once too often.
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    self.open = false;
                }
                egui::CentralPanel::default().show_inside(ui, |ui| self.contents(ui, model, true));
            },
        );
    }

    /// The method and what the curves are over on top, the curves on the right, the plot.
    /// `own_window`: in its own OS window, which gets a close button here (a window manager
    /// may not draw one).
    fn contents(&mut self, ui: &mut egui::Ui, model: &mut Model, own_window: bool) {
        let tracks = model.spectrum_tracks();
        for &track_id in &tracks {
            if let Some(key) = model.spectrum_key(track_id) {
                model.want_spectrum(track_id, key);
            }
        }
        let live: Vec<Curve> = tracks
            .iter()
            .enumerate()
            .map(|(ix, &track_id)| Curve {
                id: CurveId::Track(track_id),
                label: super::track::track_label(model, track_id),
                color: PALETTE[ix % PALETTE.len()],
                computing: model.spectra.is_computing(track_id),
                data: model
                    .spectra
                    .shown(track_id)
                    .map(|(key, spectrum)| (*key, spectrum.clone())),
            })
            .collect();

        let mut config = model.user_config.clone();
        let mut pin = false;
        egui::TopBottomPanel::top("spectrum_header").show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                if own_window && ui.button("Close").on_hover_text(CLOSE_HELP).clicked() {
                    self.open = false;
                }
                let method = &mut config.spectrum.method;
                egui::ComboBox::from_id_salt("spectrum_method")
                    .selected_text(method.label())
                    .show_ui(ui, |ui| {
                        for option in Method::ALL {
                            ui.selectable_value(method, option, option.label())
                                .on_hover_text(option.help());
                        }
                    })
                    .response
                    .on_hover_text(method.help());
                let can_pin = live
                    .iter()
                    .any(|curve| curve.data.is_some() && !self.hidden.contains(&curve.id));
                pin = ui
                    .add_enabled(can_pin, egui::Button::new("📌 Pin"))
                    .on_hover_text(
                        "Keep the shown curves as pinned (dashed) curves, to compare them with \
                         other ranges or tracks.",
                    )
                    .clicked();
                if ui
                    .add_enabled(self.zoom.is_zoomed(), egui::Button::new("Reset zoom"))
                    .on_hover_text("Show all frequencies and the dB range of the settings")
                    .clicked()
                {
                    self.zoom = Zoom::default();
                }
                ui.label("ℹ").on_hover_text(ZOOM_HELP);
                ui.add(
                    egui::Label::new(egui::RichText::new(describe(model, &tracks)).weak())
                        .truncate(),
                );
            });
        });
        super::push_config_change(model, &config);
        if pin {
            self.pin(&live);
        }

        let curves: Vec<Curve> = live.into_iter().chain(self.pin_curves()).collect();
        self.columns
            .retain(|id, _| curves.iter().any(|curve| curve.id == *id));
        egui::SidePanel::right("spectrum_curves")
            .resizable(true)
            .default_width(220.0)
            .min_width(80.0)
            .show_inside(ui, |ui| self.legend(ui, &curves));
        egui::CentralPanel::default().show_inside(ui, |ui| {
            if curves.is_empty() {
                ui.weak("No tracks: open a file, or show a track.");
            } else {
                self.plot(ui, model, &curves);
            }
        });
    }

    /// Pin the shown live curves, each with a color no other curve has, if one is left.
    fn pin(&mut self, live: &[Curve]) {
        for curve in live {
            let Some((key, spectrum)) = &curve.data else {
                continue;
            };
            if self.hidden.contains(&curve.id) {
                continue;
            }
            let taken: Vec<Color32> = live
                .iter()
                .map(|c| c.color)
                .chain(self.pins.iter().map(|p| p.color))
                .collect();
            let color = PALETTE
                .iter()
                .copied()
                .find(|color| !taken.contains(color))
                .unwrap_or(PALETTE[(live.len() + self.pins.len()) % PALETTE.len()]);
            self.pins.push(Pin {
                id: self.next_pin,
                label: pin_label(&curve.label, key),
                color,
                key: *key,
                spectrum: spectrum.clone(),
            });
            self.next_pin += 1;
        }
    }

    fn pin_curves(&self) -> impl Iterator<Item = Curve> + '_ {
        self.pins.iter().map(|pin| Curve {
            id: CurveId::Pin(pin.id),
            label: pin.label.clone(),
            color: pin.color,
            computing: false,
            data: Some((pin.key, pin.spectrum.clone())),
        })
    }

    /// The curves, one per row: a checkbox to show it, its color and what it is; the pinned
    /// ones below, each with a button to remove it.
    fn legend(&mut self, ui: &mut egui::Ui, curves: &[Curve]) {
        ui.strong("Curves").on_hover_text(
            "The selected tracks, or else the visible ones. Select tracks with a click on their name \
             in the Tracks tab or in the track header (Ctrl: add, Shift: range).",
        );
        let mut remove = Vec::new();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let (live, pinned): (Vec<&Curve>, Vec<&Curve>) =
                curves.iter().partition(|curve| !curve.pinned());
            for curve in live {
                self.legend_row(ui, curve);
            }
            if pinned.is_empty() {
                return;
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Pinned");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Remove all").clicked() {
                        remove.extend(pinned.iter().map(|curve| curve.id));
                    }
                });
            });
            for curve in pinned {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Remove").clicked() {
                            remove.push(curve.id);
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            self.legend_row(ui, curve);
                        });
                    });
                });
            }
        });
        for id in remove {
            if let CurveId::Pin(pin) = id {
                self.pins.retain(|p| p.id != pin);
            }
            self.hidden.remove(&id);
        }
    }

    fn legend_row(&mut self, ui: &mut egui::Ui, curve: &Curve) {
        let mut shown = !self.hidden.contains(&curve.id);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if ui.checkbox(&mut shown, "").changed() {
                if shown {
                    self.hidden.remove(&curve.id);
                } else {
                    self.hidden.insert(curve.id);
                }
            }
            let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 10.0), egui::Sense::hover());
            let y = rect.center().y;
            let swatch = [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)];
            let stroke = Stroke::new(2.5, curve.color);
            if curve.pinned() {
                ui.painter()
                    .extend(Shape::dashed_line(&swatch, stroke, 4.0, 3.0));
            } else {
                ui.painter().line_segment(swatch, stroke);
            }
            if curve.computing {
                ui.weak("…");
            }
            // A truncated label shows its full text on hover by itself.
            ui.add(egui::Label::new(&curve.label).truncate());
        });
    }

    fn plot(&mut self, ui: &mut egui::Ui, model: &Model, curves: &[Curve]) {
        let size = ui.available_size().max(egui::vec2(300.0, 160.0));
        let (outer, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let plot = Rect::from_min_max(
            outer.min + egui::vec2(LEFT, TOP),
            outer.max - egui::vec2(RIGHT, BOTTOM),
        );
        let painter = ui.painter().with_clip_rect(outer.intersect(ui.clip_rect()));
        painter.rect_filled(plot, 0.0, ui.visuals().extreme_bg_color);

        let settings = model.user_config.spectrogram;
        let nyquist = curves
            .iter()
            .filter_map(|curve| curve.data.as_ref())
            .map(|(key, _)| key.request.sample_rate as f64 / 2.0)
            .fold(0.0, f64::max);
        let nyquist = if nyquist > 0.0 { nyquist } else { 24_000.0 };
        let axes = self.zoom.axes(&settings, nyquist);
        let zoom_rect = self.zoom_input(ui, &response, plot, &axes, &model.user_config.navigation);
        let accent = model.user_config.active_theme_colors(ui.visuals()).accent;
        let axes = self.zoom.axes(&settings, nyquist);
        self.scroll_bars(ui, outer, plot, &axes, accent);
        let axes = self.zoom.axes(&settings, nyquist);
        let (scale, band) = (axes.scale, axes.band);
        let y_of = |db: f32| plot.top() + axes.db.y_of(db) * plot.height();

        self.grid(ui, &painter, plot, &axes);
        // Curves run out of a zoomed plot.
        let curve_painter = painter.with_clip_rect(plot.intersect(painter.clip_rect()));

        let width = plot.width().round().max(1.0) as usize;
        let show_max = model.user_config.spectrum.method == Method::AverageMax;
        // Pinned curves first, so the live ones stay on top.
        for curve in curves.iter().rev() {
            if self.hidden.contains(&curve.id) {
                continue;
            }
            let Some(columns) = self.columns_of(curve, width, scale, band) else {
                continue;
            };
            let points = |levels: &[f32]| -> Vec<Pos2> {
                levels
                    .iter()
                    .enumerate()
                    .map(|(column, &db)| Pos2::new(plot.left() + column as f32 + 0.5, y_of(db)))
                    .collect()
            };
            let draw = |levels: &[f32], stroke: Stroke| {
                if curve.pinned() {
                    curve_painter.extend(Shape::dashed_line(&points(levels), stroke, 6.0, 4.0));
                } else {
                    curve_painter.add(Shape::line(points(levels), stroke));
                }
            };
            if show_max && has_max(curve) {
                draw(
                    &columns.max,
                    Stroke::new(1.0, curve.color.gamma_multiply(0.6)),
                );
            }
            draw(&columns.average, Stroke::new(1.5, curve.color));
        }

        if let Some(rect) = zoom_rect {
            let colors = model.user_config.active_theme_colors(ui.visuals());
            painter.rect(
                rect,
                0.0,
                colors.waveform_selection_fill,
                Stroke::new(1.0, colors.accent),
                egui::epaint::StrokeKind::Inside,
            );
        }

        if let Some(pos) = response.hover_pos().filter(|pos| plot.contains(*pos)) {
            let column = ((pos.x - plot.left()) as usize).min(width - 1);
            let x = (column as f64 + 0.5) / width as f64;
            let hz = axes.hz_at(x);
            let half = 0.5 / width as f64;
            let hz_per_point = axes.hz_at(x + half) - axes.hz_at(x - half);
            painter.vline(
                pos.x,
                plot.y_range(),
                Stroke::new(1.0, ui.visuals().weak_text_color()),
            );
            let mut lines = vec![(hz_readout(hz, hz_per_point), ui.visuals().text_color())];
            for curve in curves {
                let level = |levels: &[f32]| levels.get(column).copied();
                let Some(columns) = self
                    .columns
                    .get(&curve.id)
                    .filter(|_| !self.hidden.contains(&curve.id))
                else {
                    continue;
                };
                let Some(average) = level(&columns.average) else {
                    continue;
                };
                let max = level(&columns.max)
                    .filter(|_| show_max && has_max(curve))
                    .map(|max| format!(", max {max:.1}"))
                    .unwrap_or_default();
                lines.push((
                    format!("{}: {average:.1}{max} dB", curve.label),
                    curve.color,
                ));
            }
            readout(ui, &painter, plot, lines);
        }
    }

    /// The scroll bars: frequency under the plot, level to the right of it.
    fn scroll_bars(
        &mut self,
        ui: &egui::Ui,
        outer: Rect,
        plot: Rect,
        axes: &Axes,
        accent: Color32,
    ) {
        let (all, shown, min_len) = axes.x_spans();
        let bar = Rect::from_x_y_ranges(
            plot.x_range(),
            outer.bottom() - scroll_bar::THICKNESS..=outer.bottom(),
        );
        match scroll_bar::ui(ui, bar, Direction::Horizontal, all, shown, min_len, accent) {
            Some(Change::Show(span)) => self.zoom.x_span(axes, span),
            Some(Change::Reset) => self.zoom.reset_x(),
            None => {}
        }
        let (all, shown, min_len) = axes.y_spans();
        let bar = Rect::from_x_y_ranges(
            plot.right() + 4.0..=plot.right() + 4.0 + scroll_bar::THICKNESS,
            plot.y_range(),
        );
        match scroll_bar::ui(ui, bar, Direction::Vertical, all, shown, min_len, accent) {
            Some(Change::Show(span)) => self.zoom.y_span(axes, span),
            Some(Change::Reset) => self.zoom.reset_y(),
            None => {}
        }
    }

    /// Zoom and pan from the pointer over the plot, with the tracks' wheel modifiers. Returns
    /// the zoom rectangle being dragged.
    fn zoom_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        plot: Rect,
        axes: &Axes,
        navigation: &NavigationConfig,
    ) -> Option<Rect> {
        let fraction = |pos: Pos2| (pos - plot.min) / plot.size();
        if response.double_clicked() {
            self.zoom = Zoom::default();
            self.zoom_drag = ZoomDrag::None;
            return None;
        }
        // Before anything else: egui ends the drag itself on Esc, which is not a release.
        let (cancel, any_down) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Escape) || i.pointer.secondary_pressed(),
                i.pointer.any_down(),
            )
        });
        match self.zoom_drag {
            ZoomDrag::From(_) if cancel => {
                self.zoom_drag = ZoomDrag::Cancelled;
                return None;
            }
            ZoomDrag::Cancelled if any_down => return None,
            ZoomDrag::Cancelled => self.zoom_drag = ZoomDrag::None,
            _ => {}
        }
        if response.dragged_by(egui::PointerButton::Secondary) {
            // The content follows the pointer.
            let by = ui.input(|i| i.pointer.delta()) / plot.size();
            self.zoom
                .x_part(axes, f64::from(-by.x), f64::from(1.0 - by.x));
            self.zoom.y_part(axes, -by.y, 1.0 - by.y);
            return None;
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            self.zoom_drag = ui
                .input(|i| i.pointer.press_origin())
                .filter(|origin| plot.contains(*origin))
                .map_or(ZoomDrag::None, ZoomDrag::From);
        }
        if let ZoomDrag::From(origin) = self.zoom_drag {
            let current = ui.input(|i| i.pointer.latest_pos()).unwrap_or(origin);
            let mut rect = Rect::from_two_pos(origin, plot.clamp(current));
            let (zoom_x, zoom_y) = (rect.width() >= MIN_DRAG, rect.height() >= MIN_DRAG);
            // Drawn as it will zoom: over the whole of an axis that stays as it is.
            if !zoom_x {
                rect = Rect::from_x_y_ranges(plot.x_range(), rect.y_range());
            }
            if !zoom_y {
                rect = Rect::from_x_y_ranges(rect.x_range(), plot.y_range());
            }
            if response.dragged_by(egui::PointerButton::Primary) {
                return (zoom_x || zoom_y).then_some(rect);
            }
            self.zoom_drag = ZoomDrag::None;
            let (min, max) = (fraction(rect.min), fraction(rect.max));
            if zoom_x {
                self.zoom.x_part(axes, f64::from(min.x), f64::from(max.x));
            }
            if zoom_y {
                self.zoom.y_part(axes, min.y, max.y);
            }
            return None;
        }

        let pos = response.hover_pos().filter(|pos| plot.contains(*pos))?;
        let scroll_zoom_speed = ui.ctx().options(|o| o.input_options.scroll_zoom_speed);
        let action = ui.input(|i| {
            track_scroll_action(
                i.modifiers,
                i.smooth_scroll_delta,
                zoom_delta_to_scroll_delta(i.zoom_delta(), scroll_zoom_speed),
                pos,
                navigation,
            )
        })?;
        let at = fraction(pos);
        match action {
            TrackScrollAction::PanX { nr_pixels } => {
                let by = f64::from(nr_pixels / plot.width());
                self.zoom.x_part(axes, by, 1.0 + by);
            }
            TrackScrollAction::PanY { nr_pixels } => {
                let by = nr_pixels / plot.height();
                self.zoom.y_part(axes, -by, 1.0 - by);
            }
            TrackScrollAction::ZoomX { nr_pixels, .. } => {
                if let Some((left, right)) = zoomed_part(nr_pixels, at.x, plot.width()) {
                    self.zoom.x_part(axes, f64::from(left), f64::from(right));
                }
            }
            TrackScrollAction::ZoomY { nr_pixels, .. } => {
                if let Some((top, bottom)) = zoomed_part(nr_pixels, at.y, plot.height()) {
                    self.zoom.y_part(axes, top, bottom);
                }
            }
        }
        None
    }

    /// The grid and axis labels: frequency ticks along the bottom, dB along the left.
    fn grid(&self, ui: &egui::Ui, painter: &egui::Painter, plot: Rect, axes: &Axes) {
        let line = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        let text = ui.visuals().weak_text_color();
        let font = FontId::proportional(11.0);
        let x_of = |hz: f64| plot.left() + axes.x_of(hz) * plot.width();
        let mut free_from = f32::NEG_INFINITY;
        for tick in frequency_ticks(axes.scale, axes.band, plot.width()) {
            let x = x_of(tick.hz);
            let Some(label) = tick.label else {
                painter.vline(
                    x,
                    plot.y_range(),
                    Stroke::new(1.0, line.color.gamma_multiply(0.5)),
                );
                continue;
            };
            painter.vline(x, plot.y_range(), line);
            let galley = painter.layout_no_wrap(label, font.clone(), text);
            let left =
                (x - galley.size().x / 2.0).clamp(plot.left(), plot.right() - galley.size().x);
            if left >= free_from {
                free_from = left + galley.size().x + 6.0;
                painter.galley(Pos2::new(left, plot.bottom() + 2.0), galley, text);
            }
        }
        let step = nice_step(f64::from(axes.db.span()) * 24.0 / f64::from(plot.height().max(1.0)));
        let mut tick = (f64::from(axes.db.floor) / step).ceil();
        while tick * step <= f64::from(axes.db.ceiling) {
            let db = tick * step;
            let y = plot.top() + axes.db.y_of(db as f32) * plot.height();
            painter.hline(plot.x_range(), y, line);
            painter.text(
                Pos2::new(plot.left() - 4.0, y),
                egui::Align2::RIGHT_CENTER,
                fixed(db, step),
                font.clone(),
                text,
            );
            tick += 1.0;
        }
        painter.text(
            Pos2::new(plot.left() - 4.0, plot.top()),
            egui::Align2::RIGHT_TOP,
            "dB",
            font,
            text,
        );
    }

    /// `curve` per pixel column, from the cache or brought down from its bins.
    fn columns_of(
        &mut self,
        curve: &Curve,
        width: usize,
        scale: FrequencyScale,
        band: Band,
    ) -> Option<&Columns> {
        let (key, spectrum) = curve.data.as_ref()?;
        let fresh = self.columns.get(&curve.id).is_some_and(|columns| {
            columns.key == *key
                && columns.width == width
                && columns.scale == scale
                && columns.band == band
        });
        if !fresh {
            let nyquist = key.request.sample_rate as f64 / 2.0;
            let (average, max) = to_columns(spectrum, scale, band, width, nyquist);
            self.columns.insert(
                curve.id,
                Columns {
                    key: *key,
                    width,
                    scale,
                    band,
                    average,
                    max,
                },
            );
        }
        self.columns.get(&curve.id)
    }
}

/// Whether the curve has a max apart from its average: not for one FFT over the whole range.
fn has_max(curve: &Curve) -> bool {
    curve
        .data
        .as_ref()
        .is_some_and(|(key, _)| !key.request.whole)
}

/// A pinned curve's name: the track's, and the range in the file. "0 L a.wav · 1.200–1.500 s".
fn pin_label(track: &str, key: &Key) -> String {
    let request = key.request;
    let seconds = |ix: usize| ix as f64 / request.sample_rate as f64;
    let whole = if request.whole { " · whole" } else { "" };
    format!(
        "{track} · {:.3}–{:.3} s{whole}",
        seconds(request.start),
        seconds(request.end)
    )
}

/// A spectrum brought down to `width` pixel columns along `band` (left: low), each the highest
/// bin inside it or between the two nearest; columns past `nyquist` are left off.
fn to_columns(
    spectrum: &Spectrum,
    scale: FrequencyScale,
    band: Band,
    width: usize,
    nyquist: f64,
) -> (Vec<f32>, Vec<f32>) {
    let nr_bins = spectrum.average.len();
    if nr_bins < 2 || width == 0 {
        return (Vec::new(), Vec::new());
    }
    // Columns up to the curve's Nyquist frequency.
    let end = (0..width)
        .take_while(|&column| {
            scale.hz_at(1.0 - (column as f64 + 0.5) / width as f64, band) <= nyquist
        })
        .count();
    let sources = pixel_sources(scale, band, spectrum.bin_hz, nr_bins, width);
    let pick = |levels: &[f32]| -> Vec<f32> {
        sources
            .iter()
            .rev()
            .take(end)
            .map(|source| source.level(levels))
            .collect()
    };
    (pick(&spectrum.average), pick(&spectrum.max))
}

/// What the curves are over, from the first one shown: "Selection: 0.300 s · FFT 2048, Hann
/// · 27 frames".
fn describe(model: &Model, tracks: &[TrackId]) -> String {
    let what = if model.tracks.selection_info.is_selected() {
        "Selection"
    } else {
        "Visible range"
    };
    let Some((key, spectrum)) = tracks.iter().find_map(|&id| model.spectra.shown(id)) else {
        return format!("{what}: computing…");
    };
    let request = key.request;
    let seconds = |samples: usize| samples as f64 / request.sample_rate as f64;
    let length = seconds(request.end - request.start);
    if request.whole {
        let capped = if spectrum.samples >= MAX_WHOLE {
            format!(" (its first {:.1} s)", seconds(spectrum.samples))
        } else {
            String::new()
        };
        format!(
            "{what}: {length:.3} s · one FFT{capped}, {} steps",
            hz_readout(spectrum.bin_hz, spectrum.bin_hz / 10.0)
        )
    } else {
        format!(
            "{what}: {length:.3} s · FFT {}, {} · {} frames",
            request.fft_size,
            request.window.label(),
            spectrum.frames
        )
    }
}

/// The hover readout in the plot's top-right corner: frequency, then each curve's level.
fn readout(ui: &egui::Ui, painter: &egui::Painter, plot: Rect, lines: Vec<(String, Color32)>) {
    let font = FontId::proportional(12.0);
    let galleys: Vec<_> = lines
        .into_iter()
        .map(|(text, color)| painter.layout_no_wrap(text, font.clone(), color))
        .collect();
    let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let height: f32 = galleys.iter().map(|g| g.size().y).sum();
    let rect = Rect::from_min_size(
        Pos2::new(plot.right() - width - 12.0, plot.top() + 4.0),
        egui::vec2(width + 8.0, height + 6.0),
    );
    painter.rect(
        rect,
        3.0,
        ui.visuals().window_fill.gamma_multiply(0.9),
        ui.visuals().window_stroke(),
        egui::epaint::StrokeKind::Inside,
    );
    let mut y = rect.top() + 3.0;
    for galley in galleys {
        let h = galley.size().y;
        painter.galley(Pos2::new(rect.left() + 4.0, y), galley, Color32::WHITE);
        y += h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spectrum(levels: Vec<f32>, bin_hz: f64) -> Spectrum {
        Spectrum {
            bin_hz,
            max: levels.iter().map(|l| l + 10.0).collect(),
            average: levels,
            frames: 1,
            samples: 0,
        }
    }

    #[test]
    fn columns_take_the_loudest_bin_and_stop_at_the_curves_nyquist() {
        // 11 bins 100 Hz apart (0 to 1 kHz), a peak at 300 Hz.
        let mut levels = vec![-100.0; 11];
        levels[3] = -10.0;
        let spectrum = spectrum(levels, 100.0);
        let linear = FrequencyScale::Linear;
        // A plot up to 2 kHz, 10 columns of 200 Hz: the curve ends at 1 kHz.
        let band = Band::full(linear, 2_000.0);
        let (average, max) = to_columns(&spectrum, linear, band, 10, 1_000.0);
        assert_eq!(average.len(), 5);
        assert_eq!(average[1], -10.0);
        assert_eq!(max[1], 0.0);
        assert_eq!(average[0], -100.0);
    }

    fn key(start: usize, end: usize, whole: bool) -> Key {
        Key {
            buffer_id: Default::default(),
            request: crate::audio::spectrum::Request {
                start,
                end,
                sample_rate: 48_000,
                fft_size: 2048,
                window: crate::audio::stft::Window::Hann,
                whole,
            },
        }
    }

    fn live(ix: u64, data: bool) -> Curve {
        let mut track_ids = slotmap::SlotMap::<TrackId, ()>::with_key();
        let track_id = (0..=ix).map(|_| track_ids.insert(())).last().unwrap();
        Curve {
            id: CurveId::Track(track_id),
            label: format!("{ix} L a.wav"),
            color: PALETTE[ix as usize],
            computing: false,
            data: data.then(|| {
                (
                    key(48_000, 72_000, false),
                    Arc::new(spectrum(vec![0.0; 3], 1.0)),
                )
            }),
        }
    }

    #[test]
    fn pinning_keeps_the_shown_curves_in_free_colors() {
        let mut window = SpectrumWindow::default();
        let curves = [live(0, true), live(1, true), live(2, false), live(3, true)];
        window.hidden.insert(curves[3].id);
        window.pin(&curves);
        // Not the one without a curve yet, nor the hidden one.
        let labels: Vec<_> = window.pins.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            labels,
            ["0 L a.wav · 1.000–1.500 s", "1 L a.wav · 1.000–1.500 s"]
        );
        // Colors the live curves (0 to 3) and each other don't have.
        let colors: Vec<_> = window.pins.iter().map(|p| p.color).collect();
        assert_eq!(colors, [PALETTE[4], PALETTE[5]]);
        // Pinned again: new pins with new ids.
        window.pin(&curves);
        let ids: Vec<_> = window.pins.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 1, 2, 3]);
    }

    #[test]
    fn a_whole_range_pin_says_so_and_has_no_max() {
        assert_eq!(
            pin_label("0 L a.wav", &key(0, 24_000, true)),
            "0 L a.wav · 0.000–0.500 s · whole"
        );
        let mut curve = live(0, true);
        assert!(has_max(&curve));
        curve.data = Some((key(0, 24_000, true), Arc::new(spectrum(vec![0.0; 3], 1.0))));
        assert!(!has_max(&curve));
    }
}
