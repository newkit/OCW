//! How much graphics memory the card has that draws the ride (spec 11.4.2
//! *The card's memory*): the number, whether it is the card's own or shared
//! with the computer, and where it comes from. Pure; the desktop reads it
//! (`apps/desktop/src/graphics_memory.rs`), a browser does not tell it.

/// Counted for a card whose memory could not be read: 4 GB.
pub const UNKNOWN_COUNTS_AS: u64 = 4 * 1024 * 1024 * 1024;

/// Whose memory the card draws from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryKind {
    /// The card's own.
    Dedicated,
    /// The computer's, shared with everything else (integrated graphics).
    Shared,
}

/// The card that draws and its memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsMemory {
    /// The card's name as the driver gives it.
    pub card: String,
    /// All the memory it can use, in use or not; `None`: not known.
    pub bytes: Option<u64>,
    /// `None`: not known (a virtual card, no card).
    pub kind: Option<MemoryKind>,
    /// Where the number comes from, or why there is none.
    pub source: String,
}

impl GraphicsMemory {
    /// A card whose memory is not known, and why.
    pub fn unknown(card: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            card: card.into(),
            bytes: None,
            kind: None,
            source: why.into(),
        }
    }

    /// What to plan with: the memory read, else [`UNKNOWN_COUNTS_AS`].
    pub fn counted_bytes(&self) -> u64 {
        self.bytes.unwrap_or(UNKNOWN_COUNTS_AS)
    }

    /// One line for the console and the log: card, size, dedicated or
    /// shared, source.
    pub fn line(&self) -> String {
        let mb = |b: u64| b / (1024 * 1024);
        let kind = match self.kind {
            Some(MemoryKind::Dedicated) => "dedicated",
            Some(MemoryKind::Shared) => "shared with the computer",
            None => "dedicated or shared not known",
        };
        match self.bytes {
            Some(b) => format!(
                "graphics memory: {}, {} MB, {kind}, from {}",
                self.card,
                mb(b),
                self.source
            ),
            None => format!(
                "graphics memory: {}, size not known ({}), counted as {} MB, {kind}",
                self.card,
                self.source,
                mb(self.counted_bytes())
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_card_size_kind_and_source() {
        let mut m = GraphicsMemory {
            card: "Test Card 8".into(),
            bytes: Some(8_573_157_376),
            kind: Some(MemoryKind::Dedicated),
            source: "amdgpu's files".into(),
        };
        assert_eq!(
            m.line(),
            "graphics memory: Test Card 8, 8176 MB, dedicated, from amdgpu's files"
        );
        assert_eq!(m.counted_bytes(), 8_573_157_376);
        m.kind = Some(MemoryKind::Shared);
        assert!(m.line().contains("shared with the computer"));
    }

    #[test]
    fn an_unknown_card_counts_as_4_gb_and_says_why() {
        let m = GraphicsMemory::unknown("Test Card", "no answer");
        assert_eq!(m.counted_bytes(), 4 << 30);
        assert_eq!(
            m.line(),
            "graphics memory: Test Card, size not known (no answer), counted as 4096 MB, \
             dedicated or shared not known"
        );
    }
}
