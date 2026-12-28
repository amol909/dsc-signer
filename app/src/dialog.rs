//! The sign popover, beside the field: select the signer, enter the PIN, sign.

use dsc_signer::signer::Signer;
use dsc_signer::token::types::PinState;
use rune::{Color, Cursor, El, FileDialogOptions, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit_core::{
    Button, ButtonVariant, Callout, Checkbox, ControlSize, Field, Kit, Placement, Popover, Spinner,
    TextInput,
};

use crate::state::{PIN_KEY, SignDialog, State, Unsaved, signer_id, validity};
use crate::theme::{self, avatar};

pub const WIDTH: f32 = 340.0;
/// More signers than this scroll.
const MAX_LIST_HEIGHT: f32 = 232.0;
const NOT_SAVED: &str = "Signed, but not saved";

/// `anchor` is the key of the element that the popover points to.
pub fn add(state: &State, anchor: Option<(String, Placement)>, kit: &Kit, layers: &mut Vec<El>) {
    let (Some(dialog), Some((anchor, placement))) = (&state.dialog, anchor) else {
        return;
    };
    let mut parts = Vec::new();
    let mut popover = Popover::new("sign")
        .open(true)
        .anchor_key(anchor)
        .placement(placement)
        .arrow(true)
        .gutter(4.0)
        .width(WIDTH)
        .shadows(kit.elevation.floating.clone())
        .child(body(state, dialog, kit))
        .on_close(close);
    // A title also adds an X button, but a signed PDF that is not saved needs a decision.
    popover = if dialog.unsaved.is_some() {
        popover.label(NOT_SAVED)
    } else {
        popover.title(title(state))
    };
    popover.build_overlay(kit, &mut parts);
    // The last part is the popover itself. As a modal it also blocks the page for screen
    // readers, which the kit's own layer behind the popover does not do.
    if let Some(popover) = parts.pop() {
        layers.push(popover.modal(true, close));
    }
}

fn close(state: &mut State) {
    // The user cannot stop a signature that the token already makes, and an accidental click
    // must not remove a signed PDF that is not saved.
    if !state.is_signing() {
        state.close_dialog();
    }
}

fn title(state: &State) -> String {
    match state.selected_signer() {
        Some(signer) => format!("Sign as {}", signer.certificate.name),
        None if state.usable_signers().next().is_none() => "Connect your DSC token".into(),
        None => "Select who signs".into(),
    }
}

fn body(state: &State, dialog: &SignDialog, kit: &Kit) -> El {
    if let Some(unsaved) = &dialog.unsaved {
        return save_again(unsaved, kit);
    }
    let mut body = col().w_full().gap(12.0);
    let selected = state.selected_signer().map(signer_id);
    let usable = state.usable_signers().count();

    // One usable token needs no list, because the title shows the name.
    if usable > 1 || usable < state.signers.len() {
        let mut list = col().w_full().gap(6.0).role("radiogroup").label("Signer");
        for signer in &state.signers {
            let is_selected = selected.as_ref() == Some(&signer_id(signer));
            list = list.child(signer_choice(signer, is_selected, dialog.signing, kit));
        }
        if state.signers.len() > 3 {
            list = col()
                .key("signers")
                .w_full()
                .h(MAX_LIST_HEIGHT)
                .scroll(ScrollSpec::default())
                .child(list);
        }
        body = body.child(list);
    }
    if usable == 0 && !dialog.signing {
        return body.child(
            row()
                .key("connect")
                .gap(10.0)
                .items_center()
                .child(Spinner::new().build(kit))
                .child(
                    text("The app finds the token automatically.")
                        .font(kit.ty.ui)
                        .color(kit.c.text_muted),
                ),
        );
    }
    if selected.is_none() {
        return body;
    }

    if state.is_final_try() && !dialog.signing {
        body = body.child(
            Callout::danger()
                .title("This is the last try")
                .description("One more wrong PIN locks the token. Continue only if you are sure.")
                .role("alert")
                .build(kit),
        );
    }
    body.child(
        Field::new()
            .label("Token PIN")
            .error_opt(dialog.error.clone())
            .control(
                TextInput::new(state.pin.as_secure_edit())
                    .secure()
                    .large()
                    .width(None)
                    .label("Token PIN")
                    .invalid(dialog.error.is_some())
                    .disabled(dialog.signing)
                    .autofocus()
                    .on_edit(|state: &mut State| state.pin.as_secure_edit_mut())
                    .on_submit(|state: &mut State, tx| {
                        // Return must not use the last try by accident.
                        if !state.is_final_try() {
                            state.sign(tx);
                        }
                    })
                    .build(kit)
                    .key(PIN_KEY),
            )
            .build(kit)
            // A new signer gets a new field, so the focus moves to it.
            .key(format!("pin-{}", selected.map_or(String::new(), |id| id.0))),
    )
    .child(
        Checkbox::new(state.has_ltv)
            .label("Add long-term validation (LTV)")
            .description("Asks the CA online if your certificate is valid. Makes the file larger.")
            .wrap()
            .disabled(dialog.signing)
            .on_toggle_tx(State::toggle_ltv)
            .build(kit)
            .key("ltv"),
    )
    .child(sign_button(state, dialog, kit))
}

/// The signed PDF is in memory only, so the user selects a folder or removes it.
fn save_again(unsaved: &Unsaved, kit: &Kit) -> El {
    let is_saving = unsaved.is_saving();
    let (label, variant) = if is_saving {
        ("Saving…", ButtonVariant::Loading)
    } else {
        ("Choose a folder", ButtonVariant::Submit)
    };
    col()
        .w_full()
        .gap(12.0)
        .child(
            text(NOT_SAVED)
                .font(kit.ty.ui_medium)
                .color(kit.c.text_base),
        )
        .child(
            Callout::danger()
                .title(unsaved.error.clone())
                .description("Save it in a different folder. You do not have to sign again.")
                .role("alert")
                .build(kit),
        )
        .child(
            Button::new(label)
                .variant(variant)
                .control_size(ControlSize::Large)
                .disabled(is_saving)
                .on_press(|_: &mut State, tx: &mut Tx| {
                    let options = FileDialogOptions {
                        title: "Save the signed PDF in".into(),
                        ..Default::default()
                    };
                    tx.open_folder(options, |state: &mut State, answer, _| match answer {
                        Ok(Some(folder)) => state.save_in(folder),
                        Ok(None) => {}
                        Err(error) => {
                            state.open_error =
                                Some(format!("The app cannot show the folder list: {error}"));
                        }
                    });
                })
                .build(kit)
                .key("save-folder")
                .w_full(),
        )
        .child(
            Button::new("Discard the signed copy")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Large)
                .disabled(is_saving)
                .on_press(|state: &mut State, _: &mut Tx| state.close_dialog())
                .build(kit)
                .key("discard")
                .w_full(),
        )
}

fn signer_choice(signer: &Signer, is_selected: bool, is_disabled: bool, kit: &Kit) -> El {
    let id = signer_id(signer);
    let is_locked = signer.pin_state == PinState::Locked;
    let is_usable = signer.is_valid && !is_locked;
    let (status, status_color) = if is_locked {
        let help = "The token is locked. Contact the company that issued it.";
        (help.into(), kit.c.danger.icon)
    } else if is_usable {
        (validity(signer), kit.c.text_muted)
    } else {
        (validity(signer), kit.c.danger.icon)
    };
    let (line, mark) = if is_selected {
        (
            theme::accent(),
            el().size(18.0, 18.0)
                .center()
                .radius(9.0)
                .fill(theme::accent())
                .child(icon(&theme::CHECK, 12.0).color(Color::WHITE)),
        )
    } else {
        (
            kit.c.border_base,
            el().size(18.0, 18.0)
                .radius(9.0)
                .border(1.25, kit.c.border_strong),
        )
    };
    let choice = row()
        .key(format!("signer-{}", signer.token_serial))
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .items_center()
        .radius(kit.radius.lg)
        .border(1.0, line)
        .role("radio")
        .label(signer.certificate.name.clone())
        .checked(is_selected)
        .disabled(is_disabled || !is_usable)
        .child(avatar(&signer.certificate.name, 30.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(signer.certificate.name.clone())
                        .font(kit.ty.ui_medium.lh(18.0))
                        .color(kit.c.text_base)
                        .truncate(),
                )
                .child(
                    text(status)
                        .font(kit.ty.text_xsmall)
                        .color(status_color)
                        .wrap(),
                ),
        );
    if !is_usable {
        return choice;
    }
    let choice = choice.child(mark.a11y_hidden());
    let choice = if is_selected {
        choice.fill(theme::accent().alpha(0.08))
    } else {
        choice
    };
    if is_disabled {
        return choice;
    }
    choice
        .hover(kit.c.hover)
        .focus_ring(2.0, 2.0, theme::accent())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .on_press(move |state: &mut State, tx: &mut Tx| state.select_signer(id.clone(), tx))
}

fn sign_button(state: &State, dialog: &SignDialog, kit: &Kit) -> El {
    let (label, variant) = if dialog.signing {
        ("Signing…", ButtonVariant::Loading)
    } else if state.is_final_try() {
        ("Use the last try", ButtonVariant::Danger)
    } else {
        ("Sign", ButtonVariant::Submit)
    };
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Large)
        .disabled(dialog.signing)
        .on_press(State::sign)
        .build(kit)
        .key("sign-now")
        .w_full()
}
