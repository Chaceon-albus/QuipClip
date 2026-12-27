//! The boxes of an MP4 (ISO/IEC 14496-12), as far as the preview reads them (ADR 103).
//!
//! Each reader gives `None` for a box that does not fit into its bytes, so a damaged file reads as
//! one that says nothing.

use std::ops::Range;

/// The start of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxHead {
    pub kind: [u8; 4],
    /// The bytes of the start: 8, or 16 for a box with a large size.
    pub length: usize,
    /// The bytes of the whole box.
    pub size: u64,
}

/// What the first bytes of a box give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadRead {
    Head(BoxHead),
    /// More bytes are necessary.
    Short,
    /// A size that no complete box has. A size of 0 stands for a box up to the end of the file, and
    /// it counts as damaged too, because the preview meets no such box.
    Damaged,
}

/// The start of the box at the start of `bytes`.
pub fn read_head(bytes: &[u8]) -> HeadRead {
    let (Some(size), Some(kind)) = (u32_at(bytes, 0), bytes.get(4..8)) else {
        return HeadRead::Short;
    };
    let (size, length) = if size == 1 {
        let Some(size) = u64_at(bytes, 8) else {
            return HeadRead::Short;
        };
        (size, 16)
    } else {
        (u64::from(size), 8)
    };
    if size < length as u64 {
        return HeadRead::Damaged;
    }
    let mut four = [0; 4];
    four.copy_from_slice(kind);
    HeadRead::Head(BoxHead {
        kind: four,
        length,
        size,
    })
}

/// A box inside of other bytes, by its places there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxPlace {
    pub kind: [u8; 4],
    pub start: usize,
    /// The first byte behind the start of the box.
    pub body: usize,
    pub end: usize,
}

impl BoxPlace {
    pub fn body(&self) -> Range<usize> {
        self.body..self.end
    }
}

/// The boxes that follow each other in `range` of `bytes`. It ends in front of a box that does not
/// fit into the range.
pub fn boxes(bytes: &[u8], range: Range<usize>) -> impl Iterator<Item = BoxPlace> + '_ {
    let end = range.end.min(bytes.len());
    let mut start = range.start;
    std::iter::from_fn(move || {
        let HeadRead::Head(head) = read_head(bytes.get(start..end)?) else {
            return None;
        };
        let place = BoxPlace {
            kind: head.kind,
            start,
            body: start + head.length,
            end: start.checked_add(usize::try_from(head.size).ok()?)?,
        };
        if place.end > end {
            return None;
        }
        start = place.end;
        Some(place)
    })
}

/// The first box on the way `path` from `range` down: a box of the first kind, in it a box of the
/// second kind, and so on.
pub fn find(bytes: &[u8], range: Range<usize>, path: &[&[u8; 4]]) -> Option<BoxPlace> {
    let mut range = range;
    let mut found = None;
    for kind in path {
        let place = boxes(bytes, range).find(|place| place.kind == **kind)?;
        range = place.body();
        found = Some(place);
    }
    found
}

pub fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

pub fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

pub fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = (body.len() as u32 + 8).to_be_bytes().to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    #[test]
    fn a_head_states_its_kind_and_its_size() {
        let small = boxed(b"free", &[0; 5]);
        assert_eq!(
            read_head(&small),
            HeadRead::Head(BoxHead {
                kind: *b"free",
                length: 8,
                size: 13
            })
        );
        let mut large = vec![0, 0, 0, 1];
        large.extend_from_slice(b"mdat");
        large.extend_from_slice(&(1u64 << 33).to_be_bytes());
        assert_eq!(
            read_head(&large),
            HeadRead::Head(BoxHead {
                kind: *b"mdat",
                length: 16,
                size: 1 << 33
            })
        );
        assert_eq!(read_head(&small[..7]), HeadRead::Short);
        assert_eq!(read_head(&large[..15]), HeadRead::Short);
    }

    #[test]
    fn a_size_that_no_box_has_is_damaged() {
        for size in [0u32, 2, 7] {
            let mut bytes = size.to_be_bytes().to_vec();
            bytes.extend_from_slice(b"mdat");
            assert_eq!(read_head(&bytes), HeadRead::Damaged, "size {size}");
        }
        let mut bytes = vec![0, 0, 0, 1];
        bytes.extend_from_slice(b"mdat");
        bytes.extend_from_slice(&15u64.to_be_bytes());
        assert_eq!(read_head(&bytes), HeadRead::Damaged);
    }

    #[test]
    fn a_box_is_found_by_its_way_from_the_outside_to_the_inside() {
        let inner = boxed(b"stsd", &[7]);
        let first = boxed(b"trak", &boxed(b"free", &[]));
        let second = boxed(b"trak", &boxed(b"mdia", &inner));
        let bytes = [first, second.clone()].concat();
        let all = 0..bytes.len();
        // The way goes through the first box of each kind only.
        assert_eq!(find(&bytes, all, &[b"trak", b"mdia"]), None);
        let place = find(&second, 0..second.len(), &[b"trak", b"mdia", b"stsd"]).unwrap();
        assert_eq!(&second[place.body()], &[7]);
        assert_eq!(&second[place.start..place.end], &inner[..]);
    }

    #[test]
    fn boxes_end_in_front_of_one_that_does_not_fit() {
        let mut bytes = boxed(b"free", &[1, 2]);
        let whole = bytes.len();
        bytes.extend_from_slice(&boxed(b"skip", &[3, 4, 5]));
        assert_eq!(boxes(&bytes, 0..bytes.len()).count(), 2);
        assert_eq!(boxes(&bytes, 0..bytes.len() - 1).count(), 1);
        assert_eq!(
            boxes(&bytes, 0..usize::MAX).count(),
            2,
            "a range behind the bytes"
        );
        assert_eq!(boxes(&bytes, whole + 1..whole).count(), 0);
    }
}
