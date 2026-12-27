use crate::model::{
    config::{RULER_SLOT_WIDTH, VALUE_OVERVIEW_WIDTH},
    track::{HEADER_HEIGHT, Lanes},
};

const RESIZE_HANDLE_HEIGHT: f32 = 3.0;
/// Height of the grab band on the line between the waveform and spectrogram lanes. It overlays
/// both lanes, like the resize handle overlays the track's bottom edge.
pub(super) const LANE_DIVIDER_HEIGHT: f32 = 5.0;

/// The shared horizontal split between a track's sidebar and its waveform content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::view) struct TrackColumns {
    pub sidebar: egui::Rect,
    pub content: egui::Rect,
}

impl TrackColumns {
    pub(in crate::view) fn new(rect: egui::Rect, sidebar_width: f32) -> Self {
        let rect = non_negative_rect(rect);
        let sidebar_width = if sidebar_width.is_nan() {
            0.0
        } else {
            sidebar_width.clamp(0.0, rect.width())
        };
        let split_x = rect.left() + sidebar_width;

        Self {
            sidebar: egui::Rect::from_min_max(rect.min, egui::pos2(split_x, rect.bottom())),
            content: egui::Rect::from_min_max(egui::pos2(split_x, rect.top()), rect.right_bottom()),
        }
    }
}

/// All fixed geometry for one track.
///
/// Component renderers should treat these rectangles as authoritative. The resize handle and
/// the lane divider are the only intentional overlaps: they sit over the track's bottom edge and
/// over the line between the lanes, without reducing the lanes or the sidebar body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TrackLayout {
    pub track: egui::Rect,
    pub columns: TrackColumns,
    /// Top line of the track panel (the column left of the value overview and rulers), beside
    /// the waveform header: mute and solo.
    pub sidebar_header_controls: egui::Rect,
    /// First line of the sidebar body, left of the rulers (offset controls).
    pub offset_controls: egui::Rect,
    /// Ruler-aligned header slot shared by the reset and auto-fit Y buttons (waveform shown).
    pub y_zoom_controls: Option<egui::Rect>,
    pub stats_viewport: egui::Rect,
    /// The value overview and rulers sit beside the waveform lane, when it is shown.
    pub value_overview: Option<egui::Rect>,
    pub db_ruler: Option<egui::Rect>,
    pub amplitude_ruler: Option<egui::Rect>,
    /// Beside the spectrogram lane: the Hz ruler in the right-most ruler slot, the color bar in
    /// the value overview slot.
    pub frequency_ruler: Option<egui::Rect>,
    pub color_bar: Option<egui::Rect>,
    pub waveform_header: egui::Rect,
    /// The content below the header: all lanes.
    pub content_body: egui::Rect,
    pub waveform_canvas: Option<egui::Rect>,
    pub spectrogram_canvas: Option<egui::Rect>,
    /// Grab band on the line between the lanes, with both shown.
    pub lane_divider: Option<egui::Rect>,
    pub resize_handle: egui::Rect,
}

impl TrackLayout {
    pub fn new(
        track: egui::Rect,
        sidebar_width: f32,
        show_amplitude_ruler: bool,
        show_db_ruler: bool,
        lanes: Lanes,
        lane_split: f32,
    ) -> Self {
        let track = non_negative_rect(track);
        let columns = TrackColumns::new(track, sidebar_width);
        let header_height = HEADER_HEIGHT.min(track.height());
        let body_top = track.top() + header_height;

        let content_body = egui::Rect::from_min_max(
            egui::pos2(columns.content.left(), body_top),
            columns.content.right_bottom(),
        );
        let (waveform_canvas, spectrogram_canvas, lane_divider) = match lanes {
            Lanes::Waveform => (Some(content_body), None, None),
            Lanes::Spectrogram => (None, Some(content_body), None),
            Lanes::Both => {
                let split_y =
                    content_body.top() + content_body.height() * Lanes::clamp_split(lane_split);
                let mut waveform = content_body;
                waveform.max.y = split_y;
                let mut spectrogram = content_body;
                spectrogram.min.y = split_y;
                let half = (LANE_DIVIDER_HEIGHT / 2.0).min(content_body.height() / 2.0);
                let divider = egui::Rect::from_x_y_ranges(
                    content_body.x_range(),
                    (split_y - half).max(content_body.top())
                        ..=(split_y + half).min(content_body.bottom()),
                );
                (Some(waveform), Some(spectrogram), Some(divider))
            }
        };

        let sidebar_header = egui::Rect::from_min_max(
            columns.sidebar.min,
            egui::pos2(columns.sidebar.right(), body_top),
        );
        let sidebar_body = egui::Rect::from_min_max(
            egui::pos2(columns.sidebar.left(), body_top),
            columns.sidebar.right_bottom(),
        );

        // Rulers are assigned from the waveform edge leftward. Amplitude remains right-most,
        // matching the existing per-track presentation. The slots are kept without the waveform
        // lane, so the stats keep their width.
        let mut ruler_cursor_x = sidebar_body.right();
        let amplitude_ruler = show_amplitude_ruler
            .then(|| take_ruler_slot(sidebar_body, &mut ruler_cursor_x))
            .flatten();
        let db_ruler = show_db_ruler
            .then(|| take_ruler_slot(sidebar_body, &mut ruler_cursor_x))
            .flatten();

        let value_overview = (amplitude_ruler.is_some() || db_ruler.is_some())
            .then(|| take_slot(sidebar_body, &mut ruler_cursor_x, VALUE_OVERVIEW_WIDTH))
            .flatten();

        let beside = |lane: Option<egui::Rect>, slot: Option<egui::Rect>| {
            Some(egui::Rect::from_x_y_ranges(
                slot?.x_range(),
                lane?.y_range(),
            ))
        };
        // Beside the spectrogram lane: its Hz ruler and color bar, clear of the track-height
        // handle at the bottom.
        let frequency_ruler = beside(spectrogram_canvas, amplitude_ruler.or(db_ruler));
        let color_bar = beside(spectrogram_canvas, value_overview)
            .map(|mut rect| {
                rect.max.y = (rect.bottom() - RESIZE_HANDLE_HEIGHT).max(rect.top());
                rect
            })
            .filter(|rect| rect.is_positive());
        // Beside the waveform lane only: its value rulers and overview.
        let beside_waveform = |slot: Option<egui::Rect>| beside(waveform_canvas, slot);
        let amplitude_ruler = beside_waveform(amplitude_ruler);
        let db_ruler = beside_waveform(db_ruler);
        let value_overview = beside_waveform(value_overview)
            .map(|mut rect| {
                // The track-height handle overlays the bottom of the body, the lane divider the
                // bottom of the waveform lane. Keep value edge resizing outside those bands.
                let band = if lane_divider.is_some() {
                    LANE_DIVIDER_HEIGHT / 2.0
                } else {
                    RESIZE_HANDLE_HEIGHT
                };
                rect.max.y = (rect.bottom() - band).max(rect.top());
                rect
            })
            .filter(|rect| rect.is_positive());

        let offset_bottom = sidebar_body.top() + HEADER_HEIGHT.min(sidebar_body.height());
        let offset_controls =
            egui::Rect::from_min_max(sidebar_body.min, egui::pos2(ruler_cursor_x, offset_bottom));
        let stats_viewport = egui::Rect::from_min_max(
            egui::pos2(sidebar_body.left(), offset_bottom),
            egui::pos2(ruler_cursor_x, sidebar_body.bottom()),
        );

        let rightmost_ruler = amplitude_ruler.or(db_ruler);
        let y_zoom_controls = rightmost_ruler
            .filter(|_| waveform_canvas.is_some())
            .map(|ruler| {
                egui::Rect::from_min_max(
                    egui::pos2(ruler.left(), sidebar_header.top()),
                    egui::pos2(ruler.right(), sidebar_header.bottom()),
                )
            });
        // The track panel: the column left of the value overview and rulers, over the whole
        // track height. Its top line holds the track controls.
        let sidebar_header_controls = egui::Rect::from_min_max(
            sidebar_header.min,
            egui::pos2(ruler_cursor_x, sidebar_header.bottom()),
        );

        let waveform_header = egui::Rect::from_min_max(
            columns.content.min,
            egui::pos2(columns.content.right(), body_top),
        );

        let resize_height = RESIZE_HANDLE_HEIGHT.min(track.height());
        let resize_handle = egui::Rect::from_min_max(
            egui::pos2(track.left(), track.bottom() - resize_height),
            track.right_bottom(),
        );

        Self {
            track,
            columns,
            sidebar_header_controls,
            offset_controls,
            y_zoom_controls,
            stats_viewport,
            value_overview,
            db_ruler,
            amplitude_ruler,
            frequency_ruler,
            color_bar,
            waveform_header,
            content_body,
            waveform_canvas,
            spectrogram_canvas,
            lane_divider,
            resize_handle,
        }
    }
}

/// Collapse an inverted input rectangle at its minimum edge. Normal egui layout rectangles are
/// already valid, but doing this at the geometry boundary guarantees that all derived regions
/// have non-negative dimensions.
fn non_negative_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right().max(rect.left()), rect.bottom().max(rect.top())),
    )
}

fn take_ruler_slot(body: egui::Rect, cursor_x: &mut f32) -> Option<egui::Rect> {
    take_slot(body, cursor_x, RULER_SLOT_WIDTH)
}

fn take_slot(body: egui::Rect, cursor_x: &mut f32, slot_width: f32) -> Option<egui::Rect> {
    let available_width = (*cursor_x - body.left()).max(0.0);
    let width = slot_width.min(available_width);
    if width <= 0.0 || body.height() <= 0.0 {
        return None;
    }

    let rect = egui::Rect::from_min_max(
        egui::pos2(*cursor_x - width, body.top()),
        egui::pos2(*cursor_x, body.bottom()),
    );
    *cursor_x -= width;
    Some(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(width: f32, height: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(width, height))
    }

    #[test]
    fn columns_clamp_sidebar_to_available_width() {
        let columns = TrackColumns::new(rect(100.0, 50.0), 140.0);

        assert_eq!(columns.sidebar.width(), 100.0);
        assert_eq!(columns.content.width(), 0.0);
        assert_eq!(columns.sidebar.right(), columns.content.left());
    }

    #[test]
    fn both_rulers_are_right_aligned_with_amplitude_rightmost() {
        let layout = TrackLayout::new(
            rect(500.0, 100.0),
            250.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );
        let amplitude = layout.amplitude_ruler.unwrap();
        let db = layout.db_ruler.unwrap();

        assert_eq!(amplitude.width(), RULER_SLOT_WIDTH);
        assert_eq!(db.width(), RULER_SLOT_WIDTH);
        assert_eq!(amplitude.right(), layout.columns.sidebar.right());
        assert_eq!(db.right(), amplitude.left());
        let overview = layout.value_overview.unwrap();
        assert_eq!(overview.width(), VALUE_OVERVIEW_WIDTH);
        assert_eq!(overview.right(), db.left());
        assert_eq!(layout.stats_viewport.right(), overview.left());
        assert_eq!(
            layout.y_zoom_controls.unwrap().x_range(),
            amplitude.x_range()
        );
        assert_eq!(layout.y_zoom_controls.unwrap().width(), RULER_SLOT_WIDTH);
        assert_eq!(
            layout.sidebar_header_controls.right(),
            layout.stats_viewport.right()
        );
    }

    #[test]
    fn one_ruler_occupies_the_rightmost_sidebar_slot() {
        for (show_amplitude, show_db) in [(true, false), (false, true)] {
            let layout = TrackLayout::new(
                rect(500.0, 100.0),
                250.0,
                show_amplitude,
                show_db,
                Lanes::Waveform,
                Lanes::DEFAULT_SPLIT,
            );
            let ruler = layout.amplitude_ruler.or(layout.db_ruler).unwrap();

            assert_eq!(ruler.width(), RULER_SLOT_WIDTH);
            assert_eq!(ruler.right(), layout.columns.sidebar.right());
            let overview = layout.value_overview.unwrap();
            assert_eq!(overview.width(), VALUE_OVERVIEW_WIDTH);
            assert_eq!(overview.right(), ruler.left());
            assert_eq!(layout.stats_viewport.right(), overview.left());
            assert_eq!(layout.y_zoom_controls.unwrap().x_range(), ruler.x_range());
            assert_eq!(layout.amplitude_ruler.is_some(), show_amplitude);
            assert_eq!(layout.db_ruler.is_some(), show_db);
        }
    }

    #[test]
    fn no_rulers_gives_the_stats_viewport_the_full_sidebar_body() {
        let layout = TrackLayout::new(
            rect(500.0, 100.0),
            250.0,
            false,
            false,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.stats_viewport.left(), layout.columns.sidebar.left());
        assert_eq!(
            layout.stats_viewport.right(),
            layout.columns.sidebar.right()
        );
        assert_eq!(layout.sidebar_header_controls.width(), 250.0);
        assert!(layout.y_zoom_controls.is_none());
        assert!(layout.value_overview.is_none());
    }

    #[test]
    fn compact_track_keeps_all_vertical_geometry_inside_track() {
        let track = rect(500.0, 25.0);
        let layout = TrackLayout::new(
            track,
            250.0,
            true,
            false,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        for component in [
            layout.sidebar_header_controls,
            layout.y_zoom_controls.unwrap(),
            layout.stats_viewport,
            layout.amplitude_ruler.unwrap(),
            layout.waveform_header,
            layout.content_body,
            layout.resize_handle,
        ] {
            assert!(track.contains_rect(component));
        }
        assert_eq!(layout.waveform_header.height(), HEADER_HEIGHT);
        assert_eq!(layout.content_body.height(), 25.0 - HEADER_HEIGHT);
        // This body is entirely occupied by the track-height handle.
        assert!(layout.value_overview.is_none());
    }

    #[test]
    fn compact_body_heights_are_preserved_exactly() {
        for body_height in [10.0, 25.0] {
            let track = rect(500.0, HEADER_HEIGHT + body_height);
            let layout = TrackLayout::new(
                track,
                250.0,
                true,
                true,
                Lanes::Waveform,
                Lanes::DEFAULT_SPLIT,
            );

            assert_eq!(layout.waveform_header.height(), HEADER_HEIGHT);
            assert_eq!(layout.content_body.height(), body_height);
            assert_eq!(
                layout.offset_controls.height() + layout.stats_viewport.height(),
                body_height
            );
            assert_eq!(layout.amplitude_ruler.unwrap().height(), body_height);
            assert_eq!(layout.db_ruler.unwrap().height(), body_height);
            assert_eq!(
                layout.value_overview.unwrap().bottom(),
                layout.resize_handle.top()
            );
        }
    }

    #[test]
    fn header_and_body_regions_share_boundaries_without_gaps() {
        let layout = TrackLayout::new(
            rect(500.0, 100.0),
            250.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );
        let body_top = layout.track.top() + HEADER_HEIGHT;

        assert_eq!(layout.sidebar_header_controls.top(), layout.track.top());
        assert_eq!(layout.sidebar_header_controls.bottom(), body_top);
        assert_eq!(layout.y_zoom_controls.unwrap().bottom(), body_top);
        assert_eq!(layout.offset_controls.top(), body_top);
        assert_eq!(layout.offset_controls.height(), HEADER_HEIGHT);
        assert_eq!(layout.stats_viewport.top(), layout.offset_controls.bottom());
        assert_eq!(
            layout.offset_controls.right(),
            layout.stats_viewport.right()
        );
        assert_eq!(layout.amplitude_ruler.unwrap().top(), body_top);
        assert_eq!(layout.db_ruler.unwrap().top(), body_top);
        assert_eq!(layout.waveform_header.bottom(), body_top);
        assert_eq!(layout.content_body.top(), body_top);
        assert_eq!(layout.content_body.bottom(), layout.track.bottom());
    }

    #[test]
    fn narrow_sidebar_clamps_ruler_slots_without_negative_rectangles() {
        let layout = TrackLayout::new(
            rect(100.0, 50.0),
            50.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.amplitude_ruler.unwrap().width(), 50.0);
        assert!(layout.db_ruler.is_none());
        assert_eq!(layout.stats_viewport.width(), 0.0);
        assert_eq!(layout.y_zoom_controls.unwrap().width(), 50.0);
        assert_eq!(layout.sidebar_header_controls.width(), 0.0);
    }

    #[test]
    fn header_consumes_a_track_shorter_than_header_height_without_overflow() {
        let track = rect(100.0, 10.0);
        let layout = TrackLayout::new(
            track,
            50.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.waveform_header.height(), 10.0);
        assert_eq!(layout.content_body.height(), 0.0);
        assert_eq!(layout.stats_viewport.height(), 0.0);
        assert!(layout.amplitude_ruler.is_none());
        assert!(layout.db_ruler.is_none());
        assert!(track.contains_rect(layout.resize_handle));
    }

    #[test]
    fn narrow_window_can_collapse_waveform_content_to_zero_width() {
        let track = rect(120.0, 60.0);
        let layout = TrackLayout::new(
            track,
            250.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.columns.sidebar.width(), track.width());
        assert_eq!(layout.columns.content.width(), 0.0);
        assert_eq!(layout.waveform_header.width(), 0.0);
        assert_eq!(layout.content_body.width(), 0.0);
        assert_eq!(layout.amplitude_ruler.unwrap().width(), RULER_SLOT_WIDTH);
        assert_eq!(layout.db_ruler.unwrap().width(), 40.0);
        assert_eq!(layout.stats_viewport.width(), 0.0);
    }

    #[test]
    fn all_derived_regions_are_contained_by_the_track() {
        for (show_amplitude, show_db) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let track = rect(500.0, HEADER_HEIGHT + 10.0);
            let layout = TrackLayout::new(
                track,
                250.0,
                show_amplitude,
                show_db,
                Lanes::Waveform,
                Lanes::DEFAULT_SPLIT,
            );
            let mut regions = vec![
                layout.columns.sidebar,
                layout.columns.content,
                layout.sidebar_header_controls,
                layout.stats_viewport,
                layout.waveform_header,
                layout.content_body,
                layout.resize_handle,
            ];
            regions.extend(layout.y_zoom_controls);
            regions.extend(layout.value_overview);
            regions.extend(layout.db_ruler);
            regions.extend(layout.amplitude_ruler);

            assert!(
                regions
                    .into_iter()
                    .all(|region| track.contains_rect(region))
            );
        }
    }

    #[test]
    fn top_row_and_track_columns_align_for_the_same_sidebar_width() {
        let top_row =
            egui::Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(500.0, HEADER_HEIGHT));
        let track = rect(500.0, 100.0);
        let sidebar_width = 250.0;

        let top_columns = TrackColumns::new(top_row, sidebar_width);
        let track_layout = TrackLayout::new(
            track,
            sidebar_width,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(
            top_columns.sidebar.left(),
            track_layout.columns.sidebar.left()
        );
        assert_eq!(
            top_columns.sidebar.right(),
            track_layout.columns.sidebar.right()
        );
        assert_eq!(
            top_columns.content.left(),
            track_layout.columns.content.left()
        );
        assert_eq!(
            top_columns.content.right(),
            track_layout.columns.content.right()
        );
    }

    #[test]
    fn negative_sidebar_width_collapses_sidebar_and_leaves_content_available() {
        let layout = TrackLayout::new(
            rect(100.0, 50.0),
            -20.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.columns.sidebar.width(), 0.0);
        assert_eq!(layout.columns.content.width(), 100.0);
        assert_eq!(layout.stats_viewport.width(), 0.0);
        assert!(layout.amplitude_ruler.is_none());
        assert!(layout.db_ruler.is_none());
    }

    #[test]
    fn inverted_input_rect_is_collapsed_before_deriving_regions() {
        let inverted = egui::Rect::from_min_max(egui::pos2(20.0, 30.0), egui::pos2(10.0, 15.0));
        let layout = TrackLayout::new(
            inverted,
            10.0,
            true,
            true,
            Lanes::Waveform,
            Lanes::DEFAULT_SPLIT,
        );

        assert_eq!(layout.track.width(), 0.0);
        assert_eq!(layout.track.height(), 0.0);
        assert_eq!(layout.waveform_header.size(), egui::Vec2::ZERO);
        assert_eq!(layout.content_body.size(), egui::Vec2::ZERO);
        assert_eq!(layout.resize_handle.size(), egui::Vec2::ZERO);
    }

    #[test]
    fn nan_sidebar_width_is_treated_as_zero() {
        let columns = TrackColumns::new(rect(100.0, 50.0), f32::NAN);

        assert_eq!(columns.sidebar.width(), 0.0);
        assert_eq!(columns.content.width(), 100.0);
    }

    #[test]
    fn both_lanes_split_the_body_with_the_waveform_on_top() {
        let track = rect(500.0, HEADER_HEIGHT + 100.0);
        let layout = TrackLayout::new(track, 250.0, true, true, Lanes::Both, 0.3);
        let waveform = layout.waveform_canvas.unwrap();
        let spectrogram = layout.spectrogram_canvas.unwrap();

        assert_eq!(waveform.top(), layout.content_body.top());
        assert_eq!(waveform.height(), 30.0);
        assert_eq!(spectrogram.top(), waveform.bottom());
        assert_eq!(spectrogram.bottom(), layout.content_body.bottom());
        assert_eq!(waveform.x_range(), layout.content_body.x_range());
        let divider = layout.lane_divider.unwrap();
        assert_eq!(divider.center().y, waveform.bottom());
        assert_eq!(divider.height(), LANE_DIVIDER_HEIGHT);

        // The value rulers and overview stay beside the waveform lane, the stats take the body.
        assert_eq!(
            layout.amplitude_ruler.unwrap().y_range(),
            waveform.y_range()
        );
        assert_eq!(layout.db_ruler.unwrap().y_range(), waveform.y_range());
        assert!(layout.value_overview.unwrap().bottom() <= divider.top());
        assert_eq!(layout.stats_viewport.bottom(), track.bottom());
        assert!(layout.y_zoom_controls.is_some());

        // The Hz ruler takes the amplitude ruler's column, the color bar the overview's.
        let frequency_ruler = layout.frequency_ruler.unwrap();
        assert_eq!(frequency_ruler.y_range(), spectrogram.y_range());
        assert_eq!(
            frequency_ruler.x_range(),
            layout.amplitude_ruler.unwrap().x_range()
        );
        let color_bar = layout.color_bar.unwrap();
        assert_eq!(color_bar.top(), spectrogram.top());
        assert!(color_bar.bottom() < track.bottom());
        assert_eq!(
            color_bar.x_range(),
            layout.value_overview.unwrap().x_range()
        );
    }

    #[test]
    fn spectrogram_only_drops_the_value_rulers_but_keeps_their_room() {
        let track = rect(500.0, 100.0);
        let waveform = TrackLayout::new(track, 250.0, true, true, Lanes::Waveform, 0.5);
        let layout = TrackLayout::new(track, 250.0, true, true, Lanes::Spectrogram, 0.5);

        assert!(layout.waveform_canvas.is_none());
        assert_eq!(layout.spectrogram_canvas, Some(layout.content_body));
        assert!(layout.lane_divider.is_none());
        assert!(layout.amplitude_ruler.is_none());
        assert!(layout.db_ruler.is_none());
        assert!(layout.value_overview.is_none());
        assert!(layout.y_zoom_controls.is_none());
        assert_eq!(layout.stats_viewport, waveform.stats_viewport);
        assert_eq!(
            layout.frequency_ruler.unwrap().y_range(),
            layout.content_body.y_range()
        );
        assert!(layout.color_bar.is_some());
        assert!(waveform.frequency_ruler.is_none() && waveform.color_bar.is_none());
    }

    #[test]
    fn split_is_clamped_in_the_layout() {
        let track = rect(500.0, HEADER_HEIGHT + 100.0);
        let layout = TrackLayout::new(track, 250.0, true, true, Lanes::Both, 1.0);
        assert_eq!(
            layout.spectrogram_canvas.unwrap().height(),
            100.0 * Lanes::MIN_SPLIT
        );
    }
}
