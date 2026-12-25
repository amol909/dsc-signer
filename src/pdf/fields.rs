use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};
use serde::Serialize;

use super::PdfError;

#[derive(Debug, Clone, Serialize)]
pub struct SignatureField {
    pub name: String,
    /// First page is 1. `None` if the field is not on a page.
    pub page: Option<u32>,
    /// Left, bottom, right, top in PDF points.
    pub rect: [f32; 4],
    pub signed: bool,
    #[serde(skip)]
    pub(super) field_id: ObjectId,
    /// The visible part of the field. Usually this is the same object as the field.
    #[serde(skip)]
    pub(super) widget_id: ObjectId,
}

pub fn load(pdf: &[u8]) -> Result<Document, PdfError> {
    let document = Document::load_mem(pdf)?;
    // `lopdf` decrypts a file that has an empty password and removes `/Encrypt`. An
    // update without encryption would damage such a file.
    if document.is_encrypted() || document.encryption_state.is_some() {
        return Err(PdfError::Encrypted);
    }
    Ok(document)
}

/// Finds all signature fields, in the order of the form.
pub fn signature_fields(document: &Document) -> Result<Vec<SignatureField>, PdfError> {
    let mut walk = Walk {
        document,
        pages: pages_by_annotation(document),
        seen: HashSet::new(),
        found: Vec::new(),
    };
    if let Some(form) = document
        .catalog()?
        .get(b"AcroForm")
        .ok()
        .and_then(|form| resolve_dict(document, form))
    {
        for id in references(document, form, b"Fields") {
            walk.visit(id, "", false);
        }
    }
    Ok(walk.found)
}

struct Walk<'a> {
    document: &'a Document,
    pages: HashMap<ObjectId, u32>,
    seen: HashSet<ObjectId>,
    found: Vec<SignatureField>,
}

impl Walk<'_> {
    fn visit(&mut self, id: ObjectId, parent_name: &str, parent_is_signature: bool) {
        // A damaged file can contain a loop.
        if !self.seen.insert(id) {
            return;
        }
        let Ok(field) = self.document.get_dictionary(id) else {
            return;
        };
        let name = match field.get(b"T").ok().and_then(|t| text(self.document, t)) {
            Some(part) if parent_name.is_empty() => part,
            Some(part) => format!("{parent_name}.{part}"),
            None => parent_name.to_owned(),
        };
        let is_signature = match field.get(b"FT").and_then(Object::as_name) {
            Ok(field_type) => field_type == b"Sig",
            Err(_) => parent_is_signature,
        };

        let kids = references(self.document, field, b"Kids");
        let (child_fields, widgets): (Vec<_>, Vec<_>) = kids.into_iter().partition(|kid| {
            self.document
                .get_dictionary(*kid)
                .is_ok_and(|kid| kid.has(b"T"))
        });
        if !child_fields.is_empty() {
            for child in child_fields {
                self.visit(child, &name, is_signature);
            }
            return;
        }
        if !is_signature {
            return;
        }

        let widget_id = widgets.first().copied().unwrap_or(id);
        let rect = self
            .document
            .get_dictionary(widget_id)
            .ok()
            .and_then(|widget| rectangle(self.document, widget))
            .unwrap_or_default();
        self.found.push(SignatureField {
            name,
            page: self.pages.get(&widget_id).copied(),
            rect,
            signed: field
                .get(b"V")
                .is_ok_and(|value| resolve_dict(self.document, value).is_some()),
            field_id: id,
            widget_id,
        });
    }
}

fn pages_by_annotation(document: &Document) -> HashMap<ObjectId, u32> {
    let mut pages = HashMap::new();
    for (number, page_id) in document.get_pages() {
        if let Ok(page) = document.get_dictionary(page_id) {
            for annotation in references(document, page, b"Annots") {
                pages.insert(annotation, number);
            }
        }
    }
    pages
}

pub(super) fn resolve_dict<'a>(
    document: &'a Document,
    object: &'a Object,
) -> Option<&'a Dictionary> {
    document.dereference(object).ok()?.1.as_dict().ok()
}

fn references(document: &Document, dict: &Dictionary, key: &[u8]) -> Vec<ObjectId> {
    dict.get(key)
        .and_then(|value| document.dereference(value))
        .and_then(|(_, value)| value.as_array())
        .map(|items| items.iter().filter_map(|i| i.as_reference().ok()).collect())
        .unwrap_or_default()
}

/// The rotation of a page in degrees. Pages can inherit it from a parent.
pub(super) fn page_rotation(document: &Document, page: u32) -> i64 {
    let mut next = document.get_pages().get(&page).copied();
    // A damaged file can contain a loop.
    for _ in 0..64 {
        let Some(node) = next.and_then(|id| document.get_dictionary(id).ok()) else {
            break;
        };
        if let Ok((_, value)) = node.get(b"Rotate").and_then(|r| document.dereference(r)) {
            return value.as_i64().unwrap_or(0);
        }
        next = node.get(b"Parent").and_then(Object::as_reference).ok();
    }
    0
}

pub(super) fn text(document: &Document, object: &Object) -> Option<String> {
    lopdf::decode_text_string(document.dereference(object).ok()?.1).ok()
}

/// PDF permits any two opposite corners, so this function puts them in order.
fn rectangle(document: &Document, widget: &Dictionary) -> Option<[f32; 4]> {
    let (_, value) = document.dereference(widget.get(b"Rect").ok()?).ok()?;
    let mut numbers = [0.0; 4];
    let items = value.as_array().ok().filter(|items| items.len() == 4)?;
    for (number, item) in numbers.iter_mut().zip(items) {
        *number = document.dereference(item).ok()?.1.as_float().ok()?;
    }
    let [x1, y1, x2, y2] = numbers;
    Some([x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)])
}
