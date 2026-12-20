//! Serves a looping test recording like the phone app would:
//!
//! `cargo run -p rtsp_camera --example fake_camera -- [rtsp port]`
//!
//! The login is `admin` / `test-camera`.

mod sample;

use std::sync::{Arc, Weak};
use std::time::Duration;

use rtsp_camera::{CameraConfig, CameraControl, CameraHost, CameraServer, STREAM_PATH, Uuid};

struct Host(std::sync::OnceLock<Weak<CameraServer>>);

impl CameraHost for Host {
    fn request_keyframe(&self) {}

    fn request_snapshot(&self, id: u64) {
        if let Some(server) = self.0.get().and_then(Weak::upgrade) {
            server.deliver_snapshot(id, sample::STILL.to_vec());
        }
    }

    fn talkback_changed(&self, talking: bool) {
        println!("talkback: {}", if talking { "started" } else { "stopped" });
    }

    fn control(&self, control: CameraControl) -> bool {
        println!("control: {control:?}");
        true
    }

    fn viewers_changed(&self, viewers: u32) {
        println!("viewers: {viewers}");
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let rtsp_port = std::env::args()
        .nth(1)
        .map_or(8554, |port| port.parse().expect("a port number"));
    let host = Arc::new(Host(std::sync::OnceLock::new()));
    let config = CameraConfig {
        name: "Fake camera".into(),
        manufacturer: "rtsp_camera".into(),
        model: "fake_camera".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        uuid: Uuid::from_u128(0x7a3c_5f10_9f7e_4f5b_8a55_0f2c_91c4_d001),
        username: "admin".into(),
        password: "test-camera".into(),
        rtsp_port,
        http_ports: vec![8080, 8000, 2020],
        discovery: true,
        talkback: true,
        audio: true,
        controls: vec![
            CameraControl::RearCamera,
            CameraControl::FrontCamera,
            CameraControl::FlashOn,
            CameraControl::FlashOff,
        ],
    };
    let server = CameraServer::start(config, Arc::clone(&host) as Arc<dyn CameraHost>)
        .expect("the camera starts");
    let server = Arc::new(server);
    let _ = host.0.set(Arc::downgrade(&server));
    sample::play(Arc::clone(&server));
    println!("rtsp://127.0.0.1:{}/{STREAM_PATH}", server.rtsp_port());
    println!(
        "http://127.0.0.1:{}/onvif/device_service",
        server.http_port()
    );
    loop {
        // Stands in for the speaker: 100 ms at 8 kHz.
        let heard = server.read_talkback(800);
        let peak = heard.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        if peak > 0 {
            println!("speaker peak: {peak}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
