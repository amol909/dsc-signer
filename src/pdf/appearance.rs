use lopdf::{Object, Stream, dictionary};

const MARGIN: f32 = 3.0;
const MAX_FONT_SIZE: f32 = 10.0;
const LINE_HEIGHT: f32 = 1.25;

/// Makes the visible stamp. It fits the text to the box. `rotation` is the rotation of
/// the page in degrees. The stamp turns with it, so the reader sees upright text.
pub fn stamp(rect: [f32; 4], rotation: i64, lines: &[String]) -> Object {
    let (mut width, mut height) = (rect[2] - rect[0], rect[3] - rect[1]);
    // PDF readers move the result into `rect`, so the matrix needs no offset.
    let matrix: [i64; 6] = match rotation.rem_euclid(360) {
        90 => [0, 1, -1, 0, 0, 0],
        180 => [-1, 0, 0, -1, 0, 0],
        270 => [0, -1, 1, 0, 0, 0],
        _ => [1, 0, 0, 1, 0, 0],
    };
    if matrix[0] == 0 {
        std::mem::swap(&mut width, &mut height);
    }
    let lines: Vec<Vec<u8>> = lines.iter().map(|line| to_win_ansi(line)).collect();
    let longest = lines
        .iter()
        .map(|line| text_width(line))
        .fold(1.0, f32::max);
    let size = MAX_FONT_SIZE
        .min((width - 2.0 * MARGIN) / longest)
        .min((height - 2.0 * MARGIN) / (lines.len() as f32 * LINE_HEIGHT))
        .max(1.0);

    let mut content = format!(
        "q BT /F1 {size:.2} Tf {:.2} TL {MARGIN} {:.2} Td\n",
        size * LINE_HEIGHT,
        height - MARGIN - size
    );
    for line in &lines {
        let hex: String = line.iter().map(|byte| format!("{byte:02X}")).collect();
        content.push_str(&format!("<{hex}> Tj T*\n"));
    }
    content.push_str("ET Q");
    let content = content.into_bytes();

    Object::Stream(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Matrix" => matrix.map(Object::Integer).to_vec(),
            "Resources" => dictionary! {
                "Font" => dictionary! {
                    "F1" => dictionary! {
                        "Type" => "Font",
                        "Subtype" => "Type1",
                        "BaseFont" => "Helvetica",
                        "Encoding" => "WinAnsiEncoding",
                    },
                },
            },
            "Length" => content.len() as i64,
        },
        content,
    ))
}

/// Helvetica has no glyphs for Indian scripts, so other characters become `?`.
fn to_win_ansi(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| match c as u32 {
            code @ (0x20..=0x7E | 0xA0..=0xFF) => code as u8,
            _ => b'?',
        })
        .collect()
}

/// Approximate Helvetica width for size 1. The values are a little high, so text
/// stays in the box.
fn text_width(text: &[u8]) -> f32 {
    text.iter()
        .map(|byte| match byte {
            b'M' | b'W' | b'm' | b'@' | b'%' => 1.0,
            b'A'..=b'Z' | b'w' | 0xC0..=0xDF => 0.78,
            b' ' | b'.' | b',' | b':' | b'i' | b'l' | b'j' => 0.3,
            _ => 0.58,
        })
        .sum()
}
