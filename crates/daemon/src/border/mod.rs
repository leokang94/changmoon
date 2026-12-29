//! focused window border 구현.
//!
//! - [`geometry`]: border 창 배치·그리기 순수 함수 + unit test.
//! - [`window`]: 단일 SkyLight overlay 창 RAII.
//! - [`tracker`]: `BorderManager` — 창 추적, 이벤트 dispatch, focus 계산.
pub mod geometry;
pub mod tracker;
pub mod window;
