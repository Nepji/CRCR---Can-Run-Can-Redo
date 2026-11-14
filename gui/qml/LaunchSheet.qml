pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

// Shows what `crcr` answers and sends what the user asked for; decides nothing about the sandbox.
FocusScope {
    id: sheet
    required property var crcr
    property string file
    property string problem
    signal quit(); signal hideWindow()

    readonly property string phase: listing ? "checking" : step; property string step: problem ? "message" : "checking"
    property bool listing: false; property bool leaving: false
    property var plan: null; property var refusal: null
    property var notes: []
    property string engine: ""; property string folderEngine: ""
    property var engineList: null; property bool windows: false
    property bool once: false; property bool openable: false

    readonly property bool choosable: !listing && ["checking", "ready", "refused"].includes(step)
    readonly property bool hasChoice: ["checking", "ready", "refused", "starting"].includes(phase)
    readonly property bool stale: phase === "refused" && !!refusal && refusal.code === "plan_changed"
    readonly property bool canStart: (phase === "ready" || phase === "refused") && (plan !== null || openable || stale)
    readonly property string refusalText: refusal ? (refusal.text !== undefined ? refusal.text : word(refusal.code, refusal.args)) : ""
    readonly property string status: ({checking: "gui_busy", starting: "gui_busy", running: "gui_running",
        ended: "gui_ended", refused: "gui_blocked"})[phase] || ""

    function word(code, args) { return crcr.text(code, args || {}) }
    // `%XX` as `crcr` writes it; null if the bytes are not UTF-8.
    function decoded(value) {
        try {
            return decodeURIComponent(value)
        } catch (error) {
            return null
        }
    }
    function path(value) { return crcr.shown(value, true) }
    function addNote(text) {
        if (!notes.includes(text))
            notes = notes.concat([text])
    }
    function replan() {
        plan = null
        refusal = null
        openable = false
        notes = [word("clipboard")]
        step = "checking"
        crcr.plan(file, engine, once)
    }
    function start() {
        if (stale) {
            replan()
            return
        }
        refusal = null
        if (openable) {
            step = "starting"
            crcr.open(file)
            return
        }
        const resolved = decoded(plan.file)
        if (resolved === null) {
            refusal = {code: "gui_bad_name", args: {}}
            step = "refused"
            return
        }
        step = "starting"
        crcr.start(resolved, engine, once, plan.expect)
    }
    function leave() {
        if (step !== "starting") {
            quit()
            return
        }
        leaving = true
        crcr.cancel()
        hideWindow()
    }

    function answered(json) {
        if (listing) {
            engineList = json.type === "result" ? json.data.engines : []
            listing = false
            return
        }
        const planning = step === "checking"
        const code = json.type === "refused" ? json.code : ""
        const named = code ? json.args.engine : json.engine
        if (json.type === "plan") {
            plan = json
            for (const warning of json.warnings)
                addNote(word(warning.code, warning.args))
            step = "ready"
        } else {
            refusal = json
            // The shown rows are no longer true; a new plan needs its own click.
            if (code === "plan_changed")
                plan = null
            openable = openable || (planning && (code === "not_in_sandbox" || (code === "engine_wrong" && named === "native")))
            step = "refused"
        }
        windows = windows || code === "engine_choice"
            || (["plan", "engine_missing", "engine_wrong"].includes(code || json.type) && named !== "native")
        if (planning && engine === "" && windows)
            folderEngine = code === "engine_choice" ? "proton" : named || folderEngine
        if (windows && engineList === null) {
            listing = true
            crcr.engines()
        }
    }

    Connections {
        target: sheet.crcr
        function onEvent(json) {
            if (json.type === "warning") {
                sheet.addNote(json.text !== undefined ? json.text : sheet.word(json.code, json.args))
            } else if (json.type === "started") {
                sheet.step = "running"
                if (sheet.leaving)
                    sheet.quit()
            } else if (json.type === "refused" && sheet.step === "running") {
                // The client is gone; the program may still run, so no second Start.
                sheet.addNote(json.text !== undefined ? json.text : sheet.word(json.code, json.args))
            } else if (json.type === "exited") {
                sheet.step = "ended"
            } else if (["plan", "result", "refused"].includes(json.type)) {
                sheet.answered(json)
            }
        }
        function onFinished() {
            if (sheet.leaving)
                sheet.quit()
        }
    }

    Component.onCompleted: {
        if (!problem)
            replan()
        Qt.callLater(() => (problem ? leaveButton : pathBox).forceActiveFocus())
    }
    onPhaseChanged: {
        if (phase === "refused")
            Qt.callLater(() => refusalBox.forceActiveFocus())
        else if (phase === "running" || phase === "ended")
            Qt.callLater(() => leaveButton.forceActiveFocus())
    }
    Shortcut { sequence: "Escape"; onActivated: sheet.leave() }

    // Keeps the focused item in sight.
    readonly property Item focused: Window.activeFocusItem
    onFocusedChanged: Qt.callLater(reveal)
    function reveal() {
        let item = focused
        while (item && item !== body)
            item = item.parent
        if (!item)
            return
        const top = focused.mapToItem(body, 0, 0).y
        const bottom = top + focused.height
        if (top < scroll.contentY)
            scroll.contentY = top
        else if (bottom > scroll.contentY + scroll.height)
            scroll.contentY = Math.min(top, bottom - scroll.height)
    }

    FontMetrics { id: usual }

    component Words: Text {
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        color: palette.windowText
        Layout.fillWidth: true; Layout.preferredWidth: 1
    }
    component Heading: Words {
        font.bold: true
    }
    component Ring: Rectangle {
        anchors.fill: parent
        color: "transparent"
        border { width: parent && parent.activeFocus ? 3 : 0; color: palette.highlight }
    }
    // Read only, so that a command in it can be selected and copied.
    component Copyable: TextEdit {
        textFormat: TextEdit.PlainText
        wrapMode: TextEdit.Wrap
        readOnly: true; selectByMouse: true; selectByKeyboard: true
        activeFocusOnTab: true
        color: palette.windowText; selectionColor: palette.highlight; selectedTextColor: palette.highlightedText
        padding: 4
        Layout.fillWidth: true; Layout.preferredWidth: 1
        Accessible.name: text
        Ring {}
    }
    component Choice: Words {
        required property var control
        leftPadding: control.indicator.width + control.spacing
        verticalAlignment: Text.AlignVCenter
        text: control.text
    }
    component Action: Button {
        id: action
        property bool primary: false
        padding: 8; horizontalPadding: 16
        opacity: enabled ? 1 : 0.5
        Accessible.name: text
        contentItem: Words {
            text: action.text
            color: action.primary ? palette.window : palette.windowText
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.NoWrap
        }
        background: Rectangle {
            color: action.primary ? palette.windowText : palette.base
            border { width: action.activeFocus ? 3 : 1; color: action.activeFocus ? palette.highlight : palette.windowText }
        }
    }

    Flickable {
        id: scroll
        anchors { left: parent.left; right: parent.right; top: parent.top; bottom: footer.top; margins: 16; bottomMargin: 8 }
        clip: true
        contentWidth: width
        contentHeight: body.implicitHeight
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: ScrollBar {
            policy: scroll.contentHeight > scroll.height ? ScrollBar.AlwaysOn : ScrollBar.AlwaysOff
        }

        GridLayout {
            id: body
            width: scroll.width - 12
            columns: sheet.width >= 720 ? 2 : 1
            columnSpacing: 20
            rowSpacing: 12

            ColumnLayout {
                Layout.columnSpan: body.columns; Layout.fillWidth: true
                Heading {
                    text: sheet.word("gui_title")
                    font.pointSize: usual.font.pointSize * 1.4
                }
                Heading { visible: !sheet.problem; text: sheet.word("gui_file") }
                // At most four lines; the end of the name, with its extension, is in sight first.
                Flickable {
                    id: pathBox
                    objectName: "pathBox"
                    visible: !sheet.problem
                    Layout.fillWidth: true
                    Layout.preferredHeight: Math.min(pathText.implicitHeight, 4 * metrics.height + 8,
                        Math.max(2 * metrics.height + 8, sheet.height / 4))
                    contentWidth: width; contentHeight: pathText.implicitHeight
                    clip: true; boundsBehavior: Flickable.StopAtBounds
                    activeFocusOnTab: true
                    Accessible.role: Accessible.StaticText; Accessible.name: pathText.text
                    ScrollBar.vertical: ScrollBar {
                        policy: pathBox.contentHeight > pathBox.height ? ScrollBar.AlwaysOn : ScrollBar.AlwaysOff
                    }
                    function scrollTo(y) { contentY = Math.max(0, Math.min(y, contentHeight - height)) }
                    onContentHeightChanged: scrollTo(contentHeight)
                    onHeightChanged: scrollTo(contentHeight)
                    Keys.onUpPressed: scrollTo(contentY - metrics.height)
                    Keys.onDownPressed: scrollTo(contentY + metrics.height)
                    FontMetrics { id: metrics; font: pathText.font }
                    Words {
                        id: pathText
                        objectName: "path"
                        width: pathBox.width - 12
                        padding: 4
                        wrapMode: Text.WrapAnywhere
                        text: sheet.plan ? sheet.path(sheet.plan.file) : sheet.crcr.shown(sheet.file, false)
                    }
                    Rectangle {
                        parent: pathBox
                        anchors.fill: parent
                        color: "transparent"
                        border { width: pathBox.activeFocus ? 3 : 1; color: pathBox.activeFocus ? palette.highlight : palette.mid }
                    }
                }
            }

            ColumnLayout {
                visible: !sheet.problem && (sheet.hasChoice && (sheet.windows || sheet.plan !== null))
                Layout.alignment: Qt.AlignTop; Layout.fillWidth: true
                Layout.preferredWidth: body.columns === 2 ? 300 : body.width
                Layout.maximumWidth: body.columns === 2 ? 300 : body.width

                Heading { text: sheet.word("label_engine") }
                Words { visible: !sheet.windows; text: "native" }
                Repeater {
                    model: sheet.windows ? [""].concat(sheet.engineList || []) : []
                    RadioButton {
                        id: radio
                        required property string modelData; objectName: "engine"
                        Layout.fillWidth: true; Layout.preferredWidth: 1
                        enabled: sheet.choosable; checked: sheet.engine === modelData
                        text: modelData ? sheet.crcr.shown(modelData, false)
                            : sheet.word("gui_engine_folder", {engine: sheet.folderEngine})
                        contentItem: Choice { control: radio }
                        Accessible.name: text; Accessible.description: sheet.word("label_engine")
                        Ring {}
                        onClicked: {
                            if (sheet.engine !== modelData) {
                                sheet.engine = modelData
                                sheet.replan()
                            }
                        }
                    }
                }
                Words {
                    visible: sheet.windows
                    text: sheet.word("engine_same")
                    color: palette.placeholderText
                }
                CheckBox {
                    id: onceBox
                    objectName: "once"; Layout.fillWidth: true; Layout.preferredWidth: 1
                    enabled: sheet.choosable; checked: sheet.once
                    text: sheet.word("gui_once")
                    contentItem: Choice { control: onceBox }
                    Accessible.name: text; Accessible.description: sheet.word("label_mode")
                    Ring {}
                    onClicked: {
                        sheet.once = !sheet.once
                        sheet.replan()
                    }
                }
            }

            ColumnLayout {
                Layout.alignment: Qt.AlignTop; Layout.fillWidth: true
                Layout.preferredWidth: body.width

                Heading {
                    visible: sheet.status !== ""
                    text: sheet.status ? sheet.word(sheet.status) : ""
                    color: sheet.phase === "refused" ? palette.brightText : palette.windowText
                }
                Words { visible: sheet.problem !== ""; text: sheet.problem ? sheet.word(sheet.problem) : "" }
                Copyable {
                    id: refusalBox; objectName: "refusal"
                    visible: sheet.phase === "refused"
                    text: sheet.refusalText
                }
                Copyable {
                    objectName: "cause"
                    visible: sheet.phase === "refused" && !!sheet.refusal && !!sheet.refusal.cause
                    text: visible ? sheet.crcr.shown(sheet.refusal.cause, false) : ""
                }
                LimitList {
                    id: rowList
                    objectName: "rows"
                    visible: sheet.hasChoice
                    Layout.fillWidth: true
                    Layout.preferredHeight: contentHeight
                    crcr: sheet.crcr
                    plan: sheet.plan
                    openable: sheet.openable
                }
                Heading { visible: noteList.count > 0; text: sheet.word("gui_warnings") }
                Repeater {
                    id: noteList
                    model: sheet.phase === "checking" || sheet.problem ? [] : sheet.notes
                    Copyable {
                        required property string modelData; objectName: "note"
                        text: modelData
                    }
                }
            }

            ColumnLayout {
                visible: !sheet.problem
                Layout.columnSpan: body.columns; Layout.fillWidth: true
                Rectangle { Layout.fillWidth: true; implicitHeight: 2; color: palette.windowText }
                Words { text: sheet.word("honest") }
                Words { visible: sheet.windows; text: sheet.word("honest_windows") }
            }
        }
    }

    Flow {
        id: footer
        objectName: "footer"
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 16 }
        spacing: 12
        Action {
            id: leaveButton
            objectName: "leave"
            text: sheet.word(["checking", "ready", "starting"].includes(sheet.phase) ? "gui_cancel" : "gui_close")
            Accessible.description: sheet.status ? sheet.word(sheet.status) : ""
            onClicked: sheet.leave()
        }
        Action {
            objectName: "primary"
            primary: true
            visible: sheet.hasChoice
            enabled: sheet.canStart
            text: sheet.word(sheet.openable ? "gui_open" : sheet.stale ? "gui_replan" : "gui_start")
            Accessible.description: enabled ? "" : sheet.refusalText || (sheet.status ? sheet.word(sheet.status) : "")
            onClicked: sheet.start()
        }
    }
}
