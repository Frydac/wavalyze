// Store all app config in one place
use crate::model::{
    ruler::{ValueDisplayScale, timeline::TimelineRulerKind},
    shortcuts::ShortcutConfig,
};
use egui::{Color32, Visuals};

#[cfg(not(target_arch = "wasm32"))]
use tracing::{error, info, trace, warn};

pub const APP_NAME: &str = "wavalyze";

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Config {
    pub tracks_width_info: f32,
    /// Show the per-track amplitude ruler (right-most slot in the track side panel).
    #[serde(default = "default_true")]
    pub show_amplitude_ruler: bool,
    /// Show the per-track decibel ruler. When also showing the amplitude ruler, the side panel
    /// widens by one ruler slot.
    #[serde(default)]
    pub show_db_ruler: bool,
    /// Round zoomed-out min/max waveform columns to pixel centers. This can look crisper at some
    /// zoom levels, but raw positions behave better on fractional display scaling.
    #[serde(default)]
    pub round_minmax_waveform_to_pixel_center: bool,
    /// Draw file-backed waveforms using their file accent instead of the theme color.
    #[serde(default)]
    pub use_file_colors_for_waveforms: bool,
    /// Show the hovered sample's value in value rulers below this samples-per-pixel level.
    /// Higher values make the readout appear earlier while zooming in; zero disables it.
    pub sample_value_ruler_max_samples_per_pixel: f32,
    pub value_display_scale: ValueDisplayScale,
    /// Level of wavalyze's log messages (terminal and the Log panel).
    pub log_level: crate::log::LogLevel,
    pub blocks: BlockConfig,
    pub timeline_rulers: TimelineRulerConfig,
    /// Scroll-wheel pan/zoom sensitivity and direction, per axis.
    pub navigation: NavigationConfig,
    pub shortcuts: ShortcutConfig,
    pub selection: SelectionConfig,
    pub track: TrackConfig,
    pub view: ViewConfig,
    pub colors: ColorPaletteSet,
    pub playback: crate::playback::PlaybackConfig,
    pub opening: OpeningConfig,
    /// Spectrogram lanes: FFT size, window, dB range, frequency scale.
    pub spectrogram: crate::audio::spectrogram::Settings,
    /// The Spectrum window: how its curves are computed.
    pub spectrum: crate::audio::spectrum::Settings,
}

/// What opening files does.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct OpeningConfig {
    /// With the files already open (any way of opening; the command line can override it).
    pub mode: OpenMode,
    /// Files from the command line open in the running instance, if any (`--reuse` / `--new`
    /// override it).
    pub reuse_instance: bool,
    /// Play files from the command line once loaded, when they form one group.
    pub play_command_line: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum OpenMode {
    /// Add them to the open files.
    #[default]
    Add,
    /// Close the open files first.
    Replace,
}

fn default_true() -> bool {
    true
}

/// Width of a single value/dB ruler column inside a track's side panel.
pub const RULER_SLOT_WIDTH: f32 = 80.0;

/// Width of the shared vertical value overview beside a track's rulers.
pub const VALUE_OVERVIEW_WIDTH: f32 = 14.0;

/// Minimum width for non-ruler controls in the per-track side panel.
pub const TRACK_SIDE_CONTROLS_MIN_WIDTH: f32 = 170.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
pub enum StartEditMode {
    #[default]
    KeepEnd,
    KeepLength,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SelectionConfig {
    pub start_edit_mode: StartEditMode,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct BlockConfig {
    /// Block size assigned to a new app session.
    pub default_size: u64,
    /// Show block coordinates and enable block-related features.
    pub enabled: bool,
    pub show_grid: bool,
    /// Minimum spacing between block gridlines in logical pixels.
    pub grid_min_spacing_px: f32,
    pub snap_selection: bool,
}

/// Visibility and preferred order of the horizontal rulers, including hidden rows.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct TimelineRulerConfig {
    pub samples: bool,
    pub blocks: bool,
    pub time: bool,
    pub order: Vec<TimelineRulerKind>,
}

impl Default for TimelineRulerConfig {
    fn default() -> Self {
        // The time ruler only; the sample and block rulers are a click away.
        Self {
            samples: false,
            blocks: false,
            time: true,
            order: TimelineRulerKind::ALL.to_vec(),
        }
    }
}

#[cfg(test)]
impl TimelineRulerConfig {
    /// Every ruler shown, for tests of more than one row.
    pub fn all_visible() -> Self {
        Self {
            samples: true,
            blocks: true,
            time: true,
            ..Self::default()
        }
    }
}

impl Default for BlockConfig {
    fn default() -> Self {
        Self {
            default_size: 1024,
            enabled: true,
            show_grid: false,
            grid_min_spacing_px: 25.0,
            snap_selection: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct TrackConfig {
    pub min_height: f32,
    /// Whether a new app session starts with visible tracks sharing the viewport height equally.
    #[serde(default = "default_true")]
    pub equal_height_layout_by_default: bool,
}

/// Scroll-wheel navigation sensitivity and direction for the waveform, per axis.
///
/// Each axis has a `*_factor` (multiplier applied to the scroll delta) and an `invert_*`
/// boolean (flips the scroll direction). These apply to scroll-wheel pan/zoom only; mouse-drag
/// panning stays direct 1:1 manipulation. Use the `*_mult()` helpers to get the signed
/// multiplier (factor, negated when inverted).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct NavigationConfig {
    /// Pan left/right in time.
    pub pan_x_factor: f32,
    /// Pan up/down in sample value.
    pub pan_y_factor: f32,
    /// Zoom in/out in time.
    pub zoom_x_factor: f32,
    /// Zoom in/out in sample value.
    pub zoom_y_factor: f32,
    /// Height in pixels around sample value zero where ruler zoom anchors to zero. Zero disables it.
    pub zoom_y_zero_deadzone_height: f32,
    pub invert_pan_x: bool,
    pub invert_pan_y: bool,
    pub invert_zoom_x: bool,
    pub invert_zoom_y: bool,
}

impl Default for NavigationConfig {
    fn default() -> Self {
        Self {
            // Pan factors default to 1.0 (raw scroll delta, unchanged from previous behaviour).
            pan_x_factor: 1.0,
            pan_y_factor: 1.0,
            // Zoom factors default to 4.0 (the previous `zoom_x_scroll_factor` default).
            zoom_x_factor: 4.0,
            zoom_y_factor: 4.0,
            zoom_y_zero_deadzone_height: 16.0,
            invert_pan_x: false,
            invert_pan_y: false,
            invert_zoom_x: false,
            invert_zoom_y: false,
        }
    }
}

impl NavigationConfig {
    fn signed(factor: f32, invert: bool) -> f32 {
        if invert { -factor } else { factor }
    }

    pub fn pan_x_mult(&self) -> f32 {
        Self::signed(self.pan_x_factor, self.invert_pan_x)
    }
    pub fn pan_y_mult(&self) -> f32 {
        Self::signed(self.pan_y_factor, self.invert_pan_y)
    }
    pub fn zoom_x_mult(&self) -> f32 {
        Self::signed(self.zoom_x_factor, self.invert_zoom_x)
    }
    pub fn zoom_y_mult(&self) -> f32 {
        Self::signed(self.zoom_y_factor, self.invert_zoom_y)
    }
}

/// Visibility and layout settings for the main view panels.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ViewConfig {
    /// Show the right side panel (settings, FPS, jobs, ruler/hover/selection info).
    pub show_right_panel: bool,
}

impl Default for ViewConfig {
    fn default() -> Self {
        Self {
            show_right_panel: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ColorPaletteSet {
    pub dark: ThemeColors,
    pub light: ThemeColors,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ThemeColors {
    pub accent: Color32,
    pub waveform: Color32,
    pub waveform_hovered_sample: Color32,
    #[serde(alias = "selection_fill")]
    pub waveform_selection_fill: Color32,
}

impl Default for SelectionConfig {
    fn default() -> Self {
        Self {
            start_edit_mode: StartEditMode::KeepEnd,
        }
    }
}

impl Default for TrackConfig {
    fn default() -> Self {
        Self {
            min_height: 10.0,
            equal_height_layout_by_default: true,
        }
    }
}

impl Default for ColorPaletteSet {
    fn default() -> Self {
        Self {
            dark: ThemeColors::dark_default(),
            light: ThemeColors::light_default(),
        }
    }
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self::dark_default()
    }
}

impl ThemeColors {
    pub fn dark_default() -> Self {
        Self {
            accent: Color32::LIGHT_GRAY,
            waveform: Color32::LIGHT_RED,
            waveform_hovered_sample: Color32::WHITE,
            waveform_selection_fill: Color32::from_rgba_unmultiplied(211, 211, 211, 15),
        }
    }

    pub fn light_default() -> Self {
        Self {
            accent: Color32::from_rgb(0, 102, 204),
            waveform: Color32::from_rgb(196, 64, 64),
            waveform_hovered_sample: Color32::from_rgb(32, 32, 32),
            waveform_selection_fill: Color32::from_rgba_unmultiplied(0, 102, 204, 28),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            navigation: NavigationConfig::default(),
            tracks_width_info: 250.0,
            blocks: BlockConfig::default(),
            timeline_rulers: TimelineRulerConfig::default(),
            show_amplitude_ruler: true,
            show_db_ruler: false,
            round_minmax_waveform_to_pixel_center: true,
            use_file_colors_for_waveforms: false,
            sample_value_ruler_max_samples_per_pixel: 1.0,
            value_display_scale: ValueDisplayScale::default(),
            log_level: crate::log::LogLevel::default(),
            shortcuts: ShortcutConfig::default(),
            selection: SelectionConfig::default(),
            track: TrackConfig::default(),
            view: ViewConfig::default(),
            colors: ColorPaletteSet::default(),
            playback: crate::playback::PlaybackConfig::default(),
            opening: OpeningConfig::default(),
            spectrogram: crate::audio::spectrogram::Settings::default(),
            spectrum: crate::audio::spectrum::Settings::default(),
        }
    }
}

impl Config {
    pub fn timeline_ruler_visible(&self, kind: TimelineRulerKind) -> bool {
        match kind {
            TimelineRulerKind::Samples => self.timeline_rulers.samples,
            TimelineRulerKind::Blocks => self.timeline_rulers.blocks && self.blocks.enabled,
            TimelineRulerKind::Time => self.timeline_rulers.time,
        }
    }

    pub fn set_timeline_ruler_visible(&mut self, kind: TimelineRulerKind, visible: bool) {
        match kind {
            TimelineRulerKind::Samples => self.timeline_rulers.samples = visible,
            TimelineRulerKind::Blocks => {
                self.timeline_rulers.blocks = visible;
                if visible {
                    self.blocks.enabled = true;
                }
            }
            TimelineRulerKind::Time => self.timeline_rulers.time = visible,
        }
    }

    pub fn set_blocks_enabled(&mut self, enabled: bool) {
        self.blocks.enabled = enabled;
        if !enabled {
            self.timeline_rulers.blocks = false;
        }
    }

    pub fn visible_timeline_rulers(&self) -> impl Iterator<Item = TimelineRulerKind> + '_ {
        self.timeline_ruler_order()
            .into_iter()
            .filter(|&kind| self.timeline_ruler_visible(kind))
    }

    /// Always return every ruler exactly once, including for partial or duplicated saved orders.
    pub fn timeline_ruler_order(&self) -> [TimelineRulerKind; 3] {
        let mut order = TimelineRulerKind::ALL;
        order.sort_by_key(|kind| {
            self.timeline_rulers
                .order
                .iter()
                .position(|entry| entry == kind)
                .unwrap_or(usize::MAX)
        });
        order
    }

    pub fn reorder_timeline_ruler(
        &mut self,
        dragged: TimelineRulerKind,
        target: TimelineRulerKind,
        after: bool,
    ) -> bool {
        if dragged == target {
            return false;
        }
        let original = self.timeline_ruler_order().to_vec();
        let mut order = original.clone();
        order.retain(|&kind| kind != dragged);
        let target_index = order.iter().position(|&kind| kind == target).unwrap();
        order.insert(target_index + usize::from(after), dragged);
        if order == original {
            return false;
        }
        self.timeline_rulers.order = order;
        true
    }

    pub fn reset_to_default(&mut self) {
        *self = Self::default();
    }

    pub fn reset_shortcuts_to_default(&mut self) {
        self.shortcuts = ShortcutConfig::default();
    }

    pub fn active_theme_colors(&self, visuals: &Visuals) -> &ThemeColors {
        if visuals.dark_mode {
            &self.colors.dark
        } else {
            &self.colors.light
        }
    }

    /// Extra horizontal pixels the side panel needs to fit the enabled rulers. The base
    /// `tracks_width_info` already reserves space for one ruler, so each *additional* enabled
    /// ruler past the first costs another slot.
    pub fn ruler_stack_extra_width(&self) -> f32 {
        let count = self.show_amplitude_ruler as u32 + self.show_db_ruler as u32;
        RULER_SLOT_WIDTH * count.saturating_sub(1) as f32
    }

    /// Total width the per-track side panel should claim, given the enabled rulers.
    pub fn effective_tracks_width_info(&self) -> f32 {
        let ruler_count = self.show_amplitude_ruler as u32 + self.show_db_ruler as u32;
        let overview_width = if ruler_count > 0 {
            VALUE_OVERVIEW_WIDTH
        } else {
            0.0
        };
        let min_width =
            TRACK_SIDE_CONTROLS_MIN_WIDTH + RULER_SLOT_WIDTH * ruler_count as f32 + overview_width;
        (self.tracks_width_info + self.ruler_stack_extra_width() + overview_width).max(min_width)
    }

    /// Keep at least one per-track ruler: the rightmost one holds the Y zoom buttons.
    pub fn keep_a_ruler(&mut self) {
        if !self.show_amplitude_ruler && !self.show_db_ruler {
            self.show_amplitude_ruler = true;
        }
    }

    /// Load config from file or use default
    /// Creates the config file if it doesn't exist.
    pub fn load_from_storage_or_default() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let mut user_config: Self = Self::load_file().unwrap_or_else(|e| {
            warn!(error = %e, "Failed to load config, using defaults");
            Default::default()
        });
        #[cfg(target_arch = "wasm32")]
        let mut user_config = Self::default();

        user_config.shortcuts.normalize();
        user_config.keep_a_ruler();

        #[cfg(not(target_arch = "wasm32"))]
        info!(
            "Config loaded from {}: {user_config:#?}",
            confy::get_configuration_file_path("wavalyze", None)
                .as_ref()
                .map(|p| format!("{p:?}"))
                .unwrap_or("<failed to get path>".into())
        );

        user_config
    }

    /// Read the config file with `toml` 0.8. `confy` only gives the path: its own `toml` 0.5
    /// cannot write a table followed by plain values (e.g. `sample_rate = { Fixed = 48000 }`),
    /// which failed every save after a fixed output rate was chosen.
    #[cfg(not(target_arch = "wasm32"))]
    fn load_file() -> anyhow::Result<Self> {
        let path = confy::get_configuration_file_path(APP_NAME, None)?;
        if !path.exists() {
            let config = Self::default();
            config.write_file()?;
            return Ok(config);
        }
        let text = std::fs::read_to_string(&path)?;
        Ok(toml::from_str(&text)?)
    }

    /// Write the config file through a temporary file and a rename, so a crash cannot leave
    /// half a file.
    #[cfg(not(target_arch = "wasm32"))]
    fn write_file(&self) -> anyhow::Result<()> {
        let path = confy::get_configuration_file_path(APP_NAME, None)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn save_to_storage(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(e) = self.write_file() {
            error!(error = %e, "Failed to save config");
        } else {
            // Using trace here as it gets saved often and prints a lot of info
            trace!(
                "Config saved to {}: {self:#?}",
                confy::get_configuration_file_path("wavalyze", None)
                    .as_ref()
                    .map(|p| format!("{p:?}"))
                    .unwrap_or("<failed to get path>".into())
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BlockConfig;
    use super::{ColorPaletteSet, Config, ThemeColors};
    use crate::model::{ruler::ValueDisplayScale, shortcuts::ShortcutAction};
    use egui::Color32;

    #[test]
    fn waveform_file_colors_default_off_and_persist_when_enabled() {
        assert!(!Config::default().use_file_colors_for_waveforms);
        let mut config: Config = toml::from_str("[track]\nmin_height = 25.0\n").unwrap();
        assert!(!config.use_file_colors_for_waveforms);
        config.use_file_colors_for_waveforms = true;
        let restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert!(restored.use_file_colors_for_waveforms);
    }

    #[test]
    fn default_config_has_shortcuts() {
        let config = Config::default();

        assert_eq!(config.shortcuts.bindings.len(), ShortcutAction::ALL.len());
    }

    #[test]
    fn equal_height_layout_is_enabled_by_default() {
        assert!(Config::default().track.equal_height_layout_by_default);
    }

    #[test]
    fn timeline_order_persists_through_visibility_storage_and_reset() {
        use crate::model::ruler::timeline::TimelineRulerKind::{Blocks, Samples, Time};
        let mut config = Config {
            timeline_rulers: super::TimelineRulerConfig::all_visible(),
            ..Config::default()
        };
        assert!(config.reorder_timeline_ruler(Time, Samples, false));
        assert_eq!(config.timeline_ruler_order(), [Time, Samples, Blocks]);
        assert!(!config.reorder_timeline_ruler(Time, Time, true));
        assert!(!config.reorder_timeline_ruler(Time, Samples, false));
        config.set_timeline_ruler_visible(Samples, false);
        assert_eq!(
            config.visible_timeline_rulers().collect::<Vec<_>>(),
            [Time, Blocks]
        );
        let mut restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(config, restored);
        restored.set_timeline_ruler_visible(Samples, true);
        assert_eq!(
            restored.visible_timeline_rulers().collect::<Vec<_>>(),
            [Time, Samples, Blocks]
        );
        restored.reset_to_default();
        assert_eq!(restored.timeline_ruler_order(), [Samples, Blocks, Time]);
    }

    #[test]
    fn timeline_order_defaults_and_repairs_partial_or_duplicate_preferences() {
        use crate::model::ruler::timeline::TimelineRulerKind::{Blocks, Samples, Time};
        let old: Config = toml::from_str("[timeline_rulers]\nsamples = false\n").unwrap();
        assert_eq!(old.timeline_ruler_order(), [Samples, Blocks, Time]);
        let mut config = Config::default();
        config.timeline_rulers.order = vec![Time, Time];
        assert_eq!(config.timeline_ruler_order(), [Time, Samples, Blocks]);
        assert!(config.reorder_timeline_ruler(Time, Blocks, true));
        assert_eq!(config.timeline_ruler_order(), [Samples, Blocks, Time]);
    }

    #[test]
    fn timeline_visibility_and_block_feature_transitions() {
        use crate::model::ruler::timeline::TimelineRulerKind as Kind;
        // By default only the time ruler shows.
        assert_eq!(
            Config::default()
                .visible_timeline_rulers()
                .collect::<Vec<_>>(),
            [Kind::Time]
        );
        let mut config = Config {
            timeline_rulers: super::TimelineRulerConfig::all_visible(),
            ..Config::default()
        };
        assert_eq!(
            config.visible_timeline_rulers().collect::<Vec<_>>(),
            Kind::ALL
        );
        config.set_timeline_ruler_visible(Kind::Blocks, false);
        assert!(config.blocks.enabled);
        assert!(!config.timeline_ruler_visible(Kind::Blocks));
        config.set_blocks_enabled(false);
        config.set_timeline_ruler_visible(Kind::Blocks, true);
        assert!(config.blocks.enabled);
        assert!(config.timeline_ruler_visible(Kind::Blocks));
        config.set_blocks_enabled(false);
        assert!(!config.timeline_rulers.blocks);
        config.set_blocks_enabled(true);
        assert!(!config.timeline_ruler_visible(Kind::Blocks));
        assert!(config.timeline_ruler_visible(Kind::Samples));
        assert!(config.timeline_ruler_visible(Kind::Time));
    }

    #[test]
    fn all_timeline_visibility_combinations_survive_storage_and_reset() {
        use crate::model::ruler::timeline::TimelineRulerKind as Kind;
        for mask in 0_u32..8 {
            let mut config = Config::default();
            for (bit, kind) in Kind::ALL.into_iter().enumerate() {
                config.set_timeline_ruler_visible(kind, mask & (1 << bit) != 0);
            }
            let mut restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(restored, config);
            assert_eq!(
                restored.visible_timeline_rulers().count(),
                mask.count_ones() as usize
            );
            restored.reset_to_default();
            assert_eq!(
                restored.visible_timeline_rulers().collect::<Vec<_>>(),
                [Kind::Time]
            );
        }
        // A config without ruler settings gets the default: the time ruler only.
        let old: Config = toml::from_str("[blocks]\nenabled = false\n").unwrap();
        assert!(!old.timeline_ruler_visible(Kind::Blocks));
        assert!(!old.timeline_ruler_visible(Kind::Samples));
        assert!(old.timeline_ruler_visible(Kind::Time));
    }

    #[test]
    fn default_block_size_is_1024() {
        assert_eq!(Config::default().blocks.default_size, 1024);
        assert!(Config::default().blocks.enabled);
    }

    #[test]
    fn old_config_without_default_block_size_uses_default() {
        let config: Config =
            toml::from_str("show_hover_info = true\ntracks_width_info = 120.0\n").unwrap();

        assert_eq!(config.blocks.default_size, 1024);
        assert!(config.blocks.enabled);
    }

    #[test]
    fn block_grid_defaults_and_preferences_survive_config_loading() {
        let old: Config = toml::from_str("[blocks]\nenabled = true\n").unwrap();
        assert!(!old.blocks.show_grid);
        assert_eq!(old.blocks.grid_min_spacing_px, 25.0);
        let config = Config {
            blocks: BlockConfig {
                enabled: false,
                show_grid: true,
                grid_min_spacing_px: 50.0,
                ..BlockConfig::default()
            },
            ..Config::default()
        };
        let restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert!(restored.blocks.show_grid);
        assert!(!restored.blocks.enabled);
        assert_eq!(restored.blocks.grid_min_spacing_px, 50.0);
    }

    #[test]
    fn block_visibility_is_persisted() {
        let config = Config {
            blocks: BlockConfig {
                enabled: true,
                ..BlockConfig::default()
            },
            ..Config::default()
        };
        let saved = toml::to_string(&config).unwrap();
        let restored: Config = toml::from_str(&saved).unwrap();
        assert!(restored.blocks.enabled);
    }

    #[test]
    fn block_snapping_defaults_off_and_is_persisted() {
        let mut config: Config =
            toml::from_str("[selection]\nstart_edit_mode = 'KeepEnd'\n").unwrap();
        assert!(!config.blocks.snap_selection);
        assert!(!Config::default().blocks.snap_selection);
        config.blocks.snap_selection = true;
        let restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert!(restored.blocks.snap_selection);
        assert!(restored.blocks.enabled);
    }

    #[test]
    fn old_track_config_without_equal_height_default_enables_it() {
        let config: Config = toml::from_str("[track]\nmin_height = 25.0\n").unwrap();

        assert!(config.track.equal_height_layout_by_default);
    }

    #[test]
    fn old_config_without_navigation_uses_defaults() {
        let config: Config =
            toml::from_str("show_hover_info = true\ntracks_width_info = 120.0\n").unwrap();

        assert_eq!(config.navigation, super::NavigationConfig::default());
        assert_eq!(config.navigation.zoom_y_zero_deadzone_height, 16.0);
    }

    #[test]
    fn default_config_serializes_to_toml() {
        // TOML requires scalar fields before tables; a misplaced struct field breaks `confy`
        // saving. Guard the round-trip so field reordering can't regress config persistence.
        let toml = toml::to_string(&Config::default()).expect("serialize default config");
        let parsed: Config = toml::from_str(&toml).expect("parse serialized config");
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn navigation_invert_negates_multiplier() {
        let nav = super::NavigationConfig {
            zoom_x_factor: 4.0,
            invert_zoom_x: true,
            pan_y_factor: 2.0,
            ..super::NavigationConfig::default()
        };

        assert_eq!(nav.zoom_x_mult(), -4.0);
        assert_eq!(nav.pan_y_mult(), 2.0);
    }

    #[test]
    fn old_config_without_shortcuts_uses_defaults() {
        let config: Config = toml::from_str(
            "zoom_x_scroll_factor = 2.0\nshow_hover_info = true\ntracks_width_info = 120.0\n",
        )
        .unwrap();

        assert_eq!(config.value_display_scale, ValueDisplayScale::default());
        assert_eq!(config.shortcuts.bindings.len(), ShortcutAction::ALL.len());
        assert_eq!(config.colors, ColorPaletteSet::default());
    }

    #[test]
    fn old_config_without_colors_uses_defaults() {
        let config: Config = toml::from_str(
            "zoom_x_scroll_factor = 2.0\nshow_hover_info = true\ntracks_width_info = 120.0\n",
        )
        .unwrap();

        assert_eq!(config.colors, ColorPaletteSet::default());
    }

    #[test]
    fn partial_color_config_falls_back_missing_fields() {
        let dark_colors = toml::Value::try_from(ThemeColors {
            accent: Color32::from_rgb(1, 2, 3),
            ..ThemeColors::dark_default()
        })
        .unwrap();
        let light_colors = toml::Value::try_from(ThemeColors::light_default()).unwrap();
        let dark_table = dark_colors.as_table().unwrap();
        let light_table = light_colors.as_table().unwrap();
        let mut config_table = toml::map::Map::new();
        config_table.insert(
            String::from("zoom_x_scroll_factor"),
            toml::Value::Float(2.0),
        );
        config_table.insert(String::from("show_hover_info"), toml::Value::Boolean(true));
        config_table.insert(String::from("tracks_width_info"), toml::Value::Float(120.0));
        let mut dark_partial = toml::map::Map::new();
        dark_partial.insert(
            String::from("accent"),
            dark_table.get("accent").cloned().unwrap(),
        );
        let mut colors_table = toml::map::Map::new();
        colors_table.insert(String::from("dark"), toml::Value::Table(dark_partial));
        colors_table.insert(
            String::from("light"),
            toml::Value::Table(light_table.clone()),
        );
        config_table.insert(String::from("colors"), toml::Value::Table(colors_table));

        let config: Config = toml::Value::Table(config_table).try_into().unwrap();

        assert_eq!(config.colors.dark.accent, Color32::from_rgb(1, 2, 3));
        assert_eq!(
            config.colors.dark.waveform,
            ThemeColors::dark_default().waveform
        );
        assert_eq!(config.colors.light, ThemeColors::light_default());
    }

    #[test]
    fn old_selection_fill_name_is_still_accepted() {
        let config: Config = toml::from_str(
            r#"
zoom_x_scroll_factor = 2.0
show_hover_info = true
tracks_width_info = 120.0

[colors.dark]
selection_fill = [1, 2, 3, 4]
"#,
        )
        .unwrap();

        assert_eq!(
            config.colors.dark.waveform_selection_fill,
            Color32::from_rgba_premultiplied(1, 2, 3, 4)
        );
    }

    #[test]
    fn default_config_has_distinct_dark_and_light_palettes() {
        let config = Config::default();

        assert_ne!(config.colors.dark, config.colors.light);
    }

    #[test]
    fn old_config_without_ruler_flags_defaults_amplitude_on_and_db_off() {
        let config: Config = toml::from_str(
            "zoom_x_scroll_factor = 2.0\nshow_hover_info = true\ntracks_width_info = 120.0\n",
        )
        .unwrap();

        assert!(config.show_amplitude_ruler);
        assert!(!config.show_db_ruler);
        assert_eq!(config.sample_value_ruler_max_samples_per_pixel, 1.0);
    }

    #[test]
    fn old_config_without_waveform_rounding_flag_defaults_off() {
        let config: Config = toml::from_str(
            "zoom_x_scroll_factor = 2.0\nshow_hover_info = true\ntracks_width_info = 120.0\n",
        )
        .unwrap();

        assert!(!config.round_minmax_waveform_to_pixel_center);
    }

    #[test]
    fn ruler_stack_extra_width_only_adds_for_second_ruler() {
        let mut config = Config::default();
        assert_eq!(config.ruler_stack_extra_width(), 0.0);
        config.show_db_ruler = true;
        assert_eq!(config.ruler_stack_extra_width(), super::RULER_SLOT_WIDTH);
        config.show_amplitude_ruler = false;
        assert_eq!(config.ruler_stack_extra_width(), 0.0);
        config.show_db_ruler = false;
        assert_eq!(config.ruler_stack_extra_width(), 0.0);
    }

    #[test]
    fn effective_tracks_width_info_keeps_room_for_controls_and_enabled_rulers() {
        let mut config = Config {
            tracks_width_info: 150.0,
            ..Config::default()
        };

        assert_eq!(
            config.effective_tracks_width_info(),
            super::TRACK_SIDE_CONTROLS_MIN_WIDTH
                + super::RULER_SLOT_WIDTH
                + super::VALUE_OVERVIEW_WIDTH
        );

        config.show_db_ruler = true;
        assert_eq!(
            config.effective_tracks_width_info(),
            super::TRACK_SIDE_CONTROLS_MIN_WIDTH
                + 2.0 * super::RULER_SLOT_WIDTH
                + super::VALUE_OVERVIEW_WIDTH
        );

        config.show_amplitude_ruler = false;
        assert_eq!(
            config.effective_tracks_width_info(),
            super::TRACK_SIDE_CONTROLS_MIN_WIDTH
                + super::RULER_SLOT_WIDTH
                + super::VALUE_OVERVIEW_WIDTH
        );

        config.show_db_ruler = false;
        assert_eq!(
            config.effective_tracks_width_info(),
            super::TRACK_SIDE_CONTROLS_MIN_WIDTH
        );
    }

    #[test]
    fn effective_tracks_width_info_preserves_larger_user_widths() {
        let config = Config {
            tracks_width_info: 300.0,
            ..Config::default()
        };

        assert_eq!(
            config.effective_tracks_width_info(),
            300.0 + super::VALUE_OVERVIEW_WIDTH
        );
    }
}

#[cfg(test)]
mod output_config_tests {
    use super::Config;
    use crate::playback::OutputRate;

    /// The whole config with a fixed output rate: `confy`'s `toml` 0.5 failed to write this.
    #[test]
    fn a_config_with_a_fixed_output_rate_round_trips() {
        let mut config = Config::default();
        config.playback.output.sample_rate = OutputRate::Fixed(48_000);
        config.playback.output.channels = Some(2);
        let text = toml::to_string(&config).unwrap();
        let restored: Config = toml::from_str(&text).unwrap();
        assert_eq!(restored.playback.output, config.playback.output);
    }

    #[test]
    fn the_log_level_round_trips_and_defaults_to_warn() {
        let config = Config {
            log_level: crate::log::LogLevel::Info,
            ..Config::default()
        };
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("log_level = \"Info\""), "{text}");
        let restored: Config = toml::from_str(&text).unwrap();
        assert_eq!(restored.log_level, crate::log::LogLevel::Info);
        let old: Config = toml::from_str("tracks_width_info = 250.0").unwrap();
        assert_eq!(old.log_level, crate::log::LogLevel::Warn);
    }

    #[test]
    fn a_config_without_rulers_gets_the_amplitude_ruler() {
        let mut config = Config {
            show_amplitude_ruler: false,
            show_db_ruler: false,
            ..Default::default()
        };
        config.keep_a_ruler();
        assert!(config.show_amplitude_ruler);
    }
}
