//! Workspaces 화면.
//!
//! `[workspace]` 에서 hotkey(`switcher`, `shortcut`)를 뺀 모든 field 를 고친다.
//! hotkey 는 Hotkeys 화면에서 고친다.
//!
//! - 동작 toggle 세 개.
//! - workspace card: 이름, icon(SF Symbol 이름), 전환 시 앱 실행, 순서, 삭제, 추가.
//! - 왼쪽 앱 목록에서 card 로 끌어 놓으면 추가, card 사이로 끌면 이동, 목록으로 되돌리거나 ×
//!   를 누르면 제거. Floating 영역에 놓으면 `floating_apps` 로 옮긴다.
//! - 이름을 바꾸거나 workspace 를 지우면 `monitors[].workspaces` 도 따라 고친다.

use std::sync::Arc;

use changmoon_config::{Config, WorkspaceItem};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, Image, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, img, px,
};

use crate::env::apps::{AppInfo, app_info, installed_apps};
use crate::store::Store;

// ── config 편집 (순수 함수) ──────────────────────────────────────────────────

/// 앱이 놓일 수 있는 자리.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// 어디에도 속하지 않음 (앱 목록).
    Library,
    Workspace(usize),
    Floating,
}

/// `bundle_id` 를 `from` 에서 빼고 `to` 에 넣는다 (이미 있으면 넣지 않는다).
/// `to` 가 [`Place::Library`] 면 빼기만 한다.
pub fn move_app(config: &mut Config, bundle_id: &str, from: Place, to: Place) {
    if from == to {
        return;
    }
    if let Some(list) = apps_at(config, from) {
        list.retain(|a| a != bundle_id);
    }
    if let Some(list) = apps_at(config, to)
        && !list.iter().any(|a| a == bundle_id)
    {
        list.push(bundle_id.to_owned());
    }
}

fn apps_at(config: &mut Config, place: Place) -> Option<&mut Vec<String>> {
    match place {
        Place::Library => None,
        Place::Workspace(ix) => config.workspace.items.get_mut(ix).map(|w| &mut w.apps),
        Place::Floating => Some(&mut config.workspace.floating_apps),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameError {
    Empty,
    Duplicate,
}

impl RenameError {
    fn message(self) -> &'static str {
        match self {
            Self::Empty => "이름을 입력하세요",
            Self::Duplicate => "같은 이름의 workspace 가 이미 있습니다",
        }
    }
}

/// `ix` 번째 workspace 이름을 (앞뒤 공백을 뺀) `name` 으로 바꾸고 monitor 할당도 따라 바꾼다.
/// 비었거나 다른 workspace 와 겹치면 아무것도 바꾸지 않는다.
pub fn rename_workspace(config: &mut Config, ix: usize, name: &str) -> Result<(), RenameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(RenameError::Empty);
    }
    let items = &config.workspace.items;
    if items
        .iter()
        .enumerate()
        .any(|(i, w)| i != ix && w.name == name)
    {
        return Err(RenameError::Duplicate);
    }
    let Some(item) = config.workspace.items.get_mut(ix) else {
        return Ok(());
    };
    let old = std::mem::replace(&mut item.name, name.to_owned());
    for ws in config.monitors.iter_mut().flat_map(|m| &mut m.workspaces) {
        if *ws == old {
            name.clone_into(ws);
        }
    }
    Ok(())
}

/// `ix` 번째 workspace 를 지우고 monitor 할당에서도 뺀다.
pub fn delete_workspace(config: &mut Config, ix: usize) {
    if ix >= config.workspace.items.len() {
        return;
    }
    let removed = config.workspace.items.remove(ix);
    for m in &mut config.monitors {
        m.workspaces.retain(|w| *w != removed.name);
    }
}

/// 아직 쓰지 않은 `Workspace N` 이름.
pub fn unique_workspace_name(config: &Config) -> String {
    // workspace 가 n 개면 1..=n+1 중 하나는 비어 있다.
    (1..=config.workspace.items.len() + 1)
        .map(|n| format!("Workspace {n}"))
        .find(|name| config.workspace.items.iter().all(|w| w.name != *name))
        .expect("finite workspaces leave a free name")
}

/// 앱이 지금 놓인 자리 이름 (앱 목록에 표시).
fn assigned_to(config: &Config, bundle_id: &str) -> Option<String> {
    if config
        .workspace
        .floating_apps
        .iter()
        .any(|a| a == bundle_id)
    {
        return Some("floating".to_owned());
    }
    let names: Vec<&str> = config
        .workspace
        .items
        .iter()
        .filter(|w| w.apps.iter().any(|a| a == bundle_id))
        .map(|w| w.name.as_str())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

// ── drag ──────────────────────────────────────────────────────────────────────

/// 끌고 있는 앱. 그대로 drag 중 커서 옆에 그린다.
#[derive(Clone)]
struct DragApp {
    bundle_id: String,
    name: SharedString,
    icon: Option<Arc<Image>>,
    from: Place,
}

impl DragApp {
    fn new(app: &AppInfo, from: Place) -> Self {
        Self {
            bundle_id: app.bundle_id.clone(),
            name: app.name.clone().into(),
            icon: app.icon.clone(),
            from,
        }
    }
}

impl Render for DragApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.drag_border)
            .bg(theme.popover)
            .text_sm()
            .text_color(theme.popover_foreground)
            .child(app_icon(self.icon.as_ref()))
            .child(self.name.clone())
    }
}

fn app_icon(icon: Option<&Arc<Image>>) -> AnyElement {
    match icon {
        Some(icon) => img(icon.clone())
            .size(px(18.))
            .flex_none()
            .into_any_element(),
        None => div().size(px(18.)).flex_none().into_any_element(),
    }
}

// ── UI 상태 ───────────────────────────────────────────────────────────────────

/// card 하나의 입력 칸. card `i` 는 항상 `workspace.items[i]` 와 짝이다.
struct Card {
    name: Entity<InputState>,
    icon: Entity<InputState>,
    /// 마지막으로 입력 칸에 맞춘 config 값. 이 값과 config 가 다르면 바깥에서 바뀐 것이다.
    synced_name: String,
    synced_icon: Option<String>,
    /// 이름 입력이 거절된 이유.
    error: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

pub struct State {
    store: Entity<Store>,
    search: Entity<InputState>,
    cards: Vec<Card>,
    _subscriptions: Vec<Subscription>,
}

impl State {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("앱 검색"));
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.sync_cards(window, cx);
                cx.notify();
            }),
        ];
        let mut this = Self {
            store,
            search,
            cards: Vec::new(),
            _subscriptions: subscriptions,
        };
        this.sync_cards(window, cx);
        this
    }

    fn config<'a>(this: &Entity<Self>, cx: &'a App) -> &'a Config {
        this.read(cx).store.read(cx).config()
    }

    fn edit(this: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut Config)) {
        let store = this.read(cx).store.clone();
        store.update(cx, |s, cx| s.update(cx, f));
    }

    /// card 수를 workspace 수에 맞추고, 바깥에서 바뀐 값을 입력 칸에 반영한다.
    fn sync_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.store.read(cx).config().workspace.items.clone();
        self.cards.truncate(items.len());
        for (ix, item) in items.iter().enumerate().skip(self.cards.len()) {
            let card = Self::new_card(ix, item, window, cx);
            self.cards.push(card);
        }
        for (card, item) in self.cards.iter_mut().zip(&items) {
            if card.synced_name != item.name {
                if card.name.read(cx).value().trim() != item.name {
                    card.name
                        .update(cx, |i, cx| i.set_value(item.name.clone(), window, cx));
                }
                card.synced_name.clone_from(&item.name);
                card.error = None;
            }
            if card.synced_icon != item.icon {
                let icon = item.icon.clone().unwrap_or_default();
                if card.icon.read(cx).value().trim() != icon {
                    card.icon.update(cx, |i, cx| i.set_value(icon, window, cx));
                }
                card.synced_icon.clone_from(&item.icon);
            }
        }
    }

    fn new_card(
        ix: usize,
        item: &WorkspaceItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Card {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("이름")
                .default_value(item.name.clone())
        });
        let icon = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("SF Symbol (예: apple.terminal)")
                .default_value(item.icon.clone().unwrap_or_default())
        });
        let name_sub = cx.subscribe(&name, move |this, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value();
            let mut result = Ok(());
            this.store.update(cx, |s, cx| {
                s.update(cx, |c| result = rename_workspace(c, ix, &text));
            });
            if let Some(card) = this.cards.get_mut(ix) {
                card.error = result.err().map(RenameError::message);
            }
            cx.notify();
        });
        let icon_sub = cx.subscribe(&icon, move |this, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value();
            let text = text.trim();
            let icon = (!text.is_empty()).then(|| text.to_owned());
            this.store.update(cx, |s, cx| {
                s.update(cx, |c| {
                    if let Some(w) = c.workspace.items.get_mut(ix) {
                        w.icon = icon;
                    }
                });
            });
        });
        Card {
            name,
            icon,
            synced_name: item.name.clone(),
            synced_icon: item.icon.clone(),
            error: None,
            _subscriptions: [name_sub, icon_sub],
        }
    }
}

// ── 그리기 ────────────────────────────────────────────────────────────────────

/// workspace 나 floating 영역에 놓인 앱 하나. 끌어서 옮기고 × 로 뺀다.
fn app_chip(state: &Entity<State>, bundle_id: &str, from: Place, cx: &App) -> AnyElement {
    let app = app_info(bundle_id);
    let theme = cx.theme();
    let id_base = match from {
        Place::Workspace(ix) => format!("chip-{ix}-{bundle_id}"),
        Place::Floating | Place::Library => format!("chip-floating-{bundle_id}"),
    };
    let remove = {
        let state = state.clone();
        let bundle_id = bundle_id.to_owned();
        move |_: &_, _: &mut Window, cx: &mut App| {
            State::edit(&state, cx, |c| {
                move_app(c, &bundle_id, from, Place::Library);
            });
        }
    };
    h_flex()
        .id(SharedString::from(id_base.clone()))
        .gap_1()
        .pl_1()
        .pr_0p5()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .text_sm()
        .cursor_grab()
        .child(app_icon(app.icon.as_ref()))
        .child(app.name.clone())
        .child(
            Button::new(SharedString::from(format!("{id_base}-remove")))
                .label("×")
                .ghost()
                .xsmall()
                .tooltip("빼기")
                .on_click(remove),
        )
        .on_drag(DragApp::new(&app, from), |drag, _, _, cx| {
            cx.new(|_| drag.clone())
        })
        .into_any_element()
}

/// 앱이 놓일 자리 (card 의 앱 칸, floating 영역). 끌어 온 앱을 `to` 로 옮긴다.
fn drop_zone(
    state: &Entity<State>,
    id: impl Into<ElementId>,
    to: Place,
    apps: &[String],
    empty_hint: &'static str,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let chips: Vec<AnyElement> = apps.iter().map(|a| app_chip(state, a, to, cx)).collect();
    let state = state.clone();
    h_flex()
        .id(id.into())
        .flex_wrap()
        .gap_1()
        .p_1p5()
        .min_h(px(40.))
        .rounded_md()
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .drag_over::<DragApp>(|style, _, _, cx| {
            style
                .border_color(cx.theme().drag_border)
                .bg(cx.theme().drop_target)
        })
        .on_drop(move |drag: &DragApp, _, cx| {
            State::edit(&state, cx, |c| move_app(c, &drag.bundle_id, drag.from, to));
        })
        .when(chips.is_empty(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(empty_hint),
            )
        })
        .children(chips)
        .into_any_element()
}

fn card(
    this: &State,
    state: &Entity<State>,
    ix: usize,
    item: &WorkspaceItem,
    count: usize,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let card = &this.cards[ix];
    let edit_button =
        |id: &str, label: &'static str, tooltip: &'static str, f: fn(&mut Config, usize)| {
            let state = state.clone();
            Button::new(ElementId::named_usize(
                SharedString::from(id.to_owned()),
                ix,
            ))
            .label(label)
            .ghost()
            .small()
            .tooltip(tooltip)
            .on_click(move |_, _, cx| State::edit(&state, cx, |c| f(c, ix)))
        };
    let open_state = state.clone();

    v_flex()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                // 이름이 가장 길 수 있으니 남는 폭을 이름에 준다 ("Messages & Calendar" 등).
                .child(Input::new(&card.name).small().flex_1().min_w(px(160.)))
                .child(Input::new(&card.icon).small().w(px(130.)).flex_shrink_0())
                .child(
                    Switch::new(ElementId::named_usize("ws-open", ix))
                        .label("전환 시 앱 실행")
                        .small()
                        .checked(item.open_apps_on_activation)
                        .on_click(move |on, _, cx| {
                            let on = *on;
                            State::edit(&open_state, cx, |c| {
                                if let Some(w) = c.workspace.items.get_mut(ix) {
                                    w.open_apps_on_activation = on;
                                }
                            });
                        }),
                )
                .child(
                    edit_button("ws-up", "↑", "위로", |c, ix| {
                        c.workspace.items.swap(ix - 1, ix);
                    })
                    .disabled(ix == 0),
                )
                .child(
                    edit_button("ws-down", "↓", "아래로", |c, ix| {
                        c.workspace.items.swap(ix, ix + 1);
                    })
                    .disabled(ix + 1 >= count),
                )
                .child(
                    edit_button(
                        "ws-delete",
                        "삭제",
                        "workspace 삭제 (monitor 할당에서도 빠짐)",
                        delete_workspace,
                    )
                    .danger(),
                ),
        )
        .when_some(card.error, |this, e| {
            this.child(div().text_xs().text_color(theme.danger).child(e))
        })
        .child(drop_zone(
            state,
            ElementId::named_usize("ws-apps", ix),
            Place::Workspace(ix),
            &item.apps,
            "앱을 여기로 끌어 놓으세요",
            cx,
        ))
        .into_any_element()
}

/// 검색되는 앱 목록. 여기로 끌어 놓으면 원래 자리에서 빠진다.
fn library(this: &State, state: &Entity<State>, config: &Config, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let query = this.search.read(cx).value().trim().to_lowercase();
    let rows: Vec<AnyElement> = installed_apps()
        .iter()
        .filter(|a| {
            query.is_empty()
                || a.name.to_lowercase().contains(&query)
                || a.bundle_id.to_lowercase().contains(&query)
        })
        .map(|app| {
            let place = assigned_to(config, &app.bundle_id);
            h_flex()
                .id(SharedString::from(format!("lib-{}", app.bundle_id)))
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .text_sm()
                .cursor_grab()
                .hover(|s| s.bg(theme.list_hover))
                .child(app_icon(app.icon.as_ref()))
                .child(div().flex_1().truncate().child(app.name.clone()))
                .when_some(place, |this, p| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .max_w(px(80.))
                            .child(p),
                    )
                })
                .on_drag(DragApp::new(app, Place::Library), |drag, _, _, cx| {
                    cx.new(|_| drag.clone())
                })
                .into_any_element()
        })
        .collect();
    let state = state.clone();

    v_flex()
        .w(px(250.))
        .flex_none()
        .gap_2()
        .child(Input::new(&this.search).small())
        .child(
            v_flex()
                .id("ws-library")
                .h(px(460.))
                .overflow_y_scroll()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .drag_over::<DragApp>(|style, _, _, cx| style.bg(cx.theme().drop_target))
                .on_drop(move |drag: &DragApp, _, cx| {
                    State::edit(&state, cx, |c| {
                        move_app(c, &drag.bundle_id, drag.from, Place::Library);
                    });
                })
                .children(rows),
        )
        .into_any_element()
}

impl Render for State {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = cx.entity();
        let config = self.store.read(cx).config().clone();
        let items = &config.workspace.items;
        let cards: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix < self.cards.len())
            .map(|(ix, item)| card(self, &state, ix, item, items.len(), cx))
            .collect();
        let add_state = state.clone();

        h_flex()
            .w_full()
            .gap_4()
            .items_start()
            .child(library(self, &state, &config, cx))
            .child(
                v_flex().flex_1().min_w_0().gap_3().children(cards).child(
                    Button::new("ws-add")
                        .label("+ workspace 추가")
                        .on_click(move |_, _, cx| {
                            State::edit(&add_state, cx, |c| {
                                let name = unique_workspace_name(c);
                                c.workspace.items.push(WorkspaceItem {
                                    name,
                                    icon: None,
                                    shortcut: None,
                                    open_apps_on_activation: false,
                                    apps: Vec::new(),
                                });
                            });
                        }),
                ),
            )
    }
}

// ── page ──────────────────────────────────────────────────────────────────────

fn toggle(
    state: &Entity<State>,
    title: &str,
    path: &str,
    get: fn(&Config) -> bool,
    set: fn(&mut Config, bool),
) -> SettingItem {
    let s = state.clone();
    let s2 = state.clone();
    SettingItem::new(
        title.to_owned(),
        SettingField::switch(
            move |cx| get(State::config(&s, cx)),
            move |v, cx| State::edit(&s2, cx, |c| set(c, v)),
        ),
    )
    .description(path.to_owned())
}

pub fn page(state: &Entity<State>) -> SettingPage {
    let editor = state.clone();
    let floating = state.clone();
    SettingPage::new("Workspaces")
        .group(
            SettingGroup::new()
                .title("동작")
                .item(toggle(
                    state,
                    "다른 workspace 의 앱이 focus 되면 그 workspace 로 전환",
                    "workspace.activate_on_focus_change",
                    |c| c.workspace.activate_on_focus_change,
                    |c, v| c.workspace.activate_on_focus_change = v,
                ))
                .item(toggle(
                    state,
                    "전환할 때 cursor 를 화면 가운데로",
                    "workspace.center_cursor_on_switch",
                    |c| c.workspace.center_cursor_on_switch,
                    |c, v| c.workspace.center_cursor_on_switch = v,
                ))
                .item(toggle(
                    state,
                    "어느 workspace 에도 없는 앱은 숨기지 않기",
                    "workspace.keep_unassigned_apps",
                    |c| c.workspace.keep_unassigned_apps,
                    |c, v| c.workspace.keep_unassigned_apps = v,
                )),
        )
        .group(
            SettingGroup::new()
                .title("Workspace")
                .description("앱을 왼쪽 목록에서 card 로 끌어 놓으세요. card 사이로 끌면 옮겨지고, 목록으로 되돌리면 빠집니다.")
                .item(SettingItem::render(move |_, _, _| editor.clone())),
        )
        .group(
            SettingGroup::new()
                .title("Floating")
                .description("workspace 를 바꿔도 숨기지 않고 focus 이동에 항상 포함하는 앱 (workspace.floating_apps)")
                .item(SettingItem::render(move |_, _, cx| {
                    let apps = State::config(&floating, cx).workspace.floating_apps.clone();
                    drop_zone(
                        &floating,
                        "floating-apps",
                        Place::Floating,
                        &apps,
                        "앱을 여기로 끌어 놓으면 floating 이 됩니다",
                        cx,
                    )
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use changmoon_config::{Monitor, Severity};

    fn item(name: &str, apps: &[&str]) -> WorkspaceItem {
        WorkspaceItem {
            name: name.into(),
            icon: None,
            shortcut: None,
            open_apps_on_activation: false,
            apps: apps.iter().map(|&a| a.to_owned()).collect(),
        }
    }

    fn monitor(name: &str, workspaces: &[&str]) -> Monitor {
        Monitor {
            name: name.into(),
            uuid: None,
            workspaces: workspaces.iter().map(|&w| w.to_owned()).collect(),
            apps: Vec::new(),
        }
    }

    fn config() -> Config {
        let mut c = Config::default();
        c.workspace.items = vec![
            item("Coding", &["ghostty", "zed"]),
            item("Web", &["safari"]),
            item("Chat", &[]),
        ];
        c.workspace.floating_apps = vec!["finder".into()];
        c.monitors = vec![
            monitor("Main", &["Coding", "Web"]),
            monitor("Side", &["Chat"]),
        ];
        c
    }

    fn assert_no_errors(c: &Config) {
        let errors: Vec<_> = c
            .validate()
            .into_iter()
            .filter(|i| i.severity == Severity::Error)
            .collect();
        assert_eq!(errors, []);
    }

    fn apps(c: &Config, ix: usize) -> Vec<&str> {
        c.workspace.items[ix]
            .apps
            .iter()
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn moving_between_workspaces_removes_from_source() {
        let mut c = config();
        move_app(&mut c, "zed", Place::Workspace(0), Place::Workspace(2));
        assert_eq!(apps(&c, 0), ["ghostty"]);
        assert_eq!(apps(&c, 2), ["zed"]);
        assert_no_errors(&c);
    }

    #[test]
    fn library_drop_adds_once_and_drop_back_removes() {
        let mut c = config();
        move_app(&mut c, "safari", Place::Library, Place::Workspace(1));
        assert_eq!(apps(&c, 1), ["safari"]);
        move_app(&mut c, "safari", Place::Workspace(1), Place::Library);
        assert_eq!(apps(&c, 1), Vec::<&str>::new());
    }

    #[test]
    fn floating_moves_both_ways() {
        let mut c = config();
        move_app(&mut c, "ghostty", Place::Workspace(0), Place::Floating);
        assert_eq!(apps(&c, 0), ["zed"]);
        assert_eq!(c.workspace.floating_apps, ["finder", "ghostty"]);
        move_app(&mut c, "finder", Place::Floating, Place::Workspace(1));
        assert_eq!(c.workspace.floating_apps, ["ghostty"]);
        assert_eq!(apps(&c, 1), ["safari", "finder"]);
    }

    #[test]
    fn same_place_is_a_no_op() {
        let mut c = config();
        move_app(&mut c, "zed", Place::Workspace(0), Place::Workspace(0));
        assert_eq!(apps(&c, 0), ["ghostty", "zed"]);
    }

    #[test]
    fn rename_cascades_into_monitors() {
        let mut c = config();
        assert_eq!(rename_workspace(&mut c, 0, "  Dev "), Ok(()));
        assert_eq!(c.workspace.items[0].name, "Dev");
        assert_eq!(c.monitors[0].workspaces, ["Dev", "Web"]);
        assert_eq!(c.monitors[1].workspaces, ["Chat"]);
        assert_no_errors(&c);
    }

    #[test]
    fn rename_rejects_empty_and_duplicate_without_changes() {
        let mut c = config();
        let before = c.clone();
        assert_eq!(rename_workspace(&mut c, 0, "  "), Err(RenameError::Empty));
        assert_eq!(
            rename_workspace(&mut c, 0, "Web"),
            Err(RenameError::Duplicate)
        );
        assert_eq!(c, before);
    }

    #[test]
    fn delete_cascades_into_monitors() {
        let mut c = config();
        delete_workspace(&mut c, 1);
        assert_eq!(
            c.workspace
                .items
                .iter()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>(),
            ["Coding", "Chat"]
        );
        assert_eq!(c.monitors[0].workspaces, ["Coding"]);
        assert_no_errors(&c);
    }

    #[test]
    fn new_workspace_name_is_unique() {
        let mut c = config();
        c.workspace.items.push(item("Workspace 1", &["x"]));
        assert_eq!(unique_workspace_name(&c), "Workspace 2");
    }
}
