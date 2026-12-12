// Experimental niri overlay: follows the Proton game window through niri IPC and shows
// per-operator damage from the newest collector JSONL capture in ADC_CAPTURE_DIR.
// Run inside a niri session: ADC_CAPTURE_DIR=<capture dir> qs -p overlay/quickshell/shell.qml
// The surface sits on the overlay layer, takes no keyboard focus and passes all clicks through.
// Known gaps: it snaps to final positions during niri animations, and it reads only the
// newest capture file present at startup.
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland

ShellRoot {
    id: root

    property var windows: ({})
    property var workspaces: ({})
    property bool overview: false
    property var game: null
    property var operators: []
    property real seconds: 0
    property string group: ""
    property double sequence: 0
    property bool estimated: false
    property var samples: []
    readonly property string captureDir: Quickshell.env("ADC_CAPTURE_DIR") ?? ""
    readonly property string gameTitle: "明日方舟"

    Component.onCompleted: {
        if (captureDir === "")
            console.error("ADC_CAPTURE_DIR is not set; damage panel stays empty");
    }

    function recompute() {
        const w = Object.values(windows).find(w => w.app_id === "steam_proton" && w.title === gameTitle);
        const ws = w ? workspaces[w.workspace_id] : null;
        const l = w ? w.layout : null;
        let next = null;
        if (!overview && w && ws && ws.is_active && l && l.tile_pos_in_workspace_view) {
            next = {
                output: ws.output,
                x: l.tile_pos_in_workspace_view[0] + l.window_offset_in_tile[0],
                y: l.tile_pos_in_workspace_view[1] + l.window_offset_in_tile[1],
                w: l.window_size[0],
                h: l.window_size[1],
                floating: w.is_floating
            };
        }
        if (JSON.stringify(next) !== JSON.stringify(game)) {
            console.log("GEOMETRY " + JSON.stringify(next));
            game = next;
        }
    }

    function onNiri(line) {
        const e = JSON.parse(line);
        if (e.WindowsChanged) {
            const m = {};
            for (const w of e.WindowsChanged.windows) m[w.id] = w;
            windows = m;
        } else if (e.WindowOpenedOrChanged) {
            const w = e.WindowOpenedOrChanged.window;
            windows[w.id] = w;
        } else if (e.WindowClosed) {
            delete windows[e.WindowClosed.id];
        } else if (e.WindowLayoutsChanged) {
            for (const [id, layout] of e.WindowLayoutsChanged.changes)
                if (windows[id]) windows[id].layout = layout;
        } else if (e.WorkspacesChanged) {
            const m = {};
            for (const ws of e.WorkspacesChanged.workspaces) m[ws.id] = ws;
            workspaces = m;
        } else if (e.WorkspaceActivated) {
            const target = workspaces[e.WorkspaceActivated.id];
            if (target)
                for (const ws of Object.values(workspaces))
                    if (ws.output === target.output) ws.is_active = ws.id === target.id;
        } else if (e.OverviewOpenedOrClosed) {
            // Overview scales windows; layout coordinates no longer match the screen.
            overview = e.OverviewOpenedOrClosed.is_open;
        } else {
            return;
        }
        recompute();
    }

    function onFrame(line) {
        let f;
        try { f = JSON.parse(line); } catch (err) { return; }
        if (f.schema_version !== 3) return;
        const nextGroup = `${f.capture_id}/${f.stream_id}/${f.round_marker}`;
        if (nextGroup === group && f.sequence <= sequence) return;
        if (nextGroup !== group || f.sequence !== sequence + 1 || f.estimated !== estimated
                || f.game_seconds - seconds > 3 || f.counters_carried_forward)
            samples = [];
        group = nextGroup;
        sequence = f.sequence;
        estimated = f.estimated;
        const totals = {};
        for (const [name, d] of Object.entries(f.operators))
            totals[name] = d.physical + d.arts + d.true_damage + d.elemental;
        if (!f.counters_carried_forward)
            samples.push({ t: f.game_seconds, totals: totals });
        while (samples.length > 1 && f.game_seconds - samples[0].t > 5) samples.shift();
        const base = samples[0];
        const span = base ? f.game_seconds - base.t : 0;
        operators = Object.entries(totals).map(([name, total]) => ({
            name: name.replace(/^char_\d+_/, ""),
            total: total,
            dps: span >= 1 ? ((total - (base.totals[name] || 0)) / span).toFixed(0) + "/s" : "-"
        })).sort((a, b) => b.total - a.total);
        seconds = f.game_seconds;
    }

    Process {
        running: true
        command: ["niri", "msg", "--json", "event-stream"]
        stdout: SplitParser { onRead: line => root.onNiri(line) }
    }

    Process {
        running: root.captureDir !== ""
        command: ["sh", "-c",
            "until f=$(ls -t \"$1\"/*.jsonl 2>/dev/null | head -n 1) && [ -n \"$f\" ]; do sleep 1; done; "
            + "exec tail -n +1 -F \"$f\"", "sh", root.captureDir]
        stdout: SplitParser { onRead: line => root.onFrame(line) }
    }

    Variants {
        model: Quickshell.screens

        PanelWindow {
            required property var modelData
            screen: modelData
            visible: root.game !== null && root.game.output === modelData.name
            anchors { top: true; bottom: true; left: true; right: true }
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.namespace: "adc-overlay"
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            color: "transparent"
            mask: Region {}

            Rectangle {
                x: root.game ? root.game.x : 0
                y: root.game ? root.game.y : 0
                width: root.game ? root.game.w : 0
                height: root.game ? root.game.h : 0
                color: "transparent"
                border.color: "#00e676"
                border.width: 3
            }

            Rectangle {
                x: root.game ? root.game.x + root.game.w - width - 24 : 0
                y: root.game ? root.game.y + 24 : 0
                width: 380
                height: column.implicitHeight + 20
                radius: 8
                color: "#c0101418"

                Column {
                    id: column
                    x: 10
                    y: 10
                    spacing: 4

                    Text {
                        color: "#00e676"
                        font.pixelSize: 14
                        text: root.game
                            ? `${root.estimated ? "估算 / Estimated" : `QS/niri ${root.game.x},${root.game.y} ${root.game.w}x${root.game.h}`}  t=${root.seconds.toFixed(1)}s`
                            : ""
                    }

                    Repeater {
                        model: root.operators

                        Text {
                            required property var modelData
                            color: "white"
                            font.pixelSize: 16
                            text: `${modelData.name}  ${Math.round(modelData.total)}  ${modelData.dps}`
                        }
                    }
                }
            }
        }
    }
}
