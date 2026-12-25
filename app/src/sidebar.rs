//! The sidebar: the connected tokens and the signature fields.

use dsc_signer::pdf::fields::SignatureField;
use dsc_signer::signer::Signer;
use dsc_signer::token::types::PinState;
use rune::{Color, Cursor, El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit_core::{Kit, Spinner};

use crate::document::Document;
use crate::state::{State, validity};
use crate::theme::{self, avatar};
use crate::view::TOP_BAR_HEIGHT;

pub const WIDTH: f32 = 240.0;

pub fn field_row_key(field: usize) -> String {
    format!("field-row-{field}")
}

pub fn sidebar(state: &State, kit: &Kit) -> El {
    let mut content = col()
        .w_full()
        .px(10.0)
        .pb(12.0)
        .gap(22.0)
        .child(tokens(state, kit));
    if let Some(document) = &state.document {
        content = content.child(signatures(state, document, kit));
    }
    col()
        .key("sidebar")
        .w(WIDTH)
        .h_full()
        // The system can put the window controls here.
        .child(el().w_full().h(TOP_BAR_HEIGHT).window_drag())
        .child(
            col()
                .key("sidebar-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content),
        )
}

fn section(title: &str, kit: &Kit) -> El {
    col().w_full().gap(2.0).child(
        row().h(26.0).px(8.0).items_center().child(
            text(title)
                .font(kit.ty.text_xsmall_medium)
                .color(kit.c.text_muted),
        ),
    )
}

fn tokens(state: &State, kit: &Kit) -> El {
    let mut list = section("Tokens", kit).key("tokens");
    if state.signers.is_empty() {
        let (title, help, lead) = if !state.has_drivers() {
            (
                "No token driver found",
                "Install the driver of your token",
                token_icon(kit),
            )
        } else if state.is_searching() {
            (
                "Looking for a token…",
                "This can take some seconds",
                Spinner::new().size(16.0).build(kit),
            )
        } else {
            (
                "No token connected",
                "Connect your DSC token",
                token_icon(kit),
            )
        };
        let lead = el()
            .size(28.0, 28.0)
            .center()
            .radius(8.0)
            .fill(kit.c.hover)
            .child(lead);
        return list.child(token_row(lead, title, help, kit.c.text_muted, kit));
    }
    for signer in &state.signers {
        list = list.child(signer_row(signer, kit));
    }
    list
}

fn token_icon(kit: &Kit) -> El {
    icon(&theme::TOKEN, 16.0).color(kit.c.icon_muted)
}

fn signer_row(signer: &Signer, kit: &Kit) -> El {
    let name = &signer.certificate.name;
    let is_locked = signer.pin_state == PinState::Locked;
    let status = if is_locked {
        "The token is locked".into()
    } else {
        validity(signer)
    };
    let (dot, color) = if signer.is_valid && !is_locked {
        (kit.c.success.icon, kit.c.text_muted)
    } else {
        (kit.c.danger.icon, kit.c.danger.icon)
    };
    let lead = el().size(28.0, 28.0).child(avatar(name, 28.0)).child(
        el().absolute(20.0, 20.0)
            .size(10.0, 10.0)
            .radius(5.0)
            .fill(dot)
            .border(2.0, kit.c.page),
    );
    token_row(lead, name, &status, color, kit)
        .key(format!("token-{}", signer.token_serial))
        .help(format!("{status}. Token {}", signer.token_serial))
}

fn token_row(lead: El, title: &str, status: &str, status_color: Color, kit: &Kit) -> El {
    row()
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(10.0)
        .items_center()
        .child(lead)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(title)
                        .font(kit.ty.ui_medium.lh(18.0))
                        .color(kit.c.text_base)
                        .truncate(),
                )
                .child(
                    text(status)
                        .font(kit.ty.text_xsmall.lh(16.0))
                        .color(status_color)
                        .truncate(),
                ),
        )
}

fn signatures(state: &State, document: &Document, kit: &Kit) -> El {
    let mut list = section("Signatures", kit).key("signatures");
    for (number, field) in document.fields.iter().enumerate() {
        list = list.child(field_row(number, field, kit));
    }
    if state.is_drawing {
        return list.child(
            line(
                &theme::PLUS,
                kit.c.icon_accent,
                "Draw the box on the page",
                kit,
            )
            .fill(theme::accent().alpha(0.12)),
        );
    }
    list.child(
        action(
            line(
                &theme::PLUS,
                kit.c.icon_muted,
                "Sign in a different place",
                kit,
            ),
            kit,
        )
        .key("draw")
        .label("Sign in a different place")
        .on_press(|state: &mut State| {
            state.is_drawing = true;
            state.drawn = None;
        }),
    )
}

/// A field with no visible box in the PDF has only this row, so the row must also sign.
fn field_row(number: usize, field: &SignatureField, kit: &Kit) -> El {
    let (glyph, color, label, status, font, status_color) = if field.signed {
        (
            &theme::SIGNED,
            kit.c.success.icon,
            format!("Show {}", field.name),
            "Signed",
            kit.ty.text_xsmall,
            kit.c.text_muted,
        )
    } else {
        (
            &theme::EMPTY,
            kit.c.icon_muted,
            format!("Sign {}", field.name),
            "Sign",
            kit.ty.text_xsmall_medium,
            kit.c.text_accent,
        )
    };
    let row =
        line(glyph, color, &field.name, kit).child(text(status).font(font).color(status_color));
    action(row, kit)
        .key(field_row_key(number))
        .label(label)
        .on_press(move |state: &mut State, tx: &mut Tx| state.select_field(number, tx))
}

fn line(glyph: &'static Icon, color: Color, label: &str, kit: &Kit) -> El {
    row()
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(kit.radius.md)
        .child(icon(glyph, 16.0).color(color).a11y_hidden())
        .child(
            text(label)
                .font(kit.ty.ui)
                .color(kit.c.text_base)
                .truncate()
                .shrink()
                .grow(1.0),
        )
}

fn action(row: El, kit: &Kit) -> El {
    row.hover(kit.c.hover)
        .press(kit.c.pressed)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .cursor(Cursor::Pointer)
        .role("button")
        .focusable(true)
}
