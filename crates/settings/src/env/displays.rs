//! 연결된 display 목록.
//!
//! CoreGraphics 로 display id·좌표·UUID 를 읽고, 이름은 `NSScreen.localizedName` 에서 찾는다.
//! daemon 의 `workspace::display` 와 같은 방식이다 (daemon crate 에 의존하지 않으려고 따로 둔다).

use std::collections::HashMap;
use std::ffi::{c_char, c_void};

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;

/// display 하나. 좌표는 global top-left 기준 point 이다 (`CGDisplayBounds`).
#[derive(Clone, Debug)]
pub struct DisplayInfo {
    /// `CGDisplayCreateUUIDFromDisplayID` 문자열 (소문자). config 와는 대소문자 무시로 비교한다.
    pub uuid: String,
    /// `NSScreen.localizedName`.
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub is_main: bool,
}

// ── CoreGraphics / CoreFoundation FFI ───────────────────────────────────────

#[repr(C)]
#[derive(Clone, Copy)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CgSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CgRect {
    origin: CgPoint,
    size: CgSize,
}

type CfTypeRef = *const c_void;

/// `kCFStringEncodingUTF8`.
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
/// 동시에 연결될 수 있는 display 수의 상한 (넉넉하게).
const MAX_DISPLAYS: u32 = 32;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> CgRect;
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> CfTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateString(alloc: CfTypeRef, uuid: CfTypeRef) -> CfTypeRef;
    fn CFStringGetCString(s: CfTypeRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(cf: CfTypeRef);
}

/// 지금 연결된 display 들 (`CGGetActiveDisplayList` 순서).
///
/// GPUI 메인 스레드에서 호출해야 한다 (`NSScreen` 은 메인 스레드 API).
pub fn current_displays() -> Vec<DisplayInfo> {
    let mut ids = [0u32; MAX_DISPLAYS as usize];
    let mut count = 0u32;
    // SAFETY: ids 는 MAX_DISPLAYS 칸짜리 버퍼이고 count 는 유효한 out 포인터다.
    let err = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS, ids.as_mut_ptr(), &raw mut count) };
    if err != 0 {
        return Vec::new();
    }
    // SAFETY: 인자 없는 thread-safe 조회.
    let main_id = unsafe { CGMainDisplayID() };
    let names = screen_names();

    ids.iter()
        .take(count as usize)
        .map(|&id| {
            // SAFETY: id 는 CGGetActiveDisplayList 가 돌려준 display id.
            let b = unsafe { CGDisplayBounds(id) };
            DisplayInfo {
                uuid: display_uuid(id),
                name: names
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("Display {id}")),
                x: b.origin.x,
                y: b.origin.y,
                width: b.size.width,
                height: b.size.height,
                is_main: id == main_id,
            }
        })
        .collect()
}

/// display id → UUID 문자열 (소문자). 실패하면 빈 문자열.
fn display_uuid(id: u32) -> String {
    // SAFETY: thread-safe; 성공하면 +1 ref 를 돌려준다.
    let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(id) };
    if uuid.is_null() {
        return String::new();
    }
    // SAFETY: uuid 는 유효한 CFUUID; 성공하면 +1 ref CFString.
    let s = unsafe { CFUUIDCreateString(std::ptr::null(), uuid) };
    // SAFETY: uuid 는 위에서 받은 +1 ref 이고 더 쓰지 않는다.
    unsafe { CFRelease(uuid) };
    if s.is_null() {
        return String::new();
    }
    // UUID 문자열은 36 자 ASCII 다.
    let mut buf: [c_char; 64] = [0; 64];
    // SAFETY: s 는 유효한 CFString, buf 는 64 byte 버퍼.
    let ok = unsafe { CFStringGetCString(s, buf.as_mut_ptr(), 64, CF_STRING_ENCODING_UTF8) };
    // SAFETY: s 는 위에서 받은 +1 ref 이고 더 쓰지 않는다.
    unsafe { CFRelease(s) };
    if ok == 0 {
        return String::new();
    }
    // SAFETY: CFStringGetCString 성공 시 buf 는 NUL 로 끝난다.
    unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .to_ascii_lowercase()
}

/// `NSScreen.screens` 의 display id → `localizedName`.
fn screen_names() -> HashMap<u32, String> {
    let mut names = HashMap::new();
    // SAFETY: NSScreen.screens 는 메인 스레드에서 NSArray 를 돌려준다 (호출자 계약).
    let screens: *mut AnyObject = unsafe { msg_send![objc2::class!(NSScreen), screens] };
    if screens.is_null() {
        return names;
    }
    // SAFETY: screens 는 NSArray.
    let count: usize = unsafe { msg_send![screens, count] };
    let key = NSString::from_str("NSScreenNumber");
    for i in 0..count {
        // SAFETY: i < count.
        let screen: *mut AnyObject = unsafe { msg_send![screens, objectAtIndex: i] };
        if screen.is_null() {
            continue;
        }
        // SAFETY: deviceDescription 는 NSDictionary 를 돌려주는 NSScreen 메서드.
        let desc: *mut AnyObject = unsafe { msg_send![screen, deviceDescription] };
        if desc.is_null() {
            continue;
        }
        // SAFETY: objectForKey: 는 NSDictionary 메서드.
        let num: *mut AnyObject = unsafe { msg_send![desc, objectForKey: &*key] };
        if num.is_null() {
            continue;
        }
        // SAFETY: NSScreenNumber 값은 NSNumber.
        let id: u32 = unsafe { msg_send![num, unsignedIntValue] };
        // SAFETY: localizedName 는 NSString 을 돌려주는 NSScreen 메서드.
        let name: *mut AnyObject = unsafe { msg_send![screen, localizedName] };
        if name.is_null() {
            continue;
        }
        // SAFETY: name 은 autorelease 된 NSString 이고 현재 run loop pool 안에서만 쓴다.
        let name = unsafe { &*name.cast::<NSString>() }.to_string();
        names.insert(id, name);
    }
    names
}
