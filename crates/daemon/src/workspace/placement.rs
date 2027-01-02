//! 앱 창을 할당된 monitor 로 옮긴다.
//!
//! 앱의 목표 display 는 이 순서로 정한다.
//! 1. `[[monitors]].apps` 에 있고 그 monitor 가 연결돼 있으면 → 그 display (workspace 할당보다 우선).
//! 2. workspace 전환·앱 실행 시, 앱이 속한 활성 workspace 의 display.
//!    같은 앱이 다른 display 의 활성 workspace 에도 있으면 옮기지 않는다 (display 사이 왕복 방지).
//! 3. 그 밖에는 옮기지 않는다.
//!
//! floating 앱, 최소화·전체 화면 창, 표준 창이 아닌 창은 옮기지 않는다.
//! 목표를 정하는 규칙과 좌표 계산은 순수 함수이고, AX 로 실제로 옮기는 일은 [`move_app_windows`] 가 한다.

use std::collections::{HashMap, HashSet};

use changmoon_config::{Monitor, WorkspaceItem};

use super::display::{DisplayInfo, display_for_point};
use crate::sys::ax;
use crate::sys::skylight::{CgPoint, CgRect, CgSize};

/// 목표 display 를 정하는 데 필요한 상태.
pub struct Ctx<'a> {
    /// bundle id → 고정된 display uuid ([`pinned_apps`]).
    pub pins: &'a HashMap<String, String>,
    pub floating: &'a [String],
    pub items: &'a [WorkspaceItem],
    /// workspace 인덱스 → display uuid.
    pub ws_display: &'a [String],
    /// display uuid → 활성 workspace 인덱스.
    pub active: &'a HashMap<String, usize>,
}

impl Ctx<'_> {
    fn is_floating(&self, bid: &str) -> bool {
        self.floating.iter().any(|f| f == bid)
    }
}

/// `[[monitors]].apps` 를 bundle id → display uuid 로 편다. 연결 안 된 monitor 의 앱은 빠진다.
///
/// `monitor_display` 는 [`super::display::match_monitors`] 의 결과다.
pub fn pinned_apps(
    monitors: &[Monitor],
    monitor_display: &[Option<String>],
) -> HashMap<String, String> {
    monitors
        .iter()
        .zip(monitor_display)
        .filter_map(|(m, d)| d.as_ref().map(|d| (m, d)))
        .flat_map(|(m, d)| m.apps.iter().map(move |b| (b.clone(), d.clone())))
        .collect()
}

/// workspace `target_idx` 로 전환한 직후, 그 workspace 앱들의 (bundle id, 목표 display uuid).
pub fn switch_targets(ctx: &Ctx<'_>, target_idx: usize) -> Vec<(String, String)> {
    let Some(target) = ctx.items.get(target_idx) else {
        return Vec::new();
    };
    let Some(target_display) = ctx.ws_display.get(target_idx) else {
        return Vec::new();
    };
    // 다른 display 의 활성 workspace 에 속한 앱.
    let shared: HashSet<&str> = ctx
        .active
        .iter()
        .filter(|(d, _)| *d != target_display)
        .filter_map(|(_, &wi)| ctx.items.get(wi))
        .flat_map(|w| w.apps.iter().map(String::as_str))
        .collect();

    target
        .apps
        .iter()
        .filter(|b| !ctx.is_floating(b))
        .filter_map(|b| {
            if let Some(pin) = ctx.pins.get(b) {
                return Some((b.clone(), pin.clone()));
            }
            (!shared.contains(b.as_str())).then(|| (b.clone(), target_display.clone()))
        })
        .collect()
}

/// 앱이 막 실행됐을 때의 목표 display uuid.
///
/// 고정된 앱이면 그 display, 아니면 앱이 속한 활성 workspace 가 정확히 한 display 에만 있을 때 그 display.
pub fn launch_target(ctx: &Ctx<'_>, bid: &str) -> Option<String> {
    if ctx.is_floating(bid) {
        return None;
    }
    if let Some(pin) = ctx.pins.get(bid) {
        return Some(pin.clone());
    }
    let mut displays = ctx.active.iter().filter_map(|(d, &wi)| {
        let ws = ctx.items.get(wi)?;
        let on_this = ctx.ws_display.get(wi).is_some_and(|wd| wd == d);
        (on_this && ws.apps.iter().any(|a| a == bid)).then_some(d)
    });
    let first = displays.next()?;
    displays.next().is_none().then(|| first.clone())
}

/// 고정된 앱 전체의 (bundle id, 목표 display uuid). floating 은 뺀다.
pub fn pinned_targets(ctx: &Ctx<'_>) -> Vec<(String, String)> {
    ctx.pins
        .iter()
        .filter(|(b, _)| !ctx.is_floating(b))
        .map(|(b, d)| (b.clone(), d.clone()))
        .collect()
}

/// `win` 을 `from` 영역에서 `to` 영역으로 옮긴 frame.
///
/// 영역 안에서의 상대 위치(좌상단이 영역의 어느 비율에 있는지)를 유지하고,
/// 크기는 `to` 를 넘지 않게 줄이고, 창 전체가 `to` 안에 들어오게 위치를 맞춘다.
pub fn place(win: CgRect, from: CgRect, to: CgRect) -> CgRect {
    let frac = |v: f64, start: f64, len: f64| {
        if len > 0.0 {
            ((v - start) / len).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let width = win.size.width.min(to.size.width);
    let height = win.size.height.min(to.size.height);
    let x = to.origin.x + frac(win.origin.x, from.origin.x, from.size.width) * to.size.width;
    let y = to.origin.y + frac(win.origin.y, from.origin.y, from.size.height) * to.size.height;
    CgRect {
        origin: CgPoint {
            x: x.clamp(to.origin.x, to.origin.x + to.size.width - width),
            y: y.clamp(to.origin.y, to.origin.y + to.size.height - height),
        },
        size: CgSize { width, height },
    }
}

/// `pid` 앱의 창 중 `to_uuid` display 밖에 있는 창을 그 display 로 옮긴다.
///
/// 창이 어느 display 에도 없으면 main display 에 있는 것으로 본다.
///
/// # Safety
/// 메인 스레드. Accessibility trusted 상태에서 호출해야 한다.
pub unsafe fn move_app_windows(pid: i32, bundle: &str, to_uuid: &str, displays: &[DisplayInfo]) {
    let Some(to) = displays.iter().find(|d| d.uuid == to_uuid) else {
        return;
    };
    let main = displays.iter().find(|d| d.is_main);
    let on_window = |elem| {
        // SAFETY: elem 은 for_each_window 가 넘긴 유효한 AX window element.
        if !unsafe { ax::window_is_movable(elem) } {
            return;
        }
        // SAFETY: 위와 같음.
        let Some(frame) = (unsafe { ax::window_frame(elem) }) else {
            return;
        };
        let cx = frame.origin.x + frame.size.width / 2.0;
        let cy = frame.origin.y + frame.size.height / 2.0;
        let Some(from) = display_for_point(displays, cx, cy).or(main) else {
            return;
        };
        if from.uuid == to.uuid {
            return;
        }
        let new = place(frame, from.visible_frame, to.visible_frame);
        // SAFETY: elem 유효, 메인 스레드 (호출자 보장).
        let ok = unsafe { ax::set_window_frame(elem, new) };
        tracing::info!(
            bundle,
            from = %from.name,
            to = %to.name,
            ?frame,
            ?new,
            ok,
            "창을 monitor 로 이동"
        );
    };
    // SAFETY: 메인 스레드, trusted (호출자 보장).
    unsafe { ax::for_each_window(pid, on_window) };
}

// ── 단위 테스트 ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::display::test_display;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CgRect {
        CgRect {
            origin: CgPoint { x, y },
            size: CgSize {
                width: w,
                height: h,
            },
        }
    }

    fn ws(name: &str, apps: &[&str]) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: None,
            open_apps_on_activation: false,
            apps: apps.iter().map(|&s| s.to_owned()).collect(),
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|&s| s.to_owned()).collect()
    }

    // ── place ──

    #[test]
    fn same_size_keeps_relative_position() {
        let from = rect(0.0, 25.0, 2560.0, 1415.0);
        let to = rect(-2560.0, 339.0, 2560.0, 1415.0);
        let new = place(rect(100.0, 125.0, 800.0, 600.0), from, to);
        assert_eq!(new, rect(-2460.0, 439.0, 800.0, 600.0));
    }

    #[test]
    fn smaller_destination_clamps_size_and_position() {
        let from = rect(0.0, 0.0, 3000.0, 2000.0);
        let to = rect(3000.0, 0.0, 1000.0, 800.0);
        // 오른쪽 아래에 있는 큰 창.
        let new = place(rect(1500.0, 1000.0, 1400.0, 900.0), from, to);
        assert_eq!(
            new.size,
            CgSize {
                width: 1000.0,
                height: 800.0
            }
        );
        assert_eq!(new.origin, CgPoint { x: 3000.0, y: 0.0 });
    }

    #[test]
    fn partly_off_screen_ends_fully_inside() {
        let from = rect(0.0, 0.0, 2560.0, 1440.0);
        let to = rect(2560.0, 0.0, 2560.0, 1440.0);
        // 오른쪽으로 삐져나간 창.
        let new = place(rect(2000.0, 100.0, 1000.0, 500.0), from, to);
        assert!(new.origin.x + new.size.width <= to.origin.x + to.size.width);
        assert!(new.origin.x >= to.origin.x);
        assert_eq!(
            new.size,
            CgSize {
                width: 1000.0,
                height: 500.0
            }
        );
    }

    #[test]
    fn negative_origin_display() {
        // main 왼쪽(x = -2560)에 있는 display 에서 main 으로.
        let from = rect(-2560.0, 339.0, 2560.0, 1415.0);
        let to = rect(0.0, 25.0, 2560.0, 1415.0);
        let new = place(rect(-2544.0, 355.0, 2528.0, 1378.0), from, to);
        assert_eq!(new.origin, CgPoint { x: 16.0, y: 41.0 });
        assert_eq!(
            new.size,
            CgSize {
                width: 2528.0,
                height: 1378.0
            }
        );
    }

    // ── 목표 display ──

    struct Fixture {
        pins: HashMap<String, String>,
        floating: Vec<String>,
        items: Vec<WorkspaceItem>,
        ws_display: Vec<String>,
        active: HashMap<String, usize>,
    }

    impl Fixture {
        /// A: Browsers(0) · Chat(1), B: Coding(2). "shared" 는 Chat 과 Coding 둘 다에 있다.
        fn new() -> Self {
            Self {
                pins: HashMap::new(),
                floating: Vec::new(),
                items: vec![
                    ws("Browsers", &["chrome", "aside"]),
                    ws("Chat", &["kakao", "shared"]),
                    ws("Coding", &["tern", "shared"]),
                ],
                ws_display: strings(&["a", "a", "b"]),
                active: HashMap::new(),
            }
        }

        fn ctx(&self) -> Ctx<'_> {
            Ctx {
                pins: &self.pins,
                floating: &self.floating,
                items: &self.items,
                ws_display: &self.ws_display,
                active: &self.active,
            }
        }
    }

    #[test]
    fn switch_moves_workspace_apps_to_its_display() {
        let f = Fixture::new();
        let mut t = switch_targets(&f.ctx(), 0);
        t.sort();
        assert_eq!(
            t,
            vec![("aside".into(), "a".into()), ("chrome".into(), "a".into())]
        );
    }

    #[test]
    fn pin_beats_workspace() {
        let mut f = Fixture::new();
        f.pins.insert("chrome".into(), "b".into());
        let t = switch_targets(&f.ctx(), 0);
        assert!(t.contains(&("chrome".into(), "b".into())));
        assert!(t.contains(&("aside".into(), "a".into())));
        assert_eq!(launch_target(&f.ctx(), "chrome").as_deref(), Some("b"));
    }

    #[test]
    fn floating_is_never_moved() {
        let mut f = Fixture::new();
        f.floating.push("chrome".into());
        f.pins.insert("chrome".into(), "b".into());
        f.active.insert("a".into(), 0);
        assert!(
            switch_targets(&f.ctx(), 0)
                .iter()
                .all(|(b, _)| b != "chrome")
        );
        assert_eq!(launch_target(&f.ctx(), "chrome"), None);
        assert_eq!(pinned_targets(&f.ctx()), Vec::<(String, String)>::new());
    }

    #[test]
    fn app_shared_with_other_display_active_ws_is_skipped() {
        let mut f = Fixture::new();
        f.active.insert("b".into(), 2); // Coding 이 B 에서 활성
        f.active.insert("a".into(), 1); // Chat 으로 막 전환
        let t = switch_targets(&f.ctx(), 1);
        assert_eq!(t, vec![("kakao".into(), "a".into())]);
        // 실행 시에도 두 display 에 걸쳐 있으면 옮기지 않는다.
        assert_eq!(launch_target(&f.ctx(), "shared"), None);
        assert_eq!(launch_target(&f.ctx(), "tern").as_deref(), Some("b"));
    }

    #[test]
    fn launch_of_inactive_workspace_app_is_not_moved() {
        let mut f = Fixture::new();
        f.active.insert("a".into(), 0);
        assert_eq!(launch_target(&f.ctx(), "kakao"), None);
        assert_eq!(launch_target(&f.ctx(), "aside").as_deref(), Some("a"));
    }

    #[test]
    fn disconnected_pin_is_ignored() {
        let monitors = vec![
            Monitor {
                name: "LG".into(),
                uuid: None,
                workspaces: vec![],
                apps: strings(&["chrome"]),
            },
            Monitor {
                name: "Gone".into(),
                uuid: None,
                workspaces: vec![],
                apps: strings(&["kakao"]),
            },
        ];
        let displays = [test_display(1, "a", "LG", true, 0.0)];
        let matched = super::super::display::match_monitors(&monitors, &displays);
        let pins = pinned_apps(&monitors, &matched);
        assert_eq!(pins.get("chrome").map(String::as_str), Some("a"));
        assert!(!pins.contains_key("kakao"));
    }
}
