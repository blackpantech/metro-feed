//! What the network says about a link: its title, and its article.

use crate::{
    MetroError,
    http::{
        page::{Page, PageFetcher},
        video_title::VideoTitles,
    },
    models::SavedKind,
    reader,
    store::{content::NewCopy, saved::SavedLink},
};

/// Number of columns of the text that checks that an article can be shown. The
/// text is not kept, so any ordinary width will do.
const CHECK_WIDTH: usize = 80;

/// The answer to the request for a link.
#[derive(Debug)]
pub(super) struct Answer {
    /// Title of the page or video. Never blank.
    pub(super) title: Option<String>,
    /// The article of the page. Always `None` when it was not asked for.
    article: Option<ArticleText>,
    /// Why the article is missing if it was asked for, or else why the title
    /// is.
    pub(super) reason: Option<String>,
}

/// An article that can be shown, without its title.
#[derive(Debug)]
struct ArticleText {
    /// Author named by the page. Never blank.
    author: Option<String>,
    /// The article alone, as HTML.
    html: String,
}

impl Answer {
    /// The answer with a title at most.
    fn title_only(title: Result<String, MetroError>) -> Self {
        let (title, reason) = match title {
            Ok(title) => (Some(title), None),
            Err(error) => (None, Some(error.into_message())),
        };
        Self {
            title,
            article: None,
            reason,
        }
    }

    /// The article to store as a copy, if there is one.
    pub(super) fn copy(&self) -> Option<NewCopy<'_>> {
        self.article.as_ref().map(|article| NewCopy {
            title: self.title.as_deref(),
            author: article.author.as_deref(),
            html: &article.html,
        })
    }
}

/// Ask the network for the title of a link, and for its article if
/// `with_article` is set.
///
/// This is one call: to the source of video titles for a video, and to the page
/// of any other link. A video has no article.
pub(super) fn ask<P: PageFetcher, V: VideoTitles>(
    pages: &P,
    video_titles: &V,
    link: &SavedLink<'_>,
    with_article: bool,
) -> Answer {
    if link.kind == SavedKind::Video {
        // The key of a video is its canonical URL.
        return Answer::title_only(video_titles.title(&link.key));
    }
    let page = match pages.fetch(link.url) {
        Ok(page) => page,
        Err(error) => return Answer::title_only(Err(error)),
    };
    if !with_article {
        return Answer::title_only(page_title(&page));
    }
    read_article(&page).unwrap_or_else(|error| Answer {
        reason: Some(error.into_message()),
        ..Answer::title_only(page_title(&page))
    })
}

/// Read the article of a page, with its title.
///
/// # Errors
///
/// [`MetroError::Generic`] when the page has no article, or one that cannot be
/// shown.
fn read_article(page: &Page) -> Result<Answer, MetroError> {
    let article = reader::extract_article(&page.html, &page.final_url)?;
    reader::render_page(&article.html, Some(&page.final_url), CHECK_WIDTH)?;
    let reason = article.title.is_none().then(|| no_title().into_message());
    Ok(Answer {
        title: article.title,
        article: Some(ArticleText {
            author: article.byline,
            html: article.html,
        }),
        reason,
    })
}

/// The title of a page, with or without an article.
fn page_title(page: &Page) -> Result<String, MetroError> {
    reader::page_title(&page.html)?.ok_or_else(no_title)
}

/// The error of a page without a title.
pub(super) fn no_title() -> MetroError {
    MetroError::Generic("the page has no title".to_string())
}
