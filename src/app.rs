use crate::{
    args::{self, Args},
    log::TracingCollector,
    model::{self, Action},
    view,
    wav::ReadConfig,
};
use eframe::egui;
use tracing::trace;

#[derive(Debug)]
pub struct App {
    view: view::View,

    #[allow(dead_code)]
    args: Option<Args>,

    /// The socket later `wavalyze --reuse` calls send their files to; kept to remove it on exit.
    #[cfg(not(target_arch = "wasm32"))]
    _listener: Option<crate::instance::Listener>,
}

impl Default for App {
    fn default() -> Self {
        let model = model::Model::new();
        Self {
            view: view::View::new(model, TracingCollector::default()),
            args: None,
            #[cfg(not(target_arch = "wasm32"))]
            _listener: None,
        }
    }
}

impl eframe::App for App {
    /// Called each time the UI needs repainting, which may be many times per second.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.view.ui_measured(ui.ctx(), frame);
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        // Also a change whose delayed save is not due yet.
        self.view.model_mut().save_config();
        // self.save_user_config();
        // self.model.save_to_storage(storage);
    }
}

fn handle_cli_arguments(model: &mut model::Model, args: &Args) {
    let mode = args.open_mode();
    let mut open_files = |files: &[ReadConfig]| {
        model.actions.push(Action::OpenCommandLineFiles {
            files: files.to_vec(),
            mode,
        });
    };
    match args.command {
        None => {
            trace!("No command");
            open_files(&args.files);
        }
        Some(ref command) => match command {
            args::Commands::Open { files } => {
                trace!("Open command");
                open_files(files);
            }
            args::Commands::Diff { file1, file2 } => {
                trace!("Diff command");
                model.actions.push(Action::OpenDiffFilePaths {
                    file_a: file1.clone(),
                    file_b: file2.clone(),
                });
            }
        },
    }
}

impl App {
    pub fn new_native(
        #[cfg_attr(target_arch = "wasm32", allow(unused_variables))] cc: &eframe::CreationContext<
            '_,
        >,
        args: Args,
        user_config: model::Config,
        tracing_collector: TracingCollector,
    ) -> Self {
        let mut model = model::Model::with_user_config(user_config);

        handle_cli_arguments(&mut model, &args);

        // Files from later `wavalyze --reuse` calls.
        #[cfg(not(target_arch = "wasm32"))]
        let actions_tx = model.actions_tx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let ctx = cc.egui_ctx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let listener = crate::instance::listen(move |message| {
            tracing::info!("{} files from another wavalyze call", message.files.len());
            let _ = actions_tx.send(Action::OpenCommandLineFiles {
                files: message.files,
                mode: message.mode,
            });
            ctx.request_repaint();
        });

        Self {
            view: view::View::new(model, tracing_collector),
            args: Some(args),
            #[cfg(not(target_arch = "wasm32"))]
            _listener: listener,
        }
    }

    /// Called by the JavaScript `startWebApp` export through `web::start_web_app`
    pub fn new_web(_cc: &eframe::CreationContext<'_>, tracing_collector: TracingCollector) -> Self {
        let mut model = model::Model::new();
        model.actions.push(Action::LoadDemo);
        model.actions.push(Action::ZoomToFull);
        model.actions.push(Action::SetEqualHeightLayout(true));

        Self {
            view: view::View::new(model, tracing_collector),
            args: None,
            #[cfg(not(target_arch = "wasm32"))]
            _listener: None,
        }
    }
}
