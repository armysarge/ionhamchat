//! The busy detector's settings (per profile, as noise differs by station and
//! radio), and the calibration that suggests them.

use super::{conflict, storage, App};
use crate::app::busycal::{self, BusyCalFailure, BusyCalTiming, BusyCalibration, BusyTuningView};
use crate::app::contract::{AppError, CommandOk};
use crate::app::events::{AppEvent, ModemState};
use crate::profile::{FieldError, StationProfile};
use mercury_adapter::BusySettings;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

fn setting_key(profile: &str) -> String {
    format!("channel.busy_settings:{profile}")
}

/// A calibration under way; dropping it stops it.
struct Run {
    said: mpsc::Receiver<BusyCalibration>,
    task: JoinHandle<()>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct BusySide {
    timing: BusyCalTiming,
    run: Option<Run>,
    calibration: Option<BusyCalibration>,
    taken: Option<bool>,
    /// What was last published.
    shown: Option<BusyTuningView>,
}

impl BusySide {
    pub(super) fn new(timing: BusyCalTiming) -> BusySide {
        BusySide { timing, run: None, calibration: None, taken: None, shown: None }
    }

    /// What the calibration says next; never, while none runs.
    pub(super) async fn next(&mut self) -> Option<BusyCalibration> {
        match &mut self.run {
            Some(run) => run.said.recv().await,
            None => std::future::pending().await,
        }
    }
}

impl App {
    /// The profile's own settings; one Mercury would refuse (an edited
    /// database) counts as none.
    fn stored_busy_settings(&self, profile: &str) -> Option<BusySettings> {
        let json = self.store.setting(&setting_key(profile)).ok()??;
        serde_json::from_str(&json).ok().filter(|b: &BusySettings| b.problem().is_none())
    }

    /// The active station, if its modem takes the detector's settings.
    fn busy_station(&self) -> Result<StationProfile, AppError> {
        let p = self.active_profile().ok_or_else(|| conflict("no station is selected".into()))?;
        if !p.modem.capabilities().busy_control {
            return Err(conflict("Busy detection is managed by this modem".into()));
        }
        Ok(p)
    }

    pub(super) fn set_busy_settings(&mut self, settings: BusySettings) -> Result<CommandOk, AppError> {
        let p = self.busy_station()?;
        if let Some((field, message)) = settings.problem() {
            return Err(AppError::Validation { errors: vec![FieldError { field: field.into(), message }] });
        }
        let json = serde_json::to_string(&settings).map_err(|e| AppError::Internal { message: e.to_string() })?;
        self.store.set_setting(&setting_key(&p.id), &json).map_err(storage)?;
        self.modem_opts.busy_settings = Some(settings);
        self.busy.taken = None;
        if let Some(t) = &self.task {
            t.set_busy_settings(settings);
        }
        self.emit_busy_tuning();
        Ok(CommandOk::Done)
    }

    /// Mercury's answer, unless the settings have changed since.
    pub(super) fn busy_settings_answered(&mut self, settings: BusySettings, taken: bool) {
        if self.modem_opts.busy_settings != Some(settings) {
            return;
        }
        self.busy.taken = Some(taken);
        let text = if taken {
            format!(
                "Mercury took the busy settings: threshold {} dB, hysteresis {} dB, debounce {} ms, hang {} ms",
                settings.threshold_db, settings.hysteresis_db, settings.debounce_ms, settings.hang_ms
            )
        } else {
            "Mercury did not take the busy settings: it needs a newer version".to_string()
        };
        let line = self.discovery.note("busy", text);
        self.emit(line);
        self.emit_busy_tuning();
    }

    pub(super) fn start_busy_calibration(&mut self) -> Result<CommandOk, AppError> {
        self.busy_station()?;
        if !matches!(self.modem, ModemState::Ready | ModemState::Listening) || self.rig.tune.active {
            return Err(conflict("the station must be idle to measure the channel".into()));
        }
        let (tx, said) = mpsc::channel(8);
        let spectra = self.modem_opts.spectrum.0.subscribe();
        let debounce = self.modem_opts.busy_settings.unwrap_or_default().debounce_ms;
        let task = tokio::spawn(busycal::run(spectra, self.busy.timing, debounce, tx));
        self.busy.run = Some(Run { said, task });
        self.show_busy_calibration(Some(BusyCalibration::Measuring { percent: 0 }));
        Ok(CommandOk::Done)
    }

    pub(super) fn clear_busy_calibration(&mut self) -> Result<CommandOk, AppError> {
        self.busy.run = None;
        self.show_busy_calibration(None);
        Ok(CommandOk::Done)
    }

    pub(super) fn busy_calibration(&mut self, said: BusyCalibration) {
        if !matches!(said, BusyCalibration::Measuring { .. }) {
            self.busy.run = None;
        }
        self.show_busy_calibration(Some(said));
    }

    /// This station transmits, or is in a call: what is heard now is not the
    /// channel's noise.
    pub(super) fn interrupt_busy_calibration(&mut self) {
        if self.busy.run.take().is_some() {
            self.show_busy_calibration(Some(BusyCalibration::Failed { reason: BusyCalFailure::Interrupted }));
        }
    }

    pub(super) fn busy_state_changed(&mut self, before: ModemState, state: ModemState) {
        if !matches!(state, ModemState::Ready | ModemState::Listening) {
            self.interrupt_busy_calibration();
        }
        // Mercury forgets the settings: they are sent again once attached.
        if state == ModemState::Recovering && before != state && self.busy.taken.take().is_some() {
            self.emit_busy_tuning();
        }
    }

    /// Another station (or none): its settings, and no calibration of the last one's.
    pub(super) fn busy_profile_changed(&mut self, target: Option<&StationProfile>) {
        self.modem_opts.busy_settings = target.and_then(|p| self.stored_busy_settings(&p.id));
        self.busy.run = None;
        self.busy.calibration = None;
        self.busy.taken = None;
        self.emit_busy_tuning();
    }

    pub(super) fn forget_busy_settings(&mut self, profile: &str) {
        if let Err(e) = self.store.delete_setting(&setting_key(profile)) {
            tracing::warn!("could not remove the busy settings: {e}");
        }
    }

    pub(super) fn busy_tuning_view(&self) -> BusyTuningView {
        let own = self.modem_opts.busy_settings;
        BusyTuningView {
            settings: own.unwrap_or_default(),
            saved: own.is_some(),
            taken: self.busy.taken,
            calibration: self.busy.calibration.clone(),
        }
    }

    fn show_busy_calibration(&mut self, c: Option<BusyCalibration>) {
        self.busy.calibration = c;
        self.emit_busy_tuning();
    }

    /// Publish the view if it changed.
    fn emit_busy_tuning(&mut self) {
        let view = self.busy_tuning_view();
        let nothing_yet = self.busy.shown.is_none() && view == BusyTuningView::default();
        if !nothing_yet && self.busy.shown.as_ref() != Some(&view) {
            self.busy.shown = Some(view.clone());
            self.emit(AppEvent::BusyTuning { view });
        }
    }
}
