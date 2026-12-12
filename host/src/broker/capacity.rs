//! Portable broker admission defaults and validated upper bounds.
//! Registrations each consume one client; default spare clients fund controls.
use super::polling;

#[derive(Clone, Copy)]
pub struct LaunchOption {
    pub long: &'static str,
    pub env: &'static str,
    pub default: usize,
    pub maximum: usize,
}

pub const INVENTORY: LaunchOption = LaunchOption {
    long: "inventory-ms",
    env: "BLENT_USB_INVENTORY_MS",
    default: polling::INVENTORY_MS,
    maximum: polling::MAX_MS,
};
pub const OBSERVATION: LaunchOption = LaunchOption {
    long: "observation-ms",
    env: "BLENT_USB_OBSERVATION_MS",
    default: polling::OBSERVATION_MS,
    maximum: polling::MAX_MS,
};
pub const CLIENTS: LaunchOption = LaunchOption {
    long: "clients",
    env: "BLENT_USB_CLIENTS",
    default: 128,
    maximum: 1024,
};
pub const LINKS: LaunchOption = LaunchOption {
    long: "links",
    env: "BLENT_USB_LINKS",
    default: 4,
    maximum: 64,
};
pub const REGISTRATIONS: LaunchOption = LaunchOption {
    long: "registrations",
    env: "BLENT_USB_REGISTRATIONS",
    default: 64,
    maximum: 1024,
};
pub const LAUNCH_OPTIONS: [LaunchOption; 5] =
    [INVENTORY, OBSERVATION, CLIENTS, LINKS, REGISTRATIONS];
