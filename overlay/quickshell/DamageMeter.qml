import QtQml 2.15

QtObject {
    property var operators: []
    property real seconds: 0
    property string group: ""
    property double sequence: 0
    property bool estimated: false
    property var samples: []

    function dpsFor(name) {
        let start = samples.length - 1;
        if (start < 0) return "-";
        const now = samples[start];
        // A missing row breaks only this operator's window. A measured zero is valid.
        while (start > 0 && samples[start - 1].totals[name] !== undefined) --start;
        const base = samples[start];
        const span = now.t - base.t;
        const delta = now.totals[name] - base.totals[name];
        return span >= 1 && delta >= 0 && Number.isFinite(delta)
            ? (delta / span).toFixed(0) + "/s" : "-";
    }

    function onFrame(line) {
        let f;
        try { f = JSON.parse(line); } catch (err) { return; }
        if (f.schema_version !== 3 && f.schema_version !== 4 && f.schema_version !== 5) return;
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
        if (!f.counters_carried_forward) {
            // Camera motion can change the snapshot without advancing battle time.
            if (samples.length && samples[samples.length - 1].t === f.game_seconds) samples.pop();
            samples.push({ t: f.game_seconds, totals: totals });
        }
        while (samples.length > 1 && f.game_seconds - samples[0].t > 5) samples.shift();
        operators = Object.entries(totals).map(([name, total]) => ({
            name: name.replace(/^char_\d+_/, ""),
            total: total,
            dps: dpsFor(name)
        })).sort((a, b) => b.total - a.total);
        seconds = f.game_seconds;
    }
}
