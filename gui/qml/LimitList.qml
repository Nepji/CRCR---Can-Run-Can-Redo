import QtQuick

ListView {
    delegate: Text {
        required property string modelData
        text: modelData
        textFormat: Text.PlainText
    }
}
