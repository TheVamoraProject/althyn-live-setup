import QtQuick
import Qt5Compat.GraphicalEffects

// Lucide icon, tinted. One stroke width everywhere (VamUI: lucide only).
Item {
    id: ic
    property string name: ""
    property color color: "#18181b"
    property int size: 18
    width: size; height: size
    Image {
        id: src
        anchors.fill: parent
        source: ic.name !== "" ? "assets/icons/" + ic.name + ".svg" : ""
        sourceSize: Qt.size(ic.size * 2, ic.size * 2)
        smooth: true
        visible: false
    }
    ColorOverlay { anchors.fill: src; source: src; color: ic.color }
}
