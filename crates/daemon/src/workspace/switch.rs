//! workspace 전환 계획 (순수 함수) 과 실행.
//!
//! [`compute_switch_plan`] 은 외부 I/O 없이 계산만 수행하므로 단위 테스트 가능하다.

use std::collections::{HashMap, HashSet};

use changmoon_config::Workspace;

// ── SwitchPlan ─────────────────────────────────────────────────────────────

/// 전환 시 각 앱에 적용할 show/hide/activate 계획.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPlan {
    /// unhide 대상 bundle id 목록 (target workspace 의 실행 중 앱).
    pub unhide: Vec<String>,
    /// hide 대상 bundle id 목록.
    pub hide: Vec<String>,
    /// activate 할 bundle id. None 이면 활성화 없음.
    pub focus_bundle: Option<String>,
}

/// workspace 전환 계획을 계산한다.
///
/// 순수 함수 — macOS API 없음. 단위 테스트 가능.
///
/// # 인자
/// - `target_idx`: `config.items` 에서 대상 workspace 인덱스.
/// - `config`: `[workspace]` 섹션.
/// - `running_bundles`: 현재 실행 중인 regular-activation 앱 bundle id 슬라이스.
/// - `last_focused`: workspace 인덱스 → 마지막 focused bundle id 맵.
/// - `target_display`: 대상 workspace 가 할당된 display uuid.
/// - `ws_display`: workspace 인덱스 → display uuid 슬라이스.
/// - `active`: display uuid → 현재 활성 workspace 인덱스 맵.
///
/// # 반환
/// 순서 보장:
/// - `unhide`: target workspace apps 순서 (실행 중인 것만).
/// - `hide`: 명확한 순서 없음 (`HashSet` 기반).
/// - `focus_bundle`: `last_focused` → 없으면 target 첫 번째 실행 중 앱.
///
/// # hide 규칙 (다중 모니터)
/// 앱 b 를 숨기는 조건:
/// 1. b 가 target workspace 에 없고,
/// 2. b 가 floating 이 아니고,
/// 3. b 가 target display D 에 할당된 어떤 workspace 에 속하거나,
///    또는 b 가 unassigned 이고 `keep_unassigned_apps == false` 이고,
/// 4. b 가 다른 display 에서 현재 활성인 workspace 에 속하지 않는다.
///
/// 단일 디스플레이에서는 기존 동작과 동일하다.
/// 참고: `keep_unassigned_apps = false` 이면 unassigned 앱이 모든 display 에서 숨겨진다.
pub fn compute_switch_plan(
    target_idx: usize,
    config: &Workspace,
    running_bundles: &[String],
    last_focused: &HashMap<usize, String>,
    target_display: &str,
    ws_display: &[String],
    active: &HashMap<String, usize>,
) -> SwitchPlan {
    let running_set: HashSet<&str> = running_bundles.iter().map(String::as_str).collect();
    let floating_set: HashSet<&str> = config.floating_apps.iter().map(String::as_str).collect();

    // 모든 workspace 에 속한 bundle id.
    let all_ws_bundles: HashSet<&str> = config
        .items
        .iter()
        .flat_map(|w| w.apps.iter().map(String::as_str))
        .collect();

    // target workspace 앱 (순서 보존 위해 Vec).
    let target_apps: Vec<&str> = config
        .items
        .get(target_idx)
        .map(|w| w.apps.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let target_set: HashSet<&str> = target_apps.iter().copied().collect();

    // unhide: target 앱 중 실행 중인 것 (target.apps 순서).
    let unhide: Vec<String> = target_apps
        .iter()
        .filter(|&&b| running_set.contains(b))
        .map(|&b| b.to_owned())
        .collect();

    // focus target: last_focused[target_idx] 가 실행 중이고 target 에 속하면 선택,
    //               아니면 target.apps 순서에서 첫 번째 실행 중 앱.
    let focus_bundle: Option<String> = last_focused
        .get(&target_idx)
        .filter(|b| running_set.contains(b.as_str()) && target_set.contains(b.as_str()))
        .cloned()
        .or_else(|| {
            target_apps
                .iter()
                .find(|&&b| running_set.contains(b))
                .map(|&b| b.to_owned())
        });

    // target display D 에 할당된 모든 workspace 의 bundle id.
    let target_display_bundles: HashSet<&str> = config
        .items
        .iter()
        .enumerate()
        .filter(|(wi, _)| ws_display.get(*wi).is_some_and(|d| d == target_display))
        .flat_map(|(_, ws)| ws.apps.iter().map(String::as_str))
        .collect();

    // 다른 display 에서 현재 활성인 workspace 의 bundle id. 이 앱들은 숨기지 않는다.
    let other_display_active_bundles: HashSet<&str> = active
        .iter()
        .filter(|(d, _)| d.as_str() != target_display)
        .filter_map(|(_, &ws_idx)| config.items.get(ws_idx))
        .flat_map(|ws| ws.apps.iter().map(String::as_str))
        .collect();

    // hide: 복수 디스플레이 규칙 (단일 디스플레이에서는 기존 규칙과 동일).
    let hide: Vec<String> = running_bundles
        .iter()
        .filter(|b| {
            let b = b.as_str();
            if target_set.contains(b) {
                return false; // target → unhide 대상
            }
            if floating_set.contains(b) {
                return false; // floating → 건드리지 않음
            }
            // 다른 display 의 활성 workspace 에 속하면 숨기지 않는다.
            if other_display_active_bundles.contains(b) {
                return false;
            }
            // target display 에 할당된 workspace 에 속하거나,
            // unassigned 이고 keep=false 이면 숨긴다.
            target_display_bundles.contains(b)
                || (!all_ws_bundles.contains(b) && !config.keep_unassigned_apps)
        })
        .cloned()
        .collect();

    SwitchPlan {
        unhide,
        hide,
        focus_bundle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(items: Vec<(&str, Vec<&str>)>, floating: Vec<&str>, keep: bool) -> Workspace {
        use changmoon_config::{Hotkey, WorkspaceItem};
        Workspace {
            activate_on_focus_change: true,
            center_cursor_on_switch: false,
            keep_unassigned_apps: keep,
            switcher: "opt+tab".parse::<Hotkey>().unwrap(),
            floating_apps: floating.into_iter().map(str::to_owned).collect(),
            items: items
                .into_iter()
                .map(|(name, apps)| WorkspaceItem {
                    name: name.to_owned(),
                    icon: None,
                    shortcut: None,
                    open_apps_on_activation: false,
                    apps: apps.into_iter().map(str::to_owned).collect(),
                })
                .collect(),
        }
    }

    fn run(bundles: &[&str]) -> Vec<String> {
        bundles.iter().map(ToString::to_string).collect()
    }

    /// 단일 디스플레이 — 모든 workspace 를 `"main"` 에 할당.
    fn single_display(config: &Workspace) -> Vec<String> {
        vec!["main".to_owned(); config.items.len()]
    }

    fn no_active() -> HashMap<String, usize> {
        HashMap::new()
    }

    /// 단일 디스플레이용 `compute_switch_plan` 래퍼.
    fn plan_single(
        target_idx: usize,
        config: &Workspace,
        running: &[String],
        lf: &HashMap<usize, String>,
    ) -> SwitchPlan {
        let ws_display = single_display(config);
        compute_switch_plan(
            target_idx,
            config,
            running,
            lf,
            "main",
            &ws_display,
            &no_active(),
        )
    }

    #[test]
    fn basic_switch_hides_other_ws_apps() {
        let config = ws(
            vec![("A", vec!["app1", "app2"]), ("B", vec!["app3"])],
            vec![],
            true,
        );
        let running = run(&["app1", "app2", "app3"]);
        let plan = plan_single(1, &config, &running, &HashMap::new());
        assert_eq!(plan.unhide, vec!["app3"]);
        assert!(plan.hide.contains(&"app1".to_owned()), "app1 숨겨짐");
        assert!(plan.hide.contains(&"app2".to_owned()), "app2 숨겨짐");
        assert_eq!(plan.focus_bundle, Some("app3".to_owned()));
    }

    #[test]
    fn floating_apps_not_hidden() {
        let config = ws(
            vec![("A", vec!["app1"]), ("B", vec!["app2"])],
            vec!["float1"],
            true,
        );
        let running = run(&["app1", "app2", "float1"]);
        let plan = plan_single(1, &config, &running, &HashMap::new());
        assert!(
            !plan.hide.contains(&"float1".to_owned()),
            "floating 는 숨기지 않음"
        );
        assert!(plan.hide.contains(&"app1".to_owned()));
    }

    #[test]
    fn keep_unassigned_true() {
        let config = ws(vec![("A", vec!["app1"])], vec![], true);
        let running = run(&["app1", "unassigned"]);
        let plan = plan_single(0, &config, &running, &HashMap::new());
        // keep=true 이므로 unassigned 는 숨기지 않음.
        assert!(
            !plan.hide.contains(&"unassigned".to_owned()),
            "unassigned 보존"
        );
    }

    #[test]
    fn keep_unassigned_false() {
        let config = ws(vec![("A", vec!["app1"])], vec![], false);
        let running = run(&["app1", "unassigned"]);
        let plan = plan_single(0, &config, &running, &HashMap::new());
        // keep=false 이므로 unassigned 도 숨김.
        assert!(
            plan.hide.contains(&"unassigned".to_owned()),
            "unassigned 숨겨짐"
        );
    }

    #[test]
    fn last_focused_used_when_running() {
        let config = ws(vec![("A", vec!["app1", "app2"])], vec![], true);
        let running = run(&["app1", "app2"]);
        let mut lf = HashMap::new();
        lf.insert(0usize, "app2".to_owned());
        let plan = plan_single(0, &config, &running, &lf);
        assert_eq!(plan.focus_bundle, Some("app2".to_owned()));
    }

    #[test]
    fn last_focused_ignored_when_not_running() {
        let config = ws(vec![("A", vec!["app1", "app2"])], vec![], true);
        let running = run(&["app1"]); // app2 not running
        let mut lf = HashMap::new();
        lf.insert(0usize, "app2".to_owned());
        let plan = plan_single(0, &config, &running, &lf);
        // app2 없으므로 fallback → app1
        assert_eq!(plan.focus_bundle, Some("app1".to_owned()));
    }

    #[test]
    fn no_running_target_apps_focus_none() {
        let config = ws(vec![("A", vec!["app1"]), ("B", vec!["app2"])], vec![], true);
        let running = run(&["app1"]); // B 는 실행 안 됨
        let plan = plan_single(1, &config, &running, &HashMap::new());
        assert_eq!(plan.focus_bundle, None);
        assert_eq!(plan.unhide, Vec::<String>::new());
    }

    #[test]
    fn reactivate_same_workspace_still_refocuses() {
        let config = ws(vec![("A", vec!["app1", "app2"])], vec![], true);
        let running = run(&["app1", "app2"]);
        let plan = plan_single(0, &config, &running, &HashMap::new());
        // 활성 workspace 재활성화 → hide 없음, focus 는 첫 앱.
        assert_eq!(plan.hide, Vec::<String>::new());
        assert_eq!(plan.focus_bundle, Some("app1".to_owned()));
    }

    // ── 다중 디스플레이 테스트 ─────────────────────────────────────────────

    /// Display A (idx 0,1) / Display B (idx 2) 설정.
    fn two_display_plan(
        target_idx: usize,
        config: &Workspace,
        running: &[String],
        lf: &HashMap<usize, String>,
        active: &HashMap<String, usize>,
    ) -> SwitchPlan {
        // ws[0]=A_display, ws[1]=A_display, ws[2]=B_display
        let ws_display = vec![
            "disp_a".to_owned(),
            "disp_a".to_owned(),
            "disp_b".to_owned(),
        ];
        let target_display = &ws_display[target_idx];
        compute_switch_plan(
            target_idx,
            config,
            running,
            lf,
            target_display,
            &ws_display,
            active,
        )
    }

    #[test]
    fn switching_display_a_does_not_hide_display_b_active_workspace() {
        // WS0=Coding(A), WS1=Web(A), WS2=Browsers(B)
        let config = ws(
            vec![
                ("Coding", vec!["ghostty"]),
                ("Web", vec!["safari"]),
                ("Browsers", vec!["firefox"]),
            ],
            vec![],
            true,
        );
        let running = run(&["ghostty", "safari", "firefox"]);
        let mut active = HashMap::new();
        active.insert("disp_b".to_owned(), 2usize); // B 에서 Browsers 활성
        let plan = two_display_plan(0, &config, &running, &HashMap::new(), &active);
        // ghostty 는 target, safari 는 같은 display A 소속 → 숨겨야 함.
        // firefox 는 display B 의 활성 workspace → 숨기면 안 됨.
        assert!(!plan.hide.contains(&"firefox".to_owned()), "firefox 보존");
        assert!(plan.hide.contains(&"safari".to_owned()), "safari 숨겨짐");
    }

    #[test]
    fn app_shared_by_active_ws_on_b_stays_visible() {
        // slack 이 WS1(A)과 WS2(B) 양쪽에 속해 있음.
        let config = ws(
            vec![
                ("Coding", vec!["ghostty"]),
                ("Web", vec!["slack"]),
                ("Browsers", vec!["slack", "firefox"]),
            ],
            vec![],
            true,
        );
        let running = run(&["ghostty", "slack", "firefox"]);
        let mut active = HashMap::new();
        active.insert("disp_b".to_owned(), 2usize); // B 에서 Browsers 활성
        // A 에서 Coding(0) 으로 전환
        let plan = two_display_plan(0, &config, &running, &HashMap::new(), &active);
        // slack 은 B 의 활성 workspace 에도 속하므로 보존.
        assert!(!plan.hide.contains(&"slack".to_owned()), "slack 보존");
    }

    #[test]
    fn single_display_behaves_like_before() {
        let config = ws(
            vec![("A", vec!["app1", "app2"]), ("B", vec!["app3"])],
            vec![],
            true,
        );
        let running = run(&["app1", "app2", "app3"]);
        let plan = plan_single(1, &config, &running, &HashMap::new());
        // 기존 동작과 동일: A 앱 숨겨짐, B 앱 unhide.
        assert_eq!(plan.unhide, ["app3"]);
        assert!(plan.hide.contains(&"app1".to_owned()));
        assert!(plan.hide.contains(&"app2".to_owned()));
        assert!(!plan.hide.contains(&"app3".to_owned()));
    }
}
