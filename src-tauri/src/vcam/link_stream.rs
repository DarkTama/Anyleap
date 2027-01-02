//! The camera of a phone over the link (SPEC-42), read by the pipeline's own thread: the
//! wait for the tap, the packets and the receipts.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyleap_proto::video::{read_packet, CameraWant, Packet, Receipts};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::task::AbortHandle;
use tokio::time::timeout;

use super::LinkEnd;
use crate::phone_link::server::LinkServer;

/// No packet for this long is a broken stream.
const QUIET: Duration = Duration::from_secs(8);
/// How often the caller's stop flag is looked at while nothing comes.
const POLL: Duration = Duration::from_millis(50);
/// Packets read ahead of the pipeline: few, so the receipts tell what it has taken.
const AHEAD: usize = 4;

pub struct LinkCameraSession {
    handle: Handle,
    packets: mpsc::Receiver<io::Result<Option<Packet>>>,
    receipts: Receipts,
    reader: AbortHandle,
    pub quiet: Duration,
    /// Set when the phone records slower than it was asked to.
    pub lowered_fps: Option<u32>,
    _permit: OwnedSemaphorePermit,
}

/// What one wait gave.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkRead {
    Packet(Packet),
    Ended(LinkEnd),
    /// The caller's own stop or restart.
    Cancelled,
}

impl LinkCameraSession {
    /// Asks the phone and waits for the tap. `Ok(None)`: cancelled, and the phone has
    /// learnt it. Blocks, so not for a runtime thread.
    pub fn connect(
        handle: &Handle,
        server: Arc<LinkServer>,
        device_id: &str,
        want: CameraWant,
        retry: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, LinkEnd> {
        let answer = handle.block_on(async {
            let open = server.open_camera(device_id, want, retry);
            tokio::pin!(open);
            loop {
                if cancelled() {
                    return None;
                }
                if let Ok(answer) = timeout(POLL, &mut open).await {
                    return Some(answer);
                }
            }
        });
        let Some(answer) = answer else {
            return Ok(None);
        };
        let stream = answer.map_err(LinkEnd::Refused)?;
        let _runtime = handle.enter();
        let receipts = Receipts::new(stream.send);
        let mut recv = stream.recv;
        let (tx, packets) = mpsc::channel(AHEAD);
        // `read_packet` is not cancel-safe, so it has a task that is only ever dropped.
        let reader = tokio::spawn(async move {
            loop {
                let read = read_packet(&mut recv).await;
                let more = matches!(read, Ok(Some(_)));
                if tx.send(read).await.is_err() || !more {
                    return;
                }
            }
        })
        .abort_handle();
        Ok(Some(Self {
            handle: handle.clone(),
            packets,
            receipts,
            reader,
            quiet: QUIET,
            lowered_fps: stream.lowered_fps,
            _permit: stream.permit,
        }))
    }

    pub fn read_packet(&mut self, cancelled: &dyn Fn() -> bool) -> LinkRead {
        let started = Instant::now();
        loop {
            if cancelled() {
                return LinkRead::Cancelled;
            }
            let next = self
                .handle
                .block_on(async { timeout(POLL, self.packets.recv()).await });
            return match next {
                Ok(Some(Ok(Some(packet)))) => {
                    if !packet.config {
                        self.handle.block_on(self.receipts.read(packet.pts_us));
                    }
                    LinkRead::Packet(packet)
                }
                Ok(Some(Ok(None))) => LinkRead::Ended(LinkEnd::Clean),
                Ok(_) => LinkRead::Ended(LinkEnd::Lost),
                Err(_) if started.elapsed() >= self.quiet => LinkRead::Ended(LinkEnd::Lost),
                Err(_) => continue,
            };
        }
    }
}

impl Drop for LinkCameraSession {
    fn drop(&mut self) {
        // Drops the receiving half, which is how the phone learns that this PC is gone.
        self.reader.abort();
    }
}
