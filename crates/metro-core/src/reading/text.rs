//! The text of the page behind a link: downloaded, or taken from the copy that
//! was kept of its article.
//!
//! These are the steps that every kind of reading shares. Which copy to use,
//! what to do when there is no text, and what to write in the database are up
//! to the caller: nothing here opens the database.

use std::fmt::Display;

use super::read::{ReadOptions, TextSource};
use crate::{
    MetroError,
    http::page::PageFetcher,
    reader::{self, RenderedText},
    store::content::{NewCopy, StoredCopy},
};

/// A text to show, with what its page says about it.
pub(super) struct FoundText {
    /// Where the text comes from.
    pub(super) source: TextSource,
    /// Title of the extracted article. Never blank.
    pub(super) title: Option<String>,
    /// Author named by the extracted article. Never blank.
    pub(super) byline: Option<String>,
    /// The text, which is not empty.
    pub(super) rendered: RenderedText,
    /// The article alone, as HTML, when it has just been downloaded.
    downloaded: Option<String>,
}

impl FoundText {
    /// A text that no article was extracted for: it has no title and no author
    /// of its own, and no copy is made of it.
    pub(super) fn without_article(source: TextSource, rendered: RenderedText) -> Self {
        Self {
            source,
            title: None,
            byline: None,
            rendered,
            downloaded: None,
        }
    }

    /// The article to store as a copy. `None` unless it has just been
    /// downloaded: a whole page, a copy and the text of a feed are not stored.
    pub(super) fn new_copy(&self) -> Option<NewCopy<'_>> {
        self.downloaded.as_deref().map(|html| NewCopy {
            title: self.title.as_deref(),
            author: self.byline.as_deref(),
            html,
        })
    }
}

/// Get the text behind `link` from `copy`, or else from its page.
///
/// A copy is used without any request, unless `options.refresh` is set. The
/// page then comes first, and the copy only serves if the page gives no text.
/// With the raw option, the caller passes no copy.
///
/// # Errors
///
/// Those of [`page_text`], when there is no copy to show instead, and
/// [`MetroError::Generic`] for a copy that cannot be shown.
pub(super) fn copy_or_page<P: PageFetcher>(
    pages: &P,
    link: &str,
    copy: Option<StoredCopy>,
    options: ReadOptions,
) -> Result<FoundText, MetroError> {
    let Some(copy) = copy else {
        return page_text(pages, link, options);
    };
    let page_error = if options.refresh {
        match page_text(pages, link, options) {
            Ok(found) => return Ok(found),
            Err(error) => Some(error),
        }
    } else {
        None
    };
    let rendered = match reader::render_page(&copy.html, Some(link), options.width) {
        Ok(rendered) => rendered,
        // The user asked for the page: its error is the one to report when the
        // copy shows nothing either.
        Err(error) => return Err(page_error.unwrap_or(error)),
    };
    Ok(FoundText {
        source: TextSource::Copy {
            fetched_at: copy.fetched_at,
            reason: page_error.map(MetroError::into_message),
        },
        title: copy.title,
        byline: copy.author,
        rendered,
        downloaded: None,
    })
}

/// Download the page at `link` and render its article, or all of it.
///
/// # Errors
///
/// - [`MetroError::Network`] if the page cannot be downloaded.
/// - [`MetroError::NotFound`] if the request ends on the consent site of
///   `YouTube`, which any link can redirect to. What is missing is the page,
///   not the item or the entry: pass the error to [`suggest_browser`], or keep
///   only its message.
/// - [`MetroError::Generic`] if it is not HTML, or shows no text.
pub(super) fn page_text<P: PageFetcher>(
    pages: &P,
    link: &str,
    options: ReadOptions,
) -> Result<FoundText, MetroError> {
    let page = pages.fetch(link)?;
    let base_url = Some(page.final_url.as_str());
    if options.raw {
        let rendered = reader::render_page(&page.html, base_url, options.width)?;
        return Ok(FoundText::without_article(TextSource::Page, rendered));
    }
    let article = reader::extract_article(&page.html, &page.final_url)?;
    let rendered = reader::render_page(&article.html, base_url, options.width)?;
    Ok(FoundText {
        source: TextSource::Page,
        title: article.title,
        byline: article.byline,
        rendered,
        downloaded: Some(article.html),
    })
}

/// Add to the error of a page how to open it in the browser, which may show
/// what Metro cannot. `id` is what the user would open.
///
/// [`MetroError::Network`] keeps its class, and any other becomes
/// [`MetroError::Generic`]. The item or the entry exists, so the caller must
/// not report [`MetroError::NotFound`], whose exit code says that it does not.
pub(super) fn suggest_browser(error: MetroError, id: impl Display) -> MetroError {
    let class = match error {
        MetroError::Network(_) => MetroError::Network,
        _ => MetroError::Generic,
    };
    class(format!(
        "{}; to open it in the browser, run `metro open {id}`",
        error.into_message()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Not found" is about the item or the entry, which exists here.
    #[test]
    fn test_only_a_network_error_keeps_its_class() {
        let suggest = |class: fn(String) -> MetroError| suggest_browser(class("why".into()), "s1");
        for class in [MetroError::NotFound, MetroError::Usage, MetroError::Generic] {
            let error = suggest(class);
            assert!(matches!(error, MetroError::Generic(_)), "{error:?}");
        }
        let error = suggest(MetroError::Network);
        assert!(matches!(error, MetroError::Network(_)), "{error:?}");
    }
}
