//! Find complete syntax units without speculatively parsing an incomplete
//! number, expression, tag or declaration. Tree-sitter parses each completed
//! unit once. Its error recovery never supplies missing model data.

use std::ops::Range;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum Unit {
    #[default]
    Between,
    Tag,
    Expression,
}

#[derive(Default)]
pub(super) struct Scanner {
    pub(super) unit: Unit,
    pub(super) start: usize,
    cursor: usize,
    code: Code,
}

impl Scanner {
    // Between components, a top-level '<' can be a comparison. Only split at
    // statement boundaries, never in a string supplied by the ui tag.
    pub(super) fn next(&mut self, input: &str, root: bool) -> Option<(Unit, Range<usize>)> {
        for ch in input[self.cursor..].chars() {
            let delimiter = if root {
                ch == '<' && self.code.at_boundary()
            } else {
                ch == '<' || ch == '{'
            };
            if self.unit == Unit::Between && delimiter {
                let end = self.cursor;
                let start = self.start;
                self.start = end;
                self.unit = if ch == '<' {
                    Unit::Tag
                } else {
                    Unit::Expression
                };
                self.code = Code::default();
                if start != end {
                    return Some((Unit::Between, start..end));
                }
            }

            self.cursor += ch.len_utf8();
            if self.unit == Unit::Between && !root {
                continue;
            }
            if !self.code.consume(ch, self.unit) {
                continue;
            }
            if matches!((self.unit, ch), (Unit::Tag, '>') | (Unit::Expression, '}')) {
                let range = self.start..self.cursor;
                self.start = self.cursor;
                self.code = Code::default();
                return Some((std::mem::take(&mut self.unit), range));
            }
        }
        None
    }
}

#[derive(Default)]
struct Code {
    lexical: Lexical,
    braces: usize,
    in_statement: bool,
    previous: char,
    markup: Vec<Markup>,
}

// A child expression can return JSX, whose text is not JavaScript.
// Each brace scope can contain a tree, including further expressions.
struct Markup {
    braces: usize,
    elements: usize,
    in_tag: bool,
}

#[derive(Default)]
enum Lexical {
    #[default]
    Normal,
    Slash,
    Line,
    Block {
        star: bool,
    },
    Quoted {
        delimiter: char,
        escaped: bool,
    },
}

impl Code {
    fn at_boundary(&self) -> bool {
        matches!(self.lexical, Lexical::Normal) && !self.in_statement && self.braces == 0
    }

    // Stay linear across chunks. An operand can start a tag after a
    // conditional, arrow or opening delimiter, but not in `n < limit`.
    fn in_prose(&mut self, ch: char) -> bool {
        let current = self.markup.last_mut().filter(|m| m.braces == self.braces);
        if let Some(m) = current {
            if !m.in_tag {
                if ch == '<' {
                    m.in_tag = true;
                } else {
                    return ch != '{';
                }
            } else if ch == '/' {
                // Both </Name> and <Name/> close one element.
                m.elements = m.elements.saturating_sub(1);
            } else if self.previous == '<' {
                m.elements += 1;
            } else if ch == '>' {
                m.in_tag = false;
                if m.elements == 0 {
                    self.markup.pop();
                }
            }
        } else if ch == '<' && matches!(self.previous, '{' | '(' | '?' | ':' | '&' | '>') {
            self.markup.push(Markup {
                braces: self.braces,
                elements: 0,
                in_tag: true,
            });
        }
        false
    }

    // A tag uses JSX quoting outside braces and JS quoting within.
    // True means this character is outside both quotes and nested braces.
    fn consume(&mut self, ch: char, unit: Unit) -> bool {
        let jsx = (unit == Unit::Tag && self.braces == 0)
            || self
                .markup
                .last()
                .is_some_and(|m| m.braces == self.braces && m.in_tag);
        match &mut self.lexical {
            Lexical::Quoted { delimiter, escaped } => {
                if !*escaped && *delimiter == ch {
                    self.lexical = Lexical::Normal;
                } else {
                    *escaped = !jsx && !*escaped && ch == '\\';
                }
                return false;
            }
            Lexical::Line if !matches!(ch, '\n' | '\r') => return false,
            Lexical::Block { star } => {
                if *star && ch == '/' {
                    self.lexical = Lexical::Normal;
                } else {
                    *star = ch == '*';
                }
                return false;
            }
            Lexical::Slash if matches!(ch, '/' | '*') => {
                self.lexical = if ch == '/' {
                    Lexical::Line
                } else {
                    Lexical::Block { star: false }
                };
                return false;
            }
            Lexical::Slash | Lexical::Line | Lexical::Normal => self.lexical = Lexical::Normal,
        }
        if unit == Unit::Expression && self.in_prose(ch) {
            return false;
        }
        if !ch.is_whitespace() {
            self.previous = ch;
        }
        match ch {
            '/' if !jsx => {
                self.lexical = Lexical::Slash;
                return false;
            }
            '"' | '\'' => {
                self.lexical = Lexical::Quoted {
                    delimiter: ch,
                    escaped: false,
                };
                self.in_statement = true;
                return false;
            }
            '{' => self.braces += 1,
            '}' => self.braces = self.braces.saturating_sub(1),
            ';' | '\n' | '\r' => self.in_statement = false,
            ch if !ch.is_whitespace() => self.in_statement = true,
            _ => {}
        }
        self.braces == 0
    }
}
