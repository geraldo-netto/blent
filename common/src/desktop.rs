//! Desktop session kind, parsed from freedesktop session variables. Adapters,
//! diagnostics and settings share it (T2118).
pub const MANUAL_MAPPING: &str =
    "Automatic input mapping is unavailable on this desktop. Use manual mapping in your compositor's input/output settings if supported.";

#[cfg(target_os = "linux")]
pub const KSCREEN_DOCTOR: &str = "kscreen-doctor";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    KdeWayland,
    X11,
    CinnamonX11,
    Other,
}

impl Desktop {
    pub fn current() -> Self {
        Self::detect(
            &std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            &std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
        )
    }

    pub fn detect(desktops: &str, session: &str) -> Self {
        if session.eq_ignore_ascii_case("x11") {
            if desktops.split(':').any(|name| {
                name.eq_ignore_ascii_case("cinnamon") || name.eq_ignore_ascii_case("x-cinnamon")
            }) {
                Self::CinnamonX11
            } else {
                Self::X11
            }
        } else if session.eq_ignore_ascii_case("wayland")
            && desktops
                .split(':')
                .any(|desktop| desktop.eq_ignore_ascii_case("KDE"))
        {
            Self::KdeWayland
        } else {
            Self::Other
        }
    }

    /// T2118: only KDE Plasma Wayland applies the configured Position
    /// (through KScreen); other desktops keep their own placement.
    pub fn applies_position(self) -> bool {
        self == Self::KdeWayland
    }

    pub fn position_adapter_available(self) -> bool {
        #[cfg(all(target_os = "linux", feature = "platform"))]
        return self.applies_position() && crate::linux::programs::command_exists(KSCREEN_DOCTOR);
        #[cfg(not(all(target_os = "linux", feature = "platform")))]
        false
    }

    pub fn is_x11(self) -> bool {
        matches!(self, Self::X11 | Self::CinnamonX11)
    }

    /// T2129: the host draws its own pointer overlay only on X11 sessions;
    /// elsewhere the compositor keeps its cursor and the setting has no effect.
    pub fn draws_cursor(self) -> bool {
        self.is_x11()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2118_only_kde_wayland_applies_position() {
        for (desktops, session, kind) in [
            ("KDE", "wayland", Desktop::KdeWayland),
            ("Plasma:kde", "Wayland", Desktop::KdeWayland),
            ("X-Cinnamon", "x11", Desktop::CinnamonX11),
            ("KDE", "x11", Desktop::X11),
            ("GNOME", "wayland", Desktop::Other),
            ("KDEX", "wayland", Desktop::Other),
            ("", "", Desktop::Other),
            ("KDE", "tty", Desktop::Other),
        ] {
            let detected = Desktop::detect(desktops, session);
            assert_eq!(detected, kind, "{desktops} {session}");
            assert_eq!(detected.applies_position(), kind == Desktop::KdeWayland);
            assert_eq!(
                detected.draws_cursor(),
                matches!(kind, Desktop::X11 | Desktop::CinnamonX11)
            );
        }
    }
}

#[cfg(all(test, target_os = "linux", not(feature = "platform")))]
#[test]
fn t2185_portable_build_has_no_native_placement_adapter() {
    assert!(!Desktop::KdeWayland.position_adapter_available());
}
