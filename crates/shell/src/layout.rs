//! Where the islands of one screen go.
use crate::state::State;
use crate::ui::Ctx;
use crate::views::bar;
use smooth_compose::painter::Shared;
use smooth_core::config::{Edge, Island};
use smooth_core::layout::{fit_apps, grow, row, Item, Placed};
use smooth_core::{rect, Rect};
use std::cmp::Ordering;

pub const GAP: f32 = 8.0;
pub const MARGIN: f32 = 8.0;
/// The strip kept free for the bar.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;

fn split_bar(order: &[Island]) -> bool {
    order.strip_suffix(&[Island::ShowDesktop]).unwrap_or(order).ends_with(&[Island::Status, Island::Pill])
}

fn align_edges(placed: &mut Vec<Placed<Island>>, width: f32, center: f32) {
    let is_right = |kind| matches!(kind, Island::Status | Island::Pill | Island::ShowDesktop);
    let on_left = |p: &Placed<Island>| p.kind != Island::Apps && !is_right(p.kind);
    let packed_left = MARGIN + placed.iter().filter(|p| on_left(p)).map(|p| p.w + GAP).sum::<f32>();
    let mut edge = width - MARGIN;
    for p in placed.iter_mut().rev().filter(|p| is_right(p.kind)) {
        p.x = edge - p.w;
        edge = p.x - GAP;
    }
    let app_left = placed.iter_mut().find(|p| p.kind == Island::Apps).and_then(|apps| {
        let centered = center - apps.w / 2.0;
        let app_left = if packed_left + apps.w <= edge + 0.01 { centered.max(packed_left) } else { centered };
        if app_left < MARGIN || app_left + apps.w > edge + 0.01 {
            return None;
        }
        apps.x = app_left;
        Some(app_left)
    });
    let left_limit = app_left.map_or(edge, |x| x - GAP);
    let mut x = MARGIN;
    placed.retain_mut(|p| {
        if is_right(p.kind) {
            return true;
        }
        if p.kind == Island::Apps {
            return app_left.is_some();
        }
        if x + p.w > left_limit {
            return false;
        }
        p.x = x;
        x += p.w + GAP;
        true
    });
    if let Some(app_left) = app_left {
        let (count, total) = placed.iter().filter(|p| on_left(p)).fold((0, 0.0), |(count, total), p| (count + 1, total + p.w));
        if count > 0 {
            let gap = (app_left - MARGIN - total) / count as f32;
            let mut x = MARGIN;
            for p in placed.iter_mut().filter(|p| on_left(p)) {
                p.x = x;
                x += p.w + gap;
            }
        }
    }
    placed.sort_by(|a, b| a.x.total_cmp(&b.x));
}

/// Places in units of the interface, on a screen of `w`×`h` such units. Fills in `ctx.apps`.
/// `grown`: an island that has turned into a panel of that size; the others make room for it.
pub fn islands(st: &State, sh: &Shared, ctx: &mut Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    let order = &st.cfg.bar.order;
    let split = split_bar(order);
    let mid = order.iter().position(|i| *i == Island::Pill).unwrap_or(0);
    let mut items: Vec<_> = order.iter().map(|i| Item { kind: *i, w: if *i == Island::Apps { 0.0 } else { bar::size(st, sh, *ctx, *i).0 } }).collect();
    // Keep the user's position in the order even when all favourite apps are closed.
    items.retain(|i| i.kind != Island::Tray || i.w > 0.0);
    // The apps take what the others leave.
    let n = st.tasks_on(ctx.monitor).len();
    loop {
        let others: f32 = items.iter().filter(|i| i.kind != Island::Apps).map(|i| i.w + GAP).sum();
        let least = 10.0 + bar::SLOT;
        let mut room = ctx.w - MARGIN * 2.0 - others;
        if split {
            // App slots may use the spare width to the right of the centered group.
            let right: f32 = items.iter().filter(|i| matches!(i.kind, Island::Status | Island::Pill | Island::ShowDesktop)).map(|i| i.w + GAP).sum();
            room = room.min(ctx.w - 2.0 * (MARGIN + right));
        }
        ctx.apps = fit_apps(n, bar::SLOT, least, room);
        let enough = if split { room >= least + if n > 0 { bar::SLOT } else { 0.0 } } else { ctx.apps >= n.min(4) && room >= least };
        if enough {
            break;
        }
        // Too tight: apps matter more than the widgets, and those furthest from the pill go first.
        let far = |i: &Item<Island>| order.iter().position(|o| *o == i.kind).unwrap_or(mid).abs_diff(mid);
        let Some(out) = items.iter().filter(|i| !i.kind.fixed()).max_by_key(|i| far(i)).map(|i| i.kind) else { break };
        items.retain(|i| i.kind != out);
    }
    for i in items.iter_mut().filter(|i| i.kind == Island::Apps) {
        i.w = bar::size(st, sh, *ctx, Island::Apps).0;
    }
    // At the end of the row, the desktop button gets the corner.
    let corner = items.pop_if(|i| i.kind == Island::ShowDesktop).map(|i| Placed { kind: i.kind, x: (ctx.w - MARGIN - i.w).floor(), w: i.w });
    let mut placed = row(&items, ctx.w, GAP);
    let corner = corner.filter(|c| {
        let left = if split { placed.first().map_or(0.0, |p| p.x - MARGIN) } else { 0.0 };
        let room = placed.last().is_none_or(|p| p.x + p.w + GAP - left <= c.x);
        if !room {
            items.push(Item { kind: c.kind, w: c.w });
            placed = row(&items, ctx.w, GAP);
        }
        room
    });
    // Keep a regular gap between the right-hand group and the desktop button.
    let width = if split { corner.map_or(ctx.w, |c| c.x + MARGIN - GAP) } else { ctx.w };
    if split {
        align_edges(&mut placed, width, ctx.w / 2.0);
    }
    if let Some((i, s)) = grown {
        // A panel stays over its island, and one from the side opens away from the pill.
        let at = order.iter().position(|o| *o == i).unwrap_or(mid);
        let hold = match at.cmp(&mid) {
            Ordering::Less => 1.0,
            Ordering::Equal => {
                if split {
                    1.0
                } else {
                    0.5
                }
            }
            Ordering::Greater => 0.0,
        };
        let panel_width = if s.0 + 2.0 * MARGIN <= width { width } else { ctx.w };
        placed = grow(&placed, i, s.0, hold, panel_width, GAP, MARGIN);
        if split {
            align_edges(&mut placed, panel_width, ctx.w / 2.0);
        }
    }
    // Like everything next to a panel, it leaves when there is no room for both.
    placed.extend(corner.filter(|c| placed.last().is_none_or(|p| p.x + p.w + GAP <= c.x)));
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    let line = if bottom { ctx.h - MARGIN - bar::PILL_H / 2.0 } else { MARGIN + bar::PILL_H / 2.0 };
    let place = |p: Placed<Island>| {
        let rest = if p.kind == Island::Pill { bar::PILL_H } else { bar::H };
        let h = match grown {
            Some((i, s)) if i == p.kind => s.1,
            _ if p.kind == Island::Pill => bar::pill_height(st),
            _ => bar::H,
        };
        // Panels grow away from the edge.
        (p.kind, rect(p.x, if bottom { line + rest / 2.0 - h } else { line - rest / 2.0 }, p.w, h))
    };
    placed.into_iter().map(place).collect()
}

/// Keep the whole row clear, even when a notification makes the pill taller.
pub fn popover(st: &State, ctx: Ctx, from: Rect, size: (f32, f32)) -> Rect {
    let gap = if st.cfg.bar.magnify { 16.0 } else { 10.0 };
    let inset = MARGIN + bar::pill_height(st) + gap;
    let w = size.0.min((ctx.w - 2.0 * MARGIN).max(1.0));
    let h = size.1.min((ctx.h - inset - MARGIN).max(1.0));
    let x = (from.cx() - w / 2.0).clamp(MARGIN, (ctx.w - w - MARGIN).max(MARGIN));
    let y = if st.cfg.bar.edge == Edge::Bottom { ctx.h - inset - h } else { inset };
    rect(x, y, w, h)
}

/// A panel of size `s` that floats next to `from`, away from the edge.
pub fn above(st: &State, ctx: Ctx, from: Rect, s: (f32, f32), gap: f32) -> Rect {
    let x = (from.cx() - s.0 / 2.0).clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN));
    let bottom = ctx.h - MARGIN - bar::PILL_H;
    let y = if st.cfg.bar.edge == Edge::Bottom { from.y.min(bottom + 3.0) - gap - s.1 } else { from.bottom().max(MARGIN + bar::PILL_H - 3.0) + gap };
    rect(x, y.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
/// A menu at a point: beside the pointer, or next to the bar, never off the screen.
pub fn at(st: &State, ctx: Ctx, x: f32, y: f32, s: (f32, f32)) -> Rect {
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    if if bottom { y > ctx.h - STRIP } else { y < STRIP } {
        return above(st, ctx, rect(x, if bottom { ctx.h - STRIP } else { STRIP }, 0.0, 0.0), s, 4.0);
    }
    let top = if y + s.1 > ctx.h - MARGIN { y - s.1 } else { y };
    rect(x.clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN)), top.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
pub fn middle(ctx: Ctx, s: (f32, f32)) -> Rect {
    rect(((ctx.w - s.0) / 2.0).round(), ((ctx.h - s.1) / 2.0 - 12.0).max(MARGIN).round(), s.0, s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    fn screen(w: f32, h: f32) -> (Ctx, State) {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        (Ctx { display_scale: 1.0, apps: 0, monitor: 0, w, h }, State::new(Default::default(), look))
    }
    fn shared() -> Shared {
        Gfx::fonts().unwrap()
    }
    #[test]
    fn github_bar_uses_the_compact_width_at_150_percent() {
        let (ctx, st) = screen(1920.0, 1080.0);
        let sh = shared();
        let full = bar::size(&st, &sh, ctx, Island::Github).0;
        let compact = bar::size(&st, &sh, Ctx { display_scale: 1.5, ..ctx }, Island::Github).0;
        assert_eq!(full - compact, 97.0);
    }
    #[test]
    fn tray_only_takes_space_for_visible_pins() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        let original = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.toggle_tray_pin("app:chat:1");
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        let mut icon = smooth_platform::tray::Icon::default();
        icon.pin_key = "app:chat:1".into();
        icon.image = Some(smooth_platform::image::Pixels { w: 1, h: 1, bgra: vec![255; 4] }.into());
        st.tray.push(icon);
        let shown = islands(&st, &sh, &mut ctx, None);
        assert!(shown.iter().any(|(i, r)| *i == Island::Tray && r.w > 0.0));
        st.tray[0].hidden = true;
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        st.tray[0].hidden = false;
        assert_eq!(islands(&st, &sh, &mut ctx, None), shown);
        for i in 2..=30 {
            let mut other = st.tray[0].clone();
            other.pin_key = format!("app:chat:{i}");
            st.cfg.bar.toggle_tray_pin(&other.pin_key);
            st.tray.push(other);
        }
        let width = bar::size(&st, &sh, ctx, Island::Tray).0;
        assert!(width > 42.0 && width <= ctx.w * 0.2);
    }

    #[test]
    fn neighbours_make_room_for_an_open_panel() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1440.0), (1366.0, 768.0), (1080.0, 1920.0)] {
            for grown in [None, Some((Island::Pill, (456.0, 700.0))), Some((Island::Status, (384.0, 500.0)))] {
                let (mut ctx, st) = screen(w, h);
                let v = islands(&st, &sh, &mut ctx, grown);
                assert!(v.iter().any(|i| i.0 == Island::Pill));
                if let Some((i, s)) = grown {
                    let r = v.iter().find(|x| x.0 == i).unwrap().1;
                    assert_eq!((r.w, r.h), s);
                }
                for (i, r) in &v {
                    assert!(r.x >= 0.0 && r.right() <= w && r.y >= 0.0 && r.bottom() <= h, "{i:?} {r:?} on {w}x{h}");
                }
            }
        }
    }
    #[test]
    fn trailing_status_and_pill_anchor_at_the_right_edge() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.order = vec![Island::Disk, Island::Gpu, Island::Apps, Island::Status, Island::Pill];
        for grown in [None, Some((Island::Pill, (456.0, 500.0))), Some((Island::Status, (384.0, 500.0)))] {
            let v = islands(&st, &sh, &mut ctx, grown);
            let left = &v[..v.len() - 2];
            let [(status, a), (pill, b)] = &v[v.len() - 2..] else { unreachable!() };
            assert_eq!((*status, *pill), (Island::Status, Island::Pill));
            assert_eq!(left[0].1.x, MARGIN);
            assert!(left.last().unwrap().1.right() + GAP < a.x);
            assert!((a.right() + GAP - b.x).abs() < 0.01);
            assert!((b.right() + MARGIN - ctx.w).abs() < 0.01);
        }
    }
    #[test]
    fn trailing_status_and_pill_sit_next_to_show_desktop() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.order = vec![Island::Disk, Island::Gpu, Island::Apps, Island::Status, Island::Pill, Island::ShowDesktop];
        for grown in [None, Some((Island::Pill, (456.0, 500.0))), Some((Island::Status, (384.0, 500.0)))] {
            let v = islands(&st, &sh, &mut ctx, grown);
            let [(status, a), (pill, b), (desktop, c)] = &v[v.len() - 3..] else { unreachable!() };
            assert_eq!((*status, *pill, *desktop), (Island::Status, Island::Pill, Island::ShowDesktop));
            assert_eq!(v[0].1.x, MARGIN);
            let apps = v.iter().find(|(kind, _)| *kind == Island::Apps).unwrap().1;
            assert_eq!(apps.cx(), ctx.w / 2.0);
            assert!(v.iter().filter(|(kind, _)| matches!(kind, Island::Disk | Island::Gpu)).all(|(_, r)| r.right() + GAP <= apps.x));
            let gaps: Vec<_> = v.windows(2).take_while(|pair| pair[0].0 != Island::Apps).map(|pair| pair[1].1.x - pair[0].1.right()).collect();
            assert!(gaps.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.01));
            assert!(apps.right() + GAP <= a.x);
            assert!((a.right() + GAP - b.x).abs() < 0.01);
            assert!((b.right() + GAP - c.x).abs() < 0.01);
            assert!((c.right() + MARGIN - ctx.w).abs() <= 1.0);
        }
    }
    #[test]
    fn more_app_slots_can_grow_right_without_moving_left_widgets() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.order = vec![Island::Disk, Island::Memory, Island::Cpu, Island::Gpu, Island::Github, Island::Apps, Island::Ai, Island::Status, Island::Pill, Island::ShowDesktop];
        let task = |i: usize| smooth_core::tasks::Task { id: i.to_string(), windows: vec![], pinned: true };
        st.tasks = (0..2).map(task).collect();
        let few = islands(&st, &sh, &mut ctx, None);
        let dock = |v: &[(Island, Rect)]| v.iter().find(|(kind, _)| *kind == Island::Apps).unwrap().1;
        assert_eq!(dock(&few).cx(), 960.0);
        st.tasks = (0..24).map(task).collect();
        let many = islands(&st, &sh, &mut ctx, None);
        let apps = dock(&many);
        let github = many.iter().find(|(kind, _)| *kind == Island::Github).unwrap().1;
        let status = many.iter().find(|(kind, _)| *kind == Island::Status).unwrap().1;
        assert!(apps.cx() > 960.0);
        assert!(ctx.apps > 2 && ctx.apps < 24);
        assert_eq!(many.len(), few.len());
        assert!(github.right() + GAP <= apps.x + 0.01);
        assert!(apps.right() + GAP <= status.x + 0.01);
    }
    #[test]
    fn popovers_clear_the_bar_on_both_edges() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (1366.0, 768.0), (800.0, 600.0), (540.0, 960.0)] {
            let (mut ctx, mut st) = screen(w, h);
            for edge in [Edge::Bottom, Edge::Top] {
                st.cfg.bar.edge = edge;
                let row = islands(&st, &sh, &mut ctx, None);
                for (_, from) in &row {
                    for size in [(640.0, 740.0), (800.0, 478.0), (384.0, 500.0)] {
                        let r = popover(&st, ctx, *from, size);
                        assert!(r.x >= MARGIN && r.right() <= w - MARGIN && r.y >= MARGIN && r.bottom() <= h - MARGIN, "{r:?} on {w}x{h}");
                        for (_, island) in &row {
                            match edge {
                                Edge::Bottom => assert!(r.bottom() + 10.0 <= island.y),
                                Edge::Top => assert!(r.y >= island.bottom() + 10.0),
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn start_and_search_center_over_the_app_island() {
        let (ctx, mut st) = screen(1920.0, 1080.0);
        let sh = shared();
        let mut ctx = ctx;
        for magnify in [false, true] {
            st.cfg.bar.magnify = magnify;
            let apps = islands(&st, &sh, &mut ctx, None).into_iter().find(|(i, _)| *i == Island::Apps).unwrap().1;
            for size in [(640.0, 615.0), (800.0, 478.0)] {
                let r = popover(&st, ctx, apps, size);
                assert_eq!((r.w, r.h), size);
                assert_eq!(r.cx(), apps.cx());
                assert!(r.bottom() < apps.y);
            }
        }
    }
    #[test]
    fn the_button_for_the_desktop_goes_to_the_corner() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1536.4, 864.0);
        let before = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.order.push(Island::ShowDesktop);
        let mut after = islands(&st, &sh, &mut ctx, None);
        let (i, r) = after.pop().unwrap();
        assert_eq!((i, r.w, r.h), (Island::ShowDesktop, bar::H, bar::H));
        assert!((ctx.w - MARGIN - 1.0..=ctx.w - MARGIN).contains(&r.right()));
        assert_eq!(after, before, "the others do not make room for it");
        // It gives way to a panel that needs its place.
        for (w, stays) in [(300.0, true), (1500.0, false)] {
            let v = islands(&st, &sh, &mut ctx, Some((Island::Pill, (w, 500.0))));
            assert_eq!(v.iter().any(|(i, _)| *i == Island::ShowDesktop), stays);
        }
        // Anywhere else, and without room to stand apart, it is one of the row.
        st.cfg.bar.order.rotate_right(1);
        let v = islands(&st, &sh, &mut ctx, None);
        assert_eq!((v[0].0, v[0].1.right() + GAP), (Island::ShowDesktop, v[1].1.x));
        st.cfg.bar.order.rotate_left(1);
        let w = before.last().unwrap().1.right() - before[0].1.x + 2.0 * MARGIN + GAP + bar::H;
        let v = islands(&st, &sh, &mut screen(w, 864.0).0, None);
        assert_eq!(v[v.len() - 2].1.right() + GAP, v[v.len() - 1].1.x);
    }
    #[test]
    fn a_full_bar_gives_up_widgets_before_apps() {
        let sh = shared();
        let mut st = screen(0.0, 0.0).1;
        // One that may stand apart from the row has a test of its own.
        st.cfg.bar.order = Island::ALL.iter().copied().filter(|i| *i != Island::ShowDesktop).collect();
        for w in [1920.0, 1366.0, 1080.0, 800.0] {
            let mut ctx = screen(w, 900.0).0;
            let v = islands(&st, &sh, &mut ctx, None);
            for must in [Island::Pill, Island::Status, Island::Apps] {
                assert!(v.iter().any(|i| i.0 == must), "{must:?} on {w}");
            }
            let (first, last) = (v[0].1, v[v.len() - 1].1);
            assert!(first.x >= MARGIN && (first.x - (w - last.right())).abs() <= 1.0, "{first:?} {last:?} on {w}");
        }
    }
    #[test]
    fn panels_and_menus_stay_on_the_screen() {
        let (ctx, st) = screen(1366.0, 768.0);
        for x in [0.0, 700.0, 1366.0] {
            let r = above(&st, ctx, rect(x, 720.0, 40.0, 40.0), (400.0, 600.0), 10.0);
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.y >= MARGIN && r.bottom() < 720.0);
            let r = at(&st, ctx, x, 767.0, (200.0, 300.0));
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.bottom() <= ctx.h);
        }
    }
}
