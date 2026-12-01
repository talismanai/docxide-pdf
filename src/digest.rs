//! Content digests for the caches that outlive a conversion: the picture
//! cache, the part cache and the font subset memo key buffers by what they
//! hold, never by where they live.
use std::hash::Hasher;
use std::sync::{Arc, Mutex, Weak};

use crate::fast_hash::{FastMap, FxHasher};

/// A buffer's content: its length and two independent 64-bit hashes of its
/// bytes (SipHash and Fx).
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Digest {
    len: usize,
    sip: u64,
    fx: u64,
}

/// Digests of live shared buffers kept at most before dead ones are dropped.
const SHARED_LIMIT: usize = 1024;

type SharedDigests = FastMap<usize, (Weak<Vec<u8>>, Digest)>;

static SHARED: Mutex<Option<SharedDigests>> = Mutex::new(None);

impl Digest {
    pub(crate) fn of(data: &[u8]) -> Digest {
        let mut sip = std::hash::DefaultHasher::new();
        sip.write(data);
        let mut fx = FxHasher::default();
        fx.write(data);
        Digest {
            len: data.len(),
            sip: sip.finish(),
            fx: fx.finish(),
        }
    }

    /// `Digest::of(data)`, computed once per buffer for as long as it lives:
    /// what the part cache keeps is the same buffer in every conversion.
    /// The entry holds a weak reference, so no other buffer can take the
    /// address while it is remembered.
    pub(crate) fn of_shared(data: &Arc<Vec<u8>>) -> Digest {
        let address = Arc::as_ptr(data) as usize;
        let mut guard = SHARED.lock().unwrap_or_else(|p| p.into_inner());
        let digests = guard.get_or_insert_with(Default::default);
        if let Some((weak, digest)) = digests.get(&address)
            && weak.strong_count() > 0
        {
            return *digest;
        }
        if digests.len() >= SHARED_LIMIT {
            digests.retain(|_, (weak, _)| weak.strong_count() > 0);
        }
        let digest = Digest::of(data);
        digests.insert(address, (Arc::downgrade(data), digest));
        digest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_tell_contents_apart_and_survive_reuse() {
        assert_ne!(Digest::of(&[1, 2]), Digest::of(&[2, 1]));
        assert_eq!(Digest::of(&[7; 9]), Digest::of(&[7; 9]));
        let shared = Arc::new(vec![1u8, 2, 3]);
        assert_eq!(Digest::of_shared(&shared), Digest::of(&[1, 2, 3]));
        assert_eq!(Digest::of_shared(&shared), Digest::of(&[1, 2, 3]));
        drop(shared);
        // A dead buffer's entry is never handed to a new one.
        for byte in 0..8u8 {
            let other = Arc::new(vec![byte; 5]);
            assert_eq!(Digest::of_shared(&other), Digest::of(&[byte; 5]));
        }
    }
}
