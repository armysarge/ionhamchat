//! Resume uses the receiver's durable wire length as the next offset. The
//! full original size and digest are still checked before publishing.
use super::{can_write, InFile, OutFileState, Session, SessionEnd, SessionEvent, DISK_MARGIN, MAX_FILE_CEILING};
use crate::files::Prepared;
use mc_storage::{Direction, TransferState};
use mch_protocol::payload::{Encoding, FileOffer, FileResumeAt};
use mch_protocol::{Frame, FrameType, ObjectId};
use std::path::{Path, PathBuf};
use tokio::io::AsyncSeekExt;

pub(crate) const PAUSED: &str = "resume";

pub(crate) fn path(tmp: &Path, dir: Direction, id: ObjectId) -> PathBuf {
    let prefix = if dir == Direction::In { "in" } else { "out" };
    tmp.with_file_name("file-resume").join(format!("{prefix}-{id}.wire"))
}

impl Session<'_> {
    pub(super) fn can_resume(&self) -> bool {
        !self.ping && self.negotiated(FrameType::FileOffer) && self.negotiated(FrameType::FileResumeAt)
    }

    async fn park(&mut self, dir: Direction, id: ObjectId, src: &Path, bytes: u64) -> bool {
        let dest = path(&self.cfg.tmp_dir, dir, id);
        let old = match self.store.paused_transfer(dir) {
            Ok(row) => row,
            Err(e) => {
                tracing::warn!("cannot check previous paused transfer: {e}");
                return false;
            }
        };
        let result = async {
            tokio::fs::create_dir_all(dest.parent().expect("resume folder")).await?;
            if dest != src {
                tokio::fs::rename(src, &dest).await?;
            }
            self.store
                .transfer_set_state(dir, &id.0, TransferState::Interrupted, bytes, Some(PAUSED))
                .map_err(std::io::Error::other)?;
            Ok::<_, std::io::Error>(())
        }
        .await;
        if let Err(e) = result {
            tracing::warn!("cannot save interrupted transfer {id}: {e}");
            let _ = tokio::fs::remove_file(dest).await;
            return false;
        }
        // Keep at most one parked file per direction for a station.
        if let Some(old) = old.filter(|row| row.id != id.0) {
            let _ = tokio::fs::remove_file(path(&self.cfg.tmp_dir, dir, ObjectId(old.id))).await;
            let _ = self.store.transfer_set_state(
                dir,
                &old.id,
                TransferState::Interrupted,
                old.bytes_done,
                Some("superseded"),
            );
        }
        true
    }

    pub(super) async fn interrupt_files(&mut self, resumable: bool) {
        if let Some(of) = self.out_file.take() {
            drop(of.file);
            if !(resumable
                && (of.resumed || of.state != OutFileState::Offered)
                && self.park(Direction::Out, of.id, &of.prepared.path, of.sent).await)
            {
                let _ = self.store.transfer_set_state(
                    Direction::Out,
                    &of.id.0,
                    TransferState::Interrupted,
                    of.sent,
                    Some("link"),
                );
                let _ = tokio::fs::remove_file(&of.prepared.path).await;
            }
        }
        for (_, prepared) in self.queued_files.drain(..) {
            let _ = tokio::fs::remove_file(prepared.path).await;
        }
        if let Some(mut inf) = self.in_file.take() {
            let synced = match inf.file.take() {
                Some(file) if resumable => file.sync_all().await.is_ok(),
                _ => inf.verifying,
            };
            if let Some((_, check)) = self.verify.take() {
                if !resumable || inf.cancelled {
                    // Keep shutdown independent of an outstanding disk check.
                    // The verifier owns the output path until it finishes.
                    if !inf.cancelled {
                        let _ = self.store.transfer_set_state(
                            Direction::In,
                            &inf.id.0,
                            TransferState::Interrupted,
                            inf.received,
                            Some("link"),
                        );
                    }
                    tokio::spawn(async move {
                        let _ = check.await;
                        let _ = tokio::fs::remove_file(inf.wire).await;
                        let _ = tokio::fs::remove_file(inf.out).await;
                    });
                    return;
                }
                // Do not move the wire file while the verifier is reading it.
                let _ = check.await;
            }
            let _ = tokio::fs::remove_file(&inf.out).await;
            if !(resumable
                && inf.accepted
                && !inf.cancelled
                && synced
                && self.park(Direction::In, inf.id, &inf.wire, inf.received).await)
            {
                let _ = tokio::fs::remove_file(&inf.wire).await;
                if !inf.cancelled {
                    let _ = self.store.transfer_set_state(
                        Direction::In,
                        &inf.id.0,
                        TransferState::Interrupted,
                        inf.received,
                        Some("link"),
                    );
                }
            }
        }
    }

    /// Two offers may cross after reconnect. Keep the one the receiver had
    /// to defer so it can be retried on a later call.
    pub(super) async fn pause_resumed_offer(&mut self, id: ObjectId) -> bool {
        let Some(of) = self.out_file.take_if(|of| of.id == id && of.resumed && of.state == OutFileState::Offered)
        else {
            return false;
        };
        if self.park(Direction::Out, id, &of.prepared.path, of.sent).await {
            true
        } else {
            self.out_file = Some(of);
            false
        }
    }

    pub(super) async fn resume_outgoing(&mut self) {
        if !self.can_resume() {
            return;
        }
        let Ok(Some(row)) = self.store.paused_transfer(Direction::Out) else { return };
        if row.peer != self.cfg.peer_call || (self.peer_max_file > 0 && row.size > self.peer_max_file) {
            return;
        }
        let id = ObjectId(row.id);
        let src = path(&self.cfg.tmp_dir, Direction::Out, id);
        if !tokio::fs::metadata(&src).await.is_ok_and(|meta| meta.is_file() && meta.len() == row.wire_size) {
            let _ = self.store.transfer_set_state(
                Direction::Out,
                &id.0,
                TransferState::Failed,
                row.bytes_done,
                Some("local file vanished"),
            );
            self.emit(SessionEvent::FileFailed { id, reason: "local file vanished".into() });
            return;
        }
        self.queued_files.push_front((
            id,
            Prepared {
                path: src,
                name: row.original_name,
                size: row.size,
                sha256: row.sha256,
                wire_size: row.wire_size,
                encoding: row.encoding.map(|_| Encoding::Zstd),
                shrunk: false,
                keeps_metadata: false,
                mime: None,
            },
        ));
        self.start_next_file().await;
    }

    pub(super) async fn resume_incoming(&mut self, id: ObjectId, offer: &FileOffer) -> bool {
        let Ok(Some(row)) = self.store.transfer(Direction::In, &id.0) else { return false };
        if row.peer != self.cfg.peer_call
            || row.original_name != offer.name
            || row.size != offer.size
            || row.wire_size != offer.wire_size
            || row.sha256 != offer.sha256
            || row.encoding.as_deref() != offer.encoding.map(|_| "zstd")
        {
            return false;
        }
        if row.state == TransferState::Complete {
            // The file may have been published just before the RF link fell.
            self.q_proto.push_back(Frame::empty(FrameType::FileReceipt, id));
            return true;
        }
        if row.state != TransferState::Interrupted || row.reason.as_deref() != Some(PAUSED) {
            return false;
        }
        let ours_goes = self.out_file.as_ref().is_some_and(|o| o.state != OutFileState::Offered || o.id.0 > id.0);
        if self.in_file.is_some() || ours_goes {
            self.send_reject(id, "busy");
            return true;
        }
        let wire = path(&self.cfg.tmp_dir, Direction::In, id);
        let partial = self.cfg.files_dir.join(".partial");
        let required =
            offer.size.saturating_add(offer.wire_size.saturating_sub(row.bytes_done)).saturating_add(DISK_MARGIN);
        if offer.size > self.cfg.max_file.min(MAX_FILE_CEILING)
            || !can_write(&partial, id)
            || self.cfg.free_space.of(&self.cfg.files_dir).map_or(true, |n| n < required)
        {
            self.send_reject(id, "no space");
            return true;
        }
        let opened = async {
            let mut file = tokio::fs::OpenOptions::new().write(true).open(&wire).await?;
            if row.bytes_done > offer.wire_size || file.metadata().await?.len() != row.bytes_done {
                return Err(std::io::Error::other("saved length changed"));
            }
            file.seek(std::io::SeekFrom::Start(row.bytes_done)).await?;
            Ok::<_, std::io::Error>(file)
        }
        .await;
        let Ok(file) = opened else {
            self.send_reject(id, "partial unavailable");
            return true;
        };
        self.in_file = Some(InFile {
            id,
            name: offer.name.clone(),
            size: offer.size,
            wire_size: offer.wire_size,
            encoding: offer.encoding,
            sha256: offer.sha256.clone(),
            received: row.bytes_done,
            wire,
            out: partial.join(format!("{id}.part")),
            file: Some(file),
            accepted: true,
            deadline: tokio::time::Instant::now() + self.cfg.offer_timeout,
            extended: false,
            verifying: false,
            cancelled: false,
        });
        let chunk = self.agreed_chunk();
        let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Receiving, row.bytes_done, Some(""));
        self.q_proto.push_back(FileResumeAt { offset: row.bytes_done, chunk }.to_frame(id));
        self.emit(SessionEvent::FileProgress { id, bytes: row.bytes_done, total: offer.wire_size });
        tracing::info!(%id, offset = row.bytes_done, "resuming incoming file");
        true
    }

    pub(super) async fn accept_outgoing(
        &mut self,
        id: ObjectId,
        chunk: u32,
        offset: u64,
        resume: bool,
    ) -> Result<(), SessionEnd> {
        let Some(of) = self.out_file.as_mut().filter(|o| o.id == id && o.state == OutFileState::Offered) else {
            // The peer's yes may cross our cancel: no reason to end the link.
            let ours = self.store.transfer(Direction::Out, &id.0).ok().flatten().is_some();
            if ours && self.out_file.as_ref().is_none_or(|o| o.id != id) {
                let _ = self.store.log_event("file", &format!("late acceptance of transfer {id}"));
                return Ok(());
            }
            return Err(SessionEnd::Protocol("file acceptance for no pending offer".into()));
        };
        if resume && (!of.resumed || offset > of.size) {
            return Err(SessionEnd::Protocol("invalid file resume offset".into()));
        }
        of.chunk = (chunk as usize).min(mch_protocol::MAX_CHUNK_DATA).min(self.cfg.chunk as usize);
        let opened = async {
            let mut file = tokio::fs::File::open(&of.prepared.path).await?;
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            Ok::<_, std::io::Error>(file)
        }
        .await;
        match opened {
            Ok(file) => {
                of.file = Some(file);
                of.sent = offset;
                of.state = OutFileState::Sending;
                let _ = self.store.transfer_set_state(Direction::Out, &id.0, TransferState::Sending, offset, None);
                if resume {
                    tracing::info!(%id, offset, "resuming outgoing file");
                    let total = of.size;
                    self.emit(SessionEvent::FileProgress { id, bytes: offset, total });
                }
            }
            Err(_) => {
                self.fail_out_file(id, "local file vanished");
                self.start_next_file().await;
            }
        }
        Ok(())
    }
}
