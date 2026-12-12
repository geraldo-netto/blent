//! Owns the editable configuration, its saved baseline and the outstanding save.
use crate::{
    draft_scope, restart_daemon, settings, workspace_style, App, FeedbackArea, Status, Tab,
};
use blent_config::{model::FileConfig, storage::ConfigStore};
use eframe::egui;
use std::time::Instant;

pub(super) struct Draft {
    pub(super) edited: FileConfig,
    pub(super) saved: FileConfig,
    scope: draft_scope::Scope,
    warning: Option<String>,
    pub(super) pending: Option<settings::PendingSave>,
    pub(super) observed_after: Option<Instant>,
}

enum Source<'a> {
    Disk,
    Save(&'a FileConfig),
}

impl Draft {
    pub(super) fn new(edited: FileConfig, saved: FileConfig) -> Self {
        Self {
            edited,
            saved,
            scope: Default::default(),
            warning: None,
            pending: None,
            observed_after: None,
        }
    }

    pub(super) fn has_save_warning(&self) -> bool {
        self.warning.is_some()
    }

    fn apply(&mut self, store: ConfigStore, restart: bool) {
        let restart = (restart && self.scope.restart(&self.edited, &self.saved))
            .then(|| Box::new(restart_daemon) as settings::Restart);
        self.pending = Some(settings::PendingSave::start(
            store,
            self.edited.clone(),
            self.saved.clone(),
            restart,
        ));
    }

    fn discard(&mut self) -> bool {
        let camera_changed = self.edited.camera.options != self.saved.camera.options;
        self.edited = self.saved.clone();
        camera_changed
    }

    fn poll(&mut self) -> Option<String> {
        if !self.pending.as_ref()?.is_finished() {
            return None;
        }
        let save = self.pending.take()?;
        Some(match save.finish() {
            Ok(saved) => {
                let message = saved.message();
                if saved.requires_attention() {
                    self.warning = Some(message.clone());
                }
                self.adopt(saved.config, Instant::now(), Source::Save(&saved.submitted));
                message
            }
            Err(error) => error,
        })
    }

    pub(super) fn refresh(&mut self, snapshot: Option<&crate::config_refresh::Snapshot>) {
        let Some(snapshot) = snapshot else { return };
        if self.pending.is_some()
            || self
                .observed_after
                .is_some_and(|cutoff| snapshot.started <= cutoff)
        {
            return;
        }
        if *snapshot.config == self.saved {
            self.observed_after = Some(snapshot.started);
            return;
        }
        self.adopt((*snapshot.config).clone(), snapshot.started, Source::Disk);
    }

    fn adopt(&mut self, latest: FileConfig, observed: Instant, source: Source<'_>) {
        let baseline = match source {
            Source::Disk => &self.saved,
            Source::Save(submitted) => submitted,
        };
        match self.edited.merge_edits(baseline, latest.clone()) {
            Ok(edited) => self.edited = edited,
            Err(_) if matches!(source, Source::Disk) => return,
            Err(_) => {}
        }
        self.saved = latest;
        self.observed_after = Some(observed);
    }
}

impl App {
    pub(super) fn apply(&mut self, restart: bool) {
        if self.busy() {
            return;
        }
        self.draft.apply(self.store.clone(), restart);
        self.feedback_area = FeedbackArea::Settings;
        self.message = "Saving…".into();
    }

    pub(super) fn poll_save(&mut self) {
        if let Some(message) = self.draft.poll() {
            self.message = message;
        }
    }

    pub(super) fn discard_draft(&mut self) {
        if self.draft.discard() {
            if let Some(error) = self
                .camera
                .restore_adjustments(&self.draft.edited.camera.options)
            {
                self.feedback_area = FeedbackArea::Settings;
                self.message = format!("Camera settings could not be restored: {error}");
            }
        }
    }

    pub(super) fn show_validation_error(&self, ui: &mut egui::Ui) -> bool {
        match self.draft.edited.validate() {
            Ok(()) => true,
            Err(error) => {
                ui.label(
                    egui::RichText::new(format!("{error:#}")).color(ui.visuals().error_fg_color),
                );
                false
            }
        }
    }

    pub(super) fn footer_visible(&self) -> bool {
        self.draft.has_save_warning()
            || self.draft.edited != self.draft.saved
            || self.busy()
            || self.tab.section() == Tab::Settings
    }

    pub(super) fn show_footer(&mut self, ctx: &egui::Context, status: &Status) {
        // Keep actions visible and aligned with the bounded settings page.
        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            workspace_style::content(ui, workspace_style::FORM_WIDTH, |ui| {
                self.footer_content(ui, status);
            });
        });
    }

    pub(super) fn footer_content(&mut self, ui: &mut egui::Ui, status: &Status) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui.add_space(8.0);
        let dirty = self.draft.edited != self.draft.saved;
        let valid = self.show_validation_error(ui);
        let restart = status.daemon_running
            && self
                .draft
                .scope
                .restart(&self.draft.edited, &self.draft.saved);
        self.footer_actions(ui, restart, dirty, valid);
        if restart {
            ui.small("Saving restarts display sharing for every tablet.");
        }
        if let Some(warning) = &self.draft.warning {
            ui.label(warning);
            if ui.button("Dismiss save warning").clicked() {
                if self.message == *warning {
                    self.message.clear();
                }
                self.draft.warning = None;
            }
        }
        if !self.message.is_empty() && self.draft.warning.as_ref() != Some(&self.message) {
            ui.add_space(8.0);
            self.show_feedback(ui, self.feedback_area);
        }
        ui.add_space(2.0);
    }

    fn footer_actions(&mut self, ui: &mut egui::Ui, restart: bool, dirty: bool, valid: bool) {
        ui.horizontal_wrapped(|ui| {
            let label = settings::apply_label(restart);
            if ui
                .add_enabled(dirty && valid && !self.busy(), egui::Button::new(label))
                .clicked()
            {
                self.apply(restart);
            }
            if dirty
                && ui
                    .add_enabled(!self.busy(), egui::Button::new("Discard"))
                    .clicked()
            {
                self.discard_draft();
            }
            if dirty {
                if let Some(page) = self
                    .draft
                    .scope
                    .show(ui, &self.draft.edited, &self.draft.saved)
                {
                    self.tab = page;
                }
            } else {
                self.draft.scope.clear();
            }
        });
    }
}
