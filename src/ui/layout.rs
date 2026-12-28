//! Decides where panels go. Everything adapts to the terminal's size: panels
//! that would be too small to read give their space to more important ones.

use crate::config::Panel;
use crate::term::buffer::Rect;

pub struct Layout {
    pub header: Rect,
    pub footer: Rect,
    pub panels: Vec<(Panel, Rect)>,
}

const MIN_PANEL_H: u16 = 5;
const MIN_PROC_H: u16 = 6;

/// `wanted` gives the height at which a panel of some width shows everything.
pub fn compute(
    area: Rect,
    shown: &[Panel],
    zoom: Option<Panel>,
    wanted: &dyn Fn(Panel, u16) -> u16,
) -> Layout {
    let (header, rest) = area.split_top(if area.h >= 8 { 1 } else { 0 });
    let footer_h = if area.h >= 12 { 1 } else { 0 };
    let (body, footer) = rest.split_top(rest.h - footer_h.min(rest.h));

    if let Some(p) = zoom {
        return Layout { header, footer, panels: vec![(p, body)] };
    }
    let has = |p: Panel| shown.contains(&p);
    let top: Vec<Panel> = [Panel::Cpu, Panel::Gpu].into_iter().filter(|p| has(*p)).collect();
    let side: Vec<Panel> =
        [Panel::Mem, Panel::Power, Panel::Net, Panel::Disk].into_iter().filter(|p| has(*p)).collect();
    let mut panels = Vec::new();
    let mut body = body;

    // CPU and GPU across the top.
    let others = has(Panel::Proc) || !side.is_empty();
    if !top.is_empty() {
        let h = match others {
            false => body.h,
            true if body.h < MIN_PROC_H + 5 => 0,
            true => (body.h as u32 * 32 / 100).clamp(7, 17) as u16,
        };
        let (band, rest) = body.split_top(h);
        body = rest;
        if !band.is_empty() {
            match top[..] {
                [a, b] if band.w >= 60 => {
                    let (l, r) = band.split_left((band.w as u32 * 60 / 100) as u16);
                    panels.extend([(a, l), (b, r)]);
                }
                [a, ..] => panels.push((a, band)),
                [] => {}
            }
        }
    }

    if !has(Panel::Proc) {
        panels.extend(tile(body, &side, 34, wanted));
    } else if side.is_empty() || body.h < MIN_PANEL_H {
        panels.push((Panel::Proc, body));
    } else if body.w >= 108 {
        // Room for two columns: the small panels beside the processes.
        let w = (body.w as u32 * 42 / 100).clamp(38, 104) as u16;
        let (left, right) = body.split_left(w);
        panels.extend(tile(left, &side, 34, wanted));
        panels.push((Panel::Proc, right));
    } else {
        let h = if body.h >= MIN_PROC_H + 6 { (body.h / 3).clamp(6, 9) } else { 0 };
        let (strip, rest) = body.split_top(h);
        if !strip.is_empty() {
            panels.extend(tile(strip, &side, 26, wanted));
        }
        panels.push((Panel::Proc, rest));
    }
    panels.retain(|(_, r)| !r.is_empty());
    Layout { header, footer, panels }
}

/// Fill `area` with a grid, dropping the last panels if they'd be too short.
fn tile(area: Rect, panels: &[Panel], min_w: u16, wanted: &dyn Fn(Panel, u16) -> u16) -> Vec<(Panel, Rect)> {
    let mut panels = panels;
    while !panels.is_empty() {
        let cols = (area.w / min_w).clamp(1, panels.len() as u16);
        let rows = (panels.len() as u16).div_ceil(cols);
        if area.h / rows < MIN_PANEL_H && panels.len() > 1 {
            panels = &panels[..panels.len() - 1];
            continue;
        }
        let row_wants = panels
            .chunks(cols as usize)
            .map(|c| c.iter().map(|p| wanted(*p, area.w / c.len() as u16)).max().unwrap_or(0));
        let heights = share(area.h, &row_wants.collect::<Vec<_>>());
        let mut out = Vec::new();
        let mut y0 = area.y;
        for (chunk, h) in panels.chunks(cols as usize).zip(heights) {
            let y1 = y0 + h;
            let n = chunk.len() as u32;
            for (i, p) in chunk.iter().enumerate() {
                let x = |c: u32| area.x + (area.w as u32 * c / n) as u16;
                let (x0, x1) = (x(i as u32), x(i as u32 + 1));
                out.push((*p, Rect::new(x0, y0, x1 - x0, h)));
            }
            y0 = y1;
        }
        return out;
    }
    Vec::new()
}

/// Split `total` so that every row gets the minimum, then what it wants as far
/// as that goes, then an equal part of the rest.
fn share(total: u16, wants: &[u16]) -> Vec<u16> {
    let mut out = vec![MIN_PANEL_H; wants.len()];
    if wants.len() == 1 {
        return vec![total];
    }
    let mut left = total - MIN_PANEL_H * wants.len() as u16;
    while left > 0 {
        let before = left;
        for (h, want) in out.iter_mut().zip(wants) {
            if left > 0 && *h < *want {
                *h += 1;
                left -= 1;
            }
        }
        if left == before {
            break;
        }
    }
    let n = wants.len() as u16;
    out.iter_mut().enumerate().for_each(|(i, h)| *h += left / n + ((i as u16) < left % n) as u16);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wants(p: Panel, _: u16) -> u16 {
        4 + p as u16 * 2
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    #[test]
    fn panels_stay_inside_and_never_overlap() {
        for w in (1..260).step_by(7) {
            for h in 1..90 {
                // Every combination of panels.
                for mask in 0u32..128 {
                    if mask % 5 != (w as u32 + h as u32) % 5 {
                        continue;
                    }
                    let shown: Vec<Panel> = Panel::ALL
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| mask >> i & 1 == 1)
                        .map(|(_, p)| p)
                        .collect();
                    let area = Rect::new(0, 0, w, h);
                    let l = compute(area, &shown, None, &wants);
                    let mut rects: Vec<Rect> = l.panels.iter().map(|(_, r)| *r).collect();
                    rects.extend([l.header, l.footer].into_iter().filter(|r| !r.is_empty()));
                    for (i, a) in rects.iter().enumerate() {
                        assert!(a.right() <= w && a.bottom() <= h, "{w}x{h} {a:?}");
                        assert!(rects[i + 1..].iter().all(|b| !overlap(*a, *b)), "{w}x{h} {rects:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn common_sizes_show_what_they_should() {
        let at = |w, h| -> Vec<Panel> {
            compute(Rect::new(0, 0, w, h), &Panel::ALL, None, &wants).panels.iter().map(|(p, _)| *p).collect()
        };
        assert_eq!(at(80, 24), [Panel::Cpu, Panel::Gpu, Panel::Mem, Panel::Power, Panel::Net, Panel::Proc]);
        assert_eq!(at(160, 48).len(), 7);
        assert_eq!(at(120, 40).len(), 7);
        assert!(at(40, 10).contains(&Panel::Proc));
    }
}
