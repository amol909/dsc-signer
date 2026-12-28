//! Tests long-term validation with a local CA. Run `scripts/setup-test-tokens.sh` first.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use lopdf::{Document, Object};
use tempfile::TempDir;
use underskrift::SignatureVerifier;
use underskrift::trust::TrustStoreSet;
use underskrift::verify::report::CryptoValidity;

struct Authority {
    folder: TempDir,
    server: Child,
}

impl Authority {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let mut server = Command::new("python3")
            .arg(project("scripts/test_ca.py"))
            .arg(folder.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut output = BufReader::new(server.stdout.take().unwrap());
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n", "run scripts/setup-test-tokens.sh first");
        Self { folder, server }
    }

    fn stop(&mut self) {
        self.server.kill().unwrap();
        self.server.wait().unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn sign(&self, token: &str, input: &Path, output: &str, field: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dsc-signer"))
            .env("SOFTHSM2_CONF", self.path(&format!("{token}.conf")))
            .arg("--driver")
            .arg(project(".dev/test-tokens/driver"))
            .arg("sign")
            .arg(input)
            .args(["--ltv", "--pin-stdin", "--field", field, "-o"])
            .arg(self.path(output))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The program can stop before it reads the PIN.
        let _ = child.stdin.take().unwrap().write_all(b"123456");
        child.wait_with_output().unwrap()
    }
}

impl Drop for Authority {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn project(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn message(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Checks each signature. Gives the number of certificates, OCSP answers and CRLs.
fn stored(pdf: &Path) -> Option<[usize; 3]> {
    let content = std::fs::read(pdf).unwrap();
    let trust = TrustStoreSet::new();
    let report = SignatureVerifier::new(&trust).verify_pdf(&content).unwrap();
    for signature in &report.signatures {
        assert_eq!(signature.cryptographic_validity, CryptoValidity::Valid);
        assert!(signature.digest_matches && signature.integrity_ok);
    }
    let document = Document::load_mem(&content).unwrap();
    let store = document.catalog().unwrap().get(b"DSS").ok()?;
    let store = document.dereference(store).unwrap().1.as_dict().unwrap();
    Some([&b"Certs"[..], b"OCSPs", b"CRLs"].map(|key| {
        let items = store.get(key).and_then(Object::as_array).unwrap();
        for item in items {
            let stream = document.dereference(item).unwrap().1.as_stream().unwrap();
            assert_eq!(stream.get_plain_content().unwrap()[0], 0x30, "not DER");
        }
        items.len()
    }))
}

#[test]
fn a_signature_contains_its_validation_data() {
    let authority = Authority::new();
    for name in ["two-fields.pdf", "two-fields-compact.pdf"] {
        let input = project("tests/fixtures").join(name);
        let (one, two) = (format!("one-{name}"), format!("two-{name}"));
        let output = authority.sign("online", &input, &one, "Buyer");
        assert!(output.status.success(), "{}", message(&output));
        assert_eq!(message(&output), "");
        // The token has only the certificate of the signer. The app downloaded the others.
        assert_eq!(stored(&authority.path(&one)), Some([3, 1, 1]));

        // The next signature adds its answer and keeps the first one.
        let output = authority.sign("online", &authority.path(&one), &two, "Seller");
        assert!(output.status.success(), "{}", message(&output));
        assert_eq!(stored(&authority.path(&two)), Some([3, 2, 1]));
    }
}

#[test]
fn a_revoked_certificate_cannot_sign() {
    let authority = Authority::new();
    let input = project("tests/fixtures/two-fields.pdf");
    let output = authority.sign("revoked", &input, "out.pdf", "Buyer");
    assert!(!output.status.success());
    let text = message(&output);
    assert!(
        text.contains("revoked the certificate of REVOKED TEST on 2026-01-01"),
        "{text}"
    );
    assert!(!authority.path("out.pdf").exists());
}

#[test]
fn a_signature_without_a_connection_has_a_warning() {
    let mut authority = Authority::new();
    authority.stop();
    let input = project("tests/fixtures/two-fields.pdf");
    let output = authority.sign("online", &input, "out.pdf", "Buyer");
    assert!(output.status.success(), "{}", message(&output));
    let text = message(&output);
    assert!(text.contains("no long-term validation data"), "{text}");
    assert_eq!(stored(&authority.path("out.pdf")), None);
}
