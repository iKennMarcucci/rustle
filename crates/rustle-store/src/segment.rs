use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

use crate::platform::{CODECS, private_file};

pub const ROTATE_AT: u64 = 1024 * 1024;
pub const FILE_HEADER: &[u8; 5] = b"RSSG\x01";
const FRAME_HEADER: usize = 13;
const CODEC_RAW: u8 = 0;
const DEFLATE_LEVEL: u8 = 6;
pub const MIN_COMPRESSED: usize = 64;
const PREFIX: &str = "seg-";
const SUFFIX: &str = ".bin";
const CRC_TABLE: [u32; 256] = crc_table();

pub const DEFLATE: Codec = Codec {
    id: 2,
    encode: deflate_encode,
    decode: deflate_decode,
};

pub struct Codec {
    pub id: u8,
    pub encode: fn(&[u8]) -> Option<Vec<u8>>,
    pub decode: fn(&[u8], usize) -> Option<Vec<u8>>,
}

/// Builds the CRC-32 (IEEE) lookup table.
///
/// # Returns
/// The 256 entries.
const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

/// Computes the CRC-32 (IEEE) of some bytes.
///
/// # Arguments
/// * `bytes` - The data.
///
/// # Returns
/// The checksum.
pub fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, byte| {
        CRC_TABLE[usize::from((crc as u8) ^ byte)] ^ (crc >> 8)
    })
}

/// Compresses bytes with DEFLATE.
///
/// # Arguments
/// * `raw` - The data.
///
/// # Returns
/// The compressed bytes, or `None` when they would not be smaller.
pub fn deflate_encode(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < MIN_COMPRESSED {
        return None;
    }
    let out = compress_to_vec(raw, DEFLATE_LEVEL);
    (out.len() < raw.len()).then_some(out)
}

/// Decompresses DEFLATE data of a known size.
///
/// # Arguments
/// * `data` - The compressed bytes.
/// * `raw_len` - The size before compression.
///
/// # Returns
/// The original bytes, or `None` when the data does not decode to exactly that size.
pub fn deflate_decode(data: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    decompress_to_vec_with_limit(data, raw_len)
        .ok()
        .filter(|out| out.len() == raw_len)
}

/// Builds a frame: length, checksum, codec, original length and payload.
///
/// # Arguments
/// * `raw` - The encoded block.
///
/// # Returns
/// The frame, compressed with the system's first codec when that is smaller.
pub fn encode_frame(raw: &[u8]) -> Vec<u8> {
    let (codec, payload) = CODECS
        .first()
        .and_then(|codec| Some((codec.id, (codec.encode)(raw)?)))
        .unwrap_or_else(|| (CODEC_RAW, raw.to_vec()));
    let mut body = Vec::with_capacity(5 + payload.len());
    body.push(codec);
    body.extend_from_slice(&u32::try_from(raw.len()).unwrap_or(u32::MAX).to_le_bytes());
    body.extend_from_slice(&payload);
    let mut frame = Vec::with_capacity(FRAME_HEADER + payload.len());
    frame.extend_from_slice(
        &u32::try_from(payload.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    frame.extend_from_slice(&crc32(&body).to_le_bytes());
    frame.extend_from_slice(&body);
    frame
}

/// Checks a frame and returns the encoded block in it.
///
/// # Arguments
/// * `frame` - One whole frame.
///
/// # Returns
/// The original bytes, or `None` when the frame is torn, damaged or uses an unknown codec.
pub fn decode_frame(frame: &[u8]) -> Option<Vec<u8>> {
    let length = usize::try_from(u32::from_le_bytes(frame.get(0..4)?.try_into().ok()?)).ok()?;
    let crc = u32::from_le_bytes(frame.get(4..8)?.try_into().ok()?);
    let body = frame.get(8..)?;
    if body.len() != length + 5 || crc32(body) != crc {
        return None;
    }
    let raw_len = usize::try_from(u32::from_le_bytes(body.get(1..5)?.try_into().ok()?)).ok()?;
    let payload = &body[5..];
    if body[0] == CODEC_RAW {
        return (payload.len() == raw_len).then(|| payload.to_vec());
    }
    let codec = CODECS.iter().find(|codec| codec.id == body[0])?;
    (codec.decode)(payload, raw_len)
}

/// Names a segment file.
///
/// # Arguments
/// * `number` - The segment number.
///
/// # Returns
/// `seg-NNNNNN.bin`.
pub fn segment_name(number: u32) -> String {
    format!("{PREFIX}{number:06}{SUFFIX}")
}

/// Reads the number from a segment file name.
///
/// # Arguments
/// * `name` - A file name.
///
/// # Returns
/// The number, or `None` for other names.
pub fn segment_number(name: &str) -> Option<u32> {
    let digits = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    if digits.len() < 6 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Appends a frame to a segment file, creating it owner-only with its header first.
///
/// # Arguments
/// * `path` - The segment file.
/// * `frame` - The frame.
///
/// # Returns
/// The frame's offset and the bytes added to the file.
///
/// # Errors
/// Returns the I/O error.
pub fn append_frame(path: &Path, frame: &[u8]) -> io::Result<(u64, u64)> {
    let mut file = private_file(OpenOptions::new().create(true).append(true)).open(path)?;
    let mut offset = file.metadata()?.len();
    let mut added = 0;
    if offset == 0 {
        file.write_all(FILE_HEADER)?;
        offset = FILE_HEADER.len() as u64;
        added = offset;
    }
    file.write_all(frame)?;
    Ok((offset, added + frame.len() as u64))
}

/// Reads and checks one frame of a segment file.
///
/// # Arguments
/// * `path` - The segment file.
/// * `offset` - Where the frame starts.
/// * `length` - The frame's size.
///
/// # Returns
/// The encoded block, or `None` when the file is missing, short or damaged there.
pub fn read_frame(path: &Path, offset: u64, length: u64) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0u8; FILE_HEADER.len()];
    file.read_exact(&mut header).ok()?;
    if &header != FILE_HEADER {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut frame = vec![0u8; usize::try_from(length).ok()?];
    file.read_exact(&mut frame).ok()?;
    decode_frame(&frame)
}
