# Panel Designer (HMI)

The Panel Designer lets you build small operator panels (dashboards) from
widgets, bind them to DBC signals or environment variables, and run them in
their own native windows while CAN traffic is live.

Each panel is opened as its own popup viewport, so it can be moved and resized
independently of the main application window and of other panels. A fresh
workspace starts with a demo panel containing a Switch, an LED, and a Numeric
Input.

## Quick start

1. Select the Panels combo box in the top toolbar (it shows the active panel or
   `No Panels`) and choose **+ Create New Panel**. The panel opens in **Design
   Mode**.
2. Add widgets from the **Widgets** palette on the left.
3. Click a widget on the canvas and edit its properties in the **Property
   Inspector** on the right.
4. Load a DBC file for CAN 1 or CAN 2 in the main window if you want to bind
   widgets to signals, then choose **DBC Signal** as the binding source.
5. Switch to **Preview Mode** and press **Start** to use the panel live.

Use **Import Panel...** in the Panels combo box to load a `.panel.json` file;
imported panels are appended to the current workspace and opened in Preview
Mode. A ready-to-import example lives in
[`docs/examples/demo_panel.panel.json`](examples/demo_panel.panel.json).

## Design Mode vs. Preview Mode

Every panel window has a two-state switcher in its toolbar:

- **Preview Mode** — the normal runtime view. Widgets are interactive and show
  live data.
- **Design Mode** — editing view with the widget palette, grid, canvas
  selection/resize handles, and the Property Inspector. Design Mode stays
  available while acquisition is running: bound widgets continue to show live
  values but are read-only, so they never accept clicks/drags or write to their
  bindings while you calibrate thresholds. A green **● Live (read-only)**
  indicator appears in the toolbar when Design Mode is live. The widget palette
  on the left and the Property Inspector on the right keep fixed widths when
  the panel window is enlarged; the canvas and its grid expand to fill the
  remaining space.

Closing a panel window with unsaved design changes opens an **Unsaved panel
changes** prompt with **Save Panel...** (export a `.panel.json` file and close
after a successful write), **Discard** (close without saving), and **Cancel**
(keep editing). Behaviour is unchanged when there are no unsaved changes.
Saving the workspace session with **Save Config** also marks every panel as
saved.

In Design Mode the toolbar also shows:

- **Title** — editable panel name (used as the window title and export file
  name).
- **Grid** — grid spacing in canvas units, 4–64 (default 16).
- **Undo / Redo** — step through the panel's edit history (up to 100 steps).
- **Grid** / **Snap** / **Smart Snaps** — grid spacing; snap moves/resizes to
  the grid; and smart snap to widget edges, widget centers, canvas bounds, and
  guide lines (pink alignment indicators show the active snap).
- **Canvas** — resize the nominal panel canvas with the W/H fields, choose a
  preset (**800×480**, **1024×600**, **1280×800**), or drag the handle on the
  canvas's right edge (width), bottom edge (height), or bottom-right corner
  (both), just like resizing a window. The nominal panel bounds are outlined on
  the design canvas and saved/exported with the panel.
- **Zoom** — **−** / percentage / **+** / **Fit** controls (25%–300%). In Design
  Mode, **Cmd/Ctrl + mouse wheel** zooms around the pointer.
- **Rulers** / **Guides** / **Minimap** — toggle the screen-space rulers,
  draggable guide lines, and bottom-right canvas overview.
- **Diagnostics** — toggles a separate, draggable diagnostics window (or a
  movable floating window on backends without multi-viewport support) showing
  FPS, frame time, estimated UI work per frame, widget totals (drawn/culled),
  and the number of widgets whose live value changed on the latest snapshot
  rebuild. Move it anywhere on the desktop so it does not cover panel controls.
- **Export Panel** — writes a self-contained `.panel.json` file (see
  [Panel export format](#panel-export-format)) and clears the panel's unsaved
  state.
- **Env Vars** — shortcut button in the panel toolbar. Environment variables
  are workspace-global, so this opens the same global Environment Variables
  editor as the main toolbar's **Env Vars** button.
- **Delete Panel** — removes the panel after confirmation. Deleting a panel
  does not remove environment variables it referenced.

### Canvas controls

- Click a widget to select it (blue outline with a resize handle in the
  bottom-right corner). **Shift+click** or **Cmd/Ctrl+click** adds to the
  selection; Cmd/Ctrl+click toggles an individual widget.
- Drag on empty canvas to draw a rubber-band marquee and select every widget
  it intersects. Hold Shift or Cmd/Ctrl while marquee-dragging to add to the
  existing selection, or Cmd/Ctrl to toggle intersecting widgets.
- Drag a selected widget to move the whole selection; drag the corner handle
  of a single selection to resize it. Positions and sizes are clamped
  (position ≥ 0, size ≥ 24) and snapped to the grid when **Snap** is on.
- Press **Cmd/Ctrl+C** to copy the selected widget(s) with all properties
  (type, geometry, style, binding, hidden flag). A **Copied** popup appears;
  press **Cmd/Ctrl+V** over a canvas to paste copies with fresh IDs and a
  cascading offset. **Cmd/Ctrl+X** cuts and **Cmd/Ctrl+D** duplicates.
- **Zoom** with the toolbar controls, **Cmd/Ctrl + mouse wheel**, or use
  **Fit** to frame the nominal canvas. Drag the bottom-right **minimap** to
  pan across large canvases.
- **Rulers** show canvas coordinates. Drag from the top ruler to create a
  vertical guide, or from the left ruler to create a horizontal guide. Drag
  existing guides to move them; right-click a guide to delete it. Guides are
  saved in the panel definition and participate in smart snapping.
- **Smart snapping** aligns the selection's edges and centers (or a resized
  edge) to other widgets, canvas bounds, and guides; grid snapping is used on
  axes without a smart-snap match.
- Middle-mouse drag, or hold **Space** and drag with the left mouse button, to
  pan the scrollable canvas.
- Widget coordinates stay anchored to the canvas origin, so resizing the OS
  window reveals more canvas without moving existing widgets.
- The virtual canvas is at least 1600 × 1200, the panel's `canvas_size`, and the
  current canvas viewport. Enlarging the window therefore extends the design
  grid to fill the available area, so widgets can be placed outside the nominal
  800 × 600 panel area.

### Keyboard shortcuts (Design Mode)

Shortcuts apply when the panel popup has focus and no text field is active:

| Shortcut | Action |
| --- | --- |
| Arrow keys | Move selected widget(s) by one grid step (8 px if grid is 0) |
| Shift + Arrow keys | Move selected widget(s) by 1 px |
| Cmd/Ctrl + Arrow keys | Resize the selected widget by one grid step (minimum 24 px) |
| Delete / Backspace | Delete selected widget(s) |
| Cmd/Ctrl + A | Select all widgets |
| Cmd/Ctrl + C / X / V | Copy, cut, or paste widgets (works across panels and windows) |
| Cmd/Ctrl + D | Duplicate selected widget(s), offset by one grid step |
| Cmd/Ctrl + Z | Undo |
| Cmd/Ctrl + Shift + Z (or Ctrl + Y) | Redo |
| Escape | Deselect widgets |

## Widgets

The palette contains 22 widget types. Each widget has a name/label, geometry,
and a data binding; the Property Inspector exposes the type-specific properties
listed below. The **Widget** tab also offers three type-appropriate **Size
presets** (click a preset button to resize the widget).

| Widget | Purpose | Properties |
| --- | --- | --- |
| **LED** | Two-state indicator lit when the bound value equals `On value` | Label, On value, Off value, colors (defaults in JSON) |
| **Switch** | Toggle control that writes `On value` or `Off value` | Label, On value, Off value |
| **Odometer** | Roller-style numeric readout | Label, Digits (1–10), Decimals (0–6), Unit |
| **Numeric Display** | Plain numeric readout | Label, Decimals (0–6), Unit |
| **Numeric Input** | Editable numeric field clamped to range | Label, Min, Max, Step, Unit, Send on change |
| **Slider** | Drag control clamped to range | Label, Min, Max, Orientation (Horizontal/Vertical) |
| **Button** | Sends `Press value` while held and optional `Release value` on release | Label, Press value, Release value (optional) |
| **Text Label** | Static multiline text | Text, Font size |
| **Text Input** | Text entry bound to an environment variable | Label, Placeholder, Max length (0 = unlimited), Send on Enter |
| **Text Output** | Displays bound text with prefix/suffix | Label, Prefix, Suffix, Monospace |
| **Gauge** | Analog-style gauge with warning/danger coloring | Label, Min, Max, Warn threshold, Danger threshold, Major ticks (1–20), Unit |
| **Progress Bar** | Horizontal or vertical fill bar | Label, Min, Max, Orientation, Fill color, Warn color, Warn threshold, Show percentage, Unit |
| **Enum ComboBox** | Drop-down mapping integer values to labels | Label, Options (value + label, add/remove); **Import from Bound DBC Signal** fills options from the signal's value descriptions |
| **Hex Display** | Displays the bound numeric value as hexadecimal | Label, Byte width (1/2/4/8), Uppercase, Show prefix |
| **Multi-State LED** | Maps integer values to colored states | Label, Default color, States (value + color + label, add/remove); **Import from Bound DBC Signal** fills states from the signal's value descriptions |
| **Group Box** | Background container for grouping widgets | Title, Border color |
| **Checkbox** | Square two-state toggle that writes `On value` or `Off value` | Label, On value, Off value |
| **Radio Group** | Vertically stacked radio buttons mapping integer values to labels | Label, Options (value + label, add/remove); **Import from Bound DBC Signal** fills options from the signal's value descriptions |
| **Dial** | Rotary knob input; drag vertically to sweep the range | Label, Min, Max, Unit |
| **Thermometer** | Bulb-style temperature readout colored by thresholds | Label, Min, Max, Warn threshold, Danger threshold, Unit |
| **Tank Level** | Vertical tank fill indicator with quarter-level markers | Label, Min, Max, Fill color, Show percentage, Unit |
| **Signal Tower** | Red/amber/green Andon stack light driven by thresholds | Label, Warn threshold, Danger threshold |

Group boxes are always drawn beneath other widgets regardless of insertion
order.

> **Note:** Interactive widgets write their bound value whenever the user
> changes them in Preview Mode. Switch, Checkbox, Enum ComboBox, Radio Group,
> Slider, Button, and similar controls commit immediately because each click or
> drag is one atomic interaction.
>
> **Numeric Input** has a `Send on change` property. When enabled, every edit
> (typing or dragging the value) is transmitted immediately. When disabled,
> edits are held in a temporary buffer and committed on Enter, focus loss, or
> pointer release.
>
> **Text Input** has a `Send on Enter` property. When enabled, text is
> committed on Enter or when focus leaves the field; when disabled, text is
> committed as it changes.

### Multi-selection and Property Inspector actions

When more than one widget is selected, the Property Inspector shows bulk
actions:

- **Delete Selected**, **Duplicate Selected**
- **Copy Binding** / **Paste Binding** — copies the data binding and applies it
  to compatible selected widgets. Text Label widgets are skipped, and Text
  Input/Text Output only accept environment-variable bindings.
- **Auto Layout** — arrange selected widgets as a **Row**, **Column**, **Grid**,
  **Stack** (overlap at the same position), or **Form** (two-column
  label/field pairs).
- **Size → Match Size** — resize all selected widgets to the primary selection's
  size.
- **Align** — left, right, top, bottom, center horizontally, or center
  vertically relative to the selection bounding box.
- **Z-Order** — bring to front, bring forward, send backward, or send to back.

All of these actions, along with moving/resizing, adding/deleting widgets,
property edits, paste, and nudging, are covered by the per-panel Undo/Redo
history.

### Visibility

The **Visibility** inspector tab has a **Hide widget in Preview** checkbox.
Hidden widgets are omitted in Preview Mode and shown as a faint ghost outline
labeled "Hidden" in Design Mode; they can still be selected, moved, resized,
and edited. Hidden widgets are preserved in exports.

## Data bindings

Open the Property Inspector for a selected widget. Its **Widget**, **Binding**,
and **Visibility** tabs let you focus on one property group at a time. Under
**Binding**, choose **Source**:

- **None** — widget displays/edits without a backing store.
- **DBC Signal** — choose **Channel** (`CAN 1` or `CAN 2`), then browse or
  search the signals from the DBC loaded for that channel. The picker shows the
  signal name, message ID/name, and unit, and supports searching by signal name,
  message name, or `0x` message ID. You can clear or change a binding at any
  time.
- **Environment Variable** — choose a variable from the **Variable** drop-down.
  Variables are defined in the Environment Variables window.

Under **Write access**, enable **Read-only binding** to display live bound
values while preventing the widget from writing to its binding in Preview Mode
(the widget remains fully editable in the designer). Display-only widget kinds
such as LEDs, numeric displays, gauges, progress bars, text outputs, and group
boxes are always read-only automatically. The setting is stored per widget as
`"read_only": true` and defaults to `false` for older files.

### Runtime behavior

- Frames recorded in the trace (RX and TX) are decoded against the loaded DBC
  and update the cached physical values for DBC-bound signals of open panels.
  Widgets read the latest value (defaulting to `0` before the first matching
  frame arrives). Binding a signal while a panel is open starts tracking it
  immediately; closed panels pick up the next matching frame when reopened.
- Writing a bound DBC signal from an interactive widget:
  - encodes the physical value back into raw bits using the signal's factor,
    offset, length, and byte order;
  - keeps a per-channel/message shadow payload seeded from the latest received
    frame so other signals in the same frame preserve their live values when
    one widget changes;
  - trims the payload to the DBC message's declared size and transmits a
    **single-shot frame** on that channel, using CAN FD framing when the
    message is larger than 8 bytes.
- Environment variable bindings update the variable in place while preserving
  its type (Float/Int/Bool/String). Numeric updates are clamped to the bound
  variable's optional `min_value`/`max_value`.
- Slider, Dial, Thermometer, and Tank Level Min/Max default to the bound Env
  Var's bounds when left in **Auto** mode; explicit widget limits override
  those defaults. Gauge, Dial, Thermometer, and Tank Level show their range in
  the same Auto fashion.
- Text Input / Text Output widgets use the text read/write path (`Text Output`
  shows prefix + text + suffix; `Text Input` edits the string value of an
  environment variable), while all other widgets read and write numeric
  (`f64`) values. Text Label is static text and ignores its binding.

### Performance on large panels

The designer is designed to stay responsive with 100+ widgets:

- Widget draw order (Group Box background layer first, then z-order) is cached
  and only recomputed when widget IDs or layers change. Moving/resizing does
  not invalidate it.
- Widgets outside the visible canvas viewport are culled from painting and
  interaction; the background grid is also clipped to the visible area.
- Live DBC values are tracked per panel: a signal update only bumps the
  revision of panels bound to that signal, and each panel rebuilds its value
  snapshot only when one of its own bound values or referenced environment
  variables changes. Value snapshots also report which widget IDs changed.
- Undo/redo history stores compact reversible deltas (only added, removed, or
  modified widgets plus ID order arrays) instead of full panel snapshots, and
  coalesces rapid edits such as drags and typing. Inspector edits clone only the
  edited widget. Copy/paste stores only the selected widgets in the shared
  clipboard.
- Bindings are synchronized into the runtime only when the panel's DBC binding
  fingerprint changes; snapshot reads reuse the cached value table.

## Environment Variables

Open **Env Vars** from the main toolbar or from the Design Mode toolbar of a
panel.

- Add a variable by entering a **Name**, choosing a type (**Float**, **Int**,
  **Bool**, **String**), and an **Initial** value. Float/Int variables can also
  have optional **Min** and **Max** bounds; the editor validates
  `Min <= Initial <= Max`. New variables default to **Reset on Restart**.
- Edit the current and initial values inline, configure numeric bounds and
  **Reset on Restart**, and use **Reset** or **Reset All to Initial** to reset
  values immediately. Click **Delete** to remove a variable.
- **Export JSON** — writes every workspace variable (name, current value,
  initial value, typed bounds, and **Reset on Restart** flag) to a portable
  `env_vars.json` file. Names are sorted alphabetically and each variable uses
  the same JSON shape as `referenced_env_vars` in panel exports:

  ```json
  {
    "format_version": 1,
    "env_vars": {
      "target_speed": {
        "value": { "Float": 42.5 },
        "metadata": { "min": 0.0, "max": 100.0, "initial": { "Float": 40.0 }, "unit": "" },
        "initial_value": { "Float": 40.0 },
        "min_value": { "Float": 0.0 },
        "max_value": { "Float": 100.0 },
        "reset_on_restart": true
      }
    }
  }
  ```

- **Import JSON...** — loads variables from such a file (a legacy bare
  `{ "name": variable, ... }` map is also accepted). Imported variables
  **overwrite** any existing variable with the same name; current values are
  clamped to the imported bounds, and `@bus.on_env_var` script handlers are
  notified for every imported variable.
- Slider, Numeric Input, Switch, Button, and other interactive numeric
  bindings clamp writes to the Env Var's bounds. Slider and Gauge limits inherit
  the bound variable's Min/Max in Auto mode.
- Variables are global to the workspace and shared by all panels.
- They are persisted in saved sessions, and variables referenced by a panel are
  embedded in that panel's `.panel.json` export.
- `initial_value`, `min_value`, `max_value`, and `reset_on_restart` are saved
  in sessions and `.panel.json` exports. Older files are accepted; absent
  `reset_on_restart` defaults to true, and the legacy `metadata.initial`,
  `metadata.min`, and `metadata.max` fields are migrated.
- The `Bool` parser accepts `1`, `true`, `yes`, `on` (case-insensitive) as
  true; anything else is false. Invalid Float/Int initial or bound input is
  rejected by the editor.

Python scripts share the same thread-safe workspace variables:

```python
set_env("target_speed", 42.5)
print(get_env("target_speed"))

@bus.on_env_var("target_speed")
def target_speed_changed(name, value):
    print(name, "changed to", value)

def main_loop():
    pass
```

`get_env(name)` returns a typed Python value (or `None` when missing).
`set_env(name, value)` creates or updates a variable; numeric values are
clamped to its configured bounds. `@bus.on_env_var(name)` queues notifications
for `main_loop()`, including changes made by a restart reset. On run/simulation
restart, variables with **Reset on Restart** enabled return to
`initial_value`; unchecked variables retain their current values.

### Triggering a script from a canvas button

Canvas buttons communicate with scripts through a workspace Environment
Variable; the button does not call Python directly.

1. In **Env Vars**, create an **Int** variable named `run_demo`, with initial
   value `0` and bounds `0` to `1`.
2. In **Design Mode**, add a **Button** and set its **Press value** to `1` and
   **Release value** to `0`.
3. In the button's **Binding** tab, choose **Environment Variable** and select
   `run_demo`.
4. Open the example [08_canvas_button_env.py](scripts/08_canvas_button_env.py)
   in the app's Script Engine and start it. Switch the panel to **Preview
   Mode**, then click the button. The script's `@bus.on_env_var` handler queues
   the request; `main_loop()` performs the CAN action outside the callback.

```python
pending_commands = []


@bus.on_env_var("run_demo")
def on_run_demo_changed(name, value):
    if value == 1:
        # Queue the request; do not transmit from this listener callback.
        pending_commands.append("send")


def main_loop():
    # Script Engine calls this repeatedly after dispatching listener events.
    # Drain queued work here, where the script can safely send CAN frames.
    while pending_commands:
        pending_commands.pop(0)
        send_can1(0x321, [0x01])
        print("Canvas button sent the demo command")
```

The script must be running in the app's Script Engine to receive changes.
`@bus.on_env_var` receives the variable name and its typed current value;
updates are dispatched before `main_loop()` runs. The callback is for handling
the notification and queuing work; `main_loop()` is the repeated script
execution hook for processing that work. Keep CAN transmission in
`main_loop()` rather than the callback, because transmissions are not allowed
while a listener callback is active.

## Panel export format

**Export Panel** writes pretty-printed JSON with this envelope:

```json
{
  "format_version": 1,
  "panel": {
    "id": 1,
    "title": "Engine Demo",
    "canvas_size": [800.0, 600.0],
    "grid_size": 16.0,
    "widgets": [
      {
        "id": 1,
        "pos": [32.0, 32.0],
        "size": [200.0, 120.0],
        "binding": { "EnvVar": { "name": "ignition" } },
        "kind": {
          "Switch": {
            "on_value": 1.0,
            "off_value": 0.0,
            "label": "Ignition"
          }
        },
        "hidden": false,
        "read_only": false
      }
    ]
  },
  "referenced_env_vars": {
    "ignition": {
      "value": { "Bool": true },
      "initial_value": { "Bool": false },
      "min_value": null,
      "max_value": null,
      "reset_on_restart": true,
      "metadata": {
        "min": 0.0,
        "max": 1.0,
        "initial": { "Bool": false },
        "unit": ""
      }
    }
  }
}
```

- `referenced_env_vars` contains only the variables actually bound by widgets
  in that panel (looked up by name at export time), including the current and
  initial values, typed optional bounds, and restart policy.
- `DataBinding` and `WidgetKind` are serde externally-tagged enums; unit
  variants such as `DataBinding::None` serialize as the string `"None"`.
- `ChannelId` serializes as its numeric value (`1` = CAN 1, `2` = CAN 2).
- Colors are `[r, g, b, a]` byte arrays.
- `guides` is an optional list of `{ "axis": "Vertical"|"Horizontal", "position": 123.0 }`
  layout guides; older files without `guides` load with no guides.
- `read_only` is an optional per-widget boolean; older files without it load
  with writable interactive bindings (`false`). Display-only widget kinds are
  implicitly read-only regardless of this field.
- On **Import Panel...**, both the envelope above and a legacy bare
  `PanelDefinition` object (just the `panel` contents) are accepted. The bare
  form imports with no environment variables.
- Import details:
  - The imported panel and all its widgets receive fresh IDs (after the maximum
    existing ID in the workspace), so imports never collide with existing
    panels/widgets.
  - If the imported title already exists in the workspace, `" (Imported)"` is
    appended.
  - Referenced environment variables are added to the workspace **only if a
    variable with that name does not already exist**; existing values are not
    overwritten.
  - The imported panel opens in Preview Mode and becomes the active panel.

## Session persistence

Saving a workspace session stores:

- all panels (`panels`: definitions including widgets, bindings, and
  geometry);
- per-panel window state (`panel_windows`: `is_open` and `design_mode`);
- all environment variables (`env_vars`).

Loading a session restores these. Older sessions without `panel_windows` are
supported: panels are restored with closed Preview windows. If a session has no
panels at all, the default demo panel is recreated.

## See also

- [`README.md`](../README.md) — feature overview and build instructions.
- [`docs/CONTROL_API.md`](CONTROL_API.md) — loopback HTTP API for virtual-bus
  automation.
- [`src/panel/mod.rs`](../src/panel/mod.rs) — panel data model and export
  envelope.
- [`src/panel/runtime.rs`](../src/panel/runtime.rs) — binding reads/writes and
  DBC signal TX encoding.
- [`src/ui/panel_panel/mod.rs`](../src/ui/panel_panel/mod.rs) — popup window,
  canvas, shortcuts, and environment variable editor.
