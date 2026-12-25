//! Limits that the author or an earlier signer put on the document.

use lopdf::{Dictionary, Document, Object};

use super::PdfError;
use super::fields::{SignatureField, resolve_dict, text};

/// `target` is `None` for a new field.
pub fn check(
    document: &Document,
    fields: &[SignatureField],
    target: Option<&SignatureField>,
) -> Result<(), PdfError> {
    check_certification(document, target)?;
    for signed in fields.iter().filter(|field| field.signed) {
        check_earlier_signature(document, signed, target)?;
    }
    match target {
        Some(field) => check_seed_value(document, field),
        None => Ok(()),
    }
}

fn check_certification(
    document: &Document,
    target: Option<&SignatureField>,
) -> Result<(), PdfError> {
    let certification = document
        .catalog()?
        .get(b"Perms")
        .ok()
        .and_then(|perms| resolve_dict(document, perms))
        .and_then(|perms| perms.get(b"DocMDP").ok())
        .and_then(|signature| resolve_dict(document, signature));
    let Some(signature) = certification else {
        return Ok(());
    };
    let level = transform(document, signature, b"DocMDP")
        .and_then(|params| params.get(b"P").and_then(Object::as_i64).ok())
        .unwrap_or(2);
    if level == 1 {
        return Err(PdfError::NotPermitted(
            "the document is certified and permits no changes.".into(),
        ));
    }
    if target.is_none() {
        return Err(PdfError::NotPermitted(
            "the document is certified and does not permit a new signature field.".into(),
        ));
    }
    Ok(())
}

fn check_earlier_signature(
    document: &Document,
    signed: &SignatureField,
    target: Option<&SignatureField>,
) -> Result<(), PdfError> {
    let Some(params) = document
        .get_dictionary(signed.field_id)?
        .get(b"V")
        .ok()
        .and_then(|value| resolve_dict(document, value))
        .and_then(|signature| transform(document, signature, b"FieldMDP"))
    else {
        return Ok(());
    };
    let no_changes = params
        .get(b"P")
        .and_then(Object::as_i64)
        .is_ok_and(|level| level == 1);
    let names = field_names(document, params);
    let action = params
        .get(b"Action")
        .and_then(Object::as_name)
        .unwrap_or(b"");
    let is_listed = |field: &SignatureField| {
        names
            .iter()
            .any(|name| field.name == *name || field.name.starts_with(&format!("{name}.")))
    };
    let locked = match (action, target) {
        (b"All", _) => true,
        (b"Include", Some(field)) => is_listed(field),
        (b"Exclude", Some(field)) => !is_listed(field),
        _ => false,
    };
    if no_changes || locked {
        return Err(PdfError::NotPermitted(format!(
            "the signature in \"{}\" locked it.",
            signed.name
        )));
    }
    Ok(())
}

/// A seed value can make conditions mandatory. The app does not support these, so it
/// stops and does not make a signature that breaks a condition.
fn check_seed_value(document: &Document, field: &SignatureField) -> Result<(), PdfError> {
    let mandatory = document
        .get_dictionary(field.field_id)?
        .get(b"SV")
        .ok()
        .and_then(|seed| resolve_dict(document, seed))
        .and_then(|seed| seed.get(b"Ff").and_then(Object::as_i64).ok())
        .unwrap_or(0);
    if mandatory != 0 {
        return Err(PdfError::Unsupported(
            "it has mandatory signing conditions.".into(),
        ));
    }
    Ok(())
}

fn field_names(document: &Document, params: &Dictionary) -> Vec<String> {
    params
        .get(b"Fields")
        .and_then(|names| document.dereference(names))
        .and_then(|(_, names)| names.as_array())
        .map(|names| {
            names
                .iter()
                .filter_map(|name| text(document, name))
                .collect()
        })
        .unwrap_or_default()
}

fn transform<'a>(
    document: &'a Document,
    signature: &'a Dictionary,
    method: &[u8],
) -> Option<&'a Dictionary> {
    let (_, references) = document
        .dereference(signature.get(b"Reference").ok()?)
        .ok()?;
    references
        .as_array()
        .ok()?
        .iter()
        .filter_map(|reference| resolve_dict(document, reference))
        .find(|reference| {
            reference
                .get(b"TransformMethod")
                .and_then(Object::as_name)
                .is_ok_and(|name| name == method)
        })
        .and_then(|reference| reference.get(b"TransformParams").ok())
        .and_then(|params| resolve_dict(document, params))
}
