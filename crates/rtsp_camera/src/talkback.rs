//! Sound coming from a viewer: G.711 decoding and the buffer that evens out
//! network jitter before the phone's speaker.

use std::collections::VecDeque;

use parking_lot::Mutex;

/// Sample rate of talkback audio.
pub const TALKBACK_RATE_HZ: u32 = 8_000;
/// Samples buffered before sound starts (60 ms).
const PREBUFFER: usize = 480;
/// Most samples kept (300 ms); older ones are dropped so that a burst does
/// not delay the rest of the talk.
const CAPACITY: usize = 2_400;

/// Decodes a G.711 payload. `None` for other payload types.
#[cfg(test)]
pub fn decode_g711(payload_type: u8, payload: &[u8]) -> Option<Vec<i16>> {
    let decode = g711_decoder(payload_type)?;
    Some(payload.iter().map(|&byte| decode(byte)).collect())
}

fn g711_decoder(payload_type: u8) -> Option<fn(u8) -> i16> {
    match payload_type {
        0 => Some(ulaw_to_linear),
        8 => Some(alaw_to_linear),
        _ => None,
    }
}

fn ulaw_to_linear(byte: u8) -> i16 {
    let byte = !byte;
    let magnitude = ((i16::from(byte & 0x0F) << 3) + 0x84) << ((byte >> 4) & 7);
    if byte & 0x80 == 0 {
        magnitude - 0x84
    } else {
        0x84 - magnitude
    }
}

fn alaw_to_linear(byte: u8) -> i16 {
    let byte = byte ^ 0x55;
    let mantissa = i16::from(byte & 0x0F) << 4;
    let magnitude = match (byte >> 4) & 7 {
        0 => mantissa + 8,
        segment => (mantissa + 0x108) << (segment - 1),
    };
    if byte & 0x80 == 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// Samples waiting for the speaker.
#[derive(Default)]
pub struct TalkbackBuffer(Mutex<Buffered>);

#[derive(Default)]
struct Buffered {
    samples: VecDeque<i16>,
    playing: bool,
}

impl TalkbackBuffer {
    pub fn clear(&self) {
        *self.0.lock() = Buffered::default();
    }

    #[cfg(test)]
    pub fn push(&self, samples: &[i16]) {
        let mut buffer = self.0.lock();
        let tail = &samples[samples.len().saturating_sub(CAPACITY)..];
        let excess = (buffer.samples.len() + tail.len()).saturating_sub(CAPACITY);
        buffer.samples.drain(..excess);
        buffer.samples.extend(tail);
    }

    /// Decodes a G.711 packet straight into the buffer without allocating.
    pub fn push_g711(&self, payload_type: u8, payload: &[u8]) -> bool {
        let Some(decode) = g711_decoder(payload_type) else {
            return false;
        };
        let tail = &payload[payload.len().saturating_sub(CAPACITY)..];
        let mut buffer = self.0.lock();
        let excess = (buffer.samples.len() + tail.len()).saturating_sub(CAPACITY);
        buffer.samples.drain(..excess);
        buffer.samples.extend(tail.iter().map(|&byte| decode(byte)));
        true
    }

    /// Takes `count` samples, padded with silence when there are not enough.
    /// After running dry it waits for the prebuffer to fill again.
    pub fn read(&self, count: usize) -> Vec<i16> {
        let mut buffer = self.0.lock();
        if buffer.samples.len() >= PREBUFFER {
            buffer.playing = true;
        }
        let mut out = Vec::with_capacity(count);
        if buffer.playing {
            let available = count.min(buffer.samples.len());
            out.extend(buffer.samples.drain(..available));
            buffer.playing = available == count;
        }
        out.resize(count, 0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_known_g711_values() {
        assert_eq!(
            decode_g711(0, &[0xFF, 0x7F, 0x80, 0x00]).unwrap(),
            [0, 0, 32124, -32124]
        );
        assert_eq!(
            decode_g711(8, &[0xD5, 0x55, 0xAA, 0x2A]).unwrap(),
            [8, -8, 32256, -32256]
        );
        assert_eq!(decode_g711(97, &[1]), None);
    }

    #[test]
    fn buffer_waits_then_plays_then_waits_again() {
        let buffer = TalkbackBuffer::default();
        buffer.push(&[1; 160]);
        assert_eq!(buffer.read(160), [0; 160]);
        buffer.push(&[1; 320]);
        for _ in 0..3 {
            assert_eq!(buffer.read(160), [1; 160]);
        }
        assert_eq!(buffer.read(160), [0; 160]);
        buffer.push(&[1; 160]);
        assert_eq!(buffer.read(160), [0; 160], "prebuffers again");
    }

    #[test]
    fn a_burst_keeps_only_the_newest_samples() {
        let buffer = TalkbackBuffer::default();
        buffer.push(&[1; 2_400]);
        buffer.push(&[2; 2_400]);
        assert_eq!(buffer.read(1), [2]);
        buffer.push(&[3; 3_000]);
        assert_eq!(buffer.read(1), [3]);
    }

    #[test]
    fn push_g711_decodes_in_place_and_rejects_unknown_payload_types() {
        let buffer = TalkbackBuffer::default();
        assert!(!buffer.push_g711(97, &[0x80; 10]));
        assert!(buffer.push_g711(0, &[0x80; PREBUFFER]));
        assert_eq!(buffer.read(4), [32124; 4]);
    }
}
