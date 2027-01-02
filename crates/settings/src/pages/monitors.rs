//! Monitors 화면.
//!
//! `[[monitors]]` 의 모든 필드를 편집한다.
//! - 배치: 연결된 display 를 실제 배치대로 축소해 그리고, workspace chip 을 끌어 display 에 놓으면
//!   그 monitor 에 할당된다 (`workspaces`). 항목이 없으면 `name`·`uuid` 로 새로 만든다.
//! - monitor 별 설정: `name` 편집, 고정 앱(`apps`) 추가·제거, 연결 안 된 항목 삭제.

use changmoon_config::{Config, Monitor};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, ClickEvent, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, img, px,
};

use crate::env::apps::{app_info, installed_apps};
use crate::env::displays::{DisplayInfo, current_displays};
use crate::store::Store;

// ── 순수 헬퍼 (unit test 대상) ───────────────────────────────────────────────

/// monitor map 위의 사각형 (point 단위, map 영역 top-left 기준).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MapRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// display 들을 `area` (width, height) 안에 비율을 유지해 축소·가운데 정렬한다.
///
/// 전체 display 의 bounding box 를 기준으로 하므로 main 왼쪽의 음수 x display 도
/// 그대로 왼쪽에 놓인다. 반환값은 `displays` 와 같은 순서다.
pub(crate) fn map_layout(displays: &[DisplayInfo], area: (f64, f64)) -> Vec<MapRect> {
    if displays.is_empty() {
        return Vec::new();
    }
    let min_x = displays.iter().map(|d| d.x).fold(f64::INFINITY, f64::min);
    let min_y = displays.iter().map(|d| d.y).fold(f64::INFINITY, f64::min);
    let max_x = displays
        .iter()
        .map(|d| d.x + d.width)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = displays
        .iter()
        .map(|d| d.y + d.height)
        .fold(f64::NEG_INFINITY, f64::max);
    let bw = (max_x - min_x).max(1.0);
    let bh = (max_y - min_y).max(1.0);
    let scale = (area.0 / bw).min(area.1 / bh);
    let off_x = (area.0 - bw * scale) / 2.0;
    let off_y = (area.1 - bh * scale) / 2.0;
    displays
        .iter()
        .map(|d| MapRect {
            x: off_x + (d.x - min_x) * scale,
            y: off_y + (d.y - min_y) * scale,
            width: d.width * scale,
            height: d.height * scale,
        })
        .collect()
}

/// display 마다 연결된 `[[monitors]]` index. daemon 과 같은 규칙이다:
/// uuid 일치(대소문자 무시)가 우선이고, 남은 것끼리 이름으로 맞춘다.
pub(crate) fn match_displays(monitors: &[Monitor], displays: &[DisplayInfo]) -> Vec<Option<usize>> {
    let mut result: Vec<Option<usize>> = vec![None; displays.len()];
    let mut claimed = vec![false; monitors.len()];
    for (mi, m) in monitors.iter().enumerate() {
        let Some(u) = &m.uuid else { continue };
        if let Some(di) = displays
            .iter()
            .enumerate()
            .position(|(di, d)| result[di].is_none() && d.uuid.eq_ignore_ascii_case(u))
        {
            result[di] = Some(mi);
            claimed[mi] = true;
        }
    }
    for (mi, m) in monitors.iter().enumerate() {
        if claimed[mi] {
            continue;
        }
        if let Some(di) = displays
            .iter()
            .enumerate()
            .position(|(di, d)| result[di].is_none() && d.name == m.name)
        {
            result[di] = Some(mi);
            claimed[mi] = true;
        }
    }
    result
}

/// display (`uuid`, `name`) 의 `[[monitors]]` index. 없으면 새로 만든다.
///
/// uuid 일치(대소문자 무시)가 우선이고, 없으면 uuid 가 비어 있는 같은 이름 항목을 쓰며
/// 그 항목에 uuid 를 채운다.
pub(crate) fn ensure_monitor(config: &mut Config, uuid: &str, name: &str) -> usize {
    let uuid_opt = (!uuid.is_empty()).then(|| uuid.to_owned());
    if !uuid.is_empty()
        && let Some(i) = config.monitors.iter().position(|m| {
            m.uuid
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(uuid))
        })
    {
        return i;
    }
    if let Some(i) = config
        .monitors
        .iter()
        .position(|m| m.uuid.is_none() && m.name == name)
    {
        config.monitors[i].uuid = uuid_opt;
        return i;
    }
    config.monitors.push(Monitor {
        name: name.to_owned(),
        uuid: uuid_opt,
        workspaces: Vec::new(),
        apps: Vec::new(),
    });
    config.monitors.len() - 1
}

/// workspace `ws` 를 `monitors[idx]` 에 할당하고 다른 monitor 에서는 뺀다.
pub(crate) fn assign_to_monitor(config: &mut Config, ws: &str, idx: usize) {
    for (i, m) in config.monitors.iter_mut().enumerate() {
        if i == idx {
            if !m.workspaces.iter().any(|w| w == ws) {
                m.workspaces.push(ws.to_owned());
            }
        } else {
            m.workspaces.retain(|w| w != ws);
        }
    }
}

/// workspace `ws` 를 display (`uuid`, `name`) 의 monitor 에 할당한다.
/// 항목이 없으면 만들고, 다른 monitor 에서는 뺀다 (중복 할당은 검증 오류).
pub(crate) fn assign_workspace(config: &mut Config, ws: &str, uuid: &str, name: &str) {
    let idx = ensure_monitor(config, uuid, name);
    assign_to_monitor(config, ws, idx);
}

/// workspace `ws` 를 모든 monitor 에서 뺀다 (→ main display).
pub(crate) fn unassign_workspace(config: &mut Config, ws: &str) {
    for m in &mut config.monitors {
        m.workspaces.retain(|w| w != ws);
    }
}

/// `bundle_id` 를 `monitors[idx]` 에 고정한다. 앱은 monitor 하나에만 고정되므로 다른 곳에서는 뺀다.
pub(crate) fn pin_app(config: &mut Config, idx: usize, bundle_id: &str) {
    for (i, m) in config.monitors.iter_mut().enumerate() {
        if i == idx {
            if !m.apps.iter().any(|a| a == bundle_id) {
                m.apps.push(bundle_id.to_owned());
            }
        } else {
            m.apps.retain(|a| a != bundle_id);
        }
    }
}

/// `bundle_id` 를 `monitors[idx]` 고정 목록에서 뺀다.
pub(crate) fn unpin_app(config: &mut Config, idx: usize, bundle_id: &str) {
    if let Some(m) = config.monitors.get_mut(idx) {
        m.apps.retain(|a| a != bundle_id);
    }
}

// ── 드래그 ───────────────────────────────────────────────────────────────────

/// 드래그 중인 workspace.
#[derive(Clone)]
struct DragWs {
    name: String,
}

/// 드래그 중 커서 옆에 그리는 chip.
struct DragGhost {
    name: SharedString,
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .text_sm()
            .child(self.name.clone())
    }
}

// ── State ────────────────────────────────────────────────────────────────────

/// monitor map 영역 크기 (point).
const MAP_AREA: (f64, f64) = (560.0, 220.0);
/// 앱 추가 목록에 보여 줄 최대 개수.
const MAX_APP_RESULTS: usize = 80;

pub struct State {
    store: Entity<Store>,
    /// 연결된 display. 화면을 열 때와 "새로고침" 때 읽는다.
    displays: Vec<DisplayInfo>,
    /// `monitors[i].name` 편집 input. monitor 수가 바뀌면 다시 만든다.
    name_inputs: Vec<Entity<InputState>>,
    name_subs: Vec<Subscription>,
    /// 앱 추가 목록의 검색 input.
    app_search: Entity<InputState>,
    /// 앱 추가 목록을 연 monitor index.
    picking: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("앱 이름 또는 bundle id"));
        let subscriptions = vec![
            cx.subscribe(&app_search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            // 되돌리기·다른 화면의 변경 → name input 동기화.
            cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                this.sync_name_inputs(window, cx);
            }),
        ];
        let mut this = Self {
            store,
            displays: current_displays(),
            name_inputs: Vec::new(),
            name_subs: Vec::new(),
            app_search,
            picking: None,
            _subscriptions: subscriptions,
        };
        this.sync_name_inputs(window, cx);
        this
    }

    fn edit(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Config)) {
        self.store.update(cx, |s, cx| s.update(cx, f));
    }

    /// name input 을 config 에 맞춘다. 개수가 다르면 새로 만든다.
    fn sync_name_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .store
            .read(cx)
            .config()
            .monitors
            .iter()
            .map(|m| m.name.clone())
            .collect();
        if names.len() == self.name_inputs.len() {
            for (input, name) in self.name_inputs.iter().zip(&names) {
                if input.read(cx).value().as_ref() != name.as_str() {
                    // set_value 는 Change 를 내지 않는다.
                    input.update(cx, |st, cx| st.set_value(name.clone(), window, cx));
                }
            }
            return;
        }
        self.name_inputs.clear();
        self.name_subs.clear();
        for (i, name) in names.into_iter().enumerate() {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("이름")
                    .default_value(name)
            });
            self.name_subs.push(cx.subscribe_in(
                &input,
                window,
                move |this: &mut Self, input, ev: &InputEvent, _, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    let value = input.read(cx).value().to_string();
                    let changed = this
                        .store
                        .read(cx)
                        .config()
                        .monitors
                        .get(i)
                        .is_some_and(|m| m.name != value);
                    if changed {
                        this.edit(cx, |c| c.monitors[i].name = value);
                    }
                },
            ));
            self.name_inputs.push(input);
        }
        if self.picking.is_some_and(|p| p >= self.name_inputs.len()) {
            self.picking = None;
        }
    }

    // ── 배치 (monitor map + tray) ────────────────────────────────────────────

    fn render_layout(&self, cx: &Context<Self>) -> AnyElement {
        let config = self.store.read(cx).config();
        let mapping = match_displays(&config.monitors, &self.displays);
        let muted_fg = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted_fg)
                            .child("workspace 를 끌어 monitor 에 놓으면 그 monitor 에 할당됩니다."),
                    )
                    .child(
                        Button::new("refresh-displays")
                            .label("display 새로고침")
                            .ghost()
                            .compact()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.displays = current_displays();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .justify_center()
                    .child(self.render_map(config, &mapping, cx)),
            )
            .child(render_tray(config, cx))
            .children(render_disconnected(config, &mapping, cx))
            .into_any_element()
    }

    /// 연결된 display 를 실제 배치대로 축소해 그린다. display 마다 drop target 이다.
    fn render_map(&self, config: &Config, mapping: &[Option<usize>], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (border, muted_fg, primary, surface, drop_bg) = (
            theme.border,
            theme.muted_foreground,
            theme.primary,
            theme.secondary,
            theme.drop_target,
        );
        if self.displays.is_empty() {
            return div()
                .text_sm()
                .text_color(muted_fg)
                .child("연결된 display 를 찾지 못했습니다.");
        }
        let rects = map_layout(&self.displays, MAP_AREA);
        div()
            .relative()
            .w(to_px(MAP_AREA.0))
            .h(to_px(MAP_AREA.1))
            .children(
                self.displays
                    .iter()
                    .zip(&rects)
                    .enumerate()
                    .map(|(di, (d, r))| {
                        let mapped = mapping[di];
                        let workspaces = mapped
                            .map(|mi| config.monitors[mi].workspaces.as_slice())
                            .unwrap_or_default();
                        let (uuid, name) = (d.uuid.clone(), d.name.clone());
                        div()
                            .id(("display", di))
                            .absolute()
                            .left(to_px(r.x))
                            .top(to_px(r.y))
                            .w(to_px(r.width))
                            .h(to_px(r.height))
                            .p_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .overflow_hidden()
                            .rounded_md()
                            .border_2()
                            .border_color(border)
                            .bg(surface)
                            .drag_over::<DragWs>(move |s, _, _, _| {
                                s.border_color(primary).bg(drop_bg)
                            })
                            .on_drop(cx.listener(move |this, d: &DragWs, _, cx| {
                                let ws = d.name.clone();
                                this.edit(cx, |c| match mapped {
                                    Some(mi) => assign_to_monitor(c, &ws, mi),
                                    None => assign_workspace(c, &ws, &uuid, &name),
                                });
                            }))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_xs()
                                    .child(div().truncate().child(d.name.clone()))
                                    .when(d.is_main, |this| {
                                        this.child(
                                            div()
                                                .px_1()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(primary)
                                                .text_color(primary)
                                                .child("main"),
                                        )
                                    }),
                            )
                            .child(chip_row(workspaces.iter(), cx))
                    }),
            )
    }

    // ── monitor 별 설정 (이름, 고정 앱) ──────────────────────────────────────

    fn render_monitors(&self, cx: &Context<Self>) -> AnyElement {
        let config = self.store.read(cx).config();
        let mapping = match_displays(&config.monitors, &self.displays);
        let muted_fg = cx.theme().muted_foreground;

        // 항목이 없는 연결된 display → 항목 추가 버튼 (workspace 없이 앱만 고정할 때).
        let add_buttons = self
            .displays
            .iter()
            .enumerate()
            .filter(|(di, _)| mapping[*di].is_none())
            .map(|(di, d)| {
                let (uuid, name) = (d.uuid.clone(), d.name.clone());
                Button::new(("add-monitor", di))
                    .label(format!("+ {} 항목 추가", d.name))
                    .ghost()
                    .compact()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit(cx, |c| {
                            ensure_monitor(c, &uuid, &name);
                        });
                    }))
            });

        v_flex()
            .gap_3()
            .children(
                (0..config.monitors.len())
                    .map(|mi| self.render_card(config, mi, mapping.contains(&Some(mi)), cx)),
            )
            .when(config.monitors.is_empty(), |this| {
                this.child(div().text_sm().text_color(muted_fg).child(
                    "monitor 항목이 없습니다. 위에서 workspace 를 display 에 끌어 놓으면 생깁니다.",
                ))
            })
            .child(h_flex().flex_wrap().gap_1().children(add_buttons))
            .into_any_element()
    }

    /// `monitors[mi]` 카드: 이름, 연결 상태, 고정 앱.
    fn render_card(&self, config: &Config, mi: usize, connected: bool, cx: &Context<Self>) -> Div {
        let m = &config.monitors[mi];
        let theme = cx.theme();
        let (border, muted_fg, success) = (theme.border, theme.muted_foreground, theme.success);
        let pinned = h_flex()
            .flex_wrap()
            .gap_1()
            .children(m.apps.iter().map(|bundle_id| {
                let info = app_info(bundle_id);
                let bid = bundle_id.clone();
                h_flex()
                    .gap_1()
                    .pl_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .children(info.icon.map(|icon| img(icon).size(px(16.))))
                    .child(div().text_sm().child(info.name))
                    .child(
                        Button::new(SharedString::from(format!("unpin-{mi}-{bundle_id}")))
                            .label("✕")
                            .ghost()
                            .compact()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |c| unpin_app(c, mi, &bid));
                            })),
                    )
            }));
        let picking = self.picking == Some(mi);

        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .children(
                        self.name_inputs
                            .get(mi)
                            .map(|i| div().w(px(220.)).child(Input::new(i))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if connected { success } else { muted_fg })
                            .child(if connected {
                                "연결됨"
                            } else {
                                "연결 안 됨"
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(muted_fg)
                            .truncate()
                            .child(m.uuid.clone().unwrap_or_default()),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        div()
                            .w(px(60.))
                            .text_sm()
                            .text_color(muted_fg)
                            .child("고정 앱"),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(pinned)
                            .child(
                                Button::new(("pick-app", mi))
                                    .label(if picking { "닫기" } else { "+ 앱 추가" })
                                    .ghost()
                                    .compact()
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.picking = if this.picking == Some(mi) {
                                            None
                                        } else {
                                            Some(mi)
                                        };
                                        cx.notify();
                                    })),
                            )
                            .children(picking.then(|| self.render_app_picker(mi, config, cx))),
                    ),
            )
    }

    /// 설치된 앱 검색 목록. 누르면 `monitors[mi]` 에 고정한다.
    fn render_app_picker(&self, mi: usize, config: &Config, cx: &Context<Self>) -> AnyElement {
        let query = self.app_search.read(cx).value().to_lowercase();
        let theme = cx.theme();
        let (border, muted_fg, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let rows = installed_apps()
            .iter()
            .filter(|a| {
                query.is_empty()
                    || a.name.to_lowercase().contains(&query)
                    || a.bundle_id.to_lowercase().contains(&query)
            })
            .filter(|a| !config.monitors[mi].apps.contains(&a.bundle_id))
            .take(MAX_APP_RESULTS)
            .map(|a| {
                // 다른 monitor 에 고정돼 있으면 옮겨진다는 표시.
                let elsewhere = config
                    .monitors
                    .iter()
                    .find(|m| m.apps.contains(&a.bundle_id))
                    .map(|m| format!("{} 에서 이동", m.name));
                let bid = a.bundle_id.clone();
                h_flex()
                    .id(SharedString::from(format!("app-{mi}-{}", a.bundle_id)))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .children(a.icon.clone().map(|icon| img(icon).size(px(18.))))
                    .child(div().text_sm().child(a.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(muted_fg)
                            .truncate()
                            .child(a.bundle_id.clone()),
                    )
                    .children(elsewhere.map(|t| div().text_xs().text_color(muted_fg).child(t)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picking = None;
                        this.edit(cx, |c| pin_app(c, mi, &bid));
                    }))
            });

        v_flex()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(Input::new(&self.app_search).cleanable(true))
            .child(
                v_flex()
                    .id(("app-list", mi))
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }
}

/// 미할당 workspace tray. 여기로 끌어 놓으면 할당이 풀린다.
fn render_tray(config: &Config, cx: &Context<State>) -> impl IntoElement {
    let theme = cx.theme();
    let (border, muted_fg, primary, drop_bg) = (
        theme.border,
        theme.muted_foreground,
        theme.primary,
        theme.drop_target,
    );
    let assigned: Vec<&str> = config
        .monitors
        .iter()
        .flat_map(|m| m.workspaces.iter().map(String::as_str))
        .collect();
    let unassigned = config
        .workspace
        .items
        .iter()
        .map(|w| &w.name)
        .filter(|n| !assigned.contains(&n.as_str()));
    v_flex()
        .id("tray")
        .gap_1()
        .p_2()
        .min_h(px(56.))
        .rounded_md()
        .border_1()
        .border_dashed()
        .border_color(border)
        .drag_over::<DragWs>(move |s, _, _, _| s.border_color(primary).bg(drop_bg))
        .on_drop(cx.listener(|this, d: &DragWs, _, cx| {
            let ws = d.name.clone();
            this.edit(cx, |c| unassign_workspace(c, &ws));
        }))
        .child(
            div()
                .text_xs()
                .text_color(muted_fg)
                .child("미할당 → main display 로 감"),
        )
        .child(chip_row(unassigned, cx))
}

/// 연결 안 된 `[[monitors]]` 항목. drop target 이고, 삭제할 수 있다.
fn render_disconnected(
    config: &Config,
    mapping: &[Option<usize>],
    cx: &Context<State>,
) -> Option<impl IntoElement> {
    let disconnected: Vec<usize> = (0..config.monitors.len())
        .filter(|mi| !mapping.contains(&Some(*mi)))
        .collect();
    if disconnected.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let (border, muted_fg, primary, drop_bg) = (
        theme.border,
        theme.muted_foreground,
        theme.primary,
        theme.drop_target,
    );
    Some(
        v_flex()
            .gap_1()
            .child(div().text_sm().text_color(muted_fg).child("연결 안 됨"))
            .children(disconnected.into_iter().map(|mi| {
                let m = &config.monitors[mi];
                h_flex()
                    .id(("disconnected", mi))
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .drag_over::<DragWs>(move |s, _, _, _| s.border_color(primary).bg(drop_bg))
                    .on_drop(cx.listener(move |this, d: &DragWs, _, cx| {
                        let ws = d.name.clone();
                        this.edit(cx, |c| assign_to_monitor(c, &ws, mi));
                    }))
                    .child(
                        v_flex()
                            .w(px(160.))
                            .child(div().text_sm().truncate().child(m.name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted_fg)
                                    .truncate()
                                    .child(m.uuid.clone().unwrap_or_default()),
                            ),
                    )
                    .child(div().flex_1().child(chip_row(m.workspaces.iter(), cx)))
                    .child(
                        Button::new(("delete-monitor", mi))
                            .label("삭제")
                            .ghost()
                            .compact()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |c| {
                                    if mi < c.monitors.len() {
                                        c.monitors.remove(mi);
                                    }
                                });
                            })),
                    )
            })),
    )
}

/// f64 point → `Pixels`.
#[allow(clippy::cast_possible_truncation)] // 화면 좌표라 f32 정밀도로 충분하다.
fn to_px(v: f64) -> Pixels {
    px(v as f32)
}

/// workspace chip 들. 각 chip 은 끌 수 있다.
fn chip_row<'a>(names: impl Iterator<Item = &'a String>, cx: &Context<State>) -> Div {
    let theme = cx.theme();
    let (bg, fg, border) = (theme.background, theme.foreground, theme.border);
    div().flex().flex_wrap().gap_1().children(names.map(|name| {
        div()
            .id(SharedString::from(format!("ws-chip-{name}")))
            .px_2()
            .py_0p5()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_xs()
            .cursor_grab()
            .child(name.clone())
            .on_drag(DragWs { name: name.clone() }, |d, _, _, cx| {
                cx.new(|_| DragGhost {
                    name: SharedString::from(d.name.clone()),
                })
            })
    }))
}

// ── page ─────────────────────────────────────────────────────────────────────

pub fn page(state: &Entity<State>) -> SettingPage {
    let layout = state.clone();
    let monitors = state.clone();
    SettingPage::new("Monitors")
        .group(
            SettingGroup::new()
                .title("Workspace 배치")
                .item(SettingItem::render(move |_, _, cx| {
                    layout.update(cx, |this, cx| this.render_layout(cx))
                })),
        )
        .group(
            SettingGroup::new()
                .title("모니터별 설정")
                .item(SettingItem::render(move |_, _, cx| {
                    monitors.update(cx, |this, cx| this.render_monitors(cx))
                })),
        )
}

// ── 테스트 ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use changmoon_config::WorkspaceItem;

    fn display(
        uuid: &str,
        name: &str,
        x: f64,
        width: f64,
        height: f64,
        is_main: bool,
    ) -> DisplayInfo {
        DisplayInfo {
            uuid: uuid.into(),
            name: name.into(),
            x,
            y: 0.0,
            width,
            height,
            is_main,
        }
    }

    fn ws(name: &str) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: None,
            open_apps_on_activation: false,
            apps: Vec::new(),
        }
    }

    fn config() -> Config {
        let mut c = Config::default();
        c.workspace.items = vec![ws("A"), ws("B"), ws("C")];
        c.monitors = vec![Monitor {
            name: "LG HDR 4K".into(),
            uuid: Some("227FFD85-1406-4C51-B703-FDD117689CC6".into()),
            workspaces: vec!["A".into(), "B".into()],
            apps: vec!["com.apple.Safari".into()],
        }];
        c
    }

    fn has_errors(c: &Config) -> bool {
        c.validate()
            .iter()
            .any(|i| i.severity == changmoon_config::Severity::Error)
    }

    #[test]
    fn assign_matches_uuid_case_insensitively() {
        let mut c = config();
        assign_workspace(
            &mut c,
            "C",
            "227ffd85-1406-4c51-b703-fdd117689cc6",
            "LG HDR 4K",
        );
        assert_eq!(c.monitors.len(), 1);
        assert_eq!(c.monitors[0].workspaces, ["A", "B", "C"]);
        assert!(!has_errors(&c));
    }

    #[test]
    fn assign_creates_monitor_and_moves_workspace() {
        let mut c = config();
        assign_workspace(
            &mut c,
            "B",
            "2fff6d68-d498-4d22-a95c-0af3db9ae4b8",
            "Q27P2G5",
        );
        assert_eq!(c.monitors.len(), 2);
        assert_eq!(c.monitors[0].workspaces, ["A"]);
        assert_eq!(c.monitors[1].name, "Q27P2G5");
        assert_eq!(
            c.monitors[1].uuid.as_deref(),
            Some("2fff6d68-d498-4d22-a95c-0af3db9ae4b8")
        );
        assert_eq!(c.monitors[1].workspaces, ["B"]);
        assert!(!has_errors(&c));
    }

    #[test]
    fn assign_fills_uuid_of_name_only_monitor() {
        let mut c = config();
        c.monitors.push(Monitor {
            name: "Q27P2G5".into(),
            uuid: None,
            workspaces: Vec::new(),
            apps: Vec::new(),
        });
        assign_workspace(&mut c, "C", "abcd", "Q27P2G5");
        assert_eq!(c.monitors.len(), 2);
        assert_eq!(c.monitors[1].uuid.as_deref(), Some("abcd"));
        assert_eq!(c.monitors[1].workspaces, ["C"]);
    }

    #[test]
    fn assign_is_idempotent() {
        let mut c = config();
        assign_to_monitor(&mut c, "A", 0);
        assert_eq!(c.monitors[0].workspaces, ["A", "B"]);
    }

    #[test]
    fn unassign_removes_from_every_monitor() {
        let mut c = config();
        unassign_workspace(&mut c, "A");
        assert_eq!(c.monitors[0].workspaces, ["B"]);
        assert!(!has_errors(&c));
    }

    #[test]
    fn pin_app_moves_between_monitors() {
        let mut c = config();
        c.monitors.push(Monitor {
            name: "Q".into(),
            uuid: None,
            workspaces: Vec::new(),
            apps: Vec::new(),
        });
        pin_app(&mut c, 1, "com.apple.Safari");
        pin_app(&mut c, 1, "com.apple.Safari");
        assert_eq!(c.monitors[0].apps, Vec::<String>::new());
        assert_eq!(c.monitors[1].apps, ["com.apple.Safari"]);
        assert!(!has_errors(&c));
        unpin_app(&mut c, 1, "com.apple.Safari");
        assert_eq!(c.monitors[1].apps, Vec::<String>::new());
    }

    #[test]
    fn map_layout_keeps_negative_x_display_on_the_left() {
        let displays = [
            display("main", "LG HDR 4K", 0.0, 2560.0, 1440.0, true),
            display("left", "Q27P2G5", -2560.0, 2560.0, 1440.0, false),
        ];
        let rects = map_layout(&displays, (512.0, 200.0));
        // bounding box 5120×1440 → scale 0.1, 세로 가운데 정렬.
        assert_eq!(
            rects[1],
            MapRect {
                x: 0.0,
                y: 28.0,
                width: 256.0,
                height: 144.0
            }
        );
        assert_eq!(
            rects[0],
            MapRect {
                x: 256.0,
                y: 28.0,
                width: 256.0,
                height: 144.0
            }
        );
    }

    #[test]
    fn map_layout_centers_horizontally_when_height_limits() {
        let displays = [display("a", "A", 0.0, 1000.0, 1000.0, true)];
        let rects = map_layout(&displays, (300.0, 100.0));
        assert_eq!(
            rects,
            [MapRect {
                x: 100.0,
                y: 0.0,
                width: 100.0,
                height: 100.0
            }]
        );
        assert_eq!(map_layout(&[], (300.0, 100.0)), Vec::<MapRect>::new());
    }

    #[test]
    fn match_displays_prefers_uuid_then_name() {
        let displays = [
            display(
                "227ffd85-1406-4c51-b703-fdd117689cc6",
                "LG HDR 4K",
                0.0,
                10.0,
                10.0,
                true,
            ),
            display("new-uuid", "Q27P2G5", -10.0, 10.0, 10.0, false),
        ];
        let mut c = config();
        c.monitors.push(Monitor {
            name: "Q27P2G5".into(),
            uuid: Some("stale".into()),
            workspaces: Vec::new(),
            apps: Vec::new(),
        });
        assert_eq!(match_displays(&c.monitors, &displays), [Some(0), Some(1)]);
    }
}
