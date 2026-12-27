use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::rc::Rc;

use quick_xml::Error as XmlError;
use quick_xml::errors::IllFormedError;
use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;
use zip::result::ZipError;

use crate::error::Refusal;
use crate::read::{Budget, Limits, filled, hashed};

type Zip<'a> = ZipArchive<Cursor<&'a [u8]>>;

// calamine 0.39 empties its buffer before each event it reads, but not inside these: it holds all that is between their tags at once, comments and other tags with the text.
const READ_WHOLE: [&str; 2] = ["t", "definedName"];

const ROOT_LINKS: &str = "_rels/.rels";
const DIRECTORY_ENTRY: &[u8] = b"PK\x01\x02";
const OLDER_FORMAT: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0];

// `zip` 9.9 keeps under this for an entry of the directory beside its name, extra fields and comment, which it keeps up to four times over.
const ENTRY: u64 = 512;
const ENTRY_TEXT_COPIES: u64 = 4;

fn from_zip(error: &ZipError) -> Refusal {
    match error {
        ZipError::UnsupportedArchive(reason) if *reason == ZipError::PASSWORD_REQUIRED => {
            Refusal::Encrypted
        }
        ZipError::InvalidPassword => Refusal::Encrypted,
        other => Refusal::Malformed(format!(
            "The file is not a workbook Marfa can read ({other}). Save it as .xlsx or CSV."
        )),
    }
}

// The parts `Xlsx::new` reads in calamine 0.39, and what it keeps of each.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Strings,
    Theme,
    Styles,
    Links,
    Workbook,
}

impl Part {
    // The most it keeps for one tag: the entry the tag adds to a list or a table, and the texts of an entry that the file does not state. A shared text is one `si` and a style one `xf`, and an honest file has many times more of the tags inside them.
    fn tag(self, name: &str) -> u64 {
        const BUILT_IN_FORMAT: u64 = 64;
        const SHORTEST_TEXT: u64 = 8;
        match self {
            Part::Strings if name == "si" => filled::<String>() + SHORTEST_TEXT,
            Part::Strings => 0,
            Part::Theme => filled::<calamine::Color>(),
            Part::Styles if name == "xf" => filled::<(calamine::Style, u8)>() + BUILT_IN_FORMAT,
            Part::Styles => hashed::<(String, String)>(),
            Part::Links => hashed::<(String, (String, String))>(),
            Part::Workbook => filled::<(calamine::Sheet, (String, String), String)>(),
        }
    }

    // How many times it holds a byte of the part at once. A text put together from pieces has up to twice the room it needs, and a name of the workbook is held whole in two buffers as it grows.
    fn copies(self) -> u64 {
        match self {
            Part::Theme | Part::Styles | Part::Links => 1,
            Part::Strings => 2,
            Part::Workbook => 6,
        }
    }
}

// Stops a tag or a text at the length the reader allows, before the buffer that holds it grows further.
struct Bounded<R> {
    inner: R,
    left: u64,
}

impl<R: BufRead> Read for Bounded<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.inner.read(into)
    }
}

impl<R: BufRead> BufRead for Bounded<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.left == 0 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.inner.fill_buf()
    }

    fn consume(&mut self, count: usize) {
        self.left = self.left.saturating_sub(count as u64);
        self.inner.consume(count);
    }
}

pub(super) fn attribute<'a>(tag: &'a BytesStart<'_>, name: &str) -> Option<Cow<'a, str>> {
    let mut all = tag.attributes();
    // Checking for a repeated name takes time that grows with the square of their count.
    all.with_checks(false);
    all.flatten()
        .find(|attribute| attribute.key.as_ref() == name)
        .map(|attribute| attribute.value)
}

fn normal(path: &[u8]) -> Vec<u8> {
    path.iter()
        .map(|byte| match byte {
            b'\\' => b'/',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

// Keeps calamine to the parts that were counted. It finds a part by rules of its own, so one it was not expected to read is refused rather than read.
#[derive(Default)]
pub(super) struct Gate {
    shut: RefCell<HashMap<u64, usize>>,
    // The first part calamine opens. Until then it looks for the directory, and may seek anywhere.
    first: Cell<Option<u64>>,
    begun: Cell<bool>,
    refused: Cell<Option<(u64, usize)>>,
}

pub(super) struct Gated<'a> {
    bytes: Cursor<&'a [u8]>,
    gate: Rc<Gate>,
}

impl Read for Gated<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.bytes.read(into)
    }
}

impl Seek for Gated<'_> {
    // Opening a part ends with a seek to its data.
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = self.bytes.seek(to)?;
        if self.gate.first.get() == Some(at) {
            self.gate.begun.set(true);
        }
        if self.gate.begun.get()
            && let Some(part) = self.gate.shut.borrow().get(&at)
        {
            self.gate.refused.set(Some((at, *part)));
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(at)
    }
}

pub(super) struct Package<'a> {
    bytes: &'a [u8],
    zip: Zip<'a>,
    gate: Rc<Gate>,
}

impl<'a> Package<'a> {
    // Everything calamine keeps as it opens the workbook is counted here first, because nothing stops it once it has begun.
    pub(super) fn check(bytes: &'a [u8], budget: &Budget) -> Result<Package<'a>, Refusal> {
        let limits = &budget.limits;
        if bytes.starts_with(OLDER_FORMAT) {
            return Err(Refusal::Malformed(
                "The file is an older Excel format or a protected workbook. Save it as .xlsx without a password.".into(),
            ));
        }
        // Every entry of the directory begins this way, and reading the directory keeps them all.
        if bytes
            .windows(DIRECTORY_ENTRY.len())
            .filter(|four| *four == DIRECTORY_ENTRY)
            .nth(limits.max_parts)
            .is_some()
        {
            return Err(Refusal::WorkbookTooManyParts {
                limit: limits.max_parts,
            });
        }
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|error| from_zip(&error))?;
        check_inflated(&mut zip, limits)?;
        let gate = Rc::new(Gate::default());
        let mut names = HashMap::new();
        for index in 0..zip.len() {
            let Ok(part) = zip.by_index_raw(index) else {
                continue;
            };
            names.insert(normal(part.name_raw()), index);
            let start = part.data_start().filter(|_| part.compressed_size() > 0);
            if let Some(start) = start
                && gate.shut.borrow_mut().insert(start, index).is_some()
            {
                return Err(Refusal::Malformed(
                    "Two parts of the workbook are in the same place. Save it again as .xlsx or CSV.".into(),
                ));
            }
        }
        let mut package = Package { bytes, zip, gate };
        package.count(&names, budget)?;
        Ok(package)
    }

    fn count(&mut self, names: &HashMap<Vec<u8>, usize>, budget: &Budget) -> Result<(), Refusal> {
        let limit = budget.limits.max_opened_bytes;
        let directory =
            (self.bytes.len() as u64).saturating_sub(self.zip.central_directory_start());
        // The directory is read twice: here and by calamine.
        let mut held = 2 * (self.zip.len() as u64 * ENTRY + directory * ENTRY_TEXT_COPIES);
        let mut workbook = None;
        if let Some(&root) = names.get(ROOT_LINKS.as_bytes()) {
            self.gate.first.set(self.open(root));
            self.walk(root, "", budget, |event, _| {
                if let Event::Start(tag) = event
                    && tag.local_name().as_ref() == "Relationship"
                    && attribute(tag, "Type")
                        .is_some_and(|kind| kind.ends_with("/relationships/officeDocument"))
                    && let Some(target) = attribute(tag, "Target")
                {
                    workbook = unescape(&target).ok().map(Cow::into_owned);
                }
                ControlFlow::Continue(())
            })?;
        }
        let Some(workbook) = workbook else {
            return Ok(());
        };
        let (folder, name) = workbook.split_at(workbook.rfind('/').map_or(0, |at| at + 1));
        let folder = folder.strip_prefix('/').unwrap_or(folder);
        let name = if name.is_empty() {
            "workbook.xml"
        } else {
            name
        };
        // A style has its own copy of its number format and its font's name, and a sheet of the path to its part.
        let (mut styles, mut format, mut font) = (0, 0, 0);
        let (mut sheets, mut target) = (0, 0);
        for (part, path) in [
            (Part::Strings, "sharedStrings.xml".to_string()),
            (Part::Theme, "theme/theme1.xml".to_string()),
            (Part::Styles, "styles.xml".to_string()),
            (Part::Links, format!("_rels/{name}.rels")),
            (Part::Workbook, name.to_string()),
        ] {
            let Some(&index) = names.get(&normal(format!("{folder}{path}").as_bytes())) else {
                continue;
            };
            self.open(index);
            let gathered = match part {
                Part::Strings => "si",
                Part::Workbook => "definedName",
                _ => "",
            };
            self.walk(index, gathered, budget, |event, _| {
                let length = event.len() as u64;
                held += length * part.copies();
                if let Event::Start(tag) = event {
                    let tag = tag.local_name();
                    held += part.tag(tag.as_ref());
                    match tag.as_ref() {
                        "xf" => styles += 1,
                        "numFmt" => format = length.max(format),
                        "name" => font = length.max(font),
                        "sheet" => sheets += 1,
                        "Relationship" => target = length.max(target),
                        _ => {}
                    }
                }
                if held > limit {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            })?;
        }
        held = held
            .saturating_add((format + font).saturating_mul(styles))
            .saturating_add((2 * (folder.len() as u64 + target)).saturating_mul(sheets));
        if held > limit {
            return Err(Refusal::WorkbookTooMuchToOpen { limit });
        }
        Ok(())
    }

    // Lets calamine read a part, and answers where its data starts.
    fn open(&self, index: usize) -> Option<u64> {
        let mut shut = self.gate.shut.borrow_mut();
        let start = shut
            .iter()
            .find_map(|(start, part)| (*part == index).then_some(*start))?;
        shut.remove(&start);
        Some(start)
    }

    pub(super) fn reader(&self) -> Gated<'a> {
        Gated {
            bytes: Cursor::new(self.bytes),
            gate: self.gate.clone(),
        }
    }

    // The part that calamine asked for and was kept from, which it may read from now on.
    pub(super) fn asked_for(&self) -> Option<usize> {
        let (start, part) = self.gate.refused.take()?;
        self.gate.shut.borrow_mut().remove(&start);
        Some(part)
    }

    // Gives each event of a part, and whether it is inside an element named `gathered`, whose text calamine puts together. A tag, that text and the names of the open tags are each held to the length of a piece, in the bytes the file writes them in.
    pub(super) fn walk(
        &mut self,
        index: usize,
        gathered: &str,
        budget: &Budget,
        mut each: impl FnMut(&Event<'_>, bool) -> ControlFlow<()>,
    ) -> Result<(), Refusal> {
        const OPEN_TAG: usize = size_of::<usize>();
        let limit = budget.limits.max_piece_bytes;
        let too_long = Refusal::WorkbookPieceTooLong { limit };
        // A text ends where the next tag is seen to begin.
        let room = limit + 1;
        let Ok(part) = self.zip.by_index(index) else {
            return Ok(());
        };
        let mut xml = quick_xml::Reader::from_reader(Bounded {
            inner: BufReader::new(part),
            left: room,
        });
        // As calamine reads it, but for the names of end tags, which it does not check.
        let config = xml.config_mut();
        config.check_end_names = true;
        config.expand_empty_elements = true;
        let mut buffer = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut names = 0;
        let mut inside: Option<(usize, u64)> = None;
        let mut whole: Option<usize> = None;
        let mut position = 0;
        loop {
            budget.running()?;
            xml.get_mut().left = room;
            buffer.clear();
            let event = match xml.read_event_into(&mut buffer) {
                Ok(Event::Eof) => return Ok(()),
                Ok(event) => event,
                Err(XmlError::Io(error)) if error.kind() == io::ErrorKind::FileTooLarge => {
                    return Err(too_long);
                }
                Err(XmlError::IllFormed(IllFormedError::MismatchedEndTag { .. })) => {
                    return Err(Refusal::Malformed(
                        "The workbook's tags do not close in order. Save it again as .xlsx or CSV."
                            .into(),
                    ));
                }
                // calamine meets the same error, and says what is wrong with the part.
                Err(_) => return Ok(()),
            };
            let written = xml.buffer_position() - position;
            position += written;
            if let Event::End(_) = &event {
                names -= open.pop().unwrap_or(0);
                whole = whole.filter(|depth| open.len() >= *depth);
                inside = inside.filter(|(depth, _)| open.len() >= *depth);
            }
            if let Some((_, text)) = &mut inside
                && (whole.is_some()
                    || matches!(
                        event,
                        Event::Text(_) | Event::CData(_) | Event::GeneralRef(_)
                    ))
            {
                *text += written;
            }
            if let Event::Start(tag) = &event {
                let length = tag.name().as_ref().len() + OPEN_TAG;
                open.push(length);
                names += length;
                let name = tag.local_name();
                if inside.is_none() && name.as_ref() == gathered {
                    inside = Some((open.len(), 0));
                }
                if whole.is_none() && READ_WHOLE.contains(&name.as_ref()) {
                    whole = Some(open.len());
                }
            }
            let text = inside.map_or(0, |(_, text)| text);
            if written.max(text).max(names as u64) > limit {
                return Err(too_long);
            }
            if each(&event, inside.is_some()).is_break() {
                return Ok(());
            }
        }
    }
}

fn check_inflated(zip: &mut Zip<'_>, limits: &Limits) -> Result<(), Refusal> {
    let too_big = Refusal::WorkbookTooBig {
        limit: limits.max_inflated_bytes,
    };
    match zip.decompressed_size() {
        Some(total) if total > u128::from(limits.max_inflated_bytes) => Err(too_big),
        Some(_) => Ok(()),
        // Parts that state no size are counted by inflating them.
        None => {
            let mut left = limits.max_inflated_bytes;
            for index in 0..zip.len() {
                let part = zip.by_index(index).map_err(|error| from_zip(&error))?;
                let counted = io::copy(&mut part.take(left + 1), &mut io::sink())
                    .map_err(|error| Refusal::Malformed(error.to_string()))?;
                if counted > left {
                    return Err(too_big);
                }
                left -= counted;
            }
            Ok(())
        }
    }
}
