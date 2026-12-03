# HyperSpace system components

An independent Rust scene client for the UKUI XR control centre, notifications
and spatial keyboard. Spatial Kit owns widgets; Shell owns rendering, focus and
workspaces; the Wayland service owns selection, seat and text input. This
component performs OS operations on its own worker, outside the render thread.
It opens no OpenXR session and package installation starts no services.
Widget actions use Kit interaction state: a button requires a matching captured
press/release inside its bounds, cancellation clears the gesture, and a slider
commits one final captured value rather than queuing OS writes on every drag.

## Spatial layout

The control centre is a compact independent panel. Its default page contains
Aether presets, volume, actual network status and tool toggles. Detailed
IME/workspace state and operation results live on the optional details page.
Notifications, clipboard and keyboard open independently on demand; the keyboard
is hidden initially. They remain in the same independent component process and
use distinct absolute STAGE panel transforms, rather than a tall debug sheet.

| Panel | Logical pixels | Physical metres | STAGE centre | Rotation `[pitch,yaw,roll]` |
| --- | --- | --- | --- | --- |
| Right status island | 340 × 72 | .544 × .1152 | `taskbar::RIGHT_POSITION` | shared reading pitch / inward yaw |
| Control centre | 600 × 700 | .60 × .70 | `[1.18,1.60,-1.74]` | `[0,-18,0]` |
| Keyboard | 1240 × 408 | 1.20 × .395 | `[0,1.27,-1.62]` | horizon-facing, movable |
| Notifications | 600 × 340 | .60 × .34 | `[0,2.38,-1.78]` | `[0,0,0]` |
| Clipboard | 600 × 300 | .60 × .30 | `[-1.18,1.60,-1.74]` | `[0,18,0]` |

Positive pitch means the keyboard faces upward in the Shell UI convention.
Against the main application baseline `[0,1.60,-1.80]`, final visual acceptance
must verify at least 32 logical pixels / .064 m of separation from the control
centre, using actual projected bounds. Source coordinates alone do not establish
that measurement. Shell owns independent GPU quads, local button depth and
matching 3D hit transforms.

Materials and text use Spatial Kit's Qingkong light reference: mist-silver
panels and ink-blue foreground, with no component-local colour overrides. Shell
owns the actual material textures, icon tint and capsule/slider rendering. The
private XROS session portal follows the window manager's committed Aether theme
and emits `org.freedesktop.portal.Settings.SettingChanged` through the Portal
frontend. The control centre lists the five presets and enables only those
advertised by the current renderer. On Direct, the WM positions a selection
indicator in the existing pass. Switching a preset reuses the control-centre
raster and updates the portal. Run the private socket regression with
`dbus-run-session -- python3 tests/aether-panel.py "$CARGO_TARGET_DIR/release"`.
Unavailable services remain unavailable rather than producing synthetic states.

The right status island is always present, including when `control=false`.
Its shared Kit transform keeps a 52-logical-pixel / .0832 m open gap from the
centre taskbar. `status-network` opens the Wi-Fi selection panel. The compatible `system` settings
button toggles the control panel (`ui:control`); its network card also opens Wi-Fi. `status-volume` sends
`mute-toggle` only when a real mute boolean is known. Battery icon/percentage
are read-only; unknown percentage displays `--`. Symbolic icon IDs and semantic
styles inherit the reference colour rather than forcing white. A pending
notification adds one blue dot, not a multiline status label.

`battery.state` reads `/sys/class/power_supply`: `type=Battery`, explicit
`present=0` and `scope=Device` are excluded. If a driver omits `present`, the
field remains null in telemetry. One battery uses its reported 0..100 capacity,
with an energy ratio only if capacity is unavailable. Multiple batteries are
aggregated only when every pack has comparable `energy_now`/`energy_full` data;
otherwise aggregate percent is null while per-pack readings remain available.
Charge and energy units are never mixed and pack percentages are not averaged.
`aggregation`, `percent_known`, `status`, `present_count` and `batteries` make
that boundary explicit. Separate charger supplies provide status when a single
gauge omits it. Signed battery current and voltage expose net battery power
(positive charging, negative draining); measured drain takes precedence over a
charger's `Charging` state. The taskbar shows the battery percentage on one
line with a lightning bolt for charging, two bolts for fast charging, a plug
for external power when the battery is not charging. System details show when
external power is connected and the battery is still discharging.

`inputs` retains each supply's online state, selected (bracketed) USB type,
voltage, current, current limit and health. `input_power_w` uses a single online
charger with status; TCPM's `current_now` is a negotiated limit and is never
counted as measured input. `charge_speed` describes instantaneous input:
`fast` at 7.5 W or above, `slow` below it, `none` offline, and `unknown` without
a measurement. This is a UI threshold, not a claim about adapter capability or
PD negotiation; charge taper can change the label. System details show input
and net battery watts, so plugged-in battery drain remains visible.
No power-policy attributes are written and no new polling service is created:
the existing system worker reads these attributes.
See the [Linux power_supply class](https://www.kernel.org/doc/html/latest/power/power_supply_class.html)
for the units and optional-attribute contract.

Shell `ComponentCommand` supports `control`, `keyboard`, `wifi`, and `notifications`
with `toggle`, `show`, and `hide`. The control centre's application button sends
`ComponentIntent` for Dock's launcher. Its own tool buttons open the independent
panels; copy/paste shortcuts send actual evdev Ctrl+C/V into the acknowledged
application focus. Explicit Unicode commits remain separate from IME preedit.
These visual changes retain every M2–M4 functionality and acceptance gate;
builds remain distinct from final rendered/input/OS acceptance.

Implemented adapters query actual services and report unavailable capabilities:

| Feature | Interface and acceptance boundary |
| --- | --- |
| Aether theme | Window-manager transaction with the active state exported through the XDG Settings portal |
| Volume/mute | Pulse API through `pactl`; PipeWire Pulse is supported; a virtual sink is labelled explicitly |
| Network | NetworkManager system D-Bus; actual device/AP/profile state, scan completion, radio readback and connection activation |
| Notifications | Real `org.freedesktop.Notifications` D-Bus service, close/action signals and expiration; explicit private bus only |
| Clipboard | Shell/Wayland selection bridge; waits for actual selection update, never the original desktop clipboard |
| Workspaces | Shell snapshot and acknowledged `WorkspaceIntent`; no X11 workspace mutation |
| Keyboard | Linux evdev press/release through acknowledged Shell focus; literal Unicode/paste uses separate `TextCommit` |
| Chinese IME | Fcitx5 method discovery/switch/readback; Wayland service owns text-input/input-method/preedit |

The source builds with the versioned protocol SDK and Kit. Runtime and visual
acceptance must be recorded separately: source compilation does not establish
Chinese preedit, physical sound, or a rendered control interaction.

## Build

Use Rust 1.88 or later. Place the matching `xr-shell` and `xr-spatial-kit` source
repositories next to this repository, or install the matching source SDK Debian
packages. Third party crates must already be available in `CARGO_HOME`; builds
are offline and locked.

```sh
python3 tools/build.py
target/release/xr-system-ui --help
dpkg-buildpackage -b -us -uc
```

`XR_PROTOCOLS_DIR` and `XR_SPATIAL_KIT_DIR` select an explicit source SDK.
The aggregate component lock must pin their Git revisions in addition to the
versions and Cargo lock here. SDKs are build dependencies; no Rust SDK is needed
on the target at runtime.

## Run and inspect

```sh
xr-system-ui probe
xr-system-ui run --socket "$XDG_RUNTIME_DIR/xr-desktop/shell.sock" \
  --state-file "$XDG_RUNTIME_DIR/xr-system-state.json"
xr-system-ui action volume 35
xr-system-ui action mute true
xr-system-ui action theme xingye --socket "$XDG_RUNTIME_DIR/xr-desktop/shell.sock"
xr-system-ui action workspace 1 --socket "$XDG_RUNTIME_DIR/xr-desktop/shell.sock"
xr-system-ui action clipboard 'UKUI XR' --socket "$XDG_RUNTIME_DIR/xr-desktop/shell.sock"
```

`--seconds N` bounds the scene client lifetime; SIGINT/SIGTERM also remove its
scene connection and release its owned notification name. `probe` never claims
a D-Bus name and never changes settings. Actions require the same private user,
bus and runtime environment as the selected development session. Successful
actions include readback; a missing endpoint or focus returns an error.
The scene client requests the full initial selection with `GetClipboard` and
stores full text only from `ClipboardChanged`; snapshot previews are never
treated as pasteable text. Shell's `SessionEnding` message is a normal exit;
an unannounced transport disconnect remains an error.

The session supervisor must establish its own user/session bus, configuration
directory, audio endpoint and Wayland display. A private audio stack can use
`pipewire`, `wireplumber`, `pipewire-pulse` and a private Pulse socket. An isolated
null sink can exercise volume control, but establishes no physical audio output.
Do not point the development session at the original UKUI user's Pulse socket.

To serve notifications, the supervisor must explicitly create a private D-Bus
session and set `XR_SYSTEM_UI_ISOLATED_BUS=1` before passing
`--isolated-notifications`. The service refuses an existing notification owner
or recognised desktop session manager, never requests replacement, and never
queues behind another owner. No D-Bus activation or login autostart is installed.

The supervisor starts Fcitx5 on the private bus and Wayland display. Switching
and probing require an existing D-Bus name owner; probes address its unique
connection name and do not activate an absent IME daemon. An inactive IME
profile therefore remains inactive when the control centre reads its state.
Switching
to `pinyin` and observing the method is only controller acceptance. Chinese
preedit/candidate/commit acceptance additionally requires a real text-input
client and the Wayland input-method path. The literal Chinese example button
tests Unicode commit separately and cannot establish Fcitx preedit support.

## Source and runtime requirements

`coreutils` supplies bounded adapter subprocesses. Optional adapter tools are
provided by `libglib2.0-bin`, `pulseaudio-utils`, `network-manager`, and `fcitx5`;
`fcitx5-chinese-addons` provides pinyin. Missing services remain visible as
unavailable. Nothing modifies global input, logs into the original desktop,
starts system services, or takes ownership of headset hardware.

The control scene uses freedesktop icon IDs present in the target theme and
reserves a 44-pixel volume interaction band, a wider mute button and 44-pixel
bottom actions for larger semibold labels. Typography, capsule rendering and
corner tokens remain owned by Shell and Spatial Kit. The keyboard has 54-pixel keys, a separate inverted-T arrow cluster
and a bottom grab handle. Shift, Ctrl and Alt latch for the next key. Caps Lock
stays lit and changes all 26 letter legends. Holding Backspace or an arrow repeats
the captured action until release or cancellation. The editing row sends Ctrl+A,
Ctrl+C, Ctrl+V and Ctrl+Z to the focused application.

右状态岛通过 `with_spatial_policy(taskbar::POLICY)` 加入 Shell 的三岛共享
跟随锚点（需要 Shell 0.2.9 的 `scene.spatial-policy.v1`）。控制中心、键盘和
其他独立面板保留 world-locked 策略；按钮捕获时冻结整个三岛的跟随。

控制中心的“固定任务栏 / 跟随头部”按钮通过 Shell 的 `taskbar.v1` 切换全部三岛。
首次默认固定；收到确认后保存到用户配置 `xr-system-ui/preferences.json`，下次会话恢复选择。
也可使用 `xr-system-ui action taskbar fixed|follow --socket PATH`，同样读回确认后保存。

隔离会话通过 `XR_SYSTEM_UI_PREFERENCES_FILE` 显式指定持久偏好文件；
未指定时遵循用户 XDG_CONFIG_HOME。首选项不存入会话销毁时清理的私有目录。

The keyboard header offers `ABC`, `符号` (all 32 ASCII punctuation symbols) and
`中文标点` (32 Chinese punctuation characters). ABC also has comma and period
keys. Page selection is independent of the Fcitx method and survives hiding the
keyboard within the session. English symbols use US evdev keys and balanced
Shift chords, so they also work in keyboard-only applications; their output
follows the active keymap/IME. Select EN for literal US symbols. Chinese
punctuation uses the existing Unicode TextCommit path and requires an active
text-input-v3 client; an unsupported client reports the normal Shell error.

## Wi-Fi selection and connection

System UI 0.2.9 requires Shell/SDK packaging 0.2.16 or newer and negotiates
`scene.horizon-spawn.v1`. The status island and network card open the same
Qingkong Wi-Fi panel. It replaces control-centre content while visible, keeps
four large network rows per page, puts the active connection first, and groups
radios advertising the same SSID/security on the same adapter. SSID bytes,
security and adapter identity stay distinct; connection profile names are not
used as SSIDs. Hidden/unknown SSIDs are omitted. Enterprise/legacy networks
require an existing system profile; new personal WPA/WPA2/WPA3, open and OWE
networks can be connected here.

The list distinguishes service unavailable, absent/unready adapter, hardware
radio disabled, Wi-Fi off, empty scan and scan failure. Opening or refreshing
requests a real NetworkManager scan and waits for `LastScan` to advance. The
radio setting is read back. Connected rows/details use that Wi-Fi adapter's
IPv4/IPv6 connectivity, so an Ethernet uplink cannot make a Wi-Fi captive portal
appear to have full Internet access. Authentication/authorization failures and
bounded activation timeouts remain failures; no success is inferred from a
request being accepted.

Selecting a personal network opens the password form. A dedicated ray keyboard
supports case, numbers, all ASCII punctuation, spaces and backspace. It edits
only the component-local password; it sends no application evdev/text commits,
clipboard requests or password text in SystemState, state files, logs or command
arguments. Passwords are masked until explicitly revealed, hidden again when
leaving the field, and cleared when leaving the network or after success. An
empty password reuses a matching saved profile. New credentials travel only in
the NetworkManager D-Bus settings dictionary; a new profile is initially in
memory and saved after observed activation. Failed attempts deactivate/delete
the newly created in-memory profile. Existing profiles are preserved. The
connect button validates WPA-PSK byte/hex lengths and prevents duplicate
requests while work is pending. Cancel leaves the idle form; it is disabled
while activation is pending. The normal application keyboard stays hidden
throughout the Wi-Fi page.

Wi-Fi and its password keyboard use independent Shell-owned horizon-spawned
panels. Their design offsets are relative to a 1.6 m design eye, then frozen
relative to valid current stereo eye height and head yaw. Shell computes a
user-facing pitch/yaw and uses the same frozen frame for drawing and ray hits.
The Wi-Fi panel is 640×580 logical pixels / .99×.90 m; the password keyboard is
1000×280 / 1.65×.462 m. While editing, the form compacts to 640×320 / .99×.496 m at about +8°.
The keyboard sits at about -11°, above the persistent taskbar at about -23°.
The three angular bands have about 2° of visible separation; the keyboard
minimum target is about 2.25° at its design distance. These are layout calculations; final headset
comfort, image quality and real connection acceptance remain separate gates.

Editable layout reference: [Wi-Fi board](design/wifi/wifi-board.svg). Its example
network names are design labels, never runtime data. Interfaces follow the
[NetworkManager manager API](https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.html)
and [wireless device API](https://networkmanager.dev/docs/api/latest/gdbus-org.freedesktop.NetworkManager.Device.Wireless.html).

The compact input layout is drawn in [keyboard layout](design/wifi/wifi-keyboard-layout.svg). Native verification found the original lower keyboard overlapping the taskbar; the compact form and raised keyboard replace that layout.

The compact status island uses individual network/audio/settings trays and a battery micro capsule. Battery values remain adapter readings; unavailable states remain explicit. Internal vertical separators are omitted.

## 交互与透视

控制中心的“交互与透视”页提供手柄/手输入/自动模式、手势识别、透视与实验性双敲开关。操作通过既有系统工作线程调用显式配置的系统控制提供者，状态同时读取会话控制器和 Shell 实际呈现信息；等待相机画面不显示为透视已经生效。双敲默认关闭，仍需佩戴实测。

## System controls provider

`XR_SYSTEM_CONTROLS_COMMAND` is a JSON argv array with an absolute executable,
for example `["/usr/bin/xr-session", "controls"]` supplied by the XROS session
adapter. The component appends `get` or `set FIELD VALUE`; no shell expansion
or implicit provider discovery is used. Responses use the session controls
schema owned by xr-session-manager. Missing providers are shown as unavailable,
not as successful operations. `XR_INPUT_STATUS_FILE` and
`XR_SCENE_CONTROLS_STATUS_FILE` identify optional observed state; their paths
are not inferred from this component's private XDG runtime directory.
