//! Display 열거·할당.
//!
//! [`current_displays`] 는 `NSScreen.screens` 로 연결된 모든 디스플레이를 열거한다.
//! [`match_monitors`] 는 `[[monitors]]` 항목을 연결된 display 에 연결하고,
//! [`assign`] 은 workspace 들을 display 에 할당한다. 둘 다 순수 함수다.
//! [`display_for_point`] 는 좌표로 display 를 찾는다.

use std::collections::{HashMap, HashSet};
use std::ptr::null_mut;

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSRect, NSString};

use crate::border::geometry::sl_to_cocoa_y;
use changmoon_config::{Monitor, WorkspaceItem};

use crate::sys::skylight::{
    CFStringRef, CFUUIDCreateString, CFUUIDRef, CGDisplayBounds, CGDisplayCreateUUIDFromDisplayID,
    CGMainDisplayID, CgPoint, CgRect, CgSize, OwnedCf, cf_string_to_string,
};

/// 연결된 디스플레이 정보.
#[derive(Debug, Clone)]
pub struct DisplayInfo {
    /// `CGDirectDisplayID`.
    #[allow(dead_code)]
    pub id: u32,
    /// `CGDisplayCreateUUIDFromDisplayID` 문자열 (소문자). 비어 있으면 UUID 조회 실패.
    pub uuid: String,
    /// `NSScreen.localizedName`.
    pub name: String,
    /// global top-left 기준 좌표 (CG/SkyLight 좌표계, top-left origin).
    pub frame: CgRect,
    /// menu bar·Dock 을 뺀 영역 (`NSScreen.visibleFrame`), `frame` 과 같은 좌표계.
    pub visible_frame: CgRect,
    /// `CGMainDisplayID() == id`.
    pub is_main: bool,
}

/// 연결된 모든 디스플레이를 열거한다.
///
/// # Safety
/// 메인 스레드에서 호출해야 한다 (`NSScreen.screens` 는 메인 스레드 메서드).
pub unsafe fn current_displays() -> Vec<DisplayInfo> {
    // SAFETY: NSScreen.screens 는 메인 스레드 메서드.
    let screens: *mut AnyObject = unsafe { msg_send![objc2::class!(NSScreen), screens] };
    if screens.is_null() {
        return Vec::new();
    }
    // SAFETY: screens 는 NSArray.
    let count: usize = unsafe { msg_send![screens, count] };
    let main_id = CGMainDisplayID();
    // Cocoa(bottom-left) ↔ CG(top-left) 변환 기준은 primary display 높이.
    let primary_height = CGDisplayBounds(main_id).size.height;
    let mut result = Vec::with_capacity(count);

    for i in 0..count {
        // SAFETY: i < count.
        let screen: *mut AnyObject = unsafe { msg_send![screens, objectAtIndex: i] };
        if screen.is_null() {
            continue;
        }

        // deviceDescription → NSNumber("NSScreenNumber") → display_id.
        // SAFETY: deviceDescription 는 메인 스레드 NSDictionary 메서드.
        let desc: *mut AnyObject = unsafe { msg_send![screen, deviceDescription] };
        if desc.is_null() {
            continue;
        }
        let key = NSString::from_str("NSScreenNumber");
        // SAFETY: objectForKey: 는 NSDictionary 메서드.
        let num_obj: *mut AnyObject = unsafe { msg_send![desc, objectForKey: &*key] };
        if num_obj.is_null() {
            continue;
        }
        // SAFETY: num_obj 는 NSNumber; unsignedIntValue 는 NSNumber 메서드.
        let display_id: u32 = unsafe { msg_send![num_obj, unsignedIntValue] };
        if display_id == 0 {
            continue;
        }

        // localizedName.
        // SAFETY: localizedName 는 NSScreen 메서드.
        let name_obj: *mut AnyObject = unsafe { msg_send![screen, localizedName] };
        let name = if name_obj.is_null() {
            String::new()
        } else {
            // SAFETY: name_obj 는 autorelease NSString; 런 루프 pool 범위 안.
            unsafe { &*(name_obj.cast::<NSString>()) }.to_string()
        };

        // UUID.
        // SAFETY: CGDisplayCreateUUIDFromDisplayID 는 thread-safe.
        let uuid = unsafe { display_uuid(display_id) };

        // frame: CGDisplayBounds 는 CG 좌표계 (top-left origin, primary display 기준).
        let frame = CGDisplayBounds(display_id);

        // SAFETY: visibleFrame 는 NSRect 를 반환하는 NSScreen 메서드.
        let vf: NSRect = unsafe { msg_send![screen, visibleFrame] };
        let visible_frame = CgRect {
            origin: CgPoint {
                x: vf.origin.x,
                // 같은 공식이 양방향 변환이다 (primary_height - y - h).
                y: sl_to_cocoa_y(vf.origin.y, vf.size.height, primary_height),
            },
            size: CgSize {
                width: vf.size.width,
                height: vf.size.height,
            },
        };

        let is_main = display_id == main_id;
        result.push(DisplayInfo {
            id: display_id,
            uuid,
            name,
            frame,
            visible_frame,
            is_main,
        });
    }
    result
}

/// `CGDirectDisplayID` → UUID 문자열 (소문자).
///
/// # Safety
/// thread-safe (`CGDisplay` 함수는 thread-safe).
unsafe fn display_uuid(display_id: u32) -> String {
    // SAFETY: CGDisplayCreateUUIDFromDisplayID 는 thread-safe; +1 ref 반환.
    let uuid_ref: CFUUIDRef = unsafe { CGDisplayCreateUUIDFromDisplayID(display_id) };
    if uuid_ref.is_null() {
        return String::new();
    }
    // SAFETY: uuid_ref 는 +1 ref CFUUIDRef.
    let _uuid_owned = unsafe { OwnedCf::new(uuid_ref) };
    // SAFETY: CFUUIDCreateString 는 thread-safe; uuid_ref 는 유효한 CFUUID; +1 ref 반환.
    let str_ref: CFStringRef = unsafe { CFUUIDCreateString(null_mut(), uuid_ref) };
    if str_ref.is_null() {
        return String::new();
    }
    // SAFETY: str_ref 는 +1 ref CFStringRef.
    let _str_owned = unsafe { OwnedCf::new(str_ref) };
    // SAFETY: str_ref 는 유효한 CFString.
    unsafe { cf_string_to_string(str_ref) }
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// `[[monitors]]` 항목을 연결된 display 에 연결한다.
///
/// 반환값: `Vec<Option<String>>` (인덱스 = `monitors` 내 위치, 값 = display uuid, 연결 안 됨 = `None`).
///
/// uuid 일치(대소문자 무시)가 우선이고, 없으면 이름으로 찾는다.
/// 이름 매칭은 이미 다른 monitor 가 점유한 display 를 제외한다.
pub fn match_monitors(monitors: &[Monitor], displays: &[DisplayInfo]) -> Vec<Option<String>> {
    let mut matched: Vec<Option<String>> = vec![None; monitors.len()];
    let mut claimed: HashSet<&str> = HashSet::new();

    // UUID pass
    for (mi, mon) in monitors.iter().enumerate() {
        if let Some(muuid) = &mon.uuid
            && let Some(d) = displays.iter().find(|d| d.uuid.eq_ignore_ascii_case(muuid))
        {
            matched[mi] = Some(d.uuid.clone());
            claimed.insert(d.uuid.as_str());
        }
    }

    // Name pass (점유되지 않은 display 에서만)
    for (mi, mon) in monitors.iter().enumerate() {
        if matched[mi].is_some() {
            continue;
        }
        if let Some(d) = displays
            .iter()
            .filter(|d| !claimed.contains(d.uuid.as_str()))
            .find(|d| d.name == mon.name)
        {
            matched[mi] = Some(d.uuid.clone());
            claimed.insert(d.uuid.as_str());
        }
    }
    matched
}

/// workspace 들을 display 에 할당한다.
///
/// 반환값: `Vec<String>` (인덱스 = `workspaces` 내 위치, 값 = display uuid).
///
/// 할당 규칙:
/// 1. monitor 를 display 에 연결한다 ([`match_monitors`]).
/// 2. 연결된 monitor 에 포함된 workspace → 그 display.
/// 3. 연결 안 된 monitor 에 속하거나, 어떤 monitor 에도 없으면 → main display.
pub fn assign(
    workspaces: &[WorkspaceItem],
    monitors: &[Monitor],
    displays: &[DisplayInfo],
) -> Vec<String> {
    let main_uuid = displays
        .iter()
        .find(|d| d.is_main)
        .map(|d| d.uuid.clone())
        .unwrap_or_default();
    let monitor_display = match_monitors(monitors, displays);

    // workspace → monitor index
    let mut ws_to_monitor: HashMap<usize, usize> = HashMap::new();
    for (mi, mon) in monitors.iter().enumerate() {
        for ws_name in &mon.workspaces {
            if let Some(wi) = workspaces.iter().position(|w| w.name == *ws_name) {
                ws_to_monitor.insert(wi, mi);
            }
        }
    }

    (0..workspaces.len())
        .map(|wi| {
            ws_to_monitor
                .get(&wi)
                .and_then(|&mi| monitor_display[mi].clone())
                .unwrap_or_else(|| main_uuid.clone())
        })
        .collect()
}

/// 좌표 (x, y) 를 포함하는 display 를 반환한다.
///
/// 창의 중앙 좌표로 어느 display 에 있는지 찾는 데 쓴다.
/// 복수 display 가 겹치면 목록의 앞쪽 display 가 선택된다.
pub fn display_for_point(displays: &[DisplayInfo], x: f64, y: f64) -> Option<&DisplayInfo> {
    displays.iter().find(|d| {
        let f = &d.frame;
        x >= f.origin.x
            && x < f.origin.x + f.size.width
            && y >= f.origin.y
            && y < f.origin.y + f.size.height
    })
}

// ── 단위 테스트 ────────────────────────────────────────────────────────────

/// 테스트용 display. `x` 에서 시작하는 2560×1440 display 이고, 위쪽 25 pt 가 menu bar 다.
#[cfg(test)]
pub(super) fn test_display(id: u32, uuid: &str, name: &str, is_main: bool, x: f64) -> DisplayInfo {
    let frame = CgRect {
        origin: CgPoint { x, y: 0.0 },
        size: CgSize {
            width: 2560.0,
            height: 1440.0,
        },
    };
    DisplayInfo {
        id,
        uuid: uuid.to_ascii_lowercase(),
        name: name.into(),
        frame,
        visible_frame: CgRect {
            origin: CgPoint { x, y: 25.0 },
            size: CgSize {
                width: 2560.0,
                height: 1415.0,
            },
        },
        is_main,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(name: &str) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: None,
            open_apps_on_activation: false,
            apps: vec![],
        }
    }

    fn mon(name: &str, uuid: Option<&str>, workspaces: &[&str]) -> Monitor {
        Monitor {
            name: name.into(),
            uuid: uuid.map(str::to_owned),
            workspaces: workspaces.iter().map(|&s| s.to_owned()).collect(),
            apps: vec![],
        }
    }

    fn disp(id: u32, uuid: &str, name: &str, is_main: bool, x: f64) -> DisplayInfo {
        test_display(id, uuid, name, is_main, x)
    }

    const MAIN: &str = "aaaaaa";
    const SEC: &str = "bbbbbb";

    #[test]
    fn uuid_wins_over_name() {
        // monitor 의 uuid 가 main display 를 가리키지만, name 은 secondary 와 같음.
        // uuid 우선이므로 main 에 할당돼야 한다.
        let ws_items = vec![ws("A")];
        let monitors = vec![mon("Secondary", Some(MAIN), &["A"])];
        let displays = vec![
            disp(1, MAIN, "Main", true, 0.0),
            disp(2, SEC, "Secondary", false, 2560.0),
        ];
        let result = assign(&ws_items, &monitors, &displays);
        assert_eq!(result, vec![MAIN.to_owned()]);
    }

    #[test]
    fn name_fallback() {
        // uuid 없이 name 으로 secondary 에 할당.
        let ws_items = vec![ws("A")];
        let monitors = vec![mon("Secondary", None, &["A"])];
        let displays = vec![
            disp(1, MAIN, "Main", true, 0.0),
            disp(2, SEC, "Secondary", false, 2560.0),
        ];
        let result = assign(&ws_items, &monitors, &displays);
        assert_eq!(result, vec![SEC.to_owned()]);
    }

    #[test]
    fn disconnected_monitor_falls_back_to_main() {
        // uuid 가 연결된 display 에 없으면 main 으로 fallback.
        let ws_items = vec![ws("A")];
        let monitors = vec![mon("NotConnected", Some("cccccc"), &["A"])];
        let displays = vec![disp(1, MAIN, "Main", true, 0.0)];
        let result = assign(&ws_items, &monitors, &displays);
        assert_eq!(result, vec![MAIN.to_owned()]);
    }

    #[test]
    fn unlisted_workspace_falls_back_to_main() {
        // B 는 어떤 monitor 에도 없음 → main.
        let ws_items = vec![ws("A"), ws("B")];
        let monitors = vec![mon("Secondary", Some(SEC), &["A"])];
        let displays = vec![
            disp(1, MAIN, "Main", true, 0.0),
            disp(2, SEC, "Secondary", false, 2560.0),
        ];
        let result = assign(&ws_items, &monitors, &displays);
        assert_eq!(result, vec![SEC.to_owned(), MAIN.to_owned()]);
    }

    #[test]
    fn same_name_different_uuid() {
        // 두 monitor 가 동일한 name 이지만 uuid 가 다름 → 각자 uuid 로 올바르게 할당.
        let ws_items = vec![ws("A"), ws("B")];
        let monitors = vec![
            mon("Display", Some(MAIN), &["A"]),
            mon("Display", Some(SEC), &["B"]),
        ];
        let displays = vec![
            disp(1, MAIN, "Display", true, 0.0),
            disp(2, SEC, "Display", false, 2560.0),
        ];
        let result = assign(&ws_items, &monitors, &displays);
        assert_eq!(result, vec![MAIN.to_owned(), SEC.to_owned()]);
    }

    #[test]
    fn display_for_point_basic() {
        let displays = vec![
            disp(1, MAIN, "Main", true, 0.0),
            disp(2, SEC, "Secondary", false, 2560.0),
        ];
        // main display 안
        let d = display_for_point(&displays, 100.0, 200.0).unwrap();
        assert_eq!(d.uuid, MAIN);
        // secondary display 안
        let d = display_for_point(&displays, 3000.0, 200.0).unwrap();
        assert_eq!(d.uuid, SEC);
        // 어디에도 없음
        assert!(display_for_point(&displays, -100.0, 200.0).is_none());
    }
}
