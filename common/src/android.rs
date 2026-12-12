//! Installed fork identity is distinct from the retained Kotlin namespace.
pub const PACKAGE: &str = "io.github.geraldo_netto.blent";

pub enum Component {
    MainActivity,
    TokenActivity,
    TokenReceiver,
    CodecReportReceiver,
    AudioReceiver,
    CameraReceiver,
}
impl Component {
    pub fn adb_name(&self) -> String {
        let class = match self {
            Self::MainActivity => "MainActivity",
            Self::TokenActivity => "TokenActivity",
            Self::TokenReceiver => "TokenReceiver",
            Self::AudioReceiver => "AudioReceiver",
            Self::CameraReceiver => "CameraReceiver",
            Self::CodecReportReceiver => "CodecReportReceiver",
        };
        format!("{PACKAGE}/com.blent.{class}")
    }
    /// A media caller appends only validated hexadecimal and typed values.
    pub fn command(&self) -> String {
        let verb = match self {
            Self::MainActivity | Self::TokenActivity => "start",
            _ => "broadcast",
        };
        format!("am {verb} -n {}", self.adb_name())
    }
}

/// Commands travel over ADB stdin, so the token never enters host argv.
pub fn app_launch_command(token: Option<&str>) -> String {
    let component = if token.is_some() {
        Component::TokenActivity
    } else {
        Component::MainActivity
    };
    attachment_command(component, token)
}

pub fn token_delivery_command(token: Option<&str>) -> String {
    attachment_command(Component::TokenReceiver, token)
}

fn attachment_command(component: Component, token: Option<&str>) -> String {
    let mut command = component.command();
    if let Some(token) = token {
        command.push_str(" --es token ");
        command.push_str(token);
    }
    command.push_str(" >/dev/null 2>&1; exit\n");
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t250_fork_components_keep_original_class_namespace() {
        for (component, class) in [
            (Component::MainActivity, "MainActivity"),
            (Component::TokenActivity, "TokenActivity"),
            (Component::TokenReceiver, "TokenReceiver"),
            (Component::AudioReceiver, "AudioReceiver"),
            (Component::CameraReceiver, "CameraReceiver"),
            (Component::CodecReportReceiver, "CodecReportReceiver"),
        ] {
            assert_eq!(
                component.adb_name(),
                format!("io.github.geraldo_netto.blent/com.blent.{class}")
            );
        }
    }

    #[test]
    fn t2150_attachment_commands_preserve_the_activity_receiver_and_shell_termination() {
        let cases = [
            (app_launch_command(None), "start", "MainActivity", ""),
            (
                app_launch_command(Some("ab")),
                "start",
                "TokenActivity",
                " --es token ab",
            ),
            (
                token_delivery_command(None),
                "broadcast",
                "TokenReceiver",
                "",
            ),
            (
                token_delivery_command(Some("ab")),
                "broadcast",
                "TokenReceiver",
                " --es token ab",
            ),
        ];
        for (command, verb, class, extras) in cases {
            assert_eq!(command, format!("am {verb} -n io.github.geraldo_netto.blent/com.blent.{class}{extras} >/dev/null 2>&1; exit\n"));
        }
    }
}
