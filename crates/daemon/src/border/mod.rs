//! focused window border 구현.
//!
//! - [`geometry`]: border 창 배치·그리기 순수 함수 + unit test.
//! - [`window`]: `NSWindow` + `CAShapeLayer` border overlay (Backend A).
//! - [`overlay`]: M6 focus effect overlay 창 (`OverlayWindow` — `CALayer` 호스팅).
//! - [`tracker`]: `BorderManager` — 창 추적, 이벤트 dispatch, focus 계산.
pub mod geometry;
pub mod overlay;
pub mod tracker;
pub mod window;
