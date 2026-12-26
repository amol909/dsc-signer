//! The window: the sidebar, the pages with their signature fields, and messages.

use std::path::Path;

use dsc_signer::pdf::fields::SignatureField;
use dsc_signer::pdf::sign::Target;
use rune::{
    ChromeInsets, Color, Cursor, Cx, Drag, El, FileDialogOptions, Icon, Keymap, MagnifyEvent,
    Phase, Tx, col, el, icon, row, text,
};
use rune_kit_core::{
    Button, ButtonVariant, Callout, ControlSize, IconButton, IconButtonVariant, Kit, Placement,
    Spinner, TextInput, Toast, ToastRegion, root,
};

use crate::dialog;
use crate::document::{Document, Page, PictureStatus};
use crate::state::{Notice, State};
use crate::viewer::{MARGIN, PAGE_GAP, PAGE_KEY, content_width, fit_width};
use crate::{sidebar, theme};

/// The controls of the window are in the middle of this height, in line with the header.
pub const TOP_BAR_HEIGHT: f32 = 2.0 * GAP + HEADER_HEIGHT;
const HEADER_HEIGHT: f32 = 46.0;
/// The space around the panel.
const GAP: f32 = 8.0;
const ZOOM_IN: &str = "zoom-in";
const ZOOM_OUT: &str = "zoom-out";
const ZOOM_FIT: &str = "zoom-fit";
const GO_TO_PAGE: &str = "go-to-page";
const SELECT_PAGE_NUMBER: &str = "select-page-number";
const DRAWN_KEY: &str = "drawn";
const PAGE_RADIUS: f32 = 4.0;
/// A field must be large enough to click, also when its box in the PDF is very small.
const MIN_FIELD_SIZE: (f32, f32) = (28.0, 20.0);

pub fn scroll_key(document: u64) -> String {
    format!("scroll-{document}")
}

pub fn field_key(field: usize) -> String {
    format!("field-{field}")
}

/// The width of the area that shows the pages.
fn pages_width(window_width: f32) -> f32 {
    window_width - sidebar::WIDTH - GAP
}

/// The width of the widest page before the user changes the zoom.
pub fn page_width(window_width: f32) -> f32 {
    fit_width(pages_width(window_width))
}

/// The keys that other PDF apps also use.
pub fn keymap() -> Keymap {
    Keymap::new()
        .bind("mod+=", ZOOM_IN)
        .bind("mod+plus", ZOOM_IN)
        .bind("mod+-", ZOOM_OUT)
        .bind("mod+0", ZOOM_FIT)
        .bind("mod+alt+g", GO_TO_PAGE)
}

pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    let kit = theme::kit(cx.env().system_dark);
    let content = match &state.document {
        Some(document) => {
            let scale = state
                .viewer
                .scale(document, pages_width(cx.window_size().0));
            pages(state, document, scale, &kit)
        }
        None => start(state, &kit),
    };
    let mut panel = col()
        .key("panel")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .radius(kit.radius.xl)
        .clip_rounded(kit.radius.xl)
        .fill(kit.c.bg_deep)
        .child(header(state, cx.chrome_insets(), &kit));
    if let (Some(error), Some(_)) = (&state.open_error, &state.document) {
        panel = panel.child(
            el().key("open-error")
                .w_full()
                .padding(12.0)
                .child(open_error(error, &kit)),
        );
    }
    panel = panel.child(content);
    if state.is_loading_page() {
        panel = panel.child(loading_page(&kit));
    }
    if state.is_drop_over {
        panel = panel.child(
            el().key("drop-over")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(kit.radius.xl)
                .fill(theme::accent().alpha(0.08))
                .border(2.0, theme::accent()),
        );
    }
    let frame = kit
        .elevate(
            el().grow(1.0).min_w(0.0).h_full().radius(kit.radius.xl),
            &kit.elevation.raised,
        )
        .child(panel);
    let window = row()
        .w_full()
        .h_full()
        .fill(kit.c.page)
        .child(sidebar::sidebar(state, &kit))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .pt(GAP)
                .pr(GAP)
                .pb(GAP)
                .child(frame),
        )
        .on_drop_files(|state: &mut State, paths, _| {
            if let Some(path) = paths.first() {
                state.open(path.clone());
            }
        })
        .accepts_extensions(&["pdf"])
        .on_drop_hover(|state: &mut State, is_over, _| state.is_drop_over = is_over);

    let mut layers = Vec::new();
    let anchor = sign_anchor(state, cx.window_size().0);
    dialog::add(state, anchor, &kit, &mut layers);
    // The popover shows token changes itself, and a message could cover its button.
    if state.dialog.is_none() {
        layers.push(notices(state, &kit));
    }
    // With no focus, the keys start at this element.
    root(window, layers)
        .on_action_id(ZOOM_IN, |state: &mut State, tx| {
            state.zoom_step(true, tx);
            true
        })
        .on_action_id(ZOOM_OUT, |state: &mut State, tx| {
            state.zoom_step(false, tx);
            true
        })
        .on_action_id(ZOOM_FIT, |state: &mut State, tx| {
            state.zoom_to_fit(tx);
            true
        })
        .on_action_id(SELECT_PAGE_NUMBER, |state: &mut State, _| {
            state.viewer.select_page_number();
            true
        })
        .on_action_id(GO_TO_PAGE, |_: &mut State, tx| {
            tx.focus(PAGE_KEY, false);
            true
        })
}

/// The element that the sign popover points to, and the side that has room for the popover.
fn sign_anchor(state: &State, window_width: f32) -> Option<(String, Placement)> {
    let document = state.document.as_ref()?;
    let (key, index, [left, _, width, _]) = match &state.dialog.as_ref()?.target {
        Target::Field(name) => {
            let number = document
                .fields
                .iter()
                .position(|field| field.name == *name)?;
            match place(document, &document.fields[number]) {
                Some((index, place)) => (field_key(number), index, place),
                None => return Some((sidebar::field_row_key(number), Placement::Right)),
            }
        }
        Target::NewBox { .. } => {
            let drawn = state.drawn?;
            let [left, top, right, bottom] = drawn.edges();
            let place = [left, top, right - left, bottom - top];
            (DRAWN_KEY.into(), drawn.page, place)
        }
    };
    let area = pages_width(window_width);
    let scale = state.viewer.scale(document, area);
    let middle =
        sidebar::WIDTH - state.viewer.offset()[0] + content_width(document, scale, area) / 2.0;
    let left = middle + (left - document.pages[index].size.0 / 2.0) * scale;
    let right = left + (width * scale).max(MIN_FIELD_SIZE.0);
    let room = dialog::WIDTH + 24.0;
    let placement = if window_width - right >= room {
        Placement::Right
    } else if left >= room {
        Placement::Left
    } else {
        Placement::Bottom
    };
    Some((key, placement))
}

/// The name of the PDF and the next step.
fn header(state: &State, insets: ChromeInsets, kit: &Kit) -> El {
    let mut bar = row()
        .key("header")
        .w_full()
        .h(HEADER_HEIGHT)
        .pl(16.0)
        // Some systems put the window controls here.
        .pr(insets.trailing.max(2.0) + 8.0)
        .gap(8.0)
        .items_center()
        .window_drag();
    let Some(document) = &state.document else {
        return bar;
    };
    bar = bar
        .fill(kit.c.bg_base)
        .child(
            icon(&theme::FILE, 16.0)
                .color(kit.c.icon_muted)
                .a11y_hidden(),
        )
        .child(
            text(document.file_name())
                .key("title")
                .font(kit.ty.ui_medium)
                .color(kit.c.text_base)
                .truncate()
                .shrink(),
        )
        .child(
            text(next_step(state, document))
                .key("hint")
                .font(kit.ty.ui)
                .color(kit.c.text_muted)
                .truncate()
                .shrink_by(4.0)
                .grow(1.0),
        );
    bar = bar
        .child(page_controls(state, document, kit))
        .child(zoom_controls(state, document, kit));
    // With no field at all there is nothing to go back to.
    if state.is_drawing && !document.fields.is_empty() {
        bar = bar.child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Large)
                .on_press(|state: &mut State| {
                    state.is_drawing = false;
                    state.drawn = None;
                })
                .build(kit)
                .key("stop-drawing"),
        );
    }
    let bar = bar.child(open_button("Open PDF", ButtonVariant::Neutral, kit));
    col()
        .w_full()
        .child(bar)
        .child(el().w_full().h(1.0).fill(kit.c.border_base))
}

fn page_controls(state: &State, document: &Document, kit: &Kit) -> El {
    let count = document.pages.len();
    row()
        .key("page-controls")
        .gap(6.0)
        .items_center()
        .child(
            TextInput::new(&state.viewer.page_input)
                .label(format!("Page number, 1 to {count}"))
                .width(Some(48.0))
                .on_edit(|state: &mut State| &mut state.viewer.page_input)
                .on_submit(State::go_to_entered_page)
                .on_focus_change(|state: &mut State, is_focused, tx| {
                    if is_focused {
                        // The click that gives the focus sets the caret after this event.
                        tx.dispatch_action(SELECT_PAGE_NUMBER);
                    } else {
                        state.viewer.show_page_number();
                    }
                })
                .build(kit)
                .key(PAGE_KEY),
        )
        .child(
            text(format!("of {count}"))
                .key("page-count")
                .font(kit.ty.ui)
                .color(kit.c.text_muted),
        )
}

fn zoom_controls(state: &State, document: &Document, kit: &Kit) -> El {
    let step = |is_larger: bool, glyph: &'static Icon, label: &str, key: &str, shortcut: &str| {
        IconButton::new(glyph)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Large)
            .label(label)
            .help(label)
            .shortcut(shortcut)
            .disabled(state.viewer.next_step(document, is_larger).is_none())
            .on_press(move |state: &mut State, tx: &mut Tx| state.zoom_step(is_larger, tx))
            .build(kit)
            .key(key)
    };
    let scale = state.viewer.current_scale(document);
    row()
        .key("zoom-controls")
        .items_center()
        .child(step(false, &theme::MINUS, "Zoom out", ZOOM_OUT, "mod+-"))
        .child(
            Button::new(format!("{:.0}%", scale * 100.0))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Large)
                .help("Fit to width")
                .shortcut("mod+0")
                .on_press(State::zoom_to_fit)
                .build(kit)
                // The button beside it must not move when the number gets longer.
                .w(60.0)
                .key(ZOOM_FIT),
        )
        .child(step(true, &theme::PLUS, "Zoom in", ZOOM_IN, "mod+plus"))
}

fn next_step(state: &State, document: &Document) -> &'static str {
    if state.is_drawing {
        return "Drag on the page to draw a box for your signature.";
    }
    match document.empty_fields().count() {
        0 => "All signature fields are signed.",
        1 => "Click the marked field to sign.",
        _ => "Click a marked field to sign.",
    }
}

fn start(state: &State, kit: &Kit) -> El {
    let mut body = col().w(380.0).items_center().child(picture(state, kit));
    if state.is_opening {
        body = body
            .child(el().h(28.0))
            .child(Spinner::new().size(20.0).build(kit));
    } else {
        body = body
            .child(el().h(28.0))
            .child(
                text("Drop a PDF here to sign it")
                    .font(theme::large_title())
                    .color(kit.c.text_base),
            )
            .child(el().h(6.0))
            .child(
                text("Your file does not leave this computer.")
                    .font(kit.ty.body)
                    .color(kit.c.text_muted),
            )
            .child(el().h(20.0))
            .child(open_button("Open PDF", ButtonVariant::Submit, kit));
    }
    if let Some(error) = &state.open_error {
        body = body.child(el().h(24.0)).child(open_error(error, kit));
    }
    if !state.has_drivers() {
        body = body.child(el().h(24.0)).child(
            Callout::warning()
                .title("No token driver found")
                .description(
                    "Install the driver that came with your DSC token. Then open this app again.",
                )
                .build(kit),
        );
    }
    col()
        .key("start")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        // The header above has no content here, so this puts the body in the middle.
        .pb(HEADER_HEIGHT)
        .center()
        .child(body)
}

/// Two sheets with a signature. They move apart when the user holds a file above the window.
fn picture(state: &State, kit: &Kit) -> El {
    let spread = if state.is_drop_over { 1.8 } else { 1.0 };
    let line = |width: f32| {
        el().size(width, 4.0)
            .radius(2.0)
            .fill(kit.c.text_base.alpha(0.1))
    };
    let sheet = || {
        kit.elevate(
            col()
                .size(96.0, 122.0)
                .padding(14.0)
                .gap(8.0)
                .radius(10.0)
                .fill(kit.c.layer_01),
            &kit.elevation.floating,
        )
    };
    el().size(190.0, 146.0)
        .a11y_hidden()
        .child(
            sheet()
                .absolute(28.0, 14.0)
                .rotate(-0.12 * spread)
                .child(line(44.0))
                .child(line(66.0))
                .child(line(58.0)),
        )
        .child(
            sheet()
                .absolute(66.0, 10.0)
                .rotate(0.07 * spread)
                .child(line(38.0))
                .child(line(68.0))
                .child(line(60.0))
                .child(el().grow(1.0))
                .child(
                    el().size(68.0, 34.0)
                        .center()
                        .radius(6.0)
                        .fill(theme::accent().alpha(0.12))
                        .border(1.0, theme::accent().alpha(0.5))
                        .child(icon(&theme::SIGNATURE, 40.0).color(kit.c.icon_accent)),
                ),
        )
}

fn open_error(error: &str, kit: &Kit) -> El {
    Callout::danger()
        .description(error)
        .role("alert")
        .on_close(|state: &mut State| state.open_error = None)
        .build(kit)
}

fn open_button(label: &str, variant: ButtonVariant, kit: &Kit) -> El {
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Large)
        .leading_with(|color| icon(&theme::FOLDER, 16.0).color(color))
        .on_press(|_: &mut State, tx: &mut Tx| {
            let options = FileDialogOptions {
                title: "Open PDF".into(),
                filters: vec![("PDF".into(), vec!["pdf".into()])],
                ..Default::default()
            };
            tx.open_file(options, |state: &mut State, answer, _| match answer {
                Ok(Some(path)) => state.open(path),
                Ok(None) => {}
                Err(error) => {
                    state.open_error = Some(format!("The app cannot show the file list: {error}"))
                }
            });
        })
        .build(kit)
        .key("open")
}

fn pages(state: &State, document: &Document, scale: f32, kit: &Kit) -> El {
    let mut list = col()
        .key(format!("pages-{}", document.id))
        .w_full()
        .items_center()
        .gap(PAGE_GAP)
        .padding(MARGIN);
    for (index, page) in document.pages.iter().enumerate() {
        list = list.child(page_view(state, document, index, page, scale, kit));
    }
    col()
        .key(scroll_key(document.id))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_scroll_offset_state(|state: &mut State, position, tx| state.scrolled(position, tx))
        .on_magnify(|state: &mut State, event: MagnifyEvent, tx| {
            state.magnify(event, tx);
            true
        })
        .child(list)
}

/// The page index and the place of a field, if the user can see it.
fn place(document: &Document, field: &SignatureField) -> Option<(usize, [f32; 4])> {
    let index = field.page?.checked_sub(1)? as usize;
    let place = document.pages.get(index)?.from_pdf(field.rect);
    (place[2] >= 1.0 && place[3] >= 1.0).then_some((index, place))
}

/// It is in the window and not on the page, because a page can be larger than the window.
fn loading_page(kit: &Kit) -> El {
    let message = kit.elevate(
        row()
            .h(36.0)
            .px(14.0)
            .gap(10.0)
            .items_center()
            .radius(18.0)
            .fill(kit.c.layer_01),
        &kit.elevation.floating,
    );
    row()
        .key("loading-page")
        .pin(Some(0.0), None, Some(0.0), Some(20.0))
        .justify_center()
        .inert()
        .child(
            message.child(Spinner::new().size(16.0).build(kit)).child(
                text("Loading the page…")
                    .font(kit.ty.ui)
                    .color(kit.c.text_base),
            ),
        )
}

fn page_view(
    state: &State,
    document: &Document,
    index: usize,
    page: &Page,
    scale: f32,
    kit: &Kit,
) -> El {
    let (width, height) = (page.size.0 * scale, page.size.1 * scale);
    let id = document.id;
    let sheet = el()
        .key(format!("page-{index}"))
        .size(width, height)
        .radius(PAGE_RADIUS)
        .fill(Color::WHITE);
    let mut sheet = kit
        .elevate(sheet, &kit.elevation.floating)
        .label(format!("Page {}", index + 1))
        .on_visible(move |state: &mut State, is_visible, _| {
            state.set_page_visible(id, index, is_visible);
        });
    if let Some(picture) = &page.picture {
        sheet = sheet.child(
            el().absolute(0.0, 0.0)
                .size(width, height)
                .radius(PAGE_RADIUS)
                .pixels(picture.pixels()),
        );
    } else if page.status == PictureStatus::Failed {
        sheet = sheet.center().child(
            text("The app cannot show this page.")
                .font(kit.ty.ui)
                .color(Color::BLACK.alpha(0.6)),
        );
    }
    if state.is_drawing {
        sheet = sheet.child(drawing_layer(index, width, height, scale));
    } else {
        for (number, field) in document.fields.iter().enumerate() {
            if let Some((_, place)) =
                place(document, field).filter(|(on_page, _)| *on_page == index)
            {
                let is_open = state.dialog.as_ref().is_some_and(
                    |dialog| matches!(&dialog.target, Target::Field(name) if *name == field.name),
                );
                sheet = sheet.child(if field.signed {
                    signed_field(number, place, scale, kit)
                } else {
                    field_button(number, field, place, scale, is_open, kit)
                });
            }
        }
    }
    if let Some(drawn) = state.drawn.filter(|drawn| drawn.page == index) {
        let [left, top, right, bottom] = drawn.edges().map(|value| value * scale);
        let color = if drawn.is_large_enough() {
            theme::accent()
        } else {
            theme::red()
        };
        sheet = sheet.child(
            el().key(DRAWN_KEY)
                .absolute(left, top)
                .size(right - left, bottom - top)
                .fill(color.alpha(0.14))
                .border(1.5, color),
        );
    }
    sheet
}

/// A thin line around a signature, so the user can find it on the page.
fn signed_field(number: usize, place: [f32; 4], scale: f32, kit: &Kit) -> El {
    let [left, top, width, height] = place.map(|value| value * scale);
    el().key(field_key(number))
        .absolute(left, top)
        .size(width, height)
        .radius(6.0)
        .border(1.0, kit.c.success.icon.alpha(0.55))
        .a11y_hidden()
}

fn field_button(
    number: usize,
    field: &SignatureField,
    place: [f32; 4],
    scale: f32,
    is_open: bool,
    kit: &Kit,
) -> El {
    let [left, top, width, height] = place.map(|value| value * scale);
    let (width, height) = (width.max(MIN_FIELD_SIZE.0), height.max(MIN_FIELD_SIZE.1));
    let target = Target::Field(field.name.clone());
    let accent = theme::accent();
    let mut button = row()
        .key(field_key(number))
        .absolute(left, top)
        .size(width, height)
        .center()
        .gap(6.0)
        .radius(6.0)
        .fill(accent.alpha(if is_open { 0.18 } else { 0.08 }))
        .border(
            if is_open { 2.0 } else { 1.25 },
            accent.alpha(if is_open { 1.0 } else { 0.65 }),
        )
        .hover(accent.alpha(0.08))
        .hover_border(accent)
        .press(accent.alpha(0.16))
        .focus_ring(2.0, 2.0, accent)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(format!("Sign field {}", field.name))
        .focusable(true)
        .on_press(move |state: &mut State, tx: &mut Tx| state.start_signature(target.clone(), tx));
    if width >= 96.0 {
        button = button
            .child(icon(&theme::PEN, 14.0).color(accent))
            .child(text("Sign here").font(kit.ty.ui_medium).color(accent));
    }
    button
}

fn drawing_layer(index: usize, width: f32, height: f32, scale: f32) -> El {
    el().key("drawing")
        .absolute(0.0, 0.0)
        .size(width, height)
        .cursor(Cursor::Crosshair)
        .on_drag(move |state: &mut State, drag: &mut Drag, tx| {
            tx.instant();
            let point = (
                drag.x.clamp(0.0, width) / scale,
                drag.y.clamp(0.0, height) / scale,
            );
            match drag.phase {
                Phase::Down => state.draw(index, point, point),
                Phase::Move => {
                    let start = state.drawn.map_or(point, |drawn| drawn.start);
                    state.draw(index, start, point);
                }
                Phase::Up if drag.escaped => state.drawn = None,
                Phase::Up => state.finish_drawing(tx),
            }
        })
}

fn notices(state: &State, kit: &Kit) -> El {
    let mut region = ToastRegion::new().pin(None, None, Some(16.0), Some(16.0));
    for notice in &state.notices {
        region = region.toast(notice_view(notice, kit));
    }
    region.build(kit)
}

fn notice_view(notice: &Notice, kit: &Kit) -> El {
    let id = notice.id;
    let (glyph, color) = if notice.file.is_some() {
        (&theme::CHECK, kit.c.success.icon)
    } else {
        (&theme::TOKEN, kit.c.icon_accent)
    };
    let mut toast = Toast::new(format!("notice-{id}"), notice.title.clone())
        .wrap_title(true)
        .lead(icon(glyph, 16.0).color(color))
        .closable()
        .on_close(move |state: &mut State| state.close_notice(id));
    if !notice.description.is_empty() {
        toast = toast.description(notice.description.clone());
    }
    if let Some(file) = notice.file.clone() {
        toast = toast.action(
            kit,
            "Show in folder",
            true,
            move |state: &mut State, tx: &mut Tx| show_file(state, &file, tx),
        );
    }
    toast.build(kit)
}

fn show_file(state: &mut State, file: &Path, tx: &mut Tx) {
    if let Err(error) = tx.reveal_path(file) {
        state.open_error = Some(format!("The app cannot show the folder: {error}"));
    }
}
