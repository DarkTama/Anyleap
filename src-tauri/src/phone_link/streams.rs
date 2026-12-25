//! The streams a phone opens on its welcomed connection (files, text). This file only
//! accepts them and hands each to the handler the app sets; what is done with the bytes is
//! the handler's business.
use anyleap_proto::transfer::{self, may_open, FromPhone, Slots, TransferAnswer};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::timeout;

/// How long a stream may take to send its head. A silent one gives its slot back.
const HEAD_WAIT: Duration = Duration::from_secs(10);

/// One stream a phone opened, its head read. The handler owns it: it must answer (or
/// `transfer::refuse`) it, and drops `permit` when the stream is over.
pub struct PhoneStream {
    pub device_id: String,
    pub head: FromPhone,
    pub send: quinn::SendStream,
    pub recv: quinn::RecvStream,
    /// One of the eight streams a connection may have open, both directions together.
    pub permit: OwnedSemaphorePermit,
}

/// Called on a runtime thread for each stream: hand over and return, do not wait in it.
pub type StreamHandler = Arc<dyn Fn(PhoneStream) + Send + Sync>;

/// Where the handler lives. Shared between `PhoneLink` and the server it starts, so a
/// restart of the server (`start_pairing`) keeps it.
#[derive(Clone, Default)]
pub struct StreamHook(Arc<Mutex<Option<StreamHandler>>>);

impl StreamHook {
    pub fn set(&self, handler: StreamHandler) {
        *self.0.lock().unwrap() = Some(handler);
    }

    fn get(&self) -> Option<StreamHandler> {
        self.0.lock().unwrap().clone()
    }
}

/// Accepts the streams of a welcomed phone until its connection closes. Only for a phone
/// that speaks the transfer version; an older one gets no acceptor.
pub(super) fn accept_streams(
    hook: StreamHook,
    device_id: String,
    proto: u32,
    conn: quinn::Connection,
    slots: Slots,
) {
    if !may_open(proto) {
        return;
    }
    tokio::spawn(async move {
        while let Ok((send, recv)) = conn.accept_bi().await {
            tokio::spawn(take(
                hook.clone(),
                device_id.clone(),
                slots.clone(),
                send,
                recv,
            ));
        }
    });
}

async fn take(
    hook: StreamHook,
    device_id: String,
    slots: Slots,
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
) {
    // A ninth stream waits here, before its head is read.
    let permit = slots.take().await;
    let head = timeout(HEAD_WAIT, transfer::read_head::<FromPhone>(&mut recv)).await;
    // A head that does not come, or is not one, ends this stream and nothing else.
    let Ok(Some(head)) = head else {
        transfer::reject_head(&mut send, &mut recv);
        return;
    };
    match hook.get() {
        Some(handler) => handler(PhoneStream {
            device_id,
            head,
            send,
            recv,
            permit,
        }),
        None => transfer::refuse(&mut send, &mut recv, TransferAnswer::NotAllowed).await,
    }
}
