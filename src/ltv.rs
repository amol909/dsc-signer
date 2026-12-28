//! Long-term validation (LTV): collects the proof that a certificate is good now, so a PDF
//! reader can check the signature later without the servers of the CA.
//!
//! The proof has all certificates up to the root, and for each certificate except the root
//! a signed answer from its issuer (OCSP) or a list of revoked certificates (CRL).

use std::io::Read;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use der::{Decode, DecodePem};
use reqwest::blocking::{Client, RequestBuilder};
use thiserror::Error;
use underskrift::crypto::verify::verify_certificate_signature;
use underskrift::ltv::{
    AiaAccessMethod, CrlClient, ValidationStatus, build_ocsp_request_with_nonce, crl,
    extract_aia_urls, ocsp,
};

use crate::certificate::Certificate;

/// Root certificate of the Indian government, for a token that contains no CA certificates.
/// From <https://cca.gov.in/root_certificate.html>, SHA-256 `9A3FD317…2A95A94CD8`.
const CCA_INDIA_2022: &[u8] = include_bytes!("../assets/cca-india-2022.cer");
/// The user waits for this data, so a server that does not answer must not stop the signature.
const TOTAL_TIME: Duration = Duration::from_secs(20);
const REQUEST_TIME: Duration = Duration::from_secs(8);
const MAX_ANSWER_SIZE: u64 = 10 * 1024 * 1024;
const MAX_CHAIN_LENGTH: usize = 8;

/// The data that goes into the PDF.
#[derive(Debug)]
pub struct ValidationData {
    /// Starts with the certificate of the signer and ends with the root.
    pub chain: Vec<Certificate>,
    pub ocsp_responses: Vec<Vec<u8>>,
    pub crls: Vec<Vec<u8>>,
}

#[derive(Debug, Error)]
pub enum LtvError {
    /// The app must not sign with this certificate.
    #[error("The CA revoked the certificate of {name} on {date}, so it cannot sign.")]
    Revoked { name: String, date: String },
    /// A signature without this data is still possible.
    #[error("{0}")]
    Unavailable(String),
}

enum Proof {
    Ocsp(Vec<u8>),
    Crl(Vec<u8>),
}

/// Asks the servers that the certificates name. `known` starts with the signer.
pub fn collect(known: &[Certificate]) -> Result<ValidationData, LtvError> {
    let web = Web::new()?;
    let chain = complete_chain(&web, known)?;
    let proofs: Vec<_> = thread::scope(|scope| {
        let web = &web;
        let jobs: Vec<_> = chain
            .windows(2)
            .map(|pair| scope.spawn(move || proof(web, &pair[0], &pair[1])))
            .collect();
        jobs.into_iter()
            .map(|job| job.join().expect("a proof request does not panic"))
            .collect()
    });
    // A revoked certificate is more important than a server that does not answer.
    if let Some(at) = proofs
        .iter()
        .position(|proof| matches!(proof, Err(LtvError::Revoked { .. })))
    {
        return Err(proofs.into_iter().nth(at).unwrap().err().unwrap());
    }
    let mut data = ValidationData {
        chain,
        ocsp_responses: Vec::new(),
        crls: Vec::new(),
    };
    for proof in proofs {
        match proof? {
            Proof::Ocsp(answer) => data.ocsp_responses.push(answer),
            Proof::Crl(list) => data.crls.push(list),
        }
    }
    Ok(data)
}

/// Finds each issuer up to the root. The signature of each certificate proves its issuer, so
/// a download from an open connection is safe.
fn complete_chain(web: &Web, known: &[Certificate]) -> Result<Vec<Certificate>, LtvError> {
    let root = Certificate::parse(CCA_INDIA_2022).expect("the CCA certificate is correct");
    let mut chain = vec![known[0].clone()];
    while chain.len() < MAX_CHAIN_LENGTH {
        let last = &chain[chain.len() - 1];
        if last.is_self_issued() {
            return Ok(chain);
        }
        let child = parse(last)?;
        let is_issuer = |candidate: &Certificate| {
            candidate.is_issuer_of(last)
                && parse(candidate)
                    .is_ok_and(|issuer| verify_certificate_signature(&child, &issuer).is_ok())
        };
        let issuer = known
            .iter()
            .chain([&root])
            .find(|candidate| is_issuer(candidate))
            .cloned()
            .or_else(|| {
                extract_aia_urls(&child, AiaAccessMethod::CaIssuers)
                    .iter()
                    .filter_map(|url| certificate_from(&web.get(url)?))
                    .find(is_issuer)
            })
            .ok_or_else(|| {
                LtvError::Unavailable(format!(
                    "The app cannot get the CA certificate \"{}\".",
                    last.issuer
                ))
            })?;
        chain.push(issuer);
    }
    Err(LtvError::Unavailable(
        "The certificate has too many issuers.".into(),
    ))
}

/// CAs publish certificates as DER or PEM.
fn certificate_from(content: &[u8]) -> Option<Certificate> {
    if let Ok(certificate) = Certificate::parse(content) {
        return Some(certificate);
    }
    let certificate = x509_cert::Certificate::from_pem(content).ok()?;
    Certificate::parse(&der::Encode::to_der(&certificate).ok()?).ok()
}

/// OCSP first, because a list of revoked certificates can be large.
fn proof(web: &Web, subject: &Certificate, issuer: &Certificate) -> Result<Proof, LtvError> {
    let (certificate, issuer) = (parse(subject)?, parse(issuer)?);
    let now = Utc::now();
    let revoked = |time: DateTime<Utc>| LtvError::Revoked {
        name: subject.name.clone(),
        date: time.with_timezone(&Local).format("%Y-%m-%d").to_string(),
    };

    if let Ok((request, nonce)) = build_ocsp_request_with_nonce(&certificate, &issuer) {
        for url in extract_aia_urls(&certificate, AiaAccessMethod::Ocsp) {
            let Some(answer) = web.ask_ocsp(&url, &request) else {
                continue;
            };
            let status =
                ocsp::check_revocation(&answer, &certificate, &issuer, Some(&nonce), Some(now));
            match status {
                Ok(ValidationStatus::Valid { .. }) => return Ok(Proof::Ocsp(answer)),
                Ok(ValidationStatus::Revoked {
                    revocation_time, ..
                }) => return Err(revoked(revocation_time)),
                _ => {}
            }
        }
    }
    for url in CrlClient::extract_crl_urls(&certificate) {
        let Some(list) = web.get(&url) else { continue };
        match crl::check_revocation(&list, &certificate, &issuer, Some(now)) {
            Ok(ValidationStatus::Valid { .. }) => return Ok(Proof::Crl(list)),
            Ok(ValidationStatus::Revoked {
                revocation_time, ..
            }) => return Err(revoked(revocation_time)),
            _ => {}
        }
    }
    Err(LtvError::Unavailable(format!(
        "The CA gave no usable answer about the certificate \"{}\".",
        subject.name
    )))
}

fn parse(certificate: &Certificate) -> Result<x509_cert::Certificate, LtvError> {
    x509_cert::Certificate::from_der(&certificate.der).map_err(|_| {
        LtvError::Unavailable(format!(
            "The app cannot read the certificate \"{}\".",
            certificate.name
        ))
    })
}

/// Sends requests until the total time is over.
struct Web {
    client: Client,
    end: Instant,
}

impl Web {
    fn new() -> Result<Self, LtvError> {
        let client = Client::builder()
            .build()
            .map_err(|error| LtvError::Unavailable(error.to_string()))?;
        Ok(Self {
            client,
            end: Instant::now() + TOTAL_TIME,
        })
    }

    fn get(&self, url: &str) -> Option<Vec<u8>> {
        self.send(self.client.get(url))
    }

    fn ask_ocsp(&self, url: &str, request: &[u8]) -> Option<Vec<u8>> {
        let request = self
            .client
            .post(url)
            .header("Content-Type", "application/ocsp-request")
            .body(request.to_vec());
        self.send(request)
    }

    fn send(&self, request: RequestBuilder) -> Option<Vec<u8>> {
        let time = self.end.checked_duration_since(Instant::now())?;
        let answer = request
            .timeout(time.min(REQUEST_TIME))
            .send()
            .ok()?
            .error_for_status()
            .ok()?;
        let mut content = Vec::new();
        let size = answer
            .take(MAX_ANSWER_SIZE + 1)
            .read_to_end(&mut content)
            .ok()? as u64;
        (size <= MAX_ANSWER_SIZE).then_some(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the servers of the Indian government with the public certificate of a real CA.
    #[test]
    #[ignore = "needs the internet"]
    fn the_government_servers_give_usable_data() {
        let pem = include_bytes!("../tests/fixtures/emudhra-ca-2022.pem");
        let data = collect(&[certificate_from(pem).unwrap()]).unwrap();
        let names: Vec<_> = data.chain.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(names, ["e-Mudhra CA 2022", "CCA India 2022"]);
        assert_eq!(data.ocsp_responses.len() + data.crls.len(), 1);
    }
}
