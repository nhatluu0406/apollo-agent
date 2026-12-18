//! Fixed-length `diagnostics.pref` record (v1). See `docs/development-diagnostics.md`.

use thiserror::Error;

pub const PREF_RECORD_LEN: usize = 64;
const MAGIC: &[u8; 8] = b"APOLDIAG";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefState {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefWriter {
    RunnerInit,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrefRecord {
    pub state: PrefState,
    pub updated_utc_secs: u32,
    pub writer: PrefWriter,
    pub generation: u32,
}

impl PrefRecord {
    pub const VERSION: u8 = 1;

    pub fn encode_on_runner_init(updated_utc_secs: u32) -> [u8; PREF_RECORD_LEN] {
        Self {
            state: PrefState::On,
            updated_utc_secs,
            writer: PrefWriter::RunnerInit,
            generation: 1,
        }
        .to_bytes()
    }

    pub fn encode(
        state: PrefState,
        writer: PrefWriter,
        updated_utc_secs: u32,
        generation: u32,
    ) -> [u8; PREF_RECORD_LEN] {
        Self {
            state,
            updated_utc_secs,
            writer,
            generation,
        }
        .to_bytes()
    }

    pub fn to_bytes(self) -> [u8; PREF_RECORD_LEN] {
        let mut buf = [b' '; PREF_RECORD_LEN];
        buf[..8].copy_from_slice(MAGIC);
        buf[8] = b'0' + Self::VERSION;
        buf[9] = match self.state {
            PrefState::On => b'O',
            PrefState::Off => b'F',
        };
        write_ascii_u32(&mut buf[10..20], self.updated_utc_secs);
        let writer_tag = match self.writer {
            PrefWriter::RunnerInit => b"runner_init",
            PrefWriter::Desktop => b"desktop    ",
        };
        buf[20..31].copy_from_slice(writer_tag);
        buf[31] = b'\n';
        write_ascii_u32(&mut buf[32..42], self.generation);
        let crc = crc32fast::hash(&buf[..42]);
        buf[42..46].copy_from_slice(&crc.to_le_bytes());
        buf
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PrefDecodeError> {
        if bytes.len() != PREF_RECORD_LEN {
            return Err(PrefDecodeError::Length);
        }
        if &bytes[..8] != MAGIC {
            return Err(PrefDecodeError::Magic);
        }
        let version = bytes[8].wrapping_sub(b'0');
        if version != Self::VERSION {
            return Err(PrefDecodeError::Version);
        }
        let state = match bytes[9] {
            b'O' => PrefState::On,
            b'F' => PrefState::Off,
            _ => return Err(PrefDecodeError::State),
        };
        let updated_utc_secs = parse_ascii_u32(&bytes[10..20]).ok_or(PrefDecodeError::Timestamp)?;
        let writer = match &bytes[20..31] {
            b"runner_init" => PrefWriter::RunnerInit,
            b"desktop    " => PrefWriter::Desktop,
            _ => return Err(PrefDecodeError::Writer),
        };
        if bytes[31] != b'\n' {
            return Err(PrefDecodeError::Layout);
        }
        let generation = parse_ascii_u32(&bytes[32..42]).ok_or(PrefDecodeError::Generation)?;
        if generation == 0 {
            return Err(PrefDecodeError::Generation);
        }
        let expected_crc = u32::from_le_bytes(bytes[42..46].try_into().unwrap());
        let actual_crc = crc32fast::hash(&bytes[..42]);
        if expected_crc != actual_crc {
            return Err(PrefDecodeError::Crc);
        }
        Ok(Self {
            state,
            updated_utc_secs,
            writer,
            generation,
        })
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PrefDecodeError {
    #[error("invalid length")]
    Length,
    #[error("invalid magic")]
    Magic,
    #[error("unsupported version")]
    Version,
    #[error("invalid state")]
    State,
    #[error("invalid timestamp")]
    Timestamp,
    #[error("invalid writer tag")]
    Writer,
    #[error("invalid layout")]
    Layout,
    #[error("checksum mismatch")]
    Crc,
    #[error("invalid generation")]
    Generation,
}

fn write_ascii_u32(dst: &mut [u8], value: u32) {
    let s = format!("{value:010}");
    dst[..s.len()].copy_from_slice(s.as_bytes());
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_on_runner() {
        let encoded = PrefRecord::encode(PrefState::On, PrefWriter::RunnerInit, 1_700_000_000, 1);
        let decoded = PrefRecord::decode(&encoded).unwrap();
        assert_eq!(decoded.state, PrefState::On);
        assert_eq!(decoded.writer, PrefWriter::RunnerInit);
        assert_eq!(decoded.updated_utc_secs, 1_700_000_000);
        assert_eq!(decoded.generation, 1);
    }

    #[test]
    fn bad_crc_rejected() {
        let mut encoded = PrefRecord::encode(PrefState::Off, PrefWriter::Desktop, 2, 3);
        encoded[42] ^= 0xFF;
        assert_eq!(PrefRecord::decode(&encoded), Err(PrefDecodeError::Crc));
    }
}
