//! PDF signature fields: find them, check permissions, and sign them.

mod appearance;
mod dss;
pub mod fields;
mod permissions;
mod safe_object;
pub mod sign;

#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("This file is not a PDF that the app can read: {0}")]
    Unreadable(String),
    #[error("This PDF is encrypted. The app cannot sign encrypted files.")]
    Encrypted,
    #[error("The PDF has no signature field with the name \"{0}\".")]
    FieldNotFound(String),
    #[error("The field \"{0}\" already has a signature.")]
    AlreadySigned(String),
    #[error("The PDF has no page {0}.")]
    PageNotFound(u32),
    #[error("The signature box is too small or is not valid.")]
    BadRectangle,
    #[error("The author of this PDF does not permit this signature: {0}")]
    NotPermitted(String),
    #[error("The app cannot sign this field: {0}")]
    Unsupported(String),
    #[error("The app could not make the signature: {0}")]
    Signing(String),
    #[error("The signature check failed, so the app did not save the file: {0}")]
    CheckFailed(String),
}

impl From<lopdf::Error> for PdfError {
    fn from(error: lopdf::Error) -> Self {
        Self::Unreadable(error.to_string())
    }
}
