//! SkyLight / CoreFoundation / CoreGraphics FFI 바인딩 및 안전한 래퍼.
//!
//! # 출처 (라이센스 표시)
//! - **yabai** (koekeishiya, MIT): `src/misc/extern.h`, `src/border.c` 의 함수 선언·
//!   geometry 패턴 참고. 각 함수 옆에 "yabai" 주석 표기.
//! - **glide** (tmandry et al., MIT OR Apache-2.0): `src/sys/window_server.rs` 의
//!   `SLSRegisterConnectionNotifyProc` / `SLSRegisterNotifyProc` 선언 참고.
//! - **rift** (acsandmann, Apache-2.0): `src/sys/skylight.rs` 의 tag bitflag,
//!   event 번호, iterator 함수 참고.
//!
//! JankyBorders(GPL)·OmniWM(GPL)·cgs(GPL)·riftborders(AGPL) 의 코드는
//! 가져오지 않았으며, 동작 이해용 prose 에서만 참고했다.

// FFI 파일 — 모든 unsafe 블록은 C API 호출이므로 SAFETY 주석 개별 생략 허용.
// doc_markdown: C 타입 이름에 백틱 없이 쓰는 것을 허용.
#![allow(clippy::undocumented_unsafe_blocks)]
#![allow(clippy::doc_markdown)]

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::LazyLock;

// ── 기본 타입 ──────────────────────────────────────────────────────────────────

/// SkyLight / CGS connection ID.
pub type Cid = i32;
/// CoreGraphics error code.
pub type CGError = i32;
/// SkyLight window identifier.
pub type CGWindowID = u32;
/// CF 타입의 raw pointer (opaque).
pub type CFTypeRef = *mut c_void;
/// CFArray raw pointer.
pub type CFArrayRef = *mut c_void;
/// CFString raw pointer.
pub type CFStringRef = *mut c_void;
/// CFUUID raw pointer.
pub type CFUUIDRef = *mut c_void;
/// CGContext raw pointer (SLWindowContextCreate 반환).
pub type CGContextRef = *mut c_void;
/// CGMutablePath raw pointer (mutable CGPath).
pub type CGMutablePathRef = *mut c_void;
/// CGColor raw pointer.
pub type CGColorRef = *mut c_void;
/// CGColorSpace raw pointer.
pub type CGColorSpaceRef = *mut c_void;
/// CGPath raw pointer.
pub type CGPathRef = *mut c_void;

/// macOS ProcessSerialNumber: `[lowLongOfPSN, highLongOfPSN]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessSerialNumber(pub u32, pub u32);

/// 2D 좌표 (points, top-left origin).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CgPoint {
    pub x: f64,
    pub y: f64,
}

/// 2D 크기 (points).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CgSize {
    pub width: f64,
    pub height: f64,
}

/// 사각형 (top-left origin, points).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CgRect {
    pub origin: CgPoint,
    pub size: CgSize,
}

impl CgRect {
    /// `CgRect::NULL` — 빈 직사각형 (SkyLight 창 생성 시 초기 region 용).
    pub const NULL: Self = Self {
        origin: CgPoint { x: 0.0, y: 0.0 },
        size: CgSize {
            width: 0.0,
            height: 0.0,
        },
    };

    /// `dx`, `dy` 만큼 바깥쪽으로 확장(inset 음수 = 확장).
    pub fn outset(self, dx: f64, dy: f64) -> Self {
        Self {
            origin: CgPoint {
                x: self.origin.x - dx,
                y: self.origin.y - dy,
            },
            size: CgSize {
                width: (self.size.width + 2.0 * dx).max(0.0),
                height: (self.size.height + 2.0 * dy).max(0.0),
            },
        }
    }
}

// ── CFNumber type 상수 (kCFNumberXxxType) ────────────────────────────────────

pub const K_CF_NUMBER_S_INT32_TYPE: i32 = 3;
pub const K_CF_NUMBER_S_INT64_TYPE: i32 = 4;
pub const K_CF_NUMBER_FLOAT64_TYPE: i32 = 13;

// ── SkyLight window tag bits ──────────────────────────────────────────────────
// 출처: rift src/sys/skylight.rs (Apache-2.0)

/// tag bit 0: 일반 document/standard 창.
#[allow(dead_code)]
pub const TAG_DOCUMENT: u64 = 1 << 0;
/// tag bit 1: floating 창.
pub const TAG_FLOATING: u64 = 1 << 1;
/// tag bit 3: 그림자 없음.
pub const TAG_NO_SHADOW: u64 = 1 << 3;
/// tag bit 7: 부모 창에 attached.
pub const TAG_ATTACHED: u64 = 1 << 7;
/// tag bit 9: 이벤트를 무시(클릭 통과).
pub const TAG_IGNORE_EVENTS: u64 = 1 << 9;
/// tag bit 11: 모든 space 에 표시 (sticky).
pub const TAG_STICKY: u64 = 1 << 11;
/// tag bit 18: window cycle에서 제외.
pub const TAG_IGNORE_CYCLE: u64 = 1 << 18;
/// tag bit 31: modal.
#[allow(dead_code)]
pub const TAG_MODAL: u64 = 1 << 31;
#[allow(dead_code)]
pub const TAG_FRIEND_OF_FULLSCREEN: u64 = 1 << 45;
/// tag bit 46: yabai v5 border 창에 사용.
pub const TAG_YABAI_BORDER: u64 = 1 << 46;
/// tag bit 60: 최소화됨.
#[allow(dead_code)]
pub const TAG_MINIATURIZED: u64 = 1 << 60;

// ── CGS/SkyLight 이벤트 번호 ─────────────────────────────────────────────────
// 출처: rift src/sys/skylight.rs (Apache-2.0), JankyBorders 행동 설명(prose)

/// 창 닫힘.
pub const EV_WINDOW_CLOSED: u32 = 804;
/// 창 이동.
pub const EV_WINDOW_MOVED: u32 = 806;
/// 창 크기 변경.
pub const EV_WINDOW_RESIZED: u32 = 807;
/// 창 Z-order 변경.
pub const EV_WINDOW_REORDERED: u32 = 808;
/// 창 level 변경 (glide: "created", rift: "level changed"; 1325/1326 로 생성 감지).
pub const EV_WINDOW_LEVEL: u32 = 811;
/// 창 보임.
pub const EV_WINDOW_SHOWN: u32 = 815;
/// 창 숨겨짐.
pub const EV_WINDOW_HIDDEN: u32 = 816;
/// Space 에 창 추가 (payload: u64 sid + u32 wid).
pub const EV_SPACE_WINDOW_CREATED: u32 = 1325;
/// Space 에서 창 제거 (payload: u64 sid + u32 wid).
pub const EV_SPACE_WINDOW_DESTROYED: u32 = 1326;
/// Workspace(Space) 변경.
pub const EV_WORKSPACE_CHANGED: u32 = 1401;
/// Front app 변경 (payload 무시, 50ms 후 재계산).
pub const EV_FRONT_APP_CHANGED: u32 = 1508;

// ── CoreFoundation extern ────────────────────────────────────────────────────

#[allow(dead_code)]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFArrayGetCount(array: CFArrayRef) -> isize;
    pub fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> *const c_void;
    pub fn CFArrayCreateMutable(
        alloc: *mut c_void,
        capacity: isize,
        callbacks: *const c_void,
    ) -> CFArrayRef;
    pub fn CFArrayAppendValue(array: CFArrayRef, value: *const c_void);
    pub fn CFNumberCreate(
        alloc: *mut c_void,
        num_type: i32,
        value_ptr: *const c_void,
    ) -> *mut c_void;
    pub fn CFNumberGetValue(number: *const c_void, num_type: i32, value_ptr: *mut c_void) -> bool;
    pub fn CFStringGetCString(
        string: CFStringRef,
        buf: *mut u8,
        max_len: isize,
        encoding: u32,
    ) -> bool;
    /// kCFTypeArrayCallBacks: 표준 CF retain/release callbacks.
    static kCFTypeArrayCallBacks: c_void;
    /// CFUUID 를 RFC 4122 UUID 문자열(CFString)로 변환한다. +1 ref; CFRelease 필요.
    pub fn CFUUIDCreateString(alloc: *mut c_void, uuid: CFUUIDRef) -> CFStringRef;
}
/// UTF-8 인코딩 상수 (kCFStringEncodingUTF8 = 0x08000100).
/// CF 헤더의 enum 값이므로 링커 심볼이 아님.
pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

// ── CoreGraphics extern ──────────────────────────────────────────────────────

#[allow(dead_code)]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGContextClearRect(ctx: CGContextRef, rect: CgRect);
    pub fn CGContextSetLineWidth(ctx: CGContextRef, width: f64);
    pub fn CGContextSetRGBStrokeColor(ctx: CGContextRef, r: f64, g: f64, b: f64, a: f64);
    pub fn CGContextBeginPath(ctx: CGContextRef);
    pub fn CGContextAddRect(ctx: CGContextRef, rect: CgRect);
    pub fn CGContextAddPath(ctx: CGContextRef, path: CGPathRef);
    pub fn CGContextEOClip(ctx: CGContextRef);
    pub fn CGContextStrokePath(ctx: CGContextRef);
    pub fn CGContextFlush(ctx: CGContextRef);
    pub fn CGContextRelease(ctx: CGContextRef);
    pub fn CGContextSaveGState(ctx: CGContextRef);
    pub fn CGContextRestoreGState(ctx: CGContextRef);
    pub fn CGPathCreateWithRoundedRect(
        rect: CgRect,
        corner_width: f64,
        corner_height: f64,
        transform: *const c_void,
    ) -> CGPathRef;
    pub fn CGPathRelease(path: CGPathRef);
    /// mutable path 생성. +1 ref; CGPathRelease 필요.
    pub fn CGPathCreateMutable() -> CGMutablePathRef;
    /// mutable path 에 rect 추가.
    pub fn CGPathAddRect(path: CGMutablePathRef, transform: *const c_void, rect: CgRect);
    /// mutable path 에 다른 path 추가.
    pub fn CGPathAddPath(path: CGMutablePathRef, transform: *const c_void, source: CGPathRef);
    /// RGB 색공간 생성. +1 ref; CGColorSpaceRelease 필요.
    pub fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    /// 색공간 해제.
    pub fn CGColorSpaceRelease(cs: CGColorSpaceRef);
    /// CGColor 생성 (components: [r,g,b,a]). +1 ref; CGColorRelease 필요.
    pub fn CGColorCreate(cs: CGColorSpaceRef, components: *const f64) -> CGColorRef;
    /// CGColor 해제.
    pub fn CGColorRelease(color: CGColorRef);
    pub fn CGSNewRegionWithRect(rect: *const CgRect, region: *mut CFTypeRef) -> CGError;
    /// 주 디스플레이 ID. 프라이머리 화면 좌표계(SkyLight y=0 기준)를 얻는 데 사용.
    pub safe fn CGMainDisplayID() -> u32;
    /// 디스플레이의 bounds (CG 좌표, top-left origin, points). 프라이머리 화면 높이 계산에 사용.
    pub safe fn CGDisplayBounds(display_id: u32) -> CgRect;
    /// 디스플레이 ID 에서 CFUUID 를 생성한다. +1 ref; CFRelease 필요.
    pub fn CGDisplayCreateUUIDFromDisplayID(display_id: u32) -> CFUUIDRef;
}

// ── SkyLight extern ──────────────────────────────────────────────────────────
// 출처: yabai src/misc/extern.h (MIT), glide src/sys/window_server.rs (MIT OR Apache-2.0),
//       rift src/sys/skylight.rs (Apache-2.0)

#[allow(dead_code)]
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    // ── Connection ──────────────────────────────────────────────────────────
    /// 메인 SkyLight connection ID. yabai.
    pub safe fn SLSMainConnectionID() -> Cid;
    /// 현재 스레드의 default connection. glide.
    pub safe fn SLSDefaultConnectionForThread() -> Cid;

    // ── Process / PSN ───────────────────────────────────────────────────────
    /// 현재 front process 의 PSN 을 가져온다. glide, rift.
    pub fn _SLPSGetFrontProcess(psn: *mut ProcessSerialNumber) -> CGError;
    /// PSN → connection ID 변환. yabai.
    pub fn SLSGetConnectionIDForPSN(
        cid: Cid,
        psn: *const ProcessSerialNumber,
        out_cid: *mut Cid,
    ) -> CGError;
    /// connection 의 PID 를 가져온다. yabai.
    pub fn SLSConnectionGetPID(cid: Cid, out_pid: *mut i32) -> CGError;
    /// connection 의 PSN 을 가져온다 (SLSGetConnectionIDForPSN 의 역방향). yabai.
    pub fn SLSGetConnectionPSN(cid: Cid, psn: *mut ProcessSerialNumber) -> CGError;
    /// PSN 프로세스를 wid 창과 함께 front 로 가져온다. kCPSUserGenerated=0x200. yabai.
    pub fn _SLPSSetFrontProcessWithOptions(
        psn: *const ProcessSerialNumber,
        wid: CGWindowID,
        options: u32,
    ) -> CGError;

    // ── Window list / query ──────────────────────────────────────────────────
    /// owner connection 이 소유한 창 목록. yabai, glide.
    /// spaces: CFArray<u64 sid>, options: 0x2, set/clear_tags 로 필터.
    pub fn SLSCopyWindowsWithOptionsAndTags(
        cid: Cid,
        owner: u32, // owner connection id (cid)
        spaces: CFArrayRef,
        options: u32,
        set_tags: *mut u64,
        clear_tags: *mut u64,
    ) -> CFArrayRef; // CFArray<u32 wid>; +1

    /// window id 배열로 query object 를 만든다 (CFArray<SInt32 wid>). yabai.
    pub fn SLSWindowQueryWindows(cid: Cid, wids: CFArrayRef, options: i32) -> CFTypeRef; // query; +1

    /// query → iterator. yabai.
    pub fn SLSWindowQueryResultCopyWindows(query: CFTypeRef) -> CFTypeRef; // iterator; +1

    /// iterator 를 한 단계 전진시킨다. rift.
    pub fn SLSWindowIteratorAdvance(it: CFTypeRef) -> bool;
    /// 현재 창 ID. rift.
    pub fn SLSWindowIteratorGetWindowID(it: CFTypeRef) -> CGWindowID;
    /// 현재 창 부모 ID. rift.
    pub fn SLSWindowIteratorGetParentID(it: CFTypeRef) -> CGWindowID;
    /// 현재 창 태그. rift.
    pub fn SLSWindowIteratorGetTags(it: CFTypeRef) -> u64;
    /// 현재 창 level. rift.
    pub fn SLSWindowIteratorGetLevel(it: CFTypeRef) -> i32;
    /// 현재 창 frame (global coords). rift.
    pub fn SLSWindowIteratorGetBounds(it: CFTypeRef) -> CgRect;

    // ── Window bounds / ordered ──────────────────────────────────────────────
    /// 창의 전역 frame 을 가져온다. yabai.
    pub fn SLSGetWindowBounds(cid: Cid, wid: CGWindowID, out: *mut CgRect) -> CGError;
    /// 창이 현재 화면에 표시 중인지 (ordered in). rift.
    pub fn SLSWindowIsOrderedIn(cid: Cid, wid: CGWindowID, ordered: *mut u8) -> CGError;
    /// 창 owner connection. yabai.
    pub fn SLSGetWindowOwner(cid: Cid, wid: CGWindowID, out_cid: *mut Cid) -> CGError;

    // ── Space / display ──────────────────────────────────────────────────────
    /// 현재 menu bar 디스플레이의 UUID. yabai.
    pub fn SLSCopyActiveMenuBarDisplayIdentifier(cid: Cid) -> CFStringRef; // +1
    /// 디스플레이의 현재 space sid. yabai.
    pub fn SLSManagedDisplayGetCurrentSpace(cid: Cid, display_uuid: CFStringRef) -> u64;
    /// 창이 속한 space 목록 (selector 0x7 = all). yabai.
    pub fn SLSCopySpacesForWindows(cid: Cid, selector: i32, wids: CFArrayRef) -> CFArrayRef; // CFArray<u64 sid>; +1
    /// space type: 0=user, 2=system, 4=fullscreen. yabai.
    pub fn SLSSpaceGetType(cid: Cid, sid: u64) -> i32;
    /// 창들을 managed space 로 이동. yabai.
    pub fn SLSMoveWindowsToManagedSpace(cid: Cid, wids: CFArrayRef, sid: u64);
    /// 연결된 디스플레이 UUID 목록. CFArray<CFString>; +1. yabai.
    pub fn SLSCopyManagedDisplays(cid: Cid) -> CFArrayRef;

    // ── Notification registration ────────────────────────────────────────────
    /// per-connection 이벤트 등록. callback: (event, data, len, ctx, cid). glide, rift.
    pub fn SLSRegisterConnectionNotifyProc(
        cid: Cid,
        callback: unsafe extern "C-unwind" fn(
            event: u32,
            data: *mut c_void,
            len: usize,
            ctx: *mut c_void,
            cid: Cid,
        ),
        event: u32,
        ctx: *mut c_void,
    ) -> CGError;
    /// per-connection 이벤트 해제. glide.
    pub fn SLSRemoveConnectionNotifyProc(
        cid: Cid,
        callback: unsafe extern "C-unwind" fn(
            event: u32,
            data: *mut c_void,
            len: usize,
            ctx: *mut c_void,
            cid: Cid,
        ),
        event: u32,
        ctx: *mut c_void,
    ) -> CGError;
    /// 세션 전체 이벤트 등록. callback: (event, data, len, ctx). glide(4-arg 형식).
    pub fn SLSRegisterNotifyProc(
        callback: unsafe extern "C-unwind" fn(
            event: u32,
            data: *mut c_void,
            len: usize,
            ctx: *mut c_void,
        ),
        event: u32,
        ctx: *mut c_void,
    ) -> CGError;
    /// 세션 전체 이벤트 해제.
    pub fn SLSRemoveNotifyProc(
        callback: unsafe extern "C-unwind" fn(
            event: u32,
            data: *mut c_void,
            len: usize,
            ctx: *mut c_void,
        ),
        event: u32,
        ctx: *mut c_void,
    ) -> CGError;
    /// 추적 창 목록 등록. 호출할 때마다 이전 목록을 대체. rift.
    pub fn SLSRequestNotificationsForWindows(
        cid: Cid,
        wids: *const CGWindowID,
        count: i32,
    ) -> CGError;

    // ── Window creation / destruction ────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    /// 버퍼드 창 생성. backing_type=2 (buffered). yabai.
    pub fn SLSNewWindow(
        cid: Cid,
        backing_type: i32,
        x: f32,
        y: f32,
        region: CFTypeRef,
        out_wid: *mut CGWindowID,
    ) -> CGError;
    /// 창 해제. yabai.
    pub fn SLSReleaseWindow(cid: Cid, wid: CGWindowID) -> CGError;
    /// 창 shape (region) 변경. yabai.
    pub fn SLSSetWindowShape(
        cid: Cid,
        wid: CGWindowID,
        x_off: f32,
        y_off: f32,
        region: CFTypeRef,
    ) -> CGError;

    // ── Window properties ────────────────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    /// 태그 비트 설정. tag_bits=64. yabai.
    pub fn SLSSetWindowTags(cid: Cid, wid: CGWindowID, tags: *const u64, tag_bits: i32) -> CGError;
    /// 태그 비트 해제. yabai.
    pub fn SLSClearWindowTags(
        cid: Cid,
        wid: CGWindowID,
        tags: *const u64,
        tag_bits: i32,
    ) -> CGError;
    /// 불투명도 설정. yabai.
    pub fn SLSSetWindowOpacity(cid: Cid, wid: CGWindowID, opaque: bool) -> CGError;
    /// Retina 해상도 설정 (2.0). yabai.
    pub fn SLSSetWindowResolution(cid: Cid, wid: CGWindowID, scale: f64) -> CGError;
    /// window level 설정. yabai.
    pub fn SLSSetWindowLevel(cid: Cid, wid: CGWindowID, level: i32) -> CGError;
    /// 그림자 properties. key: "com.apple.WindowShadowDensity" = 0. yabai.
    pub fn SLSWindowSetShadowProperties(wid: CGWindowID, props: CFTypeRef) -> CGError;

    // ── Window ordering ──────────────────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    /// Z-order 변경: mode 1=above, -1=below, 0=out. yabai.
    pub fn SLSOrderWindow(cid: Cid, wid: CGWindowID, mode: i32, rel_wid: CGWindowID) -> CGError;
    /// 창 이동 (origin in global coords). yabai.
    pub fn SLSMoveWindow(cid: Cid, wid: CGWindowID, origin: *const CgPoint) -> CGError;
    /// 창 level 조회. yabai.
    pub fn SLSGetWindowLevel(cid: Cid, wid: CGWindowID, out: *mut i32) -> CGError;

    // ── Drawing ──────────────────────────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    /// 창의 CGContext 를 가져온다. +1 (CGContextRelease 필요). yabai.
    pub fn SLWindowContextCreate(cid: Cid, wid: CGWindowID, options: *mut c_void) -> CGContextRef;

    // ── Update control ───────────────────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    pub fn SLSDisableUpdate(cid: Cid) -> CGError;
    pub fn SLSReenableUpdate(cid: Cid) -> CGError;

    // ── Transaction ─────────────────────────────────────────────────────────
    // 출처: yabai src/misc/extern.h (MIT)
    /// transaction 생성. +1. yabai.
    pub fn SLSTransactionCreate(cid: Cid) -> CFTypeRef;
    /// transaction commit. synchronous=0 (async). yabai.
    pub fn SLSTransactionCommit(t: CFTypeRef, synchronous: i32) -> CGError;
    /// transaction 내 창 Z-order. yabai.
    pub fn SLSTransactionOrderWindow(
        t: CFTypeRef,
        wid: CGWindowID,
        order: i32,
        rel_wid: CGWindowID,
    ) -> CGError;
}

// ── dlsym 으로 resolution 하는 optional 심볼 ─────────────────────────────────

/// `SLSWindowIteratorGetCornerRadii(it) -> CFArrayRef` (macOS 26+, optional).
/// CFArray<CFNumber(Double)>, index 0 이 corner radius (points).
/// 반환값은 +1 ref; CFRelease 필요.
type CornerRadiiFn = unsafe extern "C" fn(it: CFTypeRef) -> CFArrayRef;

static GET_CORNER_RADII: LazyLock<Option<CornerRadiiFn>> = LazyLock::new(|| {
    let sym = c"SLSWindowIteratorGetCornerRadii";
    // SAFETY: RTLD_DEFAULT 에서 심볼 조회. 없으면 null 반환.
    let ptr = unsafe { libc::dlsym(libc::RTLD_DEFAULT, sym.as_ptr()) };
    if ptr.is_null() {
        tracing::debug!("SLSWindowIteratorGetCornerRadii 없음 (macOS <26)");
        None
    } else {
        // SAFETY: 심볼이 존재하고 올바른 ABI 를 가짐이 확인됨.
        Some(unsafe { std::mem::transmute::<*mut c_void, CornerRadiiFn>(ptr) })
    }
});

/// `SLSWindowIteratorGetCornerRadii` 함수를 반환한다. macOS 26+ 에서만 존재.
pub fn corner_radii_fn() -> Option<CornerRadiiFn> {
    *GET_CORNER_RADII
}

// ── RAII 래퍼 ────────────────────────────────────────────────────────────────

/// +1 ref 로 소유하는 CF 객체. Drop 시 CFRelease.
#[derive(Debug)]
pub struct OwnedCf(CFTypeRef);

impl OwnedCf {
    /// null 이 아닌 경우에만 Some 을 반환한다.
    ///
    /// # Safety
    /// `cf` 는 +1 retained CF 객체여야 한다.
    pub unsafe fn new(cf: CFTypeRef) -> Option<Self> {
        if cf.is_null() { None } else { Some(Self(cf)) }
    }

    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        // SAFETY: 생성자에서 null 이 아님을 확인했고, +1 ref 를 소유 중.
        unsafe { CFRelease(self.0) };
    }
}

// SAFETY: OwnedCf 는 메인 스레드에서만 사용하고, CF 객체는 스레드-안전하게 retain/release.
unsafe impl Send for OwnedCf {}

// ── CFArray 생성 헬퍼 ─────────────────────────────────────────────────────────

/// u32 window ID 슬라이스로 CFArray<CFNumber(SInt32)> 를 만든다.
///
/// # Safety
/// 반환값은 +1 ref; 사용 후 CFRelease 하거나 OwnedCf 로 감싸야 한다.
#[allow(clippy::cast_possible_wrap)]
pub unsafe fn cf_array_from_wids(wids: &[CGWindowID]) -> CFArrayRef {
    // SAFETY: kCFTypeArrayCallBacks 는 CF 프레임워크 전역 심볼.
    let cbs = &raw const kCFTypeArrayCallBacks;
    // SAFETY: CFArrayCreateMutable 는 thread-safe; capacity 는 단순 힌트.
    let arr = unsafe { CFArrayCreateMutable(null_mut(), 0, cbs.cast()) };
    for &wid in wids {
        // SInt32 는 i32 — 비트 패턴이 동일하므로 허용.
        let n: i32 = wid as i32;
        // SAFETY: CFNumberCreate 는 thread-safe.
        let num = unsafe {
            CFNumberCreate(
                null_mut(),
                K_CF_NUMBER_S_INT32_TYPE,
                (&raw const n).cast::<c_void>(),
            )
        };
        // SAFETY: arr 와 num 은 유효한 CF 객체; CFArrayAppendValue 가 num 을 retain.
        unsafe { CFArrayAppendValue(arr, num.cast_const()) };
        // SAFETY: num 은 retain 됐으므로 로컬 ref 해제.
        unsafe { CFRelease(num) };
    }
    arr
}

/// u64 space ID 슬라이스로 `CFArray<CFNumber(SInt64)>` 를 만든다.
///
/// # Safety
/// 반환값은 +1 ref.
#[allow(clippy::cast_possible_wrap)]
pub unsafe fn cf_array_from_sids(sids: &[u64]) -> CFArrayRef {
    // SAFETY: kCFTypeArrayCallBacks 는 CF 프레임워크 전역 심볼.
    let cbs = &raw const kCFTypeArrayCallBacks;
    // SAFETY: CFArrayCreateMutable 는 thread-safe.
    let arr = unsafe { CFArrayCreateMutable(null_mut(), 0, cbs.cast()) };
    for &sid in sids {
        // SInt64 는 i64 — 비트 패턴이 동일.
        let n: i64 = sid as i64;
        // SAFETY: thread-safe.
        let num = unsafe {
            CFNumberCreate(
                null_mut(),
                K_CF_NUMBER_S_INT64_TYPE,
                (&raw const n).cast::<c_void>(),
            )
        };
        // SAFETY: retain 후 로컬 ref 해제.
        unsafe { CFArrayAppendValue(arr, num.cast_const()) };
        unsafe { CFRelease(num) };
    }
    arr
}

/// CFString → Rust String. 실패하면 None.
///
/// # Safety
/// `s` 는 유효한 CFString.
#[allow(dead_code)]
pub unsafe fn cf_string_to_string(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let encoding = K_CF_STRING_ENCODING_UTF8;
    let mut buf = [0u8; 256];
    // SAFETY: buf 는 유효한 가변 바이트 슬라이스.
    let ok = unsafe {
        CFStringGetCString(
            s,
            buf.as_mut_ptr(),
            isize::try_from(buf.len()).unwrap_or(256),
            encoding,
        )
    };
    if ok {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8(buf[..len].to_vec()).ok()
    } else {
        None
    }
}

// ── 창 suitability 판정 ───────────────────────────────────────────────────────

/// window query iterator 의 현재 창이 border 대상으로 적합한지 확인한다.
///
/// 기준:
/// - `parent_id == 0` (독립 창)
/// - level 0–8 (normal..modal-panel; desktop/dock/menu 제외)
/// - `TAG_ATTACHED` 없음
/// - `TAG_IGNORE_CYCLE` 없음
/// - `TAG_MINIATURIZED` 없음
/// - `TAG_IGNORE_EVENTS` 없음 (click-through overlay — 다른 border 도구의 창 등)
/// - `size >= 30x30`
///
/// level 범위 근거: NSNormalWindowLevel=0, NSFloatingWindowLevel=3,
/// NSModalPanelWindowLevel=8. 음수=desktop, ≥20=dock·menubar·status.
///
/// 태그 로깅: 선택된 창의 태그 비트를 debug 로 출력 — 나중에
/// `TAG_DOCUMENT` 양성 조건을 복원할 때 참고.
///
/// # Safety
/// `it` 는 유효한 window query iterator 이고, 최소 한 번 Advance 가 호출된 상태.
pub unsafe fn is_suitable_window(it: CFTypeRef) -> bool {
    let parent = unsafe { SLSWindowIteratorGetParentID(it) };
    if parent != 0 {
        return false;
    }
    // 레벨 필터: 일반 창 레벨(0..=8)만 허용. 음수=desktop, ≥20=dock/menu.
    let level = unsafe { SLSWindowIteratorGetLevel(it) };
    if !(0..=8).contains(&level) {
        return false;
    }
    let tags = unsafe { SLSWindowIteratorGetTags(it) };
    let excluded = TAG_ATTACHED | TAG_IGNORE_CYCLE | TAG_MINIATURIZED | TAG_IGNORE_EVENTS;
    if tags & excluded != 0 {
        return false;
    }
    let bounds = unsafe { SLSWindowIteratorGetBounds(it) };
    if bounds.size.width < 30.0 || bounds.size.height < 30.0 {
        return false;
    }
    // 선택된 창의 태그 로깅 (macOS 27 창 타입 분석, 추후 양성 조건 복원 참고).
    tracing::debug!(
        wid = unsafe { SLSWindowIteratorGetWindowID(it) },
        tags = format!("{tags:#018x}"),
        level,
        "border 대상 창 선택"
    );
    true
}

/// iterator 에서 corner radius 를 읽는다.
/// `SLSWindowIteratorGetCornerRadii` 를 dlsym 으로 호출; 없으면 `fallback` 반환.
///
/// # Safety
/// `it` 는 유효한 window query iterator.
pub unsafe fn read_corner_radius(it: CFTypeRef, fallback: f64) -> f64 {
    let Some(f) = corner_radii_fn() else {
        return fallback;
    };
    // SAFETY: f 는 유효한 함수 포인터; it 는 유효한 iterator.
    let arr = unsafe { f(it) };
    if arr.is_null() {
        return fallback;
    }
    // SAFETY: arr 는 +1 ref CFArray.
    let _arr_owned = unsafe { OwnedCf::new(arr) }.unwrap();
    // SAFETY: arr 가 null 이 아님을 확인.
    if unsafe { CFArrayGetCount(arr) } < 1 {
        return fallback;
    }
    // SAFETY: index 0 은 범위 안.
    let val_ptr = unsafe { CFArrayGetValueAtIndex(arr, 0) };
    if val_ptr.is_null() {
        return fallback;
    }
    let mut radius: f64 = fallback;
    // SAFETY: val_ptr 는 CFNumber(Double); radius 는 f64 출력 버퍼.
    let ok = unsafe {
        CFNumberGetValue(
            val_ptr,
            K_CF_NUMBER_FLOAT64_TYPE,
            (&raw mut radius).cast::<c_void>(),
        )
    };
    if ok { radius } else { fallback }
}

/// 그림자를 없앤다. key "com.apple.WindowShadowDensity" = 0.
///
/// # Safety
/// `wid` 는 유효한 window.
#[allow(dead_code)]
pub unsafe fn disable_shadow(wid: CGWindowID) {
    // CFDictionary 로 {"com.apple.WindowShadowDensity": 0} 생성.
    // 단순히 CFString + CFNumber 사용.
    // yabai 는 same approach.

    // CFStringCreateWithCString 를 쓰려면 추가 extern 선언이 필요하므로,
    // CoreFoundation CFSTR 매크로 대신 raw extern 을 직접 사용한다.
    #[allow(dead_code)]
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *mut c_void,
            c_str: *const u8,
            encoding: u32,
        ) -> CFStringRef;
        fn CFDictionaryCreate(
            alloc: *mut c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_cbs: *const c_void,
            val_cbs: *const c_void,
        ) -> CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }

    let enc = K_CF_STRING_ENCODING_UTF8;
    let key_cstr = c"com.apple.WindowShadowDensity";
    // SAFETY: CFStringCreateWithCString 는 thread-safe; key_cstr 는 null-terminated 정적 문자열.
    let key = unsafe { CFStringCreateWithCString(null_mut(), key_cstr.as_ptr().cast::<u8>(), enc) };
    if key.is_null() {
        return;
    }
    // SAFETY: key 는 CFStringCreateWithCString 가 반환한 +1 ref.
    let _key_owned = unsafe { OwnedCf::new(key.cast::<c_void>()) }.unwrap();

    let zero: i32 = 0;
    // SAFETY: CFNumberCreate 는 thread-safe; zero 는 i32 로 valid.
    let val = unsafe {
        CFNumberCreate(
            null_mut(),
            K_CF_NUMBER_S_INT32_TYPE,
            (&raw const zero).cast::<c_void>(),
        )
    };
    if val.is_null() {
        return;
    }
    // SAFETY: val 는 CFNumberCreate 가 반환한 +1 ref.
    let _val_owned = unsafe { OwnedCf::new(val) }.unwrap();

    let keys_arr: [*const c_void; 1] = [key.cast_const()];
    let vals_arr: [*const c_void; 1] = [val.cast_const()];
    let key_cbs = &raw const kCFTypeDictionaryKeyCallBacks;
    let val_cbs = &raw const kCFTypeDictionaryValueCallBacks;
    // SAFETY: CFDictionaryCreate 는 thread-safe; keys_arr/vals_arr 는 유효한 CF 객체 포인터.
    let dict = unsafe {
        CFDictionaryCreate(
            null_mut(),
            keys_arr.as_ptr(),
            vals_arr.as_ptr(),
            1,
            key_cbs,
            val_cbs,
        )
    };
    if dict.is_null() {
        return;
    }
    // SAFETY: dict 는 +1 ref.
    let _dict_owned = unsafe { OwnedCf::new(dict) }.unwrap();

    // SAFETY: cid, wid, dict 모두 유효.
    unsafe { SLSWindowSetShadowProperties(wid, dict) };
}

// ── Payload 디코딩 ────────────────────────────────────────────────────────────

/// 이벤트 payload 에서 u32 wid 를 읽는다.
///
/// # Safety
/// 호출자는 data/len 의 유효성을 보장해야 한다.
pub unsafe fn read_wid(data: *mut c_void, len: usize) -> Option<CGWindowID> {
    if data.is_null() || len < 4 {
        return None;
    }
    // SAFETY: 최소 4바이트가 보장됨.
    Some(unsafe { std::ptr::read_unaligned(data.cast::<u32>()) })
}

/// 이벤트 payload 에서 (u64 sid, u32 wid) 를 읽는다 (1325/1326 용).
///
/// # Safety
/// 호출자는 data/len 의 유효성을 보장해야 한다.
pub unsafe fn read_sid_wid(data: *mut c_void, len: usize) -> Option<(u64, CGWindowID)> {
    if data.is_null() || len < 12 {
        return None;
    }
    // SAFETY: data 는 최소 12바이트 유효. 정렬 보장 없으므로 read_unaligned 사용.
    let sid = unsafe { std::ptr::read_unaligned(data.cast::<u64>()) };
    let wid = unsafe { std::ptr::read_unaligned(data.cast::<u8>().add(8).cast::<u32>()) };
    Some((sid, wid))
}

/// 현재 active space 의 sid 를 가져온다.
///
/// # Safety
/// `cid` 는 유효한 SkyLight connection.
pub unsafe fn active_space_sid(cid: Cid) -> Option<u64> {
    // SAFETY: SLSCopyActiveMenuBarDisplayIdentifier 는 +1 ref 반환.
    let uuid_ref = unsafe { SLSCopyActiveMenuBarDisplayIdentifier(cid) };
    if uuid_ref.is_null() {
        return None;
    }
    // SAFETY: +1 ref.
    let _uuid_owned = unsafe { OwnedCf::new(uuid_ref.cast::<c_void>()) }.unwrap();
    // SAFETY: cid 와 uuid_ref 는 유효.
    let sid = unsafe { SLSManagedDisplayGetCurrentSpace(cid, uuid_ref) };
    if sid == 0 { None } else { Some(sid) }
}
