//! focus 계산 — 순수 논리 함수와 창 목록 수집.
//!
//! 순수 함수 [`directional_target`], [`cycle_target`] 은 단위 테스트 가능하다.
//! [`collect_candidates`], [`focused_window`] 는 SkyLight I/O 를 수행한다.

use std::collections::{HashMap, HashSet};

use changmoon_config::Workspace;

use crate::sys::skylight::{
    self as sl, CGWindowID, CgRect, Cid, OwnedCf, cf_array_from_sids, is_suitable_window,
};

// ── 타입 ───────────────────────────────────────────────────────────────────

/// focus 계산에 사용하는 창 정보.
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub wid: CGWindowID,
    pub bundle_id: String,
    pub frame: CgRect,
}

// ── 순수 논리 함수 ─────────────────────────────────────────────────────────

/// 방향별 최적 창 wid 를 선택한다.
///
/// `from` 창의 중앙에서 `dir` 방향 반평면(`primary_dist > 0`)에 있는 후보 중
/// `score = primary_dist + 2.0 × perp_dist` 가 최소인 창을 반환.
/// 동점이면 wid 가 작은 것을 선택 (결정적 tie-break).
/// `exclude_wid` 는 현재 창 (자기 자신 제외).
pub fn directional_target(
    candidates: &[WindowInfo],
    from: CgRect,
    dir: crate::actions::Direction,
    exclude_wid: CGWindowID,
) -> Option<CGWindowID> {
    use crate::actions::Direction;

    let fx = from.origin.x + from.size.width / 2.0;
    let fy = from.origin.y + from.size.height / 2.0;

    candidates
        .iter()
        .filter(|w| w.wid != exclude_wid)
        .filter_map(|w| {
            let cx = w.frame.origin.x + w.frame.size.width / 2.0;
            let cy = w.frame.origin.y + w.frame.size.height / 2.0;

            // primary: 이동 방향의 거리 (양수여야 반평면 조건 충족).
            // perp: 수직 방향의 절대 거리.
            let (primary, perp) = match dir {
                Direction::Left => (fx - cx, (fy - cy).abs()),
                Direction::Right => (cx - fx, (fy - cy).abs()),
                Direction::Up => (fy - cy, (fx - cx).abs()),
                Direction::Down => (cy - fy, (fx - cx).abs()),
            };

            if primary <= 0.0 {
                return None;
            }
            let score = primary + 2.0 * perp;
            Some((score, w.wid))
        })
        .min_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.1.cmp(&b.1))
        })
        .map(|(_, wid)| wid)
}

/// next/prev 순환 대상 wid 를 반환한다.
///
/// `ordered` 는 안정 순서 (workspace apps → floating → wid 오름차순).
/// `current` 가 목록에 없으면 `forward=true` 이면 첫 번째, `false` 이면 마지막을 반환.
pub fn cycle_target(
    ordered: &[CGWindowID],
    current: CGWindowID,
    forward: bool,
) -> Option<CGWindowID> {
    if ordered.is_empty() {
        return None;
    }
    let n = ordered.len();
    let pos = ordered.iter().position(|&w| w == current);
    let next_idx = match (pos, forward) {
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    };
    Some(ordered[next_idx])
}

/// focus 후보 목록을 안정 순서로 정렬한 wid 슬라이스를 반환한다.
///
/// 순서: workspace apps 순 → floating apps 순, 각 앱 내부는 wid 오름차순.
pub fn ordered_wids(
    candidates: &[WindowInfo],
    ws_apps: &[String],
    floating_apps: &[String],
) -> Vec<CGWindowID> {
    // 앱별 창 목록 (wid 오름차순).
    let mut by_bundle: HashMap<&str, Vec<CGWindowID>> = HashMap::new();
    for w in candidates {
        by_bundle
            .entry(w.bundle_id.as_str())
            .or_default()
            .push(w.wid);
    }
    for v in by_bundle.values_mut() {
        v.sort_unstable();
    }

    let mut result: Vec<CGWindowID> = Vec::new();
    for b in ws_apps {
        if let Some(wids) = by_bundle.get(b.as_str()) {
            result.extend_from_slice(wids);
        }
    }
    for b in floating_apps {
        if let Some(wids) = by_bundle.get(b.as_str()) {
            result.extend_from_slice(wids);
        }
    }
    result
}

// ── SkyLight I/O 함수 ──────────────────────────────────────────────────────

/// 현재 active space 에서 focus 후보 창 목록을 수집한다.
///
/// 후보: 모든 active workspace 앱 + floating 앱 소유 창 중 `is_suitable_window` 를 통과하고
/// 숨겨지지 않은 앱의 창.
///
/// `active_ws_indices`: 현재 활성인 workspace 인덱스 집합 (display 마다 하나씩).
/// `pid_to_bundle`: 실행 중인 앱 PID → `bundle_id` 맵.
/// `hidden_pids`: 현재 숨겨진 앱 PID 집합.
///
/// # Safety
/// 메인 스레드에서 호출해야 한다.
pub unsafe fn collect_candidates(
    cid: Cid,
    config: &Workspace,
    active_ws_indices: &HashSet<usize>,
    pid_to_bundle: &HashMap<i32, String>,
    hidden_pids: &HashSet<i32>,
) -> Vec<WindowInfo> {
    // 후보 bundle id 집합.
    let mut candidate_bundles: HashSet<&str> = HashSet::new();
    for &idx in active_ws_indices {
        if let Some(ws) = config.items.get(idx) {
            for b in &ws.apps {
                candidate_bundles.insert(b.as_str());
            }
        }
    }
    for b in &config.floating_apps {
        candidate_bundles.insert(b.as_str());
    }

    // 활성 space.
    // SAFETY: cid 유효.
    let Some(sid) = (unsafe { sl::active_space_sid(cid) }) else {
        tracing::debug!("active space 없음 — 후보 없음");
        return Vec::new();
    };

    // 모든 창 조회 (owner=0 → 전체).
    // SAFETY: cf_array_from_sids, SLSCopyWindowsWithOptionsAndTags thread-safe.
    let spaces = unsafe { OwnedCf::new(cf_array_from_sids(&[sid])) };
    let Some(spaces_owned) = spaces else {
        return Vec::new();
    };
    let mut set_tags: u64 = 0;
    let mut clr_tags: u64 = 0;
    // SAFETY: cid, spaces_owned 유효.
    let wids_ref = unsafe {
        sl::SLSCopyWindowsWithOptionsAndTags(
            cid,
            0,
            spaces_owned.as_ptr(),
            0,
            &raw mut set_tags,
            &raw mut clr_tags,
        )
    };
    // SAFETY: +1 ref 반환.
    let Some(wids_owned) = (unsafe { OwnedCf::new(wids_ref) }) else {
        return Vec::new();
    };

    // SAFETY: wids_owned 는 유효한 CFArray.
    let count = unsafe { sl::CFArrayGetCount(wids_owned.as_ptr()) };
    if count == 0 {
        return Vec::new();
    }

    // query → iterator.
    // SAFETY: cid, wids_owned 유효.
    let query = unsafe { sl::SLSWindowQueryWindows(cid, wids_owned.as_ptr(), 0) };
    // SAFETY: +1 ref.
    let Some(_q) = (unsafe { OwnedCf::new(query) }) else {
        return Vec::new();
    };
    // SAFETY: query 유효.
    let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
    // SAFETY: +1 ref.
    let Some(_it) = (unsafe { OwnedCf::new(it) }) else {
        return Vec::new();
    };

    let own_pid = std::process::id().cast_signed();
    let mut candidates: Vec<WindowInfo> = Vec::new();

    // SAFETY: it 유효한 iterator.
    while unsafe { sl::SLSWindowIteratorAdvance(it) } {
        // SAFETY: Advance 가 true 를 반환했으므로 유효.
        if !unsafe { is_suitable_window(it) } {
            continue;
        }
        // SAFETY: iterator 가 Advance 후 유효 상태; wid/frame 조회.
        let wid = unsafe { sl::SLSWindowIteratorGetWindowID(it) };
        // SAFETY: iterator 유효.
        let frame = unsafe { sl::SLSWindowIteratorGetBounds(it) };

        // 창 owner PID 조회.
        let mut owner_cid: Cid = 0;
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSGetWindowOwner(cid, wid, &raw mut owner_cid) };
        if owner_cid == 0 {
            continue;
        }
        let mut pid: i32 = 0;
        // SAFETY: owner_cid 유효.
        unsafe { sl::SLSConnectionGetPID(owner_cid, &raw mut pid) };
        if pid <= 0 || pid == own_pid {
            continue;
        }
        // 숨겨진 앱 제외.
        if hidden_pids.contains(&pid) {
            continue;
        }
        // 후보 bundle 소속 여부 확인.
        let Some(bundle) = pid_to_bundle.get(&pid) else {
            continue;
        };
        if !candidate_bundles.contains(bundle.as_str()) {
            continue;
        }

        candidates.push(WindowInfo {
            wid,
            bundle_id: bundle.clone(),
            frame,
        });
    }

    candidates
}

/// 현재 frontmost 창 (front process 의 첫 번째 suitable 창) 을 반환한다.
///
/// 반환값: `(wid, frame)`. 없으면 `None`.
///
/// # Safety
/// 메인 스레드에서 호출해야 한다.
pub unsafe fn focused_window(cid: Cid) -> Option<(CGWindowID, CgRect)> {
    // front process PSN.
    let mut psn = sl::ProcessSerialNumber(0, 0);
    // SAFETY: psn 출력 포인터.
    let err = unsafe { sl::_SLPSGetFrontProcess(&raw mut psn) };
    if err != 0 {
        return None;
    }
    // PSN → connection id.
    let mut owner_cid: Cid = 0;
    // SAFETY: cid, psn, owner_cid 유효.
    let err = unsafe { sl::SLSGetConnectionIDForPSN(cid, &raw const psn, &raw mut owner_cid) };
    if err != 0 || owner_cid == 0 || owner_cid == cid {
        return None;
    }

    // SAFETY: cid 유효.
    let sid = (unsafe { sl::active_space_sid(cid) })?;
    // SAFETY: cf_array_from_sids, SLSCopyWindowsWithOptionsAndTags thread-safe.
    let spaces = unsafe { OwnedCf::new(cf_array_from_sids(&[sid])) }?;
    let mut s_tags: u64 = 0;
    let mut c_tags: u64 = 0;
    // SAFETY: cid, owner_cid, spaces 유효.
    let wids_ref = unsafe {
        sl::SLSCopyWindowsWithOptionsAndTags(
            cid,
            owner_cid.cast_unsigned(),
            spaces.as_ptr(),
            0,
            &raw mut s_tags,
            &raw mut c_tags,
        )
    };
    // SAFETY: +1 ref.
    let wids_owned = unsafe { OwnedCf::new(wids_ref) }?;

    // SAFETY: wids_owned 유효.
    let count = unsafe { sl::CFArrayGetCount(wids_owned.as_ptr()) };
    if count == 0 {
        return None;
    }

    // 단일 wid query 로 iterator.
    // 먼저 wid 배열을 직접 순회해 각 창의 bounds 를 조회한다.
    // SLSWindowQueryWindows 로 한 번에 처리.
    // SAFETY: cid, wids_owned 유효.
    let query = unsafe { sl::SLSWindowQueryWindows(cid, wids_owned.as_ptr(), 0) };
    // SAFETY: +1 ref.
    let _q = (unsafe { OwnedCf::new(query) })?;
    // SAFETY: query 유효.
    let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
    // SAFETY: +1 ref.
    let _it = (unsafe { OwnedCf::new(it) })?;

    // SAFETY: it 유효.
    while unsafe { sl::SLSWindowIteratorAdvance(it) } {
        // SAFETY: Advance true → 유효.
        if !unsafe { is_suitable_window(it) } {
            continue;
        }
        // SAFETY: iterator Advance 후 유효.
        let wid = unsafe { sl::SLSWindowIteratorGetWindowID(it) };
        // ordered in 확인.
        let mut ordered: u8 = 0;
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSWindowIsOrderedIn(cid, wid, &raw mut ordered) };
        if ordered == 0 {
            continue;
        }
        // SAFETY: iterator Advance 후 유효.
        let frame = unsafe { sl::SLSWindowIteratorGetBounds(it) };
        return Some((wid, frame));
    }
    None
}

/// active space 의 모든 창 중 `bundle_id` 앱의 첫 번째 suitable 창 frame 을 반환한다.
///
/// cursor centering 에서 focus target 창 frame 을 찾을 때 사용.
///
/// # Safety
/// 메인 스레드에서 호출해야 한다.
pub unsafe fn first_window_frame_for_bundle(
    cid: Cid,
    pid_to_bundle: &HashMap<i32, String>,
    target_bundle: &str,
) -> Option<CgRect> {
    // SAFETY: cid 유효.
    let sid = (unsafe { sl::active_space_sid(cid) })?;
    // SAFETY: thread-safe.
    let spaces = unsafe { OwnedCf::new(cf_array_from_sids(&[sid])) }?;
    let mut s_tags: u64 = 0;
    let mut c_tags: u64 = 0;
    // SAFETY: cid, spaces 유효.
    let wids_ref = unsafe {
        sl::SLSCopyWindowsWithOptionsAndTags(
            cid,
            0,
            spaces.as_ptr(),
            0,
            &raw mut s_tags,
            &raw mut c_tags,
        )
    };
    // SAFETY: +1 ref.
    let wids_owned = unsafe { OwnedCf::new(wids_ref) }?;
    // SAFETY: wids_owned 유효.
    if unsafe { sl::CFArrayGetCount(wids_owned.as_ptr()) } == 0 {
        return None;
    }
    // SAFETY: cid, wids_owned 유효.
    let query = unsafe { sl::SLSWindowQueryWindows(cid, wids_owned.as_ptr(), 0) };
    // SAFETY: +1 ref.
    let _q = (unsafe { OwnedCf::new(query) })?;
    // SAFETY: query 유효.
    let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
    // SAFETY: +1 ref.
    let _it = (unsafe { OwnedCf::new(it) })?;
    // SAFETY: it 유효.
    while unsafe { sl::SLSWindowIteratorAdvance(it) } {
        // SAFETY: Advance true → 유효.
        if !unsafe { is_suitable_window(it) } {
            continue;
        }
        // SAFETY: iterator Advance 후 유효.
        let wid = unsafe { sl::SLSWindowIteratorGetWindowID(it) };
        let mut owner_cid: Cid = 0;
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSGetWindowOwner(cid, wid, &raw mut owner_cid) };
        if owner_cid == 0 {
            continue;
        }
        let mut pid: i32 = 0;
        // SAFETY: owner_cid 유효.
        unsafe { sl::SLSConnectionGetPID(owner_cid, &raw mut pid) };
        if let Some(b) = pid_to_bundle.get(&pid)
            && b.as_str() == target_bundle
        {
            // SAFETY: iterator Advance 후 유효.
            return Some(unsafe { sl::SLSWindowIteratorGetBounds(it) });
        }
    }
    None
}

// ── 단위 테스트 ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use crate::sys::skylight::{CgPoint, CgRect, CgSize};

    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CgRect {
        CgRect {
            origin: CgPoint { x, y },
            size: CgSize {
                width: w,
                height: h,
            },
        }
    }

    fn win(wid: u32, x: f64, y: f64, w: f64, h: f64) -> WindowInfo {
        WindowInfo {
            wid,
            bundle_id: format!("app{wid}"),
            frame: rect(x, y, w, h),
        }
    }

    // ── directional_target ─────────────────────────────────────────────────

    #[test]
    fn direction_left_picks_nearest() {
        // wid=1 at x=0, wid=3 at x=400. from=wid=2 at x=200. dir=Left → wid=1.
        let cands = vec![
            win(1, 0.0, 0.0, 100.0, 100.0),
            win(3, 400.0, 0.0, 100.0, 100.0),
        ];
        let from = rect(200.0, 0.0, 100.0, 100.0);
        let result = directional_target(&cands, from, crate::actions::Direction::Left, 2);
        assert_eq!(result, Some(1));
    }

    #[test]
    fn direction_right_picks_nearest() {
        let cands = vec![
            win(1, 0.0, 0.0, 100.0, 100.0),
            win(3, 400.0, 0.0, 100.0, 100.0),
        ];
        let from = rect(200.0, 0.0, 100.0, 100.0);
        let result = directional_target(&cands, from, crate::actions::Direction::Right, 2);
        assert_eq!(result, Some(3));
    }

    #[test]
    fn direction_up_picks_window_above() {
        // y 축: 화면 top-left origin. Up = y 가 작은 쪽.
        let cands = vec![
            win(1, 0.0, 0.0, 100.0, 100.0),   // cy=50 (위)
            win(3, 0.0, 400.0, 100.0, 100.0), // cy=450 (아래)
        ];
        let from = rect(0.0, 200.0, 100.0, 100.0); // cy=250
        let result = directional_target(&cands, from, crate::actions::Direction::Up, 2);
        assert_eq!(result, Some(1));
    }

    #[test]
    fn direction_down_picks_window_below() {
        let cands = vec![
            win(1, 0.0, 0.0, 100.0, 100.0),
            win(3, 0.0, 400.0, 100.0, 100.0),
        ];
        let from = rect(0.0, 200.0, 100.0, 100.0);
        let result = directional_target(&cands, from, crate::actions::Direction::Down, 2);
        assert_eq!(result, Some(3));
    }

    #[test]
    fn direction_excludes_self() {
        let cands = vec![win(1, 0.0, 0.0, 100.0, 100.0)];
        let from = rect(0.0, 0.0, 100.0, 100.0);
        // exclude_wid=1 → 자기 자신 제외 → None.
        let result = directional_target(&cands, from, crate::actions::Direction::Left, 1);
        assert_eq!(result, None);
    }

    #[test]
    fn direction_tie_broken_by_wid() {
        // 같은 위치에 두 창. 더 작은 wid=1 선택.
        let cands = [
            win(5, 0.0, 0.0, 100.0, 100.0),
            win(1, 0.0, 0.0, 100.0, 100.0),
        ];
        let from = rect(200.0, 0.0, 100.0, 100.0);
        let result = directional_target(&cands, from, crate::actions::Direction::Left, 99);
        assert_eq!(result, Some(1), "더 작은 wid 선택");
    }

    #[test]
    fn direction_no_candidate_in_halfplane() {
        let cands = [win(1, 400.0, 0.0, 100.0, 100.0)];
        let from = rect(0.0, 0.0, 100.0, 100.0); // cx=50
        // Left 반평면: cx < 50 → wid=1 cx=450 → 오른쪽 → None.
        let result = directional_target(&cands, from, crate::actions::Direction::Left, 99);
        assert_eq!(result, None);
    }

    // ── cycle_target ───────────────────────────────────────────────────────

    #[test]
    fn cycle_next_basic() {
        let ordered = vec![1u32, 2, 3];
        assert_eq!(cycle_target(&ordered, 1, true), Some(2));
        assert_eq!(cycle_target(&ordered, 2, true), Some(3));
    }

    #[test]
    fn cycle_next_wraps() {
        let ordered = vec![1u32, 2, 3];
        assert_eq!(cycle_target(&ordered, 3, true), Some(1));
    }

    #[test]
    fn cycle_prev_basic() {
        let ordered = vec![1u32, 2, 3];
        assert_eq!(cycle_target(&ordered, 3, false), Some(2));
        assert_eq!(cycle_target(&ordered, 2, false), Some(1));
    }

    #[test]
    fn cycle_prev_wraps() {
        let ordered = vec![1u32, 2, 3];
        assert_eq!(cycle_target(&ordered, 1, false), Some(3));
    }

    #[test]
    fn cycle_empty() {
        let ordered: Vec<u32> = vec![];
        assert_eq!(cycle_target(&ordered, 1, true), None);
        assert_eq!(cycle_target(&ordered, 1, false), None);
    }

    #[test]
    fn cycle_current_not_in_list() {
        let ordered = vec![1u32, 2, 3];
        // 현재 창이 목록에 없으면 forward=첫 번째, backward=마지막.
        assert_eq!(cycle_target(&ordered, 99, true), Some(1));
        assert_eq!(cycle_target(&ordered, 99, false), Some(3));
    }

    #[test]
    fn cycle_single_window() {
        let ordered = vec![42u32];
        assert_eq!(cycle_target(&ordered, 42, true), Some(42));
        assert_eq!(cycle_target(&ordered, 42, false), Some(42));
    }

    // ── ordered_wids ──────────────────────────────────────────────────────

    #[test]
    fn ordered_wids_ws_then_floating() {
        let cands = vec![
            WindowInfo {
                wid: 10,
                bundle_id: "float".into(),
                frame: rect(0.0, 0.0, 10.0, 10.0),
            },
            WindowInfo {
                wid: 2,
                bundle_id: "wsapp".into(),
                frame: rect(0.0, 0.0, 10.0, 10.0),
            },
            WindowInfo {
                wid: 1,
                bundle_id: "wsapp".into(),
                frame: rect(0.0, 0.0, 10.0, 10.0),
            },
        ];
        let ws_apps = vec!["wsapp".to_owned()];
        let float_apps = vec!["float".to_owned()];
        let ordered = ordered_wids(&cands, &ws_apps, &float_apps);
        // wsapp 의 창이 먼저 (wid 오름차순: 1, 2), 그다음 float(10).
        assert_eq!(ordered, vec![1u32, 2, 10]);
    }
}
