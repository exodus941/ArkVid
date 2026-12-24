//! The text in a field being typed in: caret, selection, undo. Every text field of the
//! panels uses it. Positions are byte offsets on character boundaries.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    text: String,
    /// where the selection started; the caret is its other end
    anchor: usize,
    caret: usize,
    undo: Vec<(String, usize, usize)>,
    redo: Vec<(String, usize, usize)>,
    /// the last change was plain typing: more typing joins its undo step
    typing: bool,
}

impl std::ops::Deref for Edit {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

/// What a caret move steps over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Char,
    Word,
    /// to the start or the end of the text
    Line,
}

/// Space, word or punctuation: a word step stops where this changes.
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

impl Edit {
    /// `text` with all of it selected: the first key replaces it.
    pub fn all(text: impl Into<String>) -> Edit {
        let text = text.into();
        Edit { caret: text.len(), text, ..Default::default() }
    }

    /// `text` with the caret at its end.
    pub fn end(text: impl Into<String>) -> Edit {
        let text = text.into();
        Edit { anchor: text.len(), caret: text.len(), text, ..Default::default() }
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selection, start before end.
    pub fn range(&self) -> (usize, usize) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }

    pub fn selected(&self) -> &str {
        let (a, b) = self.range();
        &self.text[a..b]
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    fn prev(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }

    /// Where a step from `at` lands. Word steps go to the start of a word, both ways.
    fn step(&self, at: usize, step: Step, right: bool) -> usize {
        match (step, right) {
            (Step::Char, false) => self.prev(at),
            (Step::Char, true) => self.next(at),
            (Step::Line, false) => 0,
            (Step::Line, true) => self.text.len(),
            (Step::Word, false) => {
                let mut left = self.text[..at].char_indices().rev().skip_while(|(_, c)| class(*c) == 0).peekable();
                let Some(k) = left.peek().map(|(_, c)| class(*c)) else { return 0 };
                left.take_while(|(_, c)| class(*c) == k).last().map_or(0, |(i, _)| i)
            }
            (Step::Word, true) => {
                let rest = &self.text[at..];
                let Some(k) = rest.chars().next().map(class) else { return at };
                let word: usize = rest.chars().take_while(|c| class(*c) == k).map(char::len_utf8).sum();
                let gap: usize = rest[word..].chars().take_while(|c| class(*c) == 0).map(char::len_utf8).sum();
                at + word + gap
            }
        }
    }

    /// Move the caret; `keep` (Shift) extends the selection. Without it, a character step
    /// from a selection goes to that end of it.
    pub fn go(&mut self, step: Step, right: bool, keep: bool) {
        self.typing = false;
        let (a, b) = self.range();
        self.caret = if !keep && a != b && step == Step::Char {
            if right { b } else { a }
        } else {
            self.step(self.caret, step, right)
        };
        if !keep {
            self.anchor = self.caret;
        }
    }

    /// Put the caret at `at` (a click); `keep` extends the selection.
    pub fn place(&mut self, at: usize, keep: bool) {
        self.typing = false;
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.caret = at;
        if !keep {
            self.anchor = at;
        }
    }

    pub fn select_all(&mut self) {
        self.typing = false;
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Select the word (or the run of spaces or signs) at `at`: a double click.
    pub fn select_word(&mut self, at: usize) {
        self.place(at, false);
        let at = self.caret;
        let Some(k) = self.text[at..].chars().next().or(self.text[..at].chars().next_back()).map(class) else { return };
        self.anchor = self.text[..at].char_indices().rev().take_while(|(_, c)| class(*c) == k).last().map_or(at, |(i, _)| i);
        self.caret = at + self.text[at..].chars().take_while(|c| class(*c) == k).map(char::len_utf8).sum::<usize>();
    }

    fn keep_undo(&mut self) {
        self.undo.push((self.text.clone(), self.anchor, self.caret));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn cut_range(&mut self, a: usize, b: usize) {
        self.text.replace_range(a..b, "");
        self.anchor = a;
        self.caret = a;
    }

    /// Put `s` in place of the selection: only the characters `ok` takes, and only while
    /// the text `fits`. Returns whether anything changed.
    pub fn insert(&mut self, s: &str, ok: impl Fn(char) -> bool, fits: impl Fn(&str) -> bool) -> bool {
        let new: Vec<char> = s.chars().filter(|c| !c.is_control() && ok(*c)).collect();
        if new.is_empty() {
            return false;
        }
        let was = self.clone();
        let (a, b) = self.range();
        let typed = new.len() == 1 && a == b;
        if !(typed && self.typing) {
            self.keep_undo();
        }
        self.cut_range(a, b);
        let mut put = false;
        for c in new {
            self.text.insert(self.caret, c);
            if !fits(&self.text) {
                self.text.remove(self.caret);
                break;
            }
            self.caret += c.len_utf8();
            put = true;
        }
        self.anchor = self.caret;
        self.typing = typed;
        if !put {
            *self = was;
        }
        put
    }

    /// Backspace (`right` false) or Delete: the selection, else one step.
    pub fn delete(&mut self, step: Step, right: bool) -> bool {
        let (mut a, mut b) = self.range();
        if a == b {
            let to = self.step(self.caret, step, right);
            (a, b) = (a.min(to), b.max(to));
        }
        if a == b {
            return false;
        }
        self.keep_undo();
        self.typing = false;
        self.cut_range(a, b);
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(was) = self.undo.pop() else { return false };
        self.redo.push((std::mem::replace(&mut self.text, was.0), self.anchor, self.caret));
        (self.anchor, self.caret, self.typing) = (was.1, was.2, false);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(was) = self.redo.pop() else { return false };
        self.undo.push((std::mem::replace(&mut self.text, was.0), self.anchor, self.caret));
        (self.anchor, self.caret, self.typing) = (was.1, was.2, false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(e: &mut Edit, s: &str) -> bool {
        e.insert(s, |_| true, |t| t.chars().count() <= 20)
    }

    #[test]
    fn caret_moves_and_selects() {
        let mut e = Edit::all("Gundam 00 - 21");
        assert_eq!(e.selected(), "Gundam 00 - 21");
        e.go(Step::Char, false, false);
        assert_eq!(e.range(), (0, 0));
        e.go(Step::Word, true, false);
        assert_eq!(e.caret(), 7);
        e.go(Step::Word, true, true);
        assert_eq!(e.selected(), "00 ");
        e.go(Step::Char, true, false);
        assert_eq!(e.range(), (10, 10));
        e.go(Step::Line, true, false);
        e.go(Step::Word, false, false);
        assert_eq!(e.caret(), 12);
        e.go(Step::Line, false, true);
        assert_eq!(e.selected(), "Gundam 00 - ");
        e.select_word(8);
        assert_eq!(e.selected(), "00");
        // a double click past the end takes the last word
        e.select_word(99);
        assert_eq!(e.selected(), "21");
        let mut none = Edit::end("");
        none.select_word(0);
        none.go(Step::Word, false, false);
        none.go(Step::Word, true, false);
        assert!(!none.delete(Step::Char, false) && !none.delete(Step::Word, true));
    }

    #[test]
    fn edits_in_the_middle() {
        let mut e = Edit::end("caf\u{e9} \u{1F600}x");
        e.go(Step::Char, false, false);
        assert!(e.delete(Step::Char, false));
        assert_eq!(&*e, "caf\u{e9} x");
        e.go(Step::Char, false, false);
        assert!(e.delete(Step::Char, false));
        assert_eq!(&*e, "caf x");
        assert!(e.delete(Step::Word, false));
        assert_eq!(&*e, " x");
        put(&mut e, "ab\ncd");
        assert_eq!(&*e, "abcd x");
        e.select_all();
        assert!(!put(&mut e, "\n"));
        assert_eq!(&*e, "abcd x");
        put(&mut e, "0123456789012345678901234");
        assert_eq!(&*e, "01234567890123456789");
        // full: nothing changes, not even the selection
        assert!(!put(&mut e, "z"));
        assert_eq!(e.len(), 20);
    }

    #[test]
    fn undo_joins_typing() {
        let mut e = Edit::all("old");
        for c in ["n", "e", "w"] {
            put(&mut e, c);
        }
        assert_eq!(&*e, "new");
        assert!(e.undo());
        assert_eq!((&*e, e.selected()), ("n", ""));
        assert!(e.undo());
        assert_eq!((&*e, e.selected()), ("old", "old"));
        assert!(!e.undo());
        assert!(e.redo() && e.redo() && !e.redo());
        assert_eq!(&*e, "new");
    }
}
