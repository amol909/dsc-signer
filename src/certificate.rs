use chrono::{DateTime, Utc};
use der::asn1::ObjectIdentifier;
use der::{Decode, Encode};
use serde::Serialize;
use x509_cert::ext::pkix::{BasicConstraints, KeyUsage, KeyUsages};
use x509_cert::name::Name;

const COMMON_NAME: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.3");
const RSA_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const EC_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");
const P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyKind {
    Rsa,
    EcP256,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct Certificate {
    pub name: String,
    pub issuer: String,
    pub valid_from: DateTime<Utc>,
    pub valid_until: DateTime<Utc>,
    pub key_kind: KeyKind,
    #[serde(skip)]
    pub der: Vec<u8>,
    #[serde(skip)]
    is_ca: bool,
    #[serde(skip)]
    permits_signing: bool,
    #[serde(skip)]
    subject_der: Vec<u8>,
    #[serde(skip)]
    issuer_der: Vec<u8>,
}

impl Certificate {
    pub fn parse(der: &[u8]) -> Result<Self, der::Error> {
        let certificate = x509_cert::Certificate::from_der(der)?.tbs_certificate;
        let is_ca = certificate
            .get::<BasicConstraints>()?
            .is_some_and(|(_, constraints)| constraints.ca);
        // Without this extension, a certificate has no usage limit.
        let permits_signing = certificate.get::<KeyUsage>()?.is_none_or(|(_, usage)| {
            usage.0.contains(KeyUsages::DigitalSignature)
                || usage.0.contains(KeyUsages::NonRepudiation)
        });
        let key = &certificate.subject_public_key_info.algorithm;
        let key_kind = if key.oid == RSA_KEY {
            KeyKind::Rsa
        } else if key.oid == EC_KEY
            && key
                .parameters
                .as_ref()
                .is_some_and(|curve| curve.decode_as::<ObjectIdentifier>().ok() == Some(P256))
        {
            KeyKind::EcP256
        } else {
            KeyKind::Other
        };
        Ok(Self {
            name: common_name(&certificate.subject),
            issuer: common_name(&certificate.issuer),
            valid_from: certificate.validity.not_before.to_system_time().into(),
            valid_until: certificate.validity.not_after.to_system_time().into(),
            key_kind,
            der: der.to_vec(),
            is_ca,
            permits_signing,
            subject_der: certificate.subject.to_der()?,
            issuer_der: certificate.issuer.to_der()?,
        })
    }

    /// False for CA certificates and for encryption certificates.
    pub fn is_for_signing(&self) -> bool {
        !self.is_ca && self.permits_signing
    }

    /// True for a root certificate.
    pub fn is_self_issued(&self) -> bool {
        self.subject_der == self.issuer_der
    }

    /// Compares only the names. The signature of `other` can still be from a different key.
    pub fn is_issuer_of(&self, other: &Certificate) -> bool {
        self.subject_der == other.issuer_der
    }

    pub fn is_valid_at(&self, time: DateTime<Utc>) -> bool {
        self.valid_from <= time && time <= self.valid_until
    }

    /// Starts with this certificate and adds each issuer that `others` contains.
    pub fn chain(&self, others: &[Certificate]) -> Vec<Certificate> {
        let mut chain = vec![self.clone()];
        while let Some(issuer) = others.iter().find(|candidate| {
            candidate.is_issuer_of(&chain[chain.len() - 1])
                && chain.iter().all(|known| known.der != candidate.der)
        }) {
            chain.push(issuer.clone());
        }
        chain
    }
}

fn common_name(name: &Name) -> String {
    name.0
        .iter()
        .flat_map(|part| part.0.iter())
        .find(|attribute| attribute.oid == COMMON_NAME)
        .map(|attribute| String::from_utf8_lossy(attribute.value.value()).into_owned())
        .unwrap_or_else(|| name.to_string())
}
