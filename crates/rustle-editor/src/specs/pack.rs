use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use rustle_core::repeats::{fold, put_size, unfold};

use super::Spec;
use super::codec::{Reader, Writer};

const MAGIC: &[u8; 5] = b"RSPC\x04";
const DEFLATE_LEVEL: u8 = 10;
const SAMPLE_BYTES: usize = 16;
const MIN_SAVED_BYTES: usize = 200;

pub type Decompress = fn(&[u8], usize) -> Option<Vec<u8>>;

#[derive(Debug, Clone)]
struct Chunk {
    offset: usize,
    stored: usize,
    folded: usize,
    base: Option<usize>,
    description: Option<String>,
}

struct Stored {
    base: Option<usize>,
    folded: usize,
    bytes: Vec<u8>,
}

pub struct SpecPack {
    data: Cow<'static, [u8]>,
    names: Vec<(String, usize)>,
    chunks: Vec<Chunk>,
    decompress: Decompress,
    cache: Mutex<HashMap<usize, Option<Arc<Spec>>>>,
}

/// Compresses a chunk of the committed pack as small as DEFLATE makes it.
///
/// # Arguments
/// * `raw` - The encoded spec.
///
/// # Returns
/// The compressed bytes.
pub fn deflate(raw: &[u8]) -> Option<Vec<u8>> {
    Some(compress_to_vec(raw, DEFLATE_LEVEL))
}

/// Restores a chunk of the committed pack.
///
/// # Arguments
/// * `data` - The compressed bytes.
/// * `raw_len` - The size before compression.
///
/// # Returns
/// The encoded spec, or `None` when the data does not give exactly that size.
pub fn inflate(data: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    decompress_to_vec_with_limit(data, raw_len)
        .ok()
        .filter(|raw| raw.len() == raw_len)
}

/// Builds a spec pack: one compressed chunk per command behind a sorted name index with root descriptions.
///
/// # Arguments
/// * `entries` - Each spec with the key it is loaded by (a command name or a `loadSpec` path).
/// * `compress` - Returns smaller bytes, or `None` to store a chunk as it is.
///
/// # Returns
/// The pack; root names that no key claims are indexed too.
pub fn encode(entries: &[(String, Spec)], compress: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Vec<u8> {
    let mut names = BTreeMap::new();
    for (chunk, (key, _)) in entries.iter().enumerate() {
        names.insert(key.clone(), chunk);
    }
    for (chunk, (_, spec)) in entries.iter().enumerate() {
        for name in &spec.names {
            names.entry(name.clone()).or_insert(chunk);
        }
    }
    let mut index = Vec::new();
    put_size(&mut index, names.len());
    for (name, chunk) in &names {
        put_size(&mut index, name.len());
        index.extend_from_slice(name.as_bytes());
        put_size(&mut index, *chunk);
    }
    let smaller = |raw: &[u8]| {
        compress(raw)
            .filter(|packed| packed.len() < raw.len())
            .unwrap_or_else(|| raw.to_vec())
    };
    let raws: Vec<Vec<u8>> = entries
        .iter()
        .map(|(_, spec)| Writer::chunk(spec))
        .collect();
    let mut data = Vec::new();
    put_size(&mut index, entries.len());
    for ((_, spec), chunk) in entries.iter().zip(store(&raws, smaller)) {
        let base = chunk.base.map_or(0, |base| base + 1);
        for number in [base, chunk.bytes.len(), chunk.folded] {
            put_size(&mut index, number);
        }
        let description = spec.description.as_deref().unwrap_or_default();
        put_size(&mut index, description.len());
        index.extend_from_slice(description.as_bytes());
        data.extend_from_slice(&chunk.bytes);
    }
    let stored = smaller(&index);
    let mut out = MAGIC.to_vec();
    put_size(&mut out, stored.len());
    put_size(&mut out, index.len());
    out.extend_from_slice(&stored);
    out.extend_from_slice(&data);
    out
}

/// Compresses chunks, each on its own or as its differences from the one it repeats most.
///
/// # Arguments
/// * `raws` - The encoded specs.
/// * `smaller` - Compresses bytes when that makes them smaller.
///
/// # Returns
/// The stored chunks in the same order; the base of a chunk never has a base itself.
fn store(raws: &[Vec<u8>], smaller: impl Fn(&[u8]) -> Vec<u8>) -> Vec<Stored> {
    let mut chunks: Vec<Stored> = raws
        .iter()
        .map(|raw| Stored {
            base: None,
            folded: raw.len(),
            bytes: smaller(raw),
        })
        .collect();
    let mut holders: HashMap<&[u8], BTreeSet<usize>> = HashMap::new();
    for (chunk, raw) in raws.iter().enumerate() {
        for sample in raw.as_chunks::<SAMPLE_BYTES>().0 {
            holders.entry(sample).or_default().insert(chunk);
        }
    }
    let mut largest_first: Vec<usize> = (0..raws.len()).collect();
    largest_first.sort_by_key(|chunk| Reverse(raws[*chunk].len()));
    let mut bases = BTreeSet::new();
    for chunk in largest_first {
        let samples: BTreeSet<&[u8]> = raws[chunk].windows(SAMPLE_BYTES).collect();
        let mut repeats: BTreeMap<usize, usize> = BTreeMap::new();
        for holder in samples
            .iter()
            .filter_map(|sample| holders.get(sample))
            .flatten()
        {
            if *holder != chunk && chunks[*holder].base.is_none() {
                *repeats.entry(*holder).or_default() += 1;
            }
        }
        let best = repeats.into_iter().max_by_key(|(_, count)| *count);
        let Some((base, _)) = best.filter(|_| !bases.contains(&chunk)) else {
            continue;
        };
        let folded = fold(&raws[base], &raws[chunk]);
        let bytes = smaller(&folded);
        if bytes.len() + MIN_SAVED_BYTES < chunks[chunk].bytes.len() {
            chunks[chunk] = Stored {
                base: Some(base),
                folded: folded.len(),
                bytes,
            };
            bases.insert(base);
        }
    }
    chunks
}

impl SpecPack {
    /// Reads a pack's index; commands are decoded on first use.
    ///
    /// # Arguments
    /// * `data` - The pack, usually embedded in the binary.
    /// * `decompress` - Restores a compressed chunk of a known size.
    ///
    /// # Returns
    /// The pack, or `None` when the index is damaged.
    pub fn open(data: impl Into<Cow<'static, [u8]>>, decompress: Decompress) -> Option<Self> {
        let data = data.into();
        let mut header = Reader::new(&data);
        if header.take(MAGIC.len())? != MAGIC {
            return None;
        }
        let (stored, raw) = (header.number()?, header.number()?);
        let index = restore(header.take(stored)?, raw, decompress)?;
        let mut offset = data.len() - header.rest().len();
        let mut reader = Reader::new(&index);
        let count = reader.count()?;
        let mut names = Vec::with_capacity(count);
        for _ in 0..count {
            let len = reader.count()?;
            let name = std::str::from_utf8(reader.take(len)?).ok()?.to_string();
            names.push((name, reader.number()?));
        }
        let count = reader.count()?;
        let mut chunks = Vec::with_capacity(count);
        for _ in 0..count {
            let base = reader.number()?.checked_sub(1);
            let (stored, folded) = (reader.number()?, reader.number()?);
            let len = reader.count()?;
            let description = std::str::from_utf8(reader.take(len)?).ok()?;
            chunks.push(Chunk {
                offset,
                stored,
                folded,
                base,
                description: (!description.is_empty()).then(|| description.to_string()),
            });
            offset = offset.checked_add(stored)?;
        }
        let sorted = names.windows(2).all(|pair| pair[0].0 < pair[1].0);
        let linked = names.iter().all(|(_, chunk)| *chunk < chunks.len())
            && chunks
                .iter()
                .filter_map(|chunk| chunk.base)
                .all(|base| chunks.get(base).is_some_and(|base| base.base.is_none()));
        let whole = reader.rest().is_empty() && offset == data.len();
        drop(index);
        (whole && sorted && linked).then(|| Self {
            data,
            names,
            chunks,
            decompress,
            cache: Mutex::new(HashMap::new()),
        })
    }

    /// Returns every indexed name in order.
    ///
    /// # Returns
    /// Command names and `loadSpec` paths.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(|(name, _)| name.as_str())
    }

    /// Tells whether a name has a spec without decoding it.
    ///
    /// # Arguments
    /// * `name` - A command name or `loadSpec` path.
    ///
    /// # Returns
    /// True when the index holds it.
    pub fn contains(&self, name: &str) -> bool {
        self.chunk_of(name).is_some()
    }

    /// Returns a command's root description without decoding its spec.
    ///
    /// # Arguments
    /// * `name` - A command name or `loadSpec` path.
    ///
    /// # Returns
    /// The description, or `None`.
    pub fn describe(&self, name: &str) -> Option<&str> {
        self.chunks
            .get(self.chunk_of(name)?)?
            .description
            .as_deref()
    }

    /// Returns a command's spec, decoding it the first time.
    ///
    /// # Arguments
    /// * `name` - A command name or `loadSpec` path.
    ///
    /// # Returns
    /// The spec, or `None` when unknown or damaged.
    pub fn get(&self, name: &str) -> Option<Arc<Spec>> {
        let chunk = self.chunk_of(name)?;
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .entry(chunk)
            .or_insert_with(|| self.decode(chunk).map(Arc::new))
            .clone()
    }

    /// Finds the chunk that holds a name.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// The chunk index, or `None`.
    fn chunk_of(&self, name: &str) -> Option<usize> {
        self.names
            .binary_search_by(|(key, _)| key.as_str().cmp(name))
            .ok()
            .map(|found| self.names[found].1)
    }

    /// Decompresses and decodes one chunk.
    ///
    /// # Arguments
    /// * `chunk` - The chunk index.
    ///
    /// # Returns
    /// The spec, or `None` when damaged.
    fn decode(&self, chunk: usize) -> Option<Spec> {
        let chunk = self.chunks.get(chunk)?;
        let folded = self.unpack(chunk)?;
        let Some(base) = chunk.base else {
            return Reader::chunk(&folded);
        };
        let base = self.unpack(self.chunks.get(base)?)?;
        Reader::chunk(&unfold(&base, &folded)?)
    }

    /// Decompresses one chunk.
    ///
    /// # Arguments
    /// * `chunk` - The chunk.
    ///
    /// # Returns
    /// Its bytes, still without those it shares with its base, or `None` when damaged.
    fn unpack(&self, chunk: &Chunk) -> Option<Cow<'_, [u8]>> {
        let end = chunk.offset.checked_add(chunk.stored)?;
        restore(
            self.data.get(chunk.offset..end)?,
            chunk.folded,
            self.decompress,
        )
    }
}

/// Decompresses stored bytes unless they were stored as they are.
///
/// # Arguments
/// * `stored` - The bytes in the pack.
/// * `raw` - Their size before compression.
/// * `decompress` - Restores compressed bytes of a known size.
///
/// # Returns
/// The bytes, or `None` when damaged.
fn restore(stored: &[u8], raw: usize, decompress: Decompress) -> Option<Cow<'_, [u8]>> {
    if stored.len() == raw {
        Some(Cow::Borrowed(stored))
    } else {
        decompress(stored, raw).map(Cow::Owned)
    }
}
