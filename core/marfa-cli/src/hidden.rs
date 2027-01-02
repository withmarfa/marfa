//! Prompts that hide what is typed.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;

use crate::error::CliError;
use crate::held_signals::HeldSignals;

const TERMINAL: &str = "/dev/tty";
// In tenths of a second. Input still on its way when the answer ends, such as the rest of a pasted list, comes within it.
const QUIET: libc::cc_t = 2;
const MARK_PASTES: &str = "\x1b[?2004h";
const MARK_NO_PASTES: &str = "\x1b[?2004l";
const PASTE_STARTS: &[u8] = b"\x1b[200~";
const PASTE_ENDS: &[u8] = b"\x1b[201~";
const CTRL_C: u8 = 0x03;

/// One line, which can be empty.
pub fn line(label: &str) -> Result<String, CliError> {
    ask(&format!("{label} (what you type isn't shown): "), false)
}

/// Every line up to an empty one that nothing follows, without the empty lines at either end.
pub fn lines(opening: &str) -> Result<String, CliError> {
    ask(
        &format!(
            "{opening} What you type isn't shown. To finish, press Return on an empty line.\n"
        ),
        true,
    )
}

fn ask(prompt: &str, many: bool) -> Result<String, CliError> {
    // Held so that Ctrl-C puts the terminal back before it ends the process.
    let signals = HeldSignals::hold();
    let mut terminal = Terminal::hide()?;
    terminal.ask(prompt)?;
    let mut answer = Answer::new(many);
    loop {
        let typed = terminal.read()?;
        if signals.arrived() {
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted).into());
        }
        if typed.is_empty() && answer.ended && answer.paste.is_none() {
            break;
        }
        for byte in typed {
            if byte == CTRL_C && answer.paste.is_none() {
                // SAFETY: raising a signal has no memory effects of its own.
                unsafe { libc::raise(libc::SIGINT) };
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted).into());
            }
            if answer.take(byte) {
                terminal.show("\n")?;
            }
        }
    }
    drop(terminal);
    if answer.left_over {
        crate::errln!("Only the first line was kept. The rest was thrown away.");
    }
    let text = String::from_utf8(answer.text)
        .map_err(|_| CliError::Invalid("what was typed is not UTF-8".into()))?;
    Ok(text.trim_matches('\n').to_string())
}

struct Terminal {
    at: File,
    before: libc::termios,
    marks: bool,
}

impl Terminal {
    fn hide() -> std::io::Result<Terminal> {
        let at = File::options().read(true).write(true).open(TERMINAL)?;
        let before = settings(&at)?;
        let mut quiet = before;
        // With `ISIG`, Ctrl-Z would suspend the prompt, and the shell shows what is typed once it is back.
        quiet.c_lflag &= !(libc::ECHO | libc::ECHONL | libc::ICANON | libc::ISIG);
        // A pasted CRLF reads as one line end only while the two bytes are told apart.
        quiet.c_iflag &= !(libc::ICRNL | libc::INLCR | libc::IGNCR);
        quiet.c_cc[libc::VMIN] = 0;
        quiet.c_cc[libc::VTIME] = QUIET;
        set(&at, libc::TCSANOW, &quiet)?;
        Ok(Terminal {
            at,
            before,
            marks: std::env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb"),
        })
    }

    fn ask(&mut self, prompt: &str) -> std::io::Result<()> {
        let marks = if self.marks { MARK_PASTES } else { "" };
        self.show(&format!("{prompt}{marks}"))
    }

    fn show(&mut self, text: &str) -> std::io::Result<()> {
        self.at.write_all(text.as_bytes())
    }

    // What arrived, or nothing where nothing has for `QUIET`.
    fn read(&mut self) -> std::io::Result<Vec<u8>> {
        let mut buffer = [0; 4096];
        let read = match self.at.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => 0,
            read => read?,
        };
        if read == 0 {
            // A terminal that has gone can read as nothing too, and only this can tell.
            settings(&self.at)?;
        }
        Ok(buffer[..read].to_vec())
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.marks {
            let _ = self.show(MARK_NO_PASTES);
        }
        // `TCSAFLUSH` also throws away what is still unread, which a shell would otherwise run.
        let _ = set(&self.at, libc::TCSAFLUSH, &self.before);
    }
}

fn settings(terminal: &File) -> std::io::Result<libc::termios> {
    // SAFETY: `held` is written by `tcgetattr` before it is read.
    unsafe {
        let mut held: libc::termios = std::mem::zeroed();
        match libc::tcgetattr(terminal.as_raw_fd(), &mut held) {
            0 => Ok(held),
            _ => Err(std::io::Error::last_os_error()),
        }
    }
}

fn set(terminal: &File, when: libc::c_int, to: &libc::termios) -> std::io::Result<()> {
    // SAFETY: the descriptor is open, and `to` came from `tcgetattr`.
    match unsafe { libc::tcsetattr(terminal.as_raw_fd(), when, to) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

struct Answer {
    many: bool,
    text: Vec<u8>,
    ended: bool,
    left_over: bool,
    // An escape sequence that has not ended, such as an arrow key's.
    escape: Vec<u8>,
    paste: Option<Vec<u8>>,
    after_return: bool,
}

impl Answer {
    fn new(many: bool) -> Answer {
        Answer {
            many,
            text: Vec::new(),
            ended: false,
            left_over: false,
            escape: Vec::new(),
            paste: None,
            after_return: false,
        }
    }

    // Whether the cursor moves to a new line.
    fn take(&mut self, byte: u8) -> bool {
        if let Some(paste) = &mut self.paste {
            paste.push(byte);
            if !paste.ends_with(PASTE_ENDS) {
                return false;
            }
            let held = paste.len() - PASTE_ENDS.len();
            let pasted = lines_of(&paste[..held]);
            self.paste = None;
            return self.pasted(&pasted);
        }
        if self.in_escape(byte) {
            return false;
        }
        let after_return = std::mem::replace(&mut self.after_return, byte == b'\r');
        match byte {
            b'\n' if after_return => false,
            b'\r' | b'\n' => self.end_line(),
            // Ctrl-D
            0x04 => !std::mem::replace(&mut self.ended, true),
            0x08 | 0x7f => {
                let whole = self.text.iter().rposition(|byte| byte & 0xc0 != 0x80);
                self.erase_to(whole.unwrap_or(0))
            }
            // Ctrl-U
            0x15 => self.erase_to(0),
            // Ctrl-W
            0x17 => {
                let word = self.text.trim_ascii_end();
                let start = word.iter().rposition(u8::is_ascii_whitespace);
                self.erase_to(start.map_or(0, |space| space + 1))
            }
            b'\t' | 0x20.. => {
                self.add(&[byte]);
                false
            }
            _ => false,
        }
    }

    fn in_escape(&mut self, byte: u8) -> bool {
        match (self.escape.len(), byte) {
            (0, 0x1b) | (1, b'[' | b'O') => self.escape.push(byte),
            (0, _) => return false,
            (1, _) => {
                self.escape.clear();
                return false;
            }
            (_, 0x40..=0x7e) => {
                self.escape.push(byte);
                if self.escape == PASTE_STARTS {
                    self.paste = Some(Vec::new());
                }
                self.escape.clear();
            }
            _ => self.escape.push(byte),
        }
        true
    }

    fn end_line(&mut self) -> bool {
        if self.many {
            self.ended = self.line_start() == self.text.len();
            self.text.push(b'\n');
            return true;
        }
        !std::mem::replace(&mut self.ended, true)
    }

    fn pasted(&mut self, pasted: &[u8]) -> bool {
        if self.many {
            self.add(pasted);
            return false;
        }
        let from = pasted.iter().position(|byte| *byte != b'\n');
        let text = &pasted[from.unwrap_or(pasted.len())..];
        let end = text.iter().position(|byte| *byte == b'\n');
        let (first, rest) = text.split_at(end.unwrap_or(text.len()));
        self.add(first);
        let ends = pasted.contains(&b'\n') && self.end_line();
        self.add(rest);
        ends
    }

    fn add(&mut self, text: &[u8]) {
        if self.many {
            self.ended &= text.is_empty();
        } else if self.ended {
            self.left_over |= !text.trim_ascii().is_empty();
            return;
        }
        self.text.extend_from_slice(text);
    }

    fn line_start(&self) -> usize {
        let before = self.text.iter().rposition(|byte| *byte == b'\n');
        before.map_or(0, |end| end + 1)
    }

    fn erase_to(&mut self, start: usize) -> bool {
        if !self.ended {
            self.text.truncate(start.max(self.line_start()));
        }
        false
    }
}

fn lines_of(pasted: &[u8]) -> Vec<u8> {
    let mut lines = Vec::with_capacity(pasted.len());
    let mut after_return = false;
    for byte in pasted {
        if *byte == b'\r' {
            lines.push(b'\n');
        } else if *byte != b'\n' || !after_return {
            lines.push(*byte);
        }
        after_return = *byte == b'\r';
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(many: bool, typed: &str) -> (String, bool, bool) {
        let mut answer = Answer::new(many);
        for byte in typed.bytes() {
            answer.take(byte);
        }
        let text = String::from_utf8(answer.text).unwrap();
        (
            text.trim_matches('\n').into(),
            answer.ended,
            answer.left_over,
        )
    }

    #[test]
    fn one_line_ends_at_its_return_and_what_follows_is_left_over() {
        for (typed, text, ended, left_over) in [
            ("token\r", "token", true, false),
            ("\r", "", true, false),
            ("token\r\n\r\n", "token", true, false),
            ("token\rrm -r .\r", "token", true, true),
            ("tok", "tok", false, false),
            ("\x1b[200~token\x1b[201~", "token", false, false),
            ("a \x1b[200~token\x1b[201~s\r", "a tokens", true, false),
            ("\x1b[200~\r\ntoken\r\n\x1b[201~", "token", true, false),
            ("\x1b[200~token\rnext\x1b[201~", "token", true, true),
            ("token\r\x1b[200~next\x1b[201~", "token", true, true),
        ] {
            assert_eq!(
                given(false, typed),
                (text.into(), ended, left_over),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn many_lines_end_at_an_empty_one_that_nothing_follows() {
        for (typed, text, ended) in [
            ("a\rb\r\r", "a\nb", true),
            ("a\r\nb\r\n\r\n", "a\nb", true),
            ("a\rb\r", "a\nb", false),
            ("a\r\rb\r", "a\n\nb", false),
            ("\r", "", true),
            ("\x1b[200~a\r\r\rb\r\x1b[201~", "a\n\n\nb", false),
            ("\x1b[200~a\r\nb\r\n\x1b[201~\r", "a\nb", true),
            ("\x1b[200~a\rb\x1b[201~\r\r", "a\nb", true),
            ("a\rb\x04", "a\nb", true),
        ] {
            assert_eq!(given(true, typed), (text.into(), ended, false), "{typed:?}");
        }
    }

    #[test]
    fn keys_that_erase_and_move_leave_nothing_of_their_own() {
        for (typed, text) in [
            ("tokx\x7fen", "token"),
            ("caf\u{e9}\x7fe", "cafe"),
            ("wrong\x15token", "token"),
            ("two words \x17more", "two more"),
            ("a\rwrong\x15b\x7f\x7f\x7fc", "a\nc"),
            ("to\x1b[D\x1b[1;5C\x1bOAken", "token"),
            ("to\x1bken", "token"),
            ("\t\x01token", "\ttoken"),
        ] {
            assert_eq!(given(true, typed).0, text, "{typed:?}");
        }
    }
}
