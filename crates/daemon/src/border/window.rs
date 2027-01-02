//! focused window border: [`OverlayWindow`] + `CAShapeLayer`.
//!
//! - stroke: target edge 위의 rounded rect 를 `width` 로 stroke 한다.
//! - mask: 바깥 rect ∪ rounded rect 를 even-odd 로 채운 layer 를 mask 로 써서 stroke 의
//!   안쪽 절반을 지운다. 그래서 창 밖으로 `width / 2` 만 보이고, 반투명 창 안쪽엔 아무것도 그리지 않는다.
//! - 이동(806)은 `SLSMoveWindow`, 크기 변경(807)은 frame + path 갱신.
//!
//! layer 트리는 `WindowServer` 가 그리므로 daemon footprint 가 target 크기와 무관하다
//! (M3 측정: 1740×1115 pt @2x 에서 `CGContext` 단일 창 58 MB → 11 MB).
//!
//! 출처: move/order/space 처리는 yabai (MIT) 의 패턴을 Rust 로 다시 구현했다.

use std::ptr::null_mut;

use changmoon_config::Color;
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{MainThreadMarker, msg_send};
use objc2_foundation::{NSPoint, NSRect, NSSize, ns_string};
use objc2_quartz_core::{CALayer, CAShapeLayer};

use crate::border::geometry::{
    border_frame, border_local_size, clamp_radius, color_to_cg, stroke_rect_local,
};
use crate::border::overlay::OverlayWindow;
use crate::sys::skylight::{
    self as sl, CGColorRef, CGMutablePathRef, CGPathRef, CGWindowID, CgPoint, CgRect, Cid, OwnedCf,
    cf_array_from_wids, read_corner_radius,
};

/// `SLSWindowIteratorGetCornerRadii` 가 없을 때(macOS 26 이전) 쓰는 corner radius (points).
const FALLBACK_RADIUS: f64 = 10.0;

// ── CoreGraphics 헬퍼 ─────────────────────────────────────────────────────────

/// +1 `CGColorRef`. drop 시 해제한다.
struct OwnedColor(CGColorRef);

impl OwnedColor {
    fn rgba((r, g, b, a): (f64, f64, f64, f64)) -> Self {
        let components = [r, g, b, a];
        // SAFETY: CoreGraphics color 함수는 thread-safe 하고, 반환된 color space·color 는 +1 이다.
        // color space 는 color 생성 직후 해제하고, color 는 `Drop` 에서 해제한다.
        unsafe {
            let cs = sl::CGColorSpaceCreateDeviceRGB();
            let color = sl::CGColorCreate(cs, components.as_ptr());
            sl::CGColorSpaceRelease(cs);
            Self(color)
        }
    }
}

impl Drop for OwnedColor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `rgba` 에서 얻은 +1 color.
            unsafe { sl::CGColorRelease(self.0) };
        }
    }
}

/// +1 `CGPathRef`. drop 시 해제한다.
struct OwnedPath(CGPathRef);

impl OwnedPath {
    /// rounded rect stroke 경로.
    fn rounded_rect(rect: CgRect, rx: f64, ry: f64) -> Self {
        // SAFETY: `CGPathCreateWithRoundedRect` 는 thread-safe, +1 path(또는 null) 를 돌려준다.
        Self(unsafe { sl::CGPathCreateWithRoundedRect(rect, rx, ry, null_mut()) })
    }

    /// even-odd mask 경로: `outer` rect + `inner` rounded rect.
    fn even_odd_mask(outer: CgRect, inner: CgRect, rx: f64, ry: f64) -> Self {
        let inner_path = Self::rounded_rect(inner, rx, ry);
        // SAFETY: `CGPathCreateMutable` 은 +1 mutable path 를 돌려주고, 이후 add 호출은 그 path 에만 쓴다.
        // `inner_path` 는 null 검사 후에만 넘긴다.
        let path: CGMutablePathRef = unsafe {
            let path = sl::CGPathCreateMutable();
            sl::CGPathAddRect(path, null_mut(), outer);
            if !inner_path.0.is_null() {
                sl::CGPathAddPath(path, null_mut(), inner_path.0);
            }
            path
        };
        Self(path)
    }
}

impl Drop for OwnedPath {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: 생성자에서 얻은 +1 path.
            unsafe { sl::CGPathRelease(self.0) };
        }
    }
}

/// target 창의 corner radius 를 SkyLight iterator 로 읽는다.
fn query_corner_radius(cid: Cid, target_wid: CGWindowID) -> f64 {
    // SAFETY: SkyLight query/iterator 는 +1 CF 객체(또는 null) 를 돌려주고 `OwnedCf` 가 해제한다.
    // iterator 값은 `Advance` 가 true 를 돌려준 뒤에만 읽는다.
    unsafe {
        let Some(arr) = OwnedCf::new(cf_array_from_wids(&[target_wid])) else {
            return FALLBACK_RADIUS;
        };
        let query = sl::SLSWindowQueryWindows(cid, arr.as_ptr(), 0);
        let Some(_query) = OwnedCf::new(query) else {
            return FALLBACK_RADIUS;
        };
        let it = sl::SLSWindowQueryResultCopyWindows(query);
        let Some(_it) = OwnedCf::new(it) else {
            return FALLBACK_RADIUS;
        };
        if !sl::SLSWindowIteratorAdvance(it) {
            return FALLBACK_RADIUS;
        }
        read_corner_radius(it, FALLBACK_RADIUS)
    }
}

/// `CATransaction` 을 암묵적 애니메이션 없이 감싼다.
fn without_implicit_animation(f: impl FnOnce()) {
    let cat = AnyClass::get(c"CATransaction").expect("QuartzCore 의 CATransaction class");
    // SAFETY: `begin`/`setDisableActions:`/`commit` 은 타입이 맞는 CATransaction class method 이고,
    // begin·commit 을 짝지어 호출한다.
    unsafe {
        let _: () = msg_send![cat, begin];
        let _: () = msg_send![cat, setDisableActions: true];
    }
    f();
    // SAFETY: 위의 begin 과 짝.
    unsafe {
        let _: () = msg_send![cat, commit];
    }
}

// ── CA layer 구성 ─────────────────────────────────────────────────────────────

/// border 의 layer 두 개. `shape` 가 root 에 붙고 `mask` 는 그 mask 다.
#[derive(Debug)]
struct BorderLayers {
    shape: Retained<CAShapeLayer>,
    mask: Retained<CAShapeLayer>,
}

impl BorderLayers {
    /// layer 를 만들어 `root` 에 붙인다.
    fn attach(root: &CALayer) -> Self {
        let shape = CAShapeLayer::new();
        let mask = CAShapeLayer::new();
        let white = OwnedColor::rgba((1.0, 1.0, 1.0, 1.0));
        let clear = OwnedColor::rgba((0.0, 0.0, 0.0, 0.0));
        // SAFETY: 타입이 맞는 CAShapeLayer/CALayer setter 다. `kCAFillRuleEvenOdd` 의 값은 "even-odd".
        // CGColor 는 layer 가 retain 하므로 이 함수가 끝나며 해제해도 된다.
        unsafe {
            let _: () = msg_send![&mask, setFillRule: ns_string!("even-odd")];
            let _: () = msg_send![&mask, setFillColor: white.0];
            let _: () = msg_send![&shape, setFillColor: clear.0];
            let _: () = msg_send![&shape, setMask: &*mask];
            let _: () = msg_send![root, addSublayer: &*shape];
        }
        Self { shape, mask }
    }

    /// target 크기·width·radius 로 경로를 다시 만든다.
    fn set_geometry(&self, target_frame: CgRect, width: f64, radius: f64) {
        let size = border_local_size(target_frame, width);
        let stroke_rect = stroke_rect_local(target_frame, width);
        let (rx, ry) = clamp_radius(radius, stroke_rect);
        let full = CgRect {
            origin: CgPoint { x: 0.0, y: 0.0 },
            size,
        };
        let layer_frame = NSRect {
            origin: NSPoint { x: 0.0, y: 0.0 },
            size: NSSize {
                width: size.width,
                height: size.height,
            },
        };
        let stroke = OwnedPath::rounded_rect(stroke_rect, rx, ry);
        let mask = OwnedPath::even_odd_mask(full, stroke_rect, rx, ry);
        // SAFETY: 타입이 맞는 setter 다. layer 가 CGPath 를 copy/retain 하므로 이후 해제해도 된다.
        unsafe {
            let _: () = msg_send![&self.mask, setFrame: layer_frame];
            let _: () = msg_send![&self.mask, setPath: mask.0];
            let _: () = msg_send![&self.shape, setFrame: layer_frame];
            let _: () = msg_send![&self.shape, setPath: stroke.0];
            let _: () = msg_send![&self.shape, setLineWidth: width];
        }
    }

    fn set_color(&self, color: Color) {
        let cg = OwnedColor::rgba(color_to_cg(color));
        // SAFETY: 타입이 맞는 setter, layer 가 CGColor 를 retain 한다.
        unsafe {
            let _: () = msg_send![&self.shape, setStrokeColor: cg.0];
        }
    }
}

// ── BorderWindow ──────────────────────────────────────────────────────────────

/// focused(또는 inactive) window 하나의 border.
///
/// 메인 스레드 전용. `pub unsafe fn` 의 safety 조건은 모두 "메인 스레드에서 호출" 이다.
#[derive(Debug)]
pub struct BorderWindow {
    overlay: OverlayWindow,
    layers: BorderLayers,
    target_wid: CGWindowID,
    ordered_in: bool,
    width: f64,
    color: Color,
    corner_radius: f64,
}

impl BorderWindow {
    /// 새 border 를 만든다. 처음엔 ordered out 상태이고 [`Self::show`] 로 표시한다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn new(
        cid: Cid,
        target_wid: CGWindowID,
        target_frame: CgRect,
        target_level: i32,
        width: f64,
        color: Color,
    ) -> Option<Self> {
        // SAFETY: 호출자가 메인 스레드를 보장한다.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let corner_radius = query_corner_radius(cid, target_wid);
        let Some(mut overlay) = OverlayWindow::new(mtm, cid, border_frame(target_frame, width))
        else {
            tracing::warn!(target_wid, "BorderWindow: OverlayWindow 생성 실패");
            return None;
        };
        overlay.set_level(target_level);

        let root = overlay.root_layer();
        let mut layers = None;
        without_implicit_animation(|| {
            let l = BorderLayers::attach(&root);
            l.set_geometry(target_frame, width, corner_radius);
            l.set_color(color);
            layers = Some(l);
        });
        let layers = layers.expect("without_implicit_animation 은 closure 를 한 번 실행한다");

        tracing::debug!(wid = overlay.wid(), target_wid, "BorderWindow 생성");
        Some(Self {
            overlay,
            layers,
            target_wid,
            ordered_in: false,
            width,
            color,
            corner_radius,
        })
    }

    /// 색상을 바꾼다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn set_color_and_redraw(&mut self, color: Color) {
        self.color = color;
        without_implicit_animation(|| self.layers.set_color(color));
    }

    /// target 이 이동했을 때 border 를 같이 옮긴다 (다시 그리지 않음).
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn update_position(&mut self, target_frame: CgRect) {
        if self.ordered_in {
            self.overlay
                .move_to(border_frame(target_frame, self.width).origin);
        }
    }

    /// target 크기가 바뀌었을 때 frame 과 경로를 갱신한다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn reshape_and_redraw_for_target(&mut self, target_frame: CgRect) {
        self.corner_radius = query_corner_radius(self.overlay.cid(), self.target_wid);
        self.apply_frame(target_frame);
    }

    /// target 과 같은 space 로 옮기고, target level 로 target 바로 아래에 표시한다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn show(&mut self, target_wid: CGWindowID, target_level: i32) {
        self.target_wid = target_wid;
        self.overlay.follow_target_space(target_wid);
        self.overlay.order_below_target(target_wid, target_level);
        self.ordered_in = true;
    }

    /// 화면에서 내린다 (ordered out).
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn hide(&mut self) {
        if self.ordered_in {
            self.overlay.hide();
            self.ordered_in = false;
        }
    }

    /// focus 가 다른 창으로 옮겨 갔을 때 border 를 새 target 에 맞춘다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn retarget(
        &mut self,
        new_target_wid: CGWindowID,
        new_target_frame: CgRect,
        new_target_level: i32,
        color: Color,
    ) {
        self.target_wid = new_target_wid;
        self.color = color;
        self.corner_radius = query_corner_radius(self.overlay.cid(), new_target_wid);
        self.overlay.set_level(new_target_level);
        self.apply_frame(new_target_frame);
        without_implicit_animation(|| self.layers.set_color(color));
        // SAFETY: 이 함수의 호출자가 메인 스레드를 보장한다.
        unsafe { self.show(new_target_wid, new_target_level) };
    }

    /// overlay frame 과 layer 경로를 `target_frame` 에 맞춘다.
    fn apply_frame(&mut self, target_frame: CgRect) {
        self.overlay
            .set_frame(border_frame(target_frame, self.width));
        let (width, radius) = (self.width, self.corner_radius);
        without_implicit_animation(|| {
            self.layers.set_geometry(target_frame, width, radius);
        });
    }
}
