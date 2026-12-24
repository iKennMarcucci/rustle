use miniz_oxide::deflate::compress_to_vec_zlib;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
const EIGHT_BIT_RGB: [u8; 5] = [8, 2, 0, 0, 0];
const CRC_POLYNOMIAL: u32 = 0xEDB8_8320;
const LEVEL: u8 = 6;

/// Encodes a picture as PNG.
///
/// # Arguments
/// * `width` - Pixels per row.
/// * `pixels` - Rows from the top, four bytes per pixel: blue, green, red and one that is ignored.
///
/// # Returns
/// The file's bytes.
pub fn encode(width: usize, pixels: &[u8]) -> Vec<u8> {
    let row = width.max(1) * 4;
    let rows: Vec<u8> = pixels
        .chunks_exact(row)
        .flat_map(|row| {
            let colours = row
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]]);
            std::iter::once(0).chain(colours)
        })
        .collect();
    let height = pixels.len() / row;
    let mut header = Vec::with_capacity(13);
    header.extend((width as u32).to_be_bytes());
    header.extend((height as u32).to_be_bytes());
    header.extend(EIGHT_BIT_RGB);
    let mut file = SIGNATURE.to_vec();
    chunk(&mut file, b"IHDR", &header);
    chunk(&mut file, b"IDAT", &compress_to_vec_zlib(&rows, LEVEL));
    chunk(&mut file, b"IEND", &[]);
    file
}

/// Adds one part of the file with its length and checksum.
///
/// # Arguments
/// * `file` - The bytes so far.
/// * `name` - The part's four letters.
/// * `data` - Its content.
fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    file.extend((data.len() as u32).to_be_bytes());
    let start = file.len();
    file.extend(name);
    file.extend(data);
    let sum = checksum(&file[start..]);
    file.extend(sum.to_be_bytes());
}

/// Computes the CRC-32 that PNG uses.
///
/// # Arguments
/// * `bytes` - The bytes to sum.
///
/// # Returns
/// The checksum.
fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
            (sum >> 1) ^ (CRC_POLYNOMIAL * (sum & 1))
        })
    })
}

#[cfg(test)]
mod tests {
    use miniz_oxide::inflate::decompress_to_vec_zlib;

    use super::*;

    #[test]
    fn a_picture_keeps_its_size_and_colours() {
        let blue = [255, 0, 0, 0];
        let red = [0, 0, 255, 9];
        let file = encode(2, &[blue, red, red, blue].concat());
        assert_eq!(file[..8], SIGNATURE);
        assert_eq!(&file[12..16], b"IHDR");
        assert_eq!(file[16..24], [0, 0, 0, 2, 0, 0, 0, 2]);
        let length = u32::from_be_bytes(file[33..37].try_into().unwrap()) as usize;
        assert_eq!(&file[37..41], b"IDAT");
        assert_eq!(
            decompress_to_vec_zlib(&file[41..41 + length]).unwrap(),
            [0, 0, 0, 255, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255]
        );
        assert_eq!(checksum(b"IEND"), 0xAE42_6082);
    }
}
