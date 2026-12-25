//! The code that runs in the worker process. Only this module loads a vendor driver.

use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::path::Path;

use cryptoki::context::{CInitializeArgs, CInitializeFlags, Pkcs11};
use cryptoki::error::{Error, RvError};
use cryptoki::mechanism::Mechanism;
use cryptoki::object::{Attribute, AttributeType, KeyType, ObjectClass, ObjectHandle};
use cryptoki::session::{Session, UserType};
use cryptoki::slot::{Slot, TokenInfo};
use cryptoki::types::AuthPin;
use der::Encode;
use der::asn1::UintRef;
use zeroize::Zeroizing;

use super::types::{PinState, Request, Response, SignRequest, Token, TokenCertificate, TokenError};

/// DER prefix of a `DigestInfo` that contains a SHA-256 digest (RFC 8017, 9.2).
const SHA256_DIGEST_INFO: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// Reads one request from stdin, does it, writes one answer line to stdout and stops the process.
/// `app` is the number of the process that waits for the answer.
pub fn run(driver: &Path, app: u32) -> anyhow::Result<()> {
    #[cfg(unix)]
    stop_with(app);
    #[cfg(not(unix))]
    let _ = app;
    let mut input = Zeroizing::new(Vec::new());
    std::io::stdin().read_to_end(&mut input)?;
    let request: Request = serde_json::from_slice(&input)?;
    let response = handle(driver, &request).unwrap_or_else(Response::Error);
    let mut stdout = std::io::stdout().lock();
    write!(stdout, "\n{}\n", serde_json::to_string(&response)?)?;
    stdout.flush()?;
    stop()
}

/// Stops without the exit code of the driver. Some vendor drivers never complete it, for example
/// `libcastle_v2.1.0.0.dylib` without a token.
fn stop() -> ! {
    #[cfg(unix)]
    // SAFETY: `_exit` has no conditions. The answer is already written.
    unsafe {
        libc::_exit(0)
    }
    #[cfg(not(unix))]
    std::process::exit(0)
}

/// The app stops a driver that hangs, but it cannot do that after the user closes the app.
#[cfg(unix)]
fn stop_with(app: u32) {
    use std::os::unix::process::parent_id;
    std::thread::spawn(move || {
        // The app sends its own number, because it can close before this line.
        while parent_id() == app {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        stop()
    });
}

fn handle(driver: &Path, request: &Request) -> Result<Response, TokenError> {
    // A drop unloads the driver, which can hang before the answer is sent. See `stop`.
    let context = ManuallyDrop::new(Pkcs11::new(driver).map_err(token_error)?);
    context
        .initialize(CInitializeArgs::new(CInitializeFlags::OS_LOCKING_OK))
        .map_err(token_error)?;
    match request {
        Request::List => list(&context).map(Response::Tokens),
        Request::Sign(request) => sign(&context, request).map(Response::Signature),
    }
}

fn list(context: &Pkcs11) -> Result<Vec<Token>, TokenError> {
    let mut tokens = Vec::new();
    for (slot, info) in connected_tokens(context)? {
        let session = context.open_ro_session(slot).map_err(token_error)?;
        tokens.push(Token {
            driver: Default::default(),
            label: info.label().to_owned(),
            manufacturer: info.manufacturer_id().to_owned(),
            serial: info.serial_number().to_owned(),
            pin_state: pin_state(&info),
            certificates: certificates(&session)?,
        });
    }
    Ok(tokens)
}

fn connected_tokens(context: &Pkcs11) -> Result<Vec<(Slot, TokenInfo)>, TokenError> {
    let mut tokens = Vec::new();
    for slot in context.get_slots_with_token().map_err(token_error)? {
        match context.get_token_info(slot) {
            Ok(info) if info.token_initialized() => tokens.push((slot, info)),
            Ok(_) => {}
            // The user removed the token between the two calls.
            Err(Error::Pkcs11(RvError::TokenNotPresent | RvError::DeviceRemoved, _)) => {}
            Err(error) => return Err(token_error(error)),
        }
    }
    Ok(tokens)
}

fn pin_state(info: &TokenInfo) -> PinState {
    if info.user_pin_locked() {
        PinState::Locked
    } else if info.user_pin_final_try() {
        PinState::FinalTry
    } else if info.user_pin_count_low() {
        PinState::Low
    } else {
        PinState::Ok
    }
}

fn certificates(session: &Session) -> Result<Vec<TokenCertificate>, TokenError> {
    let mut certificates = Vec::new();
    for object in session
        .find_objects(&[Attribute::Class(ObjectClass::CERTIFICATE)])
        .map_err(token_error)?
    {
        let mut key_id = Vec::new();
        let mut der = Vec::new();
        for attribute in session
            .get_attributes(object, &[AttributeType::Id, AttributeType::Value])
            .map_err(token_error)?
        {
            match attribute {
                Attribute::Id(value) => key_id = value,
                Attribute::Value(value) => der = value,
                _ => {}
            }
        }
        if !der.is_empty() {
            certificates.push(TokenCertificate { key_id, der });
        }
    }
    Ok(certificates)
}

fn sign(context: &Pkcs11, request: &SignRequest) -> Result<Vec<u8>, TokenError> {
    let (slot, info) = connected_tokens(context)?
        .into_iter()
        .find(|(_, info)| info.serial_number() == request.serial)
        .ok_or(TokenError::NotConnected)?;
    match pin_state(&info) {
        PinState::Locked => return Err(TokenError::PinLocked),
        PinState::FinalTry if !request.allow_final_try => return Err(TokenError::FinalTry),
        _ => {}
    }

    let session = context.open_ro_session(slot).map_err(token_error)?;
    let pin = AuthPin::new(request.pin.as_str().into());
    session
        .login(UserType::User, Some(&pin))
        .map_err(token_error)?;
    let result = sign_with_key(&session, request);
    let _ = session.logout();
    result
}

fn sign_with_key(session: &Session, request: &SignRequest) -> Result<Vec<u8>, TokenError> {
    let key = *session
        .find_objects(&[
            Attribute::Class(ObjectClass::PRIVATE_KEY),
            Attribute::Id(request.key_id.clone()),
        ])
        .map_err(token_error)?
        .first()
        .ok_or(TokenError::KeyNotFound)?;
    match key_type(session, key)? {
        KeyType::RSA => {
            let data = [&SHA256_DIGEST_INFO[..], &request.digest].concat();
            session
                .sign(&Mechanism::RsaPkcs, key, &data)
                .map_err(token_error)
        }
        KeyType::EC => {
            let raw = session
                .sign(&Mechanism::Ecdsa, key, &request.digest)
                .map_err(token_error)?;
            ecdsa_to_der(&raw)
        }
        _ => Err(TokenError::UnsupportedKey),
    }
}

fn key_type(session: &Session, key: ObjectHandle) -> Result<KeyType, TokenError> {
    session
        .get_attributes(key, &[AttributeType::KeyType])
        .map_err(token_error)?
        .into_iter()
        .find_map(|attribute| match attribute {
            Attribute::KeyType(key_type) => Some(key_type),
            _ => None,
        })
        .ok_or(TokenError::UnsupportedKey)
}

/// PKCS#11 returns `r || s`. CMS needs the DER form `SEQUENCE { r, s }`.
fn ecdsa_to_der(raw: &[u8]) -> Result<Vec<u8>, TokenError> {
    let bad = |_| TokenError::Driver("the token returned a damaged signature".into());
    let (r, s) = raw.split_at(raw.len() / 2);
    vec![UintRef::new(r).map_err(bad)?, UintRef::new(s).map_err(bad)?]
        .to_der()
        .map_err(bad)
}

fn token_error(error: Error) -> TokenError {
    match error {
        Error::Pkcs11(RvError::PinIncorrect | RvError::PinInvalid | RvError::PinLenRange, _) => {
            TokenError::WrongPin
        }
        Error::Pkcs11(RvError::PinLocked, _) => TokenError::PinLocked,
        Error::Pkcs11(RvError::TokenNotPresent | RvError::DeviceRemoved, _) => {
            TokenError::NotConnected
        }
        other => TokenError::Driver(other.to_string()),
    }
}
