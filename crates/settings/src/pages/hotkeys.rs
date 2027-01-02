//! Hotkeys 화면.
//!
//! config 의 모든 hotkey (`[focus]`, `workspace.switcher`, workspace 별 `shortcut`) 와
//! `focus.center_cursor` 를 고친다. 값이 겹치거나 Hammerspoon 이 쓰는 키면 그 자리에서 알린다.

use std::sync::LazyLock;

use changmoon_config::{Config, Focus, Hotkey};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, ParentElement, Styled, Window, div,
    px,
};

use crate::store::Store;
use crate::widgets::hotkey_recorder::HotkeyRecorder;

/// Hammerspoon 설정이 이미 쓰는 hotkey.
static HAMMERSPOON: LazyLock<Vec<Hotkey>> = LazyLock::new(|| {
    [
        "cmd+h",
        "cmd+alt+h",
        "cmd+m",
        "ctrl+alt+cmd+m",
        "ctrl+alt+cmd+n",
        "ctrl+alt+[",
        "ctrl+alt+]",
    ]
    .into_iter()
    .map(|s| s.parse().expect("built-in Hammerspoon hotkey must parse"))
    .collect()
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// 같은 키를 쓰는 다른 항목의 이름.
    Duplicate(String),
    Hammerspoon,
}

/// 항목마다 충돌 목록을 돌려준다 (입력과 같은 길이). 값이 없는 항목은 충돌이 없다.
pub fn find_conflicts(keys: &[(String, Option<Hotkey>)]) -> Vec<Vec<Conflict>> {
    keys.iter()
        .enumerate()
        .map(|(i, (_, key))| {
            let Some(key) = key else {
                return Vec::new();
            };
            let mut out: Vec<Conflict> = keys
                .iter()
                .enumerate()
                .filter(|(j, (_, other))| *j != i && other.as_ref() == Some(key))
                .map(|(_, (label, _))| Conflict::Duplicate(label.clone()))
                .collect();
            if HAMMERSPOON.contains(key) {
                out.push(Conflict::Hammerspoon);
            }
            out
        })
        .collect()
}

type GetFocus = fn(&Focus) -> Hotkey;
type SetFocus = fn(&mut Focus, Hotkey);

/// `[focus]` hotkey. 순서가 [`labelled_hotkeys`] 의 앞부분 순서다.
const FOCUS_KEYS: [(&str, &str, GetFocus, SetFocus); 7] = [
    ("focus.left", "왼쪽 창", |f| f.left, |f, k| f.left = k),
    ("focus.down", "아래쪽 창", |f| f.down, |f, k| f.down = k),
    ("focus.up", "위쪽 창", |f| f.up, |f, k| f.up = k),
    ("focus.right", "오른쪽 창", |f| f.right, |f, k| f.right = k),
    (
        "focus.next_window",
        "다음 창",
        |f| f.next_window,
        |f, k| {
            f.next_window = k;
        },
    ),
    (
        "focus.prev_window",
        "이전 창",
        |f| f.prev_window,
        |f, k| {
            f.prev_window = k;
        },
    ),
    (
        "focus.toggle_floating",
        "floating 전환",
        |f| f.toggle_floating,
        |f, k| f.toggle_floating = k,
    ),
];
const SWITCHER_IX: usize = FOCUS_KEYS.len();
const FIRST_WORKSPACE_IX: usize = SWITCHER_IX + 1;

/// 화면에 보이는 이름과 값. focus 7개, switcher, workspace 순서다.
fn labelled_hotkeys(config: &Config) -> Vec<(String, Option<Hotkey>)> {
    FOCUS_KEYS
        .iter()
        .map(|(_, label, get, _)| ((*label).to_owned(), Some(get(&config.focus))))
        .chain([(
            "workspace switcher".to_owned(),
            Some(config.workspace.switcher),
        )])
        .chain(
            config
                .workspace
                .items
                .iter()
                .map(|w| (format!("workspace {}", w.name), w.shortcut)),
        )
        .collect()
}

fn conflicts_at(config: &Config, ix: usize) -> Vec<Conflict> {
    find_conflicts(&labelled_hotkeys(config))
        .into_iter()
        .nth(ix)
        .unwrap_or_default()
}

fn conflict_text(conflicts: &[Conflict]) -> Option<String> {
    (!conflicts.is_empty()).then(|| {
        conflicts
            .iter()
            .map(|c| match c {
                Conflict::Duplicate(other) => format!("{other} 와 겹침"),
                Conflict::Hammerspoon => "Hammerspoon 이 쓰는 키".to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    })
}

pub struct State {
    store: Entity<Store>,
}

impl State {
    pub fn new(store: Entity<Store>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { store }
    }

    fn config<'a>(this: &Entity<Self>, cx: &'a App) -> &'a Config {
        this.read(cx).store.read(cx).config()
    }

    fn edit(this: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut Config)) {
        let store = this.read(cx).store.clone();
        store.update(cx, |s, cx| s.update(cx, f));
    }
}

/// 입력 칸 + (있으면) 충돌 경고.
fn recorder_row(recorder: HotkeyRecorder, conflicts: &[Conflict], cx: &App) -> AnyElement {
    let warning = conflict_text(conflicts);
    let color = cx.theme().warning;
    h_flex()
        .gap_2()
        .items_center()
        .when_some(warning, |this, msg| {
            this.child(div().text_xs().text_color(color).child(format!("⚠ {msg}")))
        })
        .child(recorder)
        .into_any_element()
}

fn focus_group(state: &Entity<State>) -> SettingGroup {
    let items = FOCUS_KEYS
        .iter()
        .enumerate()
        .map(|(ix, &(path, label, get, set))| {
            let s = state.clone();
            SettingItem::new(
                label,
                SettingField::render(move |_, _, cx| {
                    let config = State::config(&s, cx);
                    let conflicts = conflicts_at(config, ix);
                    let s = s.clone();
                    let recorder = HotkeyRecorder::new(path)
                        .value(Some(get(&config.focus)))
                        .on_change(move |key, cx| {
                            if let Some(key) = key {
                                State::edit(&s, cx, |c| set(&mut c.focus, key));
                            }
                        });
                    recorder_row(recorder, &conflicts, cx)
                }),
            )
            .description(path)
        });

    let s = state.clone();
    let center = SettingItem::new(
        "focus 이동 후 cursor 를 창 가운데로",
        SettingField::switch(
            {
                let s = s.clone();
                move |cx| State::config(&s, cx).focus.center_cursor
            },
            move |v, cx| State::edit(&s, cx, |c| c.focus.center_cursor = v),
        ),
    )
    .description("focus.center_cursor");

    SettingGroup::new().title("Focus").items(items).item(center)
}

fn switcher_group(state: &Entity<State>) -> SettingGroup {
    let s = state.clone();
    SettingGroup::new().title("Workspace switcher").item(
        SettingItem::new(
            "switcher 열기",
            SettingField::render(move |_, _, cx| {
                let config = State::config(&s, cx);
                let conflicts = conflicts_at(config, SWITCHER_IX);
                let s = s.clone();
                let recorder = HotkeyRecorder::new("workspace.switcher")
                    .value(Some(config.workspace.switcher))
                    .on_change(move |key, cx| {
                        if let Some(key) = key {
                            State::edit(&s, cx, |c| c.workspace.switcher = key);
                        }
                    });
                recorder_row(recorder, &conflicts, cx)
            }),
        )
        .description("workspace.switcher"),
    )
}

/// workspace 수가 바뀔 수 있으므로 한 item 안에서 모든 workspace 를 그린다.
fn workspace_group(state: &Entity<State>) -> SettingGroup {
    let s = state.clone();
    SettingGroup::new()
        .title("Workspace 단축키")
        .description("workspace.items[].shortcut — 비워 둘 수 있다 (× 로 지움)")
        .item(SettingItem::render(move |_, _, cx| {
            let config = State::config(&s, cx);
            let conflicts = find_conflicts(&labelled_hotkeys(config));
            let theme = cx.theme();
            if config.workspace.items.is_empty() {
                return div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("workspace 가 없습니다. Workspaces 화면에서 추가하세요.")
                    .into_any_element();
            }
            let muted = theme.muted_foreground;
            let rows: Vec<AnyElement> = config
                .workspace
                .items
                .iter()
                .enumerate()
                .map(|(ix, item)| {
                    let s = s.clone();
                    let recorder =
                        HotkeyRecorder::new(ElementId::named_usize("workspace.shortcut", ix))
                            .value(item.shortcut)
                            .clearable(true)
                            .on_change(move |key, cx| {
                                State::edit(&s, cx, |c| {
                                    if let Some(w) = c.workspace.items.get_mut(ix) {
                                        w.shortcut = key;
                                    }
                                });
                            });
                    let row_conflicts = conflicts
                        .get(FIRST_WORKSPACE_IX + ix)
                        .map_or(&[][..], Vec::as_slice);
                    h_flex()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_baseline()
                                .child(div().text_sm().child(item.name.clone()))
                                .when_some(item.icon.clone(), |this, icon| {
                                    this.child(div().text_xs().text_color(muted).child(icon))
                                }),
                        )
                        .child(recorder_row(recorder, row_conflicts, cx))
                        .into_any_element()
                })
                .collect();
            v_flex()
                .w_full()
                .gap_2()
                .min_h(px(28.))
                .children(rows)
                .into_any_element()
        }))
}

pub fn page(state: &Entity<State>) -> SettingPage {
    SettingPage::new("Hotkeys")
        .description("입력 칸을 누르고 키 조합을 누르세요. Esc 는 취소.")
        .group(focus_group(state))
        .group(switcher_group(state))
        .group(workspace_group(state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use changmoon_config::WorkspaceItem;

    fn key(label: &str, hk: Option<&str>) -> (String, Option<Hotkey>) {
        (label.to_owned(), hk.map(|s| s.parse().unwrap()))
    }

    #[test]
    fn unique_keys_have_no_conflicts() {
        let got = find_conflicts(&[
            key("a", Some("ctrl+shift+h")),
            key("b", Some("ctrl+shift+l")),
            key("c", None),
        ]);
        assert!(got.iter().all(Vec::is_empty), "{got:?}");
    }

    #[test]
    fn duplicates_compare_parsed_values() {
        // 표기만 다르고 같은 키
        let got = find_conflicts(&[
            key("a", Some("shift+ctrl+h")),
            key("b", Some("control+shift+H")),
            key("c", None),
        ]);
        assert_eq!(got[0], [Conflict::Duplicate("b".into())]);
        assert_eq!(got[1], [Conflict::Duplicate("a".into())]);
        assert_eq!(got[2], []);
    }

    #[test]
    fn hammerspoon_keys_in_any_spelling() {
        let got = find_conflicts(&[
            key("a", Some("opt+cmd+h")),
            key("b", Some("cmd+option+ctrl+n")),
            key("c", Some("ctrl+opt+[")),
            key("d", Some("cmd+j")),
        ]);
        assert_eq!(got[0], [Conflict::Hammerspoon]);
        assert_eq!(got[1], [Conflict::Hammerspoon]);
        assert_eq!(got[2], [Conflict::Hammerspoon]);
        assert_eq!(got[3], []);
    }

    #[test]
    fn config_slots_line_up_with_indices() {
        let mut config = Config::default();
        config.workspace.items.push(WorkspaceItem {
            name: "Coding".into(),
            icon: None,
            shortcut: Some(config.focus.left),
            open_apps_on_activation: false,
            apps: Vec::new(),
        });
        config.workspace.switcher = "cmd+m".parse().unwrap();
        assert_eq!(
            conflicts_at(&config, 0),
            [Conflict::Duplicate("workspace Coding".into())]
        );
        assert_eq!(conflicts_at(&config, SWITCHER_IX), [Conflict::Hammerspoon]);
        assert_eq!(
            conflicts_at(&config, FIRST_WORKSPACE_IX),
            [Conflict::Duplicate("왼쪽 창".into())]
        );
    }
}
