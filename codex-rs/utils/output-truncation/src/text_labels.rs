//! Keep labels on the surviving text, never in the truncation budget, marker
//! or spill. Both sides of the Code Mode transport use the same projection.

use super::FigureReceiptStats;
use super::FunctionCallOutputContentItem as Item;
use super::OutputBoundary;

#[derive(Default)]
pub struct TextLabels {
    // In emission order, at most one label per input item.
    labels: Vec<(usize, usize, String)>,
}

impl TextLabels {
    pub fn record(&mut self, index: usize, len: usize, label: String) {
        self.labels.push((index, len, label));
    }

    pub fn has_label(&self, index: usize) -> bool {
        self.labels.iter().any(|(i, _, _)| *i == index)
    }

    pub fn shift_from(&mut self, pos: usize) {
        for (i, _, _) in &mut self.labels {
            if *i >= pos {
                *i += 1;
            }
        }
    }

    pub fn into_labels(self) -> impl Iterator<Item = (usize, String)> {
        self.labels
            .into_iter()
            .map(|(index, _, label)| (index, label))
    }

    /// Track both endpoints: multiple omitted items can collapse onto the
    /// same marker. A label must never drift onto the next surviving item.
    pub fn truncate(
        &mut self,
        max_tokens: usize,
        gaps: &mut [OutputBoundary],
        format: impl FnOnce(&mut [OutputBoundary]) -> (Vec<Item>, FigureReceiptStats),
    ) -> (Vec<Item>, FigureReceiptStats) {
        if self.labels.is_empty() || max_tokens == 0 {
            self.labels.clear();
            return format(gaps);
        }

        let mut points = Vec::with_capacity(2 * self.labels.len() + gaps.len());
        let mut gap_indices = Vec::with_capacity(gaps.len());
        let mut next = gaps.iter().peekable();
        for &(item_index, len, _) in &self.labels {
            for text_offset in [0, len] {
                while let Some(gap) =
                    next.next_if(|g| (g.item_index, g.text_offset) <= (item_index, text_offset))
                {
                    gap_indices.push(points.len());
                    points.push(*gap);
                }
                points.push(OutputBoundary {
                    item_index,
                    text_offset,
                });
            }
        }
        for gap in next {
            gap_indices.push(points.len());
            points.push(*gap);
        }
        let (mut items, stats) = format(&mut points);
        let mut gap_indices = gap_indices.into_iter().enumerate().peekable();
        let mut i = 0;
        points.retain(|point| {
            let gap = gap_indices.next_if(|&(_, index)| index == i);
            i += 1;
            if let Some((index, _)) = gap {
                gaps[index] = *point;
            }
            gap.is_none()
        });

        // Mixed media and fitting text retain individual items. Only an
        // over-budget text-only observation can merge them into one string.
        let mut cuts = Vec::new();
        let mut pairs = points.as_chunks::<2>().0.iter();
        self.labels.retain_mut(|(index, len, label)| {
            let Some([start, end]) = pairs.next() else {
                unreachable!()
            };
            if start == end {
                return false;
            }
            // A surviving suffix may start well after the requested first
            // line. A replacement marker may even offset the exact number
            // of removed bytes. Never present either as an intact range.
            if let Some(range) = label.find(" L")
                && let Some(Item::InputText { text }) = items.get(start.item_index)
            {
                let rendered = &text[start.text_offset..end.text_offset];
                if rendered.len() != *len
                    || rendered.contains(" tokens truncated")
                    || rendered.contains(" chars truncated")
                {
                    label.truncate(range);
                    label.push_str(" L?");
                }
            }
            *index = start.item_index;
            if let [Item::InputText { text }] = items.as_slice() {
                for offset in [start.text_offset, end.text_offset] {
                    if offset > 0 && offset < text.len() && cuts.last() != Some(&offset) {
                        cuts.push(offset);
                    }
                }
                *index = cuts.partition_point(|&offset| offset <= start.text_offset);
            }
            true
        });
        if !cuts.is_empty()
            && let [Item::InputText { text }] = items.as_slice()
        {
            for gap in gaps {
                if gap.item_index == 0 {
                    gap.item_index = cuts.partition_point(|&offset| offset <= gap.text_offset);
                    if gap.item_index != 0 {
                        gap.text_offset -= cuts[gap.item_index - 1];
                    }
                } else {
                    gap.item_index += cuts.len();
                }
            }
            cuts.push(text.len());
            let mut start = 0;
            items = cuts
                .into_iter()
                .map(|end| {
                    let part = Item::InputText {
                        text: text[start..end].to_owned(),
                    };
                    start = end;
                    part
                })
                .collect();
        }
        (items, stats)
    }
}
