//! How the user looks at the PDF: the zoom, the scroll position and the current page.

use rune::{MagnifyEvent, ScrollPos, ScrollSource, TextEdit, Tx};

use crate::document::Document;
use crate::state::State;
use crate::view;

/// The key of the page number field.
pub const PAGE_KEY: &str = "page-number";
/// The space around the pages.
pub const MARGIN: f32 = 28.0;
/// The space between two pages.
pub const PAGE_GAP: f32 = 20.0;
const FIT_WIDTH: (f32, f32) = (200.0, 860.0);
/// Screen points for each PDF point.
const ZOOM_STEPS: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0];
/// The part of the previous page that stays visible after a jump to a page.
const PAGE_LEAD: f32 = 12.0;

/// The page width that fits in `width` points.
pub fn fit_width(width: f32) -> f32 {
    (width - 2.0 * MARGIN).clamp(FIT_WIDTH.0, FIT_WIDTH.1)
}

#[derive(Default)]
pub struct Viewer {
    /// Screen points for each PDF point. `None` follows the width of the window.
    zoom: Option<f32>,
    /// The scroll position and the size of the area that shows the pages.
    offset: [f32; 2],
    size: [f32; 2],
    page: usize,
    /// The page that the user asked for. At the end of a PDF it cannot reach the top, so the
    /// scroll position alone does not tell which page it is.
    target: Option<usize>,
    pub page_input: TextEdit,
}

impl Viewer {
    /// Shows a new PDF from its start.
    pub fn reset(&mut self) {
        *self = Self {
            size: self.size,
            ..Self::default()
        };
        self.show_page_number();
    }

    pub fn offset(&self) -> [f32; 2] {
        self.offset
    }

    /// The page index.
    pub fn page(&self) -> usize {
        self.page
    }

    /// `width` is the width of the area that shows the pages.
    pub fn scale(&self, document: &Document, width: f32) -> f32 {
        self.zoom.unwrap_or(fit_width(width) / document.width())
    }

    pub fn current_scale(&self, document: &Document) -> f32 {
        self.scale(document, self.size[0])
    }

    /// The next zoom step, or `None` at the limit.
    pub fn next_step(&self, document: &Document, is_larger: bool) -> Option<f32> {
        // A small difference is not a visible step.
        let scale = self.current_scale(document);
        if is_larger {
            ZOOM_STEPS.into_iter().find(|step| *step > scale * 1.01)
        } else {
            ZOOM_STEPS
                .into_iter()
                .rev()
                .find(|step| *step < scale * 0.99)
        }
    }

    fn set_page(&mut self, page: usize) {
        self.page = page;
        // Do not change the number while the user enters one.
        if !self.page_input.focused {
            self.show_page_number();
        }
    }

    pub fn show_page_number(&mut self) {
        self.page_input.replace_text((self.page + 1).to_string());
    }

    /// The user can then enter a new number immediately.
    pub fn select_page_number(&mut self) {
        self.page_input.set_selection(0, self.page_input.text.len());
    }

    fn page_in_view(&self, document: &Document) -> usize {
        self.target
            .filter(|page| *page < document.pages.len())
            .unwrap_or_else(|| {
                largest_visible_page(
                    document,
                    self.current_scale(document),
                    self.offset[1],
                    self.size[1],
                )
            })
    }

    /// Changes the zoom. The PDF point below `at`, in this area, stays in its place.
    fn set_zoom(&mut self, document: &Document, zoom: Option<f32>, at: [f32; 2]) {
        let before = self.current_scale(document);
        self.zoom = zoom;
        let after = self.current_scale(document);

        let left = content_width(document, before, self.size[0]) / 2.0;
        let x = (self.offset[0] + at[0] - left) / before;
        let [width, height] = [
            content_width(document, after, self.size[0]),
            content_height(document, after),
        ];
        let y = self.offset[1] + at[1];
        let (page, top) = page_tops(document, before)
            .take_while(|(_, top)| *top <= y)
            .last()
            .unwrap_or((0, MARGIN));
        let new_top = page_top(document, after, page);
        let offset = [
            x * after + width / 2.0 - at[0],
            (y - top) / before * after + new_top - at[1],
        ];
        // The next change can come before the window reports its new scroll position.
        self.offset = [
            offset[0].clamp(0.0, (width - self.size[0]).max(0.0)),
            offset[1].clamp(0.0, (height - self.size[1]).max(0.0)),
        ];
        self.target = None;
        self.set_page(self.page_in_view(document));
    }
}

/// The index of each page and its distance from the start of the content.
fn page_tops(document: &Document, scale: f32) -> impl Iterator<Item = (usize, f32)> {
    document
        .pages
        .iter()
        .scan(MARGIN, move |next, page| {
            let top = *next;
            *next += page.size.1 * scale + PAGE_GAP;
            Some(top)
        })
        .enumerate()
}

fn page_top(document: &Document, scale: f32, page: usize) -> f32 {
    page_tops(document, scale)
        .nth(page)
        .map_or(MARGIN, |(_, top)| top)
}

pub fn content_width(document: &Document, scale: f32, width: f32) -> f32 {
    width.max(document.width() * scale + 2.0 * MARGIN)
}

fn content_height(document: &Document, scale: f32) -> f32 {
    page_tops(document, scale)
        .zip(&document.pages)
        .last()
        .map_or(0.0, |((_, top), page)| top + page.size.1 * scale + MARGIN)
}

/// The first page wins when two pages are equally visible.
fn largest_visible_page(document: &Document, scale: f32, start: f32, height: f32) -> usize {
    let mut best = (0, 0.0);
    for ((index, top), page) in page_tops(document, scale).zip(&document.pages) {
        let bottom = top + page.size.1 * scale;
        let visible = bottom.min(start + height) - top.max(start);
        if visible > best.1 + 0.5 {
            best = (index, visible);
        }
    }
    best.0
}

impl State {
    pub fn zoom_step(&mut self, is_larger: bool, tx: &mut Tx) {
        let step = self
            .document
            .as_ref()
            .and_then(|document| self.viewer.next_step(document, is_larger));
        if step.is_some() {
            self.zoom(step, self.viewer.size.map(|size| size / 2.0), tx);
        }
    }

    pub fn zoom_to_fit(&mut self, tx: &mut Tx) {
        self.zoom(None, self.viewer.size.map(|size| size / 2.0), tx);
    }

    /// A pinch, or the wheel with the Control key.
    pub fn magnify(&mut self, event: MagnifyEvent, tx: &mut Tx) {
        let Some(document) = &self.document else {
            return;
        };
        let scale = self.viewer.current_scale(document);
        // The fit of a very small or very large page can be outside the steps.
        let fit = fit_width(self.viewer.size[0]) / document.width();
        let smallest = ZOOM_STEPS[0].min(fit);
        let largest = ZOOM_STEPS[ZOOM_STEPS.len() - 1].max(fit);
        let zoom = (scale * (1.0 + event.delta)).clamp(smallest, largest);
        if zoom != scale {
            self.zoom(Some(zoom), [event.x, event.y], tx);
        }
    }

    fn zoom(&mut self, zoom: Option<f32>, at: [f32; 2], tx: &mut Tx) {
        let Some(document) = &self.document else {
            return;
        };
        self.viewer.set_zoom(document, zoom, at);
        let [x, y] = self.viewer.offset;
        // The pages and the scroll position must change in the same frame.
        tx.instant();
        tx.scroll_to_instant(view::scroll_key(document.id), x, y);
        self.update_pictures();
    }

    /// Goes to the page that the user entered.
    pub fn go_to_entered_page(&mut self, tx: &mut Tx) {
        let number = self.viewer.page_input.text.trim().parse::<usize>();
        if let (Some(document), Ok(number)) = (&self.document, number) {
            let page = number.clamp(1, document.pages.len()) - 1;
            let top = page_top(document, self.viewer.current_scale(document), page);
            self.viewer.target = Some(page);
            self.viewer.page = page;
            tx.scroll_to(
                view::scroll_key(document.id),
                self.viewer.offset[0],
                top - PAGE_LEAD,
            );
        }
        self.viewer.show_page_number();
        tx.blur();
    }

    /// The window reports each scroll movement and each change of size.
    pub fn scrolled(&mut self, position: ScrollPos, tx: &mut Tx) {
        let Some(document) = &self.document else {
            return;
        };
        let viewer = &mut self.viewer;
        let before = (viewer.page, viewer.offset[0], viewer.size);
        viewer.offset = position.offset;
        viewer.size = position.viewport;
        if matches!(
            position.source,
            ScrollSource::Direct | ScrollSource::Momentum
        ) {
            viewer.target = None;
        }
        let page = viewer.page_in_view(document);
        if page != viewer.page {
            viewer.set_page(page);
        }
        if before == (viewer.page, viewer.offset[0], viewer.size) {
            tx.live_only();
        }
    }

    /// Lets the scroll position select the current page again.
    pub fn forget_page_target(&mut self) {
        self.viewer.target = None;
    }

    /// The width of a page on the screen, if it is not the width that fits.
    pub(crate) fn zoomed_width(&self, page_width: f32) -> Option<f32> {
        self.viewer.zoom.map(|zoom| zoom * page_width)
    }
}
