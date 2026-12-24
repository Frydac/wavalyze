#![warn(clippy::all, rust_2018_idioms)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // hide console window on Windows in release

// When compiling natively:
#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    use clap::Parser;
    use wavalyze::{self, log, model};

    let args = wavalyze::args::Args::parse();
    let tracing_collector = log::init_tracing(args.log_level.as_deref())?;
    let user_config = model::Config::load_from_storage_or_default();

    // Hand the files to the running wavalyze, if asked and there is one.
    if args.reuse_instance(user_config.opening.reuse_instance)
        && let Some(files) = args.files_to_open()
        && !files.is_empty()
    {
        let message = wavalyze::instance::OpenMessage {
            mode: args.open_mode(),
            files: files.to_vec(),
        };
        match wavalyze::instance::send_to_running(&message) {
            Ok(true) => {
                tracing::info!("Sent {} files to the running wavalyze", files.len());
                return Ok(());
            }
            Ok(false) => tracing::info!("No running wavalyze: starting one"),
            Err(e) => tracing::warn!("Sending the files to the running wavalyze: {e:#}"),
        }
    }
    let eframe_native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([480.0, 320.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(
                    &include_bytes!("../assets/icons/wavalyze_icon_bars_512@2x.png")[..],
                )
                .expect("Failed to load icon"),
            ),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "wavalyze",
        eframe_native_options,
        Box::new(move |cc| {
            Ok(Box::new(wavalyze::App::new_native(
                cc,
                args,
                user_config,
                tracing_collector,
            )))
        }),
    ) {
        tracing::error!("Error (eframe::run_native): {}", err);
        std::process::exit(1);
    }

    Ok(())
}

// When compiling to web using trunk:
#[cfg(target_arch = "wasm32")]
fn main() {}
