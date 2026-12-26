import QtQuick 2.15
import QtTest 1.2
import ".."

TestCase {
    name: "DamageMeter"

    Component { id: factory; DamageMeter {} }
    property var meter

    function init() {
        meter = createTemporaryObject(factory, this);
    }

    function counters(damage) {
        return { physical: damage, arts: 0, true_damage: 0, elemental: 0, healing: 50 };
    }

    function frame(t, a, b, overrides) {
        const operators = { char_100_alpha: counters(a) };
        if (b !== undefined) operators.char_101_beta = counters(b);
        meter.onFrame(JSON.stringify(Object.assign({
            schema_version: 5, capture_id: "test", stream_id: 1, round_marker: 1,
            sequence: meter.sequence + 1, game_seconds: t, estimated: false,
            ended: false, counters_carried_forward: false, operators: operators
        }, overrides)));
    }

    function row(name) {
        return meter.operators.find(op => op.name === name);
    }

    function test_camera_only_updates_keep_one_point_per_tick() {
        frame(1, 100);
        frame(2, 150);
        frame(2, 150, undefined, { board: { camera: { position: [-20, -19, -9] } } });
        compare(meter.samples.length, 2);
        compare(row("alpha").dps, "50/s");
    }

    function test_existing_v3_and_v4_captures_still_show_rates() {
        frame(1, 100, undefined, { schema_version: 3 });
        frame(2, 120, undefined, { schema_version: 3 });
        compare(row("alpha").dps, "20/s");
        frame(3, 150, undefined, { schema_version: 4 });
        compare(row("alpha").dps, "25/s");
    }

    function test_settlement_correction_keeps_the_total_without_negative_dps() {
        frame(28, 500);
        frame(29, 510, undefined, { ended: true });
        compare(row("alpha").dps, "10/s");
        frame(29, 480, undefined, { ended: true });
        compare(row("alpha").total, 480);
        compare(row("alpha").dps, "-");
    }

    function test_new_operator_needs_a_measured_baseline() {
        frame(10, 100);
        frame(11, 110, 300);
        compare(row("alpha").dps, "10/s");
        compare(row("beta").dps, "-");
        frame(12, 120, 310);
        compare(row("alpha").dps, "10/s");
        compare(row("beta").dps, "10/s");
    }

    function test_explicit_zero_is_a_baseline() {
        frame(10, 100, 0);
        frame(11, 100, 300);
        compare(row("alpha").dps, "0/s");
        compare(row("beta").dps, "300/s");
        frame(12, 120, 310);
        compare(row("beta").dps, "155/s");
    }

    function test_only_the_missing_operator_restarts_its_window() {
        frame(10, 100, 50);
        frame(11, 140);
        frame(12, 140, 300);
        compare(row("alpha").dps, "20/s");
        compare(row("beta").dps, "-");
        frame(12.5, 140, 305);
        compare(row("beta").dps, "-");
        frame(13, 160, 310);
        compare(row("alpha").dps, "20/s");
        compare(row("beta").dps, "10/s");
    }

    function test_carried_settlement_is_never_a_baseline() {
        frame(28, 500);
        frame(29, 500, undefined, { ended: true, counters_carried_forward: true });
        compare(row("alpha").dps, "-");
        frame(30, 510, undefined, { ended: true });
        compare(row("alpha").dps, "-");
    }
}
