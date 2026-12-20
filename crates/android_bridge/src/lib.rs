//! What the Android app calls in Rust: a thin wrapper around
//! [`rtsp_camera`]. Behaviour belongs there, not here.

#![expect(
    clippy::empty_enums,
    reason = "boltffi::scaffolding! defines an empty marker enum"
)]

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rtsp_camera as camera;

boltffi::scaffolding!();

/// How the camera presents itself and who may use it.
#[boltffi::data]
#[derive(Clone)]
pub struct CameraSettings {
    /// Name shown to viewers.
    pub name: String,
    /// Phone maker.
    pub manufacturer: String,
    /// Phone model.
    pub model: String,
    /// App version.
    pub version: String,
    /// UUID that identifies this camera for good.
    pub uuid: String,
    /// Username viewers must give.
    pub username: String,
    /// Password viewers must give.
    pub password: String,
    /// RTSP port.
    pub rtsp_port: u16,
    /// Whether ONVIF clients can find the camera.
    pub discovery: bool,
    /// Whether viewers may talk through the speaker.
    pub talkback: bool,
    /// Whether sound will follow.
    pub audio: bool,
    /// Whether viewers may switch between a rear and a front camera.
    pub both_lenses: bool,
    /// Whether viewers may turn a flash on and off.
    pub flash: bool,
}

/// What a viewer asks the camera to do.
#[boltffi::data]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraControl {
    /// Stream from the camera on the back.
    RearCamera,
    /// Stream from the camera on the screen side.
    FrontCamera,
    /// Turn the flash on as a lamp.
    FlashOn,
    /// Turn the flash off.
    FlashOff,
}

/// Why the camera could not start.
#[derive(Debug, thiserror::Error)]
#[boltffi::error]
pub enum CameraError {
    /// Another app uses the port.
    #[error("port {port} is in use")]
    PortInUse {
        /// The port.
        port: u16,
    },
    /// Anything else.
    #[error("{detail}")]
    Failed {
        /// What went wrong.
        detail: String,
    },
}

/// Calls from the server to the app, on server threads. They must not block.
#[boltffi::export]
pub trait CameraDelegate: Send + Sync {
    /// A viewer needs a keyframe now.
    fn on_keyframe_needed(&self);
    /// Take a picture and pass it to `deliver_snapshot`.
    fn on_snapshot_needed(&self, id: u64);
    /// Someone started or stopped talking.
    fn on_talkback_changed(&self, talking: bool);
    /// A viewer asks for `control`. Returns whether the camera will do it.
    fn on_control(&self, control: CameraControl) -> bool;
    /// The number of viewers changed.
    fn on_viewers_changed(&self, viewers: u32);
}

struct Host(Arc<dyn CameraDelegate>);

impl camera::CameraHost for Host {
    fn request_keyframe(&self) {
        self.0.on_keyframe_needed();
    }

    fn request_snapshot(&self, id: u64) {
        self.0.on_snapshot_needed(id);
    }

    fn talkback_changed(&self, talking: bool) {
        self.0.on_talkback_changed(talking);
    }

    fn control(&self, control: camera::CameraControl) -> bool {
        self.0.on_control(match control {
            camera::CameraControl::RearCamera => CameraControl::RearCamera,
            camera::CameraControl::FrontCamera => CameraControl::FrontCamera,
            camera::CameraControl::FlashOn => CameraControl::FlashOn,
            camera::CameraControl::FlashOff => CameraControl::FlashOff,
        })
    }

    fn viewers_changed(&self, viewers: u32) {
        self.0.on_viewers_changed(viewers);
    }
}

// ONVIF clients, open_wihaister among them, look for cameras on these.
// Port 80 is the usual one, but apps may not open it.
const HTTP_PORTS: [u16; 3] = [8080, 8000, 2020];

/// A running camera server.
#[boltffi::export]
pub struct CameraBridge {
    server: Mutex<Option<Arc<camera::CameraServer>>>,
    http_port: u16,
}

impl CameraBridge {
    fn server(&self) -> Option<Arc<camera::CameraServer>> {
        self.server
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[boltffi::export]
impl CameraBridge {
    /// Opens the ports and starts serving.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError`] when a port cannot be opened.
    pub fn start(
        settings: CameraSettings,
        delegate: Arc<dyn CameraDelegate>,
    ) -> Result<Self, CameraError> {
        init_logging();
        let uuid =
            settings
                .uuid
                .parse()
                .map_err(
                    |error: <camera::Uuid as std::str::FromStr>::Err| CameraError::Failed {
                        detail: error.to_string(),
                    },
                )?;
        let mut controls = Vec::new();
        if settings.both_lenses {
            controls.extend([
                camera::CameraControl::RearCamera,
                camera::CameraControl::FrontCamera,
            ]);
        }
        if settings.flash {
            controls.extend([
                camera::CameraControl::FlashOn,
                camera::CameraControl::FlashOff,
            ]);
        }
        let config = camera::CameraConfig {
            name: settings.name,
            manufacturer: settings.manufacturer,
            model: settings.model,
            version: settings.version,
            uuid,
            username: settings.username,
            password: settings.password,
            rtsp_port: settings.rtsp_port,
            http_ports: HTTP_PORTS.to_vec(),
            discovery: settings.discovery,
            talkback: settings.talkback,
            audio: settings.audio,
            controls,
        };
        let server =
            camera::CameraServer::start(config, Arc::new(Host(delegate))).map_err(|error| {
                match error {
                    camera::StartError::PortInUse { port } => CameraError::PortInUse { port },
                    camera::StartError::Io(error) => CameraError::Failed {
                        detail: error.to_string(),
                    },
                }
            })?;
        Ok(Self {
            http_port: server.http_port(),
            server: Mutex::new(Some(Arc::new(server))),
        })
    }

    /// Disconnects everyone and closes the ports. Later calls do nothing.
    pub fn stop(&self) {
        let server = self
            .server
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(server);
    }

    /// Port of ONVIF and snapshots.
    pub fn http_port(&self) -> u16 {
        self.http_port
    }

    /// Announces the video format with the encoder's codec configuration.
    pub fn set_video_format(
        &self,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        codec_config: Vec<u8>,
    ) -> bool {
        let format = camera::VideoFormat {
            width,
            height,
            fps,
            bitrate,
        };
        self.server()
            .is_some_and(|server| server.set_video_format(format, &codec_config))
    }

    /// Disconnects viewers while the video encoder restarts.
    pub fn reset_video(&self) {
        if let Some(server) = self.server() {
            server.reset_video();
        }
    }

    /// Announces AAC sound with the encoder's `AudioSpecificConfig`.
    pub fn set_audio_format(&self, specific_config: Vec<u8>, sample_rate_hz: u32, channels: u32) {
        if let Some(server) = self.server() {
            server.set_audio_format(camera::AudioFormat {
                specific_config,
                sample_rate_hz,
                channels,
            });
        }
    }

    /// Says that there will be no sound after all.
    pub fn disable_audio(&self) {
        if let Some(server) = self.server() {
            server.disable_audio();
        }
    }

    /// Sends one encoded picture.
    pub fn push_video(&self, pts_us: u64, keyframe: bool, access_unit: Vec<u8>) {
        if let Some(server) = self.server() {
            server.push_video(Duration::from_micros(pts_us), keyframe, &access_unit);
        }
    }

    /// Sends one AAC frame.
    pub fn push_audio(&self, pts_us: u64, frame: Vec<u8>) {
        if let Some(server) = self.server() {
            server.push_audio(Duration::from_micros(pts_us), frame);
        }
    }

    /// Answers `on_snapshot_needed`; empty when no picture could be taken.
    pub fn deliver_snapshot(&self, id: u64, jpeg: Vec<u8>) {
        if let Some(server) = self.server() {
            server.deliver_snapshot(id, jpeg);
        }
    }

    /// The next `count` samples for the speaker, 8 kHz mono.
    pub fn read_talkback(&self, count: u32) -> Vec<i16> {
        let count = count as usize;
        self.server()
            .map_or_else(|| vec![0; count], |server| server.read_talkback(count))
    }
}

fn init_logging() {
    #[cfg(target_os = "android")]
    {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("rtsp_camera"),
        );
        static PANICS: std::sync::Once = std::sync::Once::new();
        PANICS.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                log::error!("Rust panic: {info}");
                previous(info);
            }));
        });
    }
}
