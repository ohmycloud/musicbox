use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Truncates `s` so its terminal display width does not exceed `max_width`.
pub fn truncate_width(s: &str, max_width: usize) -> String {
    let mut width = 0;
    let mut out = String::new();
    for g in s.graphemes(true) {
        let gw = g.width();
        if width + gw > max_width {
            break;
        }
        out.push_str(g);
        width += gw;
    }
    out
}

/// Truncates (with ellipsis if needed) and right-pads with spaces to exact `target_width` display columns.
pub fn pad_to_width(s: &str, target_width: usize) -> String {
    if target_width == 0 {
        return String::new();
    }
    let w = s.width();
    let mut out = if w <= target_width {
        s.to_owned()
    } else if target_width >= 2 {
        let mut t = truncate_width(s, target_width - 1);
        t.push('…');
        t
    } else {
        truncate_width(s, target_width)
    };
    let cur_w = out.width();
    if cur_w < target_width {
        out.push_str(&" ".repeat(target_width - cur_w));
    }
    out
}

/// CJK-safe horizontal marquee scrolling matching `NEMbox/scrollstring.py`.
pub fn marquee_slice(text: &str, max_width: usize, elapsed_secs: f64) -> String {
    if max_width == 0 {
        return String::new();
    }
    if text.width() <= max_width {
        return text.to_owned();
    }
    let padded = format!("{text}   ");
    let graphemes: Vec<&str> = padded.graphemes(true).collect();
    if graphemes.is_empty() {
        return String::new();
    }
    let shift = ((elapsed_secs * 2.0) as usize) % graphemes.len();
    let mut rotated = String::new();
    for i in 0..graphemes.len() {
        rotated.push_str(graphemes[(shift + i) % graphemes.len()]);
    }
    truncate_width(&rotated, max_width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cjk_truncate_and_marquee() {
        let s = "周杰伦 - 晴天 (叶惠美)";
        let t = truncate_width(s, 8);
        assert!(t.width() <= 8);
        let m = marquee_slice(s, 10, 1.5);
        assert!(m.width() <= 10);
    }
}
