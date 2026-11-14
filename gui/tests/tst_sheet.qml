import QtQuick
import QtQuick.Window
import QtTest
import "../qml"

TestCase {
    id: test
    name: "Sheet"
    when: windowShown
    visible: true
    width: 760
    height: 560

    readonly property string markup: "<b>x</b><img src=y>"

    Component {
        id: fakeComponent
        QtObject {
            property var calls: []
            signal event(var json)
            signal finished()
            function plan(file, engine, once) { calls.push(["plan", file, engine, once]) }
            function start(file, engine, once, expect) { calls.push(["start", file, engine, once, expect]) }
            function open(file) { calls.push(["open", file]) }
            function engines() { calls.push(["engines"]) }
            function cancel() { calls.push(["cancel"]) }
            // Code and arguments, so that no test depends on wording.
            function text(code, args) { return code + (args && Object.keys(args).length ? JSON.stringify(args) : "") }
            function shown(value, isPath) { return value }
        }
    }
    Component {
        id: sheetComponent
        LaunchSheet { width: 760; height: 560 }
    }
    SignalSpy { id: quits; signalName: "quit" }
    SignalSpy { id: hides; signalName: "hideWindow" }

    function make(properties) {
        const crcr = createTemporaryObject(fakeComponent, test)
        const sheet = createTemporaryObject(sheetComponent, test,
            Object.assign({crcr: crcr, file: "/box/a b.sh"}, properties))
        quits.target = sheet
        hides.target = sheet
        quits.clear()
        hides.clear()
        return [sheet, crcr]
    }
    function plan(more) {
        return Object.assign({type: "plan", file: "/box/a%2525.sh", root: "/box", unit: ".", engine: "native",
            once: false, limits: [], access: null, expect: "E1", warnings: [{code: "clipboard", args: {}}]}, more)
    }
    function refused(code, args) { return {type: "refused", code: code, args: args || {}} }
    function walk(item, found) {
        found.push(item)
        for (const child of item.children)
            walk(child, found)
        return found
    }
    function named(sheet, name) { return walk(sheet, []).find(i => i.objectName === name) }
    function texts(sheet) { return walk(sheet, []).filter(i => i.visible && i.text !== undefined).map(i => i.text) }
    function has(sheet, part) { return texts(sheet).some(t => t.indexOf(part) >= 0) }
    function checkButtons(sheet, leave, primary, enabled) {
        compare(named(sheet, "leave").text, leave)
        const start = named(sheet, "primary")
        compare(start.visible ? start.text : "", primary)
        if (primary)
            compare(start.enabled, enabled)
    }

    function test_phases() {
        const [sheet, crcr] = make()
        compare(crcr.calls, [["plan", "/box/a b.sh", "", false]])
        compare(sheet.phase, "checking")
        checkButtons(sheet, "gui_cancel", "gui_start", false)
        verify(has(sheet, "gui_busy"))
        verify(named(sheet, "primary").Accessible.description.length > 0)
        crcr.event(plan())
        compare(sheet.phase, "ready")
        checkButtons(sheet, "gui_cancel", "gui_start", true)
        verify(has(sheet, "honest"))
        verify(!has(sheet, "honest_windows"))
        verify(has(sheet, "clipboard"))
        named(sheet, "primary").clicked()
        // The decoded `file` of the plan, not the typed name.
        compare(crcr.calls[1], ["start", "/box/a%25.sh", "", false, "E1"])
        compare(sheet.phase, "starting")
        checkButtons(sheet, "gui_cancel", "gui_start", false)
        verify(!named(sheet, "once").enabled)
        crcr.event(refused("busy"))
        compare(sheet.phase, "refused")
        checkButtons(sheet, "gui_close", "gui_start", true)
        verify(has(sheet, "gui_blocked") && has(sheet, "busy") && has(sheet, "honest"))
        named(sheet, "primary").clicked()
        crcr.event({type: "started", unit: ".", joined: false})
        compare(sheet.phase, "running")
        checkButtons(sheet, "gui_close", "", false)
        verify(has(sheet, "gui_running") && has(sheet, "honest"))
        verify(!has(sheet, "label_folder"))
        crcr.event({type: "exited", code: 0, hints: []})
        compare(sheet.phase, "ended")
        verify(has(sheet, "gui_ended") && has(sheet, "honest"))
        named(sheet, "leave").clicked()
        compare(quits.count, 1)
        compare(crcr.calls.length, 3)
    }

    function test_refused_after_started() {
        const [sheet, crcr] = make()
        crcr.event(plan())
        named(sheet, "primary").clicked()
        crcr.event({type: "started", unit: "."})
        crcr.event(Object.assign(refused("io_failed"), {text: "lost"}))
        compare(sheet.phase, "running")
        checkButtons(sheet, "gui_close", "", false)
        compare(named(sheet, "leave").Accessible.description, "gui_running")
        verify(sheet.notes.includes("lost") && !has(sheet, "gui_blocked"))
    }

    function test_refused_plan() {
        const [sheet, crcr] = make()
        crcr.event(Object.assign(refused("tags_missing"), {text: "as crcr says", cause: "raw cause"}))
        checkButtons(sheet, "gui_close", "gui_start", false)
        verify(has(sheet, "as crcr says") && has(sheet, "raw cause"))
        verify(named(sheet, "primary").Accessible.description.indexOf("as crcr says") >= 0)
    }

    function test_problem() {
        const [sheet, crcr] = make({problem: "gui_no_file", file: ""})
        compare(sheet.phase, "message")
        compare(crcr.calls, [])
        checkButtons(sheet, "gui_close", "", false)
        verify(has(sheet, "gui_no_file") && !has(sheet, "honest"))
    }

    function test_leaving() {
        let [sheet, crcr] = make()
        sheet.leave()
        compare(quits.count, 1)
        ;[sheet, crcr] = make()
        crcr.event(plan())
        named(sheet, "primary").clicked()
        sheet.leave()
        compare(crcr.calls[2], ["cancel"])
        compare([hides.count, quits.count], [1, 0])
        crcr.finished()
        compare(quits.count, 1)
        ;[sheet, crcr] = make()
        crcr.event(plan())
        named(sheet, "primary").clicked()
        sheet.leave()
        // `started` was on its way: the program goes on and the window's process ends.
        crcr.event({type: "started", unit: ".", joined: false})
        compare(quits.count, 1)
    }

    function test_plan_rows() {
        const [sheet, crcr] = make()
        crcr.event(plan({unit: "in", limits: [{name: "no-net", from: ".", via: null},
            {name: "no-share", from: "in", via: "quiet"}, {name: "new-limit", from: ".", via: null}],
            access: {path: "/data", mode: "ro", inside: "/mnt/data"}}))
        compare(named(sheet, "rows").model, [
            "label_sandbox: /box",
            "label_folder: /box/in",
            "label_limits: limit_no_net, limit_from{\"folder\":\"/box\"}",
            "label_limits: limit_no_share, limit_via{\"folder\":\"/box/in\",\"tag\":\"quiet\"}",
            "label_limits: new-limit, limit_from{\"folder\":\"/box\"}",
            "label_access: /data, mode_ro, /mnt/data",
            "label_mode: mode_lasting"])
        named(sheet, "once").clicked()
        compare(sheet.phase, "checking")
        compare(crcr.calls[1], ["plan", "/box/a b.sh", "", true])
        compare(named(sheet, "rows").model, [])
        crcr.event(plan({once: true, access: {path: "/data", mode: "rw", inside: "/mnt/data"}}))
        compare(named(sheet, "rows").model.slice(2), ["label_limits: label_none",
            "label_access: /data, mode_rw, /mnt/data", "label_mode: mode_once"])
    }

    function test_markup_and_plain_text() {
        const [sheet, crcr] = make()
        crcr.event(plan({file: markup, root: "/" + markup, engine: "wine",
            warnings: [{code: "w", args: {name: markup}}]}))
        crcr.event({type: "result", data: {engines: ["proton:" + markup]}})
        crcr.event(Object.assign(refused("x"), {text: markup}))
        for (const part of [named(sheet, "path"), named(sheet, "refusal")])
            compare(part.text, markup)
        verify(named(sheet, "rows").model[0].indexOf(markup) >= 0)
        const radio = walk(sheet, []).find(i => i.text === "proton:" + markup)
        compare(radio.contentItem.text, "proton:" + markup)
        verify(walk(sheet, []).some(i => i.textFormat !== undefined && i.text.indexOf("w{") === 0
            && i.text.indexOf(markup.slice(0, 8)) >= 0))
        plainOnly(sheet)
    }
    function plainOnly(sheet) {
        const all = walk(sheet, []).filter(i => i.textFormat !== undefined)
        verify(all.length > 5)
        for (const item of all)
            compare(item.textFormat, Text.PlainText, item.text)
    }
    function test_plain_text_in_every_phase() {
        const [sheet, crcr] = make()
        plainOnly(sheet)
        crcr.event(plan())
        plainOnly(sheet)
        named(sheet, "primary").clicked()
        plainOnly(sheet)
        crcr.event({type: "started", unit: "."})
        plainOnly(sheet)
        crcr.event({type: "exited"})
        plainOnly(sheet)
    }

    function radios(sheet) { return walk(sheet, []).filter(i => i.visible && i.objectName === "engine") }

    function test_engines() {
        let [sheet, crcr] = make()
        crcr.event(plan({engine: "proton:A"}))
        compare(crcr.calls[1], ["engines"])
        compare(sheet.phase, "checking")
        verify(!named(sheet, "once").enabled)
        crcr.event({type: "result", data: {engines: ["wine", "proton:A"]}})
        compare(sheet.phase, "ready")
        compare(radios(sheet).map(r => r.text), ["gui_engine_folder{\"engine\":\"proton:A\"}", "wine", "proton:A"])
        verify(radios(sheet)[0].checked)
        verify(has(sheet, "engine_same") && has(sheet, "honest_windows"))
        radios(sheet)[1].clicked()
        compare(crcr.calls[2], ["plan", "/box/a b.sh", "wine", false])
        crcr.event(plan({engine: "wine"}))
        compare(crcr.calls.length, 3)
        verify(radios(sheet)[1].checked)
        compare(radios(sheet)[0].text, "gui_engine_folder{\"engine\":\"proton:A\"}")
        named(sheet, "primary").clicked()
        compare(crcr.calls[3], ["start", "/box/a%25.sh", "wine", false, "E1"])

        for (const one of [[refused("engine_choice", {names: "a, b"}), "proton"],
                           [refused("engine_missing", {engine: "proton:Gone"}), "proton:Gone"],
                           [refused("engine_wrong", {engine: "proton:B"}), "proton:B"]]) {
            [sheet, crcr] = make()
            crcr.event(one[0])
            // A failed list leaves the folder's button.
            crcr.event(refused("io_failed"))
            compare(sheet.phase, "refused")
            compare(radios(sheet).map(r => r.text), ["gui_engine_folder{\"engine\":\"" + one[1] + "\"}"])
            verify(has(sheet, "honest_windows"))
        }
        ;[sheet, crcr] = make()
        crcr.event(plan())
        compare(radios(sheet), [])
        verify(has(sheet, "native"))
        compare(crcr.calls.length, 1)
    }

    function test_open() {
        for (const answer of [refused("not_in_sandbox"), refused("engine_wrong", {engine: "native"})]) {
            const [sheet, crcr] = make()
            crcr.event(answer)
            checkButtons(sheet, "gui_close", "gui_open", true)
            compare(named(sheet, "rows").model, ["label_limits: limit_no_net", "label_mode: mode_once"])
            verify(has(sheet, "clipboard"))
            named(sheet, "primary").clicked()
            compare(crcr.calls[1], ["open", "/box/a b.sh"])
            crcr.event(refused("not_built"))
            verify(has(sheet, "not_built"))
            checkButtons(sheet, "gui_close", "gui_open", true)
        }
        const [sheet, crcr] = make()
        crcr.event(refused("engine_wrong", {engine: "proton:B"}))
        crcr.event(refused("io_failed"))
        checkButtons(sheet, "gui_close", "gui_start", false)
    }

    function test_notes() {
        const [sheet, crcr] = make()
        crcr.event(plan({warnings: [{code: "clipboard", args: {}}, {code: "no_names", args: {reason: "r"}}]}))
        named(sheet, "primary").clicked()
        crcr.event({type: "warning", code: "clipboard", args: {}, text: "clipboard"})
        crcr.event({type: "started", unit: "."})
        crcr.event({type: "exited", hints: [{code: "hint_possible", args: {}}]})
        crcr.event({type: "warning", code: "unheard_of", args: {}, text: "its own text"})
        compare(sheet.notes, ["clipboard", "no_names{\"reason\":\"r\"}", "its own text"])
    }

    function test_plan_changed() {
        const [sheet, crcr] = make()
        crcr.event(plan({unit: "in"}))
        named(sheet, "primary").clicked()
        crcr.event(refused("plan_changed"))
        compare(sheet.phase, "refused")
        compare(named(sheet, "rows").model, [])
        checkButtons(sheet, "gui_close", "gui_replan", true)
        named(sheet, "primary").clicked()
        compare(sheet.phase, "checking")
        compare(crcr.calls.length, 3)
        compare(crcr.calls[2], ["plan", "/box/a b.sh", "", false])
        crcr.event(plan({expect: "E2"}))
        checkButtons(sheet, "gui_cancel", "gui_start", true)
        compare(crcr.calls.length, 3)
        named(sheet, "primary").clicked()
        compare(crcr.calls[3], ["start", "/box/a%25.sh", "", false, "E2"])
    }

    function test_keys() {
        const [sheet, crcr] = make()
        // The first focus is the path, not Start.
        tryVerify(() => named(sheet, "pathBox").activeFocus)
        const window = sheet.Window
        crcr.event(plan({engine: "wine", warnings: []}))
        crcr.event({type: "result", data: {engines: ["wine"]}})
        const order = []
        for (let i = 0; i < 7; ++i) {
            keyClick(Qt.Key_Tab)
            order.push(window.activeFocusItem.objectName)
        }
        compare(order, ["engine", "engine", "once", "note", "leave", "primary", "pathBox"])
        for (const item of walk(sheet, []).filter(i => i.visible && i.activeFocusOnTab))
            verify(item.Accessible.name.length > 0, item.objectName)
        verify(named(sheet, "once").Accessible.description.length > 0)
        verify(radios(sheet)[0].Accessible.description.length > 0)
        named(sheet, "once").forceActiveFocus()
        keyClick(Qt.Key_Space)
        compare(crcr.calls[2], ["plan", "/box/a b.sh", "", true])
        verify(named(sheet, "once").activeFocus)
        crcr.event(refused("busy"))
        tryVerify(() => named(sheet, "refusal").activeFocus)
        crcr.event(plan())
        named(sheet, "primary").clicked()
        crcr.event({type: "started", unit: "."})
        tryVerify(() => named(sheet, "leave").activeFocus)
        named(sheet, "pathBox").forceActiveFocus()
        crcr.event({type: "exited"})
        tryVerify(() => named(sheet, "leave").activeFocus)
        keyClick(Qt.Key_Escape)
        compare(quits.count, 1)
    }
}
