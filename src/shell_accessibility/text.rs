//! AT-SPI text operations for the shell's single-line editor.
use crate::shell_ui::{
    semantics::TextValue,
    text::{EditRequest, byte_offset},
};
use gio::{glib::Variant, prelude::*};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation;

pub const TEXT: &str = "org.a11y.atspi.Text";
pub const EDITABLE: &str = "org.a11y.atspi.EditableText";
const INVALID: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const UNSUPPORTED: &str = "org.freedesktop.DBus.Error.NotSupported";

pub fn is_mutation(iface: &str, method: &str) -> bool {
    (iface == EDITABLE
        && matches!(
            method,
            "SetTextContents" | "InsertText" | "DeleteText" | "CopyText" | "CutText" | "PasteText"
        ))
        || (iface == TEXT
            && matches!(
                method,
                "SetCaretOffset" | "AddSelection" | "SetSelection" | "RemoveSelection"
            ))
}

pub fn edit(method: &str, args: &Variant) -> Result<Option<EditRequest>, &'static str> {
    use EditRequest::*;
    Ok(Some(match method {
        "SetTextContents" => Set(args.get::<(String,)>().ok_or(INVALID)?.0),
        "InsertText" => {
            let (at, value, bytes) = args.get::<(i32, String, i32)>().ok_or(INVALID)?;
            Insert { at, value, bytes }
        }
        "DeleteText" => {
            let (a, b) = args.get::<(i32, i32)>().ok_or(INVALID)?;
            Delete(a, b)
        }
        "SetCaretOffset" => Caret(args.get::<(i32,)>().ok_or(INVALID)?.0),
        "AddSelection" => {
            let (a, b) = args.get::<(i32, i32)>().ok_or(INVALID)?;
            AddSelection(a, b)
        }
        "SetSelection" => {
            let (i, a, b) = args.get::<(i32, i32, i32)>().ok_or(INVALID)?;
            if i != 0 {
                return Ok(None);
            }
            SetSelection(a, b)
        }
        "RemoveSelection" => {
            if args.get::<(i32,)>().ok_or(INVALID)?.0 != 0 {
                return Ok(None);
            }
            RemoveSelection
        }
        _ => return Err("org.freedesktop.DBus.Error.UnknownMethod"),
    }))
}

/// Lookup table owned only by published text controls. The first row starts at byte zero.
#[derive(Debug, PartialEq, Eq)]
pub struct Published {
    pub value: TextValue,
    pub count: usize,
    checkpoints: Vec<usize>,
}

impl Published {
    const STRIDE: usize = 64;
    pub fn new(value: TextValue) -> Self {
        let mut count = value.content.len();
        let mut checkpoints = Vec::new();
        if !value.content.is_ascii() {
            count = 0;
            for (byte, _) in value.content.char_indices() {
                if count > 0 && count % Self::STRIDE == 0 {
                    checkpoints.push(byte);
                }
                count += 1;
            }
        }
        Self {
            value,
            count,
            checkpoints,
        }
    }
    fn byte(&self, offset: i32) -> Option<usize> {
        let n = usize::try_from(offset).ok()?;
        let text = &self.value.content;
        if n > self.count {
            return None;
        }
        if n == self.count {
            return Some(text.len());
        }
        if self.count == text.len() {
            return Some(n);
        }
        let block = n / Self::STRIDE;
        let base = if block == 0 {
            0
        } else {
            self.checkpoints[block - 1]
        };
        Some(base + byte_offset(&text[base..], (n % Self::STRIDE) as i32)?)
    }
}

// AT-SPI's older boundary API distinguishes the start and end of a word or sentence.
fn portion(
    published: &Published,
    offset: i32,
    boundary: u32,
    relative: i32,
) -> Result<(&str, i32, i32), &'static str> {
    let text = published.value.content.as_str();
    let empty = ("", -1, -1);
    let Some(byte) = published.byte(offset) else {
        return Ok(empty);
    };
    if boundary == 0 {
        if let Some(n) = offset.checked_add(relative)
            && let Some(byte) = published.byte(n)
            && let Some(ch) = text[byte..].chars().next()
        {
            return Ok((&text[byte..byte + ch.len_utf8()], n, n + 1));
        }
        return Ok(empty);
    }
    let mut edges = vec![0];
    match boundary {
        1 | 2 => edges.extend(text.unicode_word_indices().map(|(start, word)| {
            if boundary == 1 {
                start
            } else {
                start + word.len()
            }
        })),
        3 | 4 => edges.extend(
            text.split_sentence_bound_indices()
                .map(|(start, sentence)| {
                    if boundary == 3 {
                        start
                    } else {
                        start + sentence.trim_end().len()
                    }
                }),
        ),
        5 | 6 => {}
        _ => return Err(INVALID),
    }
    edges.push(text.len());
    edges.dedup();
    let current = edges.partition_point(|&edge| edge <= byte) - 1;
    let Some(i) = current.checked_add_signed(relative as isize) else {
        return Ok(empty);
    };
    let Some(pair) = edges.get(i..).and_then(|remaining| remaining.get(..2)) else {
        return Ok(empty);
    };
    let s = &text[pair[0]..pair[1]];
    let start = text[..pair[0]].chars().count() as i32;
    Ok((s, start, start + s.chars().count() as i32))
}

pub enum GeometryQuery {
    Character(i32),
    Range(i32, i32),
    Point(i32, i32),
    Bounded(i32, i32, i32, i32, u32, u32),
}

impl GeometryQuery {
    pub fn parse(method: &str, args: &Variant) -> Result<Option<(Self, u32)>, &'static str> {
        Ok(Some(match method {
            "GetCharacterExtents" => {
                let (n, space) = args.get::<(i32, u32)>().ok_or(INVALID)?;
                (Self::Character(n), space)
            }
            "GetRangeExtents" => {
                let (a, b, space) = args.get::<(i32, i32, u32)>().ok_or(INVALID)?;
                (Self::Range(a, b), space)
            }
            "GetOffsetAtPoint" => {
                let (x, y, space) = args.get::<(i32, i32, u32)>().ok_or(INVALID)?;
                (Self::Point(x, y), space)
            }
            "GetBoundedRanges" => {
                let (x, y, w, h, space, xc, yc) = args
                    .get::<(i32, i32, i32, i32, u32, u32, u32)>()
                    .ok_or(INVALID)?;
                if xc > 3 || yc > 3 || w < 0 || h < 0 {
                    return Err(INVALID);
                }
                (Self::Bounded(x, y, w, h, xc, yc), space)
            }
            _ => return Ok(None),
        }))
    }

    pub fn reply(
        self,
        published: &Published,
        geometry: &crate::shell_ui::text_geometry::TextGeometry,
        translation: (i64, i64),
    ) -> Result<Variant, &'static str> {
        let count = published.count as i32;
        let (dx, dy) = translation;
        let extents = |range| {
            geometry
                .extents(range)
                .map_or((0, 0, 0, 0), |(x, y, w, h)| {
                    let translate = |v: i32, d: i64| {
                        (i64::from(v) + d).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
                    };
                    (translate(x, dx), translate(y, dy), w, h)
                })
                .to_variant()
        };
        Ok(match self {
            Self::Character(n) => {
                if !(0..count).contains(&n) {
                    return Err(INVALID);
                }
                extents(n..n + 1)
            }
            Self::Range(a, b) => {
                let end = if b == -1 { count } else { b };
                if !(0..=count).contains(&a) || !(a..=count).contains(&end) {
                    return Err(INVALID);
                }
                extents(a..end)
            }
            Self::Point(x, y) => (geometry
                .offset_at(i64::from(x) - dx, i64::from(y) - dy)
                .unwrap_or(-1),)
                .to_variant(),
            Self::Bounded(x, y, w, h, xc, yc) => {
                let mut result = Vec::new();
                for r in geometry.bounded((i64::from(x) - dx, i64::from(y) - dy, w, h), xc, yc) {
                    let bytes = published.byte(r.start).ok_or(INVALID)?
                        ..published.byte(r.end).ok_or(INVALID)?;
                    result.push((
                        r.start,
                        r.end,
                        &published.value.content[bytes],
                        0i32.to_variant(),
                    ));
                }
                (result,).to_variant()
            }
        })
    }
}

pub fn read(published: &Published, method: &str, args: &Variant) -> Result<Variant, &'static str> {
    let value = &published.value;
    let text = &value.content;
    let count = published.count as i32;
    let attrs = BTreeMap::<&str, &str>::new();
    Ok(match method {
        "GetText" => {
            let (start, end) = args.get::<(i32, i32)>().ok_or(INVALID)?;
            let start = published.byte(start).ok_or(INVALID)?;
            let end = if end == -1 {
                text.len()
            } else {
                published.byte(end).ok_or(INVALID)?
            };
            (text.get(start..end).ok_or(INVALID)?,).to_variant()
        }
        "GetCharacterAtOffset" => {
            let (offset,) = args.get::<(i32,)>().ok_or(INVALID)?;
            (published
                .byte(offset)
                .and_then(|byte| text[byte..].chars().next())
                .map_or(0, |c| c as i32),)
                .to_variant()
        }
        "GetStringAtOffset" => {
            let (offset, granularity) = args.get::<(i32, u32)>().ok_or(INVALID)?;
            let boundary = match granularity {
                0 => 0,
                1 => 1,
                2 => 3,
                3 | 4 => 5,
                _ => return Err(INVALID),
            };
            portion(published, offset, boundary, 0)?.to_variant()
        }
        "GetTextBeforeOffset" | "GetTextAtOffset" | "GetTextAfterOffset" => {
            let (offset, boundary) = args.get::<(i32, u32)>().ok_or(INVALID)?;
            let relative = match method {
                "GetTextBeforeOffset" => -1,
                "GetTextAfterOffset" => 1,
                _ => 0,
            };
            portion(published, offset, boundary, relative)?.to_variant()
        }
        "GetNSelections" if args.is::<()>() => (i32::from(value.selection.is_some()),).to_variant(),
        "GetSelection" => {
            let (index,) = args.get::<(i32,)>().ok_or(INVALID)?;
            let range = value
                .selection
                .filter(|_| index == 0)
                .map_or((-1, -1), |(a, b)| (a as i32, b as i32));
            range.to_variant()
        }
        "GetAttributeValue" if args.is::<(i32, String)>() => ("",).to_variant(),
        "GetAttributes" if args.is::<(i32,)>() => (attrs, 0i32, count).to_variant(),
        "GetAttributeRun" if args.is::<(i32, bool)>() => (attrs, 0i32, count).to_variant(),
        "GetDefaultAttributes" | "GetDefaultAttributeSet" if args.is::<()>() => {
            (attrs,).to_variant()
        }
        _ => return Err(UNSUPPORTED),
    })
}

// Compute one contiguous replacement, preserving an unchanged prefix and suffix.
pub fn difference<'a>(
    before: &'a str,
    after: &'a str,
    following: usize,
) -> (i32, &'a str, &'a str) {
    // Preserve unchanged text after the active caret first. This disambiguates
    // inserting or deleting one occurrence in a run of identical characters.
    let fixed = before
        .chars()
        .rev()
        .zip(after.chars().rev())
        .take(following)
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let (before, after) = (
        &before[..before.len() - fixed],
        &after[..after.len() - fixed],
    );
    let mut prefix = 0;
    let mut start = 0;
    for (a, b) in before.chars().zip(after.chars()) {
        if a != b {
            break;
        }
        prefix += a.len_utf8();
        start += 1;
    }
    let (a, b) = (&before[prefix..], &after[prefix..]);
    let suffix = a
        .chars()
        .rev()
        .zip(b.chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    (start, &a[..a.len() - suffix], &b[..b.len() - suffix])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_positions_match_utf8_boundaries_in_every_block() {
        for content in [
            String::new(),
            "a".repeat(4096),
            "é".repeat(64),
            "🙂x中e\u{301}".repeat(123),
        ] {
            let value = TextValue::from_editor(content.clone(), 0, None);
            let published = Published::new(value);
            for (n, byte) in content
                .char_indices()
                .map(|(i, _)| i)
                .chain([content.len()])
                .enumerate()
            {
                assert_eq!(published.byte(n as i32), Some(byte));
            }
            assert_eq!(published.byte(-1), None);
            assert_eq!(published.byte(published.count as i32 + 1), None);
            if content.is_ascii() || published.count <= 64 {
                assert!(published.checkpoints.is_empty());
            }
        }
    }
    #[test]
    #[ignore = "profiles UTF-8 lookup on the Run entry"]
    fn profile_command_offset_queries() {
        use std::{hint::black_box, time::Instant};
        let content: String = "é🙂ab中 ".chars().cycle().take(1600).collect();
        let start = Instant::now();
        let p = Published::new(TextValue::from_editor(content.clone(), 0, None));
        let construct_ns = start.elapsed().as_nanos();
        let requests = 100_000;
        let run = |indexed: bool| {
            let start = Instant::now();
            let mut sum = 0;
            for i in 0..requests {
                let offset = black_box(1568 + i % 24);
                let value = if indexed {
                    black_box(&p).byte(offset)
                } else {
                    byte_offset(black_box(&content), offset)
                };
                sum += black_box(value.unwrap());
            }
            (sum, start.elapsed().as_nanos() / requests as u128)
        };
        let (a, scan_ns) = run(false);
        let (b, indexed_ns) = run(true);
        assert_eq!(a, b);
        println!(
            "queries={requests} utf8_bytes={} checkpoints={} checkpoint_bytes={} construct_ns={construct_ns} linear_ns={scan_ns} indexed_ns={indexed_ns}",
            content.len(),
            p.checkpoints.len(),
            p.checkpoints.capacity() * std::mem::size_of::<usize>()
        );
    }
    #[test]
    fn word_start_and_end_boundaries_include_the_correct_spaces() {
        let p = Published::new(TextValue::from_editor("a  café!".into(), 0, None));
        assert_eq!(portion(&p, 3, 1, 0).unwrap(), ("café!", 3, 8));
        assert_eq!(portion(&p, 3, 2, 0).unwrap(), ("  café", 1, 7));
        assert_eq!(portion(&p, 3, 1, -1).unwrap(), ("a  ", 0, 3));
        assert_eq!(portion(&p, 0, 1, 1).unwrap(), ("café!", 3, 8));
        assert_eq!(portion(&p, 8, 0, -1).unwrap(), ("!", 7, 8));
        assert_eq!(portion(&p, 8, 5, -1).unwrap(), ("a  café!", 0, 8));
    }
    #[test]
    fn repeated_text_reports_the_edit_at_the_caret() {
        assert_eq!(difference("ééé", "éééé", 3), (0, "", "é"));
        assert_eq!(difference("aaaa", "aaa", 2), (1, "a", ""));
        assert_eq!(difference("x🙂🐈y", "x🙂ky", 1), (2, "🐈", "k"));
        assert_eq!(difference("aabc", "axbc", 0), (1, "a", "x"));
    }
}
