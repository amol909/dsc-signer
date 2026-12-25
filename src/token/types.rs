use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A request to the worker process. It goes through stdin, so the PIN is never
/// visible in the process list.
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    List,
    Sign(SignRequest),
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct SignRequest {
    pub serial: String,
    /// `CKA_ID` of the certificate and its private key.
    pub key_id: Vec<u8>,
    pub pin: String,
    /// SHA-256 digest to sign.
    pub digest: Vec<u8>,
    /// Permit a login when one more wrong PIN locks the token.
    pub allow_final_try: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    Tokens(Vec<Token>),
    Signature(Vec<u8>),
    Error(TokenError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Token {
    #[serde(default)]
    pub driver: PathBuf,
    pub label: String,
    pub manufacturer: String,
    pub serial: String,
    pub pin_state: PinState,
    pub certificates: Vec<TokenCertificate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinState {
    Ok,
    /// A wrong PIN was entered since the last correct login.
    Low,
    /// One more wrong PIN locks the token.
    FinalTry,
    Locked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenCertificate {
    pub key_id: Vec<u8>,
    pub der: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum TokenError {
    #[error("The PIN is not correct. Too many wrong PINs lock the token.")]
    WrongPin,
    #[error("The token is locked. Use the token software from your provider to unlock it.")]
    PinLocked,
    #[error("One more wrong PIN locks this token. Confirm that you want to try.")]
    FinalTry,
    #[error("The token is not connected.")]
    NotConnected,
    #[error("The token has no private key for this certificate.")]
    KeyNotFound,
    #[error("The token uses a key type that this app does not support.")]
    UnsupportedKey,
    #[error("The token driver did not answer in time.")]
    Timeout,
    #[error("The token driver failed: {0}")]
    Driver(String),
}
