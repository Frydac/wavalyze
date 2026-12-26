//! Settings > Audio output: host, device, sample rate, channels and buffer of the playback
//! stream. Changes are saved and the stream reopens (see `Model::sync_output`).

use crate::{
    model::{Config, Model},
    playback::{
        OutputConfig, OutputRate,
        output::{self, DeviceList},
    },
};

/// Largest channel count offered; devices like the ALSA null device claim far more.
const MAX_CHANNELS_OFFERED: u16 = 64;
/// The default channel count.
const STEREO: u16 = 2;

/// Devices listed for one host. Listing is slow on some systems, so it is kept until the host
/// changes or the user refreshes.
#[derive(Debug)]
pub struct DeviceCache {
    host: Option<String>,
    list: Result<DeviceList, String>,
}

impl DeviceCache {
    fn load(host: Option<&str>) -> Self {
        // `std::time::Instant` panics in the browser.
        let started = web_time::Instant::now();
        let list = output::list_devices(host).map_err(|e| format!("{e:#}"));
        tracing::debug!(
            "Listed audio output devices in {:.0} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        Self {
            host: host.map(str::to_owned),
            list,
        }
    }
}

/// Width of the combo boxes; longer names are truncated (the full name is in the hover).
const COMBO_WIDTH: f32 = 220.0;

/// The audio output settings: device and stream, then the output labels. Changes go to
/// `config`, a copy of the model's (see [`super::push_config_change`]). Returns whether the
/// downmix editor is to open.
pub fn ui(
    ui: &mut egui::Ui,
    model: &mut Model,
    config: &mut Config,
    cache: &mut Option<DeviceCache>,
) -> bool {
    let output = &mut config.playback.output;
    super::config::section(ui, "Audio output", |ui| {
        // Startup time matters more than playback: nothing touches the audio system until the
        // user plays or asks for the devices here.
        if cache.is_none() && model.playback.stream_description().is_none() {
            ui.label("The audio output is set up when you first play.");
            if ui
                .button("List audio devices")
                .on_hover_text("Probe the audio system now, to choose a device")
                .clicked()
            {
                *cache = Some(DeviceCache::load(output.host.as_deref()));
            }
        } else {
            device_settings(ui, model, output, cache);
        }
    });
    let mut open_downmix = false;
    super::config::section(ui, "Outputs", |ui| {
        output_labels(ui, model, output);
        open_downmix = ui
            .button("Downmix matrix…")
            .on_hover_text("Gains from each input role to these outputs.")
            .clicked();
    });
    open_downmix
}

/// Speaker role per output of the chosen device. Needs no device probing: the count is the open
/// stream's, else the channel setting.
/// What the output labels are for.
const OUTPUTS_HELP: &str = "Which speaker each output of the device feeds.

• Used to downmix: each input role plays on the outputs of its role, or folds onto the nearest
  ones (see the Downmix matrix); with no outputs labelled L and R, stereo on outputs 1 and 2
• Saved per device, so each device keeps its own labels
• ⏵ plays a test noise on one output, to hear which speaker it feeds
• Your system may still remap outputs (e.g. one channel to both headphone sides)";

fn output_labels(ui: &mut egui::Ui, model: &mut Model, output: &mut OutputConfig) {
    use strum::IntoEnumIterator;

    use crate::{audio::channel::Id, playback::output_labels::downmix_outputs};

    let test_output = model.playback.test_output();
    let mut new_test_output = test_output;
    let nr_outputs = model
        .playback
        .stream_nr_outputs()
        .unwrap_or_else(|| usize::from(output.channels.unwrap_or(2)));
    let device = output.device_key();
    let (roles, custom) = output.output_roles(nr_outputs);
    ui.horizontal(|ui| {
        ui.label("ℹ").on_hover_text(OUTPUTS_HELP);
        if custom {
            ui.label("Your labels for this device");
            if ui
                .button("Reset to default")
                .on_hover_text("Back to the usual order for this channel count and host")
                .clicked()
            {
                output.labels.reset(&device);
            }
        } else {
            ui.label("Default labels").on_hover_text(
                "Stereo: L R; 6 channels: 5.1; 8 channels: 7.1, in the host's usual order. \
                 Change any to set your own.",
            );
        }
    });
    let role_label = |role: Option<Id>| match role {
        Some(id) => format!("{} ({})", id.short_name(), id.long_name()),
        None => "—".to_owned(),
    };
    super::config::grid("output_labels_grid", 3).show(ui, |ui| {
        for (index, &role) in roles.iter().enumerate() {
            let testing = test_output == Some(index);
            if ui
                .selectable_label(testing, if testing { "⏹" } else { "⏵" })
                .on_hover_text(format!(
                    "{} pink noise on this output only ({} dBFS, plus the master gain). Stops \
                     playback.",
                    if testing { "Stop the" } else { "Play" },
                    crate::playback::test_signal::LEVEL_DB
                ))
                .clicked()
            {
                new_test_output = (!testing).then_some(index);
            }
            ui.label(format!("Output {}", index + 1));
            let mut chosen = role;
            combo(&format!("output_label_{index}"), role_label(role)).show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, role_label(None));
                for id in Id::iter() {
                    ui.selectable_value(&mut chosen, Some(id), role_label(Some(id)))
                        .on_hover_text("A role is on one output; another output with it loses it");
                }
            });
            if chosen != role {
                output.set_label(nr_outputs, index, chosen);
            }
            ui.end_row();
        }
    });
    if new_test_output != test_output {
        model
            .actions
            .push(crate::model::action::Action::SetTestOutput(new_test_output));
    }
    if downmix_outputs(&roles).1 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "No outputs labelled L and R: playback is stereo on outputs 1 and 2.",
        );
    }
}

fn combo(id: &str, selected: String) -> egui::ComboBox {
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(COMBO_WIDTH)
        .wrap_mode(egui::TextWrapMode::Truncate)
}

fn device_settings(
    ui: &mut egui::Ui,
    model: &mut Model,
    output: &mut OutputConfig,
    cache: &mut Option<DeviceCache>,
) {
    if cache
        .as_ref()
        .is_none_or(|c| c.host.as_deref() != output.host.as_deref())
    {
        *cache = Some(DeviceCache::load(output.host.as_deref()));
    }
    let cache_ref = cache.as_ref().expect("loaded above");
    let list = match &cache_ref.list {
        Ok(list) => list,
        Err(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            if ui.button("Refresh").clicked() {
                *cache = Some(DeviceCache::load(output.host.as_deref()));
            }
            return;
        }
    };
    // Many ALSA devices share a name (hw:, plughw:, front: ... of one card): add the id then.
    let label_of = |device: &output::DeviceInfo| {
        if list
            .devices
            .iter()
            .filter(|d| d.name == device.name)
            .count()
            > 1
        {
            format!("{} ({})", device.name, device.id)
        } else {
            device.name.clone()
        }
    };
    let name_of = |id: &str| list.devices.iter().find(|d| d.id == id).map(label_of);
    let default_label = format!(
        "System default ({})",
        list.default_id
            .as_deref()
            .and_then(name_of)
            .unwrap_or_else(|| "none".to_owned())
    );
    // What the selected device offers; the default device when none is selected.
    let device = output
        .device
        .as_deref()
        .or(list.default_id.as_deref())
        .and_then(|id| list.devices.iter().find(|d| d.id == id));
    let rates = device.map_or(output::COMMON_RATES.to_vec(), |d| d.rates.clone());
    let max_channels = device.map_or(8, |d| d.max_channels.min(MAX_CHANNELS_OFFERED));
    let buffer_range = device.and_then(|d| d.buffer_range);
    let hosts = output::host_names();
    // The browser has one output: no host or device to choose.
    let choose_device = !cfg!(target_arch = "wasm32");
    let mut refresh = false;
    let mut host_changed = false;

    egui::Grid::new("audio_output_grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            if choose_device {
                ui.label("Host");
                let default_host = format!("Default ({})", hosts.first().copied().unwrap_or("?"));
                combo(
                    "audio_host",
                    output.host.clone().unwrap_or_else(|| default_host.clone()),
                )
                .show_ui(ui, |ui| {
                    host_changed |= ui
                        .selectable_value(&mut output.host, None, default_host)
                        .changed();
                    for host in &hosts {
                        host_changed |= ui
                            .selectable_value(&mut output.host, Some((*host).to_owned()), *host)
                            .changed();
                    }
                });
                ui.end_row();

                ui.label("Device");
                ui.horizontal(|ui| {
                    let selected = match &output.device {
                        None => default_label.clone(),
                        Some(id) => name_of(id).unwrap_or_else(|| format!("{id} (not found)")),
                    };
                    combo("audio_device", selected.clone())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut output.device, None, default_label);
                            for device in &list.devices {
                                ui.selectable_value(
                                    &mut output.device,
                                    Some(device.id.clone()),
                                    label_of(device),
                                )
                                .on_hover_text(&device.id);
                            }
                        })
                        .response
                        .on_hover_text(selected);
                    refresh = ui
                        .button("⟳")
                        .on_hover_text("List the devices again (e.g. after plugging one in)")
                        .clicked();
                });
                ui.end_row();
            }

            ui.label("Sample rate").on_hover_text(
                "Follow the file: the device opens at the clicked track's rate when it can. \
                 Files at other rates are resampled.",
            );
            let rate_label = |rate: OutputRate| match rate {
                OutputRate::FollowFile => "Follow the file".to_owned(),
                OutputRate::Fixed(rate) => format!("{rate} Hz"),
            };
            combo("audio_rate", rate_label(output.sample_rate)).show_ui(ui, |ui| {
                for rate in std::iter::once(OutputRate::FollowFile)
                    .chain(rates.iter().map(|&r| OutputRate::Fixed(r)))
                {
                    ui.selectable_value(&mut output.sample_rate, rate, rate_label(rate));
                }
            });
            ui.end_row();

            ui.label("Channels").on_hover_text(format!(
                "Output channels to open, up to the {max_channels} the device offers; default \
                 2. Playback is downmixed onto the labelled outputs (see Outputs); unlabelled \
                 outputs are silent."
            ));
            // Stereo is stored as no choice, so the default can stay stereo.
            let mut channels = output.channels.unwrap_or(STEREO);
            combo("audio_channels", channels.to_string()).show_ui(ui, |ui| {
                for n in 1..=max_channels.max(STEREO) {
                    ui.selectable_value(&mut channels, n, n.to_string());
                }
            });
            output.channels = (channels != STEREO).then_some(channels);
            ui.end_row();

            // Buffer times at the rate the device runs at: the fixed rate, else the open
            // stream's rate (it follows the file), else 48 kHz as an example.
            let rate = match output.sample_rate {
                OutputRate::Fixed(rate) => rate,
                OutputRate::FollowFile => model.playback.stream_sample_rate().unwrap_or(48_000),
            };
            ui.label("Buffer").on_hover_text(format!(
                "Device buffer, times at {rate} Hz. Smaller reacts quicker but may drop out \
                 (crackles). The default is about 21 ms, twice that for rates that are not a \
                 multiple of 48 kHz (44.1, 88.2 kHz): measured clean on PipeWire."
            ));
            let ms = |frames: u32| f64::from(frames) * 1000.0 / f64::from(rate);
            let buffer_label = |frames: Option<u32>| match frames {
                None => {
                    // As the stream opens it: within the device's range (in Firefox's
                    // AudioWorklet that is 128 frames only).
                    let default = buffer_range.map_or(output::buffer_frames(rate), |(min, max)| {
                        output::buffer_frames(rate).clamp(min, max)
                    });
                    format!("Default ({default}, {:.1} ms)", ms(default))
                }
                Some(frames) => format!("{frames} ({:.1} ms)", ms(frames)),
            };
            combo("audio_buffer", buffer_label(output.buffer_frames)).show_ui(ui, |ui| {
                ui.selectable_value(&mut output.buffer_frames, None, buffer_label(None));
                for frames in (6..=14).map(|p| 1u32 << p) {
                    if buffer_range.is_some_and(|(min, max)| frames < min || frames > max) {
                        continue;
                    }
                    ui.selectable_value(
                        &mut output.buffer_frames,
                        Some(frames),
                        buffer_label(Some(frames)),
                    );
                }
            });
            ui.end_row();
        });

    if host_changed {
        // Device ids belong to a host.
        output.device = None;
    }
    match model.playback.stream_description() {
        Some(description) => {
            ui.label(format!("Open: {description}"));
            let xruns = model.playback.xruns().unwrap_or(0);
            let text = format!("Dropouts since opened: {xruns}");
            if xruns > 0 {
                ui.colored_label(ui.visuals().warn_fg_color, text)
                    .on_hover_text("Buffer underruns (crackles). A larger buffer usually helps.");
            } else {
                ui.label(text);
            }
        }
        None => {
            ui.weak("Not open; opens on play");
        }
    };
    if let Some(problem) = model.playback.problem() {
        ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ {problem}"));
    }
    if refresh {
        *cache = Some(DeviceCache::load(output.host.as_deref()));
    }
}
