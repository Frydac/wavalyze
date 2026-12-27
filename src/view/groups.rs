//! Left-panel "Groups" tab: every group with its show/hide checkbox, A/B tag, ◎ M S, trim and
//! its tracks (each with its own checkbox and trim). Every track is in exactly one group: its bed's, its file's, or Other.

use crate::{
    model::{Model, groups::GroupId},
    view::{track, util::add_row_label},
};

pub fn ui(ui: &mut egui::Ui, model: &mut Model) {
    ui.add_space(5.0);
    ui.heading("Groups");
    ui.add_space(5.0);

    let groups = model.groups();
    if groups.is_empty() {
        ui.label("No tracks");
        return;
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        for group in groups {
            ui.push_id(("group", group), |ui| group_row(ui, model, group));
        }
    });
}

fn group_row(ui: &mut egui::Ui, model: &mut Model, group: GroupId) {
    let track_ids = model.group_track_ids(group);
    let id = ui.make_persistent_id("group_header");
    ui.add_space(4.0);
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
        .show_header(ui, |ui| {
            super::mute_solo::visible_checkbox(ui, model, super::mute_solo::Target::Group(group));
            if let Some(accent) = accent(model, group) {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(4.0, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 2.0, accent);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                super::mute_solo::buttons(ui, model, super::mute_solo::Target::Group(group));
                super::mute_solo::ab_tag(ui, model, super::mute_solo::Target::Group(group));
                super::mute_solo::lanes_tag(ui, model, super::mute_solo::Target::Group(group));
                let name = group_name(model, group);
                add_row_label(ui, format!("{name}  ({})", track_ids.len()))
                    .on_hover_text(group_hover(model, group));
            });
        })
        .body(|ui| {
            ui.horizontal(|ui| {
                ui.label("trim:");
                super::mute_solo::gain_drag(ui, model, super::mute_solo::Target::Group(group));
            });
            for track_id in track_ids {
                // One row high: a bare right-to-left layout would take all the remaining height.
                let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        super::mute_solo::visible_checkbox(
                            ui,
                            model,
                            super::mute_solo::Target::Track(track_id),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            super::mute_solo::gain_drag(
                                ui,
                                model,
                                super::mute_solo::Target::Track(track_id),
                            );
                            let label = add_row_label(ui, track::track_label(model, track_id));
                            if let Some(hover_info) = track::header_hover_info(model, track_id) {
                                label.on_hover_ui(move |ui| hover_info.show(ui, track_id));
                            }
                        });
                    },
                );
            }
        });
}

pub fn group_name(model: &Model, group: GroupId) -> String {
    match group {
        GroupId::File(file_id) => model
            .files
            .get(file_id)
            .map(super::file::file_title)
            .unwrap_or_default(),
        GroupId::Bed(first_file) => model.bed_name(first_file),
        GroupId::Other => "Other".to_owned(),
    }
}

fn group_hover(model: &Model, group: GroupId) -> String {
    match group {
        GroupId::File(_) => "The tracks of this file".to_owned(),
        GroupId::Bed(_) => {
            let files: Vec<String> = model
                .group_file_ids(group)
                .into_iter()
                .filter_map(|file_id| model.files.get(file_id).map(super::file::file_title))
                .collect();
            format!(
                "A bed: one-channel files opened together whose names differ only in their \
                 role suffix\n\n{}",
                files.join("\n")
            )
        }
        GroupId::Other => "Tracks in no other group, such as diff tracks".to_owned(),
    }
}

/// The file colour of a file group, or of a bed's first file.
fn accent(model: &Model, group: GroupId) -> Option<egui::Color32> {
    match group {
        GroupId::File(file_id) | GroupId::Bed(file_id) => model.files.color(file_id),
        GroupId::Other => None,
    }
}
