//! The actor's side of sending contacts to logging programs: the places, what
//! is due, and what came of it.

use super::{conflict, storage, App, Reply};
use crate::app::chat;
use crate::app::contract::{AppError, CommandOk};
use crate::app::logbook::Qso;
use crate::app::logsend::{self, Done, Job, LogFailure, LogPlace, LogSent, LogTarget, MAX_TARGETS, SETTING};
use crate::profile::ModemTarget;
use mc_storage::{QsoRow, Store};
use std::collections::HashSet;
use tokio::sync::mpsc;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) struct LogSide {
    jobs: mpsc::UnboundedSender<Job>,
    /// The contacts on their way, with the place: never queued twice.
    under_way: HashSet<(String, String)>,
}

impl LogSide {
    pub(super) fn new() -> (LogSide, mpsc::UnboundedReceiver<Done>) {
        let (jobs, done) = logsend::spawn_sender(VERSION);
        (LogSide { jobs, under_way: HashSet::new() }, done)
    }
}

fn invalid(field: &str, message: impl Into<String>) -> AppError {
    AppError::Validation { errors: chat::field(field, message) }
}

/// Neither a band nor a frequency: a logging program would refuse it.
fn no_band(q: &Qso) -> bool {
    q.freq.is_none() && q.band.as_deref().is_none_or(|b| b.trim().is_empty())
}

impl App {
    pub(super) fn log_targets(&self) -> Vec<LogTarget> {
        logsend::targets_from(self.store.setting(SETTING).ok().flatten().as_deref())
    }

    fn keep_log_targets(&mut self, all: &[LogTarget]) -> Result<CommandOk, AppError> {
        let json = serde_json::to_string(all).map_err(|e| AppError::Internal { message: e.to_string() })?;
        self.store.set_setting(SETTING, &json).map_err(storage)?;
        Ok(CommandOk::Done)
    }

    /// Change the place `id`, or add one, which is on from the start.
    pub(super) fn save_log_place(&mut self, id: Option<String>, place: LogPlace) -> Result<CommandOk, AppError> {
        let place = match place {
            LogPlace::Program { format, host, port } => {
                let host = host.trim().to_string();
                if logsend::local_address(&host).is_none() {
                    return Err(invalid("host", "an address on this computer or your own network, as numbers"));
                }
                if port == 0 {
                    return Err(invalid("port", "1 to 65535"));
                }
                LogPlace::Program { format, host, port }
            }
            LogPlace::File { path } if !logsend::adif_path(&path) => {
                return Err(invalid("path", "a whole path ending in .adi or .adif"));
            }
            file => file,
        };
        let mut all = self.log_targets();
        if all.iter().any(|t| t.place == place && Some(&t.id) != id.as_ref()) {
            return Err(AppError::Refused { reason: "logging.twice", message: "contacts already go there".into() });
        }
        match id {
            Some(id) => all.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound { id })?.place = place,
            None if all.len() >= MAX_TARGETS => {
                return Err(conflict(format!("at most {MAX_TARGETS} places")));
            }
            None => all.push(LogTarget { id: uuid::Uuid::new_v4().to_string(), on: true, place }),
        }
        self.keep_log_targets(&all)
    }

    pub(super) fn switch_log_target(&mut self, id: String, on: bool) -> Result<CommandOk, AppError> {
        let mut all = self.log_targets();
        all.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound { id })?.on = on;
        self.keep_log_targets(&all)
    }

    pub(super) fn delete_log_target(&mut self, id: String) -> Result<CommandOk, AppError> {
        let mut all = self.log_targets();
        all.retain(|t| t.id != id);
        self.keep_log_targets(&all)
    }

    /// Answers from its own task: a closed port takes a moment to say so.
    pub(super) fn test_log_target(&self, id: String, reply: Reply<CommandOk>) {
        let Some(target) = self.log_targets().into_iter().find(|t| t.id == id) else {
            let _ = reply.send(Err(AppError::NotFound { id }));
            return;
        };
        tokio::spawn(async move {
            let (failure, detail) = match logsend::send(&target.place, None, VERSION, "").await {
                Ok(()) => (None, None),
                Err((f, d)) => (Some(f), d),
            };
            let _ = reply.send(Ok(CommandOk::LogTest { failure, detail }));
        });
    }

    /// Publish a changed record and, if it is final, send it on. The record as
    /// it is then.
    pub(super) fn qso_finished(&mut self, row: QsoRow) -> Qso {
        let qso = self.qso_changed(row.clone());
        self.log_contact(&row);
        match self.chat.as_ref().map(|s| s.qso_by_id(&row.id)) {
            Some(Ok(now)) => Qso::from(&now),
            _ => qso,
        }
    }

    /// A contact became final: it goes to every place that is on and has not
    /// had it.
    fn log_contact(&mut self, row: &QsoRow) {
        // A practice contact never happened on the air.
        if row.state != "final" || self.practising() {
            return;
        }
        let targets: Vec<LogTarget> = self.log_targets().into_iter().filter(|t| t.on).collect();
        self.queue_contact(row, &targets, false);
    }

    fn practising(&self) -> bool {
        self.active_profile().is_none_or(|p| matches!(p.modem, ModemTarget::Simulator))
    }

    /// Queue `row` for the `targets` that have not had it (`again`: for all of
    /// them). How many it went to.
    fn queue_contact(&mut self, row: &QsoRow, targets: &[LogTarget], again: bool) -> u32 {
        let Some(profile) = self.active_profile().map(|p| p.id) else { return 0 };
        let qso = Qso::from(row);
        let mode = self.adif_mode();
        let mut queued = 0;
        for t in targets {
            let had = qso.log_sent.iter().any(|s| s.target == t.id && s.failure.is_none());
            let key = (qso.id.clone(), t.id.clone());
            if (had && !again) || self.logging.under_way.contains(&key) {
                continue;
            }
            if no_band(&qso) {
                let sent = LogSent {
                    target: t.id.clone(),
                    failure: Some(LogFailure::NoBand),
                    detail: None,
                    at_utc: mc_storage::now_utc(),
                };
                self.log_result(Done { profile: profile.clone(), qso: qso.id.clone(), sent });
                continue;
            }
            let job = Job { profile: profile.clone(), qso: qso.clone(), target: t.clone(), mode: mode.clone() };
            if self.logging.jobs.send(job).is_ok() {
                self.logging.under_way.insert(key);
                queued += 1;
            }
        }
        queued
    }

    /// Send one final contact again, or every one that some place has not had.
    /// One that every place has had goes to all of them again: nothing tells
    /// us whether the program kept it.
    pub(super) fn send_qsos(&mut self, id: Option<String>) -> Result<CommandOk, AppError> {
        if self.practising() {
            return Err(AppError::Refused {
                reason: "logging.practice",
                message: "practice contacts are not sent".into(),
            });
        }
        let targets: Vec<LogTarget> = self.log_targets().into_iter().filter(|t| t.on).collect();
        if targets.is_empty() {
            return Err(AppError::Refused { reason: "logging.nowhere", message: "no place to send to is on".into() });
        }
        let store = self.chat_store()?;
        let (rows, again) = match id {
            Some(id) => {
                let row = store.qso_by_id(&id).map_err(|e| super::qso_error(e, &id))?;
                if row.state != "final" {
                    return Err(conflict("only a finished contact is sent".into()));
                }
                let q = Qso::from(&row);
                let all_had =
                    targets.iter().all(|t| q.log_sent.iter().any(|s| s.target == t.id && s.failure.is_none()));
                (vec![row], all_had)
            }
            None => {
                let mut rows = store.qsos(u32::MAX).map_err(storage)?;
                rows.retain(|r| r.state == "final");
                rows.reverse(); // oldest first
                (rows, false)
            }
        };
        let count = rows.iter().map(|r| self.queue_contact(r, &targets, again)).sum();
        Ok(CommandOk::QsosQueued { count })
    }

    /// Keep what came of a contact, in the station it belongs to.
    pub(super) fn log_result(&mut self, d: Done) {
        self.logging.under_way.remove(&(d.qso.clone(), d.sent.target.clone()));
        let keep = |store: &mut Store| {
            let row = store.qso_by_id(&d.qso)?;
            store.set_qso_log_sent(&d.qso, &logsend::with_sent(row.log_sent.as_deref(), d.sent.clone()))
        };
        let kept = if self.active_profile().is_some_and(|p| p.id == d.profile) {
            let Some(store) = self.chat.as_mut() else { return };
            keep(store).map(Some)
        } else {
            // The operator has moved on to another station meanwhile.
            let Some(root) = &self.modem_opts.stations_root else { return };
            let db = root.join(&d.profile).join("station.db");
            if !db.exists() {
                return;
            }
            Store::open(&db).and_then(|mut s| keep(&mut s)).map(|_| None)
        };
        match kept {
            Ok(Some(row)) => {
                self.qso_changed(row);
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("could not keep what came of sending a contact: {e}"),
        }
    }
}
