//! Fixed-capacity UTF-8 strings. No heap.

/// Byte string stored inline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedStr<const N: usize> {
    buf: [u8; N],
    len: u8,
}

impl<const N: usize> FixedStr<N> {
    /// Empty string.
    pub const fn empty() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// Copies `text`, truncating to `N` bytes and to 255 because length is `u8`.
    pub fn from_text(text: &str) -> Self {
        let mut out = Self::empty();
        let bytes = text.as_bytes();
        let cap = if N < 255 { N } else { 255 };
        let n = if bytes.len() < cap { bytes.len() } else { cap };
        out.buf[..n].copy_from_slice(&bytes[..n]);
        out.len = n as u8;
        out
    }

    /// Returns the stored text, or empty if the bytes are not UTF-8.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    /// Stored length.
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// True when empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::FixedStr;

    #[test]
    fn stores_and_truncates() {
        let value = FixedStr::<8>::from_text("cycle1-sample");
        assert_eq!(value.as_str(), "cycle1-s");
        assert_eq!(value.len(), 8);
    }
}
