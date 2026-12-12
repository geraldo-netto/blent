//! Bounded queries for the Blent user unit. Callers interpret the exit status.
use crate::commands::{AsyncCommandExt, SyncCommandExt};
use std::io;
use std::process::{Command, Output};

const UNIT: &str = "blent.service";

pub fn action(verb: &str) -> Command {
    let mut command = Command::new("systemctl");
    command.args(["--user", verb, UNIT]);
    command
}

pub enum Query {
    LoadState,
    FragmentPath,
    Enabled,
    Active,
}

impl Query {
    fn command(self) -> Command {
        match self {
            Self::Enabled => action("is-enabled"),
            Self::Active => {
                let mut command = Command::new("systemctl");
                command.args(["--user", "is-active", "--quiet", UNIT]);
                command
            }
            Self::LoadState => Self::property("LoadState"),
            Self::FragmentPath => Self::property("FragmentPath"),
        }
    }

    fn property(name: &str) -> Command {
        let mut command = action("show");
        command.args(["-p", name, "--value"]);
        command
    }

    pub fn output(self) -> io::Result<Output> {
        self.command().output_bounded()
    }

    pub async fn output_async(self) -> io::Result<Output> {
        tokio::process::Command::from(self.command())
            .output_bounded()
            .await
    }
}
