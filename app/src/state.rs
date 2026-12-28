//! What the window knows, and what each event changes.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use dsc_signer::ltv::{self, LtvError};
use dsc_signer::output;
use dsc_signer::pdf::sign::Target;
use dsc_signer::signer::{Signer, signers};
use dsc_signer::signing::{SignError, sign_pdf};
use dsc_signer::token::client::add_new_tokens;
use dsc_signer::token::types::{PinState, Token, TokenError};
use rune::edit::SecretInput;
use rune::{Image, LiveRegion, Tx};
use zeroize::Zeroizing;

use crate::document::{Document, LARGE_PICTURE_WIDTH, PICTURE_WIDTH, PictureStatus, file_name};
use crate::tokens::TokenAccess;
use crate::view;
use crate::viewer::Viewer;

/// The key of the PIN field.
pub const PIN_KEY: &str = "pin";
/// A shorter wait shows no message, because the message would only flash.
const SLOW_PICTURE_TIME: Duration = Duration::from_millis(400);
const NOTICE_TIME: Duration = Duration::from_secs(6);
/// The smallest box, in points, that can hold a readable signature.
pub const MIN_BOX: (f32, f32) = (72.0, 24.0);
/// The window keeps the pictures of the visible pages and this number of pages around them.
const NEAR_PAGES: usize = 1;

pub type Send = Arc<dyn Fn(Message) + std::marker::Send + Sync>;

/// A result from a background thread.
pub enum Message {
    Tokens {
        driver: PathBuf,
        tokens: Result<Vec<Token>, TokenError>,
    },
    Opened {
        request: u64,
        path: PathBuf,
        result: Result<Box<Document>, String>,
    },
    Picture {
        revision: u64,
        page: usize,
        picture: Option<Image>,
    },
    /// The time for a fast picture is over.
    PictureWait {
        revision: u64,
        page: usize,
    },
    /// The app signs without long-term validation data, for this reason.
    LtvMissing(String),
    Signed(Result<Box<Document>, Failure>),
    /// The signature is correct, but the app cannot save the file.
    NotSaved {
        document: Box<Document>,
        error: String,
    },
    NoticeEnd(u64),
}

pub struct Failure {
    pub text: String,
    pub final_try: bool,
}

/// One certificate on one connected token.
pub type SignerId = (String, Vec<u8>);

pub fn signer_id(signer: &Signer) -> SignerId {
    (signer.token_serial.clone(), signer.certificate.der.clone())
}

pub struct SignDialog {
    pub target: Target,
    selected: Option<SignerId>,
    pub signing: bool,
    pub error: Option<String>,
    /// The token refused the PIN because one more wrong PIN locks it.
    pub final_try: bool,
    pub unsaved: Option<Unsaved>,
}

/// A signed PDF that is only in memory. It stays there, so the user does not sign again.
pub struct Unsaved {
    pub error: String,
    /// `None` while the app saves it.
    document: Option<Box<Document>>,
}

impl Unsaved {
    pub fn is_saving(&self) -> bool {
        self.document.is_none()
    }
}

pub struct Notice {
    pub id: u64,
    pub title: String,
    pub description: String,
    /// The signed file, for the "Show in folder" action.
    pub file: Option<PathBuf>,
}

/// The box that the user draws, in page points: page, start and end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnBox {
    pub page: usize,
    pub start: (f32, f32),
    pub end: (f32, f32),
}

impl DrawnBox {
    /// `[left, top, right, bottom]`
    pub fn edges(&self) -> [f32; 4] {
        [
            self.start.0.min(self.end.0),
            self.start.1.min(self.end.1),
            self.start.0.max(self.end.0),
            self.start.1.max(self.end.1),
        ]
    }

    pub fn is_large_enough(&self) -> bool {
        let [left, top, right, bottom] = self.edges();
        right - left >= MIN_BOX.0 && bottom - top >= MIN_BOX.1
    }
}

pub struct State {
    access: Arc<TokenAccess>,
    send: Send,
    /// The last answer from each driver.
    tokens: BTreeMap<PathBuf, Vec<Token>>,
    pub signers: Vec<Signer>,
    pub document: Option<Document>,
    pub viewer: Viewer,
    pub is_opening: bool,
    pub open_error: Option<String>,
    pub dialog: Option<SignDialog>,
    pub pin: SecretInput,
    /// The user wants long-term validation data in each signature.
    pub has_ltv: bool,
    /// Why the last signature has no such data.
    ltv_problem: Option<String>,
    pub notices: Vec<Notice>,
    /// The user can draw a new signature box.
    pub is_drawing: bool,
    pub drawn: Option<DrawnBox>,
    /// The user holds a file above the window.
    pub is_drop_over: bool,
    visible: BTreeSet<usize>,
    last_id: u64,
    open_request: u64,
}

impl State {
    pub fn new(access: Arc<TokenAccess>, send: Send) -> Self {
        Self {
            access,
            send,
            tokens: BTreeMap::new(),
            signers: Vec::new(),
            document: None,
            viewer: Viewer::default(),
            is_opening: false,
            open_error: None,
            dialog: None,
            pin: SecretInput::empty(),
            has_ltv: false,
            ltv_problem: None,
            notices: Vec::new(),
            is_drawing: false,
            drawn: None,
            is_drop_over: false,
            visible: BTreeSet::new(),
            last_id: 0,
            open_request: 0,
        }
    }

    pub fn receive(&mut self, message: Message, tx: &mut Tx) {
        match message {
            Message::Tokens { driver, tokens } => self.receive_tokens(driver, tokens, tx),
            Message::Opened {
                request,
                path,
                result,
            } => {
                if request == self.open_request {
                    self.receive_document(path, result, tx);
                }
            }
            Message::Picture {
                revision,
                page,
                picture,
            } => self.receive_picture(revision, page, picture),
            Message::PictureWait { revision, page } => {
                if let Some(document) = &mut self.document
                    && document.revision == revision
                {
                    let page = &mut document.pages[page];
                    page.is_slow = page.status == PictureStatus::Busy && page.picture.is_none();
                }
            }
            Message::LtvMissing(reason) => self.ltv_problem = Some(reason),
            Message::Signed(result) => self.receive_signed(result, tx),
            Message::NotSaved { document, error } => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.signing = false;
                    dialog.unsaved = Some(Unsaved {
                        error: error.clone(),
                        document: Some(document),
                    });
                    tx.announce(error, LiveRegion::Assertive);
                }
            }
            Message::NoticeEnd(id) => self.close_notice(id),
        }
    }

    // Tokens

    pub fn has_drivers(&self) -> bool {
        !self.access.client.drivers().is_empty()
    }

    /// True until each driver gave its first answer.
    pub fn is_searching(&self) -> bool {
        self.tokens.len() < self.access.client.drivers().len()
    }

    fn receive_tokens(
        &mut self,
        driver: PathBuf,
        tokens: Result<Vec<Token>, TokenError>,
        tx: &mut Tx,
    ) {
        let tokens = match tokens {
            Ok(tokens) => tokens,
            // A slow answer does not mean that the user removed the token.
            Err(TokenError::Timeout) if self.tokens.contains_key(&driver) => return,
            Err(_) => Vec::new(),
        };
        let selected = self.selected_signer().map(signer_id);
        self.tokens.insert(driver, tokens);
        let mut all = Vec::new();
        for tokens in self.tokens.values() {
            add_new_tokens(&mut all, tokens.clone());
        }
        let before = std::mem::replace(&mut self.signers, signers(&all));
        self.tell_token_changes(&before, tx);
        if self.is_signing() {
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        // Forget a selected token that the user removed, so a different one can sign.
        let is_connected = |id: &SignerId| self.signers.iter().any(|one| signer_id(one) == *id);
        dialog.selected = dialog.selected.take().filter(is_connected);
        // A PIN belongs to one token. Never keep it for a different one.
        if self.selected_signer().map(signer_id) != selected {
            self.clear_pin_entry(tx);
        }
    }

    fn tell_token_changes(&mut self, before: &[Signer], tx: &mut Tx) {
        let is_in = |signer: &Signer, list: &[Signer]| {
            list.iter()
                .any(|other| signer_id(other) == signer_id(signer))
        };
        let connected: Vec<_> = self
            .signers
            .iter()
            .filter(|signer| !is_in(signer, before))
            .collect();
        let removed: Vec<_> = before
            .iter()
            .filter(|signer| !is_in(signer, &self.signers))
            .collect();
        let (title, description) = match (connected.as_slice(), removed.as_slice()) {
            ([], []) => return,
            ([], removed) => (format!("{} disconnected", names(removed)), String::new()),
            ([signer], _) => (format!("{} connected", names(&[signer])), validity(signer)),
            (signers, _) => (format!("{} connected", names(signers)), String::new()),
        };
        self.notify(title, description, None, tx);
    }

    // Document

    pub fn open(&mut self, path: PathBuf) {
        if self.is_signing() {
            return;
        }
        self.close_dialog();
        self.is_opening = true;
        self.is_drop_over = false;
        self.open_error = None;
        self.open_request += 1;
        let request = self.open_request;
        let send = self.send.clone();
        thread::spawn(move || {
            let result = Document::open(&path).map(Box::new);
            send(Message::Opened {
                request,
                path,
                result,
            });
        });
    }

    fn receive_document(
        &mut self,
        path: PathBuf,
        result: Result<Box<Document>, String>,
        tx: &mut Tx,
    ) {
        self.is_opening = false;
        match result {
            Ok(document) => {
                let mut document = *document;
                document.id = self.new_id();
                document.revision = self.new_id();
                self.visible.clear();
                self.viewer.reset();
                // With no field at all, a new box is the only possible next step.
                self.is_drawing = document.fields.is_empty();
                self.drawn = None;
                // The field can be far down in the PDF, so the user must not look for it.
                if let Some(field) = document.fields.iter().position(|field| !field.signed) {
                    tx.scroll_center_in_instant(
                        view::scroll_key(document.id),
                        view::field_key(field),
                    );
                }
                self.document = Some(document);
            }
            Err(error) => {
                self.open_error = Some(format!("{} did not open. {error}", file_name(&path)));
            }
        }
    }

    pub fn set_page_visible(&mut self, document: u64, page: usize, is_visible: bool) {
        if self
            .document
            .as_ref()
            .is_none_or(|open| open.id != document)
        {
            return;
        }
        if is_visible {
            self.visible.insert(page);
        } else {
            self.visible.remove(&page);
        }
        self.update_pictures();
    }

    /// Makes the pictures near the visible pages and drops the others, because a long PDF
    /// does not fit in memory.
    pub(crate) fn update_pictures(&mut self) {
        if self.visible.is_empty() {
            return;
        }
        // Only a visible page gets a large picture, because a large one needs much memory.
        let large: Vec<usize> = self
            .visible
            .iter()
            .copied()
            .filter(|index| self.needs_large_picture(*index))
            .collect();
        let Some(document) = &mut self.document else {
            return;
        };
        // The pages around the visible ones wait, so they do not make a busy computer slower.
        let is_waiting = self.visible.iter().any(|index| {
            let page = &document.pages[*index];
            page.picture.is_none() && page.status != PictureStatus::Failed
        });
        for index in 0..document.pages.len() {
            let near = index.saturating_sub(NEAR_PAGES)..=index + NEAR_PAGES;
            let is_near = self.visible.range(near).next().is_some();
            let width = if large.contains(&index) {
                LARGE_PICTURE_WIDTH
            } else {
                PICTURE_WIDTH
            };
            let page = &mut document.pages[index];
            let is_sharp = page.picture_width >= width;
            match (is_near, page.status) {
                // The old picture stays until the sharp one is ready.
                (true, status)
                    if (status == PictureStatus::Missing
                        || status == PictureStatus::Ready && !is_sharp)
                        && (!is_waiting || self.visible.contains(&index)) =>
                {
                    page.status = PictureStatus::Busy;
                    page.picture_width = width;
                    let is_first = page.picture.is_none();
                    let job = document.picture_job(index, width);
                    let revision = document.revision;
                    if is_first {
                        let send = self.send.clone();
                        thread::spawn(move || {
                            thread::sleep(SLOW_PICTURE_TIME);
                            send(Message::PictureWait {
                                revision,
                                page: index,
                            });
                        });
                    }
                    let send = self.send.clone();
                    thread::spawn(move || {
                        send(Message::Picture {
                            revision,
                            page: index,
                            picture: job(),
                        });
                    });
                }
                (false, PictureStatus::Ready) => {
                    page.status = PictureStatus::Missing;
                    page.picture = None;
                }
                _ => {}
            }
        }
    }

    /// True when the user waits for a visible page.
    pub fn is_loading_page(&self) -> bool {
        self.document.as_ref().is_some_and(|document| {
            self.visible
                .iter()
                .any(|index| document.pages[*index].is_slow)
        })
    }

    fn needs_large_picture(&self, index: usize) -> bool {
        // Two pixels for each point, as on a high-density screen.
        self.document
            .as_ref()
            .and_then(|document| self.zoomed_width(document.pages.get(index)?.size.0))
            .is_some_and(|width| width * 2.0 > PICTURE_WIDTH)
    }

    fn receive_picture(&mut self, revision: u64, page: usize, picture: Option<Image>) {
        let Some(document) = &mut self.document else {
            return;
        };
        if document.revision != revision {
            return;
        }
        let page = &mut document.pages[page];
        page.status = match picture {
            Some(_) => PictureStatus::Ready,
            None => PictureStatus::Failed,
        };
        page.picture = picture;
        page.is_slow = false;
        // The user can scroll away before the picture is ready.
        self.update_pictures();
    }

    // Signature

    /// Shows the field on its page. An empty field also opens the sign popover.
    pub fn select_field(&mut self, number: usize, tx: &mut Tx) {
        self.forget_page_target();
        let Some(document) = &self.document else {
            return;
        };
        let Some(field) = document.fields.get(number) else {
            return;
        };
        tx.scroll_center_in(view::scroll_key(document.id), view::field_key(number));
        if field.signed {
            let title = format!("{} is already signed", field.name);
            let help = "A field takes one signature only. To add yours, click \"Sign in a different place\".";
            self.notify(title, help.into(), None, tx);
        } else {
            let target = Target::Field(field.name.clone());
            self.start_signature(target, tx);
        }
    }

    /// True until the signed file is saved. The dialog must stay open.
    pub fn is_signing(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|dialog| dialog.signing || dialog.unsaved.is_some())
    }

    pub fn start_signature(&mut self, target: Target, tx: &mut Tx) {
        if self.is_signing() {
            return;
        }
        self.pin.clear();
        self.dialog = Some(SignDialog {
            target,
            selected: None,
            signing: false,
            error: None,
            final_try: false,
            unsaved: None,
        });
        // The user can enter the PIN immediately when there is one signer.
        tx.focus(PIN_KEY, false);
    }

    pub fn draw(&mut self, page: usize, start: (f32, f32), end: (f32, f32)) {
        self.drawn = Some(DrawnBox { page, start, end });
    }

    pub fn finish_drawing(&mut self, tx: &mut Tx) {
        let Some(drawn) = self.drawn else { return };
        let Some(document) = &self.document else {
            return;
        };
        if !drawn.is_large_enough() {
            self.drawn = None;
            return;
        }
        let rect = document.pages[drawn.page].to_pdf(drawn.edges());
        self.start_signature(
            Target::NewBox {
                page: drawn.page as u32 + 1,
                rect,
            },
            tx,
        );
    }

    pub fn close_dialog(&mut self) {
        self.pin.clear();
        self.dialog = None;
        self.drawn = None;
    }

    pub fn select_signer(&mut self, id: SignerId, tx: &mut Tx) {
        if self.selected_signer().map(signer_id).as_ref() != Some(&id) {
            self.clear_pin_entry(tx);
        }
        if let Some(dialog) = &mut self.dialog {
            dialog.selected = Some(id);
        }
    }

    pub fn toggle_ltv(&mut self, tx: &mut Tx) {
        self.has_ltv = !self.has_ltv;
        tx.focus(PIN_KEY, false);
    }

    fn clear_pin_entry(&mut self, tx: &mut Tx) {
        tx.focus(PIN_KEY, false);
        self.pin.clear();
        if let Some(dialog) = &mut self.dialog {
            dialog.error = None;
            dialog.final_try = false;
        }
    }

    /// The signers that can sign now.
    pub fn usable_signers(&self) -> impl Iterator<Item = &Signer> {
        self.signers
            .iter()
            .filter(|signer| signer.is_valid && signer.pin_state != PinState::Locked)
    }

    /// The signer that the user selected, or the only possible one.
    pub fn selected_signer(&self) -> Option<&Signer> {
        let wanted = self.dialog.as_ref()?.selected.as_ref();
        let mut usable = self.usable_signers();
        match wanted {
            Some(id) => usable.find(|signer| signer_id(signer) == *id),
            None => usable.next().filter(|_| usable.next().is_none()),
        }
    }

    /// True when one more wrong PIN locks the selected token.
    pub fn is_final_try(&self) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| dialog.final_try)
            || self
                .selected_signer()
                .is_some_and(|signer| signer.pin_state == PinState::FinalTry)
    }

    pub fn sign(&mut self, tx: &mut Tx) {
        let allow_final_try = self.is_final_try();
        let signer = self.selected_signer().cloned();
        let (Some(dialog), Some(document), Some(signer)) =
            (&mut self.dialog, &self.document, signer)
        else {
            return;
        };
        if dialog.signing {
            return;
        }
        // Some tokens count an empty PIN as a wrong PIN.
        if self.pin.is_empty() {
            dialog.error = Some("Enter the PIN of the token.".into());
            tx.focus(PIN_KEY, false);
            return;
        }
        let pin = Zeroizing::new(self.pin.expose_secret(str::to_owned));
        self.pin.clear();
        dialog.signing = true;
        dialog.error = None;
        dialog.final_try = false;
        self.ltv_problem = None;

        let has_ltv = self.has_ltv;
        let target = dialog.target.clone();
        let content = document.content.clone();
        let path = document.path.clone();
        let access = self.access.clone();
        let send = self.send.clone();
        thread::spawn(move || {
            // This can take some seconds, so it must not hold the lock of the driver.
            let ltv = match has_ltv.then(|| ltv::collect(&signer.chain)).transpose() {
                Ok(ltv) => ltv,
                Err(LtvError::Unavailable(reason)) => {
                    send(Message::LtvMissing(reason));
                    None
                }
                Err(error) => return send(Message::Signed(Err(error.to_string().into()))),
            };
            let result = {
                let _guard = access.lock(&signer.driver);
                sign_pdf(
                    &access.client,
                    &content,
                    &target,
                    &signer,
                    &pin,
                    allow_final_try,
                    ltv.as_ref(),
                )
            };
            let result = result
                .map_err(Failure::from)
                .and_then(|signed| Ok(Document::load(&path, signed.content)?));
            send(match result {
                Ok(document) => save(Box::new(document), path.parent().unwrap_or(Path::new("."))),
                Err(failure) => Message::Signed(Err(failure)),
            });
        });
    }

    /// Saves the signed PDF in a folder that the user selected.
    pub fn save_in(&mut self, folder: PathBuf) {
        let Some(unsaved) = self.dialog.as_mut().and_then(|one| one.unsaved.as_mut()) else {
            return;
        };
        let Some(document) = unsaved.document.take() else {
            return;
        };
        let send = self.send.clone();
        thread::spawn(move || send(save(document, &folder)));
    }

    fn receive_signed(&mut self, result: Result<Box<Document>, Failure>, tx: &mut Tx) {
        match result {
            Ok(document) => self.show_signed_document(*document, tx),
            Err(failure) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.signing = false;
                    dialog.error = Some(failure.text);
                    dialog.final_try = failure.final_try;
                    tx.focus(PIN_KEY, false);
                }
            }
        }
    }

    fn show_signed_document(&mut self, mut document: Document, tx: &mut Tx) {
        document.revision = self.new_id();
        if let Some(before) = self.document.take() {
            document.id = before.id;
            // Show the old pictures until the new ones are ready.
            for (page, old) in document.pages.iter_mut().zip(before.pages) {
                page.picture = old.picture;
            }
        }
        let path = document.path.clone();
        self.document = Some(document);
        self.is_drawing = false;
        self.close_dialog();
        self.update_pictures();
        let saved = format!("Saved as {}", file_name(&path));
        let description = match self.ltv_problem.take() {
            Some(reason) => format!("{saved}, without long-term validation data. {reason}"),
            None if self.has_ltv => format!("{saved}, with long-term validation data"),
            None => saved,
        };
        self.notify("PDF signed".into(), description, Some(path), tx);
    }

    // Notices

    fn notify(&mut self, title: String, description: String, file: Option<PathBuf>, tx: &mut Tx) {
        let id = self.new_id();
        tx.announce(format!("{title}. {description}"), LiveRegion::Polite);
        // Only a notice with an action stays until the user closes it.
        if file.is_none() {
            let send = self.send.clone();
            thread::spawn(move || {
                thread::sleep(NOTICE_TIME);
                send(Message::NoticeEnd(id));
            });
        }
        // One message at a time, so messages do not cover the PDF.
        self.notices.clear();
        self.notices.push(Notice {
            id,
            title,
            description,
            file,
        });
    }

    pub fn close_notice(&mut self, id: u64) {
        self.notices.retain(|notice| notice.id != id);
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }
}

fn save(mut document: Box<Document>, folder: &Path) -> Message {
    match output::save_signed(&document.path, folder, &document.content) {
        Ok(path) => {
            document.path = path;
            Message::Signed(Ok(document))
        }
        Err(error) => {
            let folder = file_name(folder);
            let error = match error.kind() {
                ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                    format!("You do not have permission to save in \"{folder}\".")
                }
                ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                    format!("There is no space to save in \"{folder}\".")
                }
                ErrorKind::NotFound => format!("The folder \"{folder}\" is not available."),
                _ => format!("The app cannot save in \"{folder}\": {error}"),
            };
            Message::NotSaved { document, error }
        }
    }
}

impl From<SignError> for Failure {
    fn from(error: SignError) -> Self {
        Self {
            text: error.to_string(),
            final_try: matches!(error, SignError::Token(TokenError::FinalTry)),
        }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self {
            text,
            final_try: false,
        }
    }
}

/// "A is", "A and B are", "A, B and C are"
fn names(signers: &[&Signer]) -> String {
    let names: Vec<_> = signers
        .iter()
        .map(|signer| signer.certificate.name.as_str())
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [name] => format!("{name} is"),
        [first @ .., last] => format!("{} and {last} are", first.join(", ")),
    }
}

/// One line about the dates of a certificate.
pub fn validity(signer: &Signer) -> String {
    let certificate = &signer.certificate;
    let date = |time: chrono::DateTime<chrono::Utc>| {
        time.with_timezone(&chrono::Local)
            .format("%-d %b %Y")
            .to_string()
    };
    if signer.is_valid {
        format!("Valid until {}", date(certificate.valid_until))
    } else if certificate.valid_from > chrono::Utc::now() {
        format!("Not valid before {}", date(certificate.valid_from))
    } else {
        format!("Expired on {}", date(certificate.valid_until))
    }
}
