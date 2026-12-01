//! What conversions derive from package parts, kept across conversions
//! (`ConvertOptions::part_cache`).
//!
//! Converting an edited document again finds most of its package unchanged:
//! the same embedded fonts, the same pictures. Inflating, deobfuscating and
//! decoding them again was most of such a conversion for a document that
//! embeds its fonts. The zip central directory already names each entry's
//! CRC-32 and sizes, so an entry that agrees on its name, CRC-32, size and
//! compressed size is taken to hold the same bytes (up to a CRC-32 collision
//! at equal sizes, which is why the cache is opt-in and meant for documents of
//! one origin) and what was derived from it is handed back.
//!
//! A conversion turns the cache on for its own duration ([`scoped`]), per
//! thread, like the compression policy. The caches themselves are shared by
//! every thread, bounded by size, least recently used first out.
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;
use std::io::{Read, Seek};
use std::sync::{Arc, Mutex};

use crate::model::EmbeddedImage;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
}

/// Restores the setting in effect before [`scoped`].
pub(crate) struct Scope(bool);

impl Drop for Scope {
    fn drop(&mut self) {
        ON.with(|on| on.set(self.0));
    }
}

/// Use the part cache on this thread (or not) until the guard drops.
pub(crate) fn scoped(on: bool) -> Scope {
    Scope(ON.with(|cell| cell.replace(on)))
}

/// Whether this thread's conversion uses the part cache.
pub(crate) fn enabled() -> bool {
    ON.with(Cell::get)
}

/// A package entry as the central directory describes it.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct PartKey {
    name: String,
    crc32: u32,
    size: u64,
    compressed_size: u64,
}

impl PartKey {
    /// The entry `name` of `zip`, read from the central directory (no data
    /// is read). `None` when there is no such entry.
    pub(crate) fn of<R: Read + Seek>(zip: &zip::ZipArchive<R>, name: &str) -> Option<PartKey> {
        let entry = zip.by_index_data(zip.index_for_name(name)?).ok()?;
        Some(PartKey {
            name: name.to_string(),
            crc32: entry.crc32(),
            size: entry.size(),
            compressed_size: entry.compressed_size(),
        })
    }
}

/// What a conversion derives from a part, by the use it makes of it.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) enum PartUse {
    /// An embedded font, deobfuscated with this `w:fontKey`.
    Font(Option<String>),
    /// A picture.
    Media,
}

/// A part as a conversion uses it.
#[derive(Clone)]
pub(crate) enum Part {
    /// An embedded font program, `None` when it cannot be used.
    Font(Option<Arc<Vec<u8>>>),
    /// A picture, `None` when it cannot be read.
    Media(Option<Arc<EmbeddedImage>>),
}

impl Part {
    fn size(&self) -> usize {
        match self {
            Part::Font(data) => data.as_ref().map_or(0, |data| data.len()),
            Part::Media(image) => image.as_ref().map_or(0, |image| image.data.len()),
        }
    }
}

/// Parts kept at most: 64 MiB, and as many entries as a large document
/// has pictures.
static PARTS: Lru<(PartKey, PartUse), Part> = Lru::new(64 << 20, 4096, |_, part| part.size());

/// `make(zip)`, the part `name` as `usage` derives it, from the cache when
/// this conversion uses it and an earlier one derived the same entry.
pub(crate) fn part<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    usage: PartUse,
    make: impl FnOnce(&mut zip::ZipArchive<R>) -> Part,
) -> Part {
    match enabled().then(|| PartKey::of(zip, name)).flatten() {
        Some(key) => PARTS.get_or_insert_with((key, usage), || make(zip)),
        None => make(zip),
    }
}

/// Entries kept up to `budget` bytes (as `size` counts key and value) and `max_entries`
/// entries, least recently used first out.
pub(crate) struct Lru<K, V> {
    budget: usize,
    max_entries: usize,
    size: fn(&K, &V) -> usize,
    state: Mutex<Option<LruState<K, V>>>,
}

struct LruState<K, V> {
    entries: HashMap<K, (V, u64)>,
    bytes: usize,
    clock: u64,
}

impl<K: Hash + Eq + Clone, V: Clone> Lru<K, V> {
    pub(crate) const fn new(budget: usize, max_entries: usize, size: fn(&K, &V) -> usize) -> Self {
        Self {
            budget,
            max_entries,
            size,
            state: Mutex::new(None),
        }
    }

    fn with_state<T>(&self, f: impl FnOnce(&mut LruState<K, V>) -> T) -> T {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        f(guard.get_or_insert_with(|| LruState {
            entries: HashMap::new(),
            bytes: 0,
            clock: 0,
        }))
    }

    /// The value kept for `key`, else `make()`'s, kept when it fits.
    /// `make` runs outside the lock: other threads keep converting meanwhile.
    pub(crate) fn get_or_insert_with(&self, key: K, make: impl FnOnce() -> V) -> V {
        let hit = self.with_state(|state| {
            state.clock += 1;
            let now = state.clock;
            state.entries.get_mut(&key).map(|(value, used)| {
                *used = now;
                value.clone()
            })
        });
        if let Some(value) = hit {
            return value;
        }
        let value = make();
        let size = (self.size)(&key, &value);
        if size > self.budget {
            return value;
        }
        self.with_state(|state| {
            if let Some((previous, _)) = state.entries.remove(&key) {
                state.bytes -= (self.size)(&key, &previous);
            }
            while state.bytes + size > self.budget || state.entries.len() >= self.max_entries {
                let Some(oldest) = state
                    .entries
                    .iter()
                    .min_by_key(|(_, (_, used))| *used)
                    .map(|(key, _)| key.clone())
                else {
                    break;
                };
                if let Some((evicted, _)) = state.entries.remove(&oldest) {
                    state.bytes -= (self.size)(&oldest, &evicted);
                }
            }
            state.clock += 1;
            state.entries.insert(key, (value.clone(), state.clock));
            state.bytes += size;
        });
        value
    }

    #[cfg(test)]
    fn len_and_bytes(&self) -> (usize, usize) {
        self.with_state(|state| (state.entries.len(), state.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_restores_the_previous_setting() {
        assert!(!enabled());
        {
            let _scope = scoped(true);
            assert!(enabled());
        }
        assert!(!enabled());
    }

    #[test]
    fn keeps_values_within_the_budget_least_recently_used_out() {
        let lru: Lru<u8, Vec<u8>> = Lru::new(10, 3, |_, value| value.len());
        let mut calls = 0;
        let mut get = |key: u8, len: usize| {
            lru.get_or_insert_with(key, || {
                calls += 1;
                vec![key; len]
            })
        };
        assert_eq!(get(1, 4), [1; 4]);
        assert_eq!(get(1, 9), [1; 4], "a hit keeps the first value");
        get(2, 4);
        get(1, 4); // 1 is now more recent than 2
        get(3, 4); // over budget: 2 goes
        get(4, 11); // larger than the budget: returned, not kept
        assert_eq!(calls, 4);
        assert_eq!(lru.len_and_bytes(), (2, 8));
        let mut again = 0;
        lru.get_or_insert_with(2, || {
            again += 1;
            vec![2; 1]
        });
        lru.get_or_insert_with(1, || {
            again += 1;
            vec![]
        });
        assert_eq!(again, 1, "2 was evicted, 1 kept");

        let few: Lru<u8, Vec<u8>> = Lru::new(100, 2, |_, value| value.len());
        for key in 0..5 {
            few.get_or_insert_with(key, Vec::new);
        }
        assert_eq!(few.len_and_bytes(), (2, 0));
    }

    #[test]
    fn part_keys_come_from_the_central_directory() {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("a.bin", options).unwrap();
        zip.write_all(b"one").unwrap();
        zip.start_file("b.bin", options).unwrap();
        zip.write_all(b"two").unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let a = PartKey::of(&zip, "a.bin").unwrap();
        let b = PartKey::of(&zip, "b.bin").unwrap();
        assert_eq!(a.size, 3);
        assert_ne!(a.crc32, b.crc32);
        assert!(PartKey::of(&zip, "c.bin").is_none());
    }
}
