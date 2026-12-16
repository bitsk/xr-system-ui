// SPDX-License-Identifier: GPL-3.0-or-later
use crate::notifications::Notice;
use serde_json::Value;
use xr_spatial_kit::{Scene, Widget, controls, taskbar};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardPage {
    #[default]
    Letters,
    Symbols,
    Chinese,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    Hidden,
    #[default]
    Home,
    Wifi,
    Bluetooth,
    Xr,
    Details,
    Notifications,
    Clipboard,
}

#[derive(Clone, Debug, Default)]
pub struct Panels {
    pub page: Page,
    pub bluetooth_state: Value,
    pub keyboard: bool,
    pub notice_page: usize,
    pub clear_revision: Option<u64>,
    pub clipboard_expanded: bool,
    pub pair_guide_dismissed: bool,
    pub keyboard_page: KeyboardPage,
    pub keys: crate::keyboard::Modifiers,
}
impl Panels {
    pub fn keyboard_route(&self) -> xr_component_ipc::PanelRoute {
        let page: &[&str] = match self.keyboard_page {
            KeyboardPage::Letters => &[],
            KeyboardPage::Symbols => &["symbols"],
            KeyboardPage::Chinese => &["punctuation"],
        };
        xr_component_ipc::PanelRoute::new(xr_component_ipc::PanelLayer::Keyboard, page, false)
    }

    pub fn reset_keyboard(&mut self) {
        self.keyboard_page = KeyboardPage::Letters;
        self.keys.clear_latches();
    }

    pub fn command(&mut self, panel: &str, intent: &str) -> bool {
        if panel == "pair-guide" && intent == "hide" {
            self.pair_guide_dismissed = true;
            return true;
        }
        if panel == "keyboard" {
            if intent == "back" && self.keyboard_page != KeyboardPage::Letters {
                self.reset_keyboard();
                return true;
            }
            self.keyboard = match intent {
                "show" => true,
                "hide" => false,
                "toggle" => !self.keyboard,
                _ => return false,
            };
            if !self.keyboard {
                self.reset_keyboard();
            }
            return true;
        }
        let target = match panel {
            "control" => Page::Home,
            "xr" => Page::Xr,
            "details" => Page::Details,
            "wifi" => Page::Wifi,
            "bluetooth" => Page::Bluetooth,
            "notifications" => Page::Notifications,
            "clipboard" => Page::Clipboard,
            _ => return false,
        };
        self.page = match intent {
            "hide" if target == Page::Home || target == self.page => Page::Hidden,
            "hide" => return true,
            "toggle" if target == self.page => {
                if target == Page::Home {
                    Page::Hidden
                } else {
                    Page::Home
                }
            }
            "show" | "toggle" => target,
            _ => return false,
        };
        if self.page != Page::Notifications {
            self.clear_revision = None;
        }
        if self.page != Page::Clipboard {
            self.clipboard_expanded = false;
        }
        if self.page == Page::Wifi {
            self.keyboard = false;
            self.reset_keyboard();
        }
        true
    }

    pub fn route(&self, wifi: &crate::wifi::Wifi, bt: &Value) -> xr_component_ipc::PanelRoute {
        let path: &[&str] = match self.page {
            Page::Wifi if wifi.selected.is_some() => &["wifi", "detail"],
            Page::Wifi => &["wifi"],
            Page::Xr => &["xr"],
            Page::Details => &["details"],
            Page::Bluetooth => &["bluetooth"],
            Page::Notifications => &["notifications"],
            Page::Clipboard if self.clipboard_expanded => &["clipboard", "preview"],
            Page::Clipboard => &["clipboard"],
            Page::Hidden | Page::Home => &[],
        };
        let modal = self.page == Page::Notifications && self.clear_revision.is_some()
            || self.page == Page::Wifi && wifi.confirming
            || self.page == Page::Bluetooth && xr_spatial_kit::bluetooth::modal(bt);
        xr_component_ipc::PanelRoute::new(xr_component_ipc::PanelLayer::Quick, path, modal)
    }
}
fn available(state: &Value, key: &str) -> bool {
    state[key]["available"].as_bool() == Some(true)
}
fn field<'a>(state: &'a Value, key: &str, name: &str) -> &'a str {
    state[key]["state"][name].as_str().unwrap_or("")
}
fn short(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
fn text(s: &mut Scene, parent: &str, id: &str, rect: [f32; 4], value: &str, secondary: bool) {
    s.push(
        Widget::text(
            id,
            rect,
            value,
            if secondary {
                "text.secondary"
            } else {
                "text.primary"
            },
        )
        .parent(parent),
    );
}
fn button(
    s: &mut Scene,
    parent: &str,
    id: &str,
    rect: [f32; 4],
    label: &str,
    action: &str,
    enabled: bool,
) {
    let icon = match id {
        "keyboard-toggle" | "ime-us" | "keyboard-ime-us" => "input-keyboard",
        "notifications-toggle" => "preferences-system-notifications",
        "clipboard-toggle" => "edit-paste",
        "details-toggle" => "document-properties",
        "applications" => "applications-system",
        "refresh" => "view-refresh",
        "ime-pinyin" | "keyboard-ime-pinyin" | "chinese" => "accessories-character-map",
        _ => "",
    };
    s.push(
        Widget::button(id, rect, label, action, "button.secondary")
            .with_icon(icon)
            .parent(parent)
            .enabled(enabled),
    );
}
fn network_label(state: &Value) -> String {
    if !available(state, "network") {
        return "网络状态待连接".into();
    }
    let connection_state = field(state, "network", "state");
    let connected = connection_state.starts_with("connected");
    let devices = state["network"]["state"]["devices"].as_array();
    let kind = devices
        .and_then(|d| {
            d.iter().find(|d| {
                d["state"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("connected"))
                    && d["kind"] != "loopback"
            })
        })
        .and_then(|d| d["kind"].as_str())
        .unwrap_or("");
    format!(
        "{} · {}",
        match kind {
            "ethernet" => "以太网",
            "wifi" => "无线网络",
            _ => "网络",
        },
        if connected {
            "已连接"
        } else if connection_state == "connecting" {
            "正在连接"
        } else {
            "未连接"
        }
    )
}

pub fn build(
    state: &Value,
    notices: &[Notice],
    active_workspace: Option<u64>,
    clipboard: Option<&str>,
    last_result: &str,
    panels: &Panels,
    wifi: &crate::wifi::Wifi,
    volume_preview: Option<f32>,
) -> Scene {
    let mut s = Scene::new(
        [600., 700.],
        [0.60, 0.70],
        [1.18, 1.6, -1.74],
        "world_locked",
    )
    .with_rotation([0., -18., 0.]);
    status_island(&mut s, state);
    if !panels.pair_guide_dismissed
        && state["controllers"]["hands"]
            .as_array()
            .is_some_and(|hs| hs.iter().any(|h| h["searching"] == true))
    {
        s.push(
            Widget::horizon_panel(
                "pair-guide",
                [570., 154.],
                [0.68, 0.184],
                if panels.page != Page::Hidden { 20. } else { 0. },
                4.,
                controls::DISTANCE_M,
            )
            .managed(
                "pair-guide",
                xr_component_ipc::PanelRoute::new(xr_component_ipc::PanelLayer::Notice, &[], false),
            ),
        );
        s.push(
            Widget::card("pair-guide-glass", [0., 0., 570., 154.], "panel.glass")
                .parent("pair-guide"),
        );
        s.push(
            Widget::icon(
                "pair-guide-icon",
                [24., 20., 44., 44.],
                "xr-controllers-symbolic",
                "tile.surface",
            )
            .parent("pair-guide"),
        );
        for (id, y, text, style) in [
            ("heading", 14., "正在搜索手柄", "taskbar.heading"),
            (
                "keys",
                65.,
                "左手柄长按 Menu＋Y，右手柄长按 Home＋B",
                "text.primary",
            ),
            (
                "release",
                103.,
                "手柄振动后松开，等待连接。",
                "text.secondary",
            ),
        ] {
            s.push(
                Widget::text(
                    &format!("pair-guide-{id}"),
                    [if id == "heading" { 82. } else { 24. }, y, 522., 40.],
                    text,
                    style,
                )
                .parent("pair-guide"),
            );
        }
    }
    if panels.page != Page::Hidden {
        let bt = &panels.bluetooth_state;
        controls::panel(
            &mut s,
            Widget::horizon_panel("control-space", [760., 700.], [0.76, 0.70], -10., 10., 1.72),
            "control",
            "panel",
            panels.route(wifi, bt),
        );
        let first = s.widgets.len();
        let width = match panels.page {
            Page::Home => {
                control(&mut s, state, volume_preview);
                680.
            }
            Page::Xr => {
                xr_controls(&mut s, state);
                600.
            }
            Page::Details => {
                details(&mut s, state, active_workspace, last_result);
                600.
            }
            Page::Wifi => {
                crate::wifi::build(&mut s, state, wifi);
                760.
            }
            Page::Bluetooth => {
                controls::back(
                    &mut s,
                    "panel",
                    "bluetooth-back",
                    "navigate-back",
                    [24., 14.],
                );
                text(
                    &mut s,
                    "panel",
                    "bluetooth-title",
                    [112., 24., 440., 42.],
                    "蓝牙",
                    false,
                );
                xr_spatial_kit::bluetooth::cards(&mut s, "panel", [18., 92., 724., 540.], bt);
                760.
            }
            Page::Notifications => {
                notifications(&mut s, state, notices, panels);
                704.
            }
            Page::Clipboard => {
                clipboard_panel(&mut s, clipboard, panels.clipboard_expanded);
                704.
            }
            Page::Hidden => unreachable!(),
        };
        for widget in &mut s.widgets[first..] {
            if widget.parent_id == "panel" {
                if widget.id.ends_with("-back") {
                    widget.rect[0] = 24.;
                } else {
                    widget.rect[0] += (760. - width) * 0.5;
                }
            }
        }
    }
    if panels.page == Page::Wifi && wifi.editing {
        let secure = Panels {
            keys: wifi.keys.clone(),
            ..panels.clone()
        };
        let first = s.widgets.len();
        keyboard(&mut s, state, &secure);
        for key in &mut s.widgets[first..] {
            if key.kind != xr_spatial_kit::Kind::Button {
                continue;
            }
            key.id = format!("secure-{}", key.id);
            if key.action_id.starts_with("keyboard:") {
                continue;
            }
            if matches!(
                key.action_id.as_str(),
                "shortcut:copy" | "shortcut:undo" | "modifier:ctrl" | "modifier:alt"
            ) || key.action_id.starts_with("ime:")
            {
                key.enabled = false;
            }
            let action = if key.action_id == "key:57" {
                "insert: ".to_owned()
            } else if key.text.chars().count() == 1 && !crate::keyboard::repeatable(&key.action_id)
            {
                format!("insert:{}", key.text)
            } else {
                key.action_id.clone()
            };
            key.action_id = format!("secure:{action}");
        }
    } else if panels.keyboard && panels.page != Page::Wifi {
        keyboard(&mut s, state, panels);
    }
    s
}
fn controller_level(hand: &Value, side: usize, compact: bool) -> String {
    let tag = if side == 0 { "L" } else { "R" };
    match hand["percent"].as_u64() {
        Some(v) => format!("{tag}{}{v}%", if v <= 20 { "!" } else { " " }),
        None if !compact && hand["searching"] == true => format!("{tag} 搜索"),
        None if !compact && hand["status"] == "休眠" => format!("{tag} 休眠"),
        None => format!("{tag} —"),
    }
}

fn status_island(s: &mut Scene, state: &Value) {
    let island = "status-island";
    let mut group = Widget::spatial_group(
        island,
        taskbar::SIDE_LOGICAL,
        taskbar::SIDE_SIZE,
        taskbar::RIGHT_POSITION,
    )
    .with_spatial_policy(taskbar::POLICY)
    .with_rotation(taskbar::ROTATION);
    group.style_id = "dock.background".into();
    s.push(group);
    let parent = "status-island-background";
    s.push(
        Widget::card(
            parent,
            [0., 0., taskbar::SIDE_LOGICAL[0], taskbar::LOGICAL_HEIGHT],
            "dock.background",
        )
        .parent(island),
    );
    let devices = state["network"]["state"]["devices"].as_array();
    let connected_kind = devices
        .and_then(|devices| {
            devices.iter().find(|d| {
                d["state"]
                    .as_str()
                    .is_some_and(|v| v.starts_with("connected"))
                    && d["kind"] != "loopback"
            })
        })
        .and_then(|d| d["kind"].as_str());
    let network_icon = match connected_kind {
        Some("wifi") => "ukui-xr-network",
        Some("ethernet") => "ukui-xr-wired",
        Some(_) => "ukui-xr-network",
        None => "ukui-xr-network-offline",
    };
    s.push(
        Widget::button(
            "status-network",
            [16., 10., 52., 52.],
            "",
            "wifi:open",
            "dock.status-icon",
        )
        .with_icon(network_icon)
        .parent(parent),
    );
    let mute = state["volume"]["state"]["muted"].as_bool();
    s.push(
        Widget::button(
            "status-volume",
            [84., 10., 52., 52.],
            "",
            "mute-toggle",
            "dock.status-icon",
        )
        .with_icon(if mute == Some(true) {
            "ukui-xr-audio-muted"
        } else {
            "ukui-xr-audio"
        })
        .enabled(available(state, "volume") && mute.is_some())
        .parent(parent),
    );
    s.push(
        Widget::card(
            "status-battery-pill",
            [150., 12., 112., 48.],
            "dock.battery-pill",
        )
        .parent(parent),
    );
    let percent = state["battery"]["state"]["percent"]
        .as_f64()
        .filter(|n| available(state, "battery") && n.is_finite() && *n >= 0. && *n <= 100.);
    let battery = &state["battery"]["state"];
    let suffix = match (
        battery["status"].as_str(),
        battery["charge_speed"].as_str(),
        battery["external_power"].as_bool(),
    ) {
        (Some("Charging"), Some("fast"), _) => "-fast-charging",
        (Some("Charging"), _, _) => "-charging",
        (_, _, Some(true)) => "-plugged",
        _ => "",
    };
    let icon = format!(
        "ukui-xr-battery-{}{suffix}",
        percent
            .map(|p| format!("{p:.0}"))
            .unwrap_or_else(|| "unknown".into())
    );
    let hand_levels = state["controllers"]["hands"].as_array();
    let measured = hand_levels.is_some_and(|hs| hs.iter().any(|h| h["percent"].is_u64()));
    s.push(
        Widget::icon(
            "status-battery",
            [154., if measured { 7. } else { 20. }, 44., 32.],
            &icon,
            "dock.status-icon",
        )
        .parent(parent),
    );
    if measured {
        let text = (0..2)
            .map(|i| controller_level(&state["controllers"]["hands"][i], i, true))
            .collect::<Vec<_>>()
            .join("  ");
        s.push(
            Widget::text(
                "status-controller-power",
                [141., 38., 128., 26.],
                &text,
                "number.center",
            )
            .parent(parent),
        );
    }
    let label = percent
        .map(|p| format!("{p:.0}%"))
        .unwrap_or_else(|| "--".into());
    s.push(
        Widget::text(
            "status-battery-percent",
            [
                201.,
                if measured { 5. } else { 12. },
                61.,
                if measured { 34. } else { 48. },
            ],
            &label,
            "taskbar.status",
        )
        .parent(parent),
    );
    s.push(
        Widget::button(
            "system",
            [272., 10., 52., 52.],
            "",
            "ui:control",
            "dock.status-icon",
        )
        .with_icon("ukui-xr-status-settings")
        .parent(parent),
    );
    if state["notifications"]["count"].as_u64().unwrap_or(0) > 0 {
        s.push(
            Widget::card(
                "status-notification-dot",
                [46., 14., 6., 6.],
                "taskbar.running",
            )
            .parent(parent),
        );
    }
}
fn battery_label(state: &Value) -> &'static str {
    if !available(state, "battery") {
        return "未知";
    }
    let b = &state["battery"]["state"];
    let speed = match b["charge_speed"].as_str() {
        Some("fast") => "快充",
        Some("slow") => "慢充",
        _ => "充电",
    };
    match b["status"].as_str() {
        Some("Full") => "已充满",
        Some("Charging") => speed,
        Some("Discharging") if b["external_power"] == true => "已接电源，电池仍在放电",
        Some("Discharging") => "放电中",
        Some("Not charging") if b["external_power"] == true => "已接电源，未充电",
        _ if b["external_power"] == true => "已接电源",
        _ => "未知",
    }
}
fn control(s: &mut Scene, state: &Value, volume_preview: Option<f32>) {
    use controls::{GAP, ICON_BUTTON, MARGIN, TRACK};
    let settings = "launch:xr-settings.desktop";
    s.push(
        Widget::text(
            "control-title",
            [MARGIN, 24., 138., 52.],
            "控制中心",
            "taskbar.heading",
        )
        .parent("panel"),
    );
    let headset = state["battery"]["state"]["percent"]
        .as_f64()
        .map(|p| format!("头显 {p:.0}%"))
        .unwrap_or_else(|| "头显 —".into());
    let hands = &state["controllers"]["hands"];
    let left = controller_level(&hands[0], 0, false);
    let right = controller_level(&hands[1], 1, false);
    for (index, (name, label)) in [
        ("headset", headset.as_str()),
        ("left", left.as_str()),
        ("right", right.as_str()),
    ]
    .into_iter()
    .enumerate()
    {
        if index != 0 && !hands[index - 1].is_object() {
            continue;
        }
        if index == 0 && !available(state, "battery") {
            continue;
        }
        let (x, width) = [(171., 110.), (291., 75.), (376., 75.)][index];
        let id = format!("power-{name}");
        s.push(
            Widget::button(
                &id,
                [x, 24., width, ICON_BUTTON],
                "",
                if index == 0 {
                    settings
                } else {
                    "controller-settings"
                },
                "dock.pill",
            )
            .parent("panel"),
        );
        s.push(
            Widget::text(
                &format!("{id}-number"),
                [0., 0., width, ICON_BUTTON],
                label,
                "number.center",
            )
            .parent(&id),
        );
    }
    for (id, x, icon, action) in [
        (
            "control-settings",
            528.,
            "ukui-xr-status-settings",
            settings,
        ),
        ("control-close", 600., "ukui-xr-close", "ui:control"),
    ] {
        controls::icon_button(
            s,
            "panel",
            id,
            [x, 24., ICON_BUTTON, ICON_BUTTON],
            icon,
            action,
            true,
        );
    }

    let xr = &state["xr"]["state"];
    let prefs = &xr["preferences"];
    let active_source = match xr["runtime"]["active_source"].as_str() {
        Some("hands") => "手势",
        Some("controllers") => "手柄",
        _ => "等待输入",
    };
    let mode = match prefs["input_mode"].as_str() {
        Some("auto") => format!("自动 · {active_source}"),
        Some("hands") => format!("手势 · {active_source}"),
        Some("controllers") => format!("手柄 · {active_source}"),
        _ if state["host_keyboard_pointer"] == true => "鼠标与键盘".into(),
        _ => "未连接".into(),
    };
    let passthrough = prefs["passthrough_enabled"]
        .as_bool()
        .filter(|_| xr["capabilities"]["passthrough"] == true);
    let bluetooth = state["bluetooth"]["state"]["powered"].as_bool();
    let switch = |v| match v {
        Some(true) => "已开启",
        Some(false) => "已关闭",
        None => "不可用",
    };
    let follow = state["taskbar"]["mode"] == "follow";
    let keyboard = state["panels"]["keyboard"] == true;
    let ssid = state["network"]["state"]["access_points"]
        .as_array()
        .and_then(|networks| networks.iter().find(|n| n["connected"] == true))
        .and_then(|n| n["ssid"].as_str());
    let network = ssid
        .map(str::to_owned)
        .unwrap_or_else(|| network_label(state));
    let tiles = [
        (
            "network-card",
            "ukui-xr-network",
            "无线网络",
            network.as_str(),
            "wifi:open",
            true,
            ssid.is_some(),
        ),
        (
            "passthrough",
            "xr-passthrough-symbolic",
            "实景透视",
            switch(passthrough),
            "xr-toggle:passthrough",
            passthrough.is_some(),
            passthrough == Some(true),
        ),
        (
            "input-mode",
            if state["host_keyboard_pointer"] == true {
                "input-keyboard"
            } else {
                "xr-controllers-symbolic"
            },
            "输入模式",
            mode.as_str(),
            "ui:xr",
            available(state, "xr"),
            false,
        ),
        (
            "bluetooth",
            "xr-bluetooth-symbolic",
            "蓝牙",
            switch(bluetooth),
            "ui:bluetooth",
            true,
            bluetooth == Some(true),
        ),
        (
            "taskbar-mode",
            "xr-follow-symbolic",
            "任务栏跟随",
            if follow { "跟随头部" } else { "固定" },
            if follow {
                "taskbar:fixed"
            } else {
                "taskbar:follow"
            },
            true,
            follow,
        ),
        (
            "keyboard-toggle",
            "xr-keyboard-symbolic",
            "空间键盘",
            if keyboard { "已展开" } else { "已收起" },
            "ui:keyboard",
            true,
            keyboard,
        ),
    ];
    for (i, (id, icon, title, status, action, enabled, on)) in tiles.into_iter().enumerate() {
        let rect = [
            MARGIN + (i % 3) as f32 * (196. + GAP),
            100. + (i / 3) as f32 * 112.,
            196.,
            96.,
        ];
        s.push(
            Widget::button(
                id,
                rect,
                "",
                action,
                if on { "tile.active" } else { "tile.surface" },
            )
            .parent("panel")
            .enabled(enabled),
        );
        s.push(
            Widget::icon(
                &format!("{id}-icon"),
                [16., 32., 32., 32.],
                icon,
                "tile.surface",
            )
            .parent(id),
        );
        s.push(
            Widget::text(
                &format!("{id}-title"),
                [60., 17., 130., 30.],
                title,
                "taskbar.tile-title",
            )
            .parent(id),
        );
        s.push(
            Widget::text(
                &format!("{id}-status"),
                [60., 50., 124., 26.],
                status,
                "taskbar.label",
            )
            .parent(id),
        );
    }

    let volume = volume_preview
        .map(f64::from)
        .or_else(|| state["volume"]["state"]["percent"].as_f64());
    controls::volume_slider(
        s,
        "panel",
        [MARGIN, 330., 624., TRACK],
        volume,
        state["volume"]["state"]["muted"].as_bool(),
    );

    let active = state["aether"]["active"].as_str();
    let supported = |id: &str| {
        state["aether"]["supported"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == id))
    };
    let transparent =
        if supported("jingtou") && (!supported("lingtou") || active == Some("aether.jingtou")) {
            ("jingtou", "晶透")
        } else {
            ("lingtou", "灵透")
        };
    for (index, (preset, label)) in [
        ("qingkong", "晴空"),
        ("liuxia", "流霞"),
        ("xingye", "星野"),
        transparent,
    ]
    .into_iter()
    .enumerate()
    {
        let selected = state["aether"]["selection_geometry"] != true
            && active.and_then(|id| id.strip_prefix("aether.")) == Some(preset);
        controls::cover(
            s,
            "panel",
            [MARGIN + index as f32 * 159., 410., 147., 86.],
            preset,
            label,
            selected,
            supported(preset),
        );
    }
    for (index, (id, label, icon, action)) in [
        (
            "notifications-toggle",
            "通知",
            "xr-notifications-symbolic",
            "ui:notifications",
        ),
        (
            "clipboard-toggle",
            "剪贴板",
            "xr-clipboard-symbolic",
            "ui:clipboard",
        ),
        (
            "zhiwei",
            "知微",
            "xr-zhiwei-crystal-symbolic",
            "launch:org.openkylin.Zhiwei.desktop",
        ),
        (
            "all-settings",
            "全部设置",
            "ukui-xr-status-settings",
            settings,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = [MARGIN + index as f32 * 159., 538., 147., 56.];
        s.push(Widget::button(id, rect, "", action, "dock.pill").parent("panel"));
        s.push(
            Widget::icon(
                &format!("{id}-icon"),
                [14., 15., 26., 26.],
                icon,
                "tile.surface",
            )
            .parent(id),
        );
        s.push(
            Widget::text(
                &format!("{id}-label"),
                [50., 0., 92., 56.],
                label,
                "taskbar.tile-title",
            )
            .parent(id),
        );
    }
}
fn xr_controls(s: &mut Scene, state: &Value) {
    controls::back(s, "panel", "xr-back", "navigate-back", [24., 14.]);
    text(
        s,
        "panel",
        "xr-title",
        [105., 20., 420., 52.],
        "交互与透视",
        false,
    );
    let ready = available(state, "xr");
    let xr = &state["xr"]["state"];
    let prefs = &xr["preferences"];
    s.push(Widget::card("xr-input-card", [14., 80., 572., 166.], "tile.surface").parent("panel"));
    text(
        s,
        "xr-input-card",
        "xr-input-title",
        [14., 12., 500., 30.],
        "输入方式",
        false,
    );
    for (mode, x, label) in [
        ("auto", 28., "自动"),
        ("controllers", 214., "手柄"),
        ("hands", 400., "手势"),
    ] {
        s.push(
            Widget::button(
                &format!("xr-input-{mode}"),
                [x - 14., 58., 172., 54.],
                label,
                &format!("xr-input:{mode}"),
                if prefs["input_mode"] == mode {
                    "button.primary"
                } else {
                    "button.secondary"
                },
            )
            .parent("xr-input-card")
            .enabled(ready && (mode != "hands" || xr["capabilities"]["hand_tracking"] == true)),
        );
    }
    let active = match xr["runtime"]["active_source"].as_str() {
        Some("hands") => "当前：手势",
        Some("controllers") => "当前：手柄",
        _ => "等待有效输入",
    };
    text(
        s,
        "xr-input-card",
        "xr-active-source",
        [14., 126., 544., 32.],
        if ready {
            active
        } else {
            "XR 会话控制未连接"
        },
        true,
    );
    for (i, key, field, label) in [
        (0, "hand_tracking", "hand_tracking_enabled", "手势识别"),
        (1, "passthrough", "passthrough_enabled", "透视"),
        (2, "double_tap", "double_tap_enabled", "双敲切换透视"),
    ] {
        let y = 270. + i as f32 * 104.;
        let row = format!("xr-card-{key}");
        s.push(Widget::card(&row, [14., y - 10., 572., 90.], "tile.surface").parent("panel"));
        let enabled = ready && xr["capabilities"][key] == true;
        let on = prefs[field].as_bool();
        text(
            s,
            &row,
            &format!("xr-{key}-label"),
            [14., 10., 350., 34.],
            label,
            false,
        );
        let status = if !enabled {
            "不可用"
        } else if key == "double_tap" {
            if on == Some(true) && xr["double_tap_ready"] != true {
                "等待头显传感器"
            } else {
                "实验功能：轻敲头显侧面两下"
            }
        } else if key == "hand_tracking" && on == Some(true) {
            if prefs["input_mode"] == "controllers" {
                "手柄模式下暂停"
            } else if xr["hand_service_started"] == true {
                "运行中"
            } else {
                "等待手势服务"
            }
        } else if key == "passthrough"
            && on == Some(true)
            && xr["scene"]["passthrough"]["render_active"] != true
        {
            "等待相机画面"
        } else if on == Some(true) {
            "已开启"
        } else {
            "已关闭"
        };
        text(
            s,
            &row,
            &format!("xr-{key}-status"),
            [14., 48., 350., 28.],
            status,
            true,
        );
        s.push(
            Widget::button(
                &format!("xr-{key}-toggle"),
                [414., 16., 144., 56.],
                if on == Some(true) { "关闭" } else { "开启" },
                &format!("xr-toggle:{key}"),
                if on == Some(true) {
                    "button.primary"
                } else {
                    "button.secondary"
                },
            )
            .parent(&row)
            .enabled(enabled && on.is_some()),
        );
    }
    if let Some(error) = xr["last_error"].as_str() {
        text(s, "panel", "xr-error", [28., 606., 544., 60.], error, true);
    }
}
fn details(s: &mut Scene, state: &Value, active_workspace: Option<u64>, last_result: &str) {
    s.push(Widget::card("workspace-card", [14., 80., 572., 114.], "tile.surface").parent("panel"));
    s.push(Widget::card("ime-card", [14., 201., 572., 116.], "tile.surface").parent("panel"));
    s.push(Widget::card("device-card", [14., 325., 572., 135.], "tile.surface").parent("panel"));
    controls::back(s, "panel", "details-back", "navigate-back", [24., 14.]);
    text(
        s,
        "panel",
        "details-title",
        [105., 20., 420., 52.],
        "系统详情",
        false,
    );
    text(
        s,
        "workspace-card",
        "workspace-title",
        [14., 10., 544., 30.],
        "工作区",
        false,
    );
    for n in 0..4 {
        s.push(
            Widget::button(
                &format!("workspace-{n}"),
                [14. + n as f32 * 140., 52., 124., 54.],
                &(n + 1).to_string(),
                &format!("workspace:{n}"),
                if active_workspace == Some(n) {
                    "button.primary"
                } else {
                    "button.secondary"
                },
            )
            .parent("workspace-card"),
        );
    }
    let current = field(state, "ime", "current");
    text(
        s,
        "ime-card",
        "ime-status",
        [14., 13., 544., 30.],
        &format!(
            "输入法 · {}",
            if current.is_empty() {
                "未启用"
            } else {
                current
            }
        ),
        true,
    );
    button(
        s,
        "ime-card",
        "ime-pinyin",
        [14., 53., 264., 54.],
        "拼音",
        "ime:pinyin",
        available(state, "ime") && state["ime"]["state"]["pinyin_available"] == true,
    );
    button(
        s,
        "ime-card",
        "ime-us",
        [294., 53., 264., 54.],
        "英文",
        "ime:keyboard-us",
        available(state, "ime"),
    );
    text(
        s,
        "device-card",
        "network-detail",
        [14., 9., 544., 30.],
        &network_label(state),
        true,
    );
    text(
        s,
        "device-card",
        "wifi-detail",
        [14., 47., 544., 28.],
        if state["network"]["state"]["wifi_device_available"] == true {
            "检测到无线设备"
        } else {
            "当前没有无线设备"
        },
        true,
    );
    let audio = if available(state, "volume") {
        format!(
            "音频 · {}{}",
            short(field(state, "volume", "sink_name"), 25),
            if state["volume"]["state"]["virtual_sink"] == true {
                "（虚拟输出）"
            } else {
                ""
            }
        )
    } else {
        "音频端点未连接".into()
    };
    text(
        s,
        "device-card",
        "audio-detail",
        [14., 91., 544., 30.],
        &audio,
        true,
    );
    button(
        s,
        "panel",
        "refresh",
        [28., 470., 264., 54.],
        "刷新状态",
        "refresh",
        true,
    );
    button(
        s,
        "panel",
        "keyboard-toggle",
        [308., 470., 264., 54.],
        "空间键盘",
        "ui:keyboard",
        true,
    );
    text(
        s,
        "panel",
        "battery-detail",
        [28., 528., 544., 28.],
        &format!("电池 · {}", battery_label(state)),
        true,
    );
    let b = &state["battery"]["state"];
    let mut power = Vec::new();
    if let Some(w) = b["input_power_w"].as_f64() {
        power.push(format!("电源输入 {w:.1} W"));
    }
    if let Some(w) = b["battery_power_w"].as_f64() {
        let direction = if w < 0. { "输出" } else { "充入" };
        power.push(format!("电池{direction} {:.1} W", w.abs()));
    }
    if !power.is_empty() {
        text(
            s,
            "panel",
            "battery-power",
            [28., 556., 544., 28.],
            &power.join(" · "),
            true,
        );
    }
    text(
        s,
        "panel",
        "result-title",
        [28., 588., 544., 28.],
        "最近操作",
        true,
    );
    for (i, line) in last_result
        .chars()
        .collect::<Vec<_>>()
        .chunks(25)
        .take(2)
        .enumerate()
    {
        text(
            s,
            "panel",
            &format!("result-{i}"),
            [28., 620. + i as f32 * 34., 544., 30.],
            &line.iter().collect::<String>(),
            true,
        );
    }
}
fn keyboard(s: &mut Scene, state: &Value, panels: &Panels) {
    let p = "keyboard-panel-background";
    controls::panel(
        s,
        Widget::horizon_panel(
            "keyboard-panel",
            [1240., 408.],
            [1.20, 0.395],
            0.,
            -11.5,
            1.65,
        ),
        "keyboard",
        p,
        panels.keyboard_route(),
    );
    let mut cap = |id: &str, x, y, width, label: &str, action: &str, lit| {
        let style = if lit {
            "keyboard.active"
        } else {
            "keyboard.key"
        };
        s.push(Widget::button(id, [x, y, width, 54.], label, action, style).parent(p));
    };
    let page = panels.keyboard_page;
    let keys = &panels.keys;
    for (i, (name, label, action)) in [
        ("all", "全选", "shortcut:all"),
        ("copy", "复制", "shortcut:copy"),
        ("paste", "粘贴", "shortcut:paste"),
        ("undo", "撤销", "shortcut:undo"),
    ]
    .iter()
    .enumerate()
    {
        cap(
            &format!("keyboard-{name}"),
            20. + 110. * i as f32,
            14.,
            102.,
            label,
            action,
            false,
        );
    }
    for (i, (name, label, selected)) in [
        ("letters", "ABC", KeyboardPage::Letters),
        ("symbols", "符号", KeyboardPage::Symbols),
        ("chinese", "中文标点", KeyboardPage::Chinese),
    ]
    .iter()
    .enumerate()
    {
        cap(
            &format!("keyboard-{name}"),
            640. + 147. * i as f32,
            14.,
            139.,
            label,
            &format!("keyboard:{name}"),
            page == *selected,
        );
    }
    if page == KeyboardPage::Letters {
        for (row, (letters, start, left)) in [
            ("1234567890", 2, 20.),
            ("qwertyuiop", 16, 124.),
            ("asdfghjkl", 30, 154.),
            ("zxcvbnm", 44, 154.),
        ]
        .iter()
        .enumerate()
        {
            for (col, ch) in letters.chars().enumerate() {
                let label = if row == 0 && keys.shift {
                    "!@#$%^&*()".as_bytes()[col] as char
                } else if keys.uppercase() {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                };
                cap(
                    &format!("key-{ch}"),
                    left + col as f32 * 73.,
                    82. + row as f32 * 61.,
                    66.,
                    &label.to_string(),
                    &format!("key:{}", start + col),
                    false,
                );
            }
        }
        cap("key-tab", 20., 143., 96., "Tab", "key:15", false);
        cap(
            "key-caps",
            20.,
            204.,
            126.,
            if keys.caps { "● Caps" } else { "Caps" },
            "modifier:caps",
            keys.caps,
        );
        cap(
            "key-shift",
            20.,
            265.,
            126.,
            "Shift",
            "modifier:shift",
            keys.shift,
        );
        for (i, (name, plain, shifted, code)) in [
            ("comma", ",", "<", 51),
            ("period", ".", ">", 52),
            ("slash", "/", "?", 53),
        ]
        .iter()
        .enumerate()
        {
            cap(
                &format!("key-{name}"),
                665. + i as f32 * 73.,
                265.,
                66.,
                if keys.shift { shifted } else { plain },
                &format!("key:{code}"),
                false,
            );
        }
    } else {
        let symbols = [
            ("!", "key:42+2"),
            ("@", "key:42+3"),
            ("#", "key:42+4"),
            ("$", "key:42+5"),
            ("%", "key:42+6"),
            ("^", "key:42+7"),
            ("&", "key:42+8"),
            ("*", "key:42+9"),
            ("(", "key:42+10"),
            (")", "key:42+11"),
            ("[", "key:26"),
            ("]", "key:27"),
            ("{", "key:42+26"),
            ("}", "key:42+27"),
            ("<", "key:42+51"),
            (">", "key:42+52"),
            ("-", "key:12"),
            ("_", "key:42+12"),
            ("=", "key:13"),
            ("+", "key:42+13"),
            ("\\", "key:43"),
            ("|", "key:42+43"),
            ("/", "key:53"),
            ("?", "key:42+53"),
            (";", "key:39"),
            (":", "key:42+39"),
            ("'", "key:40"),
            ("\"", "key:42+40"),
            (",", "key:51"),
            (".", "key:52"),
            ("`", "key:41"),
            ("~", "key:42+41"),
        ];
        let chinese = "，。、；：？！…—·“”‘’（）【】《》〈〉「」『』〔〕［］｛｝";
        let keys: Vec<(String, String)> = if page == KeyboardPage::Symbols {
            symbols
                .iter()
                .map(|(label, action)| (label.to_string(), action.to_string()))
                .collect()
        } else {
            chinese
                .chars()
                .map(|ch| (ch.to_string(), format!("type:{ch}")))
                .collect()
        };
        for (i, (label, action)) in keys.iter().enumerate() {
            cap(
                &format!("key-symbol-{i}"),
                20. + (i % 8) as f32 * 105.,
                82. + (i / 8) as f32 * 61.,
                98.,
                label,
                action,
                false,
            );
        }
    }
    cap(
        "key-ctrl",
        20.,
        326.,
        103.,
        "Ctrl",
        "modifier:ctrl",
        keys.ctrl,
    );
    cap("key-alt", 131., 326., 96., "Alt", "modifier:alt", keys.alt);
    cap("keyboard-space", 235., 326., 466., "空格", "key:57", false);
    cap("keyboard-enter", 709., 326., 184., "Enter", "key:28", false);
    for (id, x, y, w, label, code) in [
        ("keyboard-backspace", 922., 82., 298., "Backspace", 14),
        ("key-esc", 922., 143., 94., "Esc", 1),
        ("key-home", 1024., 143., 94., "Home", 102),
        ("key-end", 1126., 143., 94., "End", 107),
        ("key-delete", 922., 204., 144., "Delete", 111),
        ("key-up", 1024., 265., 94., "↑", 103),
        ("key-left", 922., 326., 94., "←", 105),
        ("key-down", 1024., 326., 94., "↓", 108),
        ("key-right", 1126., 326., 94., "→", 106),
    ] {
        cap(id, x, y, w, label, &format!("key:{code}"), false);
    }
    let pinyin = field(state, "ime", "current") == "pinyin";
    let target = if pinyin {
        "ime:keyboard-us"
    } else {
        "ime:pinyin"
    };
    s.push(
        Widget::button(
            "keyboard-ime",
            [466., 14., 166., 54.],
            if pinyin {
                "拼音 → EN"
            } else {
                "EN → 拼音"
            },
            target,
            "keyboard.key",
        )
        .parent(p)
        .enabled(
            available(state, "ime")
                && (pinyin || state["ime"]["state"]["pinyin_available"] == true),
        ),
    );
}
fn notifications(s: &mut Scene, state: &Value, notices: &[Notice], panels: &Panels) {
    let page = panels.notice_page;
    let p = "panel";
    controls::back(s, p, "notification-back", "navigate-back", [24., 14.]);
    text(
        s,
        &p,
        "notification-title",
        [98., 18., 390., 52.],
        "通知中心",
        false,
    );
    if panels.clear_revision.is_some() {
        controls::confirmation(
            s,
            p,
            [32., 148., 640., 268.],
            "清空所有通知？",
            "这会移除通知中心的所有消息。",
            ("navigate-back", "取消"),
            ("notice-confirm", "清空"),
        );
        return;
    }
    button(
        s,
        &p,
        "notice-clear",
        [516., 15., 160., 54.],
        "全部清空",
        "notice-clear",
        !notices.is_empty(),
    );
    for (i, n) in notices.iter().enumerate() {
        let card = format!("notice-{}", n.id);
        s.push(
            Widget::card(
                &card,
                [24., 86. + i as f32 * 108., 656., 96.],
                "tile.surface",
            )
            .parent(p),
        );
        let has_action = n.actions.len() >= 2;
        text(
            s,
            &card,
            &format!("{}-title", card),
            [18., 8., 370., 34.],
            &short(&n.summary, 18),
            false,
        );
        text(
            s,
            &card,
            &format!("{}-body", card),
            [18., 50., 430., 32.],
            &short(&n.body, 22),
            true,
        );
        if has_action {
            button(
                s,
                &card,
                &format!("notice-action-{}", n.id),
                [400., 17., 136., 56.],
                &short(&n.actions[1], 6),
                &format!("notice-action:{}:0", n.id),
                true,
            );
        }
        button(
            s,
            &card,
            &format!("notice-close-{}", n.id),
            [546., 17., 92., 56.],
            "关闭",
            &format!("notice-close:{}", n.id),
            true,
        );
    }
    if notices.is_empty() {
        text(
            s,
            &p,
            "notice-empty",
            [28., 112., 640., 44.],
            if state["notifications"]["owned_in_isolated_bus"] == true {
                "暂无通知"
            } else {
                "通知服务未开启"
            },
            true,
        );
    }
    let count = state["notifications"]["count"].as_u64().unwrap_or(0) as usize;
    if count > 3 {
        button(
            s,
            &p,
            "notice-prev",
            [24., 423., 152., 52.],
            "上一页",
            "notice-prev",
            page > 0,
        );
        text(
            s,
            &p,
            "notice-page",
            [277., 428., 160., 42.],
            &format!("{} / {}", page + 1, count.div_ceil(3)),
            true,
        );
        button(
            s,
            &p,
            "notice-next",
            [528., 423., 152., 52.],
            "下一页",
            "notice-next",
            (page + 1) * 3 < count,
        );
    }
}
fn clipboard_panel(s: &mut Scene, clipboard: Option<&str>, expanded: bool) {
    let p = "panel";
    controls::back(s, p, "clipboard-back", "navigate-back", [24., 14.]);
    text(
        s,
        &p,
        "clipboard-title",
        [98., 18., 565., 52.],
        "剪贴板",
        false,
    );
    let card = "clipboard-preview";
    if expanded {
        s.push(Widget::card(card, [24., 92., 656., 446.], "tile.surface").parent(p));
        let chars: Vec<_> = clipboard.unwrap_or_default().chars().take(251).collect();
        for (i, row) in chars[..chars.len().min(250)].chunks(25).enumerate() {
            text(
                s,
                card,
                &format!("preview-line-{i}"),
                [18., 14. + i as f32 * 41., 620., 38.],
                &row.iter().collect::<String>(),
                false,
            );
        }
        if chars.len() > 250 {
            controls::notice(
                s,
                p,
                "preview-limit",
                [24., 552., 656., 42.],
                "仅预览前 250 个字符，粘贴时保留完整内容",
            );
        }
        return;
    }
    if clipboard.is_some_and(|value| value.chars().nth(75).is_some()) {
        controls::pill(
            s,
            p,
            "clipboard-expand",
            [24., 348., 656., 64.],
            "展开预览",
            "clipboard-expand",
            false,
        );
    }
    s.push(Widget::card(card, [24., 80., 656., 148.], "tile.surface").parent(p));
    if let Some(value) = clipboard.filter(|text| !text.is_empty()) {
        let chars: Vec<_> = value.chars().take(75).collect();
        for (i, line) in chars.chunks(25).enumerate() {
            text(
                s,
                card,
                &format!("clipboard-text-{i}"),
                [18., 12. + i as f32 * 40., 620., 36.],
                &line.iter().collect::<String>(),
                false,
            );
        }
    } else {
        text(
            s,
            card,
            "clipboard-empty",
            [18., 48., 620., 44.],
            "剪贴板为空",
            true,
        );
    }
    button(
        s,
        &p,
        "clipboard-copy",
        [24., 256., 320., 68.],
        "复制选中内容",
        "shortcut:copy",
        true,
    );
    button(
        s,
        &p,
        "clipboard-paste",
        [360., 256., 320., 68.],
        "粘贴到窗口",
        "shortcut:paste",
        clipboard.is_some_and(|text| !text.is_empty()),
    );
}

#[cfg(test)]
mod controller_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn confirmation_preview_and_keyboard_have_distinct_back_targets() {
        let wifi = crate::wifi::Wifi::default();
        let mut panels = Panels {
            page: Page::Notifications,
            clear_revision: Some(4),
            ..Default::default()
        };
        let clipboard = "隐私".repeat(130);
        let render =
            |p: &Panels| build(&json!({}), &[], None, Some(&clipboard), "", p, &wifi, None);
        let confirmation = render(&panels);
        let actions: Vec<_> = confirmation
            .widgets
            .iter()
            .map(|w| w.action_id.as_str())
            .collect();
        assert!(actions.contains(&"notice-confirm") && actions.contains(&"navigate-back"));
        assert!(!actions.contains(&"notice-clear"));
        let modal = panels.route(&wifi, &Value::Null);
        assert!(modal.modal);
        panels.command("clipboard", "show");
        assert!(panels.clear_revision.is_none());
        assert!(
            render(&panels)
                .widgets
                .iter()
                .any(|w| w.action_id == "clipboard-expand")
        );
        panels.clipboard_expanded = true;
        let preview = panels.route(&wifi, &Value::Null);
        assert_eq!(preview.path, ["clipboard", "preview"]);
        assert!(!preview.accepts(&json!({"route":modal})));
        assert!(
            render(&panels)
                .widgets
                .iter()
                .any(|w| w.id == "preview-limit")
        );
        panels.command("keyboard", "show");
        panels.keyboard_page = KeyboardPage::Symbols;
        let symbols = panels.keyboard_route();
        assert!(panels.command("keyboard", "back") && panels.keyboard);
        assert!(!panels.keyboard_route().accepts(&json!({"route":symbols})));
        assert!(panels.command("keyboard", "hide") && !panels.keyboard);
        assert_eq!(panels.route(&wifi, &Value::Null), preview);
    }

    #[test]
    fn discovery_guide_and_power_follow_receiver_state() {
        let mut state = json!({"controllers":{"hands":[{"percent":20},{"searching":true}]}});
        for searching in [true, false] {
            state["controllers"]["hands"][1]["searching"] = json!(searching);
            let s = build(
                &state,
                &[],
                None,
                None,
                "",
                &Panels::default(),
                &Default::default(),
                None,
            );
            assert_eq!(s.widgets.iter().any(|w| w.id == "pair-guide"), searching);
            assert!(
                s.widgets
                    .iter()
                    .any(|w| w.id == "status-controller-power" && w.text.contains("L!20%"))
            );
            let right = s
                .widgets
                .iter()
                .find(|w| w.id == "power-right-number")
                .unwrap();
            assert_eq!(right.text, if searching { "R 搜索" } else { "R —" });
        }
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    fn keys(panels: &Panels) -> Vec<Widget> {
        let mut scene = Scene::new([1240., 408.], [1.2, 0.395], [0.; 3], "fixed");
        keyboard(&mut scene, &Value::Null, panels);
        scene.widgets
    }

    #[test]
    fn letters_follow_shift_and_caps_and_keep_real_keycodes() {
        for (shift, caps) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut panels = Panels::default();
            panels.keys.shift = shift;
            panels.keys.caps = caps;
            let widgets = keys(&panels);
            for (row, start) in [("qwertyuiop", 16), ("asdfghjkl", 30), ("zxcvbnm", 44)] {
                for (i, c) in row.chars().enumerate() {
                    let w = widgets.iter().find(|w| w.id == format!("key-{c}")).unwrap();
                    assert_eq!(
                        w.text,
                        (if shift ^ caps {
                            c.to_ascii_uppercase()
                        } else {
                            c
                        })
                        .to_string()
                    );
                    assert_eq!(w.action_id, format!("key:{}", start + i));
                }
            }
            let lock = widgets.iter().find(|w| w.id == "key-caps").unwrap();
            assert_eq!(lock.style_id == "keyboard.active", caps);
            assert_eq!(lock.text.contains('●'), caps);
        }
    }

    #[test]
    fn every_page_keeps_full_size_non_overlapping_targets() {
        for page in [
            KeyboardPage::Letters,
            KeyboardPage::Symbols,
            KeyboardPage::Chinese,
        ] {
            let widgets = keys(&Panels {
                keyboard_page: page,
                ..Default::default()
            });
            let buttons: Vec<_> = widgets
                .iter()
                .filter(|w| w.style_id.starts_with("keyboard."))
                .collect();
            assert!(buttons.len() >= 48);
            for (i, w) in buttons.iter().enumerate() {
                let [x, y, width, height] = w.rect;
                assert!(
                    width >= 48.
                        && height >= 48.
                        && x >= 0.
                        && y >= 0.
                        && x + width <= 1240.
                        && y + height <= 408.
                );
                for other in &buttons[i + 1..] {
                    let [a, b, c, d] = other.rect;
                    assert!(
                        x + width <= a || a + c <= x || y + height <= b || b + d <= y,
                        "{} overlaps {}",
                        w.id,
                        other.id
                    );
                }
            }
        }
    }
}
