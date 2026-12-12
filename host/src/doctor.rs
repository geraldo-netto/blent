//! `blent doctor` — one-shot check of everything that has to be true for the
//! pipeline to work, with an actionable hint for every failure.
//!
//! This is deliberately the first thing to run whenever the stream "is laggy
//! again". The most common cause is not the pipeline at all but orphaned
//! `evdi_helper`/`ffmpeg` processes from a previous run: several writers on the
//! shared capture FIFO interleave at pipe granularity. Diagnostics identify
//! the affected owned pipeline; capture startup retires matching processes
//! before attaching a replacement helper.

mod autostart;
mod codecs;
mod configuration;
mod desktop;
mod process_inventory;
mod report;
mod system;
mod tablet;
mod virtual_display;
use anyhow::Result;
#[cfg(test)]
pub(crate) use process_inventory::encoders_for_fifo;
use report::{section, Report};
#[cfg(test)]
mod coverage_tests;

#[cfg(test)]
mod regression_tests;

pub async fn run() -> Result<()> {
    println!("=== blent doctor ===");

    let mut r = Report::new();
    // Loaded once: every load logs a warning when it clamps a stale value, and
    // repeating that between report sections buries the report itself.
    let cfg = blent_config::storage::ConfigStore::default().load();

    section("Kernel modules");
    system::check_modules(&mut r, &cfg);

    section("Tools");
    system::check_tools(&mut r, &cfg).await;

    section("Processes");
    process_inventory::check_processes(&mut r, &cfg).await;

    section("Tablet");
    let serials = tablet::check_tablet(&mut r, &cfg).await;

    section("Virtual display");
    let outputs = virtual_display::check_virtual_display(&mut r, &cfg).await;

    section("Autostart");
    autostart::check_autostart(&mut r).await;

    section("Desktop");
    desktop::check_osk(&mut r, &cfg).await;

    section("Colour");
    for serial in &serials {
        tablet::check_colour(&mut r, Some(serial)).await;
        virtual_display::report_desktop_colour_profiles(&mut r, &outputs);
    }

    section("Configuration");
    configuration::check_version(&mut r, &cfg).await;
    configuration::check_config(&mut r, &cfg);

    println!();
    if r.failures > 0 {
        println!(
            "{} problem(s) and {} warning(s) found — fix the FAIL lines first.",
            r.failures, r.warnings
        );
    } else if r.warnings > 0 {
        println!("No blocking problems, {} warning(s).", r.warnings);
    } else {
        println!("Everything checks out.");
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod native_status_tests;

#[cfg(test)]
mod autostart_tests;
