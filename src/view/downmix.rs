//! The downmix matrix editor: input roles (rows) by the output roles of the device's labelled
//! outputs (columns), gains in dB. Dimmed cells are defaults, bright cells the user's changes;
//! only changes are saved (per output layout, see `DownmixOverrides`).

use std::time::Duration;

use crate::{
    audio::{Id, db::gain_to_db},
    model::{Action, DownmixCell, Model},
};

/// A cell at or below this shows and plays as not connected.
const OFF_DB: f32 = -60.0;
const MAX_DB: f32 = 12.0;
/// What a cell shows when not connected.
const OFF_TEXT: &str = "·";
/// A change is applied when the drag ends, or this long after the last scroll step or typed
/// value: while playing, each applied change crossfades to the new wires.
const SETTLE: Duration = Duration::from_millis(300);

/// A cell being dragged or scrolled, not applied yet.
#[derive(Debug, Clone, Copy)]
struct Pending {
    from_role: Id,
    to_role: Id,
    db: f32,
    dragging: bool,
    since: f64,
}

#[derive(Debug, Default)]
pub struct DownmixWindow {
    pub open: bool,
    all_roles: bool,
    pending: Option<Pending>,
}

impl DownmixWindow {
    pub fn ui(&mut self, ctx: &egui::Context, model: &mut Model) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("Downmix")
            .open(&mut open)
            .resizable(true)
            .default_width(480.0)
            .show(ctx, |ui| self.contents(ui, model));
        self.open = open;
        if !open {
            self.apply_pending(model, f64::INFINITY);
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui, model: &mut Model) {
        let matrix = model.downmix_matrix(self.all_roles);
        let layout: Vec<&str> = matrix
            .outputs
            .iter()
            .map(|(_, role)| role.short_name())
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label("Output layout:");
            ui.strong(if layout.is_empty() {
                "none".to_owned()
            } else {
                layout.join(" ")
            });
            ui.weak(if matrix.stream_open {
                format!("({} outputs open)", matrix.nr_outputs)
            } else {
                format!("(the {} outputs the next play opens)", matrix.nr_outputs)
            });
        });
        if matrix.fallback {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "No outputs labelled L and R: playback is stereo on outputs 1 and 2.",
            );
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.all_roles, "Show all roles")
                .on_hover_text("Off: only the roles of the open tracks, and M (mono).");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("Reset all…", |ui| {
                    ui.label(format!(
                        "Reset every change for the layout {}?",
                        layout.join(" ")
                    ));
                    if ui.button("Reset this layout").clicked() {
                        self.pending = None;
                        model.actions.push(Action::ResetDownmixLayout);
                        ui.close_menu();
                    }
                });
            });
        });
        ui.separator();
        if matrix.outputs.is_empty() {
            ui.label("No labelled outputs: label them in Settings > Playback > Outputs.");
            return;
        }

        let now = ui.input(|i| i.time);
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("downmix_matrix")
                .striped(true)
                .spacing([6.0, 3.0])
                .show(ui, |ui| {
                    ui.weak("in \\ out");
                    for &(index, role) in &matrix.outputs {
                        ui.strong(role.short_name()).on_hover_text(format!(
                            "{} (output {})",
                            role.long_name(),
                            index + 1
                        ));
                    }
                    ui.end_row();
                    for (row, &from_role) in matrix.rows.iter().enumerate() {
                        ui.strong(from_role.short_name())
                            .on_hover_text(from_role.long_name().to_owned());
                        for (column, &(_, to_role)) in matrix.outputs.iter().enumerate() {
                            let cell = matrix.cells[row][column];
                            self.cell_ui(ui, model, from_role, to_role, cell, now);
                        }
                        ui.end_row();
                    }
                });
        });
        ui.separator();
        legend(ui);
        self.apply_pending(model, now);
        if let Some(pending) = self.pending
            && !pending.dragging
        {
            ui.ctx().request_repaint_after(SETTLE);
        }
    }

    fn cell_ui(
        &mut self,
        ui: &mut egui::Ui,
        model: &mut Model,
        from_role: Id,
        to_role: Id,
        cell: DownmixCell,
        now: f64,
    ) {
        let pending = self
            .pending
            .filter(|p| p.from_role == from_role && p.to_role == to_role);
        let mut db = match pending {
            Some(pending) => pending.db,
            None => cell
                .gain
                .map_or(OFF_DB, |gain| gain_to_db(gain).max(OFF_DB)),
        };
        let changed = cell.overridden || pending.is_some();
        let color = if changed {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let response = ui
            .scope(|ui| {
                ui.visuals_mut().override_text_color = Some(color);
                ui.add_sized(
                    [52.0, ui.spacing().interact_size.y],
                    egui::DragValue::new(&mut db)
                        .speed(0.1)
                        .range(OFF_DB..=MAX_DB)
                        .custom_formatter(|db, _| {
                            if db as f32 <= OFF_DB {
                                OFF_TEXT.to_owned()
                            } else {
                                format!("{db:+.1}")
                            }
                        })
                        .custom_parser(parse_db),
                )
            })
            .inner;
        let text = |gain: Option<f32>| match gain {
            Some(gain) => format!("{:+.1} dB", gain_to_db(gain)),
            None => "not connected".to_owned(),
        };
        let response = response.on_hover_text(format!(
            "{} to {}: {} (default {}).\nDrag, scroll (Shift: finer) or type; right-click to \
             reset.",
            from_role.short_name(),
            to_role.short_name(),
            text(cell.gain),
            text(cell.default),
        ));
        let scrolled = super::util::wheel_db(ui, &response, db, OFF_DB..=MAX_DB);
        if let Some(new) = scrolled {
            db = new;
        }
        if response.changed() || scrolled.is_some() {
            self.pending = Some(Pending {
                from_role,
                to_role,
                db: (db * 10.0).round() / 10.0,
                dragging: response.dragged(),
                since: now,
            });
        } else if let Some(pending) = &mut self.pending
            && pending.from_role == from_role
            && pending.to_role == to_role
            && pending.dragging
            && !response.dragged()
        {
            pending.dragging = false;
            pending.since = now - SETTLE.as_secs_f64();
        }
        response.context_menu(|ui| {
            if ui
                .add_enabled(cell.overridden, egui::Button::new("Reset to default"))
                .on_hover_text(format!("Default: {}", text(cell.default)))
                .clicked()
            {
                self.pending = None;
                model
                    .actions
                    .push(Action::ResetDownmixCell { from_role, to_role });
                ui.close_menu();
            }
            if ui.button("Not connected").clicked() {
                self.pending = None;
                model.actions.push(Action::SetDownmixCell {
                    from_role,
                    to_role,
                    db: None,
                });
                ui.close_menu();
            }
            if ui.button("0 dB").clicked() {
                self.pending = None;
                model.actions.push(Action::SetDownmixCell {
                    from_role,
                    to_role,
                    db: Some(0.0),
                });
                ui.close_menu();
            }
        });
    }

    /// Apply the pending cell once it settled at time `now` (egui input time; infinity: at
    /// once, also mid-drag).
    fn apply_pending(&mut self, model: &mut Model, now: f64) {
        let Some(pending) = self.pending else {
            return;
        };
        let settled = !pending.dragging && now - pending.since >= SETTLE.as_secs_f64();
        if !(now.is_infinite() || settled) {
            return;
        }
        self.pending = None;
        let db = (pending.db > OFF_DB).then_some(pending.db);
        model.actions.push(Action::SetDownmixCell {
            from_role: pending.from_role,
            to_role: pending.to_role,
            db,
        });
    }
}

/// The explanation under the matrix: what the cells show, and how to change them.
fn legend(ui: &mut egui::Ui) {
    let line = |ui: &mut egui::Ui, text: &str| {
        ui.weak(format!("• {text}"));
    };
    ui.label("Cells");
    line(ui, "Dimmed: the default");
    line(ui, "Bright: your change, kept for this output layout");
    line(ui, &format!("{OFF_TEXT}: not connected"));
    ui.add_space(4.0);
    ui.label("Changing a cell");
    line(ui, "Drag or scroll (Shift: finer)");
    line(ui, "Click to type a gain in dB");
    line(
        ui,
        &format!("Down to {OFF_TEXT}, or type off: not connected"),
    );
    line(ui, "Right-click: reset to default, not connected or 0 dB");
}

/// A typed gain: a number of dB (with or without "dB"), or "off", "·" or nothing for not
/// connected.
fn parse_db(text: &str) -> Option<f64> {
    let text = text.trim();
    let lower = text.to_lowercase();
    if lower.is_empty() || lower == "off" || text == OFF_TEXT {
        return Some(f64::from(OFF_DB));
    }
    lower.trim_end_matches("db").trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_gains_parse_with_or_without_db_and_off_is_not_connected() {
        assert_eq!(parse_db("-3"), Some(-3.0));
        assert_eq!(parse_db(" +1.5 dB "), Some(1.5));
        assert_eq!(parse_db("off"), Some(f64::from(OFF_DB)));
        assert_eq!(parse_db(""), Some(f64::from(OFF_DB)));
        assert_eq!(parse_db("loud"), None);
    }
}
