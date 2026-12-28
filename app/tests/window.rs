//! Operates the window with simulated tokens. Run `scripts/setup-test-tokens.sh` first.

use std::io::{BufRead, BufReader};
use std::ops::{Deref, DerefMut};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use dsc_signer::pdf::fields;
use dsc_signer::pdf::sign::Target;
use dsc_signer::token::client::TokenClient;
use dsc_signer::token::types::TokenError;
use dsc_signer_app::document::{LARGE_PICTURE_WIDTH, PICTURE_WIDTH, PictureStatus};
use dsc_signer_app::state::{Message, State};
use dsc_signer_app::tokens::TokenAccess;
use dsc_signer_app::view::{keymap, page_width, view};
use dsc_signer_app::viewer::PAGE_KEY;
use rune::tooling::headless::{HeadlessStepper, HeadlessStepperConfig};
use rune::{App, AppSpec, Env, FileDialogKind, Key, KeyEvent, MagnifyEvent, Mods, Pixels, Runtime};
use tempfile::TempDir;

const PIN: &str = "123456";
const SIZE: (f32, f32) = (1180.0, 820.0);
const TIME_LIMIT: Duration = Duration::from_secs(20);

fn project(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

enum Window {
    Plain(Box<Runtime<State>>),
    /// Draws real pictures. It needs a graphics processor.
    Drawn(Box<HeadlessStepper<State>>),
}

impl Deref for Window {
    type Target = Runtime<State>;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Plain(window) => window,
            Self::Drawn(window) => window.runtime(),
        }
    }
}

impl DerefMut for Window {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Plain(window) => window,
            Self::Drawn(window) => window.runtime_mut(),
        }
    }
}

/// The window and a folder that acts as the USB ports.
struct Desk {
    folder: TempDir,
    driver: PathBuf,
    access: Arc<TokenAccess>,
    messages: Receiver<Message>,
    window: Window,
}

impl Desk {
    fn new() -> Self {
        Self::with_window(|state| {
            let window =
                Runtime::new(state, view, SIZE, Env::new(false, 2.0)).with_keymap(keymap());
            Window::Plain(Box::new(window))
        })
    }

    fn with_window(make: impl FnOnce(State) -> Window) -> Self {
        let driver = project(".dev/test-tokens/driver")
            .canonicalize()
            .expect("run scripts/setup-test-tokens.sh first");
        let folder = tempfile::tempdir().unwrap();
        let ports = folder.path().join("ports");
        std::fs::create_dir(&ports).unwrap();
        let config = folder.path().join("softhsm2.conf");
        let setting = format!("directories.tokendir = {}\n", ports.display());
        std::fs::write(&config, setting).unwrap();
        // Each test has its own tokens, so the environment belongs to the worker only.
        let worker = folder.path().join("worker.sh");
        let script = format!(
            "#!/bin/sh\nSOFTHSM2_CONF='{}' exec '{}' \"$@\"\n",
            config.display(),
            env!("CARGO_BIN_EXE_dsc-signer-app"),
        );
        std::fs::write(&worker, script).unwrap();
        std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o755)).unwrap();

        let client = TokenClient::new(worker, vec![driver.clone()]);
        let access = Arc::new(TokenAccess::new(client));
        let (sender, messages) = channel();
        let send = Arc::new(move |message| drop(sender.send(message)));
        let state = State::new(access.clone(), send);
        let mut window = make(state);
        window.frame(0.0);
        Self {
            folder,
            driver,
            access,
            messages,
            window,
        }
    }

    /// Puts the token in a port and lets the app search one time.
    fn connect(&mut self, token: &str) {
        self.connect_from(&project(".dev/test-tokens/tokens").join(token), token);
    }

    fn connect_from(&mut self, folder: &Path, token: &str) {
        let source = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.is_dir())
            .unwrap();
        let port = self.folder.path().join("ports").join(token);
        std::fs::create_dir(&port).unwrap();
        for file in std::fs::read_dir(source).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), port.join(file.file_name())).unwrap();
        }
        self.search();
    }

    fn remove(&mut self, token: &str) {
        std::fs::remove_dir_all(self.folder.path().join("ports").join(token)).unwrap();
        self.search();
    }

    fn search(&mut self) {
        let tokens = self.access.client.list(&self.driver);
        self.receive(Message::Tokens {
            driver: self.driver.clone(),
            tokens,
        });
    }

    fn receive(&mut self, message: Message) {
        self.window.update(|state, tx| state.receive(message, tx));
        self.settle();
    }

    fn settle(&mut self) {
        self.window.frame(0.0);
        self.window.settle_all();
        // Scroll movement needs time.
        for _ in 0..60 {
            self.window.frame(1.0 / 60.0);
        }
    }

    fn wait_until(&mut self, what: &str, is_done: impl Fn(&State) -> bool) {
        let start = Instant::now();
        while !is_done(&self.window.state) {
            assert!(start.elapsed() < TIME_LIMIT, "time limit: {what}");
            if let Ok(message) = self.messages.recv_timeout(Duration::from_millis(100)) {
                self.receive(message);
            }
            self.window.frame(1.0 / 60.0);
        }
    }

    fn open(&mut self, name: &str) -> PathBuf {
        let path = self.folder.path().join(name);
        std::fs::copy(project("tests/fixtures").join(name), &path).unwrap();
        self.window.update(|state, _| state.open(path.clone()));
        self.wait_until("open", |state| !state.is_opening);
        path
    }

    fn click(&mut self, key: &str) {
        self.window.update(|_, tx| tx.scroll_center(key));
        self.settle();
        let (x, y) = self
            .window
            .find(key)
            .unwrap_or_else(|| panic!("{key} is not in the window: {:?}", self.texts()));
        self.window.pointer_down(x, y);
        self.window.pointer_up(x, y);
        self.settle();
    }

    /// `[x, y, width, height]`
    fn rect(&self, key: &str) -> [f32; 4] {
        let (rect, _) = self
            .window
            .presented(key)
            .unwrap_or_else(|| panic!("no {key}"));
        rect
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.window.pointer_down(from.0, from.1);
        self.window.pointer_move(to.0, to.1);
        self.window.pointer_up(to.0, to.1);
        self.settle();
    }

    fn enter(&mut self, text: &str) {
        for character in text.chars() {
            self.key(Key::Text(character.to_string()));
        }
    }

    fn key(&mut self, key: Key) {
        self.key_with(key, Mods::NONE);
    }

    fn key_with(&mut self, key: Key, mods: Mods) {
        self.window.key(KeyEvent { key, mods });
        self.settle();
    }

    fn go_to_page(&mut self, number: &str) {
        let mods = Mods {
            alt: true,
            ..Mods::CMD
        };
        self.key_with(Key::Text("g".into()), mods);
        self.enter(number);
        self.key(Key::Enter);
    }

    /// The page number that the header shows.
    fn page_number(&self) -> &str {
        &self.window.state.viewer.page_input.text
    }

    fn texts(&self) -> Vec<String> {
        let tree = self.window.accessibility_tree();
        tree.nodes
            .iter()
            .filter_map(|(_, node)| node.label().or(node.value()))
            .map(str::to_owned)
            .collect()
    }

    #[track_caller]
    fn assert_shows(&self, text: &str) {
        let texts = self.texts();
        assert!(
            texts.iter().any(|shown| shown.contains(text)),
            "\"{text}\" is not in {texts:?}"
        );
    }

    #[track_caller]
    fn assert_hides(&self, text: &str) {
        let texts = self.texts();
        assert!(
            !texts.iter().any(|shown| shown.contains(text)),
            "\"{text}\" is in {texts:?}"
        );
    }

    fn sign_and_wait(&mut self) {
        self.click("sign-now");
        self.wait_until("sign", |state| {
            state.dialog.as_ref().is_none_or(|dialog| !dialog.signing)
        });
    }

    fn save_picture(&mut self, name: &str) {
        self.settle();
        let Window::Drawn(window) = &mut self.window else {
            panic!("this window has no pictures");
        };
        let (frame, _) = window.step_and_read_rgba().unwrap();
        let picture = Pixels::from_rgba(frame.width, frame.height, frame.bytes);
        let folder = project(".dev/pictures");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(name), picture.to_png().unwrap()).unwrap();
    }

    fn wait_for_picture(&mut self) {
        self.wait_until("picture", |state| {
            let page = &state.document.as_ref().unwrap().pages[0];
            page.status == PictureStatus::Ready
        });
    }

    fn target(&self) -> Option<Target> {
        Some(self.window.state.dialog.as_ref()?.target.clone())
    }

    fn dialog_error(&self) -> Option<&str> {
        self.window.state.dialog.as_ref()?.error.as_deref()
    }

    fn signed_fields(&self, name: &str) -> Vec<String> {
        let content = std::fs::read(self.folder.path().join(name)).unwrap();
        fields::signature_fields(&fields::load(&content).unwrap())
            .unwrap()
            .into_iter()
            .filter(|field| field.signed)
            .map(|field| field.name)
            .collect()
    }
}

#[test]
fn shows_each_token_when_it_connects_and_disconnects() {
    let mut desk = Desk::new();
    desk.assert_shows("Looking for a token");
    desk.search();
    desk.assert_shows("No token connected");
    desk.connect("asha");
    desk.assert_shows("ASHA TEST is connected");
    desk.connect("ravi");
    desk.assert_shows("RAVI TEST is connected");
    assert_eq!(desk.window.state.signers.len(), 2);
    desk.remove("asha");
    desk.assert_shows("ASHA TEST is disconnected");
    assert_eq!(desk.window.state.signers.len(), 1);
}

#[test]
fn two_people_sign_one_pdf_without_a_restart() {
    let mut desk = Desk::new();
    let source = desk.open("two-fields.pdf");
    let original = std::fs::read(&source).unwrap();

    desk.connect("asha");
    desk.click("field-0");
    desk.assert_shows("Sign as ASHA TEST");
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.dialog_error(), None);
    desk.assert_shows("Saved as two-fields-signed.pdf");
    assert_eq!(desk.signed_fields("two-fields-signed.pdf").len(), 1);

    // The window now shows the signed file, so the next person can continue.
    desk.remove("asha");
    desk.connect("ravi");
    desk.click("field-0");
    assert!(desk.window.state.dialog.is_none(), "the field is signed");
    desk.click("field-1");
    desk.assert_shows("Sign as RAVI TEST");
    desk.enter(PIN);
    // Return signs also.
    desk.key(Key::Enter);
    desk.wait_until("sign", |state| state.dialog.is_none());
    assert_eq!(desk.signed_fields("two-fields-signed-2.pdf").len(), 2);
    desk.assert_shows("All signature fields are signed");
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn each_sidebar_row_reacts() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect("asha");
    desk.click("field-row-1");
    assert_eq!(desk.target(), Some(Target::Field("Seller".into())));
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.signed_fields("two-fields-signed.pdf"), ["Seller"]);

    desk.click("field-row-1");
    assert!(desk.window.state.dialog.is_none());
    desk.assert_shows("Seller is already signed");
    desk.click("field-row-0");
    assert_eq!(desk.target(), Some(Target::Field("Buyer".into())));
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.signed_fields("two-fields-signed-2.pdf").len(), 2);

    // A signed row shows its signature, also after the user scrolls away.
    desk.window.update(|_, tx| tx.scroll_center("page-1"));
    desk.settle();
    desk.click("field-row-0");
    let (_, y) = desk.window.find("field-0").unwrap();
    assert!((60.0..SIZE.1).contains(&y), "the signature is at {y}");
}

#[test]
fn the_sign_popover_is_beside_its_field() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect("asha");
    for field in ["field-0", "field-1"] {
        desk.click(field);
        let [x, y, width, height] = desk.rect(field);
        let [left, top, popover_width, popover_height] = desk.rect("sign-content");
        let (right, bottom) = (left + popover_width, top + popover_height);
        assert!(
            right <= x || left >= x + width,
            "the popover covers {field}"
        );
        assert!(
            top < y + height && bottom > y,
            "the popover is not beside {field}"
        );
        assert!(left >= 0.0 && right <= SIZE.0 && top >= 0.0 && bottom <= SIZE.1);
        // A screen reader must not reach the page behind the popover.
        desk.assert_hides("Sign in a different place");
        // A click outside closes it and clears the PIN.
        desk.enter("12");
        desk.window.pointer_down(700.0, 90.0);
        desk.window.pointer_up(700.0, 90.0);
        desk.settle();
        assert!(desk.window.state.dialog.is_none());
        assert!(desk.window.state.pin.is_empty());
    }
}

#[test]
fn the_dialog_waits_for_a_token() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.search();
    desk.click("field-0");
    desk.assert_shows("Connect your DSC token");
    desk.connect("asha");
    desk.assert_shows("Sign as ASHA TEST");
    desk.enter(PIN);
    desk.sign_and_wait();
    desk.assert_shows("PDF signed");
}

#[test]
fn a_pin_never_goes_to_a_different_token() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect("asha");
    desk.click("field-0");
    desk.enter(PIN);
    assert!(!desk.window.state.pin.is_empty());
    desk.connect("ravi");
    // Two tokens are possible now, so the user must select one.
    assert!(desk.window.state.selected_signer().is_none());
    assert!(desk.window.state.pin.is_empty());

    let ravi = desk.window.state.signers.iter();
    let ravi = ravi
        .filter(|signer| signer.certificate.name == "RAVI TEST")
        .map(|signer| signer.token_serial.clone())
        .next()
        .unwrap();
    desk.click(&format!("signer-{ravi}"));
    desk.assert_shows("Sign as RAVI TEST");
    desk.enter(PIN);
    desk.remove("ravi");
    desk.assert_shows("Sign as ASHA TEST");
    assert!(desk.window.state.pin.is_empty());
}

#[test]
fn a_wrong_pin_shows_a_message_and_makes_no_file() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect("asha");
    desk.click("field-0");
    desk.sign_and_wait();
    desk.assert_shows("Enter the PIN of the token");
    desk.enter("999999");
    desk.sign_and_wait();
    let expected = TokenError::WrongPin.to_string();
    assert_eq!(desk.dialog_error(), Some(expected.as_str()));
    assert!(!desk.folder.path().join("two-fields-signed.pdf").exists());
    // The user can try again in the same popover.
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.signed_fields("two-fields-signed.pdf").len(), 1);
}

/// Signs in a folder that refuses new files.
fn sign_in_a_locked_folder(desk: &mut Desk) {
    let folder = desk.folder.path().join("Locked");
    std::fs::create_dir(&folder).unwrap();
    let source = folder.join("two-fields.pdf");
    std::fs::copy(project("tests/fixtures/two-fields.pdf"), &source).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    desk.window.update(|state, _| state.open(source));
    desk.wait_until("open", |state| !state.is_opening);
    desk.click("field-0");
    desk.enter(PIN);
    desk.sign_and_wait();
}

#[test]
fn a_signed_pdf_stays_until_the_user_saves_it() {
    let mut desk = Desk::new();
    desk.connect("asha");
    sign_in_a_locked_folder(&mut desk);
    let locked = desk.folder.path().join("Locked");
    desk.assert_shows("Signed, but not saved");
    desk.assert_shows("You do not have permission to save in \"Locked\"");
    assert_eq!(std::fs::read_dir(&locked).unwrap().count(), 1);

    // Nothing removes the signed PDF by accident.
    desk.assert_hides("Close");
    desk.key(Key::Escape);
    desk.window.pointer_down(5.0, SIZE.1 - 5.0);
    desk.window.pointer_up(5.0, SIZE.1 - 5.0);
    desk.remove("asha");
    desk.window
        .update(|state, _| state.open(locked.join("other.pdf")));
    desk.settle();
    desk.assert_shows("Signed, but not saved");

    let is_done = |state: &State| {
        let unsaved = state.dialog.as_ref().and_then(|one| one.unsaved.as_ref());
        unsaved.is_none_or(|unsaved| !unsaved.is_saving())
    };
    // The user cancels the first time.
    desk.click("save-folder");
    desk.window.resolve_file_dialog(None).unwrap();
    desk.settle();
    desk.assert_shows("Signed, but not saved");

    let missing = desk.folder.path().join("Missing");
    desk.click("save-folder");
    desk.window.resolve_file_dialog(Some(missing)).unwrap();
    desk.window.frame(0.0);
    desk.wait_until("save", is_done);
    desk.assert_shows("The folder \"Missing\" is not available");

    // The token is not connected now, so this proves that the app does not sign again.
    let folder = desk.folder.path().to_owned();
    desk.click("save-folder");
    let (kind, _) = desk.window.file_dialog().unwrap();
    assert_eq!(kind, FileDialogKind::Folder);
    desk.window.resolve_file_dialog(Some(folder)).unwrap();
    desk.window.frame(0.0);
    desk.wait_until("save", is_done);
    desk.assert_shows("Saved as two-fields-signed.pdf");
    assert_eq!(desk.signed_fields("two-fields-signed.pdf"), ["Buyer"]);
    let document = desk.window.state.document.as_ref().unwrap();
    assert_eq!(document.path.parent().unwrap(), desk.folder.path());
}

#[test]
fn the_user_can_discard_a_signed_pdf() {
    let mut desk = Desk::new();
    desk.connect("asha");
    sign_in_a_locked_folder(&mut desk);
    desk.click("discard");
    assert!(desk.window.state.dialog.is_none());
    let document = desk.window.state.document.as_ref().unwrap();
    assert_eq!(document.empty_fields().count(), 2);
}

#[test]
fn the_user_adds_long_term_validation() {
    let authority = tempfile::tempdir().unwrap();
    let mut server = Command::new("python3")
        .arg(project("scripts/test_ca.py"))
        .arg(authority.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");

    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect_from(&authority.path().join("tokens/revoked"), "revoked");
    desk.click("field-0");
    desk.click("ltv");
    // The focus goes back to the PIN.
    desk.enter(PIN);
    desk.sign_and_wait();
    let error = desk.dialog_error().unwrap_or_default();
    assert!(error.contains("revoked the certificate"), "{error}");
    desk.remove("revoked");

    desk.connect_from(&authority.path().join("tokens/online"), "online");
    desk.enter(PIN);
    desk.sign_and_wait();
    desk.assert_shows("two-fields-signed.pdf, with long-term validation data");

    // The choice stays for the next signature. Without a server the user still can sign.
    server.kill().unwrap();
    server.wait().unwrap();
    desk.click("field-1");
    desk.enter(PIN);
    desk.sign_and_wait();
    desk.assert_shows("two-fields-signed-2.pdf, without long-term validation data");
    assert_eq!(desk.signed_fields("two-fields-signed-2.pdf").len(), 2);
}

#[test]
fn an_expired_certificate_cannot_sign() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.connect("old");
    desk.click("field-0");
    desk.assert_shows("Expired on");
    desk.assert_shows("Connect your DSC token");
    assert!(desk.window.find("pin").is_none());
}

#[test]
fn a_pdf_with_no_field_gets_a_drawn_box() {
    let mut desk = Desk::new();
    desk.open("no-form.pdf");
    desk.connect("asha");
    desk.assert_shows("Drag on the page");
    // A small box is not a signature.
    desk.drag((300.0, 300.0), (310.0, 304.0));
    assert!(desk.window.state.dialog.is_none());
    desk.drag((300.0, 300.0), (560.0, 380.0));
    desk.assert_shows("Sign as ASHA TEST");
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.dialog_error(), None);
    assert_eq!(desk.signed_fields("no-form-signed.pdf").len(), 1);

    // The stamp is where the user drew the box.
    let document = desk.window.state.document.as_ref().unwrap();
    let scale = page_width(SIZE.0) / document.width();
    let place = document.pages[0].from_pdf(document.fields[0].rect);
    assert!((place[2] * scale - 260.0).abs() < 1.0, "{place:?}");
    assert!((place[3] * scale - 80.0).abs() < 1.0, "{place:?}");
}

#[test]
fn pdf_problems_show_a_message() {
    let mut desk = Desk::new();
    desk.open("encrypted.pdf");
    desk.assert_shows("encrypted.pdf did not open");
    assert!(desk.window.state.document.is_none());

    desk.connect("asha");
    desk.open("no-changes.pdf");
    if desk.window.find("field-0").is_some() {
        desk.click("field-0");
    } else {
        desk.click("draw");
        desk.drag((300.0, 300.0), (560.0, 380.0));
    }
    desk.enter(PIN);
    desk.sign_and_wait();
    assert!(desk.dialog_error().is_some());
    assert!(!desk.folder.path().join("no-changes-signed.pdf").exists());
}

#[test]
fn an_open_pdf_shows_its_page_and_the_first_empty_field() {
    let mut desk = Desk::new();
    desk.open("two-fields.pdf");
    desk.settle();
    let (_, y) = desk.window.find("field-0").unwrap();
    assert!((100.0..820.0).contains(&y), "the field is at {y}");
    desk.wait_for_picture();
    desk.assert_hides("cannot show this page");
}

#[test]
fn a_box_on_a_rotated_page_stays_in_its_place() {
    let mut desk = Desk::new();
    desk.open("rotated.pdf");
    desk.connect("asha");
    desk.drag((300.0, 300.0), (560.0, 380.0));
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.dialog_error(), None);
    let document = desk.window.state.document.as_ref().unwrap();
    let page = &document.pages[0];
    assert!(page.size.0 > page.size.1, "the page is landscape");
    let scale = page_width(SIZE.0) / document.width();
    let place = page.from_pdf(document.fields[0].rect);
    assert!((place[2] * scale - 260.0).abs() < 1.0, "{place:?}");
    assert!((place[3] * scale - 80.0).abs() < 1.0, "{place:?}");
}

#[test]
fn the_user_goes_to_a_page() {
    let mut desk = Desk::new();
    desk.open("twelve-pages.pdf");
    desk.settle();
    desk.assert_shows("of 12");
    // The app starts at the first empty field.
    assert_eq!(desk.page_number(), "12");
    for (entered, page) in [
        ("7", 7),
        ("1", 1),
        ("12", 12),
        ("0", 1),
        ("99", 12),
        ("x", 12),
    ] {
        desk.go_to_page(entered);
        assert_eq!(desk.page_number(), page.to_string(), "entered {entered}");
        let [_, y, _, height] = desk.rect(&format!("page-{}", page - 1));
        assert!(y < 200.0 && y + height > 200.0, "page {page} is at {y}");
    }

    // The number follows the scroll position.
    desk.go_to_page("3");
    let [_, y, _, _] = desk.rect("page-2");
    assert!((54.0..80.0).contains(&y), "the page starts at {y}");
    desk.window.wheel(700.0, 400.0, -1500.0);
    desk.settle();
    assert_ne!(desk.page_number(), "3");

    // A click selects the old number, and a click outside brings it back.
    desk.go_to_page("3");
    desk.click(PAGE_KEY);
    desk.enter("5");
    assert_eq!(desk.page_number(), "5");
    desk.window.pointer_down(260.0, 400.0);
    desk.window.pointer_up(260.0, 400.0);
    desk.settle();
    assert_eq!(desk.page_number(), "3");
    desk.click(PAGE_KEY);
    desk.enter("5");
    desk.key(Key::Escape);
    assert_eq!(desk.page_number(), "3");
}

#[test]
fn a_short_last_page_keeps_its_number() {
    let mut desk = Desk::new();
    desk.open("twelve-pages.pdf");
    desk.settle();
    for _ in 0..10 {
        desk.key_with(Key::Text("-".into()), Mods::CMD);
    }
    desk.assert_shows("25%");
    // Many pages are visible at the end, so page 11 cannot be at the top.
    desk.go_to_page("11");
    assert_eq!(desk.page_number(), "11");
    desk.go_to_page("12");
    assert_eq!(desk.page_number(), "12");
}

#[test]
fn the_zoom_keeps_the_place_and_the_fields() {
    let mut desk = Desk::new();
    desk.open("twelve-pages.pdf");
    desk.connect("asha");
    desk.go_to_page("7");
    let fit = desk.rect("page-6")[2];
    assert!((fit - page_width(SIZE.0)).abs() < 1.0);
    desk.assert_shows("145%");

    desk.click("zoom-in");
    desk.assert_shows("150%");
    let [_, _, width, _] = desk.rect("page-6");
    assert!((width - 595.0 * 1.5).abs() < 1.0, "{width}");
    desk.key_with(Key::Text("=".into()), Mods::CMD);
    desk.assert_shows("200%");
    assert_eq!(desk.page_number(), "7");
    desk.click("zoom-out");
    desk.assert_shows("150%");
    desk.key_with(Key::Text("0".into()), Mods::CMD);
    assert!((desk.rect("page-6")[2] - fit).abs() < 1.0);

    // The point below the pointer stays in its place, also for two events in one frame.
    let point = (900.0, 500.0);
    let on_page = |desk: &Desk| {
        let [x, y, width, height] = desk.rect("page-6");
        ((point.0 - x) / width, (point.1 - y) / height)
    };
    let before = on_page(&desk);
    for _ in 0..2 {
        let event = MagnifyEvent::new(0.3).at(point.0, point.1);
        desk.window.magnify_event(event);
    }
    desk.settle();
    assert!((desk.rect("page-6")[2] / fit - 1.69).abs() < 0.01);
    let after = on_page(&desk);
    assert!(
        (before.0 - after.0).abs() < 0.002 && (before.1 - after.1).abs() < 0.002,
        "{before:?} {after:?}"
    );

    for _ in 0..10 {
        desk.click("zoom-in");
    }
    desk.assert_shows("300%");
    // The field is far to the right at this size, but its row still shows it and it can sign.
    desk.click("field-row-0");
    let [x, y, width, height] = desk.rect("field-0");
    assert!(x + width > 240.0 && x < SIZE.0 && y + height > 54.0 && y < SIZE.1);
    let [left, top, popover_width, popover_height] = desk.rect("sign-content");
    assert!(left >= 0.0 && left + popover_width <= SIZE.0);
    assert!(top >= 0.0 && top + popover_height <= SIZE.1);
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.signed_fields("twelve-pages-signed.pdf"), ["Buyer"]);
    // The signed PDF opens at the same place and size. A new PDF starts again.
    desk.assert_shows("300%");
    assert_eq!(desk.page_number(), "12");
    desk.open("two-fields.pdf");
    desk.assert_shows("145%");
}

#[test]
fn a_drawn_box_is_correct_after_a_zoom() {
    let mut desk = Desk::new();
    desk.open("no-form.pdf");
    desk.connect("asha");
    for _ in 0..2 {
        desk.key_with(Key::Text("=".into()), Mods::CMD);
    }
    desk.assert_shows("200%");
    let [x, y, _, _] = desk.rect("page-0");
    desk.drag((300.0, 300.0), (560.0, 380.0));
    desk.enter(PIN);
    desk.sign_and_wait();
    assert_eq!(desk.dialog_error(), None);
    let document = desk.window.state.document.as_ref().unwrap();
    let place = document.pages[0].from_pdf(document.fields[0].rect);
    let expected = [(300.0 - x) / 2.0, (300.0 - y) / 2.0, 130.0, 40.0];
    for (value, expected) in place.iter().zip(expected) {
        assert!((value - expected).abs() < 1.0, "{place:?} {expected:?}");
    }
}

#[test]
fn a_large_page_gets_a_sharp_picture() {
    let mut desk = Desk::new();
    desk.open("twelve-pages.pdf");
    desk.go_to_page("1");
    desk.wait_for_picture();
    let width = |state: &State, page: usize| {
        let page = &state.document.as_ref().unwrap().pages[page];
        (page.status == PictureStatus::Ready).then_some(page.picture_width)
    };
    assert_eq!(width(&desk.window.state, 0), Some(PICTURE_WIDTH));
    for _ in 0..10 {
        desk.key_with(Key::Text("=".into()), Mods::CMD);
    }
    // The old picture stays until the sharp one is ready.
    let page = &desk.window.state.document.as_ref().unwrap().pages[0];
    assert!(page.picture.is_some());
    desk.go_to_page("1");
    desk.wait_until("sharp picture", |state| {
        width(state, 0) == Some(LARGE_PICTURE_WIDTH)
    });
    // A page that is only near keeps a small picture.
    desk.wait_until("near picture", |state| {
        width(state, 1) == Some(PICTURE_WIDTH)
    });
    desk.go_to_page("9");
    let page = &desk.window.state.document.as_ref().unwrap().pages[0];
    assert!(page.picture.is_none());
}

#[test]
fn a_slow_page_shows_a_message() {
    let mut desk = Desk::new();
    desk.open("twelve-pages.pdf");
    desk.wait_until("picture", |state| {
        state.document.as_ref().unwrap().pages[11].status == PictureStatus::Ready
    });
    desk.assert_hides("Loading the page");
    desk.go_to_page("5");
    let status = |desk: &Desk, page: usize| {
        desk.window.state.document.as_ref().unwrap().pages[page - 1].status
    };
    // The test holds the messages, so the picture of page 5 does not come yet.
    assert_eq!(status(&desk, 5), PictureStatus::Busy);
    // A page near it does not take time from it.
    assert_ne!(status(&desk, 4), PictureStatus::Busy);
    let revision = desk.window.state.document.as_ref().unwrap().revision;
    desk.receive(Message::PictureWait { revision, page: 4 });
    desk.assert_shows("Loading the page");
    desk.wait_until("picture", |state| {
        state.document.as_ref().unwrap().pages[4].picture.is_some()
    });
    desk.settle();
    desk.assert_hides("Loading the page");
    desk.wait_until("near picture", |state| {
        state.document.as_ref().unwrap().pages[3].picture.is_some()
    });
}

/// Saves pictures of the main steps in `.dev/pictures`, so a person can examine the design.
#[test]
#[ignore = "needs a graphics processor"]
fn pictures() {
    for (theme, dark) in [("light", false), ("dark", true)] {
        let mut desk = Desk::with_window(|state| {
            let spec = AppSpec::without_init("DSC Signer", SIZE, view);
            let config = HeadlessStepperConfig {
                scale: 1.0,
                dark,
                ..Default::default()
            };
            let app = App::new(spec).keymap(keymap()).init(move || state);
            Window::Drawn(Box::new(app.headless_stepper(config).unwrap()))
        });
        desk.search();
        desk.save_picture(&format!("{theme}-1-start.png"));
        desk.open("two-fields.pdf");
        desk.connect("asha");
        desk.wait_for_picture();
        desk.save_picture(&format!("{theme}-2-fields.png"));
        desk.click("zoom-in");
        desk.click("zoom-in");
        desk.wait_until("sharp picture", |state| {
            let page = &state.document.as_ref().unwrap().pages[0];
            page.picture_width == LARGE_PICTURE_WIDTH && page.status == PictureStatus::Ready
        });
        desk.save_picture(&format!("{theme}-2-zoom.png"));
        desk.click("zoom-fit");
        desk.open("twelve-pages.pdf");
        desk.go_to_page("5");
        let revision = desk.window.state.document.as_ref().unwrap().revision;
        for page in 3..6 {
            desk.receive(Message::PictureWait { revision, page });
        }
        desk.save_picture(&format!("{theme}-2-loading.png"));
        desk.open("two-fields.pdf");
        desk.wait_for_picture();
        desk.connect("ravi");
        desk.connect("old");
        desk.click("field-0");
        desk.save_picture(&format!("{theme}-3-select.png"));
        desk.key(Key::Escape);
        assert!(desk.window.state.dialog.is_none());
        desk.click("field-row-1");
        desk.save_picture(&format!("{theme}-3-select-left.png"));
        desk.key(Key::Escape);
        desk.click("field-0");
        desk.remove("ravi");
        desk.remove("old");
        desk.click("ltv");
        desk.enter("999999");
        desk.sign_and_wait();
        desk.save_picture(&format!("{theme}-4-wrong-pin.png"));
        desk.enter(PIN);
        desk.sign_and_wait();
        desk.wait_for_picture();
        desk.save_picture(&format!("{theme}-5-signed.png"));
        desk.open("rotated.pdf");
        desk.drag((300.0, 300.0), (560.0, 380.0));
        desk.save_picture(&format!("{theme}-6-drawn.png"));
        desk.enter(PIN);
        desk.sign_and_wait();
        desk.wait_for_picture();
        desk.save_picture(&format!("{theme}-6-rotated.png"));
        sign_in_a_locked_folder(&mut desk);
        desk.save_picture(&format!("{theme}-7-not-saved.png"));
    }
}
