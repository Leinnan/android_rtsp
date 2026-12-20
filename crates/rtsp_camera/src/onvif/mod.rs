//! The parts of ONVIF (Profile S) that clients use to find the camera and
//! learn its stream and snapshot addresses.

pub mod discovery;
pub mod http;
pub mod soap;

/// Path of the device service.
pub const DEVICE_PATH: &str = "/onvif/device_service";
/// Path of the media service.
pub const MEDIA_PATH: &str = "/onvif/media_service";
/// Path of the PTZ service, which offers the camera's controls.
pub const PTZ_PATH: &str = "/onvif/ptz_service";
/// Path of the JPEG still.
pub const SNAPSHOT_PATH: &str = "/snapshot.jpg";
