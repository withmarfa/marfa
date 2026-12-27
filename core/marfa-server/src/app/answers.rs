//! How much of an answer is held at once. A page of a listing ends once it holds `ANSWER_BYTES`.
//! An answer with no cursor is read and sent in slices of that size.

use std::sync::Arc;

use futures_util::StreamExt;
use futures_util::stream::{self, BoxStream};
use serde_json::Value;

use super::App;
use super::access::Caller;
use super::access::reach::{self, Demand};
use super::items::{Reader, reading, reading_under};
use super::refusal::Result;

pub const ANSWER_BYTES: usize = 4 * 1024 * 1024;

pub(crate) struct Page<T> {
    pub records: Vec<T>,
    pub more: bool,
    bytes: usize,
    most: usize,
}

impl<T> Page<T> {
    pub fn new(most: i64) -> Page<T> {
        Page::beside(0, most)
    }

    /// A page of an answer that already holds `bytes`.
    pub fn beside(bytes: usize, most: i64) -> Page<T> {
        Page {
            records: Vec::new(),
            more: false,
            bytes,
            most: usize::try_from(most).unwrap_or(usize::MAX),
        }
    }

    // Asked only with another record at hand, so a page that is full has more after it.
    pub fn is_full(&mut self) -> bool {
        self.more = self.records.len() >= self.most
            || (self.bytes >= ANSWER_BYTES && !self.records.is_empty());
        self.more
    }

    pub fn push(&mut self, record: T, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.records.push(record);
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Page<String> {
    pub fn push_text(&mut self, text: String) {
        let bytes = text.len();
        self.push(text, bytes);
    }

    pub fn answered(&self, next_cursor: Option<String>) -> String {
        format!(
            "{{\"data\":[{}],\"next_cursor\":{}}}",
            self.records.join(","),
            next_cursor.map_or(Value::Null, Value::from)
        )
    }
}

pub(crate) struct Slice {
    pub text: String,
    pub is_first: bool,
}

impl Slice {
    pub fn is_full(&self) -> bool {
        self.text.len() >= ANSWER_BYTES
    }

    /// Adds the record at place `at` of a list that can run over several slices.
    pub fn record(&mut self, at: usize, record: &str) {
        if at > 0 {
            self.text.push(',');
        }
        self.text.push_str(record);
    }
}

pub struct Sliced {
    pub first: String,
    pub rest: Option<BoxStream<'static, Result<String>>>,
}

impl Sliced {
    pub async fn whole(self) -> Result<String> {
        let mut text = self.first;
        if let Some(mut rest) = self.rest {
            while let Some(slice) = rest.next().await {
                text.push_str(&slice?);
            }
        }
        Ok(text)
    }
}

/// What is left of an answer, with what its caller could read when it began.
struct Left<F> {
    fill: F,
    authority: Option<Value>,
}

type Filled<F> = (String, Option<Left<F>>);

fn filling<F>(left: Left<F>) -> impl FnOnce(&Reader<'_, '_>) -> Result<Filled<F>> + Send + 'static
where
    F: FnMut(&Reader<'_, '_>, &mut Slice) -> Result<bool> + Send + 'static,
{
    let Left {
        mut fill,
        authority,
    } = left;
    move |read| {
        let is_first = authority.is_none();
        if !is_first && authority != Some(read.caller.read_authority()?) {
            return Err(reach::changed());
        }
        let mut slice = Slice {
            text: String::new(),
            is_first,
        };
        if fill(read, &mut slice)? {
            return Ok((slice.text, None));
        }
        let authority = match authority {
            None => Some(read.caller.read_authority()?),
            held => held,
        };
        Ok((slice.text, Some(Left { fill, authority })))
    }
}

/// `fill` adds to a slice until it is full, and answers whether the answer is whole. Each slice is
/// read in a snapshot of its own, so what `fill` keeps between two is judged again, and a client
/// that reads slowly holds no snapshot open.
pub(crate) async fn sliced<F>(app: &Arc<App>, caller: &Caller, fill: F) -> Result<Sliced>
where
    F: FnMut(&Reader<'_, '_>, &mut Slice) -> Result<bool> + Send + 'static,
{
    let demand = Demand::pending();
    let whole = Left {
        fill,
        authority: None,
    };
    let (first, left) = reading(app, caller, filling(whole)).await?;
    let rest = left.map(|left| {
        let (app, caller) = (app.clone(), caller.clone());
        stream::try_unfold(Some(left), move |left| {
            let (app, caller, demand) = (app.clone(), caller.clone(), demand.clone());
            async move {
                let Some(left) = left else {
                    return Ok(None);
                };
                reading_under(&app, &caller, demand, filling(left))
                    .await
                    .map(Some)
            }
        })
        .boxed()
    });
    Ok(Sliced { first, rest })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::app::refusal::Refusal;
    use crate::http::test_instance::start;

    fn filled(most: i64, sizes: &[usize]) -> (usize, bool) {
        let mut page = Page::new(most);
        for size in sizes {
            if page.is_full() {
                break;
            }
            page.push((), *size);
        }
        (page.records.len(), page.more)
    }

    #[test]
    fn a_page_ends_at_its_count_or_its_bytes_and_always_holds_a_record() {
        assert_eq!(filled(2, &[1, 1]), (2, false));
        assert_eq!(filled(2, &[1, 1, 1]), (2, true));
        assert_eq!(filled(9, &[ANSWER_BYTES - 1, 1, 1]), (2, true));
        assert_eq!(filled(9, &[ANSWER_BYTES - 1, 1]), (2, false));
        assert_eq!(filled(9, &[5 * ANSWER_BYTES, 1]), (1, true));
        assert_eq!(filled(9, &[]), (0, false));
        let mut beside: Page<()> = Page::beside(ANSWER_BYTES, 9);
        assert!(!beside.is_full());
        beside.push((), 1);
        assert!(beside.is_full());
    }

    #[tokio::test]
    async fn a_slice_is_read_once_the_one_before_it_is_taken_and_a_failure_ends_the_answer() {
        let instance = start().await;
        let asked = |failing: Option<usize>| {
            let read = Arc::new(AtomicUsize::new(0));
            let counted = read.clone();
            let fill = move |_: &Reader<'_, '_>, slice: &mut Slice| {
                let at = counted.fetch_add(1, Ordering::SeqCst);
                if failing == Some(at) {
                    return Err(Refusal::validation("no more"));
                }
                assert_eq!(slice.is_first, at == 0);
                slice.record(at, &"a".repeat(ANSWER_BYTES));
                assert!(slice.is_full());
                Ok(at == 3)
            };
            (read, fill)
        };
        let caller = Caller::local();

        let (read, fill) = asked(None);
        let answer = sliced(&instance.app, &caller, fill).await.unwrap();
        let mut rest = answer.rest.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(read.load(Ordering::SeqCst), 1);
        assert!(rest.next().await.unwrap().is_ok());
        assert_eq!(read.load(Ordering::SeqCst), 2);

        let (_, fill) = asked(None);
        let answer = sliced(&instance.app, &caller, fill).await.unwrap();
        let whole = answer.whole().await.unwrap();
        assert_eq!(whole.len(), 4 * ANSWER_BYTES + 3);

        let (_, fill) = asked(Some(2));
        let answer = sliced(&instance.app, &caller, fill).await.unwrap();
        assert!(answer.whole().await.is_err());
        let (_, fill) = asked(Some(0));
        assert!(sliced(&instance.app, &caller, fill).await.is_err());
    }
}
