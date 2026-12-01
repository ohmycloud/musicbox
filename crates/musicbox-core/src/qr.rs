use qrcode::{Color, QrCode};

use crate::error::{CoreError, Result};

/// Renders a QR code compactly using Unicode half-block characters (`▀`, `▄`, `█`, ` `).
/// Two vertical QR rows fit into one terminal line, matching `qrcode.print_ascii(invert=True)`.
pub fn render_qr_ascii(data: &str) -> Result<String> {
    let code = QrCode::new(data.as_bytes())
        .map_err(|e| CoreError::Api(format!("QR generation failed: {e}")))?;
    let width = code.width();
    let border: usize = 2;
    let total = width + border * 2;

    let is_dark = |x: usize, y: usize| -> bool {
        if x < border || y < border || x >= width + border || y >= width + border {
            false
        } else {
            code[(x - border, y - border)] == Color::Dark
        }
    };

    let mut lines = Vec::new();
    let mut y = 0;
    while y < total {
        let mut line = String::with_capacity(total * 3);
        for x in 0..total {
            // Invert so light background is bright block in dark terminals (scan-friendly)
            let top_light = !is_dark(x, y);
            let bot_light = if y + 1 < total {
                !is_dark(x, y + 1)
            } else {
                true
            };
            let ch = match (top_light, bot_light) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            line.push(ch);
        }
        lines.push(line);
        y += 2;
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_qr_ascii_non_empty() {
        let qr = render_qr_ascii("https://music.163.com/login?codekey=testkey").unwrap();
        assert!(qr.lines().count() >= 10);
        assert!(qr.contains('█'));
    }
}
