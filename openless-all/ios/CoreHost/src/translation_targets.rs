//! The iOS product's ordered translation choices live outside Core preferences.
use crate::{error, BackendError, BackendErrorCode};
use openless_core::language_catalog::native_language_name;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

const FILE: &str = "ios-translation-targets.json";
const LEGACY_LIST: &str = "translationTargetLanguages";
const LEGACY_SELECTION: &str = "translationTargetLanguage";

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Targets {
    pub(super) order: Vec<String>,
    pub(super) selected: String,
}

pub(super) enum Change {
    Replace(Vec<String>),
    Add(String),
    Delete(String),
    Reorder(Vec<String>),
    Select(Option<String>),
    SetLegacy(String),
}

impl Targets {
    pub(super) fn load(directory: &Path) -> Result<Self, BackendError> {
        read(&directory.join(FILE))?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| storage_error()))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(super) fn update(directory: &Path, change: Change) -> Result<Self, BackendError> {
        let mut choices = Self::load(directory)?;
        match change {
            Change::Replace(order) => {
                let order = normalize(order);
                for target in &order {
                    choices.check_addition(target)?;
                }
                if !order.contains(&choices.selected) {
                    choices.selected = order.first().cloned().unwrap_or_default();
                }
                choices.order = order;
            }
            Change::Add(target) => {
                let target = canonical(&target);
                choices.add(target)?;
            }
            Change::Delete(target) => {
                let target = canonical(&target);
                choices.order.retain(|name| name != &target);
                if !target.is_empty() && choices.selected == target {
                    choices.selected = choices.order.first().cloned().unwrap_or_default();
                }
            }
            Change::Reorder(order) => {
                let normalized = normalize(order.iter().cloned());
                if normalized.len() != order.len()
                    || normalized.len() != choices.order.len()
                    || normalized.iter().any(|name| !choices.order.contains(name))
                {
                    return Err(invalid(
                        "translation target reorder must be an exact permutation",
                    ));
                }
                choices.order = normalized;
            }
            Change::Select(target) => {
                choices.selected = match target {
                    Some(target) => {
                        let target = canonical(&target);
                        if !choices.order.contains(&target) {
                            return Err(invalid("translation target must be configured"));
                        }
                        target
                    }
                    None => String::new(),
                };
            }
            Change::SetLegacy(target) => {
                let target = target.trim().to_owned();
                if !target.is_empty() {
                    if target != choices.selected
                        && native_language_name(&target).as_deref() != Some(target.as_str())
                    {
                        return Err(invalid("choose a native language name from the shared catalog, or empty to disable"));
                    }
                    choices.add(target.clone())?;
                }
                choices.selected = target;
            }
        }
        save(&directory.join(FILE), &choices)?;
        Ok(choices)
    }

    fn check_addition(&self, target: &str) -> Result<(), BackendError> {
        if native_language_name(target).is_none() && !self.order.iter().any(|name| name == target) {
            return Err(invalid("unknown translation target"));
        }
        Ok(())
    }

    fn add(&mut self, target: String) -> Result<(), BackendError> {
        self.check_addition(&target)?;
        if self.order.is_empty() {
            self.selected.clone_from(&target);
        }
        if !self.order.contains(&target) {
            self.order.push(target);
        }
        Ok(())
    }
}

pub(super) fn migrate(directory: &Path) -> Result<(), BackendError> {
    let preferences = directory.join("preferences.json");
    let Some(bytes) = read(&preferences)? else {
        return Ok(());
    };
    // Core owns recovery of malformed shared preferences.
    let Ok(mut old) = serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&bytes)
    else {
        return Ok(());
    };
    let legacy_order = old.remove(LEGACY_LIST);
    let selected = canonical(
        old.get(LEGACY_SELECTION)
            .and_then(|v| v.as_str())
            .unwrap_or_default(),
    );
    let local = directory.join(FILE);
    if !local.exists() && (legacy_order.is_some() || !selected.is_empty()) {
        let mut order = legacy_order
            .as_ref()
            .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
            .map_or_else(|| normalize([selected.clone()]), normalize);
        if !order.is_empty() && !selected.is_empty() && !order.contains(&selected) {
            order.push(selected.clone());
        }
        let selected = if order.is_empty() {
            String::new()
        } else {
            selected
        };
        save(&local, &Targets { order, selected })?;
    }
    if legacy_order.is_some() {
        // Core preserves unknown fields across writes. Remove the retired iOS key
        // after its local replacement is durable, including on a migration retry.
        Targets::load(directory)?;
        fs::File::open(directory)
            .and_then(|file| file.sync_all())
            .map_err(|_| storage_error())?;
        save(&preferences, &old)?;
    }
    Ok(())
}

fn canonical(value: &str) -> String {
    native_language_name(value).unwrap_or_else(|| value.trim().to_owned())
}

fn normalize(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut order = Vec::new();
    for target in values {
        let target = canonical(&target);
        if !target.is_empty() && !order.contains(&target) {
            order.push(target);
        }
    }
    order
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, BackendError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(storage_error()),
    }
}

fn save(path: &Path, value: &impl Serialize) -> Result<(), BackendError> {
    let bytes = serde_json::to_vec(value).map_err(|_| storage_error())?;
    let directory = path.parent().ok_or_else(storage_error)?;
    let mut output = tempfile::NamedTempFile::new_in(directory).map_err(|_| storage_error())?;
    output.write_all(&bytes).map_err(|_| storage_error())?;
    output.as_file().sync_all().map_err(|_| storage_error())?;
    output.persist(path).map_err(|_| storage_error())?;
    Ok(())
}

fn invalid(message: &str) -> BackendError {
    error(BackendErrorCode::InvalidArgument, message)
}

fn storage_error() -> BackendError {
    error(
        BackendErrorCode::Persistence,
        "unable to access iOS translation choices",
    )
}
