//! One RTSP connection: requests in, interleaved RTP out (and, for
//! talkback, in).

use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::{Buf, BytesMut};
use rtsp_types::{
    HeaderName, Message, Method, ParseError, Request, Response, StatusCode, Version, headers,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::auth::Verdict;
use crate::hub::{Frame, Media, Subscription};
use crate::rtp::{self, AUDIO_PAYLOAD_TYPE, RtpStream, VIDEO_CLOCK_HZ, VIDEO_PAYLOAD_TYPE};
use crate::sdp::{self, AUDIO_TRACK, TALKBACK_TRACK, VIDEO_TRACK};
use crate::server::{Context, TalkSlot};

/// Path of the camera's stream.
pub const STREAM_PATH: &str = "live";
/// ONVIF feature tag for the talkback track.
const BACKCHANNEL: &str = "www.onvif.org/ver20/backchannel";
/// A connection that neither plays nor sends anything is closed after this.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// A viewer that takes no data for this long is gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Slows down password guessing.
const WRONG_LOGIN_DELAY: Duration = Duration::from_millis(500);
const REPORT_INTERVAL: Duration = Duration::from_secs(5);
/// Largest request accepted. Interleaved packets are at most 64 KiB.
const MAX_MESSAGE: usize = 70 * 1024;

/// Serves one client until it leaves, over any byte stream.
pub async fn serve<S>(context: Arc<Context>, stream: S)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let (sender, mut messages) = mpsc::channel(32);
    // Requests are read in their own task, so that cancelling a read in
    // `select!` can never lose part of one.
    let reader = tokio::spawn(read_messages(read, sender));
    let mut connection = Connection {
        context,
        write: Box::pin(write),
        session: None,
        logged_in: false,
        out: Vec::new(),
    };
    if let Err(reason) = connection.run(&mut messages).await {
        tracing::debug!(reason, "RTSP connection ended");
    }
    reader.abort();
}

async fn read_messages(read: impl AsyncRead, messages: mpsc::Sender<Message<Vec<u8>>>) {
    let mut read = pin!(read);
    let mut buffer = BytesMut::with_capacity(8 * 1024);
    loop {
        while matches!(buffer.first(), Some(b'\r' | b'\n')) {
            buffer.advance(1);
        }
        match Message::<Vec<u8>>::parse(&buffer[..]) {
            Ok((message, length)) => {
                buffer.advance(length);
                if messages.send(message).await.is_err() {
                    return;
                }
                continue;
            }
            Err(ParseError::Incomplete(_)) if buffer.len() < MAX_MESSAGE => {}
            Err(_) => return,
        }
        match read.read_buf(&mut buffer).await {
            Ok(1..) => {}
            _ => return,
        }
    }
}

/// What one client has set up.
struct Session {
    id: String,
    video: Option<RtpStream>,
    audio: Option<RtpStream>,
    /// Channel the viewer's voice arrives on, and the claim on the speaker.
    talk: Option<(u8, TalkSlot)>,
    viewer: Option<Subscription>,
    playing: bool,
    next_report: Instant,
}

struct Connection<W> {
    context: Arc<Context>,
    write: std::pin::Pin<Box<W>>,
    session: Option<Session>,
    logged_in: bool,
    out: Vec<u8>,
}

type Reply = Response<Vec<u8>>;

async fn next_frame(session: &mut Option<Session>) -> Option<Arc<Frame>> {
    match session.as_mut().and_then(|s| s.viewer.as_mut()) {
        Some(viewer) => viewer.frames.recv().await,
        None => std::future::pending().await,
    }
}

impl<W: AsyncWrite> Connection<W> {
    async fn run(
        &mut self,
        messages: &mut mpsc::Receiver<Message<Vec<u8>>>,
    ) -> Result<(), &'static str> {
        let mut last_heard = Instant::now();
        loop {
            let watching = self.session.as_ref().is_some_and(|s| s.viewer.is_some());
            tokio::select! {
                message = messages.recv() => {
                    last_heard = Instant::now();
                    match message.ok_or("closed by the client")? {
                        Message::Request(request) => self.handle(&request).await?,
                        Message::Data(data) => self.receive(data.channel_id(), data.as_slice()),
                        Message::Response(_) => {}
                    }
                }
                frame = next_frame(&mut self.session) => {
                    let frame = frame.ok_or("the stream's format changed")?;
                    self.send_frame(&frame).await?;
                }
                () = tokio::time::sleep_until(last_heard + IDLE_TIMEOUT), if !watching => {
                    return Err("idle");
                }
            }
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        tokio::time::timeout(WRITE_TIMEOUT, self.write.write_all(bytes))
            .await
            .map_err(|_| "the client takes no data")?
            .map_err(|_| "write failed")
    }

    async fn send_frame(&mut self, frame: &Frame) -> Result<(), &'static str> {
        let Some(session) = &mut self.session else {
            return Ok(());
        };
        let mut out = std::mem::take(&mut self.out);
        out.clear();
        match &frame.media {
            Media::Video {
                keyframe,
                data,
                nals,
                sets,
            } => {
                if let Some(stream) = &mut session.video {
                    let sets = [sets.sps.as_slice(), sets.pps.as_slice()];
                    let sets = sets.into_iter().filter(|_| *keyframe);
                    stream.write_h264(
                        &mut out,
                        frame.pts,
                        sets.chain(nals.iter().map(|range| &data[range.clone()])),
                    );
                }
            }
            Media::Audio(data) => {
                if let Some(stream) = &mut session.audio {
                    stream.write_aac(&mut out, frame.pts, data);
                }
            }
        }
        if Instant::now() >= session.next_report {
            session.next_report = Instant::now() + REPORT_INTERVAL;
            for stream in [&session.video, &session.audio].into_iter().flatten() {
                stream.write_sender_report(&mut out, frame.pts, frame.wall);
            }
        }
        let result = self.write(&out).await;
        if out.capacity() > 256 * 1024 {
            out.shrink_to(64 * 1024);
        }
        self.out = out;
        result
    }

    fn receive(&self, channel: u8, packet: &[u8]) {
        let Some(session) = self.session.as_ref().filter(|session| session.playing) else {
            return;
        };
        if let Some((talk_channel, slot)) = &session.talk
            && *talk_channel == channel
            && let Some((payload_type, payload)) = rtp::parse_packet(packet)
        {
            slot.push_g711(payload_type, payload);
        }
    }

    async fn handle(&mut self, request: &Request<Vec<u8>>) -> Result<(), &'static str> {
        let mut response = self.answer(request).await;
        if let Some(cseq) = request.header(&headers::CSEQ) {
            response.insert_header(headers::CSEQ, cseq.as_str());
        }
        response.insert_header(headers::SERVER, "rtsp_camera");
        let mut bytes = Vec::new();
        response
            .write(&mut bytes)
            .map_err(|_| "unwritable response")?;
        self.write(&bytes).await
    }

    async fn answer(&mut self, request: &Request<Vec<u8>>) -> Reply {
        let method = request.method();
        if *method == Method::Options {
            return ok()
                .header(
                    headers::PUBLIC,
                    "OPTIONS, DESCRIBE, SETUP, PLAY, GET_PARAMETER, SET_PARAMETER, TEARDOWN",
                )
                .build(Vec::new());
        }
        let authorization = header(request, &headers::AUTHORIZATION);
        let name: &str = method.into();
        let request_uri = request.request_uri().map_or("", rtsp_types::Url::as_str);
        match self
            .context
            .login
            .check_digest(name, request_uri, authorization, self.logged_in)
        {
            Verdict::Granted => self.logged_in = true,
            verdict => {
                if verdict == Verdict::Wrong {
                    tokio::time::sleep(WRONG_LOGIN_DELAY).await;
                }
                let challenge = self.context.login.challenge(verdict == Verdict::Stale);
                return Response::builder(Version::V1_0, StatusCode::Unauthorized)
                    .header(headers::WWW_AUTHENTICATE, challenge)
                    .build(Vec::new());
            }
        }
        let wants_talkback = match header(request, &headers::REQUIRE) {
            None => false,
            Some(tag) if tag.trim() == BACKCHANNEL && self.context.config.talkback => true,
            Some(tag) => {
                return Response::builder(Version::V1_0, StatusCode::OptionNotSupported)
                    .header(headers::UNSUPPORTED, tag)
                    .build(Vec::new());
            }
        };
        if !matches!(method, Method::Describe | Method::Setup)
            && let Some(wanted) = header(request, &headers::SESSION)
            && self
                .session
                .as_ref()
                .is_none_or(|s| s.id != session_id(wanted))
        {
            return error(StatusCode::SessionNotFound);
        }
        match method {
            Method::Describe => self.describe(request, wants_talkback).await,
            Method::Setup => self.setup(request),
            Method::Play => self.play(request),
            Method::GetParameter | Method::SetParameter => self.with_session(ok()),
            Method::Teardown => {
                let response = self.with_session(ok());
                self.session = None;
                response
            }
            _ => error(StatusCode::NotImplemented),
        }
    }

    fn with_session(&self, builder: rtsp_types::ResponseBuilder) -> Reply {
        match &self.session {
            Some(session) => builder
                .header(
                    headers::SESSION,
                    format!("{};timeout={}", session.id, IDLE_TIMEOUT.as_secs()),
                )
                .build(Vec::new()),
            None => builder.build(Vec::new()),
        }
    }

    async fn describe(&mut self, request: &Request<Vec<u8>>, talkback: bool) -> Reply {
        let Some(target) = Target::of(request).filter(|target| target.track.is_none()) else {
            return error(StatusCode::NotFound);
        };
        let Some(formats) = self.context.hub.wait_for_formats().await else {
            return error(StatusCode::ServiceUnavailable);
        };
        let body = sdp::describe(&self.context.config.name, &target.host, &formats, talkback);
        ok().header(headers::CONTENT_TYPE, "application/sdp")
            .header(headers::CONTENT_BASE, format!("{}/", target.base))
            .build(body.into_bytes())
    }

    fn setup(&mut self, request: &Request<Vec<u8>>) -> Reply {
        let Some(track) = Target::of(request).and_then(|target| target.track) else {
            return error(StatusCode::NotFound);
        };
        if self.session.as_ref().is_some_and(|session| session.playing) {
            return error(StatusCode::MethodNotValidInThisState);
        }
        let transport = header(request, &headers::TRANSPORT).unwrap_or_default();
        let Some(requested) = interleaved_transport(transport) else {
            return error(StatusCode::UnsupportedTransport);
        };
        let channel = requested.unwrap_or(match track.as_str() {
            VIDEO_TRACK => 0,
            AUDIO_TRACK => 2,
            _ => 4,
        });
        let formats = self.context.hub.formats();
        let session = self.session.get_or_insert_with(|| Session {
            id: format!("{:016x}", rand::random::<u64>()),
            video: None,
            audio: None,
            talk: None,
            viewer: None,
            playing: false,
            next_report: Instant::now(),
        });
        let collides = |existing: Option<u8>| {
            existing.is_some_and(|other| other <= channel + 1 && channel <= other + 1)
        };
        let conflict = match track.as_str() {
            VIDEO_TRACK => {
                collides(session.audio.as_ref().map(RtpStream::channel))
                    || collides(session.talk.as_ref().map(|(ch, _)| *ch))
            }
            AUDIO_TRACK => {
                collides(session.video.as_ref().map(RtpStream::channel))
                    || collides(session.talk.as_ref().map(|(ch, _)| *ch))
            }
            TALKBACK_TRACK => {
                collides(session.video.as_ref().map(RtpStream::channel))
                    || collides(session.audio.as_ref().map(RtpStream::channel))
            }
            _ => false,
        };
        if conflict {
            return error(StatusCode::UnsupportedTransport);
        }
        let ssrc = match track.as_str() {
            VIDEO_TRACK if formats.video.is_some() => session
                .video
                .insert(RtpStream::new(channel, VIDEO_PAYLOAD_TYPE, VIDEO_CLOCK_HZ))
                .ssrc(),
            AUDIO_TRACK if formats.audio.is_some() => {
                let rate = formats.audio.map_or(0, |audio| audio.sample_rate_hz);
                session
                    .audio
                    .insert(RtpStream::new(channel, AUDIO_PAYLOAD_TYPE, rate))
                    .ssrc()
            }
            TALKBACK_TRACK if self.context.config.talkback => {
                if session.talk.is_none() {
                    let Some(slot) = TalkSlot::claim(&self.context) else {
                        return error(StatusCode::NotEnoughBandwidth);
                    };
                    session.talk = Some((channel, slot));
                }
                rand::random()
            }
            _ => return error(StatusCode::NotFound),
        };
        self.with_session(ok().header(
            headers::TRANSPORT,
            format!(
                "RTP/AVP/TCP;unicast;interleaved={channel}-{};ssrc={ssrc:08X}",
                channel + 1
            ),
        ))
    }

    fn play(&mut self, request: &Request<Vec<u8>>) -> Reply {
        let Some(target) = Target::of(request) else {
            return error(StatusCode::NotFound);
        };
        let hub = &self.context.hub;
        let Some(session) = &mut self.session else {
            return error(StatusCode::MethodNotValidInThisState);
        };
        if session.video.is_some() && hub.formats().video.is_none() {
            return error(StatusCode::ServiceUnavailable);
        }
        let watches = session.video.is_some() || session.audio.is_some();
        if watches && session.viewer.is_none() {
            let Some(viewer) = hub.subscribe(session.audio.is_some()) else {
                return error(StatusCode::NotEnoughBandwidth);
            };
            session.viewer = Some(viewer);
            self.context.host.request_keyframe();
        }
        if let Some((_, slot)) = &session.talk {
            slot.start();
        }
        session.playing = true;
        let pts = hub.last_pts();
        let info: Vec<String> = [(VIDEO_TRACK, &session.video), (AUDIO_TRACK, &session.audio)]
            .into_iter()
            .filter_map(|(track, stream)| {
                let stream = stream.as_ref()?;
                Some(format!(
                    "url={}/{track};seq={};rtptime={}",
                    target.base,
                    stream.next_sequence(),
                    stream.timestamp(pts)
                ))
            })
            .collect();
        let mut builder = ok().header(headers::RANGE, "npt=now-");
        if !info.is_empty() {
            builder = builder.header(headers::RTP_INFO, info.join(","));
        }
        self.with_session(builder)
    }
}

/// The stream, and perhaps one of its tracks, that a request names.
struct Target {
    /// `rtsp://host:port/live`, as the client addressed it.
    base: String,
    host: String,
    track: Option<String>,
}

impl Target {
    fn of(request: &Request<Vec<u8>>) -> Option<Self> {
        let url = request.request_uri()?;
        let host = url.host_str()?;
        let port = url
            .port()
            .map_or_else(String::new, |port| format!(":{port}"));
        let mut segments = url.path().split('/').filter(|segment| !segment.is_empty());
        if segments.next()? != STREAM_PATH {
            return None;
        }
        let track = segments.next().map(str::to_string);
        if segments.next().is_some() {
            return None;
        }
        Some(Self {
            base: format!("rtsp://{host}{port}/{STREAM_PATH}"),
            host: host.trim_matches(['[', ']']).to_string(),
            track,
        })
    }
}

/// Finds an interleaved TCP offer in a `Transport` header. The inner option
/// is the channel the client asked for.
#[expect(clippy::option_option, reason = "documented above")]
fn interleaved_transport(value: &str) -> Option<Option<u8>> {
    value.split(',').find_map(|offer| {
        let mut parts = offer.trim().split(';');
        if !parts.next()?.eq_ignore_ascii_case("RTP/AVP/TCP") {
            return None;
        }
        Some(parts.find_map(|part| {
            let channels = part.trim().strip_prefix("interleaved=")?;
            let channel = channels.split('-').next()?.parse().ok()?;
            (channel < u8::MAX).then_some(channel)
        }))
    })
}

fn header<'a>(request: &'a Request<Vec<u8>>, name: &HeaderName) -> Option<&'a str> {
    request.header(name).map(|value| value.as_str())
}

fn session_id(value: &str) -> &str {
    value.split(';').next().unwrap_or_default().trim()
}

fn ok() -> rtsp_types::ResponseBuilder {
    Response::builder(Version::V1_0, StatusCode::Ok)
}

fn error(status: StatusCode) -> Reply {
    Response::builder(Version::V1_0, status).build(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_interleaved_transports_are_accepted() {
        assert_eq!(
            interleaved_transport("RTP/AVP/TCP;unicast;interleaved=2-3"),
            Some(Some(2))
        );
        assert_eq!(interleaved_transport("RTP/AVP/TCP;unicast"), Some(None));
        assert_eq!(
            interleaved_transport("RTP/AVP;unicast;client_port=1-2, RTP/AVP/TCP;interleaved=0-1"),
            Some(Some(0))
        );
        assert_eq!(
            interleaved_transport("RTP/AVP;unicast;client_port=1-2"),
            None
        );
    }
}
