use halo_menu::{MenuState, lobby::view::{draw_frontend, Draw}};
use pack_format::ui_pack::{parse_ui_header, ui_font_glyphs, UI_FONT_FIRST_CHAR};

pub fn check_layout(m: &MenuState, pack: Option<&[u8]>) {
    let mut lines = Vec::new();
    let mut panels = Vec::new();
    let mut thumbs = Vec::new();
    let mut highlights = 0;
    draw_frontend(m, |item| {
        let (x, y, large, label) = match item {
            Draw::Header(label) => (0, 16, true, label),
            Draw::Text(x, y, _, label) => (x, y, false, label),
            Draw::Column(x, y, width, _, label) => {
                let label = halo_menu::lobby::view::fit_column(label, width, |s| {
                    if let Some(bytes) = pack {
                        let desc = &parse_ui_header(bytes).unwrap().fonts[1];
                        let glyphs = ui_font_glyphs(bytes, desc).unwrap();
                        s.chars().map(|ch| {
                            if ch.is_ascii() {
                                glyphs[(ch as u8 - UI_FONT_FIRST_CHAR) as usize].advance as i16
                            } else {
                                12
                            }
                        }).sum()
                    } else { 8 * s.chars().count() as i16 }
                });
                (x, y, false, label)
            }
            Draw::ChatLine(x, y, width, _, sender, body) => {
                let measure = |s: &str| {
                    if let Some(bytes) = pack {
                        let desc = &parse_ui_header(bytes).unwrap().fonts[1];
                        let glyphs = ui_font_glyphs(bytes, desc).unwrap();
                        s.chars().map(|ch| {
                            if ch.is_ascii() {
                                glyphs[(ch as u8 - UI_FONT_FIRST_CHAR) as usize].advance as i16
                            } else {
                                12
                            }
                        }).sum()
                    } else { 8 * s.chars().count() as i16 }
                };
                let full = format!("{sender}: {body}");
                let fitted = halo_menu::lobby::view::fit_column(&full, width, measure);
                let rw = measure(fitted);
                let right = x + rw;
                let (top, bottom) = if let Some(bytes) = pack {
                    let desc = &parse_ui_header(bytes).unwrap().fonts[1];
                    let glyphs = ui_font_glyphs(bytes, desc).unwrap();
                    let (mut lo, mut hi) = (272i16, 0i16);
                    for ch in fitted.chars() {
                        if ch.is_ascii() {
                            let g = glyphs[(ch as u8 - UI_FONT_FIRST_CHAR) as usize];
                            if g.h > 0 && g.w > 0 {
                                let gy = y + desc.ascent - g.oy as i16;
                                lo = lo.min(gy);
                                hi = hi.max(gy + g.h as i16 + 1);
                            }
                        } else {
                            lo = lo.min(y);
                            hi = hi.max(y + 13);
                        }
                    }
                    (lo, hi)
                } else {
                    (y, y + 8)
                };
                assert!(x >= 0 && right <= 480 && top >= 0 && bottom <= 272, "off-screen chat {fitted}");
                assert!(panels.iter().any(|&(l, t, r, b)| x >= l && y >= t && right <= r && bottom <= b),
                        "chat outside panel: {fitted} at {x}..{right}, {top}..{bottom}");
                for &(a, t, b, h, ref other) in &lines {
                    assert!(right <= a || x >= b || bottom <= t || top >= h, "{fitted} overlaps {other}");
                }
                lines.push((x, top, right, bottom, fitted.to_owned()));
                return;
            }
            Draw::MapThumb(x, y, r, b, _) => {
                assert!(0 <= x && x < r && r <= 480 && 0 <= y && y < b && b <= 272);
                assert!(panels.iter().any(|&(l, t, pr, pb)| x >= l && y >= t && r <= pr && b <= pb),
                        "map thumb outside panel: {x}..{r}, {y}..{b}");
                for &(a, t, lr, lb, ref other) in &lines {
                    assert!(r <= a || x >= lr || b <= t || y >= lb, "map thumb overlaps {other}");
                }
                thumbs.push((x, y, r, b));
                return;
            }
            Draw::Emblem(cx, cy, _, _) => {
                let (x, y, r, b) = (cx - 5, cy - 5, cx + 5, cy + 5);
                assert!(0 <= x && x < r && r <= 480 && 0 <= y && y < b && b <= 272);
                assert!(panels.iter().any(|&(l, t, pr, pb)| x >= l && y >= t && r <= pr && b <= pb),
                        "emblem outside panel: {x}..{r}, {y}..{b}");
                return;
            }
            Draw::LockIcon(x, y) => {
                let (r, b) = (x + 9, y + 10);
                assert!(0 <= x && r <= 480 && 0 <= y && b <= 272);
                assert!(panels.iter().any(|&(l, t, pr, pb)| x >= l && y >= t && r <= pr && b <= pb),
                        "lock icon outside panel: {x}..{r}, {y}..{b}");
                return;
            }
            Draw::ScrollBar { x, y0, y1, offset, visible, total } => {
                assert!(0 <= x && x + 5 <= 480 && 0 <= y0 && y0 < y1 && y1 <= 272);
                assert!(total > visible && (offset as u32) <= (total - visible) as u32);
                assert!(panels.iter().any(|&(l, t, pr, pb)| x >= l && y0 >= t && x + 5 <= pr && y1 <= pb),
                        "scrollbar outside panel: {x}..{}, {y0}..{y1}", x + 5);
                return;
            }
            Draw::Panel(x, y, r, b) | Draw::Focus(x, y, r, b) => {
                assert!(0 <= x && x < r && r <= 480 && 0 <= y && y < b && b <= 272);
                if matches!(item, Draw::Focus(..)) {
                    highlights += 1;
                    assert!(panels.iter().any(|&(l,t,w,h)| x >= l && y >= t && r <= w && b <= h));
                } else {
                    panels.push((x,y,r,b));
                }
                return;
            }
            Draw::Spinner { cx, cy, radius } => {
                assert!(radius > 0 && cx - radius >= 0 && cx + radius <= 480 && cy - radius >= 0 && cy + radius <= 272);
                return;
            }
            Draw::StepBar { x, y, w, active, total } => {
                assert!(total > 0 && active < total && x >= 0 && x + w <= 480 && y >= 0 && y < 272);
                return;
            }
        };
        assert!(label.chars().count() <= 60);
        let (width, top, bottom) = if let Some(bytes) = pack {
            let desc = &parse_ui_header(bytes).unwrap().fonts[if large { 0 } else { 1 }];
            let glyphs = ui_font_glyphs(bytes, desc).unwrap();
            let (mut w, mut lo, mut hi) = (0i16, 272i16, 0i16);
            for ch in label.chars() {
                if ch.is_ascii() {
                    let g = glyphs[(ch as u8 - UI_FONT_FIRST_CHAR) as usize];
                    if g.h > 0 && g.w > 0 {
                        let gy = y + desc.ascent - g.oy as i16;
                        lo = lo.min(gy);
                        hi = hi.max(gy + g.h as i16 + 1);
                    }
                    w += g.advance as i16;
                } else {
                    lo = lo.min(y);
                    hi = hi.max(y + if large { 18 } else { 13 });
                    w += if large { 16 } else { 12 };
                }
            }
            (w, lo, hi)
        } else {
            (8 * label.chars().count() as i16, y, y + 8)
        };
        let x = if large { ((480 - width) / 2).max(28) } else { x };
        let right = x + width;
        assert!(x >= 0 && right <= 480 && top >= 0 && bottom <= 272, "off-screen {label}");
        if !large && y < 240 {
            assert!(panels.iter().any(|&(l,t,r,b)| x >= l && y >= t && right <= r && y < b),
                    "outside panel: {label} at {x}..{right}");
        }
        for &(a, t, b, h, ref other) in &lines {
            assert!(right <= a || x >= b || bottom <= t || top >= h, "{label} overlaps {other}");
        }
        for &(tx, ty, tr, tb) in &thumbs {
            assert!(right <= tx || x >= tr || bottom <= ty || top >= tb, "{label} overlaps map thumb");
        }
        lines.push((x, top, right, bottom, label.to_owned()));
    });
    assert_eq!(highlights, 1);
}
