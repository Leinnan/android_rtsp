//! RTP packetization (RFC 3550, 6184 and 3640), framed for interleaving on
//! the RTSP connection, and RTCP sender reports.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Largest RTP payload. Keeps packets inside an ordinary MTU for clients
/// that forward them over UDP.
const MAX_PAYLOAD: usize = 1400;
/// RTP clock of H.264 video.
pub const VIDEO_CLOCK_HZ: u32 = 90_000;
/// Dynamic payload types used in the SDP.
pub const VIDEO_PAYLOAD_TYPE: u8 = 96;
pub const AUDIO_PAYLOAD_TYPE: u8 = 97;

/// One outgoing RTP stream of one viewer.
#[derive(Debug)]
pub struct RtpStream {
    /// Interleaved channel of the RTP packets; RTCP uses the next one.
    channel: u8,
    payload_type: u8,
    clock_hz: u32,
    ssrc: u32,
    sequence: u16,
    /// Added to every timestamp, so streams don't start at a known value.
    offset: u32,
    packets: u32,
    octets: u32,
}

impl RtpStream {
    pub fn new(channel: u8, payload_type: u8, clock_hz: u32) -> Self {
        Self {
            channel,
            payload_type,
            clock_hz,
            ssrc: rand::random(),
            sequence: rand::random(),
            offset: rand::random(),
            packets: 0,
            octets: 0,
        }
    }

    pub const fn channel(&self) -> u8 {
        self.channel
    }

    pub const fn ssrc(&self) -> u32 {
        self.ssrc
    }

    pub const fn next_sequence(&self) -> u16 {
        self.sequence
    }

    /// The RTP timestamp of a media time.
    #[expect(clippy::cast_possible_truncation, reason = "RTP timestamps wrap")]
    pub fn timestamp(&self, pts: Duration) -> u32 {
        // Rounded, as encoders round media times down to microseconds.
        let ticks = (pts.as_micros() * u128::from(self.clock_hz) + 500_000) / 1_000_000;
        self.offset.wrapping_add(ticks as u32)
    }

    fn packet(&mut self, out: &mut Vec<u8>, timestamp: u32, marker: bool, payload: &[&[u8]]) {
        let size: usize = payload.iter().map(|part| part.len()).sum();
        let length = u16::try_from(12 + size).unwrap_or(u16::MAX);
        out.extend_from_slice(&[b'$', self.channel]);
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&[0x80, self.payload_type | (u8::from(marker) << 7)]);
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&timestamp.to_be_bytes());
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        for part in payload {
            out.extend_from_slice(part);
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.packets = self.packets.wrapping_add(1);
        self.octets = self
            .octets
            .wrapping_add(u32::try_from(size).unwrap_or_default());
    }

    /// Appends the packets of one H.264 picture: whole NAL units where they
    /// fit, FU-A fragments otherwise. The last packet carries the marker.
    pub fn write_h264<'a>(
        &mut self,
        out: &mut Vec<u8>,
        pts: Duration,
        nals: impl Iterator<Item = &'a [u8]>,
    ) {
        let timestamp = self.timestamp(pts);
        let nals: Vec<&'a [u8]> = nals.filter(|nal| !nal.is_empty()).collect();
        let total: usize = nals.iter().map(|nal| nal.len()).sum();
        let packets = total / MAX_PAYLOAD + nals.len();
        out.reserve(total + packets * 18);
        let mut nals = nals.into_iter().peekable();
        while let Some(nal) = nals.next() {
            let last_nal = nals.peek().is_none();
            if nal.len() <= MAX_PAYLOAD {
                self.packet(out, timestamp, last_nal, &[nal]);
                continue;
            }
            let indicator = (nal[0] & 0xE0) | 28;
            let mut fragments = nal[1..].chunks(MAX_PAYLOAD - 2).peekable();
            let mut start = 0x80;
            while let Some(fragment) = fragments.next() {
                let end = fragments.peek().is_none();
                let header = start | (u8::from(end) << 6) | (nal[0] & 0x1F);
                self.packet(
                    out,
                    timestamp,
                    last_nal && end,
                    &[&[indicator, header], fragment],
                );
                start = 0;
            }
        }
    }

    /// Appends one AAC frame (RFC 3640 `AAC-hbr`).
    pub fn write_aac(&mut self, out: &mut Vec<u8>, pts: Duration, frame: &[u8]) {
        // The size field has 13 bits.
        let Some(size) = u16::try_from(frame.len()).ok().filter(|s| *s < 1 << 13) else {
            return;
        };
        let [high, low] = (size << 3).to_be_bytes();
        let timestamp = self.timestamp(pts);
        let packets = frame.len() / (MAX_PAYLOAD - 4) + 1;
        out.reserve(frame.len() + packets * 20);
        let mut fragments = frame.chunks(MAX_PAYLOAD - 4).peekable();
        while let Some(fragment) = fragments.next() {
            let last = fragments.peek().is_none();
            self.packet(out, timestamp, last, &[&[0, 16, high, low], fragment]);
        }
    }

    /// Appends a sender report tying `pts` to the wall clock, which is how
    /// players line up audio and video.
    pub fn write_sender_report(&self, out: &mut Vec<u8>, pts: Duration, wall: SystemTime) {
        const NTP_TO_UNIX_SECS: u64 = 2_208_988_800;
        let since_epoch = wall.duration_since(UNIX_EPOCH).unwrap_or_default();
        let secs = since_epoch.as_secs().wrapping_add(NTP_TO_UNIX_SECS);
        let fraction = (u64::from(since_epoch.subsec_nanos()) << 32) / 1_000_000_000;
        let ntp = (secs << 32) | fraction;

        let name = b"camera";
        out.extend_from_slice(&[b'$', self.channel + 1, 0, 28 + 20]);
        out.extend_from_slice(&[0x80, 200, 0, 6]);
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        out.extend_from_slice(&ntp.to_be_bytes());
        out.extend_from_slice(&self.timestamp(pts).to_be_bytes());
        out.extend_from_slice(&self.packets.to_be_bytes());
        out.extend_from_slice(&self.octets.to_be_bytes());
        // SDES with a CNAME: 4 header + 4 SSRC + 2 item + 6 name + 4 padding.
        out.extend_from_slice(&[0x81, 202, 0, 4]);
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        out.extend_from_slice(&[1, 6]);
        out.extend_from_slice(name);
        out.extend_from_slice(&[0; 4]);
    }
}

/// Payload type and payload of an incoming RTP packet.
pub fn parse_packet(packet: &[u8]) -> Option<(u8, &[u8])> {
    let first = *packet.first()?;
    if first >> 6 != 2 {
        return None;
    }
    let payload_type = packet.get(1)? & 0x7F;
    let mut start = 12 + usize::from(first & 0x0F) * 4;
    if first & 0x10 != 0 {
        let words = packet.get(start + 2..start + 4)?;
        start += 4 + usize::from(u16::from_be_bytes([words[0], words[1]])) * 4;
    }
    let padding = if first & 0x20 != 0 {
        usize::from(*packet.last()?)
    } else {
        0
    };
    let payload = packet.get(start..packet.len().checked_sub(padding)?)?;
    Some((payload_type, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets(mut data: &[u8]) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let [b'$', _, high, low, rest @ ..] = data {
            let length = usize::from(u16::from_be_bytes([*high, *low]));
            packets.push(rest[..length].to_vec());
            data = &rest[length..];
        }
        assert!(data.is_empty());
        packets
    }

    #[test]
    fn large_nals_are_fragmented_and_reassemble() {
        let mut nal = vec![0x65];
        nal.extend((0..5000_u32).map(|i| u8::try_from(i % 251).unwrap()));
        let mut stream = RtpStream::new(0, VIDEO_PAYLOAD_TYPE, VIDEO_CLOCK_HZ);
        let mut out = Vec::new();
        let sps: &[u8] = &[0x67, 1];
        stream.write_h264(&mut out, Duration::from_secs(1), [sps, &nal].into_iter());
        let packets = packets(&out);
        assert_eq!(packets.len(), 5);
        let markers: Vec<bool> = packets.iter().map(|p| p[1] & 0x80 != 0).collect();
        assert_eq!(markers, [false, false, false, false, true]);
        assert_eq!(&packets[0][12..], sps);

        let mut rebuilt = vec![(packets[1][12] & 0xE0) | (packets[1][13] & 0x1F)];
        for packet in &packets[1..] {
            assert!(packet.len() <= MAX_PAYLOAD + 12);
            rebuilt.extend_from_slice(&packet[14..]);
        }
        assert_eq!(rebuilt, nal);
        assert_eq!(packets[1][13] & 0xC0, 0x80, "start bit");
        assert_eq!(packets[4][13] & 0xC0, 0x40, "end bit");
    }

    #[test]
    fn a_nal_of_exactly_one_payload_is_not_fragmented() {
        let mut stream = RtpStream::new(0, 96, 90_000);
        let mut out = Vec::new();
        let nal = vec![0x41; MAX_PAYLOAD];
        stream.write_h264(&mut out, Duration::ZERO, [nal.as_slice()].into_iter());
        assert_eq!(packets(&out).len(), 1);
    }

    #[test]
    fn aac_carries_its_size() {
        let mut stream = RtpStream::new(2, AUDIO_PAYLOAD_TYPE, 48_000);
        let mut out = Vec::new();
        stream.write_aac(&mut out, Duration::ZERO, &[7; 300]);
        let packet = &packets(&out)[0];
        assert_eq!(&packet[12..14], &[0, 16]);
        assert_eq!(u16::from_be_bytes([packet[14], packet[15]]) >> 3, 300);
        assert_eq!(packet.len(), 12 + 4 + 300);
    }

    #[test]
    fn sender_report_lengths_match() {
        let stream = RtpStream::new(0, 96, 90_000);
        let mut out = Vec::new();
        stream.write_sender_report(&mut out, Duration::ZERO, SystemTime::now());
        let report = &packets(&out)[0];
        assert_eq!(report.len(), 48);
        let first = (usize::from(report[3]) + 1) * 4;
        assert_eq!(report[first + 1], 202);
        assert_eq!(first + (usize::from(report[first + 3]) + 1) * 4, 48);
    }

    #[test]
    fn incoming_packets_survive_extensions_padding_and_garbage() {
        let mut packet = vec![0x80 | 0x10 | 0x20, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        packet.extend([0xBE, 0xDE, 0, 1, 1, 2, 3, 4]);
        packet.extend([50, 51, 0, 2]);
        assert_eq!(parse_packet(&packet), Some((8, &[50, 51][..])));
        assert_eq!(parse_packet(&[]), None);
        assert_eq!(parse_packet(&[0x80, 0]), None);
        let mut bad_padding = vec![0xA0; 12];
        bad_padding.push(255);
        assert_eq!(parse_packet(&bad_padding), None);
    }
}
