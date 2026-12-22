use std::sync::{
    OnceLock,
    atomic::{AtomicU8, Ordering},
};

use anyhow::{Context, Result};
use egui_tracing::EventCollector;
use tracing::trace;
#[cfg(not(target_arch = "wasm32"))]
use tracing_subscriber::fmt;
use tracing_subscriber::{EnvFilter, Registry, prelude::*, reload};

pub type TracingCollector = EventCollector;

/// Log level for wavalyze's own messages, saved in the config (Settings > General).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Deserialize,
    serde::Serialize,
    strum_macros::EnumIter,
)]
pub enum LogLevel {
    Error,
    #[default]
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warn => "Warn",
            Self::Info => "Info",
            Self::Debug => "Debug",
            Self::Trace => "Trace",
        }
    }

    fn directive(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

/// Swaps the filter when the level setting changes.
static FILTER: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();
/// What set the level at startup (`RUST_LOG`, `--log-level`, `WAVALYZE_LOG`); it wins over the
/// setting for this run.
static OVERRIDE: OnceLock<Option<&'static str>> = OnceLock::new();
/// The level last applied from the setting (`u8::MAX`: none yet), so [`set_level`] is cheap to
/// call every frame.
static APPLIED: AtomicU8 = AtomicU8::new(u8::MAX);

/// What overrides the log level setting for this run, if anything.
pub fn level_override() -> Option<&'static str> {
    OVERRIDE.get().copied().flatten()
}

/// Apply the log level setting, unless something overrides it; does nothing when unchanged.
/// Call every frame.
pub fn set_level(level: LogLevel) {
    if level_override().is_some() || APPLIED.swap(level as u8, Ordering::Relaxed) == level as u8 {
        return;
    }
    if let Some(handle) = FILTER.get()
        && let Err(e) = handle.reload(filter_for(level.directive()))
    {
        tracing::warn!("Setting the log level: {e}");
    }
}

/// `wavalyze` at `level` (an invalid level falls back to warn), egui and eframe at warn.
fn filter_for(level: &str) -> EnvFilter {
    let wavalyze = format!("wavalyze={level}").parse().unwrap_or_else(|_| {
        eprintln!("Warning: invalid log level '{level}'. Falling back to 'warn'.");
        "wavalyze=warn".parse().expect("valid directive")
    });
    EnvFilter::default()
        .add_directive(wavalyze)
        .add_directive("egui=warn".parse().expect("valid directive"))
        .add_directive("eframe=warn".parse().expect("valid directive"))
}

/// Initializes the global tracing subscriber.
///
/// This should only be called once in the application's lifetime, typically in `main`. The
/// level comes from `RUST_LOG` (full filter syntax), else `log_level` (`--log-level`), else
/// `WAVALYZE_LOG`; any of these overrides the level setting for this run. Otherwise it starts at
/// warn until the app applies the setting with [`set_level`].
pub fn init_tracing(log_level: Option<&str>) -> Result<TracingCollector> {
    let env_log_level = std::env::var("WAVALYZE_LOG").ok();
    let rust_log_set = std::env::var_os(EnvFilter::DEFAULT_ENV).is_some();
    let overridden_by = if rust_log_set {
        Some("RUST_LOG")
    } else if log_level.is_some() {
        Some("--log-level")
    } else if env_log_level.is_some() {
        Some("WAVALYZE_LOG")
    } else {
        None
    };
    let filter = if rust_log_set {
        EnvFilter::from_default_env()
    } else {
        filter_for(log_level.or(env_log_level.as_deref()).unwrap_or("warn"))
    };
    let (filter, handle) = reload::Layer::new(filter);
    let _ = FILTER.set(handle);
    let _ = OVERRIDE.set(overridden_by);

    // The filter is global, so the in-app log viewer sees what it lets through.
    let collector = EventCollector::default().with_max_level(tracing::Level::TRACE);

    #[cfg(not(target_arch = "wasm32"))]
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .with(collector.clone());

    #[cfg(target_arch = "wasm32")]
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(collector.clone());

    tracing::subscriber::set_global_default(subscriber)
        .context("failed to set global tracing subscriber")?;

    trace!("tracing initialized!");
    Ok(collector)
}
