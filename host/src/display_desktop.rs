//! Linux session capabilities and display adapter selection.
use std::ffi::OsStr;

use blent_config::{commands::AsyncCommandExt, desktop::Desktop};

/// An observed display output. The source owns its snapshot-local identifier.
#[derive(Clone, Debug)]
pub struct DisplayOutput {
    /// An absent or unrepresentable ID permits observation only.
    pub id: Option<u32>,
    pub name: Option<String>,
    pub enabled: bool,
    pub primary: bool,
    pub position: Option<(i64, i64)>,
    pub pixel_size: (i64, i64),
    pub scale: f64,
    pub icc_profile: String,
}

impl DisplayOutput {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DisplayAdapter {
    X11,
    Wayland,
    Unavailable,
}

impl From<Desktop> for DisplayAdapter {
    fn from(desktop: Desktop) -> Self {
        match desktop {
            Desktop::X11 | Desktop::CinnamonX11 => Self::X11,
            Desktop::Wayland => Self::Wayland,
            Desktop::Other => Self::Unavailable,
        }
    }
}

impl DisplayAdapter {
    pub async fn listing(self) -> Option<String> {
        match self {
            Self::X11 => x11_listing().await,
            Self::Wayland => crate::kscreen::listing().await,
            Self::Unavailable => None,
        }
    }

    pub async fn place(
        self,
        connectors: &[String],
        position: crate::config::Position,
        program: &OsStr,
    ) {
        if self != Self::Wayland {
            return;
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let executable = program
            .to_str()
            .and_then(|name| blent_config::linux::programs::find_in(name, &path));
        let Some(executable) = executable else {
            tracing::warn!("Automatic placement unavailable without kscreen-doctor");
            return;
        };
        crate::kscreen::place(connectors, position, executable.as_os_str()).await;
    }

    pub async fn inventory(self, program: &OsStr) -> Inventory {
        if self != Self::Wayland {
            return Inventory::Unavailable;
        }
        match crate::kscreen::diagnostic_inventory(program).await {
            Ok(Some(outputs)) => Inventory::Available(outputs),
            Err(crate::kscreen::ParseError::InvalidJson) => Inventory::Malformed,
            Ok(None) | Err(crate::kscreen::ParseError::MissingOutputs) => Inventory::Unavailable,
        }
    }
}

/// Structured mode and colour profile information where an adapter provides it.
pub enum Inventory {
    Available(Vec<DisplayOutput>),
    Malformed,
    Unavailable,
}

async fn x11_listing() -> Option<String> {
    let output = tokio::process::Command::new("xrandr")
        .args(["--current", "--query"])
        .output_bounded()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}
