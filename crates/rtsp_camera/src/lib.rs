//! A network camera without the camera: serves H.264 and AAC that something
//! else encodes over RTSP, answers ONVIF and snapshot requests, and receives
//! talkback sound.

mod auth;
mod control;
mod h264;
mod hub;
mod onvif;
mod rtp;
mod sdp;
mod server;
mod session;
mod snapshot;
mod talkback;

pub use control::CameraControl;
pub use hub::{AudioFormat, MAX_VIEWERS, VideoFormat};
pub use server::{CameraConfig, CameraHost, CameraServer, StartError};
pub use session::STREAM_PATH;
pub use talkback::TALKBACK_RATE_HZ;
pub use uuid::Uuid;
