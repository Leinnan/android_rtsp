//! Hands the encoder's frames to every viewer.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use parking_lot::Mutex;
use tokio::sync::{mpsc, watch};

use crate::h264::{ParameterSets, picture_nal_ranges};

/// Frames one viewer may have waiting: about 1.5 s of video and sound.
const QUEUE: usize = 120;
/// Most simultaneous viewers.
pub const MAX_VIEWERS: usize = 8;
/// How long DESCRIBE waits for a starting encoder.
const FORMAT_WAIT: Duration = Duration::from_secs(4);

/// What the video encoder was set up to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFormat {
    /// Picture width in pixels.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Frames per second.
    pub fps: u32,
    /// Bits per second.
    pub bitrate: u32,
}

/// AAC-LC sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFormat {
    /// The `AudioSpecificConfig` from the encoder.
    pub specific_config: Vec<u8>,
    /// Samples per second.
    pub sample_rate_hz: u32,
    /// Number of channels.
    pub channels: u32,
}

/// The formats a viewer is told about.
#[derive(Debug, Clone, Default)]
pub struct Formats {
    pub video: Option<(VideoFormat, Arc<ParameterSets>)>,
    pub audio: Option<Arc<AudioFormat>>,
}

#[derive(Debug)]
pub enum Media {
    Video {
        keyframe: bool,
        data: Bytes,
        nals: Vec<Range<usize>>,
        sets: Arc<ParameterSets>,
    },
    Audio(Vec<u8>),
}

#[derive(Debug)]
pub struct Frame {
    /// Media time, on one clock for video and sound.
    pub pts: Duration,
    /// The wall clock at `pts`.
    pub wall: SystemTime,
    pub media: Media,
}

struct Viewer {
    id: u64,
    frames: mpsc::Sender<Arc<Frame>>,
    wants_audio: bool,
    /// Set at the start and after falling behind: nothing is sent before
    /// the next keyframe.
    needs_keyframe: bool,
}

#[derive(Default)]
struct State {
    formats: Formats,
    audio_expected: bool,
    viewers: Vec<Viewer>,
    next_id: u64,
    last_pts: Duration,
    /// The wall clock at media time zero.
    epoch: Option<SystemTime>,
}

impl State {
    fn frame(&mut self, pts: Duration, media: Media) -> Arc<Frame> {
        self.last_pts = self.last_pts.max(pts);
        let epoch = *self.epoch.get_or_insert_with(|| {
            SystemTime::now()
                .checked_sub(pts)
                .unwrap_or(SystemTime::UNIX_EPOCH)
        });
        Arc::new(Frame {
            pts,
            wall: epoch + pts,
            media,
        })
    }
}

pub struct Hub {
    state: Mutex<State>,
    formats_changed: watch::Sender<()>,
    viewer_count: watch::Sender<usize>,
}

/// One viewer's place in the hub. Dropping it leaves.
pub struct Subscription {
    hub: Arc<Hub>,
    id: u64,
    pub frames: mpsc::Receiver<Arc<Frame>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut state = self.hub.state.lock();
        state.viewers.retain(|viewer| viewer.id != self.id);
        self.hub.publish_count(&state);
    }
}

impl Hub {
    pub fn new(audio_expected: bool) -> Self {
        Self {
            state: Mutex::new(State {
                audio_expected,
                ..State::default()
            }),
            formats_changed: watch::channel(()).0,
            viewer_count: watch::channel(0).0,
        }
    }

    fn publish_count(&self, state: &State) {
        let count = state.viewers.len();
        self.viewer_count
            .send_if_modified(|old| std::mem::replace(old, count) != count);
    }

    pub fn viewer_count(&self) -> watch::Receiver<usize> {
        self.viewer_count.subscribe()
    }

    /// Applies a format change. Viewers were told the old format, so they
    /// are disconnected and learn the new one when they reconnect.
    fn change_formats(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock();
        change(&mut state);
        state.viewers.clear();
        self.publish_count(&state);
        drop(state);
        self.formats_changed.send_replace(());
    }

    pub fn set_video(&self, format: VideoFormat, sets: ParameterSets) {
        let same = self
            .state
            .lock()
            .formats
            .video
            .as_ref()
            .is_some_and(|(old_format, old_sets)| *old_format == format && **old_sets == sets);
        if !same {
            self.change_formats(|state| state.formats.video = Some((format, Arc::new(sets))));
        }
    }

    pub fn set_audio(&self, format: AudioFormat) {
        let same = self.state.lock().formats.audio.as_deref() == Some(&format);
        if !same {
            self.change_formats(|state| {
                state.formats.audio = Some(Arc::new(format));
                state.audio_expected = true;
            });
        }
    }

    /// Forgets the video format while the encoder restarts.
    pub fn reset_video(&self) {
        self.change_formats(|state| state.formats.video = None);
    }

    /// There will be no sound.
    pub fn no_audio(&self) {
        let mut state = self.state.lock();
        if !state.audio_expected && state.formats.audio.is_none() {
            return;
        }
        state.formats.audio = None;
        state.audio_expected = false;
        state.viewers.clear();
        self.publish_count(&state);
        drop(state);
        self.formats_changed.send_replace(());
    }

    pub fn formats(&self) -> Formats {
        self.state.lock().formats.clone()
    }

    /// The formats once the encoders have started. Sound that is late is
    /// left out; `None` when there is no video.
    pub async fn wait_for_formats(&self) -> Option<Formats> {
        let mut changed = self.formats_changed.subscribe();
        let _ = tokio::time::timeout(FORMAT_WAIT, async {
            loop {
                {
                    let state = self.state.lock();
                    let audio_ready = state.formats.audio.is_some() || !state.audio_expected;
                    if state.formats.video.is_some() && audio_ready {
                        return;
                    }
                }
                if changed.changed().await.is_err() {
                    return;
                }
            }
        })
        .await;
        Some(self.formats()).filter(|formats| formats.video.is_some())
    }

    /// Adds a viewer, or `None` when there are too many.
    pub fn subscribe(self: &Arc<Self>, wants_audio: bool) -> Option<Subscription> {
        let mut state = self.state.lock();
        if state.viewers.len() >= MAX_VIEWERS {
            return None;
        }
        let (sender, frames) = mpsc::channel(QUEUE);
        let id = state.next_id;
        state.next_id += 1;
        state.viewers.push(Viewer {
            id,
            frames: sender,
            wants_audio,
            needs_keyframe: true,
        });
        self.publish_count(&state);
        Some(Subscription {
            hub: Arc::clone(self),
            id,
            frames,
        })
    }

    /// Media time of the newest frame.
    pub fn last_pts(&self) -> Duration {
        self.state.lock().last_pts
    }

    /// Sends one picture (Annex B) to the viewers. Returns whether someone
    /// now waits for a keyframe because they fell behind.
    pub fn push_video(&self, pts: Duration, keyframe: bool, access_unit: &[u8]) -> bool {
        {
            let mut state = self.state.lock();
            if state.formats.video.is_none() {
                return false;
            }
            if state.viewers.is_empty() {
                state.last_pts = state.last_pts.max(pts);
                return false;
            }
        }
        let nals = picture_nal_ranges(access_unit);
        if nals.is_empty() {
            return false;
        }
        let data = Bytes::copy_from_slice(access_unit);
        let mut state = self.state.lock();
        let Some((_, sets)) = state.formats.video.clone() else {
            return false;
        };
        if state.viewers.is_empty() {
            state.last_pts = state.last_pts.max(pts);
            return false;
        }
        let frame = state.frame(
            pts,
            Media::Video {
                keyframe,
                data,
                nals,
                sets,
            },
        );
        let mut fell_behind = false;
        for viewer in &mut state.viewers {
            if viewer.needs_keyframe && !keyframe {
                continue;
            }
            let sent = viewer.frames.try_send(Arc::clone(&frame)).is_ok();
            fell_behind |= !sent && !viewer.needs_keyframe;
            viewer.needs_keyframe = !sent;
        }
        fell_behind
    }

    pub fn push_audio(&self, pts: Duration, data: Vec<u8>) {
        let mut state = self.state.lock();
        if state.formats.audio.is_none() || state.viewers.is_empty() {
            return;
        }
        let frame = state.frame(pts, Media::Audio(data));
        for viewer in &state.viewers {
            if viewer.wants_audio && !viewer.needs_keyframe {
                let _ = viewer.frames.try_send(Arc::clone(&frame));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &[u8] = &[0, 0, 1, 0x65, 1];
    const DELTA: &[u8] = &[0, 0, 1, 0x41, 1];

    fn hub() -> Arc<Hub> {
        let hub = Hub::new(false);
        hub.set_video(
            VideoFormat {
                width: 1,
                height: 1,
                fps: 1,
                bitrate: 1,
            },
            ParameterSets {
                sps: vec![0x67, 1, 2, 3],
                pps: vec![0x68],
            },
        );
        Arc::new(hub)
    }

    fn is_key(frame: &Frame) -> bool {
        matches!(frame.media, Media::Video { keyframe: true, .. })
    }

    #[test]
    fn a_viewer_starts_on_a_keyframe_and_resumes_on_one_after_falling_behind() {
        let hub = hub();
        let mut viewer = hub.subscribe(false).unwrap();
        hub.push_video(Duration::ZERO, false, DELTA);
        assert!(viewer.frames.try_recv().is_err());
        hub.push_video(Duration::ZERO, true, KEY);
        assert!(is_key(&viewer.frames.try_recv().unwrap()));

        for _ in 0..QUEUE {
            assert!(!hub.push_video(Duration::ZERO, false, DELTA));
        }
        assert!(hub.push_video(Duration::ZERO, false, DELTA), "queue full");
        while viewer.frames.try_recv().is_ok() {}
        hub.push_video(Duration::ZERO, false, DELTA);
        assert!(viewer.frames.try_recv().is_err(), "waits for a keyframe");
        hub.push_video(Duration::ZERO, true, KEY);
        assert!(is_key(&viewer.frames.try_recv().unwrap()));
    }

    #[test]
    fn the_viewer_limit_frees_up_when_one_leaves() {
        let hub = hub();
        let mut viewers: Vec<_> = (0..MAX_VIEWERS)
            .map(|_| hub.subscribe(true).unwrap())
            .collect();
        assert!(hub.subscribe(true).is_none());
        viewers.pop();
        assert!(hub.subscribe(true).is_some());
    }

    #[test]
    fn a_format_change_disconnects_viewers() {
        let hub = hub();
        let mut viewer = hub.subscribe(false).unwrap();
        hub.reset_video();
        assert!(matches!(
            viewer.frames.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn no_audio_is_idempotent() {
        let hub = hub();
        let mut viewer = hub.subscribe(false).unwrap();
        hub.no_audio();
        hub.push_video(Duration::ZERO, true, KEY);
        assert!(is_key(&viewer.frames.try_recv().unwrap()));
    }
}
