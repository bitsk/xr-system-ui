// SPDX-License-Identifier: GPL-3.0-or-later
mod adapters;
mod keyboard;
mod network;
mod notifications;
mod portal;
mod scene;
mod wifi;
use anyhow::{Context, Result, bail, ensure};
use notifications::NotificationServer;
use scene::Page;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use xr_component_ipc::{AetherPreset, AetherTheme, Client};
use xr_spatial_kit::{Action, InteractionState, Kind, Phase, PointerEvent, Widget};

enum Work {
    System(String, Option<String>),
    Wifi(network::Request),
}
struct Requests(tokio::sync::mpsc::UnboundedSender<Work>);
impl Requests {
    fn send(&self, (name, value): (String, Option<String>)) -> Result<()> {
        self.0
            .send(Work::System(name, value))
            .map_err(|_| anyhow::anyhow!("system worker stopped"))
    }
    fn wifi(&self, request: network::Request) -> Result<()> {
        self.0
            .send(Work::Wifi(request))
            .map_err(|_| anyhow::anyhow!("system worker stopped"))
    }
}

fn input_action(
    widgets: &mut BTreeMap<String, Widget>,
    interactions: &mut BTreeMap<String, InteractionState>,
    payload: &Value,
    cancel: bool,
) -> Option<(String, Option<f32>)> {
    if cancel {
        if let Some(id) = payload["target_node_id"].as_str() {
            if let Some(state) = interactions.get_mut(id) {
                state.cancel();
            }
        } else {
            for state in interactions.values_mut() {
                state.cancel();
            }
        }
        return None;
    }
    let id = payload["target_node_id"].as_str()?;
    let widget = widgets.get_mut(id)?;
    let phase = match payload["phase"].as_str()? {
        "hover" => Phase::Hover,
        "press" => Phase::Press,
        "drag" => Phase::Drag,
        "release" => Phase::Release,
        _ => return None,
    };
    let interaction = payload["interaction_id"].as_str()?;
    let event = PointerEvent {
        phase,
        interaction_id: interaction.into(),
        local: [
            payload["local_x"].as_f64()? as f32,
            payload["local_y"].as_f64()? as f32,
        ],
    };
    let state = interactions.entry(id.into()).or_default();
    let matching = state.pressed && state.interaction_id.as_deref() == Some(interaction);
    match state.apply(widget, &event) {
        Some(Action::Activated(action)) => Some((action, None)),
        Some(Action::ValueChanged { action_id, value })
            if action_id == xr_spatial_kit::page::SEEK =>
        {
            Some((action_id, Some(value)))
        }
        _ if phase == Phase::Release
            && matching
            && widget.enabled
            && widget.kind == Kind::Slider =>
        {
            // Commit one final value after a captured gesture; intermediate drag
            // values stay in the widget instead of queuing OS writes each frame.
            Some((widget.action_id.clone(), Some(widget.value)))
        }
        _ => None,
    }
}

fn send_chord(client: &mut Client, keys: &[u32]) -> Result<String> {
    ensure!(
        !keys.is_empty() && keys.iter().all(|key| *key <= 767),
        "invalid evdev chord"
    );
    let mut last = String::new();
    for (key, down) in keys
        .iter()
        .map(|k| (k, true))
        .chain(keys.iter().rev().map(|k| (k, false)))
    {
        last = client.send("KeyIntent", json!({"keycode":key,"pressed":down}), &[])?;
    }
    Ok(last)
}

struct Options {
    mode: String,
    action: Option<String>,
    value: Option<String>,
    socket: Option<PathBuf>,
    seconds: u64,
    state_file: Option<PathBuf>,
    wireless: bool,
    isolated_notifications: bool,
    start_collapsed: bool,
}
fn options() -> Result<Options> {
    let mut args = std::env::args().skip(1).peekable();
    let mode = if args.peek().is_some_and(|s| !s.starts_with('-')) {
        args.next().unwrap()
    } else {
        "run".into()
    };
    let mut o = Options {
        mode,
        action: None,
        value: None,
        socket: None,
        seconds: 0,
        state_file: None,
        wireless: false,
        isolated_notifications: false,
        start_collapsed: false,
    };
    if o.mode == "action" {
        o.action = args.next();
        if args.peek().is_some_and(|s| !s.starts_with('-')) {
            o.value = args.next();
        }
    }
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => o.socket = Some(args.next().context("--socket needs path")?.into()),
            "--seconds" => o.seconds = args.next().context("--seconds needs duration")?.parse()?,
            "--state-file" => {
                o.state_file = Some(args.next().context("--state-file needs path")?.into())
            }
            "--start-collapsed" => o.start_collapsed = true,
            "--wireless-stream-hmd" => o.wireless = true,
            "--isolated-notifications" => o.isolated_notifications = true,
            "--help" | "-h" => {
                println!(
                    "xr-system-ui probe\nxr-system-ui action volume|mute|ime VALUE\nxr-system-ui action taskbar fixed|follow --socket PATH\nxr-system-ui action theme|workspace|clipboard|text|key VALUE --socket PATH\nxr-system-ui run --socket PATH [--seconds N] [--state-file FILE] [--isolated-notifications] [--wireless-stream-hmd] [--start-collapsed]\nNotification and appearance portal ownership require XR_SYSTEM_UI_ISOLATED_BUS=1 and a private bus."
                );
                std::process::exit(0)
            }
            _ => bail!("unknown argument {arg}"),
        }
    }
    Ok(o)
}
fn socket(o: &Options) -> Result<PathBuf> {
    o.socket
        .clone()
        .or_else(|| {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(|p| PathBuf::from(p).join("xr-desktop/shell.sock"))
        })
        .context("--socket or XDG_RUNTIME_DIR required")
}
fn connect(o: &Options, endpoint: &str) -> Result<Client> {
    Client::connect(
        &socket(o)?,
        endpoint,
        xr_protocols::Role::ShellChrome,
        &[
            "core.v1",
            "scene.v1",
            "scene.spatial-policy.v1",
            "scene.spherical-placement.v1",
            "taskbar.v1",
            "snapshot.v1",
            "input.v1",
            "window.v1",
            "system.v1",
            "scene.horizon-spawn.v1",
            "aether.v1",
        ],
    )
}
fn write_state(path: &Option<PathBuf>, value: &Value) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(path) = path {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(serde_json::to_vec_pretty(value)?.as_slice())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(tmp, path)?;
    }
    Ok(())
}
fn preference_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("XR_SYSTEM_UI_PREFERENCES_FILE").filter(|p| !p.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .map(|p| p.join("xr-system-ui/preferences.json"))
}
fn read_taskbar_mode() -> String {
    preference_path()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| {
            v["taskbar_mode"]
                .as_str()
                .filter(|m| ["fixed", "follow"].contains(m))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "fixed".into())
}
fn save_taskbar_mode(mode: &str) -> Result<()> {
    write_state(&preference_path(), &json!({"schema":1,"taskbar_mode":mode}))
}
fn action_error(message: &Value) -> Result<()> {
    if ["Error", "SceneRejected"].contains(&message["type"].as_str().unwrap_or("")) {
        bail!("Shell rejected request: {}", message["payload"]);
    }
    Ok(())
}
fn shell_action(o: &Options, name: &str, value: &str) -> Result<Value> {
    let mut client = connect(o, &format!("system_ui_cli_{}", std::process::id()))?;
    let (kind, payload, expected) = match name {
        "theme" => ("SetAetherPreset", json!(value), "AetherTheme"),
        "taskbar" => {
            ensure!(
                ["fixed", "follow"].contains(&value),
                "taskbar mode must be fixed or follow"
            );
            ("TaskbarIntent", json!({"mode":value}), "TaskbarApplied")
        }
        "workspace" => {
            let n: u64 = value.parse()?;
            ensure!(n < 4, "workspace must be 0..3");
            (
                "WorkspaceIntent",
                json!({"workspace":n}),
                "WorkspaceApplied",
            )
        }
        "clipboard" => {
            ensure!(value.len() <= 60000, "clipboard text too long");
            (
                "ClipboardSet",
                json!({"mime_type":"text/plain;charset=utf-8","text":value}),
                "ClipboardChanged",
            )
        }
        "text" => ("TextCommit", json!({"text":value}), "InputAccepted"),
        "key" => {
            let key: u32 = value.parse()?;
            ensure!(key <= 767, "invalid evdev keycode");
            client.send("KeyIntent", json!({"keycode":key,"pressed":true}), &[])?;
            (
                "KeyIntent",
                json!({"keycode":key,"pressed":false}),
                "InputAccepted",
            )
        }
        _ => bail!("unsupported Shell action"),
    };
    let request = client.send(kind, payload, &[])?;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if let Some(packet) = client.recv(100)? {
            action_error(&packet.message)?;
            if packet.message["type"] == expected
                && (expected == "ClipboardChanged" || packet.message["request_id"] == request)
            {
                if expected == "ClipboardChanged" {
                    ensure!(
                        packet.message["payload"]["text"] == value,
                        "clipboard readback mismatch"
                    );
                }
                if expected == "TaskbarApplied" {
                    save_taskbar_mode(value)?;
                }
                return Ok(
                    json!({"action":name,"requested":value,"observed":packet.message["payload"],
                    "client_text_verified":false,"verification":if expected=="InputAccepted"{"routed_to_acknowledged_focus"}else{"state_readback"}}),
                );
            }
        }
    }
    bail!("timed out waiting for actual {expected}")
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let result = run().await;
    if let Err(e) = &result {
        eprintln!("XR_SYSTEM_UI_ERROR={e:#}");
    }
    result
}
async fn run() -> Result<()> {
    let o = options()?;
    if o.mode == "probe" {
        println!(
            "{}",
            serde_json::to_string_pretty(&adapters::probe(None).await)?
        );
        return Ok(());
    }
    if o.mode == "action" {
        let name = o.action.as_deref().context("action name required")?;
        let result =
            if ["theme", "workspace", "clipboard", "text", "key", "taskbar"].contains(&name) {
                shell_action(
                    &o,
                    name,
                    o.value.as_deref().context("action value required")?,
                )
            } else {
                adapters::action(name, o.value.as_deref()).await
            };
        match &result {
            Ok(value) => println!("{}", json!({"success":true,"result":value})),
            Err(e) => println!("{}", json!({"success":false,"error":format!("{e:#}")})),
        };
        result?;
        return Ok(());
    }
    ensure!(o.mode == "run", "expected probe, action or run");
    let server = if o.isolated_notifications {
        Some(NotificationServer::isolated().await?)
    } else {
        None
    };
    let quit = Arc::new(AtomicBool::new(false));
    let signal = quit.clone();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::Relaxed);
    })?;
    let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Work>();
    let (updates, events) = mpsc::channel::<Value>();
    let wireless = o.wireless;
    let controller_updates = updates.clone();
    let controller_worker = tokio::spawn(async move {
        if wireless {
            return;
        }
        let mut previous = Value::Null;
        loop {
            let state = match tokio::task::spawn_blocking(|| adapters::controllers(true)).await {
                Ok(Ok(state)) => state,
                _ => json!({"available":false,"hands":[]}),
            };
            if state != previous {
                if controller_updates
                    .send(json!({"type":"controllers","state":state}))
                    .is_err()
                {
                    break;
                }
                previous = state;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let bus = server.as_ref().map(|server| server.connection.clone());
    let worker = tokio::spawn(async move {
        let mut next_probe = tokio::time::Instant::now();
        loop {
            let update = tokio::select! {
                work = receiver.recv() => {
                    let Some(work) = work else { break };
                    let wifi = matches!(work, Work::Wifi(_));
                    let result = match work {
                        Work::System(name, value) => adapters::action(&name, value.as_deref()).await,
                        Work::Wifi(request) => network::execute(request).await,
                    };
                    next_probe = tokio::time::Instant::now();
                    match result {
                        Ok(value) => json!({"type":if wifi {"wifi"} else {"action"},"success":true,"result":value}),
                        Err(e) => json!({"type":if wifi {"wifi"} else {"action"},"success":false,"error":format!("{e:#}")}),
                    }
                }
                _ = tokio::time::sleep_until(next_probe) => {
                    let state = adapters::probe(bus.as_ref()).await;
                    next_probe = tokio::time::Instant::now() + Duration::from_secs(2);
                    json!({"type":"probe","state":state})
                }
            };
            if updates.send(update).is_err() {
                break;
            }
        }
    });
    let result = scene_loop(&o, &quit, server.as_ref(), Requests(requests), events).await;
    controller_worker.abort();
    worker.abort();
    let _ = worker.await;
    if let Some(server) = server {
        server.connection.close().await?;
    }
    println!("XR_SYSTEM_UI_CLEANUP=1");
    result
}

async fn scene_loop(
    o: &Options,
    quit: &AtomicBool,
    server: Option<&NotificationServer>,
    requests: Requests,
    updates: mpsc::Receiver<Value>,
) -> Result<()> {
    let mut client = connect(o, "system_ui")?;
    let session_bus = if server.is_none()
        && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|id| id == "XROS"))
    {
        Some(zbus::Connection::session().await?)
    } else {
        None
    };
    let appearance = match server.map(|s| &s.connection).or(session_bus.as_ref()) {
        Some(bus) => Some(portal::AppearancePortal::export(bus).await?),
        None => None,
    };
    let preferred_mode = read_taskbar_mode();
    let mut taskbar_request =
        Some(client.send("TaskbarIntent", json!({"mode":preferred_mode}), &[])?);
    let mut taskbar_mode = "fixed".to_string();
    client.send("GetSnapshot", json!({}), &[])?;
    client.send("GetClipboard", json!({}), &[])?;
    client.send("GetAetherTheme", Value::Null, &[])?;
    client.send("GetAetherPresets", Value::Null, &[])?;
    let mut device_profile = client.welcome["device_capability_profile"].clone();
    let mut active_theme = None::<AetherTheme>;
    let mut supported_themes = Vec::<AetherPreset>::new();
    let start = Instant::now();
    let mut state = json!({});
    let mut active_workspace = None;
    let mut clipboard: Option<String> = None;
    let mut last_result = "正在探测实际系统接口".to_string();
    let mut revision = 0u64;
    let mut pending = false;
    let mut accepted = BTreeMap::new();
    let mut submitted = BTreeMap::new();
    let mut scene_dirty = true;
    let mut rebuild_pending = false;
    let mut notice_revision = 0;
    let mut notification_count = 0;
    let mut notices = Vec::new();
    let mut widgets = BTreeMap::<String, Widget>::new();
    let mut interactions = BTreeMap::<String, InteractionState>::new();
    let mut repeat: Option<keyboard::Repeat> = None;
    let mut focus_epoch = None;
    let mut last_system = Value::Null;
    let mut requests_by_id = BTreeMap::<String, String>::new();
    let mut panels = scene::Panels {
        page: if o.start_collapsed {
            Page::Hidden
        } else {
            Page::Home
        },
        ..Default::default()
    };
    let mut wifi = wifi::Wifi::default();
    let mut bluetooth =
        xr_spatial_kit::bluetooth::BluetoothPanel::new("quick", adapters::bluetooth_request);
    while !quit.load(Ordering::Relaxed)
        && (o.seconds == 0 || start.elapsed() < Duration::from_secs(o.seconds))
    {
        if bluetooth.update(panels.page == Page::Bluetooth)?
            || (panels.page != Page::Bluetooth && !panels.bluetooth_state.is_null())
        {
            panels.bluetooth_state = bluetooth.state.clone();
            rebuild_pending = true;
        }
        if let Some(server) = server {
            server.expire().await?;
        }
        if let Some(preview) = server.and_then(|s| {
            s.store
                .updated_preview(&mut notice_revision, &mut panels.notice_page)
        }) {
            (notification_count, notices) = preview;
            if panels.clear_revision.is_some_and(|r| r != notice_revision) {
                panels.clear_revision = None;
            }
            scene_dirty = true;
        }
        while let Ok(update) = updates.try_recv() {
            if update["type"] == "probe" {
                let hands = state["controllers"].take();
                state = update["state"].clone();
                state["controllers"] = hands;
                scene_dirty = true;
            } else if update["type"] == "controllers" {
                state["controllers"] = update["state"].clone();
                if !state["controllers"]["hands"]
                    .as_array()
                    .is_some_and(|hands| hands.iter().any(|h| h["searching"] == true))
                {
                    panels.pair_guide_dismissed = false;
                }
                scene_dirty = true;
            } else if update["type"] == "wifi" {
                wifi.busy = None;
                wifi.message = if update["success"] == true {
                    state["network"] =
                        json!({"available":true,"state":update["result"]["observed"]});
                    match update["result"]["action"].as_str() {
                        Some("connect") => {
                            wifi.clear_secret();
                            if let Some(selected) = &wifi.selected {
                                if let Some(fresh) =
                                    wifi::access_points(&state).into_iter().find(|ap| {
                                        ap.device == selected.device
                                            && ap.ssid_bytes == selected.ssid_bytes
                                            && ap.key_mgmt == selected.key_mgmt
                                    })
                                {
                                    wifi.selected = Some(fresh);
                                }
                            }
                            "连接成功".into()
                        }
                        Some("scan") => "扫描完成".into(),
                        Some("radio") => "无线开关已更新".into(),
                        Some(action @ ("disconnect" | "forget")) => {
                            wifi.back();
                            if action == "forget" {
                                "已忘记网络"
                            } else {
                                "已断开连接"
                            }
                            .into()
                        }
                        _ => String::new(),
                    }
                } else {
                    wifi.revealed = false;
                    update["error"]
                        .as_str()
                        .unwrap_or("操作失败，请重试")
                        .into()
                };
                println!(
                    "XR_WIFI_RESULT={}",
                    json!({"success":update["success"],"action":update["result"]["action"]})
                );
                scene_dirty = true;
            } else {
                last_result = if update["success"] == true {
                    format!("已读回系统操作：{}", update["result"]["action"])
                } else {
                    format!("操作失败：{}", update["error"])
                };
                println!("XR_SYSTEM_ACTION_RESULT={update}");
                scene_dirty = true;
            }
        }
        if scene_dirty {
            if panels.page != Page::Wifi && wifi.selected.is_some() {
                wifi.back();
            }
            if let Some(selected) = &wifi.selected {
                if let Some(fresh) = wifi::access_points(&state).into_iter().find(|ap| {
                    ap.device == selected.device
                        && ap.ssid_bytes == selected.ssid_bytes
                        && ap.key_mgmt == selected.key_mgmt
                }) {
                    wifi.selected = Some(fresh);
                }
            }
            let mut system = state.clone();
            system["host_keyboard_pointer"] =
                json!(client.welcome["host_keyboard_pointer"] == true);
            system["device_capability_profile"] = device_profile.clone();
            system["aether"] = json!({
                "active": active_theme.as_ref().map(AetherTheme::id),
                "selection_geometry": client.welcome["aether_selection_geometry"] == true,
                "supported": supported_themes
            });
            system["notifications"] = json!({"available":server.is_some(),"owned_in_isolated_bus":server.is_some(),"count":notification_count,"entries":notices});
            system["clipboard"] = json!({"available":clipboard.is_some(),"mime_type":"text/plain;charset=utf-8","characters":clipboard.as_ref().map(|s|s.chars().count()),"text_preview":clipboard.as_ref().map(|s|s.chars().take(256).collect::<String>())});
            system["workspace"] =
                json!({"available":active_workspace.is_some(),"active_workspace":active_workspace});
            system["taskbar"] = json!({"available":true,"mode":taskbar_mode});
            system["panels"] = json!({
                "control":panels.page == Page::Home, "keyboard":panels.keyboard || wifi.editing,
                "notifications":panels.page == Page::Notifications, "clipboard":panels.page == Page::Clipboard,
                "details":panels.page == Page::Details, "wifi":panels.page == Page::Wifi,
                "bluetooth":panels.page == Page::Bluetooth, "xr":panels.page == Page::Xr,
                "keyboard_page":match panels.keyboard_page {scene::KeyboardPage::Letters => "letters",scene::KeyboardPage::Symbols => "symbols",scene::KeyboardPage::Chinese => "chinese"}});
            system["wifi_ui"] = json!({"busy":wifi.busy,"selected":wifi.selected.as_ref().map(|ap|&ap.id),"editing":wifi.editing,"message":wifi.message,"confirming":wifi.confirming});
            if system != last_system {
                client.send("SystemState", system.clone(), &[])?;
                write_state(&o.state_file, &system)?;
                last_system = system;
            }
            rebuild_pending = true;
            scene_dirty = false;
        }
        if rebuild_pending && !pending {
            let built = scene::build(
                &last_system,
                &notices,
                active_workspace,
                clipboard.as_deref(),
                &last_result,
                &panels,
                &wifi,
                interactions
                    .get("volume")
                    .filter(|state| state.pressed)
                    .and_then(|_| widgets.get("volume"))
                    .map(|widget| widget.value.round()),
            );
            let (model, fresh) = built.delta(&accepted);
            if !model.is_empty() {
                widgets = built
                    .widgets
                    .into_iter()
                    .map(|mut widget| {
                        if interactions.get(&widget.id).is_some_and(|s| s.pressed) {
                            if let Some(old) = widgets.get(&widget.id) {
                                if widget.kind == Kind::Slider {
                                    widget.value = old.value;
                                }
                            }
                        }
                        (widget.id.clone(), widget)
                    })
                    .collect();
                interactions.retain(|id, _| widgets.contains_key(id));
                client.send("SceneTransaction",json!({"base_revision":revision.to_string(),"revision":(revision+1).to_string(),"operations":model}),&[])?;
                pending = true;
                submitted = fresh;
            }
            rebuild_pending = false;
        }
        if !(panels.keyboard && panels.page != Page::Wifi
            || panels.page == Page::Wifi && wifi.editing)
        {
            repeat = None;
            panels.reset_keyboard();
        }
        if let Some(held) = &mut repeat {
            if interactions
                .get(&held.node)
                .is_none_or(|s| !s.pressed || s.interaction_id.as_ref() != Some(&held.interaction))
            {
                repeat = None;
            } else if held.due(Instant::now()) {
                if held.node.starts_with("secure-") {
                    if let Some(w) = widgets.get(&held.node) {
                        if let Some(action) = w.action_id.strip_prefix("secure:") {
                            wifi.edit_key(action, None);
                            scene_dirty = true;
                        }
                    }
                } else if !wifi.editing {
                    send_chord(&mut client, &held.chord)?;
                }
                scene_dirty |= panels.keys.clear_latches();
            }
        }
        if let Some(packet) = client.recv(30)? {
            let m = packet.message;
            let payload = &m["payload"];
            match m["type"].as_str().unwrap_or("") {
                "DeviceCapabilityProfile" => {
                    device_profile = payload.clone();
                    scene_dirty = true;
                }
                "AetherColorScheme" => {
                    if let Some(appearance) = &appearance {
                        appearance
                            .set_scheme(serde_json::from_value(payload.clone())?)
                            .await?;
                    }
                }
                "AetherTheme" | "AetherThemeChanged" => {
                    let theme: Option<AetherTheme> =
                        serde_json::from_value(m["payload"].clone())
                            .context("decode the window manager's active Aether theme")?;
                    if let Some(id) = m["request_id"].as_str()
                        && requests_by_id.remove(id).is_some()
                    {
                        last_result = format!(
                            "已切换天象：{}",
                            theme
                                .as_ref()
                                .map(AetherTheme::id)
                                .context("missing theme on accepted switch")?
                        );
                        scene_dirty = true;
                    } else {
                        if theme != active_theme {
                            active_theme = theme;
                            scene_dirty = true;
                        }
                    }
                }
                "AetherPresets" => {
                    supported_themes = serde_json::from_value(m["payload"].clone())
                        .context("decode the renderer's supported Aether presets")?;
                    scene_dirty = true;
                }
                "SceneApplied" => {
                    accepted = std::mem::take(&mut submitted);
                    revision = payload["revision"]
                        .as_str()
                        .context("scene revision missing")?
                        .parse()?;
                    pending = false;
                }
                "SceneRejected" => {
                    revision = payload["revision"].as_str().unwrap_or("0").parse()?;
                    pending = false;
                    submitted.clear();
                    scene_dirty = true;
                    last_result = format!("场景未接受：{payload}");
                }
                "TaskbarApplied" => {
                    if taskbar_request.as_deref() == m["request_id"].as_str() {
                        let mode = payload["mode"]
                            .as_str()
                            .context("taskbar reply missing mode")?;
                        ensure!(["fixed", "follow"].contains(&mode), "invalid taskbar reply");
                        taskbar_mode = mode.into();
                        save_taskbar_mode(mode)?;
                        taskbar_request = None;
                        scene_dirty = true;
                    }
                }
                "Snapshot" | "StateChanged" => {
                    if let Some(epoch) = payload["focus_epoch"].as_str() {
                        if focus_epoch.as_deref().is_some_and(|old| old != epoch) {
                            if let Some(held) = repeat.take()
                                && let Some(state) = interactions.get_mut(&held.node)
                            {
                                state.cancel();
                            }
                            panels.keys.clear_latches();
                            scene_dirty = true;
                        }
                        focus_epoch = Some(epoch.to_owned());
                    }
                    if let Some(mode) = payload["taskbar_mode"].as_str() {
                        if taskbar_mode != mode && taskbar_request.is_none() {
                            taskbar_mode = mode.into();
                            save_taskbar_mode(mode)?;
                            scene_dirty = true;
                        }
                    }
                    let new = payload["active_workspace"].as_u64();
                    if new != active_workspace {
                        active_workspace = new;
                        scene_dirty = true;
                    }
                    // Snapshot clipboard is bounded preview metadata. Only
                    // ClipboardChanged carries an authoritative full selection.
                }
                "ClipboardChanged" => {
                    panels.preview = None;
                    clipboard = payload["text"].as_str().map(str::to_owned);
                    last_result = if clipboard.is_some() {
                        "已收到真实Wayland剪贴板更新"
                    } else {
                        "当前隔离剪贴板为空"
                    }
                    .into();
                    scene_dirty = true;
                }
                "SessionEnding" => {
                    println!("XR_SYSTEM_UI_SESSION_ENDING={payload}");
                    break;
                }
                "ComponentCommand" => {
                    let panel = payload["panel"]
                        .as_str()
                        .context("component command missing panel")?;
                    let intent = payload["intent"]
                        .as_str()
                        .context("component command missing intent")?;
                    if (panel == "control"
                        && !panels.route(&wifi, &bluetooth.state).accepts(payload))
                        || (panel == "keyboard" && !panels.keyboard_route().accepts(payload))
                    {
                        continue;
                    }
                    if panel == "control" && intent == "back" {
                        go_back(&mut panels, &mut wifi, &mut bluetooth, &mut notice_revision)?;
                        scene_dirty = true;
                    } else if panels.command(panel, intent) {
                        if panel == "keyboard" && matches!(intent, "hide" | "back") {
                            repeat = None;
                            wifi.keys.clear_latches();
                        }
                        if panel == "keyboard" && wifi.editing && intent == "hide" {
                            wifi.edit_key("key:28", None);
                        }
                        if panels.page != Page::Wifi {
                            wifi.back();
                        }
                        if panel == "wifi" && panels.page == Page::Wifi {
                            wifi_action("open", &mut wifi, &mut panels, &state, &requests)?;
                        }
                        println!("XR_SYSTEM_PANEL_COMMAND={payload}");
                        scene_dirty = true;
                    } else {
                        eprintln!("XR_SYSTEM_PANEL_COMMAND_UNSUPPORTED={payload}");
                    }
                }
                "InputAccepted" | "WorkspaceApplied" | "IntentAccepted" => {
                    let id = m["request_id"].as_str().unwrap_or("");
                    if let Some(action) = requests_by_id.remove(id) {
                        if action == "modifier:caps" {
                            panels.keys.caps = !panels.keys.caps;
                        } else {
                            if action.starts_with("launch:") && panels.page == Page::Home {
                                panels.page = Page::Hidden;
                            }
                            last_result = format!("已路由：{action}");
                        }
                        scene_dirty = true;
                    }
                }
                "Error" => {
                    if let Some(id) = m["request_id"].as_str() {
                        requests_by_id.remove(id);
                    }
                    last_result = format!("Shell操作失败：{payload}");
                    eprintln!("XR_SYSTEM_SHELL_ERROR={payload}");
                    scene_dirty = true;
                }
                "InputEvent" | "Cancel" => {
                    let captured_volume = interactions.get("volume").is_some_and(|s| s.pressed);
                    if (m["type"] == "Cancel" && captured_volume)
                        || (payload["target_node_id"] == "volume"
                            && matches!(
                                payload["phase"].as_str(),
                                Some("press" | "drag" | "release")
                            ))
                    {
                        rebuild_pending = true;
                    }
                    let activated = input_action(
                        &mut widgets,
                        &mut interactions,
                        payload,
                        m["type"] == "Cancel",
                    );
                    let node = payload["target_node_id"].as_str();
                    let gesture = payload["interaction_id"].as_str();
                    let phase = payload["phase"].as_str();
                    let matches_hold = repeat.as_ref().is_some_and(|h| {
                        node == Some(h.node.as_str()) && gesture == Some(h.interaction.as_str())
                    });
                    let cancelled = m["type"] == "Cancel";
                    if cancelled
                        && repeat
                            .as_ref()
                            .is_some_and(|h| node.is_none() || node == Some(&h.node))
                    {
                        repeat = None;
                    } else if matches_hold && phase == Some("release") {
                        if repeat.take().is_some_and(|held| held.fired) {
                            continue;
                        }
                    } else if phase == Some("press") && !cancelled {
                        if let (Some(id), Some(gesture)) = (node, gesture) {
                            if let Some(w) = widgets.get(id).filter(|w| {
                                keyboard::repeatable(w.action_id.trim_start_matches("secure:"))
                            }) && interactions
                                .get(id)
                                .is_some_and(|s| s.interaction_id.as_deref() == Some(gesture))
                            {
                                let code = w.action_id.trim_start_matches("secure:")[4..]
                                    .parse::<u32>()?;
                                repeat = Some(keyboard::Repeat::new(
                                    id.into(),
                                    gesture.into(),
                                    panels.keys.chord(&[code]),
                                    Instant::now(),
                                ));
                            }
                        }
                    } else if matches_hold && phase == Some("drag") {
                        if let Some(w) = node.and_then(|id| widgets.get(id))
                            && !payload["local_x"]
                                .as_f64()
                                .zip(payload["local_y"].as_f64())
                                .is_some_and(|(x, y)| {
                                    (0. ..=f64::from(w.rect[2])).contains(&x)
                                        && (0. ..=f64::from(w.rect[3])).contains(&y)
                                })
                        {
                            if let Some(state) = interactions.get_mut(&w.id) {
                                state.cancel();
                            }
                            repeat = None;
                        }
                    }
                    let Some((action, slider_value)) = activated else {
                        continue;
                    };
                    let action = action.as_str();
                    if let Some(reader) = panels.preview.as_mut()
                        && reader.scroll(action, slider_value)
                    {
                        scene_dirty = true;
                        continue;
                    }
                    if action == "navigate-back" || action == "wifi:back" {
                        go_back(&mut panels, &mut wifi, &mut bluetooth, &mut notice_revision)?;
                        scene_dirty = true;
                    } else if let Some(op) = action.strip_prefix("bt:") {
                        bluetooth.action(op)?;
                        panels.bluetooth_state = bluetooth.state.clone();
                        scene_dirty = true;
                    } else if matches!(action, "key:1" | "secure:key:1") {
                        repeat = None;
                        wifi.keys.clear_latches();
                        if !panels.command("keyboard", "back") {
                            panels.command("keyboard", "hide");
                            if wifi.editing {
                                wifi.edit_key("key:1", None);
                            }
                        }
                        scene_dirty = true;
                    } else if let Some(key) = action.strip_prefix("secure:") {
                        wifi.edit_key(key, clipboard.as_deref());
                        scene_dirty = true;
                    } else if let Some(intent) = action.strip_prefix("wifi:") {
                        wifi_action(intent, &mut wifi, &mut panels, &state, &requests)?;
                        scene_dirty = true;
                    } else if let Some(panel) = action.strip_prefix("ui:") {
                        if panels.command(panel, "toggle") {
                            if panels.page != Page::Wifi {
                                wifi.back();
                            }
                            scene_dirty = true;
                        }
                    } else if let Some(modifier) = action.strip_prefix("modifier:") {
                        match modifier {
                            "ctrl" => panels.keys.ctrl = !panels.keys.ctrl,
                            "alt" => panels.keys.alt = !panels.keys.alt,
                            "shift" => panels.keys.shift = !panels.keys.shift,
                            "caps" => {
                                let request = send_chord(&mut client, &[58])?;
                                requests_by_id.insert(request, "modifier:caps".into());
                            }
                            _ => bail!("unknown keyboard modifier"),
                        }
                        scene_dirty = true;
                    } else if let Some(page) = action.strip_prefix("keyboard:") {
                        repeat = None;
                        panels.keys.clear_latches();
                        panels.keyboard_page = match page {
                            "letters" => scene::KeyboardPage::Letters,
                            "symbols" => scene::KeyboardPage::Symbols,
                            "chinese" => scene::KeyboardPage::Chinese,
                            _ => bail!("unknown keyboard page"),
                        };
                        scene_dirty = true;
                    } else if let Some(mode) = action.strip_prefix("taskbar:") {
                        ensure!(
                            ["fixed", "follow"].contains(&mode),
                            "invalid taskbar action"
                        );
                        taskbar_request =
                            Some(client.send("TaskbarIntent", json!({"mode":mode}), &[])?);
                    } else if action == "controller-settings" {
                        requests.send((action.into(), None))?;
                    } else if let Some(app_id) = action.strip_prefix("launch:") {
                        let id = client.send(
                            "WindowIntent",
                            json!({"intent":"launch","app_id":app_id}),
                            &[],
                        )?;
                        requests_by_id.insert(id, action.into());
                    } else if action == "launcher-toggle" {
                        let id = client.send(
                            "ComponentIntent",
                            json!({"endpoint":"dock","panel":"launcher","intent":"toggle"}),
                            &[],
                        )?;
                        requests_by_id.insert(id, action.into());
                    } else if let Some(shortcut) = action.strip_prefix("shortcut:") {
                        let key = match shortcut {
                            "all" => 30,
                            "copy" => 46,
                            "paste" => 47,
                            "undo" => 44,
                            _ => bail!("unknown keyboard shortcut"),
                        };
                        send_chord(&mut client, &[29, key])?;
                        scene_dirty |= panels.keys.clear_latches();
                    } else if action == "refresh" {
                        requests.send(("refresh".into(), None))?;
                    } else if let Some(value) = action.strip_prefix("xr-input:") {
                        requests.send(("xr-input".into(), Some(value.into())))?;
                    } else if let Some(key) = action.strip_prefix("xr-toggle:") {
                        let (field, command) = match key {
                            "hand_tracking" => ("hand_tracking_enabled", "xr-hand-tracking"),
                            "passthrough" => ("passthrough_enabled", "xr-passthrough"),
                            "double_tap" => ("double_tap_enabled", "xr-double-tap"),
                            _ => bail!("unknown XR switch"),
                        };
                        let current = state["xr"]["state"]["preferences"][field]
                            .as_bool()
                            .context("XR switch state unavailable")?;
                        requests.send((command.into(), Some((!current).to_string())))?;
                    } else if let Some(value) = action.strip_prefix("theme:") {
                        let id = client.send("SetAetherPreset", json!(value), &[])?;
                        requests_by_id.insert(id, action.into());
                    } else if let Some(value) = action.strip_prefix("ime:") {
                        requests.send(("ime".into(), Some(value.into())))?;
                    } else if action == "volume" {
                        let value =
                            slider_value.context("slider gesture missing captured value")?;
                        requests
                            .send(("volume".into(), Some(value.clamp(0., 100.).to_string())))?;
                    } else if action == "mute-toggle" {
                        let muted = state["volume"]["state"]["muted"]
                            .as_bool()
                            .context("mute state unavailable")?;
                        requests.send(("mute".into(), Some((!muted).to_string())))?;
                    } else if let Some(n) = action.strip_prefix("workspace:") {
                        let id = client.send(
                            "WorkspaceIntent",
                            json!({"workspace":n.parse::<u64>()?}),
                            &[],
                        )?;
                        requests_by_id.insert(id, action.into());
                    } else if action == "clipboard-expand" && panels.page == Page::Clipboard {
                        panels.preview = clipboard
                            .as_deref()
                            .map(|text| xr_spatial_kit::page::Reader::new(text, 52, 12));
                        scene_dirty = true;
                    } else if let Some(text) = action.strip_prefix("type:") {
                        client.send("TextCommit", json!({"text":text}), &[])?;
                        scene_dirty |= panels.keys.clear_latches();
                    } else if let Some(code) = action.strip_prefix("key:") {
                        let keys = code
                            .split('+')
                            .map(str::parse::<u32>)
                            .collect::<Result<Vec<_>, _>>()?;
                        send_chord(&mut client, &panels.keys.chord(&keys))?;
                        scene_dirty |= panels.keys.clear_latches();
                    } else if action == "notice-clear" && panels.page == Page::Notifications {
                        panels.clear_revision = Some(notice_revision);
                        scene_dirty = true;
                    } else if action == "notice-confirm" && panels.page == Page::Notifications {
                        if let (Some(s), Some(revision)) = (server, panels.clear_revision.take()) {
                            s.dismiss_all(revision).await?;
                        }
                        scene_dirty = true;
                    } else if action == "notice-prev" || action == "notice-next" {
                        panels.notice_page = if action == "notice-prev" {
                            panels.notice_page.saturating_sub(1)
                        } else {
                            (panels.notice_page + 1).min(notification_count.saturating_sub(1) / 3)
                        };
                        notice_revision = u64::MAX;
                    } else if let Some(id) = action.strip_prefix("notice-close:") {
                        if let Some(s) = server {
                            s.dismiss(id.parse()?, 2).await?;
                            scene_dirty = true;
                        }
                    } else if let Some(ids) = action.strip_prefix("notice-action:") {
                        if let Some(s) = server {
                            let (id, index) =
                                ids.split_once(':').context("invalid notice action")?;
                            s.invoke(id.parse()?, index.parse()?).await?;
                            scene_dirty = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn go_back(
    panels: &mut scene::Panels,
    wifi: &mut wifi::Wifi,
    bluetooth: &mut xr_spatial_kit::bluetooth::BluetoothPanel,
    notice_revision: &mut u64,
) -> Result<()> {
    match panels.page {
        Page::Notifications if panels.clear_revision.is_some() => panels.clear_revision = None,
        Page::Notifications if panels.notice_page > 0 => {
            panels.notice_page -= 1;
            *notice_revision = u64::MAX;
        }
        Page::Clipboard if panels.preview.is_some() => panels.preview = None,
        Page::Wifi if wifi.editing => wifi.edit_key("key:1", None),
        Page::Wifi if wifi.confirming => wifi.confirming = false,
        Page::Wifi if wifi.selected.is_some() => wifi.back(),
        Page::Wifi if wifi.page > 0 => wifi.page -= 1,
        Page::Bluetooth if xr_spatial_kit::bluetooth::modal(&bluetooth.state) => {
            bluetooth.cancel_prompt()?;
            panels.bluetooth_state = bluetooth.state.clone();
        }
        Page::Bluetooth if bluetooth.state["page"].as_u64().unwrap_or(0) > 0 => {
            bluetooth.action("prev")?;
        }
        Page::Home | Page::Hidden => panels.page = Page::Hidden,
        _ => panels.page = Page::Home,
    }
    Ok(())
}

fn wifi_action(
    intent: &str,
    wifi: &mut wifi::Wifi,
    panels: &mut scene::Panels,
    state: &Value,
    requests: &Requests,
) -> Result<()> {
    match intent {
        "open" => {
            panels.command("wifi", "show");
            if wifi.busy.is_none()
                && state["network"]["state"]["wireless_enabled"] == true
                && state["network"]["state"]["wifi_usable"] == true
            {
                requests.wifi(network::Request::Scan)?;
                wifi.busy = Some("scan");
                wifi.message = "正在扫描附近网络…".into();
            }
        }
        _ if wifi.busy.is_some() => {}
        "prev" => {
            wifi.page = wifi.page.saturating_sub(1);
        }
        "next" => {
            wifi.page = (wifi.page + 1).min(
                wifi::access_points(state)
                    .len()
                    .div_ceil(3)
                    .saturating_sub(1),
            );
        }
        "edit" => {
            wifi.editing = !wifi.editing;
            wifi.revealed = false;
        }
        "reveal" => {
            wifi.revealed = !wifi.revealed;
        }
        "done" => {
            wifi.editing = false;
            wifi.revealed = false;
        }
        "scan" => {
            requests.wifi(network::Request::Scan)?;
            wifi.busy = Some("scan");
            wifi.message = "正在扫描附近网络…".into();
        }
        "radio" => {
            let enabled = state["network"]["state"]["wireless_enabled"] == true;
            requests.wifi(network::Request::Radio(!enabled))?;
            wifi.busy = Some("radio");
            wifi.message = "正在更新无线开关…".into();
        }
        "forget" if wifi.selected.as_ref().is_some_and(|ap| ap.saved.is_some()) => {
            wifi.edit_key("key:1", None);
            wifi.confirming = true;
        }
        "confirm" if wifi.confirming => {
            wifi.confirming = false;
            if let Some(ap) = wifi.selected.clone().filter(|ap| ap.saved.is_some()) {
                requests.wifi(network::Request::Forget(ap))?;
                wifi.busy = Some("forget");
                wifi.message = "正在移除已保存的连接…".into();
            }
        }
        "disconnect" => {
            if let Some(ap) = wifi.selected.clone() {
                requests.wifi(network::Request::Disconnect(ap))?;
                wifi.busy = Some("disconnect");
                wifi.message = "正在断开连接…".into();
            }
        }
        "connect" => {
            if let Some(ap) = wifi.selected.clone() {
                if network::valid_password(&ap, &wifi.password) {
                    requests.wifi(network::Request::Connect {
                        ap,
                        password: wifi.password.clone(),
                    })?;
                    wifi.busy = Some("connect");
                    wifi.message = "正在连接，请稍候…".into();
                    wifi.revealed = false;
                    wifi.editing = false;
                }
            }
        }
        _ => {
            if let Some(id) = intent.strip_prefix("select:") {
                if let Some(ap) = wifi::access_points(state)
                    .into_iter()
                    .find(|ap| ap.id == id)
                {
                    wifi.back();
                    wifi.selected = Some(ap);
                }
            }
        }
    }
    Ok(())
}
