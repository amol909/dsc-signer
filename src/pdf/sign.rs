//! Signs a field in two steps, so the PDF code never sees the PIN:
//! [`prepare`] gives a digest, the token signs it, and [`Prepared::finish`] adds the
//! signature and checks the result.

use chrono::{DateTime, Local};
use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use sha2::{Digest, Sha256};
use underskrift::cms::builder::{CmsPreSignData, PdfCmsBuilder};
use underskrift::core::byte_range::ByteRange;
use underskrift::core::incremental::IncrementalWriter;
use underskrift::core::parser::extract_metadata;
use underskrift::core::sig_dict::{SigSubFilter, build_sig_dict};
use underskrift::error::CryptoError;
use underskrift::verify::cms_verify::verify_cms;
use underskrift::{CryptoSigner, DigestAlgorithm, SignatureAlgorithm};

use super::fields::{SignatureField, load, page_rotation, resolve_dict, signature_fields};
use super::safe_object::make_safe;
use super::{PdfError, appearance, dss, permissions};
use crate::certificate::{Certificate, KeyKind};
use crate::ltv::ValidationData;

/// `SignaturesExist` and `AppendOnly` (ISO 32000-1, table 219).
const SIG_FLAGS: i64 = 3;
/// `Print` and `Locked` annotation flags for a new field.
const NEW_WIDGET_FLAGS: i64 = 4 | 128;
const MIN_BOX_SIZE: f32 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// The full name of an existing empty field.
    Field(String),
    /// A new field on a page. The first page is 1. The box is in PDF points.
    NewBox { page: u32, rect: [f32; 4] },
}

pub struct Prepared {
    pdf: Vec<u8>,
    byte_range: ByteRange,
    field_name: String,
    signer: ExternalSigner,
    pre_sign: CmsPreSignData,
}

/// `chain` starts with the certificate of the signer. `ltv` has the complete chain, if the
/// signature must stay valid for a long time.
pub fn prepare(
    pdf: &[u8],
    target: &Target,
    chain: &[Certificate],
    time: DateTime<Local>,
    ltv: Option<&ValidationData>,
) -> Result<Prepared, PdfError> {
    let chain = ltv.map_or(chain, |data| &data.chain);
    let document = load(pdf)?;
    let signer = ExternalSigner::new(chain)?;
    let mut update = Update::new(&document)?;
    let placed = update.place_field(target)?;

    let signature_id = update.new_id();
    let contents_size = PdfCmsBuilder::new(&signer).estimate_size();
    let mut signature = build_sig_dict(SigSubFilter::EtsiCadesDetached, contents_size);
    signature.set("M", Object::string_literal(pdf_date(time)));
    if let Some(reference) = lock_reference(&document, &placed.field)? {
        signature.set("Reference", reference);
    }

    let lines = [
        "Digitally signed by".to_owned(),
        chain[0].name.clone(),
        time.format("%Y-%m-%d %H:%M %:z").to_string(),
    ];
    let rotation = placed.page.map_or(0, |page| page_rotation(&document, page));
    let stamp = appearance::stamp(placed.rect, rotation, &lines);
    update.fill_field(&placed, signature_id, stamp)?;
    update.set_form_flags()?;
    if let Some(data) = ltv {
        dss::add(&mut update, data)?;
    }

    let meta = extract_metadata(&document).map_err(signing_error)?;
    let mut writer = IncrementalWriter::new(
        pdf.to_vec(),
        meta.trailer_size,
        meta.xref_offset,
        meta.root_id,
        contents_size * 2,
    );
    writer.set_trailer_meta(meta.id.as_ref().map(make_safe), None, meta.uses_xref_stream);
    writer.set_sig_dict_id(signature_id);
    writer.add_object(signature_id, make_safe(&Object::Dictionary(signature)));
    for (id, object) in &update.changed {
        writer.add_object(*id, make_safe(object));
    }
    let (pdf, byte_range) = writer.write().map_err(signing_error)?;

    let digest = signed_bytes_digest(&pdf, &byte_range);
    let pre_sign = PdfCmsBuilder::new(&signer)
        .pre_sign(&digest)
        .map_err(signing_error)?;
    Ok(Prepared {
        pdf,
        byte_range,
        field_name: placed.name,
        signer,
        pre_sign,
    })
}

impl Prepared {
    /// The SHA-256 digest that the token must sign.
    pub fn digest(&self) -> &[u8] {
        &self.pre_sign.attrs_hash
    }

    pub fn field_name(&self) -> &str {
        &self.field_name
    }

    /// Adds the signature and checks the complete file. Returns the signed PDF.
    pub fn finish(mut self, signature: &[u8]) -> Result<Vec<u8>, PdfError> {
        let cms = PdfCmsBuilder::new(&self.signer)
            .complete_cms(&self.pre_sign, signature)
            .map_err(signing_error)?;
        let hex: String = cms.iter().map(|byte| format!("{byte:02x}")).collect();
        if hex.len() > self.byte_range.contents_length {
            return Err(PdfError::Signing("the signature is too large".into()));
        }
        let start = self.byte_range.contents_offset;
        self.pdf[start..start + hex.len()].copy_from_slice(hex.as_bytes());
        self.check(&cms)?;
        Ok(self.pdf)
    }

    /// Reads the finished file again and checks the new signature. This check does not
    /// decide if a CA is trusted.
    fn check(&self, cms: &[u8]) -> Result<(), PdfError> {
        let failed = |reason: &str| PdfError::CheckFailed(reason.to_owned());
        let document = load(&self.pdf)?;
        let field = signature_fields(&document)?
            .into_iter()
            .find(|field| field.name == self.field_name)
            .ok_or_else(|| failed("the field is missing"))?;
        let signature = document
            .get_dictionary(field.field_id)?
            .get(b"V")
            .ok()
            .and_then(|value| resolve_dict(&document, value))
            .ok_or_else(|| failed("the signature is missing"))?;

        let contents = signature.get(b"Contents")?.as_str()?;
        let range: Vec<_> = signature
            .get(b"ByteRange")?
            .as_array()?
            .iter()
            .filter_map(|number| usize::try_from(number.as_i64().ok()?).ok())
            .collect();
        if !contents.starts_with(cms) || range != self.byte_range.compute(self.pdf.len()) {
            return Err(failed("the signature data is not correct"));
        }

        let digest = signed_bytes_digest(&self.pdf, &self.byte_range);
        let result = verify_cms(cms, &digest).map_err(|error| failed(&error.to_string()))?;
        if result.signature_valid && result.digest_matches {
            Ok(())
        } else {
            Err(failed("the certificate and the signature do not agree"))
        }
    }
}

struct PlacedField {
    name: String,
    field: Dictionary,
    field_id: ObjectId,
    widget_id: ObjectId,
    page: Option<u32>,
    rect: [f32; 4],
}

/// Collects the objects that the incremental update changes or adds.
pub(super) struct Update<'a> {
    pub(super) document: &'a Document,
    changed: Vec<(ObjectId, Object)>,
    next_number: u32,
}

impl<'a> Update<'a> {
    fn new(document: &'a Document) -> Result<Self, PdfError> {
        let meta = extract_metadata(document).map_err(signing_error)?;
        Ok(Self {
            document,
            changed: Vec::new(),
            next_number: meta.trailer_size.max(meta.max_id + 1),
        })
    }

    pub(super) fn new_id(&mut self) -> ObjectId {
        let id = (self.next_number, 0);
        self.next_number += 1;
        id
    }

    /// The current version of a dictionary, with the changes of this update.
    pub(super) fn dictionary(&self, id: ObjectId) -> Result<Dictionary, PdfError> {
        match self.changed.iter().find(|(changed, _)| *changed == id) {
            Some((_, object)) => Ok(object.as_dict()?.clone()),
            None => Ok(self.document.get_dictionary(id)?.clone()),
        }
    }

    pub(super) fn set(&mut self, id: ObjectId, object: impl Into<Object>) {
        let object = object.into();
        match self.changed.iter_mut().find(|(changed, _)| *changed == id) {
            Some((_, current)) => *current = object,
            None => self.changed.push((id, object)),
        }
    }

    fn place_field(&mut self, target: &Target) -> Result<PlacedField, PdfError> {
        let fields = signature_fields(self.document)?;
        match target {
            Target::Field(name) => {
                let field = fields
                    .iter()
                    .find(|field| field.name == *name)
                    .ok_or_else(|| PdfError::FieldNotFound(name.clone()))?;
                if field.signed {
                    return Err(PdfError::AlreadySigned(name.clone()));
                }
                permissions::check(self.document, &fields, Some(field))?;
                Ok(PlacedField {
                    name: name.clone(),
                    field: self.dictionary(field.field_id)?,
                    field_id: field.field_id,
                    widget_id: field.widget_id,
                    page: field.page,
                    rect: field.rect,
                })
            }
            Target::NewBox { page, rect } => {
                permissions::check(self.document, &fields, None)?;
                self.add_field(*page, *rect, &fields)
            }
        }
    }

    fn add_field(
        &mut self,
        page: u32,
        rect: [f32; 4],
        fields: &[SignatureField],
    ) -> Result<PlacedField, PdfError> {
        let valid = rect.iter().all(|number| number.is_finite())
            && rect[2] - rect[0] >= MIN_BOX_SIZE
            && rect[3] - rect[1] >= MIN_BOX_SIZE;
        if !valid {
            return Err(PdfError::BadRectangle);
        }
        let page_id = *self
            .document
            .get_pages()
            .get(&page)
            .ok_or(PdfError::PageNotFound(page))?;
        let name = (1..)
            .map(|number| format!("Signature{number}"))
            .find(|name| fields.iter().all(|field| field.name != *name))
            .expect("the range has no end");

        let field_id = self.new_id();
        let field = dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "FT" => "Sig",
            "T" => Object::string_literal(name.as_str()),
            "F" => NEW_WIDGET_FLAGS,
            "P" => page_id,
            "Rect" => rect.map(Object::Real).to_vec(),
        };
        self.set(field_id, field.clone());
        self.push_reference(page_id, b"Annots", field_id)?;

        let catalog_id = self.catalog_id()?;
        let mut catalog = self.dictionary(catalog_id)?;
        let form_id = match catalog.get(b"AcroForm") {
            Ok(Object::Reference(id)) => *id,
            other => {
                // Move an inline form to its own object, or make a new form.
                let form = other
                    .and_then(Object::as_dict)
                    .cloned()
                    .unwrap_or_else(|_| dictionary! { "Fields" => Vec::<Object>::new() });
                let id = self.new_id();
                self.set(id, form);
                catalog.set("AcroForm", id);
                self.set(catalog_id, catalog);
                id
            }
        };
        self.push_reference(form_id, b"Fields", field_id)?;
        Ok(PlacedField {
            name,
            field,
            field_id,
            widget_id: field_id,
            page: Some(page),
            rect,
        })
    }

    /// Adds a reference to an array that is inline or in its own object.
    fn push_reference(
        &mut self,
        owner_id: ObjectId,
        key: &[u8],
        item: ObjectId,
    ) -> Result<(), PdfError> {
        let mut owner = self.dictionary(owner_id)?;
        match owner.get(key) {
            Ok(Object::Reference(array_id)) => {
                let array_id = *array_id;
                let mut items = self.document.get_object(array_id)?.as_array()?.clone();
                items.push(item.into());
                self.set(array_id, items);
            }
            current => {
                let mut items = match current {
                    Ok(value) => value.as_array()?.clone(),
                    Err(_) => Vec::new(),
                };
                items.push(item.into());
                owner.set(key, items);
                self.set(owner_id, owner);
            }
        }
        Ok(())
    }

    fn fill_field(
        &mut self,
        placed: &PlacedField,
        signature_id: ObjectId,
        stamp: Object,
    ) -> Result<(), PdfError> {
        let mut field = self.dictionary(placed.field_id)?;
        field.set("V", signature_id);
        self.set(placed.field_id, field);

        // A field with no area is an invisible signature and has no stamp.
        let rect = placed.rect;
        if rect[2] - rect[0] > 0.0 && rect[3] - rect[1] > 0.0 {
            let stamp_id = self.new_id();
            self.set(stamp_id, stamp);
            let mut widget = self.dictionary(placed.widget_id)?;
            widget.set("AP", dictionary! { "N" => stamp_id });
            self.set(placed.widget_id, widget);
        }
        Ok(())
    }

    fn set_form_flags(&mut self) -> Result<(), PdfError> {
        let catalog_id = self.catalog_id()?;
        let mut catalog = self.dictionary(catalog_id)?;
        match catalog.get(b"AcroForm")? {
            Object::Reference(form_id) => {
                let form_id = *form_id;
                let mut form = self.dictionary(form_id)?;
                form.set("SigFlags", SIG_FLAGS);
                self.set(form_id, form);
            }
            form => {
                let mut form = form.as_dict()?.clone();
                form.set("SigFlags", SIG_FLAGS);
                catalog.set("AcroForm", form);
                self.set(catalog_id, catalog);
            }
        }
        Ok(())
    }

    pub(super) fn catalog_id(&self) -> Result<ObjectId, PdfError> {
        Ok(self.document.trailer.get(b"Root")?.as_reference()?)
    }
}

/// If the field has a `/Lock`, the signature must repeat it as a `FieldMDP` transform.
fn lock_reference(document: &Document, field: &Dictionary) -> Result<Option<Object>, PdfError> {
    let Some(lock) = field
        .get(b"Lock")
        .ok()
        .and_then(|lock| resolve_dict(document, lock))
    else {
        return Ok(None);
    };
    let mut params = dictionary! { "Type" => "TransformParams", "V" => "1.2" };
    for key in [&b"Action"[..], b"Fields", b"P"] {
        if let Ok(value) = lock.get(key) {
            params.set(key, document.dereference(value)?.1.clone());
        }
    }
    let reference = dictionary! {
        "Type" => "SigRef",
        "TransformMethod" => "FieldMDP",
        "TransformParams" => params,
        "Data" => document.trailer.get(b"Root")?.clone(),
    };
    Ok(Some(Object::Array(vec![reference.into()])))
}

fn signed_bytes_digest(pdf: &[u8], byte_range: &ByteRange) -> Vec<u8> {
    let [start1, length1, start2, length2] = byte_range.compute(pdf.len());
    Sha256::new()
        .chain_update(&pdf[start1..start1 + length1])
        .chain_update(&pdf[start2..start2 + length2])
        .finalize()
        .to_vec()
}

fn pdf_date(time: DateTime<Local>) -> String {
    let offset = time.format("%:z").to_string().replace(':', "'");
    format!("D:{}{offset}'", time.format("%Y%m%d%H%M%S"))
}

fn signing_error(error: impl std::fmt::Display) -> PdfError {
    PdfError::Signing(error.to_string())
}

/// Gives the CMS builder the certificates. The token makes the signature later.
struct ExternalSigner {
    chain: Vec<Vec<u8>>,
    algorithm: SignatureAlgorithm,
}

impl ExternalSigner {
    fn new(chain: &[Certificate]) -> Result<Self, PdfError> {
        let algorithm = match chain.first().map(|certificate| certificate.key_kind) {
            Some(KeyKind::Rsa) => SignatureAlgorithm::RsaPkcs1v15,
            Some(KeyKind::EcP256) => SignatureAlgorithm::EcdsaP256,
            _ => {
                return Err(PdfError::Unsupported(
                    "the key type is not supported.".into(),
                ));
            }
        };
        Ok(Self {
            chain: chain
                .iter()
                .map(|certificate| certificate.der.clone())
                .collect(),
            algorithm,
        })
    }
}

impl CryptoSigner for ExternalSigner {
    fn sign_hash(&self, _hash: &[u8]) -> Result<Vec<u8>, CryptoError> {
        Err(CryptoError::SigningFailed(
            "the token makes the signature".into(),
        ))
    }

    fn certificate_der(&self) -> &[u8] {
        &self.chain[0]
    }

    fn certificate_chain_der(&self) -> Vec<&[u8]> {
        self.chain.iter().map(Vec::as_slice).collect()
    }

    fn digest_algorithm(&self) -> DigestAlgorithm {
        DigestAlgorithm::Sha256
    }

    fn signature_algorithm(&self) -> SignatureAlgorithm {
        self.algorithm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_from_a_different_key_is_refused() {
        let root = env!("CARGO_MANIFEST_DIR");
        let pdf = std::fs::read(format!("{root}/tests/fixtures/two-fields.pdf")).unwrap();
        let pem = std::fs::read(format!("{root}/.dev/test-tokens/pki/asha.pem"))
            .expect("run scripts/setup-test-tokens.sh first");
        let (_, der) = der::pem::decode_vec(&pem).unwrap();
        let chain = [Certificate::parse(&der).unwrap()];
        let target = Target::Field("Buyer".into());
        let prepared = prepare(&pdf, &target, &chain, Local::now(), None).unwrap();
        let result = prepared.finish(&[0x55; 256]);
        assert!(matches!(result, Err(PdfError::CheckFailed(_))));
    }
}
