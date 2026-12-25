use std::collections::HashMap;

const WINDOW: usize = 16;

/// Appends a size as an unsigned LEB128 number.
///
/// # Arguments
/// * `out` - The destination.
/// * `size` - The size.
pub fn put_size(out: &mut Vec<u8>, mut size: usize) {
    while size > 0x7f {
        out.push((size & 0x7f) as u8 | 0x80);
        size >>= 7;
    }
    out.push(size as u8);
}

/// Takes a size off the front.
///
/// # Arguments
/// * `bytes` - The data; the size is gone from it afterwards.
///
/// # Returns
/// The size, or `None` when it is cut short or too long.
pub fn take_size(bytes: &mut &[u8]) -> Option<usize> {
    let mut size = 0;
    for shift in (0..usize::BITS).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        size |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(size);
        }
    }
    None
}

/// Writes data as its new parts and references to what is already known, however far away.
///
/// # Arguments
/// * `known` - The bytes the reader will have.
/// * `data` - The bytes to write.
///
/// # Returns
/// What [`unfold`] needs beside the known bytes.
pub fn fold(known: &[u8], data: &[u8]) -> Vec<u8> {
    let places: HashMap<&[u8], usize> = (0..)
        .zip(known.windows(WINDOW))
        .map(|(place, window)| (window, place))
        .collect();
    let mut out = Vec::new();
    put_size(&mut out, data.len());
    let (mut at, mut written) = (0, 0);
    while let Some(window) = data.get(at..at + WINDOW) {
        let Some(&place) = places.get(window) else {
            at += 1;
            continue;
        };
        let earlier = known[..place].iter().rev();
        let before = shared(data[written..at].iter().rev(), earlier);
        let after = shared(data[at..].iter(), known[place..].iter());
        let fresh = &data[written..at - before];
        put_size(&mut out, fresh.len());
        out.extend_from_slice(fresh);
        put_size(&mut out, place - before);
        put_size(&mut out, before + after);
        at += after;
        written = at;
    }
    put_size(&mut out, data.len() - written);
    out.extend_from_slice(&data[written..]);
    out
}

/// Counts how long two runs of bytes stay equal.
///
/// # Arguments
/// * `left` - One run.
/// * `right` - The other.
///
/// # Returns
/// The number of equal bytes.
fn shared<'a>(left: impl Iterator<Item = &'a u8>, right: impl Iterator<Item = &'a u8>) -> usize {
    left.zip(right).take_while(|(a, b)| a == b).count()
}

/// Restores data written by [`fold`].
///
/// # Arguments
/// * `known` - The same known bytes.
/// * `folded` - What `fold` returned.
///
/// # Returns
/// The data, or `None` when it is damaged.
pub fn unfold(known: &[u8], mut folded: &[u8]) -> Option<Vec<u8>> {
    let len = take_size(&mut folded)?;
    let mut out = Vec::with_capacity(len.min(known.len() + folded.len()));
    while out.len() <= len {
        let fresh = take_size(&mut folded)?;
        let (fresh, rest) = folded.split_at_checked(fresh)?;
        out.extend_from_slice(fresh);
        folded = rest;
        if folded.is_empty() {
            return (out.len() == len).then_some(out);
        }
        let place = take_size(&mut folded)?;
        let end = place.checked_add(take_size(&mut folded)?)?;
        out.extend_from_slice(known.get(place..end)?);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_come_back_and_cut_or_endless_ones_are_refused() {
        for size in [0, 1, 0x7f, 0x80, 0x3fff, 0x4000, usize::MAX] {
            let mut bytes = Vec::new();
            put_size(&mut bytes, size);
            let mut rest = &bytes[..];
            assert_eq!(take_size(&mut rest), Some(size));
            assert!(rest.is_empty());
            assert_eq!(take_size(&mut &bytes[..bytes.len() - 1]), None);
        }
        assert_eq!(take_size(&mut &[0x80; 11][..]), None);
    }

    #[test]
    fn repeats_are_found_however_far_away_and_come_back_whole() {
        let known: Vec<u8> = (0..200_000u32)
            .flat_map(|number| number.wrapping_mul(2_654_435_761).to_le_bytes())
            .collect();
        let mut data = b"new start ".to_vec();
        data.extend_from_slice(&known[..300]);
        data.extend_from_slice(b"middle");
        data.extend_from_slice(&known[700_001..790_000]);
        data.extend_from_slice(b"end");
        let folded = fold(&known, &data);
        assert!(folded.len() < 60, "{} bytes", folded.len());
        assert_eq!(unfold(&known, &folded), Some(data));
        assert_eq!(unfold(&known[..700_000], &folded), None);
        for len in 0..folded.len() {
            assert_eq!(unfold(&known, &folded[..len]), None);
        }
        for index in 0..folded.len() {
            let mut damaged = folded.clone();
            damaged[index] ^= 0x5A;
            let _ = unfold(&known, &damaged);
        }
    }

    #[test]
    fn data_without_repeats_and_without_a_past_stays_as_it_is() {
        for data in [&b""[..], b"short", b"nothing of this was seen before"] {
            let folded = fold(b"", data);
            assert_eq!(folded.len(), data.len() + 2);
            assert_eq!(unfold(b"", &folded), Some(data.to_vec()));
        }
    }
}
