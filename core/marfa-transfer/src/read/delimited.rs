//! CSV and TSV, read strictly: an unterminated quote or text after a closing quote is refused, not guessed.

use crate::error::Refusal;
use crate::read::{Budget, Limits, MAX_HEADERS};
use crate::sheet::{Cell, Position, Record, Sheet, check_headers, is_blank};

struct Rows<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    delimiter: char,
    line: u64,
    budget: Budget,
}

impl Rows<'_> {
    /// The next record, refused once it has more than `most` fields.
    fn next_record(&mut self, most: usize) -> Result<Option<(u64, Vec<String>)>, Refusal> {
        // Blank lines carry nothing.
        while let Some(&c) = self.chars.peek() {
            match c {
                '\n' => {
                    self.chars.next();
                    self.line += 1;
                }
                '\r' => {
                    self.chars.next();
                    if self.chars.peek() == Some(&'\n') {
                        self.chars.next();
                    }
                    self.line += 1;
                }
                _ => break,
            }
        }
        if self.chars.peek().is_none() {
            return Ok(None);
        }
        let start = self.line;
        let mut fields = Vec::new();
        loop {
            let (field, end) = self.field()?;
            self.budget.cells(1)?;
            self.budget.text(field.len())?;
            fields.push(field);
            match end {
                End::Delimiter if fields.len() == most => {
                    return Err(Refusal::TooManyColumns { limit: most });
                }
                End::Delimiter => {}
                End::Line | End::File => return Ok(Some((start, fields))),
            }
        }
    }

    fn field(&mut self) -> Result<(String, End), Refusal> {
        let mut out = String::new();
        if self.chars.peek() == Some(&'"') {
            self.chars.next();
            let opened = self.line;
            loop {
                match self.chars.next() {
                    None => {
                        return Err(Refusal::at(
                            Position::Line(opened),
                            "a quoted value is never closed. Close the quote, or double any quote inside the value.",
                        ));
                    }
                    Some('"') => {
                        if self.chars.peek() == Some(&'"') {
                            self.chars.next();
                            out.push('"');
                        } else {
                            break;
                        }
                    }
                    Some(c) => {
                        if c == '\n' {
                            self.line += 1;
                        } else if c == '\r' {
                            if self.chars.peek() == Some(&'\n') {
                                self.chars.next();
                                out.push('\r');
                                out.push('\n');
                                self.line += 1;
                                continue;
                            }
                            self.line += 1;
                        }
                        out.push(c);
                    }
                }
            }
            return match self.chars.peek() {
                None => Ok((out, End::File)),
                Some(&c) if c == self.delimiter => {
                    self.chars.next();
                    Ok((out, End::Delimiter))
                }
                Some(&('\n' | '\r')) => Ok((out, self.end_line())),
                Some(_) => Err(Refusal::at(
                    Position::Line(self.line),
                    "text follows a closing quote. Put the whole value in quotes and double any quote inside it.",
                )),
            };
        }
        loop {
            match self.chars.peek() {
                None => return Ok((out, End::File)),
                Some(&c) if c == self.delimiter => {
                    self.chars.next();
                    return Ok((out, End::Delimiter));
                }
                Some(&('\n' | '\r')) => return Ok((out, self.end_line())),
                Some(&c) => {
                    out.push(c);
                    self.chars.next();
                }
            }
        }
    }

    fn end_line(&mut self) -> End {
        if self.chars.next() == Some('\r') && self.chars.peek() == Some(&'\n') {
            self.chars.next();
        }
        self.line += 1;
        End::Line
    }
}

enum End {
    Delimiter,
    Line,
    File,
}

pub(super) fn read(text: &str, delimiter: u8, limits: &Limits) -> Result<Sheet, Refusal> {
    let mut rows = Rows {
        chars: text.chars().peekable(),
        delimiter: delimiter as char,
        line: 1,
        budget: Budget::new(limits),
    };
    let (_, headers) = rows.next_record(MAX_HEADERS)?.ok_or(Refusal::NoHeader)?;
    check_headers(&headers)?;
    let mut records = Vec::new();
    while let Some((line, mut fields)) = rows.next_record(usize::MAX)? {
        rows.budget
            .cells(headers.len().saturating_sub(fields.len()))?;
        let overflow = fields
            .split_off(fields.len().min(headers.len()))
            .iter()
            .filter(|text| !text.trim().is_empty())
            .count();
        let mut cells: Vec<Cell> = fields.into_iter().map(Cell::Text).collect();
        cells.resize(headers.len(), Cell::Empty);
        if cells.iter().all(is_blank) && overflow == 0 {
            continue;
        }
        if records.len() >= limits.max_records {
            return Err(Refusal::TooManyRecords {
                limit: limits.max_records,
            });
        }
        records.push(Record {
            position: Position::Line(line),
            cells,
            overflow,
        });
    }
    Ok(Sheet {
        name: None,
        headers,
        records,
    })
}
