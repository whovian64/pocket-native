//! the software keyboard a title opens for a name or other text, over the
//! bottom screen as the console's own: the game waits under it, the d-pad
//! moves over the keys, A types, B deletes, X changes the keys, Y types a
//! space, Start presses the game's confirming button and Select its first,
//! and a finger types on the key under it. The menu's for cheat codes has
//! lines, hex digits first, R for a new line, and a Paste key where there
//! is a clipboard. A desktop's keyboard types into either.

use std::collections::HashSet;

use zakuro_core::services::keyboard::Request;
use zakuro_gpu::Typed;

use crate::font::{rgba, Canvas};
use crate::input::{A, B, DOWN, LEFT, R1, RIGHT, SELECT, START, UP, X, Y};

const PANEL: [u8; 3] = [13, 20, 32];
const EDGE: [u8; 3] = [40, 110, 210];
const KEY: [u8; 3] = [24, 36, 56];
const HIGHLIGHT: [u8; 3] = [24, 64, 124];
const TEXT: [u8; 3] = [230, 238, 248];
const DIM: [u8; 3] = [130, 152, 182];
const WARNING: [u8; 3] = [255, 196, 90];
const BIG: usize = 0;
const SMALL: usize = 1;

/// three pages of ten keys in four rows, the menu's font has Latin-1.
const PAGES: [[&str; 4]; 3] = [
    ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.-"],
    ["!?@#&()+=/", "QWERTYUIOP", "ASDFGHJKL\"", "ZXCVBNM:;_"],
    ["àáâäãåæçèé", "êëìíîïñòóô", "õöùúûüýÿßø", "ÀÉÑÖÜÇ¡¿·~"],
];
const PAGE_NAMES: [&str; 3] = ["ABC", "àéñ", "abc"];
/// the codes' page, before the others where there are lines, and the names
/// those go by then.
const HEX: [&str; 4] = ["0123", "4567", "89AB", "CDEF"];
const LINES_PAGE_NAMES: [&str; 4] = ["abc", "ABC", "àéñ", "0-F"];
/// the lines of text showing where there are lines.
const SHOWN_LINES: usize = 4;
/// where the keys start, their size and the room between them.
const TOP_EDGE: f32 = 118.0;
const WIDE: f32 = 58.0;
const TALL: f32 = 54.0;
const GAP: f32 = 4.0;
/// the last row in key widths, as wide as ten keys.
const ACROSS: f32 = 10.0;

/// the keys of the last row, after the letters.
#[derive(Clone, Copy, PartialEq)]
enum Item {
    Page,
    Space,
    Delete,
    NewLine,
    Paste,
    Button(usize),
}

pub enum Outcome {
    None,
    Redraw,
    /// the text and the button pressed, zero the leftmost.
    Answer(String, usize),
    /// the clipboard's text wanted, which insert types.
    Paste,
}

pub struct Keyboard {
    request: Request,
    text: String,
    page: usize,
    row: usize,
    column: usize,
    last: HashSet<u16>,
    held: u32,
    touching: bool,
    note: Option<String>,
    /// lines of cheat codes, the hex digits' page first, and a Paste key.
    lines: bool,
    paste: bool,
    /// text the confirming button turns down, names a cheat has already.
    taken: Vec<String>,
}

impl Keyboard {
    /// the keys and finger still down from opening it count as held, not
    /// pressed.
    pub fn new(request: Request, keys: &HashSet<u16>, touching: bool) -> Keyboard {
        let text = request.text.clone();
        let row = if request.numpad.is_some() { 0 } else { 1 };
        Keyboard { request, text, page: 0, row, column: 0, last: keys.clone(), held: 0, touching, note: None, lines: false, paste: false, taken: Vec::new() }
    }

    /// one for lines of cheat codes, on the hex digits, with a Paste key
    /// where there is a clipboard.
    pub fn lines(request: Request, keys: &HashSet<u16>, touching: bool, paste: bool) -> Keyboard {
        Keyboard { row: 0, lines: true, paste, ..Keyboard::new(request, keys, touching) }
    }

    /// one whose confirming button turns these down.
    pub fn taking_none_of(self, taken: Vec<String>) -> Keyboard {
        Keyboard { taken, ..self }
    }

    /// the page's keys, the hex digits' first where there are lines.
    fn page_keys(&self) -> [&'static str; 4] {
        match (self.lines, self.page) {
            (true, 0) => HEX,
            (true, page) => PAGES[page - 1],
            (false, page) => PAGES[page],
        }
    }

    /// the rows of keys showing, a number pad's or the page's letters.
    fn rows(&self) -> Vec<Vec<char>> {
        match self.request.numpad {
            Some([left, right]) => {
                let mut rows: Vec<Vec<char>> = ["123", "456", "789"].iter().map(|row| row.chars().collect()).collect();
                rows.push(left.into_iter().chain(['0']).chain(right).collect());
                rows
            }
            None => self.page_keys().iter().map(|row| row.chars().collect()).collect(),
        }
    }

    /// the last row's keys, their first column and how many they span.
    fn items(&self) -> Vec<(Item, f32, f32)> {
        let buttons = self.request.buttons.len().max(1);
        let (mut items, from) = match self.request.numpad {
            Some(_) => (vec![(Item::Delete, 0.0, 4.0)], 4.0),
            None if self.lines => {
                let mut items = vec![(Item::Page, 0.0, 1.5), (Item::Space, 1.5, 1.5), (Item::NewLine, 3.0, 1.5), (Item::Delete, 4.5, 1.5)];
                if self.paste {
                    items.push((Item::Paste, 6.0, 1.0));
                }
                let from = if self.paste { 7.0 } else { 6.0 };
                (items, from)
            }
            None => (vec![(Item::Page, 0.0, 1.5), (Item::Space, 1.5, 3.0), (Item::Delete, 4.5, 1.5)], 6.0),
        };
        let each = (ACROSS - from) / buttons as f32;
        items.extend((0..buttons).map(|button| (Item::Button(button), from + button as f32 * each, each)));
        items
    }

    /// a key's area on the bottom screen, in a row of count key widths
    /// centred, from its first column on, spanning span.
    fn area(row: usize, first: f32, span: f32, count: f32) -> [f32; 4] {
        let left = (640.0 - (count * (WIDE + GAP) - GAP)) / 2.0 + first * (WIDE + GAP);
        let top = TOP_EDGE + row as f32 * (TALL + GAP);
        [left, top, left + span * (WIDE + GAP) - GAP, top + TALL]
    }

    /// every key's area, row by row, the last row's after the letters.
    fn areas(&self) -> Vec<Vec<[f32; 4]>> {
        let mut areas: Vec<Vec<[f32; 4]>> = self
            .rows()
            .iter()
            .enumerate()
            .map(|(row, keys)| (0..keys.len()).map(|column| Self::area(row, column as f32, 1.0, keys.len() as f32)).collect())
            .collect();
        let last = areas.len();
        areas.push(self.items().iter().map(|&(_, first, span)| Self::area(last, first, span, ACROSS)).collect());
        areas
    }

    fn type_char(&mut self, c: char) -> Outcome {
        if self.text.encode_utf16().count() + c.len_utf16() > self.request.max_length {
            self.note = Some(format!("{} characters at most", self.request.max_length));
        } else {
            self.text.push(c);
            self.note = None;
        }
        Outcome::Redraw
    }

    /// a key of the page typed: a hex digit after eight of them spaced
    /// from those, and after a whole code on a line of its own.
    fn type_key(&mut self, c: char) -> Outcome {
        if self.lines && self.page == 0 {
            let line = self.text.rsplit('\n').next().unwrap_or_default();
            let eight = |word: &str| word.len() == 8 && word.bytes().all(|byte| byte.is_ascii_hexdigit());
            if eight(line) {
                self.type_char(' ');
            } else if line.split_once(' ').is_some_and(|(first, second)| eight(first) && eight(second)) {
                self.type_char('\n');
            }
        }
        self.type_char(c)
    }

    /// text typed on a keyboard or pasted, as one line where there are no
    /// lines, and only the pad's keys on a number pad.
    pub fn insert(&mut self, text: &str) -> Outcome {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.lines { text } else { text.lines().collect::<Vec<_>>().join(" ") };
        let pad: Vec<char> = self.request.numpad.map(|_| self.rows().concat()).unwrap_or_default();
        let mut length = self.text.encode_utf16().count();
        for c in text.chars().map(|c| if c == '\t' { ' ' } else { c }) {
            if (c.is_control() && c != '\n') || (!pad.is_empty() && !pad.contains(&c)) {
                continue;
            }
            if length + c.len_utf16() > self.request.max_length {
                self.note = Some(format!("{} characters at most", self.request.max_length));
                return Outcome::Redraw;
            }
            self.text.push(c);
            length += c.len_utf16();
            self.note = None;
        }
        Outcome::Redraw
    }

    /// what a desktop's keyboard typed: text, Backspace, Enter, a new line
    /// where there are lines and else the confirming button as Ctrl+Enter
    /// always is, and Escape the first button.
    pub fn typed(&mut self, typed: Vec<Typed>) -> Outcome {
        let mut redraw = false;
        for typed in typed {
            let outcome = match typed {
                Typed::Text(text) => self.insert(&text),
                Typed::Delete => self.press(Item::Delete),
                Typed::Enter if self.lines => self.insert("\n"),
                Typed::Enter | Typed::Confirm => self.button(self.request.buttons.len().saturating_sub(1)),
                Typed::Cancel if self.request.buttons.len() > 1 => self.button(0),
                Typed::Cancel => Outcome::None,
            };
            match outcome {
                Outcome::None => {}
                Outcome::Redraw => redraw = true,
                answer => return answer,
            }
        }
        if redraw {
            Outcome::Redraw
        } else {
            Outcome::None
        }
    }

    fn press(&mut self, item: Item) -> Outcome {
        match item {
            Item::Page => {
                self.page = (self.page + 1) % (PAGES.len() + self.lines as usize);
                Outcome::Redraw
            }
            Item::Space => self.type_char(' '),
            Item::NewLine => self.type_char('\n'),
            Item::Delete => {
                self.text.pop();
                self.note = None;
                Outcome::Redraw
            }
            Item::Paste => Outcome::Paste,
            Item::Button(button) => self.button(button),
        }
    }

    /// the game's buttons: the last one confirms, when the text is one the
    /// game takes, the others answer as they are.
    fn button(&mut self, button: usize) -> Outcome {
        let last = self.request.buttons.len().saturating_sub(1);
        if button == last {
            if let Some(refusal) = self.request.refusal(&self.text) {
                self.note = Some(refusal);
                return Outcome::Redraw;
            }
            if self.taken.iter().any(|name| name == self.text.trim()) {
                self.note = Some("Name already used".into());
                return Outcome::Redraw;
            }
        }
        Outcome::Answer(self.text.clone(), button)
    }

    /// the key under a point on the bottom screen.
    fn hit(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let inside = |&[left, top, right, bottom]: &[f32; 4]| (left..right).contains(&x) && (top..bottom).contains(&y);
        self.areas().iter().enumerate().find_map(|(row, keys)| keys.iter().position(inside).map(|column| (row, column)))
    }

    fn activate(&mut self) -> Outcome {
        let rows = self.rows();
        match rows.get(self.row) {
            Some(keys) => self.type_key(keys[self.column.min(keys.len() - 1)]),
            None => {
                let items = self.items();
                self.press(items[self.column.min(items.len() - 1)].0)
            }
        }
    }

    /// the keys held this frame, d-pad presses repeating while held, and a
    /// finger on the bottom screen, in its pixels.
    pub fn input(&mut self, keys: &HashSet<u16>, finger: Option<(f32, f32)>) -> Outcome {
        let direction = [UP, DOWN, LEFT, RIGHT].into_iter().find(|key| keys.contains(key));
        self.held = if direction.is_some_and(|key| self.last.contains(&key)) { self.held + 1 } else { 0 };
        let repeat = self.held == 0 || (self.held >= 18 && self.held.is_multiple_of(4));
        let pressed = |key: u16| keys.contains(&key) && !self.last.contains(&key);
        let (a, b, x, y, start, select, r) = (pressed(A), pressed(B), pressed(X), pressed(Y), pressed(START), pressed(SELECT), pressed(R1));
        self.last = keys.clone();
        let touched = finger.is_some() && !self.touching;
        self.touching = finger.is_some();
        if let (true, Some((x, y))) = (touched, finger) {
            if let Some((row, column)) = self.hit(x, y) {
                (self.row, self.column) = (row, column);
                return self.activate();
            }
        }
        let areas = self.areas();
        let centre = |row: usize, column: usize| {
            let [left, _, right, _] = areas[row][column.min(areas[row].len() - 1)];
            (left + right) / 2.0
        };
        match direction.filter(|_| repeat) {
            Some(LEFT) | Some(RIGHT) => {
                let count = areas[self.row].len();
                let by = if direction == Some(LEFT) { count - 1 } else { 1 };
                self.column = (self.column + by) % count;
                return Outcome::Redraw;
            }
            Some(UP) | Some(DOWN) => {
                // to the key in the next row up or down nearest across
                let to = if direction == Some(UP) { (self.row + areas.len() - 1) % areas.len() } else { (self.row + 1) % areas.len() };
                let across = centre(self.row, self.column);
                self.column = (0..areas[to].len()).min_by(|&one, &other| (centre(to, one) - across).abs().total_cmp(&(centre(to, other) - across).abs())).unwrap_or(0);
                self.row = to;
                return Outcome::Redraw;
            }
            _ => {}
        }
        let letters = self.request.numpad.is_none();
        if a {
            return self.activate();
        }
        if b {
            return self.press(Item::Delete);
        }
        if x && letters {
            return self.press(Item::Page);
        }
        if y && letters {
            return self.press(Item::Space);
        }
        if r && self.lines {
            return self.press(Item::NewLine);
        }
        if start {
            return self.button(self.request.buttons.len().saturating_sub(1));
        }
        if select && self.request.buttons.len() > 1 {
            return self.button(0);
        }
        Outcome::None
    }

    /// over the whole bottom screen, as the console's own keyboard.
    pub fn draw(&self, canvas: &mut Canvas) {
        let (x0, y0, x1, y1) = (0.0, 0.0, 640.0, 480.0);
        canvas.fill([x0, y0, x1, y1], rgba(PANEL, 255));
        canvas.fill([x0, y0, x1, y0 + 2.0], rgba(EDGE, 255));
        let hint = if self.request.hint.is_empty() { "Type here" } else { &self.request.hint };
        canvas.text(BIG, hint, x0 + 14.0, y0 + 10.0, rgba(DIM, 255), false);
        if self.lines {
            // the last lines, each line's end showing when it is longer
            // than the box, and how many there are or what went wrong
            let field = [x0 + 12.0, y0 + 32.0, x1 - 12.0, y0 + 114.0];
            canvas.fill(field, rgba(KEY, 255));
            let lines: Vec<&str> = self.text.split('\n').collect();
            let shown = &lines[lines.len().saturating_sub(SHOWN_LINES)..];
            for (at, line) in shown.iter().enumerate() {
                let mut line = if at + 1 == shown.len() { format!("{line}_") } else { (*line).to_owned() };
                while !line.is_empty() && canvas.measure(BIG, &line) > field[2] - field[0] - 20.0 {
                    line.remove(0);
                }
                canvas.text(BIG, &line, field[0] + 10.0, field[1] + 2.0 + at as f32 * 19.5, rgba(TEXT, 255), false);
            }
            let (said, color) = match &self.note {
                Some(note) => (note.clone(), WARNING),
                None if self.text.is_empty() => (String::new(), DIM),
                None if lines.len() == 1 => ("1 line".into(), DIM),
                None => (format!("{} lines", lines.len()), DIM),
            };
            canvas.text(SMALL, &said, x1 - 14.0, y0 + 13.0, rgba(color, 255), true);
        } else {
            // the text so far, hidden for a password, its end showing when it
            // is longer than the box
            let field = [x0 + 12.0, y0 + 44.0, x1 - 12.0, y0 + 88.0];
            canvas.fill(field, rgba(KEY, 255));
            let room = field[2] - field[0] - 90.0;
            let mut shown: String = if self.request.password { "*".repeat(self.text.chars().count()) } else { self.text.clone() };
            while !shown.is_empty() && canvas.measure(BIG, &shown) > room {
                shown.remove(0);
            }
            canvas.text(BIG, &format!("{shown}_"), field[0] + 10.0, field[1] + 11.0, rgba(TEXT, 255), false);
            let count = format!("{}/{}", self.text.encode_utf16().count(), self.request.max_length);
            canvas.text(SMALL, &count, field[2] - 10.0, field[1] + 14.0, rgba(DIM, 255), true);
            if let Some(note) = &self.note {
                canvas.text(SMALL, note, x0 + 14.0, y0 + 94.0, rgba(WARNING, 255), false);
            }
        }
        let (rows, items, areas) = (self.rows(), self.items(), self.areas());
        let confirm = self.request.buttons.len().saturating_sub(1);
        for (row, keys) in areas.iter().enumerate() {
            for (column, &area) in keys.iter().enumerate() {
                let selected = (self.row, self.column) == (row, column);
                canvas.fill(area, rgba(if selected { HIGHLIGHT } else { KEY }, 255));
                let (label, color) = match rows.get(row) {
                    Some(keys) => (keys[column].to_string(), TEXT),
                    None => match items[column].0 {
                        Item::Page => ((if self.lines { LINES_PAGE_NAMES[self.page] } else { PAGE_NAMES[self.page] }).to_owned(), TEXT),
                        Item::Space => ("Space".to_owned(), TEXT),
                        Item::Delete => ("Delete".to_owned(), TEXT),
                        Item::NewLine => ("New line".to_owned(), TEXT),
                        Item::Paste => ("Paste".to_owned(), TEXT),
                        Item::Button(button) => {
                            let ready = button != confirm || self.request.accepts(&self.text);
                            (self.request.buttons.get(button).cloned().unwrap_or_default(), if ready { TEXT } else { DIM })
                        }
                    },
                };
                let face = if canvas.measure(BIG, &label) <= area[2] - area[0] - 8.0 { BIG } else { SMALL };
                canvas.text(face, &label, (area[0] + area[2] - canvas.measure(face, &label)) / 2.0, area[1] + if face == BIG { 16.0 } else { 19.0 }, rgba(color, 255), false);
            }
        }
        canvas.fill([x0 + 10.0, y1 - 36.0, x1 - 10.0, y1 - 35.0], rgba([32, 48, 72], 255));
        let help = match (self.request.numpad, self.lines) {
            (Some(_), _) => "A  type    B  delete",
            (None, false) => "A  type    B  delete    X  keys    Y  space",
            (None, true) => "A  type    B  delete    X  keys    Y  space    R  new line",
        };
        canvas.text(SMALL, help, x0 + 14.0, y1 - 28.0, rgba(DIM, 255), false);
        let start = self.request.buttons.last().map_or("OK", String::as_str);
        canvas.text(SMALL, &format!("Start  {start}"), x1 - 14.0, y1 - 28.0, rgba(DIM, 255), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::Font;
    use zakuro_core::services::keyboard::Valid;

    fn request(max_length: usize, buttons: &[&str], valid: Valid) -> Request {
        Request { hint: "Name".into(), max_length, buttons: buttons.iter().map(|&label| label.into()).collect(), valid, ..Request::default() }
    }

    fn press(keyboard: &mut Keyboard, key: u16) -> Outcome {
        keyboard.input(&HashSet::new(), None);
        keyboard.input(&HashSet::from([key]), None)
    }

    #[test]
    fn every_key_has_a_glyph() {
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        let missing: String = PAGES.iter().flatten().chain(&HEX).flat_map(|row| row.chars()).filter(|c| canvas.measure(BIG, &c.to_string()) == 0.0).collect();
        assert!(missing.is_empty(), "{missing}");
    }

    fn lines(paste: bool) -> Keyboard {
        Keyboard::lines(request(100, &["Cancel", "OK"], Valid::NotEmptyNotBlank), &HashSet::new(), false, paste)
    }

    /// the codes' page types hex digits, a space after eight of them and a
    /// new line after a whole code, R a new line, X going through the
    /// letters and back to it.
    #[test]
    fn the_codes_page_spaces_and_breaks_lines_itself() {
        let mut keyboard = lines(false);
        assert_eq!((keyboard.row, keyboard.column, keyboard.rows()[0].clone()), (0, 0, vec!['0', '1', '2', '3']));
        for c in "00123456".chars().chain("0098967f".to_uppercase().chars()).chain("D".chars()) {
            keyboard.type_key(c);
        }
        assert_eq!(keyboard.text, "00123456 0098967F\nD");
        // the d-pad to F, the last key of the last row, and R
        for key in [LEFT, DOWN, DOWN, DOWN, A, R1] {
            press(&mut keyboard, key);
        }
        assert_eq!(keyboard.text, "00123456 0098967F\nDF\n");
        let names: Vec<&str> = (0..5).map(|_| {
            let name = LINES_PAGE_NAMES[keyboard.page];
            press(&mut keyboard, X);
            name
        }).collect();
        assert_eq!((names, keyboard.page), (vec!["abc", "ABC", "àéñ", "0-F", "abc"], 1));
        // letters type as they are
        keyboard.text = "12345678".into();
        keyboard.type_key('a');
        assert_eq!(keyboard.text, "12345678a");
    }

    /// pasted or typed text keeps its lines where there are lines, CRLF or
    /// not, and is one line where there aren't; a number pad takes only its
    /// keys, and the longest text stops it.
    #[test]
    fn pasted_text_fits_the_keyboard() {
        let mut keyboard = lines(true);
        keyboard.insert("[Max money]\r\n00123456\t0098967F\r\n\u{7}\rDD000000 00000002\n");
        assert_eq!(keyboard.text, "[Max money]\n00123456 0098967F\n\nDD000000 00000002\n");
        keyboard.insert(&"0".repeat(100));
        assert_eq!((keyboard.text.len(), keyboard.note.as_deref()), (100, Some("100 characters at most")));
        let mut name = Keyboard::new(request(20, &["Back", "OK"], Valid::Anything), &HashSet::new(), false);
        name.insert("Moon\r\njump\n");
        assert_eq!(name.text, "Moon jump");
        let pad = Request { numpad: Some([Some('-'), None]), ..request(8, &["OK"], Valid::Anything) };
        let mut pad = Keyboard::new(pad, &HashSet::new(), false);
        pad.insert("12a-3 4");
        assert_eq!(pad.text, "12-34");
    }

    /// a desktop's keys: Enter is a new line where there are lines and the
    /// confirming button where there aren't, Ctrl+Enter that always, Escape
    /// the first button and Backspace deletes.
    #[test]
    fn a_desktops_keys_type_and_answer() {
        let mut keyboard = lines(true);
        assert!(matches!(keyboard.typed(vec![Typed::Text("0012".into()), Typed::Enter, Typed::Text("ab".into()), Typed::Delete]), Outcome::Redraw));
        assert_eq!(keyboard.text, "0012\na");
        assert!(matches!(keyboard.typed(vec![Typed::Confirm, Typed::Text("x".into())]), Outcome::Answer(text, 1) if text == "0012\na"));
        assert!(matches!(keyboard.typed(vec![Typed::Cancel]), Outcome::Answer(_, 0)));
        assert!(matches!(keyboard.typed(Vec::new()), Outcome::None));
        let mut name = Keyboard::new(request(20, &["Back", "OK"], Valid::Anything), &HashSet::new(), false);
        assert!(matches!(name.typed(vec![Typed::Text("Moon".into()), Typed::Enter]), Outcome::Answer(text, 1) if text == "Moon"));
    }

    /// a name a cheat has already is turned down.
    #[test]
    fn a_taken_name_is_turned_down() {
        let mut keyboard = Keyboard::new(request(20, &["Back", "OK"], Valid::Anything), &HashSet::new(), false).taking_none_of(vec!["Moon jump".into()]);
        keyboard.insert(" Moon jump ");
        assert!(matches!(press(&mut keyboard, START), Outcome::Redraw));
        assert_eq!(keyboard.note.as_deref(), Some("Name already used"));
        keyboard.insert("2");
        assert!(matches!(press(&mut keyboard, START), Outcome::Answer(text, 1) if text == " Moon jump 2"));
    }

    /// the lines' keys stay on the bottom screen, below the lines, and Paste
    /// is there only with a clipboard and asks for its text.
    #[test]
    fn the_lines_keys_fit_and_paste_asks() {
        for paste in [false, true] {
            let mut keyboard = lines(paste);
            let areas = keyboard.areas();
            assert!(areas.iter().flatten().all(|&[left, top, right, bottom]| left >= 0.0 && right <= 640.0 && top >= 114.0 && bottom <= 440.0));
            let items = keyboard.items();
            assert_eq!(items.iter().any(|&(item, ..)| item == Item::Paste), paste);
            assert!(items.iter().all(|&(_, first, span)| first + span <= ACROSS + 0.001));
            if paste {
                let at = items.iter().position(|&(item, ..)| item == Item::Paste).unwrap();
                let [left, top, right, bottom] = areas[4][at];
                assert!(matches!(keyboard.input(&HashSet::new(), Some(((left + right) / 2.0, (top + bottom) / 2.0))), Outcome::Paste));
            }
        }
        let font = Font::load();
        let canvas = Canvas::new(&font, (640, 480));
        for (label, span) in [("New line", 1.5), ("Paste", 1.0), ("Cancel", 1.5), ("0-F", 1.5)] {
            assert!(canvas.measure(BIG, label) <= span * (WIDE + GAP) - GAP - 8.0, "{label}");
        }
    }

    #[test]
    fn a_held_a_from_opening_it_types_nothing() {
        let mut keyboard = Keyboard::new(request(10, &["Cancel", "OK"], Valid::Anything), &HashSet::from([A]), true);
        keyboard.input(&HashSet::from([A]), Some((60.0, 160.0)));
        assert_eq!(keyboard.text, "");
        press(&mut keyboard, A);
        assert_eq!(keyboard.text, "q");
    }

    #[test]
    fn it_stops_at_the_longest_text() {
        let mut keyboard = Keyboard::new(request(2, &["OK"], Valid::Anything), &HashSet::new(), false);
        for _ in 0..3 {
            press(&mut keyboard, Y);
        }
        assert_eq!(keyboard.text, "  ");
        assert!(keyboard.note.is_some());
    }

    #[test]
    fn the_confirming_button_waits_for_text_the_game_takes() {
        let mut keyboard = Keyboard::new(request(10, &["Cancel", "OK"], Valid::NotEmptyNotBlank), &HashSet::new(), false);
        assert!(matches!(press(&mut keyboard, START), Outcome::Redraw));
        assert_eq!(keyboard.note.as_deref(), Some("It needs some text"));
        press(&mut keyboard, A);
        assert!(matches!(press(&mut keyboard, START), Outcome::Answer(text, 1) if text == "q"));
        assert!(matches!(press(&mut keyboard, SELECT), Outcome::Answer(_, 0)));
    }

    #[test]
    fn the_dpad_walks_into_the_last_row_and_out() {
        let mut keyboard = Keyboard::new(request(10, &["Cancel", "OK"], Valid::Anything), &HashSet::new(), false);
        for _ in 0..3 {
            press(&mut keyboard, RIGHT);
        }
        for _ in 0..3 {
            press(&mut keyboard, DOWN);
        }
        // the space bar is under the fourth key
        assert_eq!((keyboard.row, keyboard.column), (4, 1));
        press(&mut keyboard, A);
        assert_eq!(keyboard.text, " ");
        press(&mut keyboard, UP);
        assert_eq!(keyboard.row, 3);
        press(&mut keyboard, A);
        assert_eq!(keyboard.text, " c");
    }

    #[test]
    fn a_finger_types_the_key_under_it() {
        let mut keyboard = Keyboard::new(request(10, &["OK"], Valid::Anything), &HashSet::new(), false);
        let [left, top, right, bottom] = Keyboard::area(2, 1.0, 1.0, 10.0);
        keyboard.input(&HashSet::new(), Some(((left + right) / 2.0, (top + bottom) / 2.0)));
        keyboard.input(&HashSet::new(), Some(((left + right) / 2.0, (top + bottom) / 2.0)));
        assert_eq!(keyboard.text, "s");
        let [left, top, ..] = Keyboard::area(4, 6.0, 4.0, 10.0);
        keyboard.input(&HashSet::new(), None);
        assert!(matches!(keyboard.input(&HashSet::new(), Some((left + 5.0, top + 5.0))), Outcome::Answer(text, 0) if text == "s"));
    }

    /// a number pad types digits and the keys beside its 0, and nothing
    /// else, the console keeping to them too.
    #[test]
    fn a_number_pad_types_only_its_keys() {
        let request = Request { numpad: Some([Some('-'), None]), ..request(4, &["Cancel", "OK"], Valid::Anything) };
        let mut keyboard = Keyboard::new(request, &HashSet::new(), false);
        press(&mut keyboard, A);
        press(&mut keyboard, X);
        press(&mut keyboard, Y);
        for _ in 0..3 {
            press(&mut keyboard, DOWN);
        }
        press(&mut keyboard, A);
        assert_eq!(keyboard.text, "1-");
        assert_eq!(keyboard.areas().len(), 5);
        assert!(keyboard.areas().iter().flatten().all(|&[left, top, right, bottom]| left >= 0.0 && right <= 640.0 && top >= 0.0 && bottom <= 480.0));
    }
}
