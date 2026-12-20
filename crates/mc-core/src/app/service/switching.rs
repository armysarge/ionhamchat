//! A modem is a connection choice within a station. The station's ID owns
//! its conversations, drafts and outbox. No database copying is needed.
use super::{conflict, storage, App, AppError, ModemTarget, StationProfile};
use crate::app::rig::{Activity, RigPttView};

fn key(id: &str) -> String {
    format!("station.modems.{id}")
}

impl App {
    /// Check before writing settings or invalidating the old task. Radio and
    /// modem PTT are independent, including the tail after a disconnect.
    pub(super) fn require_idle_station(&self) -> Result<(), AppError> {
        let keyed = self.rig.policy.mercury_keyed() || self.rig.policy.rig_ptt() == RigPttView::On;
        let busy = self.activity() != Activity::Idle;
        if keyed || busy || self.rig.tune.active || self.broadcasts.busy() || self.session.is_some() {
            return Err(conflict(
                "Finish the call or transmission and wait for PTT to release before switching.".into(),
            ));
        }
        Ok(())
    }

    fn saved_modems(&self, id: &str) -> Result<Vec<ModemTarget>, AppError> {
        let Some(raw) = self.store.setting(&key(id)).map_err(storage)? else { return Ok(Vec::new()) };
        serde_json::from_str(&raw).map_err(|e| AppError::Internal { message: e.to_string() })
    }

    pub(super) fn remember_modem(&mut self, p: &StationProfile, next: &ModemTarget) -> Result<(), AppError> {
        if matches!(p.modem, ModemTarget::Simulator) || matches!(next, ModemTarget::Simulator) {
            return Err(conflict("Use a separate station for the simulator".into()));
        }
        if self.encryption_on(&p.id) && !next.capabilities().encryption {
            return Err(conflict("Link encryption is enabled and the selected modem cannot provide it.".into()));
        }
        // Keep the last configuration of each type. Save the previous choice
        // first so even an interrupted profile write cannot lose that setup.
        let mut saved = self.saved_modems(&p.id)?;
        saved.retain(|m| std::mem::discriminant(m) != std::mem::discriminant(&p.modem));
        saved.push(p.modem.clone());
        let encoded = serde_json::to_string(&saved).map_err(|e| AppError::Internal { message: e.to_string() })?;
        self.store.set_setting(&key(&p.id), &encoded).map_err(storage)
    }

    pub(super) fn forget_modems(&mut self, id: &str) {
        if let Err(e) = self.store.delete_setting(&key(id)) {
            tracing::warn!("could not remove saved modem settings: {e}");
        }
    }

    pub(super) fn station_modems(
        &self,
        profiles: &[StationProfile],
        active: Option<&str>,
    ) -> Result<Vec<ModemTarget>, AppError> {
        let Some(p) = profiles.iter().find(|p| Some(p.id.as_str()) == active) else { return Ok(Vec::new()) };
        if p.modem == ModemTarget::Simulator {
            return Ok(Vec::new());
        }
        let mut choices = vec![p.modem.clone()];
        let saved = self.saved_modems(&p.id)?;
        // Existing installations may have one profile per modem. Offer their
        // connection details without importing the other station's data.
        let others = profiles.iter().filter(|q| q.callsign == p.callsign && q.lab == p.lab).map(|q| &q.modem);
        for modem in saved.iter().chain(others) {
            if *modem != ModemTarget::Simulator && !choices.contains(modem) {
                choices.push(modem.clone());
            }
        }
        Ok(choices)
    }
}
