//! Writes the validation data to the Document Security Store (ISO 32000-2, 12.8.4.3).
//!
//! The data goes in the same update as the signature. Thus the signature protects it, and the
//! PDF needs no change after the signature.

use lopdf::{Dictionary, Object, Stream};

use super::PdfError;
use super::fields::resolve_dict;
use super::sign::Update;
use crate::ltv::ValidationData;

pub fn add(update: &mut Update, data: &ValidationData) -> Result<(), PdfError> {
    let catalog_id = update.catalog_id()?;
    let mut catalog = update.dictionary(catalog_id)?;
    // An earlier signer can have data here, and it must stay.
    let mut store = catalog
        .get(b"DSS")
        .ok()
        .and_then(|store| resolve_dict(update.document, store))
        .cloned()
        .unwrap_or_default();
    store.set("Type", "DSS");
    let certificates = data.chain.iter().map(|certificate| &certificate.der);
    add_items(update, &mut store, "Certs", certificates)?;
    add_items(update, &mut store, "OCSPs", data.ocsp_responses.iter())?;
    add_items(update, &mut store, "CRLs", data.crls.iter())?;

    let store_id = update.new_id();
    update.set(store_id, store);
    catalog.set("DSS", store_id);
    update.set(catalog_id, catalog);
    Ok(())
}

fn add_items<'a>(
    update: &mut Update,
    store: &mut Dictionary,
    key: &str,
    contents: impl Iterator<Item = &'a Vec<u8>>,
) -> Result<(), PdfError> {
    let document = update.document;
    let mut items = match store.get(key.as_bytes()) {
        Ok(items) => document.dereference(items)?.1.as_array()?.clone(),
        Err(_) => Vec::new(),
    };
    let known: Vec<Vec<u8>> = items
        .iter()
        .filter_map(|item| {
            let stream = document.dereference(item).ok()?.1.as_stream().ok()?;
            stream.get_plain_content().ok()
        })
        .collect();
    for content in contents.filter(|content| !known.contains(content)) {
        let mut stream = Stream::new(Dictionary::new(), content.clone());
        stream.compress()?;
        let id = update.new_id();
        update.set(id, stream);
        items.push(Object::Reference(id));
    }
    if !items.is_empty() {
        store.set(key, items);
    }
    Ok(())
}
