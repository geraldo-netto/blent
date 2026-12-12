//! Linux user directories. Location queries never create filesystem state.
use anyhow::{Context, Result};
use std::path::PathBuf;

fn absolute_variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn config_home() -> Result<PathBuf> {
    absolute_variable("XDG_CONFIG_HOME")
        .or_else(|| absolute_variable("HOME").map(|home| home.join(".config")))
        .context("configuration needs an absolute XDG_CONFIG_HOME or HOME")
}

pub fn data_dir() -> Result<PathBuf> {
    absolute_variable("HOME")
        .map(|home| home.join(".local/share/blent"))
        .context("data location needs an absolute HOME")
}
