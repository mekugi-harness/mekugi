//! Follows streamed reasoning summaries and keeps the latest complete title.
//! Deltas are scanned once; a partial line is never published as a title.
use crate::thread_activity::MAX_LABEL_BYTES;

#[derive(Default)]
pub(crate) struct ReasoningTitle {
    part: Option<(String, i64)>,
    line: String,
    fence: Option<&'static str>,
    part_titled: bool,
    title: Option<String>,
}

impl ReasoningTitle {
    pub(crate) fn get(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Returns whether the title changed.
    pub(crate) fn append(&mut self, item_id: &str, index: i64, delta: &str) -> bool {
        let mut changed = false;
        if !self
            .part
            .as_ref()
            .is_some_and(|(id, part)| id == item_id && *part == index)
        {
            changed |= self.finish_part();
            self.part = Some((item_id.to_owned(), index));
        }
        for piece in delta.split_inclusive('\n') {
            // One byte past the limit is enough to know the label is truncated.
            let room = (MAX_LABEL_BYTES * 2).saturating_sub(self.line.len());
            self.line
                .push_str(&piece[..piece.floor_char_boundary(room)]);
            if piece.ends_with('\n') {
                changed |= self.finish_line();
            }
        }
        // A closed bold lead or an already overlong line cannot change its label.
        if !self.part_titled
            && self.fence.is_none()
            && (bold_lead(self.line.trim()).is_some() || self.line.len() > MAX_LABEL_BYTES + 8)
        {
            changed |= self.consider_line();
        }
        changed
    }

    /// Settles an item from its final payload, including items that never streamed.
    /// Returns whether the title changed.
    pub(crate) fn complete(&mut self, item_id: &str, summary: &[String]) -> bool {
        let mut settled = Self::default();
        for (index, text) in summary.iter().enumerate() {
            settled.append(item_id, index as i64, text);
        }
        settled.finish_part();
        let changed = settled.title.is_some() && settled.title != self.title;
        if changed {
            self.title = settled.title;
        }
        self.part = None;
        self.line.clear();
        self.fence = None;
        self.part_titled = false;
        changed
    }

    fn finish_part(&mut self) -> bool {
        let changed = self.finish_line();
        self.fence = None;
        self.part_titled = false;
        changed
    }

    fn finish_line(&mut self) -> bool {
        let mut changed = false;
        let line = self.line.trim();
        if let Some(mark) = self.fence {
            if line.starts_with(mark) {
                self.fence = None;
            }
        } else if let Some(mark) = ["```", "~~~"].into_iter().find(|m| line.starts_with(m)) {
            self.fence = Some(mark);
        } else {
            changed = self.consider_line();
        }
        self.line.clear();
        changed
    }

    fn consider_line(&mut self) -> bool {
        let line = self.line.trim();
        let title = if let Some((title, rest)) = bold_lead(line) {
            (rest.is_empty() || !self.part_titled).then_some(title)
        } else if line.starts_with('#') {
            let heading = line.trim_start_matches('#');
            heading
                .starts_with(' ')
                .then(|| heading.trim_end_matches('#').trim())
        } else {
            (!self.part_titled && is_prose(line)).then_some(line)
        };
        let Some(title) = title else {
            return false;
        };
        let title = title.replace(['`'], "").replace("**", "");
        let title = title.trim();
        if title.is_empty() {
            return false;
        }
        self.part_titled = true;
        let title = bound_label(title, MAX_LABEL_BYTES);
        let changed = self.title.as_ref() != Some(&title);
        self.title = Some(title);
        changed
    }
}

pub(crate) fn bound_label(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(max_bytes.saturating_sub('…'.len_utf8()));
    format!("{}…", &text[..end])
}

fn bold_lead(line: &str) -> Option<(&str, &str)> {
    let (title, rest) = line.strip_prefix("**")?.split_once("**")?;
    (!title.trim().is_empty()).then_some((title.trim(), rest.trim()))
}

fn is_prose(line: &str) -> bool {
    let list_number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    !line.is_empty()
        && !line.starts_with(['-', '*', '+', '>', '|'])
        && !line.starts_with("<!--")
        && !(list_number.len() < line.len() && list_number.starts_with(['.', ')']))
}

#[cfg(test)]
#[path = "reasoning_title_tests.rs"]
mod tests;
