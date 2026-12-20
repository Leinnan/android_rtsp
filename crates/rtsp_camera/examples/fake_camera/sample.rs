//! A looping recording played into a [`CameraServer`] in real time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rtsp_camera::{AudioFormat, CameraServer, VideoFormat};

const VIDEO: &[u8] = include_bytes!("../sample/video.h264");
const AUDIO: &[u8] = include_bytes!("../sample/audio.aac");
pub const STILL: &[u8] = include_bytes!("../sample/still.jpg");

pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 360;
const FPS: u32 = 30;
const AUDIO_RATE_HZ: u32 = 48_000;
/// Samples in one AAC frame.
const AAC_FRAME: u32 = 1024;

/// Splits the recording at its access unit delimiters.
fn pictures() -> Vec<&'static [u8]> {
    const DELIMITER: [u8; 5] = [0, 0, 0, 1, 9];
    let mut starts: Vec<usize> = VIDEO
        .windows(DELIMITER.len())
        .enumerate()
        .filter_map(|(index, window)| (window == DELIMITER).then_some(index))
        .collect();
    starts.push(VIDEO.len());
    starts
        .windows(2)
        .map(|pair| &VIDEO[pair[0]..pair[1]])
        .collect()
}

/// The raw AAC frames inside the ADTS recording.
fn sounds() -> Vec<&'static [u8]> {
    let mut frames = Vec::new();
    let mut rest = AUDIO;
    while rest.len() > 7 {
        let length =
            usize::from(rest[3] & 3) << 11 | usize::from(rest[4]) << 3 | usize::from(rest[5]) >> 5;
        frames.push(&rest[7..length]);
        rest = &rest[length..];
    }
    frames
}

pub fn announce(server: &CameraServer) {
    let format = VideoFormat {
        width: WIDTH,
        height: HEIGHT,
        fps: FPS,
        bitrate: 1_000_000,
    };
    assert!(server.set_video_format(format, pictures()[0]));
    server.set_audio_format(AudioFormat {
        // AAC-LC, 48 kHz, mono.
        specific_config: vec![0x11, 0x88],
        sample_rate_hz: AUDIO_RATE_HZ,
        channels: 1,
    });
}

/// Plays the recording in a loop until nobody else holds the server.
pub fn play(server: Arc<CameraServer>) {
    announce(&server);
    let server = Arc::downgrade(&server);
    std::thread::spawn(move || {
        let (pictures, sounds) = (pictures(), sounds());
        let start = Instant::now();
        let mut sound: u32 = 0;
        for picture in 0_u32.. {
            let pts = Duration::from_secs(1) * picture / FPS;
            std::thread::sleep(pts.saturating_sub(start.elapsed()));
            let Some(server) = server.upgrade() else {
                return;
            };
            let index = picture as usize % pictures.len();
            server.push_video(pts, index.is_multiple_of(FPS as usize), pictures[index]);
            loop {
                let sound_pts = Duration::from_secs(1) * AAC_FRAME * sound / AUDIO_RATE_HZ;
                if sound_pts > pts {
                    break;
                }
                server.push_audio(sound_pts, sounds[sound as usize % sounds.len()].to_vec());
                sound += 1;
            }
        }
    });
}
