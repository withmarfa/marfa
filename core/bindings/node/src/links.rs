use napi_derive::napi;

use crate::count;

/// A link in a text, as `linkParts` reads it.
/// Every position is a range of UTF-16 code units in the text, as a JavaScript string counts them.
#[napi(object)]
pub struct LinkParts {
    /// As it appears in the text, brackets included.
    pub text: String,
    pub start: i64,
    pub end: i64,
    /// The text between the brackets, trimmed, with an escaped pipe in a table cell read as the bar: what the link is bound by and what `linkCandidates` takes.
    pub target: String,
    /// What the link names. Empty for a link to a heading of the same text.
    pub name: LinkPart,
    pub heading: Option<LinkPart>,
    /// The row a `#^` names, in place of a heading.
    pub row: Option<LinkPart>,
    pub alias: Option<LinkPart>,
}

/// One part of a link, trimmed, and where it sits in the text.
#[napi(object)]
pub struct LinkPart {
    pub text: String,
    pub start: i64,
    pub end: i64,
}

/// Whether a link names one item.
#[napi(string_enum = "snake_case")]
pub enum LinkState {
    /// Saving the link in the item's body would make its edge to `item`.
    Bound,
    /// More than one item the copy holds answers to it.
    Ambiguous,
    /// No item, or one the copy cannot tell is the only one, since it holds a slice: the server's lookup decides.
    Unresolved,
}

/// The items a link could name, from the copy alone.
#[napi(object)]
pub struct LinkCandidates {
    /// The link's text between its brackets, as asked.
    pub target: String,
    pub state: LinkState,
    /// The item it names, where `state` is `bound`.
    pub item: Option<String>,
    /// Every item outside the bin the copy holds that answers to the link's name, by id, title or file path, without regard to case or Unicode form; and the bound item.
    pub candidates: Vec<String>,
}

fn link_part(part: marfa_core::LinkPart) -> LinkPart {
    LinkPart {
        text: part.text,
        start: count(part.start),
        end: count(part.end),
    }
}

/// Every link in `text` in order, repeats included, split as Marfa reads it, with each part's place in the text.
#[napi]
pub fn link_parts(text: String) -> Vec<LinkParts> {
    marfa_core::link_parts(&text)
        .into_iter()
        .map(|link| LinkParts {
            text: link.text,
            start: count(link.start),
            end: count(link.end),
            target: link.target,
            name: link_part(link.name),
            heading: link.heading.map(link_part),
            row: link.row.map(link_part),
            alias: link.alias.map(link_part),
        })
        .collect()
}
