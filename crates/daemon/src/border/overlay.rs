//! target 창 기준으로 배치하는 투명 click-through overlay 창.
//!
//! [`OverlayWindow`] 는 `NSWindow` 의 content view layer 에 `CALayer` 트리를 호스팅한다.
//! border 는 여기에 `CAShapeLayer` 를 붙이고, M6 focus effect 는 CA 애니메이션이나
//! `CAMetalLayer` 를 붙인다.
//!
//! # 왜 `NSWindow` + Core Animation 인가
//! M1 은 `SLSNewWindow` 에 `CGContext` 로 직접 그려, target 크기만 한 backing store 가
//! daemon 의 `phys_footprint` 에 잡혔다 (2542×1392 pt @2x 에서 54 MB). layer 트리는
//! `WindowServer` 가 그리므로 daemon 쪽 비용이 창 크기와 무관하다 (M3 실측 11 MB).
//!
//! z-order·space·이동은 우리 connection 의 SkyLight API 를 `windowNumber` 에 직접 쓴다.
//! - 이동(806): `SLSMoveWindow` — AppKit 을 거치지 않아 drag 중 끌림이 없다.
//! - 크기 변경(807): `setFrame:display:` 를 `CATransaction` 애니메이션 없이.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::CALayer;

use crate::border::geometry::sl_to_cocoa_y;
use crate::sys::skylight::{
    self as sl, CGDisplayBounds, CGMainDisplayID, CGWindowID, CgPoint, CgRect, Cid, OwnedCf,
    TAG_STICKY, cf_array_from_wids,
};

// ── 좌표 변환 ────────────────────────────────────────────────────────────────

/// primary display(menu bar 가 있는 display) 높이. global 좌표의 기준이다.
///
/// 매번 읽는다 — display 구성이 바뀌어도 캐시가 낡지 않고, 호출 빈도(창 생성·resize)에 비해 싸다.
fn primary_display_height() -> f64 {
    CGDisplayBounds(CGMainDisplayID()).size.height
}

/// SkyLight frame(top-left origin) → `NSRect`(bottom-left origin, points).
fn sl_to_ns_rect(sl_frame: CgRect) -> NSRect {
    NSRect {
        origin: NSPoint {
            x: sl_frame.origin.x,
            y: sl_to_cocoa_y(
                sl_frame.origin.y,
                sl_frame.size.height,
                primary_display_height(),
            ),
        },
        size: NSSize {
            width: sl_frame.size.width,
            height: sl_frame.size.height,
        },
    }
}

/// `NSWindow.windowNumber` 를 SkyLight window ID 로.
fn window_id(win: &NSWindow) -> CGWindowID {
    u32::try_from(win.windowNumber()).expect("ordered 가능한 NSWindow 의 windowNumber 는 양의 u32")
}

// ── CA transaction 헬퍼 ──────────────────────────────────────────────────────

fn ca_transaction_class() -> &'static AnyClass {
    AnyClass::get(c"CATransaction").expect("QuartzCore 의 CATransaction class")
}

/// `CATransaction begin` + `setDisableActions:YES`.
fn ca_begin_no_anim() {
    let cls = ca_transaction_class();
    // SAFETY: `begin`, `setDisableActions:` 는 인자·반환 타입이 맞는 CATransaction class method.
    unsafe {
        let _: () = msg_send![cls, begin];
        let _: () = msg_send![cls, setDisableActions: true];
    }
}

/// `CATransaction commit`.
fn ca_commit() {
    // SAFETY: `commit` 은 반환값 없는 CATransaction class method. 짝이 되는 begin 은 호출자 책임.
    unsafe {
        let _: () = msg_send![ca_transaction_class(), commit];
    }
}

// ── OverlayWindow ─────────────────────────────────────────────────────────────

/// 투명 click-through overlay 창.
///
/// 메인 스레드 전용. Drop 시 ordered out 한다.
#[derive(Debug)]
pub struct OverlayWindow {
    cid: Cid,
    nswindow: Retained<NSWindow>,
    ordered: bool,
}

impl OverlayWindow {
    /// 새 overlay 창을 만든다. 아직 ordered out 상태다.
    ///
    /// `frame` 은 SkyLight 좌표 (top-left origin, points).
    pub fn new(mtm: MainThreadMarker, cid: Cid, frame: CgRect) -> Option<Self> {
        let alloc = NSWindow::alloc(mtm);
        // SAFETY: `initWithContentRect:styleMask:backing:defer:` 의 인자 타입이 맞다
        // (NSRect, NSWindowStyleMask, NSBackingStoreType=NSUInteger 2 = buffered, BOOL).
        let win: Retained<NSWindow> = unsafe {
            msg_send![alloc,
                initWithContentRect: sl_to_ns_rect(frame),
                styleMask: NSWindowStyleMask::empty(),
                backing: 2_usize,
                defer: false
            ]
        };

        let ns_color = AnyClass::get(c"NSColor").expect("AppKit 의 NSColor class");
        // SAFETY: 모두 메인 스레드에서 호출하는, 타입이 맞는 NSWindow/NSColor 메서드다.
        // collectionBehavior 1 | 16 = CanJoinAllSpaces | Stationary.
        unsafe {
            let clear: *mut AnyObject = msg_send![ns_color, clearColor];
            let _: () = msg_send![&win, setOpaque: false];
            let _: () = msg_send![&win, setBackgroundColor: clear];
            let _: () = msg_send![&win, setHasShadow: false];
            let _: () = msg_send![&win, setIgnoresMouseEvents: true];
            let _: () = msg_send![&win, setReleasedWhenClosed: false];
            let _: () = msg_send![&win, setCollectionBehavior: (1_usize | 16_usize)];
        }

        // SAFETY: borderless NSWindow 는 content view 를 갖고, `setWantsLayer:YES` 뒤에는
        // `layer` 가 non-nil 이다. 배경색 nil 은 투명.
        unsafe {
            let view: *mut AnyObject = msg_send![&win, contentView];
            if view.is_null() {
                tracing::warn!(cid, "NSWindow contentView nil");
                return None;
            }
            let _: () = msg_send![view, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![view, layer];
            let _: () = msg_send![layer, setBackgroundColor: std::ptr::null::<c_void>()];
        }

        let wid = window_id(&win);
        let tags = sl::TAG_FLOATING
            | sl::TAG_IGNORE_EVENTS
            | sl::TAG_NO_SHADOW
            | sl::TAG_YABAI_BORDER
            | sl::TAG_IGNORE_CYCLE;
        // SAFETY: `wid` 는 우리 connection(`cid`)이 소유한 창이고, `tags` 는 64 bit 값을 가리킨다.
        unsafe {
            sl::SLSSetWindowTags(cid, wid, &raw const tags, 64);
            sl::SLSSetWindowOpacity(cid, wid, false);
        }

        tracing::debug!(wid, "OverlayWindow 생성");
        Some(Self {
            cid,
            nswindow: win,
            ordered: false,
        })
    }

    /// SkyLight window ID.
    pub fn wid(&self) -> CGWindowID {
        window_id(&self.nswindow)
    }

    /// SkyLight connection ID.
    pub fn cid(&self) -> Cid {
        self.cid
    }

    /// content view 의 backing `CALayer`. sublayer 를 여기에 붙인다.
    pub fn root_layer(&self) -> Retained<CALayer> {
        // SAFETY: `new` 에서 `setWantsLayer:YES` 한 content view 라 `layer` 는 non-nil CALayer 다.
        // `Retained::retain` 으로 +1 해 소유한다.
        unsafe {
            let view: *mut AnyObject = msg_send![&self.nswindow, contentView];
            let raw: *mut CALayer = msg_send![view, layer];
            Retained::retain(raw).expect("wantsLayer 인 content view 의 layer")
        }
    }

    // ── Ordering ─────────────────────────────────────────────────────────────

    /// target level 로 맞추고 target **바로 아래**에 둔다 (border).
    pub fn order_below_target(&mut self, target_wid: CGWindowID, target_level: i32) {
        self.order_relative(target_wid, target_level, -1);
    }

    /// target level 로 맞추고 target **바로 위**에 둔다 (focus effect).
    #[expect(dead_code, reason = "M6 focus effects 에서 사용")]
    pub fn order_above_target(&mut self, target_wid: CGWindowID, target_level: i32) {
        self.order_relative(target_wid, target_level, 1);
    }

    /// `mode`: `NSWindowBelow`(-1) / `NSWindowAbove`(1).
    ///
    /// level·순서는 AppKit(`setLevel:`, `orderWindow:relativeTo:`)으로 지정한다. SkyLight
    /// `SLSOrderWindow` 만 쓰면 AppKit 이 창을 계속 ordered out 으로 알고 있어 화면에 나타나지 않고
    /// (macOS 27 실측, `kCGWindowIsOnscreen` 없음), AppKit 으로 order 하면 `NSWindow.level` 이
    /// SkyLight level 을 덮어쓴다. `relativeTo:` 는 다른 앱 창의 global window number 도 받는다.
    fn order_relative(&mut self, target_wid: CGWindowID, target_level: i32, mode: isize) {
        self.set_level(target_level);
        // SAFETY: `orderWindow:relativeTo:` 는 (NSWindowOrderingMode, NSInteger) 를 받는 NSWindow 메서드.
        unsafe {
            let _: () = msg_send![
                &self.nswindow,
                orderWindow: mode,
                relativeTo: isize::try_from(target_wid).unwrap_or(0)
            ];
        }
        self.ordered = true;
        tracing::debug!(wid = self.wid(), target_wid, mode, "overlay ordered");
    }

    /// ordered out.
    pub fn hide(&mut self) {
        if self.ordered {
            // SAFETY: `orderOut:` 는 sender(nil 허용) 를 받는 NSWindow 메서드.
            unsafe {
                let _: () = msg_send![&self.nswindow, orderOut: std::ptr::null::<c_void>()];
            }
            self.ordered = false;
        }
    }

    /// window level 만 바꾼다 (`NSWindow.level` 이 SkyLight level 로 반영된다).
    pub fn set_level(&mut self, level: i32) {
        // SAFETY: `setLevel:` 는 NSInteger 를 받는 NSWindow 메서드.
        unsafe {
            let _: () = msg_send![&self.nswindow, setLevel: isize::try_from(level).unwrap_or(0)];
        }
    }

    // ── 위치·크기 ────────────────────────────────────────────────────────────

    /// SkyLight 로 바로 옮긴다 (806 이동 이벤트).
    pub fn move_to(&mut self, origin: CgPoint) {
        // SAFETY: 우리 connection 의 창, `origin` 은 stack 값을 가리킨다.
        unsafe { sl::SLSMoveWindow(self.cid, self.wid(), &raw const origin) };
    }

    /// frame 을 바꾼다 (807 resize 이벤트). 암묵적 CA 애니메이션은 끈다.
    pub fn set_frame(&mut self, frame: CgRect) {
        let ns_frame = sl_to_ns_rect(frame);
        ca_begin_no_anim();
        // SAFETY: `setFrame:display:` 는 (NSRect, BOOL) 을 받는 NSWindow 메서드, 메인 스레드.
        unsafe {
            let _: () = msg_send![&self.nswindow, setFrame: ns_frame, display: false];
        }
        ca_commit();
    }

    // ── Space ────────────────────────────────────────────────────────────────

    /// target 과 같은 space 에 둔다. target 이 여러 space 에 걸치면 sticky.
    pub fn follow_target_space(&mut self, target_wid: CGWindowID) {
        let wid = self.wid();
        // SAFETY: `cf_array_from_wids` 는 +1 CFArray 를 돌려주고 `OwnedCf` 가 해제를 맡는다.
        let Some(target_arr) = (unsafe { OwnedCf::new(cf_array_from_wids(&[target_wid])) }) else {
            return;
        };
        // SAFETY: selector 0x7 = 모든 space. 반환값은 +1 CFArray(또는 null) 라 `OwnedCf` 로 감싼다.
        let Some(spaces) = (unsafe {
            OwnedCf::new(sl::SLSCopySpacesForWindows(
                self.cid,
                0x7,
                target_arr.as_ptr(),
            ))
        }) else {
            return;
        };
        // SAFETY: `spaces` 는 유효한 CFArray.
        let count = unsafe { sl::CFArrayGetCount(spaces.as_ptr()) };

        let sticky = TAG_STICKY;
        if count > 1 {
            // SAFETY: 우리 창에 64 bit tag 를 설정한다.
            unsafe { sl::SLSSetWindowTags(self.cid, wid, &raw const sticky, 64) };
            return;
        }
        if count != 1 {
            return;
        }
        // SAFETY: 위와 같다 (해제).
        unsafe { sl::SLSClearWindowTags(self.cid, wid, &raw const sticky, 64) };

        // SAFETY: count == 1 이라 index 0 은 범위 안이다. 값은 배열이 소유한 CFNumber.
        let sid_ref = unsafe { sl::CFArrayGetValueAtIndex(spaces.as_ptr(), 0) };
        if sid_ref.is_null() {
            return;
        }
        let mut sid: i64 = 0;
        // SAFETY: `sid_ref` 는 CFNumber(SInt64), 출력 버퍼는 i64.
        unsafe {
            sl::CFNumberGetValue(
                sid_ref,
                sl::K_CF_NUMBER_S_INT64_TYPE,
                (&raw mut sid).cast::<c_void>(),
            );
        }
        if sid == 0 {
            return;
        }
        // SAFETY: 위의 CFArray 생성과 같다.
        let Some(own_arr) = (unsafe { OwnedCf::new(cf_array_from_wids(&[wid])) }) else {
            return;
        };
        // SAFETY: 우리 창 배열과 유효한 space ID.
        unsafe {
            sl::SLSMoveWindowsToManagedSpace(self.cid, own_arr.as_ptr(), sid.cast_unsigned());
        };
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        // SAFETY: `orderOut:` 는 sender(nil 허용) 를 받는 NSWindow 메서드. Drop 은 메인 스레드에서만 일어난다.
        unsafe {
            let _: () = msg_send![&self.nswindow, orderOut: std::ptr::null::<c_void>()];
        }
        tracing::debug!(wid = self.wid(), "OverlayWindow 해제");
    }
}
