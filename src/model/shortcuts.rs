//! Store shortcut bindings and turn key presses into workspace commands.
//!
//! Most shortcuts queue model actions. Opening the file picker is reported to
//! the view because the view owns the dialog and receives its result.

use crate::model::{Action, track::TrackFlag, tracks::Tracks};
use egui::{Key, KeyboardShortcut, Modifiers};
use egui_custom_widgets::focused_widget_is_digitwise_editor;
use tracing::warn;

/// Commands that can be triggered by a keyboard binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutAction {
    OpenWavFiles,
    CloseAll,
    ZoomToSelection,
    ZoomToSelectionLeftEdge,
    ZoomToSelectionRightEdge,
    ZoomToFull,
    FillScreenHeight,
    RecenterYAll,
    PlayPause,
    ToggleLoop,
    SetLoopToSelection,
    ClearLoop,
    ToggleMute,
    ToggleSolo,
    ClearSolos,
    ToggleAllMono,
    ToggleAb,
    AbOff,
}

impl ShortcutAction {
    pub const ALL: [Self; 18] = [
        Self::OpenWavFiles,
        Self::CloseAll,
        Self::ZoomToSelection,
        Self::ZoomToSelectionLeftEdge,
        Self::ZoomToSelectionRightEdge,
        Self::ZoomToFull,
        Self::FillScreenHeight,
        Self::RecenterYAll,
        Self::PlayPause,
        Self::ToggleLoop,
        Self::SetLoopToSelection,
        Self::ClearLoop,
        Self::ToggleMute,
        Self::ToggleSolo,
        Self::ClearSolos,
        Self::ToggleAllMono,
        Self::ToggleAb,
        Self::AbOff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenWavFiles => "Open WAV Files",
            Self::CloseAll => "Close All",
            Self::ZoomToSelection => "Zoom To Selection",
            Self::ZoomToSelectionLeftEdge => "Zoom To Selection Left Edge",
            Self::ZoomToSelectionRightEdge => "Zoom To Selection Right Edge",
            Self::ZoomToFull => "Reset X Zoom",
            Self::FillScreenHeight => "Fill Screen Height",
            Self::RecenterYAll => "Recenter Y",
            Self::PlayPause => "Play/Pause",
            Self::ToggleLoop => "Loop On/Off",
            Self::SetLoopToSelection => "Set Loop To Selection",
            Self::ClearLoop => "Clear Loop",
            Self::ToggleMute => "Mute Selected Tracks",
            Self::ToggleSolo => "Solo Selected Tracks",
            Self::ClearSolos => "Clear All Solos",
            Self::ToggleAllMono => "Play All As Mono On/Off",
            Self::ToggleAb => "A/B: Switch Side (On At A)",
            Self::AbOff => "A/B Off",
        }
    }
}

/// Where a binding is active: throughout the app or over the navigation surface.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutScope {
    #[default]
    Global,
    OneHand,
}

impl ShortcutScope {
    pub const ALL: [Self; 2] = [Self::Global, Self::OneHand];

    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Modifier shortcuts",
            Self::OneHand => "One-hand shortcuts",
        }
    }
}

/// One key combination assigned to an action in a scope.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ShortcutBinding {
    pub action: ShortcutAction,
    pub scope: ShortcutScope,
    pub key: String,
    pub command: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl ShortcutBinding {
    pub fn new(action: ShortcutAction, key: impl Into<String>) -> Self {
        Self {
            action,
            scope: ShortcutScope::Global,
            key: key.into(),
            command: false,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    pub fn with_command(mut self) -> Self {
        self.command = true;
        self
    }

    pub fn with_ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    pub fn with_scope(mut self, scope: ShortcutScope) -> Self {
        self.scope = scope;
        self
    }

    pub fn with_alt(mut self) -> Self {
        self.alt = true;
        self
    }

    pub fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }

    pub fn to_keyboard_shortcut(&self) -> Option<KeyboardShortcut> {
        let key = Key::from_name(self.key.trim())?;
        Some(KeyboardShortcut::new(
            Modifiers {
                alt: self.alt,
                ctrl: self.ctrl,
                shift: self.shift,
                mac_cmd: false,
                command: self.command,
            },
            key,
        ))
    }

    pub fn specificity(&self) -> usize {
        usize::from(self.command)
            + usize::from(self.ctrl)
            + usize::from(self.shift)
            + usize::from(self.alt)
    }

    pub fn formatted(&self, ctx: &egui::Context) -> String {
        if let Some(shortcut) = self.to_keyboard_shortcut() {
            ctx.format_shortcut(&shortcut)
        } else {
            let mut parts = Vec::new();
            if self.command {
                parts.push("Cmd/Ctrl".to_string());
            }
            if self.ctrl {
                parts.push("Ctrl".to_string());
            }
            if self.alt {
                parts.push("Alt".to_string());
            }
            if self.shift {
                parts.push("Shift".to_string());
            }
            parts.push(self.key.clone());
            parts.join("+")
        }
    }
}

impl Default for ShortcutBinding {
    fn default() -> Self {
        ShortcutConfig::default_binding_for(ShortcutAction::ZoomToSelection, ShortcutScope::Global)
    }
}

/// The saved set of keyboard bindings, including both shortcut scopes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ShortcutConfig {
    pub bindings: Vec<ShortcutBinding>,
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            bindings: ShortcutAction::ALL
                .into_iter()
                .flat_map(|action| {
                    ShortcutScope::ALL
                        .into_iter()
                        .map(move |scope| Self::default_binding_for(action, scope))
                })
                .collect(),
        }
    }
}

impl ShortcutConfig {
    /// Find the configured binding for an action in one shortcut scope.
    pub fn binding_for(
        &self,
        action: ShortcutAction,
        scope: ShortcutScope,
    ) -> Option<&ShortcutBinding> {
        self.bindings
            .iter()
            .find(|binding| binding.action == action && binding.scope == scope)
    }

    pub fn default_binding_for(action: ShortcutAction, scope: ShortcutScope) -> ShortcutBinding {
        match (action, scope) {
            (ShortcutAction::OpenWavFiles, scope) => ShortcutBinding::new(action, "O")
                .with_scope(scope)
                .with_command(),
            (ShortcutAction::CloseAll, ShortcutScope::Global) => ShortcutBinding::new(action, "W")
                .with_scope(scope)
                .with_ctrl(),
            (ShortcutAction::CloseAll, ShortcutScope::OneHand) => ShortcutBinding::new(action, "W")
                .with_scope(scope)
                .with_ctrl(),
            (ShortcutAction::ZoomToSelection, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "L")
                    .with_scope(scope)
                    .with_command()
                    .with_shift()
            }
            (ShortcutAction::ZoomToSelection, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "S").with_scope(scope)
            }
            (ShortcutAction::ZoomToSelectionLeftEdge, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "[")
                    .with_scope(scope)
                    .with_command()
            }
            (ShortcutAction::ZoomToSelectionLeftEdge, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "[").with_scope(scope)
            }
            (ShortcutAction::ZoomToSelectionRightEdge, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "]")
                    .with_scope(scope)
                    .with_command()
            }
            (ShortcutAction::ZoomToSelectionRightEdge, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "]").with_scope(scope)
            }
            (ShortcutAction::ZoomToFull, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "0")
                    .with_scope(scope)
                    .with_command()
            }
            (ShortcutAction::ZoomToFull, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "R").with_scope(scope)
            }
            (ShortcutAction::FillScreenHeight, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "H")
                    .with_scope(scope)
                    .with_command()
                    .with_shift()
            }
            (ShortcutAction::FillScreenHeight, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "H").with_scope(scope)
            }
            (ShortcutAction::RecenterYAll, ShortcutScope::Global) => {
                ShortcutBinding::new(action, "Y")
                    .with_scope(scope)
                    .with_command()
                    .with_shift()
            }
            (ShortcutAction::RecenterYAll, ShortcutScope::OneHand) => {
                ShortcutBinding::new(action, "Y").with_scope(scope)
            }
            (ShortcutAction::PlayPause, scope) => {
                ShortcutBinding::new(action, "Space").with_scope(scope)
            }
            (ShortcutAction::ToggleLoop, scope) => {
                ShortcutBinding::new(action, "L").with_scope(scope)
            }
            (ShortcutAction::SetLoopToSelection, scope) => ShortcutBinding::new(action, "L")
                .with_scope(scope)
                .with_shift(),
            (ShortcutAction::ClearLoop, scope) => {
                ShortcutBinding::new(action, "Escape").with_scope(scope)
            }
            (ShortcutAction::ToggleMute, scope) => {
                ShortcutBinding::new(action, "M").with_scope(scope)
            }
            (ShortcutAction::ToggleSolo, scope) => ShortcutBinding::new(action, "S")
                .with_scope(scope)
                .with_shift(),
            (ShortcutAction::ClearSolos, scope) => ShortcutBinding::new(action, "S")
                .with_scope(scope)
                .with_alt(),
            (ShortcutAction::ToggleAllMono, scope) => ShortcutBinding::new(action, "M")
                .with_scope(scope)
                .with_alt(),
            (ShortcutAction::ToggleAb, scope) => {
                ShortcutBinding::new(action, "B").with_scope(scope)
            }
            (ShortcutAction::AbOff, scope) => ShortcutBinding::new(action, "B")
                .with_scope(scope)
                .with_shift(),
        }
    }

    pub fn normalize(&mut self) {
        let mut normalized =
            Vec::with_capacity(ShortcutAction::ALL.len() * ShortcutScope::ALL.len());
        for action in ShortcutAction::ALL {
            for scope in ShortcutScope::ALL {
                let mut bindings = self
                    .bindings
                    .iter()
                    .filter(|binding| binding.action == action && binding.scope == scope)
                    .map(|binding| Self::migrate_legacy_default(binding.clone()));
                let mut chosen = None;
                let mut invalid_count = 0usize;
                while let Some(binding) = bindings.next() {
                    if binding.to_keyboard_shortcut().is_some() {
                        chosen = Some(binding.clone());
                        if bindings.next().is_some() {
                            warn!(
                                ?action,
                                ?scope,
                                "Duplicate shortcut bindings found; keeping the first valid one"
                            );
                        }
                        break;
                    }
                    invalid_count += 1;
                }
                if invalid_count > 0 {
                    warn!(
                        ?action,
                        ?scope,
                        invalid_count,
                        "Invalid shortcut bindings found; falling back to defaults"
                    );
                }
                normalized.push(chosen.unwrap_or_else(|| Self::default_binding_for(action, scope)));
            }
        }
        self.bindings = normalized;
    }

    fn migrate_legacy_default(binding: ShortcutBinding) -> ShortcutBinding {
        if binding == legacy_zoom_to_selection_binding("Z")
            || binding == legacy_zoom_to_selection_binding("X")
        {
            return Self::default_binding_for(
                ShortcutAction::ZoomToSelection,
                ShortcutScope::Global,
            );
        }
        if binding == legacy_fill_screen_height_binding("F") {
            return Self::default_binding_for(
                ShortcutAction::FillScreenHeight,
                ShortcutScope::Global,
            );
        }
        binding
    }
}

fn legacy_zoom_to_selection_binding(key: &str) -> ShortcutBinding {
    ShortcutBinding::new(ShortcutAction::ZoomToSelection, key)
        .with_scope(ShortcutScope::Global)
        .with_command()
        .with_shift()
}

fn legacy_fill_screen_height_binding(key: &str) -> ShortcutBinding {
    ShortcutBinding::new(ShortcutAction::FillScreenHeight, key)
        .with_scope(ShortcutScope::Global)
        .with_command()
        .with_shift()
}

/// Queue model actions and report whether a shortcut asked the view to open its file picker.
pub fn dispatch_shortcuts(
    ctx: &egui::Context,
    tracks: &Tracks,
    transport: &crate::playback::Transport,
    shortcut_config: &ShortcutConfig,
    actions: &mut Vec<Action>,
) -> bool {
    // Clear Loop (Esc by default) only takes the key while there is a loop region, so Esc still
    // reaches popups otherwise.
    let has_loop = transport.loop_region.is_some();
    let mut open_picker_requested =
        dispatch_global_shortcuts(ctx, shortcut_config, has_loop, actions);

    if navigation_surface_hovered(ctx, tracks) {
        open_picker_requested |= dispatch_scoped_shortcuts(
            shortcut_config,
            ShortcutScope::OneHand,
            has_loop,
            ctx,
            actions,
        );
    }
    open_picker_requested
}

fn dispatch_global_shortcuts(
    ctx: &egui::Context,
    shortcut_config: &ShortcutConfig,
    has_loop: bool,
    actions: &mut Vec<Action>,
) -> bool {
    if ctx.wants_keyboard_input() && !focused_widget_is_digitwise_editor(ctx) {
        return false;
    }
    dispatch_scoped_shortcuts(
        shortcut_config,
        ShortcutScope::Global,
        has_loop,
        ctx,
        actions,
    )
}

fn dispatch_scoped_shortcuts(
    shortcut_config: &ShortcutConfig,
    scope: ShortcutScope,
    has_loop: bool,
    ctx: &egui::Context,
    actions: &mut Vec<Action>,
) -> bool {
    let mut bindings: Vec<_> = shortcut_config
        .bindings
        .iter()
        .filter(|binding| binding.scope == scope)
        .filter(|binding| has_loop || binding.action != ShortcutAction::ClearLoop)
        .filter_map(|binding| {
            binding
                .to_keyboard_shortcut()
                .map(|shortcut| (binding, shortcut))
        })
        .collect();
    bindings.sort_by_key(|(binding, _)| std::cmp::Reverse(binding.specificity()));

    ctx.input_mut(|input| {
        let mut open_picker_requested = false;
        for (binding, shortcut) in &bindings {
            if input.consume_shortcut(shortcut) {
                match binding.action {
                    ShortcutAction::OpenWavFiles => open_picker_requested = true,
                    ShortcutAction::CloseAll => actions.push(Action::CloseAll),
                    ShortcutAction::ZoomToSelection => actions.push(Action::ZoomToSelection),
                    ShortcutAction::ZoomToSelectionLeftEdge => {
                        actions.push(Action::ZoomToSelectionLeftEdge)
                    }
                    ShortcutAction::ZoomToSelectionRightEdge => {
                        actions.push(Action::ZoomToSelectionRightEdge)
                    }
                    ShortcutAction::ZoomToFull => actions.push(Action::ZoomToFull),
                    ShortcutAction::FillScreenHeight => {
                        actions.push(Action::SetEqualHeightLayout(true))
                    }
                    ShortcutAction::RecenterYAll => actions.push(Action::RecenterYAll),
                    ShortcutAction::PlayPause => actions.push(Action::TogglePlayback),
                    ShortcutAction::ToggleLoop => actions.push(Action::ToggleLoop),
                    ShortcutAction::SetLoopToSelection => actions.push(Action::SetLoopToSelection),
                    ShortcutAction::ClearLoop => actions.push(Action::ClearLoop),
                    ShortcutAction::ToggleMute => {
                        actions.push(Action::ToggleSelected(TrackFlag::Mute))
                    }
                    ShortcutAction::ToggleSolo => {
                        actions.push(Action::ToggleSelected(TrackFlag::Solo))
                    }
                    ShortcutAction::ClearSolos => actions.push(Action::ClearSolos),
                    ShortcutAction::ToggleAllMono => actions.push(Action::ToggleAllMono),
                    ShortcutAction::ToggleAb => actions.push(Action::ToggleAb),
                    ShortcutAction::AbOff => actions.push(Action::SetAb(None)),
                }
            }
        }
        open_picker_requested
    })
}

fn navigation_surface_hovered(ctx: &egui::Context, tracks: &Tracks) -> bool {
    let Some(pointer_pos) = ctx.pointer_hover_pos() else {
        return false;
    };
    if tracks.ruler.screen_rect().contains(pointer_pos.into()) {
        return true;
    }
    tracks.tracks.values().any(|track| {
        track
            .screen_rect
            .is_some_and(|rect| rect.contains(pointer_pos.into()))
    })
}

#[cfg(test)]
mod tests {
    use super::{ShortcutAction, ShortcutBinding, ShortcutConfig, ShortcutScope};
    use crate::model::{Action, track::TrackFlag, tracks::Tracks};
    use egui::{Context, Event, Key, Modifiers, RawInput};

    #[test]
    fn default_config_has_global_and_one_hand_bindings() {
        let config = ShortcutConfig::default();

        assert_eq!(
            config.bindings.len(),
            ShortcutAction::ALL.len() * ShortcutScope::ALL.len()
        );
    }

    #[test]
    fn normalize_falls_back_to_default_for_invalid_key() {
        let mut config = ShortcutConfig {
            bindings: vec![ShortcutBinding {
                action: ShortcutAction::ZoomToSelection,
                scope: ShortcutScope::Global,
                key: "NotAKey".into(),
                command: true,
                ctrl: false,
                shift: false,
                alt: false,
            }],
        };

        config.normalize();

        assert_eq!(
            config.bindings.len(),
            ShortcutAction::ALL.len() * ShortcutScope::ALL.len()
        );
        assert!(
            config
                .bindings
                .contains(&ShortcutConfig::default_binding_for(
                    ShortcutAction::ZoomToSelection,
                    ShortcutScope::Global,
                ))
        );
    }

    #[test]
    fn normalize_keeps_first_valid_binding_per_action_and_scope() {
        let mut config = ShortcutConfig {
            bindings: vec![
                ShortcutBinding::new(ShortcutAction::ZoomToFull, "1")
                    .with_scope(ShortcutScope::Global)
                    .with_command(),
                ShortcutBinding::new(ShortcutAction::ZoomToFull, "2")
                    .with_scope(ShortcutScope::Global)
                    .with_command(),
            ],
        };

        config.normalize();

        assert!(
            config.bindings.contains(
                &ShortcutBinding::new(ShortcutAction::ZoomToFull, "1")
                    .with_scope(ShortcutScope::Global)
                    .with_command()
            )
        );
    }

    #[test]
    fn default_global_bindings_match_expected() {
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::OpenWavFiles,
                ShortcutScope::Global,
            ),
            ShortcutBinding::new(ShortcutAction::OpenWavFiles, "O")
                .with_scope(ShortcutScope::Global)
                .with_command()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(ShortcutAction::CloseAll, ShortcutScope::Global),
            ShortcutBinding::new(ShortcutAction::CloseAll, "W")
                .with_scope(ShortcutScope::Global)
                .with_ctrl()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelection,
                ShortcutScope::Global,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelection, "L")
                .with_scope(ShortcutScope::Global)
                .with_command()
                .with_shift()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::FillScreenHeight,
                ShortcutScope::Global,
            ),
            ShortcutBinding::new(ShortcutAction::FillScreenHeight, "H")
                .with_scope(ShortcutScope::Global)
                .with_command()
                .with_shift()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelectionLeftEdge,
                ShortcutScope::Global,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionLeftEdge, "[")
                .with_scope(ShortcutScope::Global)
                .with_command()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelectionRightEdge,
                ShortcutScope::Global,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionRightEdge, "]")
                .with_scope(ShortcutScope::Global)
                .with_command()
        );
    }

    #[test]
    fn default_one_hand_bindings_match_expected() {
        assert_eq!(
            ShortcutConfig::default_binding_for(ShortcutAction::CloseAll, ShortcutScope::OneHand),
            ShortcutBinding::new(ShortcutAction::CloseAll, "W")
                .with_scope(ShortcutScope::OneHand)
                .with_ctrl()
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelection,
                ShortcutScope::OneHand,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelection, "S")
                .with_scope(ShortcutScope::OneHand)
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(ShortcutAction::ZoomToFull, ShortcutScope::OneHand),
            ShortcutBinding::new(ShortcutAction::ZoomToFull, "R")
                .with_scope(ShortcutScope::OneHand)
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelectionLeftEdge,
                ShortcutScope::OneHand,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionLeftEdge, "[")
                .with_scope(ShortcutScope::OneHand)
        );
        assert_eq!(
            ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelectionRightEdge,
                ShortcutScope::OneHand,
            ),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionRightEdge, "]")
                .with_scope(ShortcutScope::OneHand)
        );
    }

    #[test]
    fn normalize_migrates_legacy_zoom_to_selection_bindings() {
        let mut config = ShortcutConfig {
            bindings: vec![
                ShortcutBinding::new(ShortcutAction::ZoomToSelection, "X")
                    .with_scope(ShortcutScope::Global)
                    .with_command()
                    .with_shift(),
            ],
        };

        config.normalize();

        assert!(
            config
                .bindings
                .contains(&ShortcutConfig::default_binding_for(
                    ShortcutAction::ZoomToSelection,
                    ShortcutScope::Global,
                ))
        );
    }

    #[test]
    fn normalize_migrates_legacy_fill_screen_height_binding() {
        let mut config = ShortcutConfig {
            bindings: vec![
                ShortcutBinding::new(ShortcutAction::FillScreenHeight, "F")
                    .with_scope(ShortcutScope::Global)
                    .with_command()
                    .with_shift(),
            ],
        };

        config.normalize();

        assert!(
            config
                .bindings
                .contains(&ShortcutConfig::default_binding_for(
                    ShortcutAction::FillScreenHeight,
                    ShortcutScope::Global,
                ))
        );
    }

    #[test]
    fn dispatch_allows_global_shortcuts_with_digitwise_editor_focus() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let shortcut_config = ShortcutConfig::default();
        let focused_id = egui::Id::new("digit_editor_focus");
        let tracks = Tracks::default();

        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key: Key::L,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers {
                        command: true,
                        shift: true,
                        ..Modifiers::NONE
                    },
                }],
                ..Default::default()
            },
            |ctx| {
                ctx.memory_mut(|memory| memory.request_focus(focused_id));
                ctx.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new("digitwise_number_editor_ids"),
                        vec![focused_id],
                    );
                });
                super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &shortcut_config,
                    &mut actions,
                );
            },
        );

        assert!(matches!(actions.as_slice(), [Action::ZoomToSelection]));
    }

    #[test]
    fn dispatch_ctrl_w_closes_all() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let shortcut_config = ShortcutConfig::default();
        let tracks = Tracks::default();

        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key: Key::W,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers {
                        ctrl: true,
                        ..Modifiers::NONE
                    },
                }],
                ..Default::default()
            },
            |ctx| {
                super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &shortcut_config,
                    &mut actions,
                );
            },
        );

        assert!(matches!(actions.as_slice(), [Action::CloseAll]));
    }

    #[test]
    fn dispatch_open_shortcut_requests_file_picker() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let shortcut_config = ShortcutConfig::default();
        let tracks = Tracks::default();
        let mut open_picker_requested = false;

        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key: Key::O,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers {
                        command: true,
                        ..Modifiers::NONE
                    },
                }],
                ..Default::default()
            },
            |ctx| {
                open_picker_requested = super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &shortcut_config,
                    &mut actions,
                );
            },
        );

        assert!(open_picker_requested);
        assert!(actions.is_empty());
    }

    #[test]
    fn one_hand_shortcuts_require_navigation_surface_hover() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let shortcut_config = ShortcutConfig::default();
        let mut tracks = Tracks::default();
        tracks
            .ruler
            .set_screen_rect(crate::rect::Rect::new(0.0, 0.0, 100.0, 100.0));

        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key: Key::S,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &shortcut_config,
                    &mut actions,
                );
            },
        );

        assert!(actions.is_empty());
    }

    #[test]
    fn one_hand_shortcuts_fire_when_navigation_surface_is_hovered() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let shortcut_config = ShortcutConfig::default();
        let mut tracks = Tracks::default();
        tracks
            .ruler
            .set_screen_rect(crate::rect::Rect::new(0.0, 0.0, 100.0, 100.0));

        let _ = ctx.run(
            RawInput {
                events: vec![
                    Event::PointerMoved(egui::pos2(10.0, 10.0)),
                    Event::Key {
                        key: Key::OpenBracket,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &shortcut_config,
                    &mut actions,
                );
            },
        );

        assert!(matches!(
            actions.as_slice(),
            [Action::ZoomToSelectionLeftEdge]
        ));
    }

    /// The actions one key press over the tracks gives.
    fn actions_for(key: Key, modifiers: Modifiers) -> Vec<Action> {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let mut tracks = Tracks::default();
        tracks
            .ruler
            .set_screen_rect(crate::rect::Rect::new(0.0, 0.0, 100.0, 100.0));
        let _ = ctx.run(
            RawInput {
                events: vec![
                    Event::PointerMoved(egui::pos2(10.0, 10.0)),
                    Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                super::dispatch_shortcuts(
                    ctx,
                    &tracks,
                    &Default::default(),
                    &ShortcutConfig::default(),
                    &mut actions,
                );
            },
        );
        actions
    }

    #[test]
    fn mute_and_solo_keys_do_not_clash_with_one_hand_zoom() {
        assert!(matches!(
            actions_for(Key::M, Modifiers::NONE).as_slice(),
            [Action::ToggleSelected(TrackFlag::Mute)]
        ));
        assert!(matches!(
            actions_for(Key::S, Modifiers::SHIFT).as_slice(),
            [Action::ToggleSelected(TrackFlag::Solo)]
        ));
        assert!(matches!(
            actions_for(Key::S, Modifiers::ALT).as_slice(),
            [Action::ClearSolos]
        ));
        assert!(matches!(
            actions_for(Key::S, Modifiers::NONE).as_slice(),
            [Action::ZoomToSelection]
        ));
        assert!(matches!(
            actions_for(Key::M, Modifiers::ALT).as_slice(),
            [Action::ToggleAllMono]
        ));
    }
}
