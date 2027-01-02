//! 설치된 앱 목록과 icon.
//!
//! 앱 폴더들을 훑고 실행 중인 일반 앱을 더해 한 번만 만든 뒤 cache 한다.
//! 이름은 Finder 가 보여 주는 이름(`displayNameAtPath:`), icon 은 64×64 PNG 이다.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui_kit::{Image, ImageFormat};
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplicationActivationPolicy, NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep,
    NSDeviceRGBColorSpace, NSGraphicsContext, NSWorkspace,
};
use objc2_foundation::{NSBundle, NSDictionary, NSFileManager, NSPoint, NSRect, NSSize, NSString};

/// 앱 하나. `bundle_id` 가 config 에 들어가는 값이다.
#[derive(Clone)]
pub struct AppInfo {
    pub bundle_id: String,
    /// 사용자에게 보여 줄 이름. 찾지 못하면 `bundle_id`.
    pub name: String,
    /// 앱 icon (64×64 PNG). 찾지 못하면 `None`.
    pub icon: Option<Arc<Image>>,
}

const ICON_SIZE: f64 = 64.0;

static INSTALLED: LazyLock<Vec<AppInfo>> = LazyLock::new(scan);

thread_local! {
    /// 목록에 없어서 따로 찾아 본 앱. render 마다 다시 찾지 않도록 기억한다.
    static EXTRA: RefCell<HashMap<String, AppInfo>> = RefCell::new(HashMap::new());
}

/// 설치된 앱 전체 (이름순, bundle id 중복 없음). 처음 호출 때 한 번 읽고 cache 한다.
pub fn installed_apps() -> &'static [AppInfo] {
    &INSTALLED
}

/// `bundle_id` 의 앱 정보. 목록에 없으면 Launch Services 로 찾고, 그래도 없으면
/// 이름 = `bundle_id`, icon 없음.
pub fn app_info(bundle_id: &str) -> AppInfo {
    if let Some(app) = installed_apps().iter().find(|a| a.bundle_id == bundle_id) {
        return app.clone();
    }
    EXTRA.with_borrow_mut(|extra| {
        extra
            .entry(bundle_id.to_owned())
            .or_insert_with(|| lookup(bundle_id))
            .clone()
    })
}

fn lookup(bundle_id: &str) -> AppInfo {
    let workspace = NSWorkspace::sharedWorkspace();
    workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))
        .and_then(|url| url.path())
        .and_then(|path| app_at(Path::new(&path.to_string()), &workspace))
        .map_or_else(
            || AppInfo {
                bundle_id: bundle_id.to_owned(),
                name: bundle_id.to_owned(),
                icon: None,
            },
            |app| AppInfo {
                bundle_id: bundle_id.to_owned(),
                ..app
            },
        )
}

fn scan() -> Vec<AppInfo> {
    let workspace = NSWorkspace::sharedWorkspace();

    let mut paths = Vec::new();
    for dir in app_dirs() {
        collect_app_paths(&dir, &mut paths);
    }
    // 앱 폴더 밖에서 실행 중인 일반 앱 (개발 중인 앱, 다른 volume 의 앱 등).
    for app in workspace.runningApplications() {
        if app.activationPolicy() != NSApplicationActivationPolicy::Regular {
            continue;
        }
        if let Some(path) = app.bundleURL().and_then(|url| url.path()) {
            paths.push(PathBuf::from(path.to_string()));
        }
    }

    let mut seen_paths = HashSet::new();
    let apps = paths
        .iter()
        .filter(|p| seen_paths.insert(*p))
        .filter_map(|p| app_at(p, &workspace))
        .collect();
    dedup_sorted(apps)
}

/// 먼저 나온 bundle id 를 남기고 이름순(대소문자 무시)으로 정렬한다.
fn dedup_sorted(mut apps: Vec<AppInfo>) -> Vec<AppInfo> {
    let mut seen = HashSet::new();
    apps.retain(|a| seen.insert(a.bundle_id.clone()));
    apps.sort_by_cached_key(|a| a.name.to_lowercase());
    apps
}

fn app_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/Applications",
        "/Applications/Utilities",
        "/System/Applications",
        "/System/Applications/Utilities",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = std::env::home_dir() {
        dirs.push(home.join("Applications"));
    }
    dirs
}

fn is_app(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "app")
}

/// `dir` 바로 아래의 `.app` 과, 하위 폴더 한 단계 안의 `.app` (`Chrome Apps.localized` 등).
fn collect_app_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if is_app(&path) {
            out.push(path);
        } else if path.is_dir()
            && let Ok(sub) = std::fs::read_dir(&path)
        {
            out.extend(sub.flatten().map(|e| e.path()).filter(|p| is_app(p)));
        }
    }
}

fn app_at(path: &Path, workspace: &NSWorkspace) -> Option<AppInfo> {
    let ns_path = NSString::from_str(path.to_str()?);
    let bundle = NSBundle::bundleWithPath(&ns_path)?;
    let bundle_id = bundle.bundleIdentifier()?.to_string();

    let display = NSFileManager::defaultManager()
        .displayNameAtPath(&ns_path)
        .to_string();
    let display = display.strip_suffix(".app").unwrap_or(&display).to_owned();
    let name = if display.is_empty() {
        info_string(&bundle, "CFBundleName").unwrap_or_else(|| bundle_id.clone())
    } else {
        display
    };

    let icon = icon_png(workspace, &ns_path)
        .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
    Some(AppInfo {
        bundle_id,
        name,
        icon,
    })
}

fn info_string(bundle: &NSBundle, key: &str) -> Option<String> {
    let value = bundle.objectForInfoDictionaryKey(&NSString::from_str(key))?;
    value
        .downcast::<NSString>()
        .ok()
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

/// 파일 icon 을 64×64 bitmap 에 그려 PNG 로 만든다.
fn icon_png(workspace: &NSWorkspace, path: &NSString) -> Option<Vec<u8>> {
    let image = workspace.iconForFile(path);
    #[allow(clippy::cast_possible_truncation)] // 64 는 NSInteger 에 들어간다
    let pixels = ICON_SIZE as isize;
    // SAFETY: planes 가 null 이면 AppKit 이 buffer 를 할당한다. 나머지 인자는
    // non-planar 8bit RGBA 를 기술하고 bytesPerRow/bitsPerPixel 0 은 자동 계산이다.
    // NSDeviceRGBColorSpace 는 AppKit 이 정의한 상수 string 이다.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            pixels,
            pixels,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat(0),
            0,
            0,
        )
    }?;

    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    image.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(ICON_SIZE, ICON_SIZE),
    ));
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();

    let props: Retained<NSDictionary<NSString, objc2::runtime::AnyObject>> = NSDictionary::new();
    // SAFETY: properties 는 NSBitmapImageRepPropertyKey(= NSString) → AnyObject 의 빈 dictionary 다.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str) -> AppInfo {
        AppInfo {
            bundle_id: id.into(),
            name: name.into(),
            icon: None,
        }
    }

    #[test]
    fn dedup_keeps_first_and_sorts_case_insensitively() {
        let apps = dedup_sorted(vec![
            app("com.b", "safari"),
            app("com.a", "Zed"),
            app("com.b", "Safari copy"),
            app("com.c", "Arc"),
        ]);
        let got: Vec<_> = apps
            .iter()
            .map(|a| (a.bundle_id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            got,
            [("com.c", "Arc"), ("com.b", "safari"), ("com.a", "Zed")]
        );
    }
}
