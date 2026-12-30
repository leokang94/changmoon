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
///
/// # 반환
/// 순서 보장:
/// - `unhide`: target workspace apps 순서 (실행 중인 것만).
/// - `hide`: 명확한 순서 없음 (`HashSet` 기반).
/// - `focus_bundle`: `last_focused` → 없으면 target 첫 번째 실행 중 앱.
pub fn compute_switch_plan(
    target_idx: usize,
    config: &Workspace,
    running_bundles: &[String],
    last_focused: &HashMap<usize, String>,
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

    // hide: floating 아님 + target 아님 + (다른 ws 소속 OR keep_unassigned=false)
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
            // 다른 workspace 에 속하거나, unassigned 이고 keep=false.
            all_ws_bundles.contains(b) || !config.keep_unassigned_apps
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
                    display: None,
                    open_apps_on_activation: false,
                    apps: apps.into_iter().map(str::to_owned).collect(),
                })
                .collect(),
        }
    }

    fn run(bundles: &[&str]) -> Vec<String> {
        bundles.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn basic_switch_hides_other_ws_apps() {
        let config = ws(
            vec![("A", vec!["app1", "app2"]), ("B", vec!["app3"])],
            vec![],
            true,
        );
        let running = run(&["app1", "app2", "app3"]);
        let plan = compute_switch_plan(1, &config, &running, &HashMap::new());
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
        let plan = compute_switch_plan(1, &config, &running, &HashMap::new());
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
        let plan = compute_switch_plan(0, &config, &running, &HashMap::new());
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
        let plan = compute_switch_plan(0, &config, &running, &HashMap::new());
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
        let plan = compute_switch_plan(0, &config, &running, &lf);
        assert_eq!(plan.focus_bundle, Some("app2".to_owned()));
    }

    #[test]
    fn last_focused_ignored_when_not_running() {
        let config = ws(vec![("A", vec!["app1", "app2"])], vec![], true);
        let running = run(&["app1"]); // app2 not running
        let mut lf = HashMap::new();
        lf.insert(0usize, "app2".to_owned());
        let plan = compute_switch_plan(0, &config, &running, &lf);
        // app2 없으므로 fallback → app1
        assert_eq!(plan.focus_bundle, Some("app1".to_owned()));
    }

    #[test]
    fn no_running_target_apps_focus_none() {
        let config = ws(vec![("A", vec!["app1"]), ("B", vec!["app2"])], vec![], true);
        let running = run(&["app1"]); // B 는 실행 안 됨
        let plan = compute_switch_plan(1, &config, &running, &HashMap::new());
        assert_eq!(plan.focus_bundle, None);
        assert_eq!(plan.unhide, Vec::<String>::new());
    }

    #[test]
    fn reactivate_same_workspace_still_refocuses() {
        let config = ws(vec![("A", vec!["app1", "app2"])], vec![], true);
        let running = run(&["app1", "app2"]);
        let plan = compute_switch_plan(0, &config, &running, &HashMap::new());
        // 활성 workspace 재활성화 → hide 없음, focus 는 첫 앱.
        assert_eq!(plan.hide, Vec::<String>::new());
        assert_eq!(plan.focus_bundle, Some("app1".to_owned()));
    }
}
