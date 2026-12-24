//! Store shortcut bindings and turn key presses into workspace commands.
//!
//! Most shortcuts queue model actions. Opening the file picker is reported to
//! the view because the view owns the dialog and receives its result.

use crate::model::{Action, track::TrackFlag};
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
    SeekBack,
    SeekForward,
    SeekBackOther,
    SeekForwardOther,
}

impl ShortcutAction {
    pub const ALL: [Self; 22] = [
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
        Self::SeekBack,
        Self::SeekForward,
        Self::SeekBackOther,
        Self::SeekForwardOther,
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
            Self::SeekBack => "Seek Back",
            Self::SeekForward => "Seek Forward",
            Self::SeekBackOther => "Seek Back, Other Step",
            Self::SeekForwardOther => "Seek Forward, Other Step",
        }
    }
}

/// The scope a binding had when there were two sets (modifier and one-hand). Read from old
/// configs only, to drop their modifier set; never written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyScope {
    Global,
    OneHand,
}

/// One key combination assigned to an action.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ShortcutBinding {
    pub action: ShortcutAction,
    /// Old configs only, see [`LegacyScope`].
    #[serde(rename = "scope", skip_serializing)]
    pub legacy_scope: Option<LegacyScope>,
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
            legacy_scope: None,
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
        ShortcutConfig::default_binding_for(ShortcutAction::ZoomToSelection)
    }
}

/// The saved keyboard bindings, one per action.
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
                .map(Self::default_binding_for)
                .collect(),
        }
    }
}

impl ShortcutConfig {
    /// The configured binding for an action.
    pub fn binding_for(&self, action: ShortcutAction) -> Option<&ShortcutBinding> {
        self.bindings
            .iter()
            .find(|binding| binding.action == action)
    }

    pub fn default_binding_for(action: ShortcutAction) -> ShortcutBinding {
        let key = |key| ShortcutBinding::new(action, key);
        match action {
            ShortcutAction::OpenWavFiles => key("O").with_command(),
            ShortcutAction::CloseAll => key("W").with_ctrl(),
            ShortcutAction::ZoomToSelection => key("S"),
            ShortcutAction::ZoomToSelectionLeftEdge => key("["),
            ShortcutAction::ZoomToSelectionRightEdge => key("]"),
            ShortcutAction::ZoomToFull => key("R"),
            ShortcutAction::FillScreenHeight => key("H"),
            ShortcutAction::RecenterYAll => key("Y"),
            ShortcutAction::PlayPause => key("Space"),
            ShortcutAction::ToggleLoop => key("L"),
            ShortcutAction::SetLoopToSelection => key("L").with_shift(),
            ShortcutAction::ClearLoop => key("Escape"),
            ShortcutAction::ToggleMute => key("M"),
            ShortcutAction::ToggleSolo => key("S").with_shift(),
            ShortcutAction::ClearSolos => key("S").with_alt(),
            ShortcutAction::ToggleAllMono => key("M").with_alt(),
            ShortcutAction::ToggleAb => key("B"),
            ShortcutAction::AbOff => key("B").with_shift(),
            ShortcutAction::SeekBack => key("ArrowLeft"),
            ShortcutAction::SeekForward => key("ArrowRight"),
            ShortcutAction::SeekBackOther => key("ArrowLeft").with_shift(),
            ShortcutAction::SeekForwardOther => key("ArrowRight").with_shift(),
        }
    }

    /// One valid binding per action, in [`ShortcutAction::ALL`] order: the first valid one
    /// saved, else the default. Old configs had a modifier set and a one-hand set; the modifier
    /// set is dropped, so the one-hand keys stay.
    pub fn normalize(&mut self) {
        let mut normalized = Vec::with_capacity(ShortcutAction::ALL.len());
        for action in ShortcutAction::ALL {
            let mut bindings = self.bindings.iter().filter(|binding| {
                binding.action == action && binding.legacy_scope != Some(LegacyScope::Global)
            });
            let mut chosen = None;
            let mut invalid_count = 0usize;
            while let Some(binding) = bindings.next() {
                if binding.to_keyboard_shortcut().is_some() {
                    chosen = Some(ShortcutBinding {
                        legacy_scope: None,
                        ..binding.clone()
                    });
                    if bindings.next().is_some() {
                        warn!(
                            ?action,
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
                    invalid_count, "Invalid shortcut bindings found; falling back to defaults"
                );
            }
            normalized.push(chosen.unwrap_or_else(|| Self::default_binding_for(action)));
        }
        self.bindings = normalized;
    }
}

/// Queue model actions and report whether a shortcut asked the view to open its file picker.
/// Shortcuts work anywhere in the window, except while a text field takes the keyboard (the
/// digitwise number editor does not block them).
pub fn dispatch_shortcuts(
    ctx: &egui::Context,
    transport: &crate::playback::Transport,
    shortcut_config: &ShortcutConfig,
    actions: &mut Vec<Action>,
) -> bool {
    if ctx.wants_keyboard_input() && !focused_widget_is_digitwise_editor(ctx) {
        return false;
    }
    // Clear Loop (Esc by default) only takes the key while there is a loop region, so Esc still
    // reaches popups otherwise.
    let has_loop = transport.loop_region.is_some();
    let mut bindings: Vec<_> = shortcut_config
        .bindings
        .iter()
        .filter(|binding| has_loop || binding.action != ShortcutAction::ClearLoop)
        .filter_map(|binding| {
            binding
                .to_keyboard_shortcut()
                .map(|shortcut| (binding, shortcut))
        })
        .collect();
    // Most modifiers first: a plain S also matches Shift+S.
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
                    ShortcutAction::SeekBack => actions.push(Action::Seek {
                        forward: false,
                        other_step: false,
                    }),
                    ShortcutAction::SeekForward => actions.push(Action::Seek {
                        forward: true,
                        other_step: false,
                    }),
                    ShortcutAction::SeekBackOther => actions.push(Action::Seek {
                        forward: false,
                        other_step: true,
                    }),
                    ShortcutAction::SeekForwardOther => actions.push(Action::Seek {
                        forward: true,
                        other_step: true,
                    }),
                }
            }
        }
        open_picker_requested
    })
}

#[cfg(test)]
mod tests {
    use super::{LegacyScope, ShortcutAction, ShortcutBinding, ShortcutConfig};
    use crate::model::{Action, track::TrackFlag};
    use egui::{Context, Event, Key, Modifiers, RawInput};

    #[test]
    fn default_config_has_one_binding_per_action() {
        let config = ShortcutConfig::default();
        assert_eq!(config.bindings.len(), ShortcutAction::ALL.len());
        for action in ShortcutAction::ALL {
            assert!(config.binding_for(action).is_some(), "{action:?}");
        }
    }

    #[test]
    fn default_bindings_match_expected() {
        let default = ShortcutConfig::default_binding_for;
        assert_eq!(
            default(ShortcutAction::OpenWavFiles),
            ShortcutBinding::new(ShortcutAction::OpenWavFiles, "O").with_command()
        );
        assert_eq!(
            default(ShortcutAction::CloseAll),
            ShortcutBinding::new(ShortcutAction::CloseAll, "W").with_ctrl()
        );
        assert_eq!(
            default(ShortcutAction::ZoomToSelection),
            ShortcutBinding::new(ShortcutAction::ZoomToSelection, "S")
        );
        assert_eq!(
            default(ShortcutAction::ZoomToFull),
            ShortcutBinding::new(ShortcutAction::ZoomToFull, "R")
        );
        assert_eq!(
            default(ShortcutAction::ZoomToSelectionLeftEdge),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionLeftEdge, "[")
        );
        assert_eq!(
            default(ShortcutAction::ZoomToSelectionRightEdge),
            ShortcutBinding::new(ShortcutAction::ZoomToSelectionRightEdge, "]")
        );
    }

    #[test]
    fn normalize_falls_back_to_default_for_invalid_key() {
        let mut config = ShortcutConfig {
            bindings: vec![ShortcutBinding::new(
                ShortcutAction::ZoomToSelection,
                "NotAKey",
            )],
        };
        config.normalize();
        assert_eq!(config.bindings.len(), ShortcutAction::ALL.len());
        assert_eq!(
            config.binding_for(ShortcutAction::ZoomToSelection),
            Some(&ShortcutConfig::default_binding_for(
                ShortcutAction::ZoomToSelection
            ))
        );
    }

    #[test]
    fn normalize_keeps_first_valid_binding_per_action() {
        let mut config = ShortcutConfig {
            bindings: vec![
                ShortcutBinding::new(ShortcutAction::ZoomToFull, "1").with_command(),
                ShortcutBinding::new(ShortcutAction::ZoomToFull, "2").with_command(),
            ],
        };
        config.normalize();
        assert_eq!(
            config.binding_for(ShortcutAction::ZoomToFull),
            Some(&ShortcutBinding::new(ShortcutAction::ZoomToFull, "1").with_command())
        );
    }

    #[test]
    fn old_two_set_configs_keep_their_one_hand_keys() {
        let toml = r#"
            [[bindings]]
            action = "zoom_to_full"
            scope = "global"
            key = "0"
            command = true

            [[bindings]]
            action = "zoom_to_full"
            scope = "one_hand"
            key = "T"
        "#;
        let mut config: ShortcutConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.bindings[0].legacy_scope, Some(LegacyScope::Global));
        config.normalize();
        assert_eq!(
            config.binding_for(ShortcutAction::ZoomToFull),
            Some(&ShortcutBinding::new(ShortcutAction::ZoomToFull, "T"))
        );
        let saved = toml::to_string(&config).unwrap();
        assert!(!saved.contains("scope"), "{saved}");
    }

    /// The actions one key press gives, with no widget focused and the pointer anywhere.
    fn actions_for(key: Key, modifiers: Modifiers) -> (Vec<Action>, bool) {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let mut open_picker_requested = false;
        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ctx| {
                open_picker_requested = super::dispatch_shortcuts(
                    ctx,
                    &Default::default(),
                    &ShortcutConfig::default(),
                    &mut actions,
                );
            },
        );
        (actions, open_picker_requested)
    }

    #[test]
    fn plain_keys_work_without_hovering_the_tracks() {
        assert!(matches!(
            actions_for(Key::OpenBracket, Modifiers::NONE).0.as_slice(),
            [Action::ZoomToSelectionLeftEdge]
        ));
        assert!(matches!(
            actions_for(Key::R, Modifiers::NONE).0.as_slice(),
            [Action::ZoomToFull]
        ));
    }

    #[test]
    fn dispatch_ctrl_w_closes_all() {
        assert!(matches!(
            actions_for(Key::W, Modifiers::CTRL).0.as_slice(),
            [Action::CloseAll]
        ));
    }

    #[test]
    fn dispatch_open_shortcut_requests_file_picker() {
        let (actions, open_picker_requested) = actions_for(Key::O, Modifiers::COMMAND);
        assert!(open_picker_requested);
        assert!(actions.is_empty());
    }

    #[test]
    fn dispatch_works_with_digitwise_editor_focus() {
        let ctx = Context::default();
        let mut actions = Vec::new();
        let focused_id = egui::Id::new("digit_editor_focus");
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
                ctx.memory_mut(|memory| memory.request_focus(focused_id));
                ctx.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new("digitwise_number_editor_ids"),
                        vec![focused_id],
                    );
                });
                super::dispatch_shortcuts(
                    ctx,
                    &Default::default(),
                    &ShortcutConfig::default(),
                    &mut actions,
                );
            },
        );
        assert!(matches!(actions.as_slice(), [Action::ZoomToSelection]));
    }

    #[test]
    fn mute_and_solo_keys_do_not_clash_with_zoom() {
        let first = |key, modifiers| actions_for(key, modifiers).0;
        assert!(matches!(
            first(Key::M, Modifiers::NONE).as_slice(),
            [Action::ToggleSelected(TrackFlag::Mute)]
        ));
        assert!(matches!(
            first(Key::S, Modifiers::SHIFT).as_slice(),
            [Action::ToggleSelected(TrackFlag::Solo)]
        ));
        assert!(matches!(
            first(Key::S, Modifiers::ALT).as_slice(),
            [Action::ClearSolos]
        ));
        assert!(matches!(
            first(Key::S, Modifiers::NONE).as_slice(),
            [Action::ZoomToSelection]
        ));
        assert!(matches!(
            first(Key::M, Modifiers::ALT).as_slice(),
            [Action::ToggleAllMono]
        ));
    }
}
