//! Deterministic persistence for the Cycle 1 user-durable record.
//!
//! This outer-sheath seed store is owned by runtime. L1 holds no user records.
pub struct MemoryStore {
    bytes: [u8; 128],
    len: usize,
}

impl MemoryStore {
    /// Empty store.
    pub const fn new() -> Self {
        Self {
            bytes: [0; 128],
            len: 0,
        }
    }

    /// Writes a user-durable record.
    pub fn put(&mut self, data: &[u8]) -> bool {
        if data.len() > self.bytes.len() {
            return false;
        }
        self.bytes[..data.len()].copy_from_slice(data);
        self.len = data.len();
        true
    }

    /// Reads the record.
    pub fn get(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::MemoryStore;

    #[test]
    fn persist_and_read_user_record() {
        let mut store = MemoryStore::new();
        assert!(store.put(b"user-durable:cycle1"));
        assert_eq!(store.get(), b"user-durable:cycle1");
    }
}
