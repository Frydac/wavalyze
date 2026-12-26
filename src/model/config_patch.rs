//! A change of settings as data: the settings that changed and their new values, found by
//! comparing two configs as TOML values. Views edit a copy of the config and send the patch as
//! [`super::Action::ChangeConfig`]; applied to the current config, patches made from the same
//! copy in one frame do not undo each other. A patch also reads well in a log.

use std::{fmt, time::Duration};

use toml::Value;
use web_time::Instant;

use super::{Config, Model};

/// How long after the last change the config is saved, so a drag saves once.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// One changed setting: its path through the config's tables, and its new value (`None`: the
/// key is gone, e.g. an entry removed from a map, or an option set to none).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigChange {
    pub path: Vec<String>,
    pub value: Option<Value>,
}

/// The settings that differ between two configs, see [`Self::diff`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigPatch {
    pub changes: Vec<ConfigChange>,
}

impl ConfigPatch {
    /// The changes that turn `before` into `after`. Tables are compared key by key; any other
    /// value (also an array) changes as a whole.
    pub fn diff(before: &Config, after: &Config) -> anyhow::Result<Self> {
        let mut changes = Vec::new();
        diff_values(
            &mut Vec::new(),
            Some(&Value::try_from(before)?),
            Some(&Value::try_from(after)?),
            &mut changes,
        );
        Ok(Self { changes })
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// `config` with the changes applied. A change whose parent table is missing creates it.
    pub fn apply(&self, config: &Config) -> anyhow::Result<Config> {
        let mut value = Value::try_from(config)?;
        for change in &self.changes {
            set(&mut value, &change.path, change.value.clone());
        }
        Ok(value.try_into()?)
    }
}

fn diff_values(
    path: &mut Vec<String>,
    before: Option<&Value>,
    after: Option<&Value>,
    changes: &mut Vec<ConfigChange>,
) {
    match (before, after) {
        (Some(Value::Table(before)), Some(Value::Table(after))) => {
            let keys = before
                .keys()
                .chain(after.keys().filter(|k| !before.contains_key(*k)));
            for key in keys {
                path.push(key.clone());
                diff_values(path, before.get(key), after.get(key), changes);
                path.pop();
            }
        }
        (before, after) if before != after => changes.push(ConfigChange {
            path: path.clone(),
            value: after.cloned(),
        }),
        _ => {}
    }
}

fn set(root: &mut Value, path: &[String], value: Option<Value>) {
    let Some((last, parents)) = path.split_last() else {
        if let Some(value) = value {
            *root = value;
        }
        return;
    };
    let mut table = root;
    for key in parents {
        let Value::Table(t) = table else {
            return;
        };
        table = t
            .entry(key.clone())
            .or_insert_with(|| Value::Table(Default::default()));
    }
    let Value::Table(t) = table else {
        return;
    };
    match value {
        Some(value) => {
            t.insert(last.clone(), value);
        }
        None => {
            t.remove(last);
        }
    }
}

/// A path as dotted keys, quoting keys that are not plain words (e.g. `playback.downmix_overrides.
/// "L R".` ...).
pub fn path_text(path: &[String]) -> String {
    path.iter()
        .map(|key| {
            if !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                key.clone()
            } else {
                format!("{key:?}")
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The value at `path` in `config`, for logging what a change replaced.
pub fn value_at(config: &Config, path: &[String]) -> Option<Value> {
    let mut value = Value::try_from(config).ok()?;
    for key in path {
        value = value.as_table_mut()?.remove(key)?;
    }
    Some(value)
}

/// A value as TOML shows it inline; "none" for a missing one.
pub fn value_text(value: Option<&Value>) -> String {
    value.map_or_else(|| "none".to_owned(), ToString::to_string)
}

impl fmt::Display for ConfigPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, change) in self.changes.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(
                f,
                "{} = {}",
                path_text(&change.path),
                value_text(change.value.as_ref())
            )?;
        }
        Ok(())
    }
}

/// The config as last saved, and when the next save is due.
#[derive(Debug)]
pub struct ConfigSaving {
    saved: Config,
    due: Option<Instant>,
}

impl ConfigSaving {
    pub fn new(saved: Config) -> Self {
        Self { saved, due: None }
    }
}

impl Model {
    /// Apply a change of settings (see [`super::Action::ChangeConfig`]) and save it soon.
    pub fn change_config(&mut self, patch: &ConfigPatch) {
        let config = match patch.apply(&self.user_config) {
            Ok(config) => config,
            Err(e) => {
                tracing::warn!("Settings change {patch} not applied: {e:#}");
                return;
            }
        };
        for change in &patch.changes {
            tracing::debug!(
                "Setting {}: {} -> {}",
                path_text(&change.path),
                value_text(value_at(&self.user_config, &change.path).as_ref()),
                value_text(change.value.as_ref())
            );
        }
        if config != self.user_config {
            self.user_config = config;
            self.config_changed();
        }
    }

    /// The config changed: save it once no change came for a moment.
    pub fn config_changed(&mut self) {
        self.config_saving.due = Some(Instant::now() + SAVE_DELAY);
    }

    /// Save the config when a save is due, logging what changed since the last save. Returns
    /// how long until a save is due, to wake up then.
    pub fn save_config_if_due(&mut self) -> Option<Duration> {
        let due = self.config_saving.due?;
        let now = Instant::now();
        if now < due {
            return Some(due - now);
        }
        self.save_config();
        None
    }

    /// Save the config now, logging what changed since the last save.
    pub fn save_config(&mut self) {
        self.config_saving.due = None;
        if self.user_config == self.config_saving.saved {
            return;
        }
        match ConfigPatch::diff(&self.config_saving.saved, &self.user_config) {
            Ok(patch) => tracing::info!("Settings changed: {patch}"),
            Err(e) => tracing::warn!("Settings changed (not shown: {e:#})"),
        }
        self.user_config.save_to_storage();
        self.config_saving.saved = self.user_config.clone();
    }
}

#[cfg(test)]
#[path = "config_patch_tests.rs"]
mod tests;
