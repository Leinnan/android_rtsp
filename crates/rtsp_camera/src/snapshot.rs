//! Still pictures, taken by the app on request.

use std::time::Duration;

use bytes::Bytes;
use parking_lot::Mutex;
use tokio::sync::oneshot;

use crate::CameraHost;

const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Snapshots(Mutex<State>);

#[derive(Default)]
struct State {
    last_id: u64,
    /// The capture in progress and who waits for it.
    current: Option<(u64, Vec<oneshot::Sender<Bytes>>)>,
}

impl Snapshots {
    /// Takes a picture, sharing one that is already being taken.
    pub async fn take(&self, host: &dyn CameraHost) -> Option<Bytes> {
        let (sender, receiver) = oneshot::channel();
        let (id, start) = {
            let mut state = self.0.lock();
            if let Some((id, waiting)) = &mut state.current {
                waiting.push(sender);
                (*id, false)
            } else {
                state.last_id += 1;
                let id = state.last_id;
                state.current = Some((id, vec![sender]));
                (id, true)
            }
        };
        if start {
            host.request_snapshot(id);
        }
        let answer = tokio::time::timeout(TIMEOUT, receiver).await;
        if answer.is_err() {
            self.deliver(id, Bytes::new());
        }
        answer.ok()?.ok()
    }

    /// Ends capture `id`. Anything but a JPEG means it failed.
    pub fn deliver(&self, id: u64, jpeg: Bytes) {
        let mut state = self.0.lock();
        if state
            .current
            .as_ref()
            .is_none_or(|(current, _)| *current != id)
        {
            return;
        }
        let waiting = state.current.take().map(|(_, waiting)| waiting);
        drop(state);
        if jpeg.starts_with(&[0xFF, 0xD8]) {
            for sender in waiting.into_iter().flatten() {
                let _ = sender.send(jpeg.clone());
            }
        }
    }
}
