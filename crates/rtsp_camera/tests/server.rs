//! The whole server over real sockets, with the RTSP client library
//! `wihaister` uses.

#![allow(clippy::unwrap_used)]

#[path = "../examples/fake_camera/sample.rs"]
mod sample;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use futures::StreamExt;
use retina::client::{
    Credentials, PlayOptions, Session, SessionOptions, SetupOptions, TcpTransportOptions, Transport,
};
use retina::codec::{CodecItem, ParametersRef};
use rtsp_camera::{CameraConfig, CameraControl, CameraHost, CameraServer, Uuid};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const USER: &str = "admin";
const PASSWORD: &str = "secret";

#[derive(Default)]
struct Host {
    server: OnceLock<Weak<CameraServer>>,
    snapshots: AtomicU32,
    talks: AtomicU32,
    viewers: AtomicU32,
}

impl CameraHost for Host {
    fn request_keyframe(&self) {}

    fn request_snapshot(&self, id: u64) {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        let server = self.server.get().cloned().unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            if let Some(server) = server.upgrade() {
                server.deliver_snapshot(id, sample::STILL.to_vec());
            }
        });
    }

    fn talkback_changed(&self, talking: bool) {
        if talking {
            self.talks.fetch_add(1, Ordering::SeqCst);
        } else {
            self.talks.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Only the rear camera is available.
    fn control(&self, control: CameraControl) -> bool {
        control == CameraControl::RearCamera
    }

    fn viewers_changed(&self, viewers: u32) {
        self.viewers.store(viewers, Ordering::SeqCst);
    }
}

fn config() -> CameraConfig {
    CameraConfig {
        name: "Test & <camera>".into(),
        manufacturer: "maker".into(),
        model: "model".into(),
        version: "1".into(),
        uuid: Uuid::from_u128(1),
        username: USER.into(),
        password: PASSWORD.into(),
        rtsp_port: 0,
        http_ports: vec![0],
        discovery: false,
        talkback: true,
        audio: true,
        controls: vec![CameraControl::RearCamera, CameraControl::FlashOn],
    }
}

/// The server's runtime must not be dropped inside a test's runtime.
struct Camera {
    server: Option<Arc<CameraServer>>,
    host: Arc<Host>,
}

impl std::ops::Deref for Camera {
    type Target = Arc<CameraServer>;
    fn deref(&self) -> &Self::Target {
        self.server.as_ref().unwrap()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let server = self.server.take();
        let _ = std::thread::spawn(move || drop(server)).join();
    }
}

fn idle_camera(config: CameraConfig) -> Camera {
    std::thread::spawn(move || {
        let host = Arc::new(Host::default());
        let server = CameraServer::start(config, Arc::clone(&host) as Arc<dyn CameraHost>).unwrap();
        let server = Arc::new(server);
        host.server.set(Arc::downgrade(&server)).unwrap();
        Camera {
            server: Some(server),
            host,
        }
    })
    .join()
    .unwrap()
}

fn camera() -> Camera {
    let camera = idle_camera(config());
    sample::play(Arc::clone(&camera));
    camera
}

fn options(password: &str) -> SessionOptions {
    SessionOptions::default().creds(Some(Credentials {
        username: USER.into(),
        password: password.into(),
    }))
}

async fn describe(
    camera: &Camera,
    password: &str,
) -> Result<Session<retina::client::Described>, retina::Error> {
    let url = format!("rtsp://127.0.0.1:{}/live", camera.rtsp_port());
    Session::describe(url.parse().unwrap(), options(password)).await
}

async fn play(camera: &Camera) -> retina::client::Demuxed {
    let mut session = describe(camera, PASSWORD).await.unwrap();
    for stream in 0..session.streams().len() {
        let tcp = Transport::Tcp(TcpTransportOptions::default());
        session
            .setup(stream, SetupOptions::default().transport(tcp))
            .await
            .unwrap();
    }
    let session = session.play(PlayOptions::default()).await.unwrap();
    session.demuxed().unwrap()
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..100 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

#[tokio::test]
async fn plays_video_and_sound_in_step() {
    let camera = camera();
    let session = describe(&camera, PASSWORD).await.unwrap();
    let Some(ParametersRef::Video(video)) = session.streams()[0].parameters() else {
        panic!("the SDP describes the video");
    };
    assert_eq!(video.pixel_dimensions(), (sample::WIDTH, sample::HEIGHT));
    drop(session);

    let mut playback = play(&camera).await;
    let (mut pictures, mut sounds) = (Vec::new(), Vec::new());
    while pictures.len() < 45 || sounds.len() < 45 {
        match playback.next().await.unwrap().unwrap() {
            CodecItem::VideoFrame(frame) => {
                assert_eq!(frame.loss(), 0);
                if pictures.is_empty() {
                    assert!(frame.is_random_access_point(), "starts on a keyframe");
                }
                pictures.push(frame.timestamp().elapsed_secs());
            }
            CodecItem::AudioFrame(frame) => sounds.push(frame.timestamp().elapsed_secs()),
            _ => {}
        }
    }
    let per_picture = (pictures[44] - pictures[0]) / 44.0;
    assert!((per_picture - 1.0 / 30.0).abs() < 0.001, "{per_picture}");
    let per_sound = (sounds[44] - sounds[0]) / 44.0;
    assert!((per_sound - 1024.0 / 48_000.0).abs() < 0.001, "{per_sound}");
    eventually("one viewer", || {
        camera.host.viewers.load(Ordering::SeqCst) == 1
    })
    .await;
    drop(playback);
    eventually("no viewers", || {
        camera.host.viewers.load(Ordering::SeqCst) == 0
    })
    .await;
}

#[tokio::test]
async fn several_viewers_and_a_late_one() {
    let camera = camera();
    let mut first = play(&camera).await;
    first.next().await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut late = play(&camera).await;
    loop {
        if let CodecItem::VideoFrame(frame) = late.next().await.unwrap().unwrap() {
            assert!(frame.is_random_access_point());
            break;
        }
    }
    for _ in 0..30 {
        first.next().await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_wrong_password_is_refused() {
    let camera = camera();
    let error = describe(&camera, "wrong").await.err().unwrap();
    assert_eq!(error.status_code(), Some(401), "{error}");
}

#[tokio::test]
async fn a_format_change_ends_the_session() {
    let camera = camera();
    let mut playback = play(&camera).await;
    playback.next().await.unwrap().unwrap();
    camera.reset_video();
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = playback.next().await {}
    });
    ended.await.expect("the connection closes");
}

#[tokio::test]
async fn a_stalled_viewer_does_not_hold_up_others() {
    let camera = camera();
    let stalled = play(&camera).await;
    let mut viewer = play(&camera).await;
    let count = tokio::time::timeout(Duration::from_secs(6), async {
        let mut count = 0;
        while count < 120 {
            if let CodecItem::VideoFrame(_) = viewer.next().await.unwrap().unwrap() {
                count += 1;
            }
        }
        count
    });
    assert_eq!(count.await.expect("video keeps coming"), 120);
    drop(stalled);
}

// ─── Plain RTSP, for what retina does not do ───────────────────────

struct Client {
    stream: TcpStream,
    buffer: Vec<u8>,
    cseq: u32,
    url: String,
    prompt: Option<digest_auth::WwwAuthenticateHeader>,
}

impl Client {
    async fn connect(camera: &Camera) -> Self {
        let port = camera.rtsp_port();
        Self {
            stream: TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
            buffer: Vec::new(),
            cseq: 0,
            url: format!("rtsp://127.0.0.1:{port}/live"),
            prompt: None,
        }
    }

    async fn once(&mut self, method: &str, url: &str, headers: &str) -> String {
        self.cseq += 1;
        let login = self.prompt.as_mut().map_or_else(String::new, |prompt| {
            let context = digest_auth::AuthContext::new_with_method(
                USER,
                PASSWORD,
                url,
                Option::<&[u8]>::None,
                digest_auth::HttpMethod::from(method.to_string()),
            );
            format!("Authorization: {}\r\n", prompt.respond(&context).unwrap())
        });
        let request = format!(
            "{method} {url} RTSP/1.0\r\nCSeq: {}\r\n{login}{headers}\r\n",
            self.cseq
        );
        self.stream.write_all(request.as_bytes()).await.unwrap();
        loop {
            let text = String::from_utf8_lossy(&self.buffer).into_owned();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .map_or(0, |value| value.parse().unwrap());
                if text.len() >= end + 4 + length {
                    self.buffer.drain(..end + 4 + length);
                    assert!(text.contains(&format!("CSeq: {}", self.cseq)), "{text}");
                    return text;
                }
            }
            assert!(self.stream.read_buf(&mut self.buffer).await.unwrap() > 0);
        }
    }

    /// Sends a request, logging in when asked. Returns the answer.
    async fn request(&mut self, method: &str, track: &str, headers: &str) -> String {
        let url = format!("{}{track}", self.url);
        let answer = self.once(method, &url, headers).await;
        let Some(challenge) = answer
            .lines()
            .find_map(|line| line.strip_prefix("WWW-Authenticate: "))
        else {
            return answer;
        };
        self.prompt = Some(digest_auth::parse(challenge).unwrap());
        self.once(method, &url, headers).await
    }
}

const BACKCHANNEL: &str = "Require: www.onvif.org/ver20/backchannel\r\n";

fn assert_status(answer: &str, status: u16) {
    assert!(
        answer.starts_with(&format!("RTSP/1.0 {status} ")),
        "{answer}"
    );
}

#[tokio::test]
async fn refuses_what_it_does_not_support() {
    let camera = camera();
    let mut client = Client::connect(&camera).await;
    assert_status(&client.request("OPTIONS", "", "").await, 200);
    assert_status(&client.request("DESCRIBE", "x", "").await, 404);
    let answer = client.request("DESCRIBE", "", "Require: other\r\n").await;
    assert_status(&answer, 551);
    let udp = "Transport: RTP/AVP;unicast;client_port=5000-5001\r\n";
    assert_status(&client.request("SETUP", "/video", udp).await, 461);
    assert_status(&client.request("PLAY", "", "").await, 455);
    assert_status(&client.request("PLAY", "", "Session: nope\r\n").await, 454);
    assert_status(&client.request("RECORD", "", "").await, 501);
    let sdp = client.request("DESCRIBE", "", "").await;
    assert_status(&sdp, 200);
    assert!(!sdp.contains("sendonly"), "talkback only for those who ask");
}

#[tokio::test]
async fn talkback_reaches_the_speaker_one_talker_at_a_time() {
    let camera = camera();
    let mut talker = Client::connect(&camera).await;
    let sdp = talker.request("DESCRIBE", "", BACKCHANNEL).await;
    assert!(sdp.contains("a=control:talkback\r\na=sendonly"), "{sdp}");
    let setup = format!("{BACKCHANNEL}Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n");
    assert_status(&talker.request("SETUP", "/talkback", &setup).await, 200);

    let mut second = Client::connect(&camera).await;
    assert_status(&second.request("SETUP", "/talkback", &setup).await, 453);

    assert_status(&talker.request("PLAY", "", BACKCHANNEL).await, 200);
    eventually("talk starts", || {
        camera.host.talks.load(Ordering::SeqCst) == 1
    })
    .await;
    for _ in 0..5 {
        let mut packet = vec![b'$', 0, 0, 172, 0x80, 0];
        packet.extend([0; 10]);
        packet.extend([0x80; 160]);
        talker.stream.write_all(&packet).await.unwrap();
    }
    assert_status(&talker.request("GET_PARAMETER", "", BACKCHANNEL).await, 200);
    assert_eq!(camera.read_talkback(800), [32124; 800]);
    assert_status(&talker.request("TEARDOWN", "", BACKCHANNEL).await, 200);
    eventually("talk stops", || {
        camera.host.talks.load(Ordering::SeqCst) == 0
    })
    .await;
    assert_status(&second.request("SETUP", "/talkback", &setup).await, 200);
}

#[tokio::test]
async fn no_video_yet_is_a_temporary_failure() {
    let camera = idle_camera(config());
    let mut client = Client::connect(&camera).await;
    assert_status(&client.request("DESCRIBE", "", "").await, 503);
}

#[tokio::test]
async fn rejects_overlapping_interleaved_channels() {
    let camera = camera();
    let mut client = Client::connect(&camera).await;
    let setup = "Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n";
    assert_status(&client.request("SETUP", "/video", setup).await, 200);
    let clash = "Transport: RTP/AVP/TCP;unicast;interleaved=1-2\r\n";
    assert_status(&client.request("SETUP", "/audio", clash).await, 461);
}

#[tokio::test]
async fn rejects_digest_header_replayed_to_another_uri() {
    let camera = camera();
    let (_, _, head) = http(&camera, "POST", "/onvif/device_service", "", "").await;
    let challenge = head
        .lines()
        .find_map(|line| line.strip_prefix("www-authenticate: "))
        .unwrap();
    let mut prompt = digest_auth::parse(challenge).unwrap();
    let context = digest_auth::AuthContext::new_with_method(
        USER,
        PASSWORD,
        "/onvif/device_service",
        Option::<&[u8]>::None,
        digest_auth::HttpMethod::POST,
    );
    let login = format!("Authorization: {}\r\n", prompt.respond(&context).unwrap());
    let (status, _, _) = http(
        &camera,
        "POST",
        "/onvif/ptz_service",
        &login,
        &soap("<a:GetPresets/>"),
    )
    .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn streams_from_elsewhere_are_served_too() {
    let camera = camera();
    let (mut client, server) = tokio::io::duplex(1024);
    camera.serve_stream(server);
    client
        .write_all(b"OPTIONS * RTSP/1.0\r\nCSeq: 7\r\n\r\n")
        .await
        .unwrap();
    let mut answer = vec![0; 15];
    client.read_exact(&mut answer).await.unwrap();
    assert_eq!(answer, b"RTSP/1.0 200 OK");
}

// ─── HTTP ──────────────────────────────────────────────────────────

/// One HTTP exchange; returns the status and the body.
async fn http(
    camera: &Camera,
    method: &str,
    path: &str,
    login: &str,
    body: &str,
) -> (u16, Vec<u8>, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", camera.http_port()))
        .await
        .unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{login}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let split = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(answer[..split].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, answer[split + 4..].to_vec(), head)
}

async fn http_logged_in(camera: &Camera, method: &str, path: &str, body: &str) -> (u16, Vec<u8>) {
    let (status, _, head) = http(camera, method, path, "", body).await;
    assert_eq!(status, 401, "nothing without a login");
    let challenge = head
        .lines()
        .find_map(|line| line.strip_prefix("www-authenticate: "))
        .unwrap();
    let mut prompt = digest_auth::parse(challenge).unwrap();
    let context = digest_auth::AuthContext::new_with_method(
        USER,
        PASSWORD,
        path,
        Option::<&[u8]>::None,
        digest_auth::HttpMethod::from(method.to_string()),
    );
    let login = format!("Authorization: {}\r\n", prompt.respond(&context).unwrap());
    let (status, body, _) = http(camera, method, path, &login, body).await;
    (status, body)
}

fn soap(operation: &str) -> String {
    format!(r#"<s:Envelope xmlns:s="s"><s:Body>{operation}</s:Body></s:Envelope>"#)
}

#[tokio::test]
async fn snapshots_are_shared_between_simultaneous_requests() {
    let camera = camera();
    let take = || http_logged_in(&camera, "GET", "/snapshot.jpg", "");
    let ((a, first), (b, second)) = tokio::join!(take(), take());
    assert_eq!((a, b), (200, 200));
    assert_eq!(first, sample::STILL);
    assert_eq!(second, sample::STILL);
    assert_eq!(camera.host.snapshots.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn onvif_leads_to_the_stream() {
    let camera = camera();
    let call = async |operation: &str| {
        let path = "/onvif/device_service";
        let (status, body) = http_logged_in(&camera, "POST", path, &soap(operation)).await;
        (status, String::from_utf8(body).unwrap())
    };
    let (status, xml) =
        call("<a:GetStreamUri><a:ProfileToken>main</a:ProfileToken></a:GetStreamUri>").await;
    assert_eq!(status, 200);
    let uri = format!(
        "<tt:Uri>rtsp://127.0.0.1:{}/live</tt:Uri>",
        camera.rtsp_port()
    );
    assert!(xml.contains(&uri), "{xml}");
    let (_, xml) = call("<a:GetProfiles/>").await;
    assert!(xml.contains("<tt:Width>640</tt:Width>"), "{xml}");
    let (_, xml) = call("<a:GetHostname/>").await;
    assert!(xml.contains("Test &amp; &lt;camera&gt;"), "{xml}");
    let (status, xml) = call("<a:SetHostname/>").await;
    assert_eq!(status, 500);
    assert!(xml.contains("ActionNotSupported"));
    let (status, _) =
        call("<a:GetStreamUri><a:ProfileToken>x</a:ProfileToken></a:GetStreamUri>").await;
    assert_eq!(status, 500);

    let clock = soap("<a:GetSystemDateAndTime/>");
    let (status, _, _) = http(&camera, "POST", "/onvif/device_service", "", &clock).await;
    assert_eq!(status, 200, "the clock needs no login");

    let (status, _, _) = http(&camera, "POST", "/onvif/device_service", "", "").await;
    assert_eq!(
        status, 401,
        "curl asks for the challenge with an empty call"
    );
}

#[tokio::test]
async fn controls_are_offered_as_presets() {
    let camera = camera();
    let call = async |service: &str, operation: &str| {
        let path = format!("/onvif/{service}_service");
        let (status, body) = http_logged_in(&camera, "POST", &path, &soap(operation)).await;
        (status, String::from_utf8(body).unwrap())
    };
    let (_, xml) = call("device", "<a:GetCapabilities/>").await;
    assert!(xml.contains("/onvif/ptz_service</tt:XAddr>"), "{xml}");
    let (_, xml) = call("media", "<a:GetProfiles/>").await;
    assert!(xml.contains("<tt:PTZConfiguration "), "{xml}");
    let (_, xml) = call("ptz", "<a:GetNodes/>").await;
    assert!(
        xml.contains("<tt:MaximumNumberOfPresets>2</tt:MaximumNumberOfPresets>"),
        "{xml}"
    );
    let (_, xml) = call("ptz", "<a:GetPresets/>").await;
    assert!(xml.contains("<tt:Name>Rear camera</tt:Name>"), "{xml}");
    assert!(!xml.contains("Front camera"), "{xml}");

    let recall = async |token: &str| {
        let preset = format!(
            "<a:GotoPreset><a:ProfileToken>main</a:ProfileToken><a:PresetToken>{token}</a:PresetToken></a:GotoPreset>"
        );
        call("ptz", &preset).await
    };
    assert_eq!(recall("rear").await.0, 200);
    let (status, xml) = recall("flash-on").await;
    assert_eq!(status, 500, "the app refused");
    assert!(xml.contains("Flash on is not available"), "{xml}");
    assert_eq!(recall("front").await.0, 500, "not offered");
    for fixed in ["<a:SetPreset/>", "<a:RemovePreset/>", "<a:ContinuousMove/>"] {
        assert_eq!(call("ptz", fixed).await.0, 500, "{fixed}");
    }
}

#[tokio::test]
async fn a_camera_without_controls_has_no_ptz_service() {
    let camera = idle_camera(CameraConfig {
        controls: Vec::new(),
        ..config()
    });
    let path = "/onvif/device_service";
    let (_, body) = http_logged_in(&camera, "POST", path, &soap("<a:GetCapabilities/>")).await;
    assert!(!String::from_utf8(body).unwrap().contains("PTZ"));
}
