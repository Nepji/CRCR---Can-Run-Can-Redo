import QtQuick
import QtQuick.Controls.Basic

ApplicationWindow {
    id: window
    required property var crcr
    required property string file
    required property string problem
    property bool dark: Application.styleHints.colorScheme === Qt.ColorScheme.Dark

    width: 760
    height: 560
    minimumWidth: 420
    minimumHeight: 360
    visible: true
    // Never a file name: titles go to task bars and logs unescaped.
    title: crcr.text("gui_title")
    color: palette.window

    palette {
        window: window.dark ? "#131518" : "#F1ECE0"
        base: window.dark ? "#1B1E22" : "#FAF7F0"
        windowText: window.dark ? "#EDE8DC" : "#1A1916"
        text: window.dark ? "#EDE8DC" : "#1A1916"
        buttonText: window.dark ? "#EDE8DC" : "#1A1916"
        button: window.dark ? "#1B1E22" : "#FAF7F0"
        mid: window.dark ? "#A8A294" : "#5C574C"
        placeholderText: window.dark ? "#A8A294" : "#5C574C"
        highlight: window.dark ? "#86B6F2" : "#1D4F91"
        highlightedText: window.dark ? "#131518" : "#FFF8F0"
        brightText: window.dark ? "#FF8562" : "#A8321A"
    }

    onClosing: close => {
        close.accepted = false
        sheet.leave()
    }

    LaunchSheet {
        id: sheet
        anchors.fill: parent
        focus: true
        crcr: window.crcr
        file: window.file
        problem: window.problem
        onQuit: Qt.quit()
        onHideWindow: window.hide()
    }
}
