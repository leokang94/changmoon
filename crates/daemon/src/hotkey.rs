//! Carbon `RegisterEventHotKey` 로 전역 hotkey 를 등록하고 [`crate::actions::dispatch`] 로 넘긴다.
//!
//! [`start`] 에서 한 번 event handler 를 설치하고, [`on_config_changed`] 에서는
//! 기존 등록을 모두 해제한 뒤 새 binding 을 다시 등록한다.

use std::ffi::c_void;
use std::sync::Mutex;

use changmoon_config::{Config, Key, Modifiers, NamedKey};

use crate::actions::Action;

// ── Carbon FFI ───────────────────────────────────────────────────────────────

type OsStatus = i32;
type OsType = u32;

/// Carbon `EventTargetRef` — opaque 포인터.
type EventTargetRef = *mut c_void;
/// Carbon `EventHotKeyRef` — 등록 해제 시 필요한 핸들.
type EventHotKeyRef = *mut c_void;
/// Carbon `EventHandlerRef` — `InstallEventHandler` 출력 핸들 타입.
type EventHandlerRef = *mut c_void;
/// Carbon 이벤트 핸들러 콜백 호출 컨텍스트.
type EventHandlerCallRef = *mut c_void;
/// Carbon `EventRef` — 개별 이벤트.
type EventRef = *mut c_void;
/// Carbon 이벤트 핸들러 함수 포인터 타입.
type EventHandlerUpp = unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OsStatus;

/// `EventHotKeyID`: signature + id 쌍.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct EventHotKeyId {
    signature: OsType,
    id: u32,
}

/// `EventTypeSpec`: class + kind 쌍.
#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

// 'keyb' — Carbon kEventClassKeyboard
const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
// kEventHotKeyPressed = 5
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
// '----' — kEventParamDirectObject (CarbonEvents.h; same value as AppleEvents' keyDirectObject)
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
// 'hkid' — typeEventHotKeyID
const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
// 'CHMN' — changmoon 고유 hotkey signature
const HOTKEY_SIGNATURE: OsType = u32::from_be_bytes(*b"CHMN");

// modifier mask 상수 (CarbonEvents.h)
const MOD_CMD: u32 = 0x0100; // cmdKey
const MOD_SHIFT: u32 = 0x0200; // shiftKey
const MOD_OPT: u32 = 0x0800; // optionKey
const MOD_CTRL: u32 = 0x1000; // controlKey

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn RegisterEventHotKey(
        in_key_code: u32,
        in_modifiers: u32,
        in_hot_key_id: EventHotKeyId,
        in_target: EventTargetRef,
        in_options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> OsStatus;
    fn UnregisterEventHotKey(in_ref: EventHotKeyRef) -> OsStatus;
    fn InstallEventHandler(
        in_target: EventTargetRef,
        in_handler: EventHandlerUpp,
        in_num_types: usize,
        in_list: *const EventTypeSpec,
        in_user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> OsStatus;
    fn GetEventParameter(
        in_event: EventRef,
        in_name: u32,
        in_desired_type: u32,
        out_actual_type: *mut u32,
        in_buffer_size: usize,
        out_actual_size: *mut usize,
        out_data: *mut c_void,
    ) -> OsStatus;
}

// ── 전역 상태 ─────────────────────────────────────────────────────────────────

/// `EventHotKeyRef` 를 Mutex 로 보호하기 위한 Send 래퍼.
/// 메인 스레드에서만 등록·해제하므로 실제로 다른 스레드가 접근하지 않는다.
struct HotKeyRefSend(EventHotKeyRef);
// SAFETY: EventHotKeyRef 는 Carbon이 관리하는 opaque 핸들로,
//         동일 핸들에 여러 스레드가 동시에 접근하지 않는다.
//         Mutex 가 한 번에 한 소유자만 허용하므로 안전.
unsafe impl Send for HotKeyRefSend {}

/// hotkey 등록 상태. 메인 스레드에서 Mutex 를 통해 접근한다.
struct HotkeyState {
    /// hotkey id → Action 테이블
    table: Vec<(u32, Action)>,
    /// 등록된 hotkey 핸들 목록 (해제 시 사용)
    refs: Vec<HotKeyRefSend>,
    /// 이벤트 핸들러 설치 여부
    handler_installed: bool,
    /// 다음에 쓸 hotkey id
    next_id: u32,
}

impl HotkeyState {
    const fn new() -> Self {
        Self {
            table: Vec::new(),
            refs: Vec::new(),
            handler_installed: false,
            next_id: 1,
        }
    }
}

// SAFETY: 단일 Mutex 로 보호되며 메인 스레드에서만 실제로 접근한다.
static HOTKEY_STATE: Mutex<HotkeyState> = Mutex::new(HotkeyState::new());

// ── 공개 진입점 ───────────────────────────────────────────────────────────────

/// daemon 시작 시 한 번. event handler 를 설치하고 `config` 의 binding 을 등록한다.
pub fn start(config: &Config) {
    ensure_handler_installed();
    register_bindings(config);
}

/// `focus` 또는 `workspace` 섹션이 바뀐 config 로 reload 됐을 때.
/// 기존 등록을 전부 해제하고 새 binding 을 등록한다.
pub fn on_config_changed(config: &Config) {
    unregister_all();
    register_bindings(config);
}

// ── 내부 구현 ─────────────────────────────────────────────────────────────────

/// 아직 event handler 를 설치하지 않았으면 Carbon 에 등록한다.
fn ensure_handler_installed() {
    let mut state = HOTKEY_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.handler_installed {
        return;
    }

    let spec = EventTypeSpec {
        event_class: K_EVENT_CLASS_KEYBOARD,
        event_kind: K_EVENT_HOT_KEY_PRESSED,
    };

    // SAFETY: GetApplicationEventTarget 은 메인 스레드에서 항상 유효한 타겟을 반환한다.
    let target = unsafe { GetApplicationEventTarget() };
    let mut handler_ref: EventHandlerRef = std::ptr::null_mut();

    // SAFETY: target 은 유효, hotkey_callback 은 올바른 시그니처를 가진 함수,
    //         spec 은 스택에 살아 있고 복사되어 Carbon 에 저장된다.
    let status = unsafe {
        InstallEventHandler(
            target,
            hotkey_callback,
            1,
            &raw const spec,
            std::ptr::null_mut(),
            &raw mut handler_ref,
        )
    };

    if status == 0 {
        state.handler_installed = true;
        tracing::debug!("Carbon event handler 설치 완료");
    } else {
        tracing::error!("Carbon event handler 설치 실패: {status}");
    }
}

/// `config` 의 모든 binding 을 등록한다. 실패한 항목은 경고만 남긴다.
fn register_bindings(config: &Config) {
    let bindings = Action::bindings(config);
    let mut ok = 0u32;
    let mut fail = 0u32;

    // SAFETY: GetApplicationEventTarget 은 메인 스레드에서 항상 유효하다.
    let target = unsafe { GetApplicationEventTarget() };

    for (hotkey, action) in &bindings {
        let Some(vk) = key_to_vk(hotkey.key) else {
            tracing::warn!(
                hotkey = %hotkey,
                %action,
                "지원하지 않는 키 — 등록 건너뜀"
            );
            fail += 1;
            continue;
        };
        let mods = modifiers_to_mask(hotkey.modifiers);

        let mut state = HOTKEY_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = state.next_id;
        state.next_id += 1;
        drop(state); // 잠금을 짧게 유지

        let hkid = EventHotKeyId {
            signature: HOTKEY_SIGNATURE,
            id,
        };
        let mut hk_ref: EventHotKeyRef = std::ptr::null_mut();

        // SAFETY: target 유효, vk/mods 는 Carbon 이 받는 값 범위,
        //         out_ref 는 null-초기화된 로컬 변수.
        let status = unsafe { RegisterEventHotKey(vk, mods, hkid, target, 0, &raw mut hk_ref) };

        if status == 0 {
            let mut state = HOTKEY_STATE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.table.push((id, action.clone()));
            state.refs.push(HotKeyRefSend(hk_ref));
            ok += 1;
        } else {
            tracing::warn!(
                hotkey = %hotkey,
                %action,
                status,
                "hotkey 등록 실패 (Carbon OSStatus {status} — 이미 사용 중이면 -9878)"
            );
            fail += 1;
        }
    }

    tracing::info!("hotkey 등록: {ok} 개 성공, {fail} 개 실패");
}

/// 등록된 hotkey 를 모두 해제한다.
fn unregister_all() {
    let mut state = HOTKEY_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for HotKeyRefSend(hr) in state.refs.drain(..) {
        // SAFETY: hr 은 RegisterEventHotKey 가 돌려준 유효한 핸들이다.
        let status = unsafe { UnregisterEventHotKey(hr) };
        if status != 0 {
            tracing::warn!("UnregisterEventHotKey 실패: {status}");
        }
    }
    state.table.clear();
    tracing::debug!("모든 hotkey 해제 완료");
}

/// Carbon 이벤트 핸들러 콜백. Run loop 에서 메인 스레드로 호출된다.
unsafe extern "C" fn hotkey_callback(
    _call_ref: EventHandlerCallRef,
    event: EventRef,
    _user_data: *mut c_void,
) -> OsStatus {
    let mut hkid = EventHotKeyId {
        signature: 0,
        id: 0,
    };

    // SAFETY: event 는 Carbon 이벤트 매니저가 넘겨준 유효한 EventRef.
    //         hkid 는 typeEventHotKeyID 에 필요한 크기(8 bytes)를 갖는다.
    let status = unsafe {
        GetEventParameter(
            event,
            K_EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOT_KEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<EventHotKeyId>(),
            std::ptr::null_mut(),
            std::ptr::addr_of_mut!(hkid).cast::<c_void>(),
        )
    };
    if status != 0 {
        tracing::warn!("GetEventParameter 실패: {status}");
        return status;
    }

    let action = {
        let state = HOTKEY_STATE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .table
            .iter()
            .find(|(id, _)| *id == hkid.id)
            .map(|(_, a)| a.clone())
    };

    if let Some(action) = action {
        match crate::actions::dispatch(&action) {
            Ok(msg) => tracing::info!(%action, "hotkey 실행 성공: {msg}"),
            Err(err) => tracing::warn!(%action, "hotkey 실행 실패: {err}"),
        }
    }

    0 // noErr
}

// ── 키 코드 / modifier 변환 ──────────────────────────────────────────────────

/// `Key` → US ANSI virtual key code.
/// 없으면 `None` (config 검증 단계에서 걸러지지 않은 미지원 키).
#[allow(clippy::too_many_lines)] // 키코드 테이블이라 불가피
pub(crate) fn key_to_vk(key: Key) -> Option<u32> {
    match key {
        Key::Char(c) => char_to_vk(c),
        Key::F(n) => f_to_vk(n),
        Key::Named(k) => Some(named_to_vk(k)),
    }
}

/// 알파뉴메릭·구두점 → `kVK_ANSI_*` (US ANSI 배열 기준).
fn char_to_vk(c: char) -> Option<u32> {
    // https://developer.apple.com/documentation/appkit/1535851-virtual_key_codes (HIToolbox/Events.h)
    Some(match c {
        'a' => 0x00,
        's' => 0x01,
        'd' => 0x02,
        'f' => 0x03,
        'h' => 0x04,
        'g' => 0x05,
        'z' => 0x06,
        'x' => 0x07,
        'c' => 0x08,
        'v' => 0x09,
        'b' => 0x0B,
        'q' => 0x0C,
        'w' => 0x0D,
        'e' => 0x0E,
        'r' => 0x0F,
        'y' => 0x10,
        't' => 0x11,
        '1' => 0x12,
        '2' => 0x13,
        '3' => 0x14,
        '4' => 0x15,
        '6' => 0x16,
        '5' => 0x17,
        '=' => 0x18,
        '9' => 0x19,
        '7' => 0x1A,
        '-' => 0x1B,
        '8' => 0x1C,
        '0' => 0x1D,
        ']' => 0x1E,
        'o' => 0x1F,
        'u' => 0x20,
        '[' => 0x21,
        'i' => 0x22,
        'p' => 0x23,
        'l' => 0x25,
        'j' => 0x26,
        '\'' => 0x27,
        'k' => 0x28,
        ';' => 0x29,
        '\\' => 0x2A,
        ',' => 0x2B,
        '/' => 0x2C,
        'n' => 0x2D,
        'm' => 0x2E,
        '.' => 0x2F,
        '`' => 0x32,
        _ => return None,
    })
}

/// F1–F20 → `kVK_F*` (HIToolbox/Events.h).
fn f_to_vk(n: u8) -> Option<u32> {
    // HIToolbox/Events.h kVK_F*
    Some(match n {
        1 => 0x7A,
        2 => 0x78,
        3 => 0x63,
        4 => 0x76,
        5 => 0x60,
        6 => 0x61,
        7 => 0x62,
        8 => 0x64,
        9 => 0x65,
        10 => 0x6D,
        11 => 0x67,
        12 => 0x6F,
        13 => 0x69,
        14 => 0x6B,
        15 => 0x71,
        16 => 0x6A,
        17 => 0x40,
        18 => 0x4F,
        19 => 0x50,
        20 => 0x5A,
        _ => return None,
    })
}

/// `NamedKey` → virtual key code.
fn named_to_vk(key: NamedKey) -> u32 {
    match key {
        NamedKey::Return => 0x24,
        NamedKey::Tab => 0x30,
        NamedKey::Space => 0x31,
        NamedKey::Delete => 0x33, // Backspace
        NamedKey::Escape => 0x35,
        NamedKey::ForwardDelete => 0x75,
        NamedKey::Home => 0x73,
        NamedKey::End => 0x77,
        NamedKey::PageUp => 0x74,
        NamedKey::PageDown => 0x79,
        NamedKey::Left => 0x7B,
        NamedKey::Right => 0x7C,
        NamedKey::Down => 0x7D,
        NamedKey::Up => 0x7E,
    }
}

/// `Modifiers` → Carbon modifier mask.
pub(crate) fn modifiers_to_mask(mods: Modifiers) -> u32 {
    let mut mask = 0u32;
    if mods.ctrl {
        mask |= MOD_CTRL;
    }
    if mods.opt {
        mask |= MOD_OPT;
    }
    if mods.shift {
        mask |= MOD_SHIFT;
    }
    if mods.cmd {
        mask |= MOD_CMD;
    }
    mask
}

// ── 테스트 ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use changmoon_config::{Key, Modifiers, NamedKey};

    use super::{key_to_vk, modifiers_to_mask};

    // 주요 알파벳
    #[test]
    fn char_alpha_spot_check() {
        assert_eq!(key_to_vk(Key::Char('a')), Some(0x00));
        assert_eq!(key_to_vk(Key::Char('h')), Some(0x04));
        assert_eq!(key_to_vk(Key::Char('j')), Some(0x26));
        assert_eq!(key_to_vk(Key::Char('k')), Some(0x28));
        assert_eq!(key_to_vk(Key::Char('l')), Some(0x25));
        assert_eq!(key_to_vk(Key::Char('z')), Some(0x06));
    }

    // 구두점
    #[test]
    fn char_punct_spot_check() {
        assert_eq!(key_to_vk(Key::Char('[')), Some(0x21));
        assert_eq!(key_to_vk(Key::Char(']')), Some(0x1E));
        assert_eq!(key_to_vk(Key::Char(';')), Some(0x29));
        assert_eq!(key_to_vk(Key::Char('-')), Some(0x1B));
        assert_eq!(key_to_vk(Key::Char('=')), Some(0x18));
        assert_eq!(key_to_vk(Key::Char('\\')), Some(0x2A));
        assert_eq!(key_to_vk(Key::Char('\'')), Some(0x27));
        assert_eq!(key_to_vk(Key::Char(',')), Some(0x2B));
        assert_eq!(key_to_vk(Key::Char('.')), Some(0x2F));
        assert_eq!(key_to_vk(Key::Char('/')), Some(0x2C));
        assert_eq!(key_to_vk(Key::Char('`')), Some(0x32));
    }

    // 숫자
    #[test]
    fn char_digit_spot_check() {
        assert_eq!(key_to_vk(Key::Char('0')), Some(0x1D));
        assert_eq!(key_to_vk(Key::Char('1')), Some(0x12));
        assert_eq!(key_to_vk(Key::Char('9')), Some(0x19));
    }

    // 함수 키
    #[test]
    fn fkey_spot_check() {
        assert_eq!(key_to_vk(Key::F(1)), Some(0x7A));
        assert_eq!(key_to_vk(Key::F(12)), Some(0x6F));
        assert_eq!(key_to_vk(Key::F(20)), Some(0x5A));
        assert_eq!(key_to_vk(Key::F(21)), None);
    }

    // 명명된 키
    #[test]
    fn named_spot_check() {
        assert_eq!(key_to_vk(Key::Named(NamedKey::Tab)), Some(0x30));
        assert_eq!(key_to_vk(Key::Named(NamedKey::Space)), Some(0x31));
        assert_eq!(key_to_vk(Key::Named(NamedKey::Return)), Some(0x24));
        assert_eq!(key_to_vk(Key::Named(NamedKey::Escape)), Some(0x35));
        assert_eq!(key_to_vk(Key::Named(NamedKey::Left)), Some(0x7B));
        assert_eq!(key_to_vk(Key::Named(NamedKey::Up)), Some(0x7E));
    }

    // modifier mask
    #[test]
    fn modifier_masks() {
        let mods = Modifiers {
            ctrl: true,
            shift: true,
            opt: false,
            cmd: false,
        };
        assert_eq!(modifiers_to_mask(mods), 0x1200);

        let mods_all = Modifiers {
            ctrl: true,
            opt: true,
            shift: true,
            cmd: true,
        };
        assert_eq!(modifiers_to_mask(mods_all), 0x1B00);

        assert_eq!(modifiers_to_mask(Modifiers::default()), 0);
    }
}
