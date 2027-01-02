//! Accessibility framework FFI 및 cursor 조작.
//!
//! # 출처
//! - **yabai** (koekeishiya, MIT): `src/misc/extern.h` 의 `_AXUIElementGetWindow`,
//!   `_SLPSSetFrontProcessWithOptions` 선언 참고.
//! - Apple SDK 공개 헤더: `AXUIElement.h`, `AXError.h`, `Accessibility.h`.
//!
//! OmniWM(GPL)·rift·glide 의 코드는 가져오지 않았다.

use std::ffi::c_void;

use super::skylight::{
    CFStringRef, CFTypeRef, CGWindowID, CgPoint, CgRect, CgSize, K_CF_STRING_ENCODING_UTF8,
    OwnedCf, cf_string_to_string,
};

// ── AX 타입 ──────────────────────────────────────────────────────────────────

/// AX UI 요소 raw pointer (opaque, +1 ref 소유 시 `CFRelease` 필요).
pub type AXUIElementRef = *mut c_void;
/// `CFDictionary` raw pointer.
pub type CFDictionaryRef = *mut c_void;
/// AX 오류 코드. 0 = kAXErrorSuccess.
pub type AXError = i32;

pub const K_AX_ERROR_SUCCESS: AXError = 0;

/// `AXValueType` (`AXValue.h`).
type AXValueType = u32;
const K_AX_VALUE_CG_POINT_TYPE: AXValueType = 1;
const K_AX_VALUE_CG_SIZE_TYPE: AXValueType = 2;

// ── ApplicationServices (Accessibility) extern ───────────────────────────────

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    /// 프로세스에 Accessibility 권한이 부여됐는지 확인한다. prompt 없음.
    pub fn AXIsProcessTrusted() -> bool;

    /// Accessibility 권한 확인. options 에 `kAXTrustedCheckOptionPrompt=true` 를 넣으면 프롬프트.
    pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;

    /// pid 의 AX app element 를 만든다. +1 ref (`CFRelease` 필요). Apple SDK.
    pub fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;

    /// element 의 attribute value 를 복사한다. *value 는 +1 ref. Apple SDK.
    pub fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;

    /// element 에 action 을 수행한다. Apple SDK.
    pub fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;

    /// AX window element → SkyLight `CGWindowID`. private API. yabai `extern.h`.
    pub fn _AXUIElementGetWindow(element: AXUIElementRef, out_wid: *mut CGWindowID) -> AXError;

    /// element 의 attribute 를 쓴다. Apple SDK.
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;

    /// `CGPoint`/`CGSize` 등을 `AXValue` 로 감싼다. +1 ref. Apple SDK.
    fn AXValueCreate(the_type: AXValueType, value_ptr: *const c_void) -> CFTypeRef;

    /// `AXValue` 에서 값을 꺼낸다. 타입이 맞지 않으면 false. Apple SDK.
    fn AXValueGetValue(value: CFTypeRef, the_type: AXValueType, value_ptr: *mut c_void) -> bool;
}

// ── CoreFoundation (AXIsProcessTrustedWithOptions 용) ────────────────────────

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// CF Boolean true 상수 (`CFBooleanRef` = `*const struct __CFBoolean`).
    /// `CFBooleanRef` 는 포인터이므로 심볼 자체가 포인터 값이다.
    pub static kCFBooleanTrue: *const c_void;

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
    ) -> CFDictionaryRef;

    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    pub fn CFRelease(cf: *mut c_void);
    pub fn CFArrayGetCount(array: CFTypeRef) -> isize;
    pub fn CFArrayGetValueAtIndex(array: CFTypeRef, idx: isize) -> *const c_void;
}

// ── CoreGraphics ─────────────────────────────────────────────────────────────

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// cursor 를 전역 좌표 `new_pos` 로 이동한다. Apple SDK.
    pub fn CGWarpMouseCursorPosition(new_pos: CgPoint) -> i32;
}

// ── 헬퍼 함수 ────────────────────────────────────────────────────────────────

/// `CFString` 을 Rust `&str` 에서 만든다. 반환값은 +1 ref; 사용 후 `CFRelease` 필요.
///
/// # Safety
/// `s` 가 null 종료 문자열이어야 하며, 반환값 null 여부를 확인해야 한다.
unsafe fn new_cf_string(s: &str) -> CFStringRef {
    // 임시 null-terminated 버퍼. 길이 제한 없음(Vec 사용).
    let mut buf: Vec<u8> = s.as_bytes().to_vec();
    buf.push(0);
    // SAFETY: `buf` 는 null-terminate 된 UTF-8 바이트 슬라이스; K_CF_STRING_ENCODING_UTF8 상수.
    unsafe {
        CFStringCreateWithCString(
            std::ptr::null_mut(),
            buf.as_ptr(),
            K_CF_STRING_ENCODING_UTF8,
        )
    }
}

/// `AXIsProcessTrustedWithOptions` 를 `kAXTrustedCheckOptionPrompt=true` 로 호출한다.
///
/// 권한이 없으면 macOS 권한 요청 대화상자를 띄운다.
/// 반환: Accessibility 권한이 허용됐으면 `true`.
pub fn ax_request_trust() -> bool {
    // CFString key: "AXTrustedCheckOptionPrompt"
    // SAFETY: &str 를 null-terminated 버퍼로 변환; 반환값 null 여부는 바로 아래에서 확인.
    let key = unsafe { new_cf_string("AXTrustedCheckOptionPrompt") };
    if key.is_null() {
        // SAFETY: AXIsProcessTrusted 는 thread-safe; 인자 없음.
        return unsafe { AXIsProcessTrusted() };
    }
    // SAFETY: kCFBooleanTrue 는 CoreFoundation 전역 상수; 항상 유효한 포인터.
    let val: *const c_void = unsafe { kCFBooleanTrue };
    let key_ptr: *const c_void = key.cast_const();
    let key_cbs = &raw const kCFTypeDictionaryKeyCallBacks;
    let val_cbs = &raw const kCFTypeDictionaryValueCallBacks;
    // SAFETY: key_ptr, val 은 유효한 CF 오브젝트 포인터; 콜백은 CF 전역 상수.
    let dict = unsafe {
        CFDictionaryCreate(
            std::ptr::null_mut(),
            &raw const key_ptr,
            &raw const val,
            1,
            key_cbs,
            val_cbs,
        )
    };
    // SAFETY: key 는 new_cf_string 이 반환한 +1 ref CF 오브젝트; non-null 확인 완료.
    unsafe { CFRelease(key.cast::<c_void>()) };
    if dict.is_null() {
        // SAFETY: thread-safe; 인자 없음.
        return unsafe { AXIsProcessTrusted() };
    }
    // SAFETY: dict 는 non-null 확인된 +1 ref CF 딕셔너리.
    let trusted = unsafe { AXIsProcessTrustedWithOptions(dict) };
    // SAFETY: dict 는 +1 ref; trusted 를 읽은 뒤 release.
    unsafe { CFRelease(dict.cast::<c_void>()) };
    trusted
}

/// `AXIsProcessTrusted()` 의 현재 상태.
pub fn ax_is_trusted() -> bool {
    // SAFETY: AXIsProcessTrusted 는 thread-safe CF API.
    unsafe { AXIsProcessTrusted() }
}

/// cursor 를 `frame` 의 중앙으로 이동한다.
pub fn warp_cursor_to_center(frame: super::skylight::CgRect) {
    let cx = frame.origin.x + frame.size.width / 2.0;
    let cy = frame.origin.y + frame.size.height / 2.0;
    let pt = CgPoint { x: cx, y: cy };
    // SAFETY: CGWarpMouseCursorPosition 는 thread-safe; 반환값 오류는 무시해도 됨.
    let _ = unsafe { CGWarpMouseCursorPosition(pt) };
}

/// 주어진 wid 를 가진 창으로 focus 를 이동한다.
///
/// 1. SkyLight `_SLPSSetFrontProcessWithOptions` 로 소유 프로세스를 front 로 가져온다 (wid 힌트).
/// 2. Accessibility trusted 이면 `_AXUIElementGetWindow` 로 창 AX element 를 찾아 Raise 한다.
///
/// macOS 27 에서는 yabai 의 make-key-window 이벤트 레코드(`SLPSPostEventRecordTo`)가
/// `kCGErrorIllegalArgument`(1002) 로 거부된다. 그래서 같은 앱의 여러 창 중 특정 창을 고르는 일은
/// Accessibility 권한이 있어야만 된다. 권한이 없으면 앱만 front 로 오고 그 앱의 key window 가 유지된다.
///
/// # Safety
/// 메인 스레드에서 호출해야 한다. `cid` 는 유효한 SkyLight connection.
pub unsafe fn focus_window(cid: super::skylight::Cid, wid: CGWindowID) {
    use super::skylight::{
        _SLPSSetFrontProcessWithOptions, SLSConnectionGetPID, SLSGetConnectionPSN,
        SLSGetWindowOwner,
    };

    // 1. 창 소유 connection ID 조회.
    let mut owner_cid: super::skylight::Cid = 0;
    // SAFETY: cid 유효한 SkyLight connection; wid 유효; owner_cid 는 출력 포인터.
    let err = unsafe { SLSGetWindowOwner(cid, wid, &raw mut owner_cid) };
    if err != 0 || owner_cid == 0 {
        tracing::warn!(wid, err, "SLSGetWindowOwner 실패");
        return;
    }

    // 2. connection → PSN.
    let mut psn = super::skylight::ProcessSerialNumber(0, 0);
    // SAFETY: owner_cid 유효; psn 은 출력 포인터.
    let err = unsafe { SLSGetConnectionPSN(owner_cid, &raw mut psn) };
    if err != 0 {
        tracing::warn!(wid, err, "SLSGetConnectionPSN 실패");
        return;
    }

    // 3. PSN → PID (AX 용).
    let mut pid: i32 = 0;
    // SAFETY: owner_cid 유효; pid 는 출력 포인터.
    let err = unsafe { SLSConnectionGetPID(owner_cid, &raw mut pid) };
    if err != 0 || pid <= 0 {
        tracing::warn!(wid, err, "SLSConnectionGetPID 실패");
        return;
    }

    // 4. SkyLight: 주어진 PSN 프로세스를 wid 창과 함께 front 로 가져옴.
    // kCPSUserGenerated = 0x200. yabai extern.h 패턴.
    // SAFETY: psn 은 위에서 채워진 유효한 값; wid 유효; 0x200=kCPSUserGenerated.
    let err = unsafe { _SLPSSetFrontProcessWithOptions(&raw const psn, wid, 0x200) };
    tracing::debug!(wid, pid, err, "_SLPSSetFrontProcessWithOptions");

    // 5. Accessibility: AX window element 를 찾아 kAXRaiseAction 수행.
    // SAFETY: thread-safe CF API; AX 작업은 메인 스레드 조건이 caller(focus_window)에서 보장됨.
    if unsafe { AXIsProcessTrusted() } {
        // SAFETY: 메인 스레드; pid, wid 위에서 검증됨.
        unsafe { ax_raise_window(pid, wid) };
    } else {
        tracing::debug!(
            wid,
            "Accessibility 권한 없음 — 앱만 front 로, 특정 창 Raise 는 건너뜀"
        );
    }
}

/// AX 로 `pid` 프로세스의 `target_wid` 창을 Raise 한다.
///
/// `_AXUIElementGetWindow` 로 창 element 를 찾아 `kAXRaiseAction` 수행.
///
/// # Safety
/// 메인 스레드. AX trusted 상태를 확인하고 호출해야 한다.
unsafe fn ax_raise_window(pid: i32, target_wid: CGWindowID) {
    // app element 생성.
    // SAFETY: pid 는 양수 확인된 프로세스 ID; 반환값 null 여부는 바로 아래에서 확인.
    let app_elem = unsafe { AXUIElementCreateApplication(pid) };
    if app_elem.is_null() {
        tracing::debug!(pid, "AXUIElementCreateApplication → null");
        return;
    }

    // "AXWindows" attribute.
    // SAFETY: static 문자열 → null-terminated 버퍼 변환; null 여부 아래에서 확인.
    let attr = unsafe { new_cf_string("AXWindows") };
    if attr.is_null() {
        // SAFETY: app_elem 은 non-null, +1 ref CF 오브젝트.
        unsafe { CFRelease(app_elem) };
        return;
    }
    let mut windows_val: CFTypeRef = std::ptr::null_mut();
    // SAFETY: app_elem, attr 모두 non-null; windows_val 은 출력 포인터.
    let err = unsafe { AXUIElementCopyAttributeValue(app_elem, attr, &raw mut windows_val) };
    // SAFETY: attr 는 new_cf_string 이 반환한 +1 ref.
    unsafe { CFRelease(attr.cast::<c_void>()) };
    if err != K_AX_ERROR_SUCCESS || windows_val.is_null() {
        tracing::debug!(pid, err, "AXUIElementCopyAttributeValue(AXWindows) 실패");
        // SAFETY: app_elem +1 ref; windows_val null 이므로 미 release.
        unsafe { CFRelease(app_elem) };
        return;
    }

    // "AXRaise" action string.
    // SAFETY: static 문자열; null 여부 아래에서 확인.
    let raise_action = unsafe { new_cf_string("AXRaise") };
    if raise_action.is_null() {
        // SAFETY: windows_val, app_elem 모두 +1 ref CF 오브젝트.
        unsafe { CFRelease(windows_val) };
        // SAFETY: app_elem +1 ref.
        unsafe { CFRelease(app_elem) };
        return;
    }

    // 각 창 element 에 대해 wid 를 비교.
    // SAFETY: windows_val 은 non-null AXUIElementRef CFArray.
    let count = unsafe { CFArrayGetCount(windows_val) };
    let mut raised = false;
    for i in 0..count {
        // SAFETY: i 는 0..count 범위; windows_val 유효한 CFArray.
        let elem = unsafe { CFArrayGetValueAtIndex(windows_val, i) }.cast_mut();
        if elem.is_null() {
            continue;
        }
        let mut elem_wid: CGWindowID = 0;
        // SAFETY: elem 는 CFArray 의 AXUIElementRef (non-owning).
        let err = unsafe { _AXUIElementGetWindow(elem.cast::<c_void>(), &raw mut elem_wid) };
        if err == K_AX_ERROR_SUCCESS && elem_wid == target_wid {
            let err_raise =
                // SAFETY: elem 은 유효한 AXUIElementRef; raise_action non-null.
                unsafe { AXUIElementPerformAction(elem.cast::<c_void>(), raise_action) };
            tracing::debug!(target_wid, err_raise, "AXUIElementPerformAction(AXRaise)");
            raised = true;
            break;
        }
    }
    if !raised {
        tracing::debug!(target_wid, "AX 창 element 를 찾지 못함 (wid 불일치)");
    }

    // SAFETY: raise_action, windows_val, app_elem 모두 +1 ref CF 오브젝트.
    unsafe { CFRelease(raise_action.cast::<c_void>()) };
    // SAFETY: windows_val +1 ref.
    unsafe { CFRelease(windows_val) };
    // SAFETY: app_elem +1 ref.
    unsafe { CFRelease(app_elem) };
}

// ── 창 위치·크기 (monitor 배치용) ────────────────────────────────────────────

/// element 의 attribute 를 +1 ref 로 복사한다. 실패하면 `None`.
///
/// # Safety
/// `elem` 은 유효한 `AXUIElementRef`.
unsafe fn copy_attr(elem: AXUIElementRef, name: &str) -> Option<OwnedCf> {
    // SAFETY: name 은 Rust 문자열; 반환값은 +1 ref 이고 OwnedCf 가 해제한다.
    let attr = unsafe { OwnedCf::new(new_cf_string(name)) }?;
    let mut value: CFTypeRef = std::ptr::null_mut();
    // SAFETY: elem 유효, attr non-null, value 는 출력 포인터.
    let err = unsafe { AXUIElementCopyAttributeValue(elem, attr.as_ptr(), &raw mut value) };
    if err != K_AX_ERROR_SUCCESS {
        tracing::debug!(name, err, "AXUIElementCopyAttributeValue 실패");
        return None;
    }
    // SAFETY: 성공 시 value 는 +1 ref.
    unsafe { OwnedCf::new(value) }
}

/// element 의 attribute 에 값을 쓴다. 성공하면 true.
///
/// # Safety
/// `elem` 은 유효한 `AXUIElementRef`, `value` 는 유효한 CF 객체.
unsafe fn set_attr(elem: AXUIElementRef, name: &str, value: CFTypeRef) -> bool {
    // SAFETY: name 은 Rust 문자열; 반환값은 +1 ref 이고 OwnedCf 가 해제한다.
    let Some(attr) = (unsafe { OwnedCf::new(new_cf_string(name)) }) else {
        return false;
    };
    // SAFETY: elem·value 유효, attr non-null.
    let err = unsafe { AXUIElementSetAttributeValue(elem, attr.as_ptr(), value) };
    if err != K_AX_ERROR_SUCCESS {
        tracing::debug!(name, err, "AXUIElementSetAttributeValue 실패");
    }
    err == K_AX_ERROR_SUCCESS
}

/// `pid` 앱의 창(`AXWindows`) element 마다 `f` 를 부른다.
///
/// element 는 호출 동안만 유효하다 (배열이 소유).
///
/// # Safety
/// 메인 스레드. AX trusted 상태에서 호출해야 한다.
pub unsafe fn for_each_window(pid: i32, mut f: impl FnMut(AXUIElementRef)) {
    // SAFETY: pid 는 실행 중인 프로세스; 반환값은 +1 ref 이고 OwnedCf 가 해제한다.
    let Some(app) = (unsafe { OwnedCf::new(AXUIElementCreateApplication(pid)) }) else {
        return;
    };
    // SAFETY: app 은 유효한 AX app element.
    let Some(windows) = (unsafe { copy_attr(app.as_ptr(), "AXWindows") }) else {
        return;
    };
    // SAFETY: windows 는 AXUIElementRef 의 CFArray.
    let count = unsafe { CFArrayGetCount(windows.as_ptr()) };
    for i in 0..count {
        // SAFETY: i < count; 배열이 element 를 소유하므로 release 하지 않는다.
        let elem = unsafe { CFArrayGetValueAtIndex(windows.as_ptr(), i) }.cast_mut();
        if !elem.is_null() {
            f(elem);
        }
    }
}

/// 창을 옮겨도 되는지: 표준 창이고, 최소화·전체 화면이 아니다.
///
/// # Safety
/// `elem` 은 유효한 AX window element.
pub unsafe fn window_is_movable(elem: AXUIElementRef) -> bool {
    // SAFETY: elem 유효.
    let subrole = unsafe { copy_attr(elem, "AXSubrole") }
        // SAFETY: AXSubrole 값은 CFString.
        .and_then(|s| unsafe { cf_string_to_string(s.as_ptr()) });
    if subrole.as_deref() != Some("AXStandardWindow") {
        return false;
    }
    // SAFETY: CoreFoundation 의 불변 전역 상수를 읽는다.
    let cf_true = unsafe { kCFBooleanTrue };
    for flag in ["AXMinimized", "AXFullScreen"] {
        // SAFETY: elem 유효. 값은 CFBoolean 이고 kCFBooleanTrue 는 singleton 이라 포인터 비교로 충분하다.
        if let Some(v) = unsafe { copy_attr(elem, flag) }
            && std::ptr::eq(v.as_ptr().cast_const(), cf_true)
        {
            return false;
        }
    }
    true
}

/// 창의 frame (global top-left 좌표).
///
/// # Safety
/// `elem` 은 유효한 AX window element.
pub unsafe fn window_frame(elem: AXUIElementRef) -> Option<CgRect> {
    let mut origin = CgPoint::default();
    let mut size = CgSize::default();
    // SAFETY: elem 유효.
    let pos = unsafe { copy_attr(elem, "AXPosition") }?;
    // SAFETY: elem 유효.
    let sz = unsafe { copy_attr(elem, "AXSize") }?;
    // SAFETY: pos·sz 는 AXValue; 출력 버퍼는 CGPoint/CGSize 와 같은 layout(repr(C)).
    let ok = unsafe {
        AXValueGetValue(
            pos.as_ptr(),
            K_AX_VALUE_CG_POINT_TYPE,
            (&raw mut origin).cast(),
        ) && AXValueGetValue(sz.as_ptr(), K_AX_VALUE_CG_SIZE_TYPE, (&raw mut size).cast())
    };
    ok.then_some(CgRect { origin, size })
}

/// 창의 위치·크기를 바꾼다.
///
/// 위치 → 크기 → 위치 순서로 쓴다. 앱이 이전 display 기준으로 크기를 잘라내는 경우가 있어서,
/// 먼저 옮긴 뒤 크기를 바꾸고 마지막에 위치를 다시 맞춘다.
///
/// # Safety
/// `elem` 은 유효한 AX window element. 메인 스레드.
pub unsafe fn set_window_frame(elem: AXUIElementRef, frame: CgRect) -> bool {
    // SAFETY: 입력은 repr(C) CGPoint/CGSize; 반환값은 +1 ref 이고 OwnedCf 가 해제한다.
    let pos = unsafe {
        OwnedCf::new(AXValueCreate(
            K_AX_VALUE_CG_POINT_TYPE,
            (&raw const frame.origin).cast(),
        ))
    };
    // SAFETY: 위와 같음.
    let size = unsafe {
        OwnedCf::new(AXValueCreate(
            K_AX_VALUE_CG_SIZE_TYPE,
            (&raw const frame.size).cast(),
        ))
    };
    let (Some(pos), Some(size)) = (pos, size) else {
        return false;
    };
    // SAFETY: elem 유효, pos·size 는 AXValue.
    unsafe {
        set_attr(elem, "AXPosition", pos.as_ptr());
        set_attr(elem, "AXSize", size.as_ptr());
        set_attr(elem, "AXPosition", pos.as_ptr())
    }
}
