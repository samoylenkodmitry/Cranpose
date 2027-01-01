//! Content another application shares into this one.
//!
//! A share, a document intent, an "open with", a dropped file: all of them
//! arrive as [`IncomingContent`] and are collected as a stream scoped to the
//! composition. Nothing polls and nothing drains a queue — an item published
//! before any screen is listening waits in the framework's own backlog and is
//! handed to the first collector.

use cranpose_core::{EventStream, rememberEventStream};

use crate::{
    content::{BytesContent, ContentHandle, ContentMetadata, resolve_content},
    inbox::{Inbox, InboxObserver},
};

/// Where the bytes of an incoming item live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IncomingSource {
    /// The platform handed over the bytes directly.
    Bytes(Vec<u8>),
    /// The platform named the content; it is opened through the content
    /// resolver when it is read.
    Uri(String),
}

/// One item shared into the application.
///
/// This is `Send` on purpose: platform hosts publish from whatever thread
/// received the intent, and the framework hops it onto the UI thread before the
/// composition turns it into a [`ContentHandle`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingContent {
    /// Display name, when the sender provided one.
    pub name: Option<String>,
    /// MIME type, when the sender provided one.
    pub mime_type: Option<String>,
    /// Where the bytes are.
    pub source: IncomingSource,
}

impl IncomingContent {
    /// Creates an unnamed UTF-8 text share, including a URL shared as text.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self::from_bytes(text.into().into_bytes()).with_mime_type("text/plain")
    }

    /// Borrows a plain text share without opening a provider or treating a named file as text.
    #[must_use]
    pub fn plain_text(&self) -> Option<&str> {
        let mime = self.mime_type.as_deref()?.split(';').next()?;
        if !mime.trim().eq_ignore_ascii_case("text/plain")
            || self
                .name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty())
        {
            return None;
        }
        match &self.source {
            IncomingSource::Bytes(bytes) => std::str::from_utf8(bytes).ok(),
            IncomingSource::Uri(_) => None,
        }
    }

    /// An item whose bytes the platform already has.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            name: None,
            mime_type: None,
            source: IncomingSource::Bytes(bytes),
        }
    }

    /// An item the platform named rather than materialised.
    pub fn from_uri(uri: impl Into<String>) -> Self {
        Self {
            name: None,
            mime_type: None,
            source: IncomingSource::Uri(uri.into()),
        }
    }

    /// A file the platform handed over by its path, named after the file.
    pub fn from_file(path: &std::path::Path) -> Self {
        let content = Self::from_uri(crate::media::uri_for_path(path));
        match path.file_name().and_then(|name| name.to_str()) {
            Some(name) => content.with_name(name),
            None => content,
        }
    }

    /// Sets the display name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the MIME type.
    pub fn with_mime_type(mut self, mime_type: impl Into<String>) -> Self {
        self.mime_type = Some(mime_type.into());
        self
    }

    /// The display name the platform reported, or the last URI segment.
    pub fn display_name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.source {
            IncomingSource::Bytes(_) => "shared".to_string(),
            IncomingSource::Uri(uri) => uri
                .rsplit(['/', ':'])
                .find(|segment| !segment.is_empty())
                .unwrap_or(uri)
                .to_string(),
        }
    }

    /// Turns this item into readable content. Call it on the UI thread, where
    /// the platform's content resolver lives.
    ///
    /// Returns `None` only when the item names a URI this platform cannot open.
    pub fn content(self) -> Option<ContentHandle> {
        let name = self.display_name();
        match self.source {
            IncomingSource::Bytes(bytes) => {
                let mut metadata = ContentMetadata::named(name);
                metadata.mime_type = self.mime_type;
                Some(BytesContent::new(metadata, bytes).handle())
            }
            IncomingSource::Uri(uri) => resolve_content(&uri),
        }
    }
}

#[derive(Clone)]
enum Delivery {
    Share(IncomingContent),
    Drop(IncomingContent),
}

static INBOX: Inbox<Delivery> = Inbox::new("incoming share");

/// Registers `observer` for incoming content, replaying anything that arrived
/// before there was anywhere to put it.
///
/// Applications collect the stream from
/// [`rememberIncomingContent`] instead of calling this.
pub fn observe_incoming_content(
    observer: impl Fn(IncomingContent) + Send + Sync + 'static,
) -> InboxObserver {
    INBOX.observe(move |delivery| {
        let (Delivery::Share(item) | Delivery::Drop(item)) = delivery;
        observer(item);
    })
}

/// Publishes content shared into the application. Callable from any thread; the
/// framework moves each item onto the UI thread before a composition sees it.
pub fn publish_incoming_content(content: IncomingContent) {
    INBOX.publish(Delivery::Share(content));
}

pub(crate) fn publish_drop(content: IncomingContent) {
    INBOX.publish(Delivery::Drop(content));
}

/// Discards anything waiting for a collector. Used by tests and host teardown.
pub fn clear_incoming_content() {
    INBOX.clear();
}

/// Collects content shared into the application for as long as this call stays
/// in the composition. This includes files dropped on the application.
/// Applications with dedicated drop targets can use [`rememberIncomingShares`].
///
/// ```rust,no_run
/// use cranpose_macros::composable;
/// use cranpose_services::rememberIncomingContent;
///
/// #[composable]
/// fn Inbox() {
///     let shared = rememberIncomingContent();
///     cranpose_core::CollectEvents(shared, (), |item| {
///         log::info!("received {}", item.display_name());
///     });
/// }
/// ```
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberIncomingContent() -> EventStream<IncomingContent> {
    rememberEventStream((), |sender| {
        observe_incoming_content(move |content| sender.send(content))
    })
}

/// Collects shares and opened documents without the file copies from drag and drop.
///
/// Pair this stream with [`crate::rememberDragAndDropDrops`] or UI drop targets.
/// The platform reports the delivery route. Identical files shared and dropped
/// in either order remain independent. This stream shares the launch backlog
/// with [`rememberIncomingContent`]. Choose one collector for that backlog.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberIncomingShares() -> EventStream<IncomingContent> {
    rememberEventStream((), |sender| {
        INBOX.observe(move |delivery| {
            if let Delivery::Share(content) = delivery {
                sender.send(content);
            }
        })
    })
}

#[cfg(test)]
#[path = "tests/incoming_share_tests.rs"]
mod tests;
