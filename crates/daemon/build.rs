// SkyLight 는 Private framework 이므로 링크 경로를 명시해야 한다.
// 참고: acsandmann/rift build.rs (Apache-2.0)
fn main() {
    println!("cargo:rustc-link-search=framework=/System/Library/PrivateFrameworks");
    println!("cargo:rustc-link-lib=framework=SkyLight");
    // CoreFoundation / CoreGraphics 는 macOS SDK 에 포함되어 있어 별도 경로 불필요.
    println!("cargo:rerun-if-changed=build.rs");
}
