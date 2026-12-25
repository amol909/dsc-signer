//! Connects tokens to people: which certificates can sign now.

use chrono::Utc;
use serde::Serialize;

use crate::certificate::Certificate;
use crate::token::types::{PinState, Token};

/// One signing certificate on a connected token.
#[derive(Debug, Clone, Serialize)]
pub struct Signer {
    #[serde(flatten)]
    pub certificate: Certificate,
    pub token_label: String,
    pub token_serial: String,
    pub pin_state: PinState,
    /// False if the certificate is expired or is not valid yet.
    pub is_valid: bool,
    #[serde(skip)]
    pub chain: Vec<Certificate>,
    #[serde(skip)]
    pub driver: std::path::PathBuf,
    #[serde(skip)]
    pub key_id: Vec<u8>,
}

pub fn signers(tokens: &[Token]) -> Vec<Signer> {
    let now = Utc::now();
    let mut signers = Vec::new();
    for token in tokens {
        // Tokens can contain objects that are not correct certificates.
        let parsed: Vec<_> = token
            .certificates
            .iter()
            .filter_map(|item| Some((item, Certificate::parse(&item.der).ok()?)))
            .collect();
        let all: Vec<_> = parsed
            .iter()
            .map(|(_, certificate)| certificate.clone())
            .collect();
        for (item, certificate) in parsed.iter().filter(|(_, c)| c.is_for_signing()) {
            signers.push(Signer {
                is_valid: certificate.is_valid_at(now),
                chain: certificate.chain(&all),
                certificate: certificate.clone(),
                token_label: token.label.clone(),
                token_serial: token.serial.clone(),
                pin_state: token.pin_state,
                driver: token.driver.clone(),
                key_id: item.key_id.clone(),
            });
        }
    }
    signers
}
