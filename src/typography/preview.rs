//! Visual line breaks for short paragraphs that recur in shell previews.
use super::{Typography, wrapped_range};
use arrayvec::ArrayVec;
use cosmic_text::{LineIter, Shaping};
use std::{collections::VecDeque, ops::Range};

const MAX_PARAGRAPHS: usize = 8;
const MAX_SOURCE_BYTES: usize = 512;
type LineRanges = ArrayVec<Range<usize>, 6>;

struct Paragraph {
    source: Box<str>,
    font_size: u32,
    width: i32,
    lines: LineRanges,
}

#[derive(Default)]
pub(super) struct PreviewCache(VecDeque<Paragraph>);

impl PreviewCache {
    fn get(&self, source: &str, font_size: u32, width: i32) -> Option<&LineRanges> {
        self.0.iter().find(|entry| {
            entry.font_size == font_size && entry.width == width && entry.source.as_ref() == source
        }).map(|entry| &entry.lines)
    }

    fn insert(&mut self, source: &str, font_size: u32, width: i32, lines: LineRanges) {
        if self.0.len() == MAX_PARAGRAPHS {
            self.0.pop_front();
        }
        self.0.push_back(Paragraph { source: source.into(), font_size, width, lines });
    }
}

impl Typography {
    /// Wrap a fixed-height preview. Paragraphs are shaped in full for bidi and
    /// glyph selection. The line limit and final ellipsis belong to this view.
    pub fn wrap_preview(&mut self, text: &str, font: f32, width: i32, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        if text.is_empty() {
            return vec![String::new()];
        }
        let mut lines = Vec::new();
        let mut buffer = None;
        let font_size = (font * self.scale).to_bits();
        let wrap_width = width.max(1);
        for (paragraph, ending) in LineIter::new(text) {
            let more_paragraphs = paragraph.end + ending.as_str().len() < text.len();
            let source = &text[paragraph];
            let available = limit - lines.len();
            let cacheable = source.len() <= MAX_SOURCE_BYTES;
            let cached = cacheable.then(|| self.previews.get(source, font_size, wrap_width)).flatten();
            let more_lines = if let Some(ranges) = cached {
                lines.extend(ranges.iter().take(available).map(|r| source[r.clone()].to_owned()));
                ranges.len() > available
            } else {
                let buffer = buffer.get_or_insert_with(|| self.wrapping_buffer(font, wrap_width));
                buffer.set_text(&mut self.fonts, source, &self.face.attrs(400), Shaping::Advanced);
                let mut runs = buffer.layout_runs();
                let first = lines.len();
                let mut ranges = LineRanges::new();
                for run in runs.by_ref().take(available) {
                    let range = wrapped_range(&run);
                    if cacheable && !ranges.is_full() {
                        ranges.push(range.clone());
                    }
                    lines.push(run.text[range].to_owned());
                }
                let more = lines.len() == limit && runs.next().is_some();
                if cacheable && !more && ranges.len() == lines.len() - first {
                    self.previews.insert(source, font_size, wrap_width, ranges);
                }
                more
            };
            if lines.len() == limit {
                if more_paragraphs || more_lines {
                    let last = lines.last_mut().expect("positive preview limit");
                    *last = self.fit(&format!("{}…", last.trim_end()), font, width);
                }
                break;
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(font: &mut Typography, body: &str, size: f32, width: i32, limit: usize) {
        let full = font.wrap(body, size, width);
        let mut expected: Vec<_> = full.iter().take(limit).cloned().collect();
        if full.len() > limit && let Some(last) = expected.last_mut() {
            *last = font.fit(&format!("{}…", last.trim_end()), size, width);
        }
        assert_eq!(font.wrap_preview(body, size, width, limit), expected);
    }

    #[test]
    fn cached_breaks_follow_the_current_view_and_effective_font() {
        let mut font = Typography::default();
        let paragraph = "ABC 日本語 العربية e\u{301} 👩‍💻 end";
        let body = format!("Build 0\r\n{paragraph}\n\nPublish\nDetails");
        compare(&mut font, paragraph, 13., 85, 10);
        assert!(font.previews.get(paragraph, 13_f32.to_bits(), 85).is_some_and(|r| r.len() > 1));
        for limit in [2, 4, 1, 6, 0, 12] {
            compare(&mut font, &body, 13., 85, limit);
            compare(&mut font, &body.replace("Build 0", "Build 1"), 13., 85, limit);
        }
        compare(&mut font, &body, 15., 85, 6);
        compare(&mut font, &body, 13., 140, 6);
        let config = crate::config::Config { text_scale: 1.75, ..Default::default() };
        assert!(font.configure(&config, None));
        assert!(font.previews.0.is_empty());
        compare(&mut font, &body, 13., 85, 6);
    }

    #[test]
    fn partial_oversized_and_evicted_paragraphs_shape_again_on_demand() {
        let mut font = Typography::default();
        let multi = "first second third fourth fifth";
        compare(&mut font, multi, 13., 38, 1);
        assert!(font.previews.0.is_empty());
        let large = "長い paragraph 👩‍💻 ".repeat(48);
        compare(&mut font, &large, 13., 380, 12);
        assert!(font.previews.0.is_empty());
        for n in 0..MAX_PARAGRAPHS + 2 {
            compare(&mut font, &format!("stage {n}"), 13., 220, 6);
        }
        assert_eq!(font.previews.0.len(), MAX_PARAGRAPHS);
        assert!(font.previews.get("stage 0", 13_f32.to_bits(), 220).is_none());
        compare(&mut font, "stage 0", 13., 220, 6);
    }
}
