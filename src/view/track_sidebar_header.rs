use crate::model::{self, config::RULER_SLOT_WIDTH};

/// Controls for the area aligned with the per-track sidebars, above the track list.
///
/// The whole rectangle belongs to this module so more shared track controls can be added without
/// coupling them to the time ruler.
pub fn ui(ui: &mut egui::Ui, model: &mut model::Model, rect: egui::Rect) {
    let mut header_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    header_ui.set_min_size(rect.size());

    for (kind, row_rect) in super::ruler::rows(&model.user_config, rect) {
        header_ui.painter().text(
            egui::pos2(row_rect.left() + 8.0, row_rect.center().y),
            egui::Align2::LEFT_CENTER,
            kind.name(),
            egui::FontId::proportional(14.0),
            ui.visuals().text_color(),
        );
    }

    // Keep the ruler menu beside the overview, including when every ruler is hidden.
    let overview_height = super::ruler::OVERVIEW_HEIGHT.min(rect.height());
    let menu_rect = egui::Rect::from_min_max(
        egui::pos2((rect.right() - 24.0).max(rect.left()), rect.top()),
        egui::pos2(rect.right(), rect.top() + overview_height),
    );
    let mut menu_ui = header_ui.new_child(
        egui::UiBuilder::new()
            .max_rect(menu_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let response = menu_ui.button("⚙").on_hover_text("Timeline rulers");
    egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut config = model.user_config.clone();
            super::ruler::visibility_controls(ui, &mut config);
            super::push_config_change(model, &config);
        });

    // Align the skew control with the right-most per-track ruler slot and its Y zoom controls.
    let ruler_height = rect.height() - overview_height;
    if ruler_height <= 0.0 {
        return;
    }
    let slot_width = RULER_SLOT_WIDTH.min(rect.width());
    let skew_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - slot_width, rect.top() + overview_height),
        egui::vec2(slot_width, ruler_height),
    );
    let mut skew_ui = header_ui.new_child(egui::UiBuilder::new().max_rect(skew_rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
    ));
    skew_ui.spacing_mut().slider_width = (skew_rect.height() - 8.0).max(0.0);

    let mut config = model.user_config.clone();
    let response = skew_ui.add(
        egui::Slider::new(
            &mut config.value_display_scale.skew_factor,
            0.0..=model::ruler::ValueDisplayScale::MAX_SKEW_FACTOR,
        )
        .vertical()
        .step_by(0.01)
        .show_value(false),
    );
    response.on_hover_text(format!(
        "Value skew: {:.2}\nMagnifies quiet amplitudes without changing the audio.",
        config.value_display_scale.skew_factor
    ));
    super::push_config_change(model, &config);
}
