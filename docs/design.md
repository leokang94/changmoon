# changmoon 설계 · 타당성 검토

> 상태: M0·M1 완료, M2 진행 중. 이 문서는 구현 세션이 따르는 single source of truth 다. 결정이 바뀌면 이 문서부터 고친다.

## 목표

macOS 에서 지금 쓰는 두 도구를 하나의 Rust 앱으로 대체하고, 설정은 GUI 로 한다.

| 대체 대상 | 현재 역할 | 현재 idle RSS |
| --- | --- | --- |
| [JankyBorders](https://github.com/FelixKratz/JankyBorders) (`borders`) | focused window 테두리 (round, width 10, `#F081CD`, inactive 투명) | ~17 MB |
| [FlashSpace](https://github.com/wojciech-kulik/FlashSpace) | 앱 단위 workspace 그룹핑, hotkey 전환, 방향 focus, switcher | ~15 MB |

장기적으로는 borders·FlashSpace 기능 복제에 그치지 않고 **범용 window·workspace 관리 도구**로 키운다 (layout snap, display 이동 등 Hammerspoon 에 흩어진 기능 흡수 여지).

그 위에 두 가지를 더한다.

- **GUI 로 배치하기**: config 파일로도 관리할 수 있지만, settings 앱에서 앱을 workspace 로, workspace 를 monitor 로 drag 해 설정한다. 메뉴는 Border / Focus effects / Workspaces / Monitors / Hotkeys 로 나눈다.
- **focus effects**: border 외에, focus 가 옮겨 갔을 때 잠깐 재생되는 시각 효과 (물결 링, glow 등). 프리셋으로 제공하고, 원하는 사람은 Metal shader 를 직접 등록한다 (Ghostty `custom-shader` 와 비슷한 개념).

### 비목표 (당분간)

- tiling (AeroSpace·yabai 류 자동 배치)
- macOS native Spaces 조작 (SIP 해제 필요)
- Hammerspoon 대체 전체 (Caps Lock 매핑, 입력 소스 토스트는 Hammerspoon 에 남긴다)

## 결론: 가능하다 — 단, 2-process 구조로

RAM 목표 때문에 "GUI framework 를 품은 상주 앱 하나"는 안 된다. GPUI 를 포함한 프로세스는 창을 안 띄워도 수십 MB 를 먹는다. 그래서:

```mermaid
flowchart LR
  subgraph daemon["changmoond (상주, UI framework 없음)"]
    hk[hotkey<br/>Carbon] --> ws[workspace<br/>hide/activate]
    ax[AX observer<br/>focus·frame] --> border[border·effects<br/>overlay]
    ax --> ws
    menubar[NSStatusItem]
  end
  cfg[(~/.config/changmoon/config.toml)]
  settings["changmoon-settings<br/>(GPUI Kit, 필요할 때만 실행)"]
  cli[changmoon CLI]
  settings -- write --> cfg
  cfg -- FSEvents reload --> daemon
  cli -- unix socket --> daemon
  menubar -- spawn --> settings
```

- **changmoond**: `objc2` + `objc2-app-kit` 만으로 만드는 accessory app (Dock 아이콘 없음, menu bar item 만). idle RSS 목표 **≤ 25 MB**, idle CPU 0.
- **changmoon-settings**: GPUI Kit 설정 앱. menu bar 에서 열 때만 실행하고 닫으면 종료한다. 바이너리 목표 **≤ 20 MB**, 실행 중 RSS ~40 MB 는 허용.
- **config.toml**: 두 프로세스의 유일한 contract. settings 는 파일만 쓰고, daemon 은 파일 변경을 감지해 diff 를 적용한다. dotfiles 로 관리할 수 있고 GUI 없이도 손으로 고칠 수 있다.
- **unix socket** (`$TMPDIR/changmoon.sock`): CLI·settings 에서 상태 조회, workspace 전환, border 실시간 preview 처럼 파일 왕복이 어색한 명령에만 쓴다. 형식은 아래 "IPC" 절.

> RAM 절감 폭은 크지 않다 (32 MB → ~20 MB). 실익은 **설정 통합 + 원하는 동작을 직접 만들 수 있다는 점**이다.

## 기능별 타당성

| 기능 | 구현 수단 | API 성격 | 위험도 |
| --- | --- | --- | --- |
| workspace 전환 (앱 hide/activate) | `NSRunningApplication.hide()/activateWithOptions`, `NSWorkspace` 앱 launch/terminate 알림 | public | 낮음 |
| 전역 hotkey | Carbon `RegisterEventHotKey` (Input Monitoring 권한 불필요) | public (deprecated 지만 현역) | 낮음 |
| 방향 focus (h/j/k/l), workspace 내 next/prev window | `AXUIElement` 로 window 목록·frame 조회 후 `AXRaise` + activate | public | 낮음 |
| 앱 floating toggle, 앱→workspace 할당 | 상태 관리 + config | — | 낮음 |
| cursor centering | `CGWarpMouseCursorPosition` | public | 낮음 |
| focused window 테두리 | SkyLight(`SLS*`) private API 로 target window 기준 z-order 에 overlay window 배치, `SLSRequestNotificationsForWindows` 로 move/resize 추적 | **private** | **중간** — macOS 업데이트 때 깨질 수 있다. 다만 macOS 27.0.1 에서 JankyBorders 가 동작 중이므로 현재는 살아 있다 |
| workspace switcher (screenshot 포함) | `ScreenCaptureKit` | public, Screen Recording 권한 | 중간 |
| 4-finger swipe 로 workspace 전환 | `MultitouchSupport.framework` | **private** | 중간 |
| PiP 지원 | 앱별 예외 규칙 | — | 낮음 |
| monitor 별 활성 workspace, workspace→monitor 할당 | `NSScreen` + `CGDisplayCreateUUIDFromDisplayID` 로 display 식별, 활성 workspace 를 display 마다 둠 | public | 낮음 |
| 앱→monitor 배치 | AX 로 창 위치 변경 (`kAXPositionAttribute`) | public, Accessibility | 낮음 |
| focus effect 프리셋 (ripple ring, glow, flash, dim-others) | target 위에 잠깐 띄우는 투명 overlay 창 + Core Animation. 렌더링은 WindowServer 가 해서 우리 프로세스 CPU·메모리는 거의 들지 않는다 | public (+ z-order 에 SkyLight) | 낮음 |
| 사용자 Metal shader 효과 | 같은 overlay 에 `CAMetalLayer`. 효과가 켜졌을 때만 Metal 을 lazy 로 띄운다 | public | 중간 — 사용자 shader 오류·GPU 비용 |
| 앱 화면 자체를 변형하는 효과 (보류) | `ScreenCaptureKit` 으로 창을 캡처해 shader 입력으로 쓰고 애니메이션 동안 창을 덮음 | public, Screen Recording 권한 | 높음 — 캡처 지연이 효과 시작을 늦출 수 있다 |

### focus effect 가 다른 앱의 화면을 직접 바꿀 수 없는 이유

Ghostty 의 shader 는 Ghostty 자신이 그리는 화면에 적용된다. changmoon 은 다른 앱의 화면을 소유하지 않으므로 할 수 있는 일은 (1) target 위·아래에 우리 overlay 를 그리는 것, (2) 창을 캡처한 이미지를 변형해 잠깐 덮어씌우는 것 두 가지뿐이다. (2) 는 권한과 지연 부담이 커서 프리셋·사용자 shader 는 (1) 로 만든다.

### border 를 public API 로만 하면 안 되는 이유

`NSWindow` overlay + `AXObserver` 의 `kAXMovedNotification` 조합은 drag 중 갱신이 늦어 테두리가 끌려온다. 또 overlay 를 target window **바로 위** z-order 에 끼울 public API 가 없어서 다른 window 를 가리거나 반대로 가려진다. JankyBorders 가 SkyLight 를 쓰는 이유가 이것이다.

## 참고 구현과 license

이 repo 는 **MIT** 다. 따라서:

- **JankyBorders, FlashSpace (GPL-3.0)**: 동작 이해용으로만 읽는다. 코드·구조를 옮겨 오지 않고 독립 구현한다.
- **[glide-wm/glide](https://github.com/glide-wm/glide) (Apache-2.0)**, **[acsandmann/rift](https://github.com/acsandmann/rift) (Apache-2.0, glide fork)**: Rust 로 된 AX·SkyLight binding 의 1순위 참고. 일부를 가져오면 해당 파일에 출처·license 를 표기하고 `NOTICE` 를 둔다.

## 권한과 code signing

- 필요 권한: **Accessibility** (같은 앱의 여러 창 중 특정 창으로 focus 를 옮길 때 필수), **Screen Recording** (switcher screenshot 을 쓸 때만).
  - 앱 단위 전환(hide/activate)과 앱 front 이동은 권한 없이 된다. 특정 창은 `AXRaise` 로만 고를 수 있다 — macOS 27 은 yabai 식 make-key-window 이벤트 레코드(`SLPSPostEventRecordTo`)를 `kCGErrorIllegalArgument`(1002) 로 거부한다.
- TCC 권한은 code signature 에 묶인다. ad-hoc 서명 바이너리는 빌드마다 서명이 바뀌어 권한이 풀린다 → 개발 초기에 **self-signed 인증서 `changmoon-dev`** 를 keychain 에 만들고 모든 빌드를 그걸로 `codesign` 한다.
- `.app` bundle 로 패키징한다. bundle id: `io.github.leokang94.changmoon`, settings 는 `io.github.leokang94.changmoon.settings`.
- 로그인 시 실행: `SMAppService.mainApp` (macOS 13+).

## config schema (초안)

현재 설정을 그대로 옮길 수 있어야 한다. 원본: `docs/bordersrc.snapshot`, `docs/flashspace-settings.snapshot.json`, workspace 정의는 로컬 `~/.config/flashspace/profiles.json` (개인 정보라 repo 에 넣지 않는다).

```toml
[border]
enabled = true
style = "round"          # round | square
width = 10.0
active_color = "#F081CD"
inactive_color = "#00000000"

[focus]
left = "ctrl+shift+h"
down = "ctrl+shift+j"
up = "ctrl+shift+k"
right = "ctrl+shift+l"
next_window = "ctrl+shift+]"
prev_window = "ctrl+shift+["
center_cursor = true
toggle_floating = "ctrl+opt+shift+f"

[workspace]
activate_on_focus_change = true
center_cursor_on_switch = true
keep_unassigned_apps = true
switcher = "opt+tab"
floating_apps = []        # bundle id. 전환해도 숨기지 않고 focus 후보에 항상 포함

[[workspace.items]]
name = "Coding"
icon = "apple.terminal"   # SF Symbol
shortcut = "ctrl+shift+c"
apps = ["com.mitchellh.ghostty"]

# monitor 설정. workspace.items[].display 는 없어졌고 여기서 설정한다.
# uuid 로 우선 매칭하고, 없으면 name 으로 fallback. 연결 안 된 monitor 의 workspace 는 main display 로 간다.
# workspace 로 전환하면 그 workspace 앱의 창을 workspace 의 monitor 로 옮긴다
# (같은 앱이 다른 monitor 의 활성 workspace 에도 있으면 옮기지 않는다).
# floating 앱과 최소화·전체 화면 창은 옮기지 않는다.
[[monitors]]
name = "Built-in Retina Display"   # NSScreen.localizedName. 표시용이자 uuid 불일치 시 fallback
uuid = "37D8832A-2D66-02CA-B9F7-8F30A301B230"   # CGDisplayCreateUUIDFromDisplayID 문자열
workspaces = ["Coding"]
apps = []                           # 이 monitor 에 고정할 앱 bundle id. workspace 할당보다 우선하고,
                                    # 시작·config reload·monitor 연결 변경·앱 실행 때 창을 이 monitor 로 옮긴다

# (M6 예정)
[focus_effect]
preset = "ripple"        # none | ripple | glow | flash | dim-others
duration_ms = 350
color = "#F081CD"
# shader = "~/.config/changmoon/shaders/mine.metal"   # 지정하면 preset 대신 사용
```

## hotkey 충돌 점검

Hammerspoon 이 이미 잡고 있는 키 (`~/.hammerspoon/init.lua`): `cmd+h`, `cmd+alt+h`, `cmd+m`, `ctrl+alt+cmd+m`, `ctrl+alt+cmd+n`, `ctrl+alt+[`, `ctrl+alt+]`. 현재 FlashSpace 키와 겹치지 않는다. settings GUI 의 hotkey 입력은 이 목록과 충돌을 경고해야 한다.

Carbon `RegisterEventHotKey` 는 다른 프로세스가 같은 키를 잡고 있어도 성공을 돌려준다 (macOS 27 실측). 그래서 FlashSpace 와 동시에 띄우면 충돌이 log 에 드러나지 않는다 — cutover 때 FlashSpace 를 먼저 끄고 menu 의 `Reload Config` 로 다시 등록한다.

## IPC

`$TMPDIR/changmoon.sock` (mode 0600). client 가 UTF-8 한 줄을 보내면 daemon 이 응답하고 연결을 닫는다. 응답 첫 줄은 `ok` 또는 `error`, 그 뒤는 payload 다.

| 요청 | CLI |
| --- | --- |
| `ping` | `changmoon ping` |
| `status` | `changmoon status` |
| `workspace activate <name>` | `changmoon workspace activate <name>` |
| `focus left\|down\|up\|right\|next\|prev` | `changmoon focus <dir>` |
| `floating toggle` | `changmoon floating toggle` |

CLI exit code: 0 성공, 1 daemon 이 `error` 응답, 2 daemon 에 연결 못 함.

## 작업 방식

- 모든 작업은 GitHub issue 를 먼저 만들고, `feat/<issue 번호>-<요약>` 같은 브랜치에서 진행해 PR 로 머지한다. 커밋·PR 본문에 `Refs #N` / `Closes #N` 을 남긴다.
- `main` 은 repo ruleset(`protect-main`)으로 직접 push·force push·삭제를 막고 PR 머지만 허용한다. bypass actor 는 없다.
- PR 은 CI(`check`: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo test --workspace`)를 통과해야 한다.
- lint 기준은 workspace `Cargo.toml` 의 `[workspace.lints]`(clippy `all` + `pedantic`), formatting 은 `rustfmt.toml` 이다.

## 마일스톤

| 단계 | 범위 | 완료 기준 |
| --- | --- | --- |
| M0 | Cargo workspace (`crates/config`, `crates/daemon`, `crates/settings`, `crates/cli`), config schema + 검증, `.app` 번들링·self-signed 서명 스크립트, menu bar item | `changmoond` 가 menu bar 에 뜨고 config 변경을 log 로 인지한다 |
| M1 | border parity | `borders` 를 끄고 changmoond 로 같은 모양·추종 품질 (drag 중 끌림 없음) |
| M2 | workspace parity: hotkey, 앱 할당, hide/activate, 방향 focus, next/prev, floating, cursor centering | FlashSpace 를 끄고 하루 업무 가능 |
| M3 ([#8](https://github.com/leokang94/changmoon/issues/8)) | border 를 Core Animation layer 기반 overlay 로 재작성 + focus effect 가 쓸 overlay 구조 | 큰 창(2500×1400 pt)이 focus 된 상태에서 idle footprint ≤ 25 MB, 모양·추종은 M1 과 같다 |
| M4 ([#11](https://github.com/leokang94/changmoon/issues/11)) | multi-monitor: display 별 활성 workspace, `[[monitors]]` (workspace 할당 먼저, 앱 등록은 그다음), display UUID 매칭, `workspace.items[].display` 이전 | monitor 2대에서 각자 다른 workspace 가 활성이고, workspace hotkey 는 그 workspace 의 monitor 만 바꾼다 |
| M5 ([#12](https://github.com/leokang94/changmoon/issues/12)) | settings GUI (GPUI Kit): Border / Workspaces / Monitors / Hotkeys 개별 메뉴 (Focus effects 메뉴는 M6 에서 효과와 함께 추가), 앱→workspace·workspace→monitor drag & drop, preview, hotkey recorder + 충돌 경고 | 손으로 config.toml 을 고칠 일이 없다 |
| M6 ([#13](https://github.com/leokang94/changmoon/issues/13)) | focus effects: overlay 프리셋 → 사용자 Metal shader, settings 에 Focus effects 메뉴. 창 내용 변형 효과는 보류 | 프리셋 선택만으로 focus 이동을 놓치지 않는다, idle footprint 영향 없음 |
| M7 ([#14](https://github.com/leokang94/changmoon/issues/14)) | switcher (screenshot), 4-finger swipe, PiP, login item | FlashSpace 기능 중 쓰던 것 전부 |
| cutover | dotfiles 에서 `borders`·FlashSpace 제거 (Brewfile, `bootstrap/steps/12-services.sh`, `.config/*`), changmoon 설치 경로 추가 | — |

## 측정 방법

- idle RSS: `ps -o rss= -p $(pgrep changmoond)` 와 `footprint changmoond`
- 바이너리 크기: `release` profile 에 `lto = "fat"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`
- border 추종 품질: window drag 화면 녹화로 JankyBorders 와 나란히 비교
