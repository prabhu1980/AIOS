//! Allocation-free view of the final UEFI descriptors. A region is [start,end).
//! The returned view borrows only the exact bytes associated with the exit key.

use aios_kernel::frames::{ORDINARY, PAGE_SIZE, TOTAL};

pub const MAP_BYTES: usize = 32 * 1024;
const PAGE: u64 = PAGE_SIZE as u64;
const CONVENTIONAL: u32 = 7;
const RUNTIME: u64 = 1 << 63;
const WB: u64 = 0x8;
// Write protect, read protect, persistent, read only, specific purpose.
const UNSUITABLE: u64 = 0x1000 | 0x2000 | 0x8000 | 0x20000 | 0x40000;
// Keep the legacy low-memory area out of this bounded boot pool.
const LOW_GUARD: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MapSummary {
    pub entries: usize,
    pub conventional_pages: u64,
    pub reserved_pages: u64,
}

struct Region {
    kind: u32,
    start: u64,
    end: u64,
    attrs: u64,
}

impl Region {
    fn parse(d: &[u8]) -> Option<Self> {
        let kind = u32::from_le_bytes(d.get(..4)?.try_into().ok()?);
        let start = u64::from_le_bytes(d.get(8..16)?.try_into().ok()?);
        let pages = u64::from_le_bytes(d.get(24..32)?.try_into().ok()?);
        let attrs = u64::from_le_bytes(d.get(32..40)?.try_into().ok()?);
        if start % PAGE != 0 || pages == 0 {
            return None;
        }
        let end = start.checked_add(pages.checked_mul(PAGE)?)?;
        Some(Self {
            kind,
            start,
            end,
            attrs,
        })
    }

    fn conventional(&self) -> bool {
        self.kind == CONVENTIONAL && self.attrs & RUNTIME == 0
    }

    fn usable(&self) -> bool {
        self.conventional() && self.attrs & (UNSUITABLE | WB) == WB
    }
}

pub struct MemoryMap<'a> {
    bytes: &'a [u8],
    stride: usize,
    summary: MapSummary,
}

impl<'a> MemoryMap<'a> {
    /// Descriptor order is unspecified. Check intersections with every earlier
    /// descriptor, even for unknown kinds. The 32 KiB input bounds this pass.
    pub fn parse(bytes: &'a [u8], stride: usize, version: u32) -> Option<Self> {
        if version != 1
            || stride < 40
            || stride % 8 != 0
            || bytes.is_empty()
            || bytes.len() > MAP_BYTES
            || bytes.len() % stride != 0
        {
            return None;
        }
        let mut summary = MapSummary {
            entries: bytes.len() / stride,
            conventional_pages: 0,
            reserved_pages: 0,
        };
        for (i, descriptor) in bytes.chunks_exact(stride).enumerate() {
            let region = Region::parse(descriptor)?;
            for other in bytes[..i * stride].chunks_exact(stride) {
                let previous = Region::parse(other)?;
                if previous.start < region.end && region.start < previous.end {
                    return None;
                }
            }
            let count = if region.conventional() {
                &mut summary.conventional_pages
            } else {
                &mut summary.reserved_pages
            };
            *count = count.checked_add((region.end - region.start) / PAGE)?;
        }
        Some(Self {
            bytes,
            stride,
            summary,
        })
    }

    pub fn summary(&self) -> MapSummary {
        self.summary
    }

    fn regions(&self) -> impl Iterator<Item = Region> + '_ {
        self.bytes
            .chunks_exact(self.stride)
            .map(|bytes| Region::parse(bytes).expect("checked immutable UEFI descriptor"))
    }

    /// Only loader code/data may back image-owned objects. These are
    /// reservations, never candidates for the allocatable frame set.
    pub fn image_page(&self, pa: u64) -> bool {
        pa % PAGE == 0
            && self.regions().any(|r| {
                matches!(r.kind, 1 | 2) && r.attrs & RUNTIME == 0 && r.start <= pa && pa < r.end
            })
    }

    /// Check every descriptor touched by a potentially unaligned image object.
    pub fn image_range(&self, address: u64, length: usize) -> bool {
        let Some(end) = address.checked_add(length as u64) else {
            return false;
        };
        let mut next = address;
        while next < end {
            let Some(region) = self.regions().find(|r| r.start <= next && next < r.end) else {
                return false;
            };
            if !matches!(region.kind, 1 | 2) || region.attrs & RUNTIME != 0 {
                return false;
            }
            next = region.end;
        }
        length != 0
    }

    /// The inherited bootstrap stack is a separate loader/boot-services allocation.
    pub fn stack_reserved(&self, address: u64) -> bool {
        self.regions().any(|r| {
            matches!(r.kind, 1..=4)
                && r.attrs & RUNTIME == 0
                && r.start <= address
                && address < r.end
        })
    }

    /// Reserve the first suitable page for recovery before selecting ordinary
    /// pages. Walk in ascending physical order, regardless of firmware order.
    /// Each iteration examines at most one candidate per descriptor. The optional
    /// exclusion and exclusive ceiling can only remove candidates.
    pub fn frame_pages(&self, exclude: Option<u64>, ceiling: u64) -> Option<[u64; TOTAL]> {
        if exclude.is_some_and(|p| p % PAGE != 0) {
            return None;
        }
        let mut slots = [0; TOTAL];
        let mut cursor = LOW_GUARD;
        for slot in core::iter::once(ORDINARY).chain(0..ORDINARY) {
            let selected = self
                .regions()
                .filter(Region::usable)
                .filter_map(|r| {
                    let start = r.start.max(cursor);
                    let page = if exclude == Some(start) {
                        start.checked_add(PAGE)?
                    } else {
                        start
                    };
                    (page.checked_add(PAGE)? <= r.end.min(ceiling)).then_some(page)
                })
                .min()?;
            slots[slot] = selected;
            cursor = selected.checked_add(PAGE)?;
        }
        Some(slots)
    }
}

pub fn inspect_map(bytes: &[u8], stride: usize, version: u32) -> Option<MapSummary> {
    MemoryMap::parse(bytes, stride, version).map(|m| m.summary())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptors(entries: &[(u32, u64, u64, u64)]) -> Vec<u8> {
        let mut buf = vec![0; 48 * entries.len()];
        for (d, &(kind, start, count, attrs)) in buf.chunks_exact_mut(48).zip(entries) {
            d[..4].copy_from_slice(&kind.to_le_bytes());
            d[8..16].copy_from_slice(&start.to_le_bytes());
            d[24..32].copy_from_slice(&count.to_le_bytes());
            d[32..40].copy_from_slice(&attrs.to_le_bytes());
        }
        buf
    }

    #[test]
    fn reject_aliases_runtime_overlaps_and_wrapped_ends() {
        for invalid in [
            (7, LOW_GUARD, 5, WB),
            (99, LOW_GUARD + PAGE, 1, 0),
            (7, LOW_GUARD - PAGE, 2, RUNTIME),
            (1, u64::MAX - PAGE + 1, 1, WB),
        ] {
            let buf = descriptors(&[(7, LOW_GUARD, 5, WB), invalid]);
            assert!(MemoryMap::parse(&buf, 48, 1).is_none());
        }
    }

    #[test]
    fn unsorted_ranges_skip_holes_and_preserve_one_recovery_frame() {
        let p = LOW_GUARD;
        let entries = [
            (7, p + 12 * PAGE, 4, WB),
            (2, p + 5 * PAGE, 1, WB),
            (7, p, 2, WB),
            (1, p + 4 * PAGE, 1, WB),
            (4, p + 6 * PAGE, 1, WB),
            (7, p + 7 * PAGE, 2, WB | RUNTIME),
            (7, p + 9 * PAGE, 1, WB | 0x20000),
            (7, p + 10 * PAGE, 1, 0),
        ];
        let bytes = descriptors(&entries);
        let m = MemoryMap::parse(&bytes, 48, 1).unwrap();
        assert_eq!(
            m.frame_pages(None, u64::MAX),
            Some([p + PAGE, p + 12 * PAGE, p + 13 * PAGE, p + 14 * PAGE, p])
        );
        assert_eq!(
            m.frame_pages(Some(p + PAGE), u64::MAX),
            Some([
                p + 12 * PAGE,
                p + 13 * PAGE,
                p + 14 * PAGE,
                p + 15 * PAGE,
                p
            ])
        );
        assert_eq!(m.frame_pages(None, p + 14 * PAGE), None);
        assert_eq!(m.frame_pages(Some(p + 1), u64::MAX), None);
        assert!(m.image_page(p + 4 * PAGE));
        assert!(m.image_range(p + 4 * PAGE + 1, PAGE as usize));
        assert!(!m.image_range(p + 4 * PAGE - 1, PAGE as usize));
        assert!(!m.image_page(p + 6 * PAGE));
        assert!(m.stack_reserved(p + 6 * PAGE + 8));
        assert!(!m.stack_reserved(p + PAGE));
        assert!(!m.image_range(u64::MAX, 2));
    }

    #[test]
    fn shortages_and_holes_cannot_create_a_page() {
        for pages in 1..=TOTAL as u64 {
            let bytes = descriptors(&[(7, LOW_GUARD, pages, WB), (2, 0, 64, WB)]);
            let m = MemoryMap::parse(&bytes, 48, 1).unwrap();
            assert_eq!(
                m.frame_pages(None, u64::MAX).is_some(),
                pages == TOTAL as u64
            );
            assert_eq!(m.frame_pages(Some(LOW_GUARD), u64::MAX), None);
        }
    }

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
