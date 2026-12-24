//! Read-only, allocation-free view of the final UEFI map. Never import a firmware pointer.
//! The caller keeps the aligned memory-map buffer resident for the lifetime of the OS.

const PAGE_BYTES: u64 = 4096;
const CONVENTIONAL: u32 = 7;
const RUNTIME_ATTRIBUTE: u64 = 1 << 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapSummary {
    pub entries: usize,
    pub conventional_pages: u64,
    pub reserved_pages: u64,
}

pub fn inspect_map(bytes: &[u8], stride: usize, version: u32) -> Option<MapSummary> {
    if version != 1
        || stride < 40
        || stride % 8 != 0
        || bytes.is_empty()
        || bytes.len() % stride != 0
    {
        return None;
    }
    let mut result = MapSummary {
        entries: bytes.len() / stride,
        conventional_pages: 0,
        reserved_pages: 0,
    };
    for descriptor in bytes.chunks_exact(stride) {
        let kind = u32::from_le_bytes(descriptor[..4].try_into().ok()?);
        let start = u64::from_le_bytes(descriptor[8..16].try_into().ok()?);
        let pages = u64::from_le_bytes(descriptor[24..32].try_into().ok()?);
        let attrs = u64::from_le_bytes(descriptor[32..40].try_into().ok()?);
        if start % PAGE_BYTES != 0 || pages == 0 {
            return None;
        }
        start.checked_add(pages.checked_mul(PAGE_BYTES)?)?;
        // Keep loader, boot service, runtime, MMIO and unknown regions reserved.
        // These counts do not grant an allocator permission to use any region.
        let count = if kind == CONVENTIONAL && attrs & RUNTIME_ATTRIBUTE == 0 {
            &mut result.conventional_pages
        } else {
            &mut result.reserved_pages
        };
        *count = count.checked_add(pages)?;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_descriptors_preserve_reserved_pages_and_runtime_attribute() {
        let mut bytes = [0u8; 3 * 48];
        for (i, d) in bytes.chunks_exact_mut(48).enumerate() {
            d[0] = [7, 2, 7][i];
            d[8..16].copy_from_slice(&(i as u64 * 8192).to_le_bytes());
            d[24] = 2;
        }
        bytes[2 * 48 + 39] = 128;
        let map = inspect_map(&bytes, 48, 1).unwrap();
        assert_eq!(
            (map.entries, map.conventional_pages, map.reserved_pages),
            (3, 2, 4)
        );
    }

    #[test]
    fn malformed_map_cannot_become_a_handoff() {
        let mut bytes = [0; 48];
        bytes[24] = 1;
        for (stride, version) in [(0, 1), (32, 1), (48, 2), (40, 1)] {
            assert_eq!(inspect_map(&bytes, stride, version), None);
        }
        bytes[8] = 1;
        assert_eq!(inspect_map(&bytes, 48, 1), None);
        bytes[8] = 0;
        bytes[31] = 255;
        assert_eq!(inspect_map(&bytes, 48, 1), None);
    }
}
