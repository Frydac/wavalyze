//! Scroll bars of the Spectrum plot: where the shown part of an axis lies in all of it. Dragging
//! the thumb pans, dragging one of its ends zooms, a double-click shows all of the axis.

use egui::{CursorIcon, PointerButton, Rect, Sense};

use crate::view::overview::{self, DragMotion};

pub(super) const THICKNESS: f32 = 10.0;

/// Shortest thumb drawn, and shortest one to grab.
const MIN_THUMB: f32 = 3.0;
const MIN_HIT: f32 = 24.0;
const END_HIT: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Horizontal,
    Vertical,
}

/// A stretch of an axis, in units that grow to the right or down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Span {
    pub start: f64,
    pub end: f64,
}

impl Span {
    fn len(self) -> f64 {
        self.end - self.start
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Change {
    Show(Span),
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Start,
    Middle,
    End,
}

/// A drag of the thumb. Both spans stay as they were at its start, so the thumb follows the
/// pointer also when what is shown stuck out of the axis' normal range.
#[derive(Debug, Clone, Copy)]
struct Drag {
    part: Part,
    all: Span,
    shown: Span,
    motion: DragMotion,
}

impl Drag {
    /// What to show after moving by `by`: inside the bar, and at least `min_len` long.
    fn moved(&self, by: f64, min_len: f64) -> Span {
        let Span { start, end } = self.shown;
        match self.part {
            Part::Start => Span {
                start: (start + by).min(end - min_len).max(self.all.start),
                end,
            },
            Part::End => Span {
                start,
                end: (end + by).max(start + min_len).min(self.all.end),
            },
            Part::Middle => {
                let start = (start + by)
                    .min(self.all.end - self.shown.len())
                    .max(self.all.start);
                Span {
                    start,
                    end: start + self.shown.len(),
                }
            }
        }
    }
}

/// Start and end of the thumb along a bar of `length`, at least `min` long.
fn thumb(all: Span, shown: Span, length: f32, min: f32) -> (f32, f32) {
    let at = |value: f64| ((value - all.start) / all.len()).clamp(0.0, 1.0) as f32 * length;
    let (start, end) = (at(shown.start), at(shown.end));
    let len = (end - start).max(min).min(length);
    let start = ((start + end - len) / 2.0).min(length - len).max(0.0);
    (start, start + len)
}

/// The part of the thumb at `position` along the bar, if any.
fn part_at(all: Span, shown: Span, length: f32, position: f32) -> Option<Part> {
    let (start, end) = thumb(all, shown, length, MIN_HIT);
    if !(start..=end).contains(&position) {
        return None;
    }
    let edge = END_HIT.min((end - start) / 3.0);
    Some(if position < start + edge {
        Part::Start
    } else if position > end - edge {
        Part::End
    } else {
        Part::Middle
    })
}

/// Draw the bar in `rect` with `shown` out of `all` and return what the user did with it.
pub(super) fn ui(
    ui: &egui::Ui,
    rect: Rect,
    direction: Direction,
    all: Span,
    shown: Span,
    min_len: f64,
    accent: egui::Color32,
) -> Option<Change> {
    let inner = rect.shrink(1.0);
    if !inner.is_positive() || all.len() <= 0.0 {
        return None;
    }
    let horizontal = direction == Direction::Horizontal;
    let (origin, length) = if horizontal {
        (inner.left(), inner.width())
    } else {
        (inner.top(), inner.height())
    };
    let along = |pos: egui::Pos2| if horizontal { pos.x } else { pos.y } - origin;

    let id = ui.id().with(("spectrum_scroll_bar", horizontal));
    let response = ui
        .interact(rect, id, Sense::click_and_drag())
        .on_hover_text(
            "The part shown. Drag to pan, drag an end to zoom (Shift: fine), double-click to show all.",
        );
    let mut change = None;
    if response.double_clicked() {
        change = Some(Change::Reset);
    }
    if response.drag_started_by(PointerButton::Primary)
        && let Some(from) = ui.input(|i| i.pointer.press_origin()).map(along)
        && let Some(part) = part_at(all, shown, length, from)
    {
        let motion = DragMotion::new(all.len() / f64::from(length), shown.len(), length, from);
        let drag = Drag {
            part,
            all,
            shown,
            motion,
        };
        ui.data_mut(|data| data.insert_temp(id, drag));
    }
    let mut drag = ui.data(|data| data.get_temp::<Drag>(id));
    if !response.dragged_by(PointerButton::Primary) && drag.take().is_some() {
        ui.data_mut(|data| data.remove::<Drag>(id));
    }
    if let Some(drag) = &mut drag
        && let Some(pos) = response.interact_pointer_pos()
    {
        drag.motion
            .advance(along(pos), ui.input(|i| i.modifiers.shift));
        ui.data_mut(|data| data.insert_temp(id, *drag));
        change = Some(Change::Show(drag.moved(drag.motion.total(), min_len)));
    }

    let part = drag.map(|drag| drag.part).or_else(|| {
        let pos = response.hover_pos()?;
        part_at(all, shown, length, along(pos))
    });
    if let Some(part) = part {
        ui.ctx().set_cursor_icon(match part {
            Part::Middle if drag.is_some() => CursorIcon::Grabbing,
            Part::Middle => CursorIcon::Grab,
            _ if horizontal => CursorIcon::ResizeColumn,
            _ => CursorIcon::ResizeRow,
        });
    }

    let all = drag.map_or(all, |drag| drag.all);
    let shown = match change {
        Some(Change::Show(span)) => span,
        Some(Change::Reset) => all,
        None => shown,
    };
    let (start, end) = thumb(all, shown, length, MIN_THUMB);
    let (start, end) = (origin + start, origin + end);
    let thumb = if horizontal {
        Rect::from_x_y_ranges(start..=end, inner.y_range())
    } else {
        Rect::from_x_y_ranges(inner.x_range(), start..=end)
    };
    let visuals = ui.visuals();
    ui.painter().rect(
        rect,
        2.0,
        visuals.extreme_bg_color,
        visuals.widgets.noninteractive.bg_stroke,
        egui::epaint::StrokeKind::Inside,
    );
    overview::draw_viewport(ui.painter(), thumb, 1, accent);
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Span = Span {
        start: 0.0,
        end: 1.0,
    };
    const SHOWN: Span = Span {
        start: 0.25,
        end: 0.5,
    };

    fn moved(part: Part, by: f64) -> (f64, f64) {
        let drag = Drag {
            part,
            all: ALL,
            shown: SHOWN,
            motion: DragMotion::new(0.01, 0.25, 100.0, 0.0),
        };
        let span = drag.moved(by, 0.125);
        (span.start, span.end)
    }

    #[test]
    fn dragging_stays_inside_the_bar() {
        assert_eq!(moved(Part::Middle, 0.25), (0.5, 0.75));
        assert_eq!(moved(Part::Middle, 3.0), (0.75, 1.0));
        assert_eq!(moved(Part::Middle, -3.0), (0.0, 0.25));
        // An end leaves the other one alone and doesn't cross it.
        assert_eq!(moved(Part::Start, 3.0), (0.375, 0.5));
        assert_eq!(moved(Part::Start, -3.0), (0.0, 0.5));
        assert_eq!(moved(Part::End, -3.0), (0.25, 0.375));
        assert_eq!(moved(Part::End, 3.0), (0.25, 1.0));
    }

    #[test]
    fn a_tiny_thumb_can_be_seen_and_grabbed() {
        assert_eq!(thumb(ALL, SHOWN, 200.0, 3.0), (50.0, 100.0));
        let tiny = Span {
            start: 0.0,
            end: 1e-4,
        };
        assert_eq!(thumb(ALL, tiny, 200.0, 3.0), (0.0, 3.0));
        assert_eq!(part_at(ALL, tiny, 200.0, 2.0), Some(Part::Start));
        assert_eq!(part_at(ALL, tiny, 200.0, 12.0), Some(Part::Middle));
        assert_eq!(part_at(ALL, tiny, 200.0, 22.0), Some(Part::End));
        assert_eq!(part_at(ALL, tiny, 200.0, 30.0), None);
    }
}
