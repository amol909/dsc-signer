//! Tests the program with simulated tokens. Run `scripts/setup-test-tokens.sh` first.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;
use underskrift::SignatureVerifier;
use underskrift::trust::TrustStoreSet;
use underskrift::verify::report::CryptoValidity;

const PIN: &str = "123456";

struct Desk {
    folder: TempDir,
    drivers: Vec<PathBuf>,
}

impl Desk {
    fn new() -> Self {
        let driver = project(".dev/test-tokens/driver");
        assert!(driver.exists(), "run scripts/setup-test-tokens.sh first");
        let folder = tempfile::tempdir().unwrap();
        let ports = folder.path().join("ports");
        std::fs::create_dir(&ports).unwrap();
        std::fs::write(
            folder.path().join("softhsm2.conf"),
            format!("directories.tokendir = {}\n", ports.display()),
        )
        .unwrap();
        Self {
            folder,
            drivers: vec![driver],
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn token_folder(token: &str) -> PathBuf {
        let parent = project(".dev/test-tokens/tokens").join(token);
        std::fs::read_dir(parent)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap()
    }

    fn connect(&self, token: &str) {
        let source = Self::token_folder(token);
        // Make the full copy first, so the driver never sees a part of a token.
        let copy = self.path(token);
        std::fs::create_dir(&copy).unwrap();
        for file in std::fs::read_dir(&source).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), copy.join(file.file_name())).unwrap();
        }
        std::fs::rename(copy, self.port(&source)).unwrap();
    }

    fn remove(&self, token: &str) {
        std::fs::remove_dir_all(self.port(&Self::token_folder(token))).unwrap();
    }

    fn port(&self, source: &Path) -> PathBuf {
        self.path("ports").join(source.file_name().unwrap())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dsc-signer"));
        command.env("SOFTHSM2_CONF", self.path("softhsm2.conf"));
        for driver in &self.drivers {
            command.arg("--driver").arg(driver);
        }
        command.args(args);
        command
    }

    fn sign(&self, input: &Path, output: &str, pin: &str, extra: &[&str]) -> Output {
        let output = self.path(output);
        let mut args = vec!["sign", input.to_str().unwrap(), "--pin-stdin"];
        args.extend(["-o", output.to_str().unwrap()]);
        args.extend(extra);
        let mut child = self
            .command(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The program can stop before it reads the PIN.
        let _ = child.stdin.take().unwrap().write_all(pin.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn signers(&self) -> serde_json::Value {
        let output = self.command(&["signers", "--json"]).output().unwrap();
        assert!(output.status.success());
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn project(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn fixture(name: &str) -> PathBuf {
    project("tests/fixtures").join(name)
}

fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_error(output: &Output, text: &str) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the command did not fail");
    assert!(message.contains(text), "unexpected message: {message}");
}

/// Names of the fields with a correct signature. Fails if one signature is damaged.
fn signed_fields(pdf: &Path) -> Vec<String> {
    let trust = TrustStoreSet::new();
    let report = SignatureVerifier::new(&trust)
        .verify_pdf(&std::fs::read(pdf).unwrap())
        .unwrap();
    report
        .signatures
        .iter()
        .map(|signature| {
            assert_eq!(signature.cryptographic_validity, CryptoValidity::Valid);
            assert!(signature.digest_matches && signature.integrity_ok);
            signature.field_name.clone()
        })
        .collect()
}

fn two_people_sign(input: &str) {
    let desk = Desk::new();
    desk.connect("asha");
    assert_ok(&desk.sign(&fixture(input), "one.pdf", PIN, &["--field", "Buyer"]));
    desk.remove("asha");
    desk.connect("ravi");
    // Only "Seller" is empty now, so the field name is not necessary.
    assert_ok(&desk.sign(&desk.path("one.pdf"), "two.pdf", PIN, &[]));

    let original = std::fs::read(fixture(input)).unwrap();
    let one = std::fs::read(desk.path("one.pdf")).unwrap();
    let two = std::fs::read(desk.path("two.pdf")).unwrap();
    assert!(one.starts_with(&original) && two.starts_with(&one));
    assert_eq!(signed_fields(&desk.path("two.pdf")), ["Buyer", "Seller"]);
}

#[test]
fn two_people_sign_with_a_token_change() {
    two_people_sign("two-fields.pdf");
}

#[test]
fn two_people_sign_a_compact_pdf() {
    two_people_sign("two-fields-compact.pdf");
}

#[test]
fn special_characters_stay_correct() {
    let desk = Desk::new();
    desk.connect("asha");
    let input = fixture("two-fields-compact.pdf");
    assert_ok(&desk.sign(&input, "out.pdf", PIN, &["--field", "Buyer"]));
    let document = lopdf::Document::load(desk.path("out.pdf")).unwrap();
    // The form is inline here, so the app writes the catalog again.
    let catalog = document.catalog().unwrap();
    let info = catalog.get(b"PieceInfo").unwrap().as_dict().unwrap();
    let app = info.get(b"App Data").unwrap().as_dict().unwrap();
    assert_eq!(app.get(b"Note").unwrap().as_str().unwrap(), br"a) b \ (c");
}

#[test]
fn an_ec_key_signs_a_new_box_and_a_second_person_adds_one() {
    let desk = Desk::new();
    desk.connect("meera");
    let input = fixture("no-form.pdf");
    assert_ok(&desk.sign(&input, "one.pdf", PIN, &["--new-box", "2,72,100,252,160"]));
    desk.connect("ravi");
    let args = ["--new-box", "1,72,100,252,160", "--signer", "ravi"];
    assert_ok(&desk.sign(&desk.path("one.pdf"), "two.pdf", PIN, &args));
    assert_eq!(
        signed_fields(&desk.path("two.pdf")),
        ["Signature1", "Signature2"]
    );
}

#[test]
fn a_nested_field_with_a_separate_widget_is_signed() {
    let desk = Desk::new();
    desk.connect("asha");
    let input = fixture("nested-field.pdf");
    assert_ok(&desk.sign(&input, "out.pdf", PIN, &["--field", "company.director"]));
    // `SignatureVerifier` does not find nested fields. The program checked the
    // signature itself, and scripts/check_signatures.py checks it with pyHanko.
    let output = desk
        .command(&["fields", desk.path("out.pdf").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"company.director (page 2): signed\n");
}

#[test]
fn a_wrong_pin_saves_no_file_and_the_correct_pin_works_after_it() {
    let desk = Desk::new();
    desk.connect("asha");
    let input = fixture("two-fields.pdf");
    let args = ["--field", "Buyer"];
    assert_error(
        &desk.sign(&input, "out.pdf", "999999", &args),
        "The PIN is not correct",
    );
    assert!(!desk.path("out.pdf").exists());
    assert_error(&desk.sign(&input, "out.pdf", "", &args), "The PIN is empty");
    assert_ok(&desk.sign(&input, "out.pdf", PIN, &args));
}

#[test]
fn only_signing_certificates_are_shown_and_shown_once() {
    let mut desk = Desk::new();
    // A second driver for the same token, and a file that is not a driver.
    let copy = desk.path("copy-of-driver");
    std::fs::copy(&desk.drivers[0], &copy).unwrap();
    let broken = desk.path("broken-driver");
    std::fs::write(&broken, "not a driver").unwrap();
    desk.drivers.extend([copy, broken]);

    assert_eq!(desk.signers().as_array().unwrap().len(), 0);
    desk.connect("asha");
    let signers = desk.signers();
    assert_eq!(signers.as_array().unwrap().len(), 1);
    assert_eq!(signers[0]["name"], "ASHA TEST");
    assert_eq!(signers[0]["issuer"], "Test CA");
    desk.remove("asha");
    assert_eq!(desk.signers().as_array().unwrap().len(), 0);
}

#[test]
fn an_expired_certificate_cannot_sign() {
    let desk = Desk::new();
    desk.connect("old");
    assert_eq!(desk.signers()[0]["is_valid"], false);
    let output = desk.sign(
        &fixture("two-fields.pdf"),
        "out.pdf",
        PIN,
        &["--field", "Buyer"],
    );
    assert_error(&output, "No connected token has a valid certificate");
}

#[test]
fn two_connected_tokens_need_a_selection() {
    let desk = Desk::new();
    desk.connect("asha");
    desk.connect("ravi");
    let output = desk.sign(
        &fixture("two-fields.pdf"),
        "out.pdf",
        PIN,
        &["--field", "Buyer"],
    );
    assert_error(&output, "Select one signer");
}

#[test]
fn limits_in_the_pdf_are_obeyed() {
    let desk = Desk::new();
    desk.connect("asha");
    let refused = |input: &Path, extra: &[&str], text: &str| {
        assert_error(&desk.sign(input, "refused.pdf", PIN, extra), text);
    };
    refused(&fixture("no-changes.pdf"), &[], "permits no changes");
    refused(
        &fixture("seed-value.pdf"),
        &[],
        "mandatory signing conditions",
    );
    refused(&fixture("encrypted.pdf"), &[], "encrypted");
    refused(
        &fixture("two-fields.pdf"),
        &["--field", "Nobody"],
        "no signature field",
    );

    // The signature in "Buyer" locks all other fields.
    assert_ok(&desk.sign(
        &fixture("lock-all.pdf"),
        "locked.pdf",
        PIN,
        &["--field", "Buyer"],
    ));
    let locked = desk.path("locked.pdf");
    refused(&locked, &["--field", "Seller"], "locked it");
    refused(&locked, &["--new-box", "1,72,300,252,360"], "locked it");
    refused(&locked, &["--field", "Buyer"], "already has a signature");
}

#[test]
fn an_existing_file_is_not_replaced() {
    let desk = Desk::new();
    desk.connect("asha");
    std::fs::write(desk.path("out.pdf"), "keep me").unwrap();
    let output = desk.sign(
        &fixture("two-fields.pdf"),
        "out.pdf",
        PIN,
        &["--field", "Buyer"],
    );
    assert_error(&output, "already exists");
    assert_eq!(std::fs::read(desk.path("out.pdf")).unwrap(), b"keep me");
}

#[test]
fn watch_reports_a_token_change_without_a_restart() {
    let desk = Desk::new();
    let mut child = desk
        .command(&["watch"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || lines.next().unwrap().unwrap();
    assert!(next().starts_with("Connect a token"));
    desk.connect("asha");
    assert!(next().starts_with("Connected: ASHA TEST"));
    desk.remove("asha");
    assert_eq!(next(), "Removed: ASHA TEST");
    desk.connect("ravi");
    assert!(next().starts_with("Connected: RAVI TEST"));
    child.kill().unwrap();
    child.wait().unwrap();
}
