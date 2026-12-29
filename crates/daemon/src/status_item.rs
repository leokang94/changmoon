//! `NSStatusItem` 과 메뉴 생성.
//!
//! [`create`] 는 시스템 status bar 에 항목을 추가하고 SF Symbol `macwindow` 아이콘
//! (또는 폴백 텍스트 `CM`) 과 메뉴를 붙인다.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSImage, NSStatusBar, NSStatusItem};
use objc2_foundation::{MainThreadMarker, NSString};

use crate::app::create_menu;

/// status bar 에 `changmoon` 항목을 만들어 반환한다.
///
/// `target` 은 각 메뉴 액션의 수신자 (`DaemonDelegate` 인스턴스 포인터)다.
pub fn create(mtm: MainThreadMarker, target: &AnyObject) -> Retained<NSStatusItem> {
    // NSVariableStatusItemLength = -1.0
    let status_bar = NSStatusBar::systemStatusBar();
    let item = status_bar.statusItemWithLength(-1.0);

    // 버튼에 아이콘 설정.
    if let Some(button) = item.button(mtm) {
        // SF Symbol 사용 시도.
        let symbol_name = NSString::from_str("macwindow");
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&symbol_name, None);

        if let Some(img) = image {
            img.setTemplate(true);
            button.setImage(Some(&img));
        } else {
            // SF Symbol 을 불러올 수 없으면 텍스트 폴백.
            button.setTitle(&NSString::from_str("CM"));
        }
    }

    // 메뉴를 붙인다.
    let menu = create_menu(mtm, target);
    item.setMenu(Some(&menu));

    item
}
