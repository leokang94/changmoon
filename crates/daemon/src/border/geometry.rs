//! Border 창 배치·그리기에 쓰이는 순수 함수.
//!
//! 모든 단위는 **points** (SkyLight 좌표계, top-left origin).
//! 외부 상태 없음 → unit test 가능.

use changmoon_config::BorderStyle;

use crate::sys::skylight::{CgPoint, CgRect, CgSize};

// ── Border 창 frame ───────────────────────────────────────────────────────────

/// target 창의 frame 에서 border 창 frame 을 계산한다.
///
/// border 창은 target 의 edge 를 중심으로 `width / 2` 가 보이도록
/// target 외부에 배치된다. `pad = width / 2.0 + 2.0` 만큼 outset.
///
/// JankyBorders: frame = target outset by (width + 8), stroke on edge.
/// 본 구현: frame = target outset by (width/2 + 2), stroke on edge — spec §5.
#[inline]
#[must_use]
pub fn border_frame(target: CgRect, width: f64) -> CgRect {
    let pad = width / 2.0 + 2.0;
    target.outset(pad, pad)
}

// ── Stroke rect (로컬 좌표계) ──────────────────────────────────────────────────

/// border 창의 로컬 좌표계에서 stroke 경로 rect 를 반환한다.
///
/// border 창 frame 이 `border_frame(target, width)` 로 계산되었을 때,
/// target 의 edge 는 border 창 로컬 좌표에서 `{pad, pad, target.w, target.h}`.
/// stroke 를 이 rect 위에 그리면 선의 바깥 절반(`width/2`)이 보인다.
#[inline]
#[must_use]
pub fn stroke_rect_local(target: CgRect, width: f64) -> CgRect {
    let pad = width / 2.0 + 2.0;
    CgRect {
        origin: CgPoint { x: pad, y: pad },
        size: CgSize {
            width: target.size.width,
            height: target.size.height,
        },
    }
}

/// border 창 전체 크기 (로컬 좌표계).
#[inline]
#[must_use]
pub fn border_local_size(target: CgRect, width: f64) -> CgSize {
    let pad = width / 2.0 + 2.0;
    CgSize {
        width: target.size.width + 2.0 * pad,
        height: target.size.height + 2.0 * pad,
    }
}

/// border 창 전체 로컬 rect (origin = {0,0}).
#[allow(dead_code)]
#[inline]
#[must_use]
pub fn border_local_frame(target: CgRect, width: f64) -> CgRect {
    CgRect {
        origin: CgPoint { x: 0.0, y: 0.0 },
        size: border_local_size(target, width),
    }
}

// ── Corner radius ─────────────────────────────────────────────────────────────

/// corner radius 를 stroke rect 의 반(half) 이하로 clamp 한다.
/// (너무 크면 `CGPathCreateWithRoundedRect` 가 비정상 경로를 생성할 수 있음)
#[inline]
#[must_use]
pub fn clamp_radius(radius: f64, rect: CgRect) -> (f64, f64) {
    let half_w = rect.size.width / 2.0;
    let half_h = rect.size.height / 2.0;
    (radius.min(half_w).max(0.0), radius.min(half_h).max(0.0))
}

/// OS 가 반환한 corner radius 와 `BorderStyle` 로 실제 사용할 (rx, ry) 를 반환한다.
///
/// - `BorderStyle::Square`: radius 0.
/// - `BorderStyle::Round` + fallback(`use_fallback=true`): `fallback_radius` 사용.
/// - `BorderStyle::Round` + fallback(`use_fallback=false`): `os_radius` 사용.
/// - clamp 적용.
#[allow(dead_code)]
#[inline]
#[must_use]
pub fn effective_radius(
    os_radius: f64,
    use_fallback: bool,
    fallback_radius: f64,
    style: BorderStyle,
    stroke_rect: CgRect,
) -> (f64, f64) {
    let r = match style {
        BorderStyle::Square => 0.0,
        BorderStyle::Round => {
            if use_fallback {
                fallback_radius
            } else {
                os_radius
            }
        }
    };
    clamp_radius(r, stroke_rect)
}

// ── Color 변환 ────────────────────────────────────────────────────────────────

/// `changmoon_config::Color` → CoreGraphics RGBA (0.0–1.0).
#[inline]
#[must_use]
pub fn color_to_cg(c: changmoon_config::Color) -> (f64, f64, f64, f64) {
    (
        f64::from(c.r) / 255.0,
        f64::from(c.g) / 255.0,
        f64::from(c.b) / 255.0,
        f64::from(c.a) / 255.0,
    )
}

// ── 좌표 변환 ─────────────────────────────────────────────────────────────────

/// SkyLight(top-left origin) y → Cocoa(bottom-left origin) y.
///
/// 두 좌표계 모두 **primary display**(menu bar 가 있는 display) 기준 global 좌표다.
/// 그래서 `primary_height` 는 primary display 의 높이여야 한다 — `NSScreen.mainScreen`
/// (key window 가 있는 screen) 의 높이를 쓰면 key window 가 다른 monitor 로 갈 때 위치가 틀어진다.
#[inline]
#[must_use]
pub fn sl_to_cocoa_y(sl_y: f64, rect_height: f64, primary_height: f64) -> f64 {
    primary_height - sl_y - rect_height
}

// ── 단위 테스트 ───────────────────────────────────────────────────────────────

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use changmoon_config::BorderStyle;

    use super::*;
    use crate::sys::skylight::{
        TAG_ATTACHED, TAG_DOCUMENT, TAG_FLOATING, TAG_IGNORE_CYCLE, TAG_MINIATURIZED, TAG_MODAL,
    };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CgRect {
        CgRect {
            origin: CgPoint { x, y },
            size: CgSize {
                width: w,
                height: h,
            },
        }
    }

    // ── border_frame ──────────────────────────────────────────────────────────

    #[test]
    fn border_frame_width10() {
        // width=10 → pad = 5 + 2 = 7
        let target = rect(100.0, 200.0, 400.0, 300.0);
        let bf = border_frame(target, 10.0);
        assert_eq!(bf.origin.x, 93.0);
        assert_eq!(bf.origin.y, 193.0);
        assert_eq!(bf.size.width, 414.0);
        assert_eq!(bf.size.height, 314.0);
    }

    #[test]
    fn border_frame_zero_width() {
        let target = rect(0.0, 0.0, 100.0, 100.0);
        let bf = border_frame(target, 0.0);
        // pad = 2.0
        assert_eq!(bf.origin.x, -2.0);
        assert_eq!(bf.size.width, 104.0);
    }

    // ── stroke_rect_local ─────────────────────────────────────────────────────

    #[test]
    fn stroke_rect_local_width10() {
        let target = rect(100.0, 200.0, 400.0, 300.0);
        let sr = stroke_rect_local(target, 10.0);
        // pad = 7
        assert_eq!(sr.origin.x, 7.0);
        assert_eq!(sr.origin.y, 7.0);
        assert_eq!(sr.size.width, 400.0);
        assert_eq!(sr.size.height, 300.0);
    }

    // ── clamp_radius ──────────────────────────────────────────────────────────

    #[test]
    fn clamp_radius_no_clamp() {
        let r = rect(0.0, 0.0, 400.0, 300.0);
        let (rx, ry) = clamp_radius(10.0, r);
        assert_eq!(rx, 10.0);
        assert_eq!(ry, 10.0);
    }

    #[test]
    fn clamp_radius_clamp_to_half() {
        // 너무 작은 창: 10x10, radius 20 → clamp to 5
        let r = rect(0.0, 0.0, 10.0, 10.0);
        let (rx, ry) = clamp_radius(20.0, r);
        assert_eq!(rx, 5.0);
        assert_eq!(ry, 5.0);
    }

    #[test]
    fn clamp_radius_zero() {
        let r = rect(0.0, 0.0, 400.0, 300.0);
        let (rx, ry) = clamp_radius(0.0, r);
        assert_eq!(rx, 0.0);
        assert_eq!(ry, 0.0);
    }

    // ── effective_radius ──────────────────────────────────────────────────────

    #[test]
    fn effective_radius_square() {
        let r = rect(0.0, 0.0, 400.0, 300.0);
        let (rx, ry) = effective_radius(16.0, false, 10.0, BorderStyle::Square, r);
        assert_eq!(rx, 0.0);
        assert_eq!(ry, 0.0);
    }

    #[test]
    fn effective_radius_round_os() {
        let r = rect(0.0, 0.0, 400.0, 300.0);
        let (rx, ry) = effective_radius(16.0, false, 10.0, BorderStyle::Round, r);
        assert_eq!(rx, 16.0);
        assert_eq!(ry, 16.0);
    }

    #[test]
    fn effective_radius_round_fallback() {
        let r = rect(0.0, 0.0, 400.0, 300.0);
        let (rx, ry) = effective_radius(16.0, true, 10.0, BorderStyle::Round, r);
        assert_eq!(rx, 10.0);
        assert_eq!(ry, 10.0);
    }

    // ── color_to_cg ──────────────────────────────────────────────────────────

    #[test]
    fn color_to_cg_white_opaque() {
        let c = changmoon_config::Color::rgb(255, 255, 255);
        let (r, g, b, a) = color_to_cg(c);
        assert!((r - 1.0).abs() < 1e-9);
        assert!((g - 1.0).abs() < 1e-9);
        assert!((b - 1.0).abs() < 1e-9);
        assert!((a - 1.0).abs() < 1e-9);
    }

    #[test]
    fn color_to_cg_transparent() {
        let c = changmoon_config::Color::TRANSPARENT;
        let (r, g, b, a) = color_to_cg(c);
        assert_eq!(r, 0.0);
        assert_eq!(g, 0.0);
        assert_eq!(b, 0.0);
        assert_eq!(a, 0.0);
    }

    #[test]
    fn color_to_cg_pink() {
        // #F081CD (기본 active color)
        let c = changmoon_config::Color::rgb(0xf0, 0x81, 0xcd);
        let (r, g, b, a) = color_to_cg(c);
        assert!((r - f64::from(0xf0_u8) / 255.0).abs() < 1e-9);
        assert!((g - f64::from(0x81_u8) / 255.0).abs() < 1e-9);
        assert!((b - f64::from(0xcd_u8) / 255.0).abs() < 1e-9);
        assert!((a - 1.0).abs() < 1e-9);
    }

    // ── suitability ───────────────────────────────────────────────────────────

    /// tag 비트 조합으로 suitability 를 테스트.
    ///
    /// 실제 `is_suitable_window` 와 동일한 로직: 음성 플래그만 확인.
    fn suitable_tags(tags: u64, parent: u32, w: f64, h: f64) -> bool {
        // parent != 0 이면 unsuitable
        if parent != 0 {
            return false;
        }
        // 음성 플래그: attached, ignore_cycle, miniaturized
        if tags & TAG_ATTACHED != 0 || tags & TAG_IGNORE_CYCLE != 0 || tags & TAG_MINIATURIZED != 0
        {
            return false;
        }
        // 최소 크기
        w >= 30.0 && h >= 30.0
    }

    #[test]
    fn suitability_document_window() {
        // TAG_DOCUMENT 창은 negative flag 없음 → suitable
        assert!(suitable_tags(TAG_DOCUMENT, 0, 400.0, 300.0));
    }

    #[test]
    fn suitability_no_tags_window() {
        // 태그 없는 일반 창 (Finder·TextEdit 등) → suitable
        assert!(suitable_tags(0, 0, 400.0, 300.0));
    }

    #[test]
    fn suitability_floating_modal() {
        // floating + modal = 모달 다이얼로그 → suitable
        let tags = TAG_FLOATING | TAG_MODAL;
        assert!(suitable_tags(tags, 0, 200.0, 150.0));
    }

    #[test]
    fn suitability_bare_floating() {
        // floating alone (panel 등) — 음성 flag 없으므로 suitable (크기가 충분하면)
        assert!(suitable_tags(TAG_FLOATING, 0, 400.0, 300.0));
    }

    #[test]
    fn suitability_has_parent() {
        // 부모가 있으면 unsuitable
        assert!(!suitable_tags(0, 42, 400.0, 300.0));
    }

    #[test]
    fn suitability_attached() {
        assert!(!suitable_tags(TAG_DOCUMENT | TAG_ATTACHED, 0, 400.0, 300.0));
    }

    #[test]
    fn suitability_ignore_cycle() {
        assert!(!suitable_tags(
            TAG_DOCUMENT | TAG_IGNORE_CYCLE,
            0,
            400.0,
            300.0
        ));
    }

    #[test]
    fn suitability_miniaturized() {
        // miniaturized 창은 unsuitable
        assert!(!suitable_tags(TAG_MINIATURIZED, 0, 400.0, 300.0));
    }

    #[test]
    fn suitability_too_small() {
        assert!(!suitable_tags(0, 0, 20.0, 20.0));
    }

    // ── sl_to_cocoa_y ─────────────────────────────────────────────────────────

    #[test]
    fn sl_to_cocoa_y_basic() {
        // SkyLight y=39, h=1115, screen_height=1169 → Cocoa y = 1169-39-1115 = 15
        let cy = sl_to_cocoa_y(39.0, 1115.0, 1169.0);
        assert!((cy - 15.0).abs() < 1e-9);
    }

    #[test]
    fn sl_to_cocoa_y_top_of_screen() {
        // SkyLight y=0, h=100, screen_height=1169 → Cocoa y = 1069
        let cy = sl_to_cocoa_y(0.0, 100.0, 1169.0);
        assert!((cy - 1069.0).abs() < 1e-9);
    }

    #[test]
    fn sl_to_cocoa_y_display_above_primary() {
        // primary 위쪽에 놓인 외부 monitor 의 창은 SkyLight y 가 음수다.
        // primary 높이 1117, 창 y=-1394, h=1378 → Cocoa y = 1117 + 1394 - 1378 = 1133 (primary 위)
        let cy = sl_to_cocoa_y(-1394.0, 1378.0, 1117.0);
        assert!((cy - 1133.0).abs() < 1e-9);
    }
}
