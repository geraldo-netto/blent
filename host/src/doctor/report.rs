use blent_config::commands::AsyncCommandExt;

#[derive(PartialEq)]
pub(super) enum Level {
    Ok,
    Warn,
    Fail,
}

pub(super) struct Report {
    pub(super) warnings: u32,
    pub(super) failures: u32,
    #[cfg(test)]
    pub(super) messages: std::cell::RefCell<Vec<String>>,
}

impl Report {
    pub(super) fn new() -> Self {
        Self {
            warnings: 0,
            failures: 0,
            #[cfg(test)]
            messages: Default::default(),
        }
    }

    pub(super) fn line(&mut self, level: Level, label: &str, detail: &str) {
        #[cfg(test)]
        self.messages
            .borrow_mut()
            .push(format!("{label}: {detail}"));
        let mark = match level {
            Level::Ok => "  ok  ",
            Level::Warn => " warn ",
            Level::Fail => " FAIL ",
        };
        match level {
            Level::Warn => self.warnings += 1,
            Level::Fail => self.failures += 1,
            Level::Ok => {}
        }
        if detail.is_empty() {
            println!("[{}] {}", mark, label);
        } else {
            println!("[{}] {:<34} {}", mark, label, detail);
        }
    }

    /// A remedy printed under the finding it belongs to.
    pub(super) fn hint(&self, text: &str) {
        #[cfg(test)]
        self.messages.borrow_mut().push(text.into());
        println!("         → {}", text);
    }
}

pub(super) fn section(title: &str) {
    println!("\n{}", title);
    println!("{}", "-".repeat(title.len()));
}

pub(super) async fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let out = tokio::process::Command::new(program)
        .args(args)
        .output_bounded()
        .await
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}
