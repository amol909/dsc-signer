//! An open PDF: its fields and the pictures of its pages.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dsc_signer::pdf::fields::{self, SignatureField};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::{Affine, Point, Rect};
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use rune::{Image, ImageCache};

/// The width of a picture in pixels. It is sharp at the largest page width that fits, on a
/// high-density screen.
pub const PICTURE_WIDTH: f32 = 1800.0;
/// For a visible page that the user made larger. It needs four times the memory.
pub const LARGE_PICTURE_WIDTH: f32 = 3600.0;
const MAX_PICTURE_HEIGHT: f32 = 8000.0;

pub struct Document {
    /// Stays the same after a signature, so the window keeps its scroll position.
    pub id: u64,
    /// Changes with each new file content.
    pub revision: u64,
    pub path: PathBuf,
    pub content: Arc<Vec<u8>>,
    pub pages: Vec<Page>,
    pub fields: Vec<SignatureField>,
    pdf: Arc<Pdf>,
}

pub struct Page {
    /// Width and height in points, after rotation.
    pub size: (f32, f32),
    /// Changes PDF coordinates to page coordinates with the origin at the top left.
    to_page: Affine,
    pub picture: Option<Image>,
    /// The width of the picture that the app has, or makes now.
    pub picture_width: f32,
    pub status: PictureStatus,
    /// The first picture takes so long that the window must tell the user.
    pub is_slow: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureStatus {
    Missing,
    Busy,
    Ready,
    Failed,
}

impl Document {
    pub fn open(path: &Path) -> Result<Self, String> {
        let content = std::fs::read(path).map_err(|error| error.to_string())?;
        Self::load(path, content)
    }

    pub fn load(path: &Path, content: Vec<u8>) -> Result<Self, String> {
        let parsed = fields::load(&content).map_err(|error| error.to_string())?;
        let fields = fields::signature_fields(&parsed).map_err(|error| error.to_string())?;
        let content = Arc::new(content);
        // A damaged file must not stop the app.
        let (pdf, pages) = catch_unwind(AssertUnwindSafe(|| {
            let pdf = Pdf::new(content.clone()).ok()?;
            let pages: Vec<Page> = pdf
                .pages()
                .iter()
                .map(|page| Page {
                    size: page.render_dimensions(),
                    to_page: page.initial_transform(true).to_kurbo(),
                    picture: None,
                    picture_width: 0.0,
                    status: PictureStatus::Missing,
                    is_slow: false,
                })
                .collect();
            Some((pdf, pages))
        }))
        .ok()
        .flatten()
        .filter(|(_, pages)| !pages.is_empty())
        .ok_or("The app cannot show this PDF.")?;
        Ok(Self {
            id: 0,
            revision: 0,
            path: path.to_owned(),
            content,
            pages,
            fields,
            pdf: Arc::new(pdf),
        })
    }

    pub fn file_name(&self) -> String {
        file_name(&self.path)
    }

    /// The largest page width in points.
    pub fn width(&self) -> f32 {
        self.pages
            .iter()
            .map(|page| page.size.0)
            .fold(1.0, f32::max)
    }

    pub fn empty_fields(&self) -> impl Iterator<Item = &SignatureField> {
        self.fields.iter().filter(|field| !field.signed)
    }

    /// A job that makes the picture of one page. It can run on a different thread.
    pub fn picture_job(
        &self,
        page: usize,
        width: f32,
    ) -> impl FnOnce() -> Option<Image> + Send + 'static {
        let pdf = self.pdf.clone();
        move || catch_unwind(AssertUnwindSafe(|| draw(&pdf, page, width))).ok()?
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Page {
    /// Changes a PDF rectangle to `[left, top, width, height]` on the page.
    pub fn from_pdf(&self, [left, bottom, right, top]: [f32; 4]) -> [f32; 4] {
        let rect = self
            .to_page
            .transform_rect_bbox(rect(left, bottom, right, top));
        [
            rect.x0 as f32,
            rect.y0 as f32,
            rect.width() as f32,
            rect.height() as f32,
        ]
    }

    /// Changes two page points to a PDF rectangle `[left, bottom, right, top]`.
    pub fn to_pdf(&self, [x0, y0, x1, y1]: [f32; 4]) -> [f32; 4] {
        let rect = self
            .to_page
            .inverse()
            .transform_rect_bbox(rect(x0, y0, x1, y1));
        [
            rect.x0 as f32,
            rect.y0 as f32,
            rect.x1 as f32,
            rect.y1 as f32,
        ]
    }
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect::from_points(
        Point::new(x0.into(), y0.into()),
        Point::new(x1.into(), y1.into()),
    )
}

fn draw(pdf: &Pdf, page: usize, picture_width: f32) -> Option<Image> {
    let page = pdf.pages().get(page)?;
    let (width, height) = page.render_dimensions();
    let scale = (picture_width / width).min(MAX_PICTURE_HEIGHT / height);
    let picture = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    );
    // The page is opaque, so premultiplied and normal colors are the same.
    let picture = ImageCache::new(Arc::new(|| {})).rgba(
        picture.width().into(),
        picture.height().into(),
        picture.data_as_u8_slice(),
    );
    picture.wait().ok()?;
    // Copies the picture to the graphics processor on a worker thread. `Pixels::from_rgba` does
    // it on the window thread, which stops a scroll for approximately 20 ms at each new page.
    picture.warm();
    Some(picture)
}
