pragma ComponentBehavior: Bound
import QtQuick

// Rows "label: value" of a plan.
ListView {
    id: list
    interactive: false
    property var crcr
    property var plan: null
    // `open` is offered: its two limits are fixed (ADR 2.8).
    property bool openable: false
    model: openable ? [row("label_limits", word("limit_no_net")), row("label_mode", word("mode_once"))]
        : plan ? rows() : []

    function word(code, args) { return crcr.text(code, args || {}) }
    function row(label, value) { return word(label) + ": " + value }
    function path(value) { return crcr.shown(value, true) }
    function folder(from) { return from === "." ? plan.root : plan.root + "/" + from }
    function rows() {
        const limits = {"no-net": "limit_no_net", "no-share": "limit_no_share"}
        const list = [row("label_sandbox", path(plan.root)), row("label_folder", path(folder(plan.unit)))]
        for (const limit of plan.limits) {
            const name = limits[limit.name] ? word(limits[limit.name]) : crcr.shown(limit.name, false)
            const args = {folder: folder(limit.from)}
            if (limit.via !== null)
                args.tag = limit.via
            list.push(row("label_limits", name + ", " + word(limit.via === null ? "limit_from" : "limit_via", args)))
        }
        if (!plan.limits.length)
            list.push(row("label_limits", word("label_none")))
        const access = plan.access
        list.push(row("label_access", access ? [path(access.path), word(access.mode === "rw" ? "mode_rw" : "mode_ro"),
            path(access.inside)].join(", ") : word("label_none")))
        list.push(row("label_mode", word(plan.once ? "mode_once" : "mode_lasting")))
        return list
    }
    delegate: Text {
        required property string modelData
        required property int index
        width: list.width
        text: modelData
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        // A long folder name must not push access and mode (the last two rows) out of sight.
        maximumLineCount: index < list.count - 2 ? 2 : 1000
        elide: Text.ElideRight
        color: palette.windowText
        bottomPadding: 4
        Accessible.role: Accessible.StaticText
        Accessible.name: text
    }
}
