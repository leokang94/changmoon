//! 하나의 SkyLight overlay 창을 표현하는 RAII 타입.
//!
//! # 출처
//! yabai v5.0.0 `src/border.c` (MIT, koekeishiya) 의 create/resize/move/order
//! 패턴을 Rust 로 재구현.  코드를 복사하지 않고 prose 설명 + extern.h 선언을 참고.
// SkyLight 창 RAII — 모든 unsafe 는 C API 호출.
#![allow(clippy::undocumented_unsafe_blocks)]
#![allow(clippy::doc_markdown)]
#![allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation
)]
#![allow(clippy::ptr_as_ptr, clippy::ref_as_ptr)]

use std::ffi::c_void;
use std::ptr::null_mut;

use changmoon_config::Color;

use crate::border::geometry::{
    border_frame, border_local_size, clamp_radius, color_to_cg, stroke_rect_local,
};
use crate::sys::skylight as sl;
use crate::sys::skylight::{
    CGContextRef, CGWindowID, CgPoint, CgRect, Cid, OwnedCf, TAG_FLOATING, TAG_IGNORE_EVENTS,
    TAG_NO_SHADOW, TAG_STICKY, TAG_YABAI_BORDER, cf_array_from_wids, disable_shadow,
    read_corner_radius,
};

/// macOS 26 이전 fallback corner radius (points).
const FALLBACK_RADIUS: f64 = 10.0;

/// 단일 border overlay 창.
///
/// 메인 스레드 전용 (`!Send`). Drop 시 SkyLight 창을 해제한다.
#[derive(Debug)]
pub struct BorderWindow {
    cid: Cid,
    wid: CGWindowID,
    ctx: CGContextRef,
    target_wid: CGWindowID,
    target_frame: CgRect,
    ordered_in: bool,
    width: f64,
    color: Color,
}

impl BorderWindow {
    /// 새 border 창을 만든다.
    ///
    /// - target 의 frame / level 을 읽어 초기 배치
    /// - FLOATING + IGNORE_EVENTS tag, shadow 없음, non-opaque, resolution 2.0
    /// - 초기에는 ordered out 상태로 생성; `show()` 로 표시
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
        // 1. 빈 region 으로 창 생성 (yabai v5 패턴).
        let null_rect = CgRect::NULL;
        let mut region: *mut c_void = null_mut();
        // SAFETY: null_rect 는 valid CGRect; region 은 출력 포인터.
        if unsafe { sl::CGSNewRegionWithRect(&raw const null_rect, &raw mut region) } != 0 {
            tracing::warn!(target_wid, "CGSNewRegionWithRect 실패");
            return None;
        }
        let region_owned = unsafe { OwnedCf::new(region) }?;

        let mut wid: CGWindowID = 0;
        // SAFETY: cid 유효, region 은 OwnedCf 를 통해 살아있음.
        let err =
            unsafe { sl::SLSNewWindow(cid, 2, 0.0, 0.0, region_owned.as_ptr(), &raw mut wid) };
        if err != 0 || wid == 0 {
            tracing::warn!(target_wid, err, "SLSNewWindow 실패");
            return None;
        }
        tracing::debug!(wid, target_wid, "border 창 생성");

        // 2. Tag 설정: FLOATING + IGNORE_EVENTS + NO_SHADOW + YABAI_BORDER.
        let tags_set = TAG_FLOATING | TAG_IGNORE_EVENTS | TAG_NO_SHADOW | TAG_YABAI_BORDER;
        // SAFETY: wid 는 방금 생성된 유효한 창.
        unsafe { sl::SLSSetWindowTags(cid, wid, &raw const tags_set, 64) };

        // 3. 그림자 없애기.
        // SAFETY: cid, wid 유효.
        unsafe { disable_shadow(wid) };

        // 4. Resolution 2.0 (Retina).
        // SAFETY: wid 유효.
        unsafe { sl::SLSSetWindowResolution(cid, wid, 2.0) };

        // 5. Non-opaque (투명도 활성화).
        // SAFETY: wid 유효.
        unsafe { sl::SLSSetWindowOpacity(cid, wid, false) };

        // 6. Level = target level.
        // SAFETY: wid 유효.
        unsafe { sl::SLSSetWindowLevel(cid, wid, target_level) };

        // 7. CGContext 획득.
        // SAFETY: wid 유효, options=null 허용.
        let ctx = unsafe { sl::SLWindowContextCreate(cid, wid, null_mut()) };
        if ctx.is_null() {
            tracing::warn!(wid, "SLWindowContextCreate 실패");
            // SAFETY: wid 유효.
            unsafe { sl::SLSReleaseWindow(cid, wid) };
            return None;
        }

        let mut bw = Self {
            cid,
            wid,
            ctx,
            target_wid,
            target_frame,
            ordered_in: false,
            width,
            color,
        };

        // 8. 초기 shape + draw.
        unsafe { bw.reshape_and_draw(false) };

        Some(bw)
    }

    /// border 창 ID.
    #[allow(dead_code)]
    pub fn wid(&self) -> CGWindowID {
        self.wid
    }

    /// 색상을 변경하고 다시 그린다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn set_color_and_redraw(&mut self, color: Color) {
        self.color = color;
        if self.ordered_in {
            unsafe { self.redraw_only() };
        }
    }

    /// target 이 이동했을 때 border 창을 같이 이동한다 (redraw 없음, yabai v5 806 패턴).
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn update_position(&mut self, target_frame: CgRect) {
        self.target_frame = target_frame;
        if !self.ordered_in {
            return;
        }
        let bf = border_frame(target_frame, self.width);
        // SAFETY: cid, wid 유효; origin 은 stack.
        unsafe { sl::SLSMoveWindow(self.cid, self.wid, &raw const bf.origin) };
    }

    /// target 크기가 변했을 때 창 shape 를 재설정하고 다시 그린다.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn reshape_and_redraw_for_target(&mut self, target_frame: CgRect) {
        self.target_frame = target_frame;
        unsafe { self.reshape_and_draw(self.ordered_in) };
    }

    /// target 에 맞춰 창을 화면에 표시한다.
    ///
    /// space 를 target 과 맞추고, target level 을 복사하고, target 바로 아래 ordering.
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn show(&mut self, target_wid: CGWindowID, target_level: i32) {
        self.target_wid = target_wid;

        // Level 갱신.
        // SAFETY: cid, wid 유효.
        unsafe { sl::SLSSetWindowLevel(self.cid, self.wid, target_level) };

        // Space 보정.
        unsafe { self.ensure_same_space() };

        // target 바로 아래 ordering.
        // SAFETY: cid, wid, target_wid 유효.
        unsafe { sl::SLSOrderWindow(self.cid, self.wid, -1, self.target_wid) };
        self.ordered_in = true;
    }

    /// border 창을 화면에서 숨긴다 (ordered out).
    ///
    /// # Safety
    /// 메인 스레드에서 호출해야 한다.
    pub unsafe fn hide(&mut self) {
        if self.ordered_in {
            // SAFETY: cid, wid 유효; rel_wid=0 = out.
            unsafe { sl::SLSOrderWindow(self.cid, self.wid, 0, 0) };
            self.ordered_in = false;
        }
    }

    /// target 이 바뀌었을 때 (focus change) border 를 새 target 에 맞게 갱신.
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
        self.target_frame = new_target_frame;
        self.color = color;

        unsafe { sl::SLSSetWindowLevel(self.cid, self.wid, new_target_level) };
        // ordered_in 상태를 넘겨 불필요한 disable/reenable update 를 피함.
        let was_in = self.ordered_in;
        unsafe { self.reshape_and_draw(was_in) };
        // border 가 숨겨진 상태였으면 새 target 아래 표시.
        if !was_in {
            unsafe { self.show(new_target_wid, new_target_level) };
        }
    }

    // ── 내부 메서드 ───────────────────────────────────────────────────────────

    /// shape 재설정 + 그리기. ordered_in 이 true 면 disable/reenable update 사용.
    ///
    /// # Safety
    /// cid, wid, ctx 유효. 메인 스레드.
    unsafe fn reshape_and_draw(&mut self, was_ordered_in: bool) {
        let bf = border_frame(self.target_frame, self.width);
        // region 은 global coords 로 생성.
        let mut region: *mut c_void = null_mut();
        // SAFETY: bf 는 valid CgRect.
        let err = unsafe { sl::CGSNewRegionWithRect(&raw const bf, &raw mut region) };
        if err != 0 {
            tracing::warn!(self.wid, "reshape: CGSNewRegionWithRect 실패 ({})", err);
            return;
        }
        let Some(region_owned) = (unsafe { OwnedCf::new(region) }) else {
            return;
        };

        if was_ordered_in {
            // SAFETY: cid 유효.
            unsafe { sl::SLSDisableUpdate(self.cid) };
            // SAFETY: cid, wid 유효; order out.
            unsafe { sl::SLSOrderWindow(self.cid, self.wid, 0, 0) };
        }

        // shape 갱신 (global region, offset 0).
        // SAFETY: cid, wid, region 유효.
        unsafe { sl::SLSSetWindowShape(self.cid, self.wid, 0.0, 0.0, region_owned.as_ptr()) };

        // 그리기.
        unsafe { self.draw_content() };

        if was_ordered_in {
            // SAFETY: 위에서 ordered out 했으므로 target_wid 아래 ordering 가능.
            unsafe { sl::SLSOrderWindow(self.cid, self.wid, -1, self.target_wid) };
            // SAFETY: cid 유효.
            unsafe { sl::SLSReenableUpdate(self.cid) };
            self.ordered_in = true;
        }

        // Space 보정 (새 창 위치 반영).
        if was_ordered_in {
            unsafe { self.ensure_same_space() };
        }
    }

    /// context 를 지우고 stroke 를 그린다.
    ///
    /// # Safety
    /// ctx, cid, wid 유효. 메인 스레드.
    unsafe fn draw_content(&mut self) {
        let sr = stroke_rect_local(self.target_frame, self.width);
        let border_sz = border_local_size(self.target_frame, self.width);

        // corner radius 조회 (iterator 를 직접 열어서 읽음).
        let radius = unsafe { self.query_corner_radius() };

        let (rx, ry) = clamp_radius(radius, sr);
        let (stroke_r, stroke_g, stroke_b, stroke_a) = color_to_cg(self.color);

        // CG 그리기.
        // SAFETY: ctx 는 SLWindowContextCreate 에서 얻은 유효한 context.
        unsafe {
            use sl::{
                CGContextAddPath, CGContextAddRect, CGContextBeginPath, CGContextClearRect,
                CGContextEOClip, CGContextFlush, CGContextRestoreGState, CGContextSaveGState,
                CGContextSetLineWidth, CGContextSetRGBStrokeColor, CGContextStrokePath,
            };
            use sl::{CGPathCreateWithRoundedRect, CGPathRelease};

            let full_rect = CgRect {
                origin: CgPoint { x: 0.0, y: 0.0 },
                size: border_sz,
            };

            // 컨텍스트 초기화.
            CGContextClearRect(self.ctx, full_rect);

            // GState 저장 (clip 초기화용).
            CGContextSaveGState(self.ctx);

            // Even-odd clip: outer rect 와 target rounded rect 의 차집합.
            let clip_path = CGPathCreateWithRoundedRect(sr, rx, ry, null_mut());
            if !clip_path.is_null() {
                CGContextBeginPath(self.ctx);
                CGContextAddRect(self.ctx, full_rect);
                CGContextAddPath(self.ctx, clip_path);
                CGContextEOClip(self.ctx);
                CGPathRelease(clip_path);
            }

            // Stroke.
            CGContextSetLineWidth(self.ctx, self.width);
            CGContextSetRGBStrokeColor(self.ctx, stroke_r, stroke_g, stroke_b, stroke_a);

            let stroke_path = CGPathCreateWithRoundedRect(sr, rx, ry, null_mut());
            if !stroke_path.is_null() {
                CGContextBeginPath(self.ctx);
                CGContextAddPath(self.ctx, stroke_path);
                CGContextStrokePath(self.ctx);
                CGPathRelease(stroke_path);
            }

            // GState 복원 (clip 해제).
            CGContextRestoreGState(self.ctx);

            // Context flush → compositor 에 전달.
            CGContextFlush(self.ctx);
        }
    }

    /// redraw 만 (shape 변경 없음).
    ///
    /// # Safety
    /// 메인 스레드.
    unsafe fn redraw_only(&mut self) {
        unsafe { self.draw_content() };
    }

    /// target 의 corner radius 를 window query iterator 로 읽는다.
    ///
    /// # Safety
    /// cid 유효.
    unsafe fn query_corner_radius(&self) -> f64 {
        // wid → CFArray<SInt32> → query → iterator → GetCornerRadii.
        let Some(wids_arr_ptr) = (unsafe { OwnedCf::new(cf_array_from_wids(&[self.target_wid])) })
        else {
            return FALLBACK_RADIUS;
        };
        let query = unsafe { sl::SLSWindowQueryWindows(self.cid, wids_arr_ptr.as_ptr(), 0) };
        let Some(_query_owned) = (unsafe { OwnedCf::new(query) }) else {
            return FALLBACK_RADIUS;
        };
        let it = unsafe { sl::SLSWindowQueryResultCopyWindows(query) };
        let Some(_it_owned) = (unsafe { OwnedCf::new(it) }) else {
            return FALLBACK_RADIUS;
        };
        if !unsafe { sl::SLSWindowIteratorAdvance(it) } {
            return FALLBACK_RADIUS;
        }
        // SAFETY: it 는 Advance 가 true 를 반환했으므로 유효.
        unsafe { read_corner_radius(it, FALLBACK_RADIUS) }
    }

    /// target 과 같은 space 에 있도록 border 창을 이동한다.
    ///
    /// target 이 여러 space 에 있으면 sticky tag 적용.
    ///
    /// # Safety
    /// cid, wid, target_wid 유효. 메인 스레드.
    unsafe fn ensure_same_space(&mut self) {
        let Some(wids_arr_ptr) = (unsafe { OwnedCf::new(cf_array_from_wids(&[self.target_wid])) })
        else {
            return;
        };
        // SAFETY: cid, wids_arr_ptr 유효; selector 0x7 = all spaces.
        let spaces = unsafe { sl::SLSCopySpacesForWindows(self.cid, 0x7, wids_arr_ptr.as_ptr()) };
        let Some(spaces_owned) = (unsafe { OwnedCf::new(spaces) }) else {
            return;
        };
        let count = unsafe { sl::CFArrayGetCount(spaces_owned.as_ptr()) };

        if count > 1 {
            // sticky.
            let sticky = TAG_STICKY;
            // SAFETY: cid, wid 유효.
            unsafe { sl::SLSSetWindowTags(self.cid, self.wid, &raw const sticky, 64) };
        } else if count == 1 {
            // sticky 해제.
            let sticky = TAG_STICKY;
            // SAFETY: cid, wid 유효.
            unsafe { sl::SLSClearWindowTags(self.cid, self.wid, &raw const sticky, 64) };

            // 첫 space 로 이동.
            let sid_ptr = unsafe { sl::CFArrayGetValueAtIndex(spaces_owned.as_ptr(), 0) };
            if !sid_ptr.is_null() {
                let mut sid: i64 = 0;
                unsafe {
                    sl::CFNumberGetValue(
                        sid_ptr,
                        sl::K_CF_NUMBER_S_INT64_TYPE,
                        &raw mut sid as *mut c_void,
                    )
                };
                if sid != 0 {
                    let Some(bwids) = (unsafe { OwnedCf::new(cf_array_from_wids(&[self.wid])) })
                    else {
                        return;
                    };
                    // SAFETY: cid, bwids, sid 유효.
                    unsafe {
                        sl::SLSMoveWindowsToManagedSpace(self.cid, bwids.as_ptr(), sid as u64);
                    }
                }
            }
        }
    }
}

impl Drop for BorderWindow {
    fn drop(&mut self) {
        // SAFETY: cid, wid, ctx 는 생성 시 유효성 확인됨; Drop 은 한 번만 호출.
        unsafe {
            // 먼저 화면에서 제거.
            sl::SLSOrderWindow(self.cid, self.wid, 0, 0);
            // Context 해제.
            sl::CGContextRelease(self.ctx);
            // 창 해제.
            sl::SLSReleaseWindow(self.cid, self.wid);
        }
        tracing::debug!(wid = self.wid, "border 창 해제");
    }
}

// SAFETY: BorderWindow 는 메인 스레드에서만 생성·사용.
// raw pointer 필드로 인해 auto-Send 가 막혀 있으므로 수동으로 !Send 를 명시할 필요 없음.
// (raw pointer 는 기본적으로 !Send + !Sync)
