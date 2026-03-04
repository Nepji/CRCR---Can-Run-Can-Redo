import QtQuick
import QtTest
import "../qml"

TestCase {
    name: "PlainText"
    when: windowShown

    LimitList {
        id: list
        width: 200
        height: 100
        model: ["<b>x</b><img src=y>"]
    }

    function test_markup_is_shown_literally() {
        tryVerify(() => list.itemAtIndex(0) !== null)
        compare(list.itemAtIndex(0).textFormat, Text.PlainText)
    }
}
