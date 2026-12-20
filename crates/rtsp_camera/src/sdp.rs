//! The session description sent in answer to DESCRIBE.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::hub::Formats;
use crate::rtp::{AUDIO_PAYLOAD_TYPE, VIDEO_CLOCK_HZ, VIDEO_PAYLOAD_TYPE};
use crate::talkback::TALKBACK_RATE_HZ;

/// Track names, used as SDP control URLs.
pub const VIDEO_TRACK: &str = "video";
pub const AUDIO_TRACK: &str = "audio";
pub const TALKBACK_TRACK: &str = "talkback";

/// Describes the camera. `talkback` adds the ONVIF backchannel track, which
/// only clients that asked for it may see.
pub fn describe(name: &str, host: &str, formats: &Formats, talkback: bool) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = if name.trim().is_empty() {
        "Camera"
    } else {
        &name
    };
    let family = if host.contains(':') { "IP6" } else { "IP4" };
    let any = if family == "IP6" { "::" } else { "0.0.0.0" };
    let mut sdp = format!(
        "v=0\r\no=- 1 1 IN {family} {host}\r\ns={name}\r\nc=IN {family} {any}\r\nt=0 0\r\n\
         a=control:*\r\na=range:npt=now-\r\n"
    );
    // `recvonly` is from the viewer's side (ONVIF Streaming 5.3).
    let direction = if talkback { "a=recvonly\r\n" } else { "" };
    if let Some((format, sets)) = &formats.video {
        let _ = write!(
            sdp,
            "m=video 0 RTP/AVP {VIDEO_PAYLOAD_TYPE}\r\n\
             a=rtpmap:{VIDEO_PAYLOAD_TYPE} H264/{VIDEO_CLOCK_HZ}\r\n\
             a=fmtp:{VIDEO_PAYLOAD_TYPE} packetization-mode=1;profile-level-id={};sprop-parameter-sets={},{}\r\n\
             a=framerate:{}\r\na=control:{VIDEO_TRACK}\r\n{direction}",
            sets.profile_level_id(),
            BASE64.encode(&sets.sps),
            BASE64.encode(&sets.pps),
            format.fps,
        );
    }
    if let Some(audio) = &formats.audio {
        let config: String = audio
            .specific_config
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect();
        let _ = write!(
            sdp,
            "m=audio 0 RTP/AVP {AUDIO_PAYLOAD_TYPE}\r\n\
             a=rtpmap:{AUDIO_PAYLOAD_TYPE} mpeg4-generic/{}/{}\r\n\
             a=fmtp:{AUDIO_PAYLOAD_TYPE} streamtype=5;profile-level-id=1;mode=AAC-hbr;sizelength=13;indexlength=3;indexdeltalength=3;config={config}\r\n\
             a=control:{AUDIO_TRACK}\r\n{direction}",
            audio.sample_rate_hz, audio.channels,
        );
    }
    if talkback {
        let _ = write!(
            sdp,
            "m=audio 0 RTP/AVP 0 8\r\na=rtpmap:0 PCMU/{TALKBACK_RATE_HZ}\r\n\
             a=rtpmap:8 PCMA/{TALKBACK_RATE_HZ}\r\na=control:{TALKBACK_TRACK}\r\na=sendonly\r\n"
        );
    }
    sdp
}
