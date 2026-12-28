//! The full signature procedure: prepare the PDF, ask the token, check the result.

use chrono::Local;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::ltv::ValidationData;
use crate::pdf::PdfError;
use crate::pdf::sign::{Target, prepare};
use crate::signer::Signer;
use crate::token::client::TokenClient;
use crate::token::types::{SignRequest, TokenError};

#[derive(Debug)]
pub struct SignedPdf {
    pub content: Vec<u8>,
    pub field: String,
}

#[derive(Debug, Error)]
pub enum SignError {
    #[error(transparent)]
    Pdf(#[from] PdfError),
    #[error(transparent)]
    Token(#[from] TokenError),
}

/// Signs `pdf` in memory. A PDF problem stops the procedure before the token gets the PIN.
/// `ltv` comes from [`crate::ltv::collect`], if the user wants long-term validation.
pub fn sign_pdf(
    client: &TokenClient,
    pdf: &[u8],
    target: &Target,
    signer: &Signer,
    pin: &Zeroizing<String>,
    allow_final_try: bool,
    ltv: Option<&ValidationData>,
) -> Result<SignedPdf, SignError> {
    let prepared = prepare(pdf, target, &signer.chain, Local::now(), ltv)?;
    let signature = client.sign(
        &signer.driver,
        SignRequest {
            serial: signer.token_serial.clone(),
            key_id: signer.key_id.clone(),
            pin: pin.to_string(),
            digest: prepared.digest().to_vec(),
            allow_final_try,
        },
    )?;
    let field = prepared.field_name().to_owned();
    let content = prepared.finish(&signature)?;
    Ok(SignedPdf { content, field })
}
