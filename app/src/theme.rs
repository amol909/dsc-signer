//! The colors, type and icons of the window.

use rune::{Color, El, Icon, Shadow, TextStyle, row, text};
use rune_kit_core::{CheckboxColors, Kit};

/// The icons share one 16-point grid and one line width.
macro_rules! icons {
    ($($name:ident $body:literal)*) => {
        $(pub static $name: Icon = Icon {
            name: concat!("dsc-", stringify!($name)),
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>",
            ),
        };)*
    };
}

icons! {
    TOKEN r#"<rect x="4" y="5.75" width="8" height="8.5" rx="2"/><path d="M5.25 5.75V2.75C5.25 2.2 5.7 1.75 6.25 1.75H9.75C10.3 1.75 10.75 2.2 10.75 2.75V5.75M7.1 3.7V3.75M8.9 3.7V3.75M6.75 11.5H9.25"/>"#
    FILE r#"<path d="M9 1.75H4.75C3.9 1.75 3.25 2.4 3.25 3.25V12.75C3.25 13.6 3.9 14.25 4.75 14.25H11.25C12.1 14.25 12.75 13.6 12.75 12.75V5.5L9 1.75Z"/><path d="M9 1.75V5.5H12.75"/>"#
    FOLDER r#"<path d="M1.75 11.75V4.25C1.75 3.4 2.4 2.75 3.25 2.75H5.9L7.6 4.75H12.75C13.6 4.75 14.25 5.4 14.25 6.25V11.75C14.25 12.6 13.6 13.25 12.75 13.25H3.25C2.4 13.25 1.75 12.6 1.75 11.75Z"/>"#
    PEN r#"<path d="M10.6 2.9C11.25 2.25 12.3 2.25 12.95 2.9C13.6 3.55 13.6 4.6 12.95 5.25L5.5 12.7L2.5 13.4L3.2 10.4L10.6 2.9Z"/><path d="M9.25 4.25L11.6 6.6"/>"#
    PLUS r#"<path d="M8 3.25V12.75M3.25 8H12.75"/>"#
    MINUS r#"<path d="M3.25 8H12.75"/>"#
    EMPTY r#"<circle cx="8" cy="8" r="5.75" stroke-dasharray="2 2.515"/>"#
    SIGNED r#"<circle cx="8" cy="8" r="5.75"/><path d="M5.5 8.25L7.2 9.9L10.5 6.4"/>"#
    CHECK r#"<path d="M3.5 8.5L6.5 11.5L12.5 4.9"/>"#
}

/// A handwritten line, for the picture on the first screen.
pub static SIGNATURE: Icon = Icon {
    name: "dsc-signature",
    view: 48.0,
    body: r#"<path d="M4 29C9 19 15 10 18 13C21 16 10 34 14 35C18 36 21 22 25 23C28 24 22 33 26 33C30 33 30 26 33 26C35 26 34 31 37 31C40 31 41 29 44 28" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn rgb(hex: u32) -> Color {
    Color::srgb_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The accent on the page, which is always white.
pub fn accent() -> Color {
    rgb(0x5e6ad2)
}

pub fn red() -> Color {
    rgb(0xe5484d)
}

pub fn kit(dark: bool) -> Kit {
    let mut kit = Kit::neutral(dark);
    let (window, canvas, panel, raised, strong, muted, faint) = if dark {
        (
            0x090a0b, 0x0f1011, 0x131416, 0x1b1c1f, 0xf7f8f8, 0x9599a1, 0x70747c,
        )
    } else {
        (
            0xf4f4f6, 0xf8f8f9, 0xffffff, 0xffffff, 0x1c1d20, 0x666a72, 0x8b8f97,
        )
    };
    let ink = if dark { Color::WHITE } else { Color::BLACK };
    let line = ink.alpha(if dark { 0.08 } else { 0.09 });
    let accent_text = rgb(if dark { 0x9aa4f5 } else { 0x4a55bd });

    let c = &mut kit.c;
    c.page = rgb(window);
    c.bg_deep = rgb(canvas);
    c.bg_base = rgb(panel);
    c.layer_01 = rgb(raised);
    c.bg_button_neutral = if dark { rgb(0x222327) } else { rgb(raised) };
    c.surface_raised = rgb(raised);
    c.surface_raised_base = rgb(raised);
    // The main button of each screen has the accent color.
    c.bg_icon_button_contrast = accent();
    c.submit_highlight = Color::WHITE.alpha(0.08);
    c.submit_hover = Color::WHITE.alpha(0.1);
    c.submit_fg = Color::WHITE;
    c.submit_icon = Color::WHITE;
    c.bg_accent = accent();
    c.text_base = rgb(strong);
    c.text_strong = rgb(strong);
    c.text_muted = rgb(muted);
    c.text_faint = rgb(faint);
    c.text_accent = accent_text;
    c.icon_base = rgb(strong);
    c.icon_muted = rgb(muted);
    c.icon_faint = rgb(faint);
    c.icon_accent = accent_text;
    c.border_muted = line;
    c.border_base = line;
    c.border_weak = line;
    // The outline of a popover, at half strength.
    c.std_border = rgb(if dark { 0x4a4b51 } else { 0xc9cbd2 });
    c.border_strong = ink.alpha(0.16);
    c.border_focus = accent();
    c.border_active = accent();
    c.hover = ink.alpha(if dark { 0.055 } else { 0.045 });
    c.pressed = ink.alpha(if dark { 0.09 } else { 0.075 });
    c.scrim = Color::BLACK.alpha(if dark { 0.55 } else { 0.22 });
    c.success.icon = rgb(if dark { 0x4cb782 } else { 0x2f9e68 });
    c.danger.icon = rgb(if dark { 0xff6369 } else { 0xd13b40 });

    let shade =
        |light: f32, dark_value: f32| Color::BLACK.alpha(if dark { dark_value } else { light });
    let ring = Shadow {
        spread: 1.0,
        color: ink.alpha(if dark { 0.1 } else { 0.08 }),
        ..Shadow::default()
    };
    let drop = |y: f32, blur: f32, color: Color| Shadow {
        y,
        blur,
        color,
        ..Shadow::default()
    };
    let e = &mut kit.elevation;
    e.raised = vec![drop(1.0, 2.0, shade(0.05, 0.3)), ring];
    e.floating = vec![
        drop(2.0, 6.0, shade(0.06, 0.3)),
        drop(10.0, 28.0, shade(0.12, 0.5)),
        ring,
    ];
    e.overlay = vec![
        drop(4.0, 12.0, shade(0.08, 0.35)),
        drop(24.0, 64.0, shade(0.2, 0.65)),
        ring,
    ];
    e.button_neutral = vec![drop(1.0, 2.0, shade(0.05, 0.3)), ring];
    e.button_contrast = vec![
        drop(1.0, 2.0, shade(0.16, 0.4)),
        Shadow {
            y: 1.0,
            color: Color::WHITE.alpha(0.18),
            inset: true,
            ..Shadow::default()
        },
    ];
    kit.radius.md = 7.0;
    kit.radius.lg = 9.0;
    kit.radius.xl = 12.0;
    kit.metrics.checkbox = Some(CheckboxColors {
        fill: accent(),
        border: accent(),
        mark: Color::WHITE,
        unchecked_border: Some(kit.c.border_strong),
        ..CheckboxColors::kit(&kit)
    });
    kit
}

/// A title on an empty screen.
pub fn large_title() -> TextStyle {
    TextStyle {
        tracking: -0.3,
        ..TextStyle::new(19.0, 600.0).lh(26.0)
    }
}

/// The initials of a person, on a color that stays the same for that person.
pub fn avatar(name: &str, size: f32) -> El {
    const COLORS: [(u32, u32); 6] = [
        (0x7c87f0, 0x5560c8),
        (0x3fb6a8, 0x238478),
        (0xe58a5b, 0xc2603a),
        (0xc77bd6, 0x9a4fae),
        (0x5aa5e8, 0x3278bd),
        (0xd9738f, 0xb14a69),
    ];
    let sum = name.bytes().map(usize::from).sum::<usize>();
    let (top, bottom) = COLORS[sum % COLORS.len()];
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect();
    row()
        .size(size, size)
        .center()
        .radius(size * 0.28)
        .gradient(rgb(top), rgb(bottom))
        .a11y_hidden()
        .child(
            text(initials)
                .font(TextStyle::new(size * 0.38, 600.0))
                .color(Color::WHITE),
        )
}
