//! Whether an object store gives an object's bytes at once. `object_store` passes on neither the
//! storage class a listing names nor the class or archive tier a `HEAD` does, so they are read
//! from the answers to its own requests.

use std::collections::HashMap;

use async_trait::async_trait;
use http::Method;
use object_store::ClientOptions;
use object_store::client::{
    HttpClient, HttpConnector, HttpError, HttpRequest, HttpResponse, HttpService,
};
use serde::Deserialize;

/// How readily a store gives an object, as far as its listing says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Class {
    /// Its bytes are read at once. A store that names no class, or one not known here, is taken
    /// so: a read of an object it keeps archived still answers that it is.
    #[default]
    AtOnce,
    /// No read answers until the object is restored; a restored copy goes again, so a part in it is stored again.
    Archived,
    /// Intelligent-Tiering, which lists one class whatever the tier: only a `HEAD` says whether
    /// the object is in an archive tier.
    Tiered,
}

impl Class {
    fn named(name: &str) -> Class {
        match name {
            "GLACIER" | "DEEP_ARCHIVE" => Class::Archived,
            "INTELLIGENT_TIERING" => Class::Tiered,
            _ => Class::AtOnce,
        }
    }
}

/// The classes one page of a listing names, by the last segment of each key.
#[derive(Clone, Debug, Default)]
pub struct Classes(HashMap<String, Class>);

impl Classes {
    pub fn of(&self, name: &str) -> Class {
        self.0.get(name).copied().unwrap_or_default()
    }

    fn read(body: &[u8]) -> Classes {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Page {
            #[serde(default)]
            contents: Vec<Listed>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Listed {
            key: String,
            storage_class: Option<String>,
        }
        let page: Page = match quick_xml::de::from_reader(body) {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "A listing's storage classes were not read, so its objects are taken to read \
                     at once"
                );
                return Classes::default();
            }
        };
        Classes(
            page.contents
                .into_iter()
                .filter_map(|listed| {
                    let class = Class::named(&listed.storage_class?);
                    let name = listed.key.rsplit('/').next()?.to_string();
                    Some((name, class))
                })
                .collect(),
        )
    }
}

/// Marks the answer to a `HEAD` of an object that gives no bytes until it is restored: one in an
/// archive tier, or in an archived storage class.
#[derive(Clone, Copy, Debug)]
pub struct InArchiveTier;

/// Marks the answer to a `HEAD` of an archived object whose restore has completed: it reads until
/// the restore lapses.
#[derive(Clone, Copy, Debug)]
pub struct Restored;

const ARCHIVE_STATUS: &str = "x-amz-archive-status";
const STORAGE_CLASS: &str = "x-amz-storage-class";
const RESTORE: &str = "x-amz-restore";

/// The connections of `C`, whose answers carry what the store says of an object's class.
#[derive(Debug)]
pub struct Classed<C>(pub C);

impl<C: HttpConnector> HttpConnector for Classed<C> {
    fn connect(&self, options: &ClientOptions) -> object_store::Result<HttpClient> {
        Ok(HttpClient::new(Reading(self.0.connect(options)?)))
    }
}

#[derive(Debug)]
struct Reading(HttpClient);

/// Whether a `HEAD` answer names an archive tier, or an archived storage class, which a store
/// names on a `HEAD` unless it is the default class.
fn gives_no_bytes(answer: &HttpResponse) -> bool {
    let headers = answer.headers();
    headers.contains_key(ARCHIVE_STATUS)
        || headers
            .get(STORAGE_CLASS)
            .and_then(|class| class.to_str().ok())
            .is_some_and(|class| Class::named(class) == Class::Archived)
}

/// Whether a `HEAD` answer says the object was restored from an archive and reads again until the
/// restore lapses: it keeps its class and says `ongoing-request="false"` in `x-amz-restore`.
fn restored(answer: &HttpResponse) -> bool {
    answer
        .headers()
        .get(RESTORE)
        .and_then(|restore| restore.to_str().ok())
        .is_some_and(|restore| restore.contains("ongoing-request=\"false\""))
}

#[async_trait]
impl HttpService for Reading {
    async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let head = request.method() == Method::HEAD;
        let listing = request.method() == Method::GET
            && request
                .uri()
                .query()
                .is_some_and(|query| query.split('&').any(|pair| pair == "list-type=2"));
        let mut answer = self.0.execute(request).await?;
        if head && gives_no_bytes(&answer) {
            answer.extensions_mut().insert(InArchiveTier);
            if restored(&answer) {
                answer.extensions_mut().insert(Restored);
            }
        }
        if !listing || !answer.status().is_success() {
            return Ok(answer);
        }
        let (mut parts, body) = answer.into_parts();
        let body = body.bytes().await?;
        parts.extensions.insert(Classes::read(&body));
        Ok(HttpResponse::from_parts(parts, body.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_page_names_each_objects_class_by_the_end_of_its_key() {
        let page = br#"<?xml version="1.0" encoding="UTF-8"?>
            <ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <IsTruncated>false</IsTruncated>
            <Contents><Key>a/b/one</Key><StorageClass>GLACIER</StorageClass></Contents>
            <Contents><Key>a/b/two</Key><Size>1</Size></Contents>
            <Contents><Key>a/b/three</Key><StorageClass>DEEP_ARCHIVE</StorageClass></Contents>
            <Contents><Key>a/b/four</Key><StorageClass>INTELLIGENT_TIERING</StorageClass></Contents>
            <Contents><Key>a/b/five</Key><StorageClass>GLACIER_IR</StorageClass></Contents>
            </ListBucketResult>"#;
        let classes = Classes::read(page);
        assert_eq!(classes.of("one"), Class::Archived);
        assert_eq!(classes.of("two"), Class::AtOnce);
        assert_eq!(classes.of("three"), Class::Archived);
        assert_eq!(classes.of("four"), Class::Tiered);
        assert_eq!(classes.of("five"), Class::AtOnce);
        assert_eq!(classes.of("not-listed"), Class::AtOnce);
    }
}
