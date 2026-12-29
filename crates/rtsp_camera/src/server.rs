//! Starts and stops everything the camera listens on.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::{Semaphore, watch};

use crate::auth::Login;
use crate::control::CameraControl;
use crate::h264::ParameterSets;
use crate::hub::{AudioFormat, Hub, VideoFormat};
use crate::snapshot::Snapshots;
use crate::talkback::TalkbackBuffer;
use crate::{onvif, session};

/// Most open connections, RTSP and HTTP each.
const MAX_CONNECTIONS: usize = 32;

/// How the camera presents itself and who may use it.
#[derive(Clone)]
pub struct CameraConfig {
    /// Name shown to viewers.
    pub name: String,
    /// Maker, as ONVIF reports it.
    pub manufacturer: String,
    /// Model, as ONVIF reports it.
    pub model: String,
    /// Software version, as ONVIF reports it.
    pub version: String,
    /// Stable identity, so clients recognise the camera again.
    pub uuid: uuid::Uuid,
    /// Username every client must give.
    pub username: String,
    /// Password every client must give.
    pub password: String,
    /// Port of the RTSP server; 0 picks a free one.
    pub rtsp_port: u16,
    /// Ports to try for ONVIF and snapshots, in order.
    pub http_ports: Vec<u16>,
    /// Whether to answer ONVIF discovery on the local network.
    pub discovery: bool,
    /// Whether viewers may talk through the speaker.
    pub talkback: bool,
    /// Whether sound will follow, so early viewers wait for it.
    pub audio: bool,
    /// What viewers may change, in the order they see it.
    pub controls: Vec<CameraControl>,
}

/// What the server needs from the app. Calls come from server threads and
/// must not block.
pub trait CameraHost: Send + Sync + 'static {
    /// A viewer needs a keyframe now.
    fn request_keyframe(&self);
    /// Take a picture and pass it to [`CameraServer::deliver_snapshot`].
    fn request_snapshot(&self, id: u64);
    /// Someone starts or stops talking; while they do, play
    /// [`CameraServer::read_talkback`].
    fn talkback_changed(&self, talking: bool);
    /// A viewer asks for one of [`CameraConfig::controls`]. Returns whether
    /// the camera will do it.
    fn control(&self, control: CameraControl) -> bool;
    /// The number of viewers changed.
    fn viewers_changed(&self, viewers: u32);
}

/// Why the camera could not start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// Another app uses the port.
    #[error("port {port} is already in use")]
    PortInUse {
        /// The port.
        port: u16,
    },
    /// Anything else the system refused.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Shared by every connection.
pub struct Context {
    pub config: CameraConfig,
    pub login: Login,
    pub hub: Arc<Hub>,
    pub host: Arc<dyn CameraHost>,
    pub snapshots: Snapshots,
    pub rtsp_port: u16,
    talkback: TalkbackBuffer,
    talking: AtomicBool,
}

/// One client's claim on the speaker. Dropping it ends the talk.
pub struct TalkSlot {
    context: Arc<Context>,
    started: AtomicBool,
}

impl TalkSlot {
    /// Claims the speaker, or `None` while someone else has it.
    pub fn claim(context: &Arc<Context>) -> Option<Self> {
        if context.talking.swap(true, Ordering::AcqRel) {
            return None;
        }
        context.talkback.clear();
        Some(Self {
            context: Arc::clone(context),
            started: AtomicBool::new(false),
        })
    }

    pub fn start(&self) {
        if !self.started.swap(true, Ordering::AcqRel) {
            self.context.host.talkback_changed(true);
        }
    }

    pub fn push_g711(&self, payload_type: u8, payload: &[u8]) {
        self.context.talkback.push_g711(payload_type, payload);
    }
}

impl Drop for TalkSlot {
    fn drop(&mut self) {
        if self.started.load(Ordering::Acquire) {
            self.context.host.talkback_changed(false);
        }
        self.context.talking.store(false, Ordering::Release);
    }
}

/// A running camera. Stops when dropped.
///
/// Dropping this shuts down its internal Tokio runtime with a short timeout,
/// so do not drop it directly on a Tokio runtime worker thread.
pub struct CameraServer {
    context: Arc<Context>,
    http_port: u16,
    runtime: Option<Runtime>,
}

async fn listen(port: u16) -> Result<TcpListener, StartError> {
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AddrInUse => StartError::PortInUse { port },
            _ => StartError::Io(error),
        })
}

async fn listen_on_any(ports: &[u16]) -> Result<TcpListener, StartError> {
    let mut last = StartError::Io(std::io::ErrorKind::InvalidInput.into());
    for &port in ports {
        match listen(port).await {
            Ok(listener) => return Ok(listener),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// Accepts connections forever, running `serve` for each.
async fn accept<F>(listener: TcpListener, serve: impl Fn(tokio::net::TcpStream, SocketAddr) -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
                    tracing::debug!("connection limit reached");
                    continue;
                };
                let Ok(local) = stream.local_addr() else {
                    continue;
                };
                let _ = stream.set_nodelay(true);
                let connection = serve(stream, local);
                tokio::spawn(async move {
                    connection.await;
                    drop(slot);
                });
            }
            Err(error) => {
                tracing::warn!(%error, "cannot accept a connection");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

async fn report_viewers(mut count: watch::Receiver<usize>, host: Arc<dyn CameraHost>) {
    while count.changed().await.is_ok() {
        let viewers = *count.borrow_and_update();
        host.viewers_changed(u32::try_from(viewers).unwrap_or(u32::MAX));
    }
}

impl CameraServer {
    /// Opens the ports and starts serving.
    ///
    /// # Errors
    ///
    /// [`StartError::PortInUse`] when the RTSP port or every HTTP port is
    /// taken, [`StartError::Io`] for other failures.
    pub fn start(config: CameraConfig, host: Arc<dyn CameraHost>) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rtsp-camera")
            .enable_all()
            .build()?;
        let (rtsp, http) = runtime.block_on(async {
            Ok::<_, StartError>((
                listen(config.rtsp_port).await?,
                listen_on_any(&config.http_ports).await?,
            ))
        })?;
        let http_port = http.local_addr()?.port();
        let context = Arc::new(Context {
            login: Login::new(config.username.clone(), config.password.clone()),
            hub: Arc::new(Hub::new(config.audio)),
            host: Arc::clone(&host),
            snapshots: Snapshots::default(),
            rtsp_port: rtsp.local_addr()?.port(),
            talkback: TalkbackBuffer::default(),
            talking: AtomicBool::new(false),
            config,
        });
        runtime.spawn(report_viewers(context.hub.viewer_count(), host));
        let shared = Arc::clone(&context);
        runtime.spawn(accept(rtsp, move |stream, _| {
            session::serve(Arc::clone(&shared), stream)
        }));
        let shared = Arc::clone(&context);
        runtime.spawn(accept(http, move |stream, local| {
            onvif::http::serve(Arc::clone(&shared), stream, local)
        }));
        if context.config.discovery {
            runtime.spawn(onvif::discovery::run(Arc::clone(&context), http_port));
        }
        Ok(Self {
            context,
            http_port,
            runtime: Some(runtime),
        })
    }

    /// Port of the RTSP server.
    #[must_use]
    pub fn rtsp_port(&self) -> u16 {
        self.context.rtsp_port
    }

    /// Port of ONVIF and snapshots.
    #[must_use]
    pub const fn http_port(&self) -> u16 {
        self.http_port
    }

    /// Serves RTSP to a client that arrived some other way than the RTSP
    /// port, such as through a tunnel.
    pub fn serve_stream<S>(&self, stream: S)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        if let Some(runtime) = &self.runtime {
            runtime.spawn(session::serve(Arc::clone(&self.context), stream));
        }
    }

    /// Announces the video format, from the encoder's codec configuration
    /// (Annex B SPS and PPS). Returns `false` when it holds no such sets.
    /// Viewers of a different format are disconnected.
    pub fn set_video_format(&self, format: VideoFormat, codec_config: &[u8]) -> bool {
        ParameterSets::from_annex_b(codec_config)
            .map(|sets| self.context.hub.set_video(format, sets))
            .is_some()
    }

    /// Announces the sound format. Viewers of a different one are
    /// disconnected.
    pub fn set_audio_format(&self, format: AudioFormat) {
        self.context.hub.set_audio(format);
    }

    /// Forgets the video format while the encoder restarts.
    pub fn reset_video(&self) {
        self.context.hub.reset_video();
    }

    /// Says that there will be no sound after all.
    pub fn disable_audio(&self) {
        self.context.hub.no_audio();
    }

    /// Sends one encoded picture (Annex B). `pts` must come from the same
    /// clock as the sound's.
    pub fn push_video(&self, pts: Duration, keyframe: bool, access_unit: &[u8]) {
        if self.context.hub.push_video(pts, keyframe, access_unit) {
            self.context.host.request_keyframe();
        }
    }

    /// Sends one raw AAC frame.
    pub fn push_audio(&self, pts: Duration, frame: Vec<u8>) {
        self.context.hub.push_audio(pts, frame);
    }

    /// Answers [`CameraHost::request_snapshot`]; an empty picture means it
    /// could not be taken.
    pub fn deliver_snapshot(&self, id: u64, jpeg: Vec<u8>) {
        self.context.snapshots.deliver(id, Bytes::from(jpeg));
    }

    /// The next `count` samples for the speaker: 8 kHz mono, silence when
    /// nothing has arrived. Call it at the speaker's pace.
    #[must_use]
    pub fn read_talkback(&self, count: usize) -> Vec<i16> {
        self.context.talkback.read(count)
    }
}

impl Drop for CameraServer {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(1));
        }
    }
}
