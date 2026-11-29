// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import app.noddy

// Pairing a phone or another computer: a QR code to scan (refreshed
// automatically), nearby pairing with a 6-digit code check, pasting another
// computer's pairing link (a computer has no camera to scan with), and the
// outcome. While `running`, this PC is in pairing mode.
Item {
    id: panel
    property bool running: false
    // Show "Cancel" (in a dialog) or not (first run).
    property bool cancellable: true
    property bool compact: false
    signal finished
    signal cancelled

    property bool showNearby: false
    // Pairing with another computer by pasting its link.
    property bool showLink: false
    property bool linkCopied: false
    property bool codeCopied: false
    readonly property string state_: Pairing.state

    implicitHeight: content.implicitHeight

    onRunningChanged: {
        showNearby = false
        showLink = false
        if (running && state_ !== "comparing" && state_ !== "confirmed" && state_ !== "connecting")
            Pairing.start()
        else if (!running)
            stopHosting()
    }
    Component.onCompleted: {
        if (running && state_ !== "comparing" && state_ !== "confirmed" && state_ !== "connecting")
            Pairing.start()
    }
    Component.onDestruction: stopHosting()

    // Left with its code still showing: the PC stops waiting to be paired.
    function stopHosting() {
        if (state_ === "hosting")
            Pairing.cancel()
    }

    // Leave the success message up briefly, then close.
    Timer {
        interval: 1400
        running: panel.state_ === "paired" && panel.running
        onTriggered: panel.finished()
    }

    // Seconds left on the current code, for the "refreshes in" hint.
    property int secondsLeft: 0
    Timer {
        interval: 1000
        repeat: true
        triggeredOnStart: true
        running: panel.running && panel.state_ === "hosting"
        onTriggered: panel.secondsLeft = Math.max(0, Math.round((Pairing.expiresAt - Date.now()) / 1000))
    }

    Column {
        id: content
        width: parent.width
        spacing: panel.compact ? 10 : 14

        // ---- Header ----
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            role: "displaySmall"
            size: 24
            wrapMode: Text.WordWrap
            visible: !panel.compact || panel.state_ === "comparing" || panel.state_ === "paired" || panel.state_ === "failed" || panel.showNearby || panel.showLink
            text: {
                switch (panel.state_) {
                case "comparing": return qsTr("Check the code")
                case "paired": return qsTr("Paired")
                case "failed": return qsTr("Pairing didn't work")
                default:
                    if (panel.showLink) return qsTr("Pair a computer")
                    return panel.showNearby ? qsTr("Pair nearby") : qsTr("Scan with your phone")
                }
            }
        }

        // ---- QR code ----
        Column {
            width: parent.width
            spacing: 12
            visible: !panel.compact && (panel.state_ === "hosting" || panel.state_ === "starting" || panel.state_ === "idle") && !panel.showNearby && !panel.showLink

            Item {
                anchors.horizontalCenter: parent.horizontalCenter
                width: 216; height: 216
                QrCode {
                    anchors.fill: parent
                    visible: panel.state_ === "hosting"
                    path: Pairing.qrPath
                    modules: Pairing.qrSize
                    Accessible.role: Accessible.Graphic
                    Accessible.name: qsTr("Pairing QR code")
                }
                Spinner {
                    anchors.centerIn: parent
                    visible: panel.state_ !== "hosting"
                    width: 28; height: 28
                }
            }
            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 14
                Repeater {
                    model: [qsTr("Install Noddy"), qsTr("Tap “Pair with PC”"), qsTr("Scan this code")]
                    delegate: Row {
                        required property int index
                        required property string modelData
                        spacing: 6
                        Rectangle {
                            width: 20; height: 20; radius: Theme.graphite ? Theme.radiusXs : 10
                            color: Theme.graphite ? "transparent" : Theme.secondaryContainer
                            border.width: Theme.graphite ? 1 : 0
                            border.color: Theme.outlineVariant
                            Txt { anchors.centerIn: parent; text: index + 1; role: "caption"; weight: 700 }
                        }
                        Txt { anchors.verticalCenter: parent.verticalCenter; text: modelData; role: "bodySmall"; muted: true }
                    }
                }
            }
            Txt {
                anchors.horizontalCenter: parent.horizontalCenter
                role: "caption"
                muted: true
                visible: panel.state_ === "hosting"
                text: qsTr("Code refreshes in %1:%2 · Works on this network")
                      .arg(Math.floor(panel.secondsLeft / 60)).arg(("0" + panel.secondsLeft % 60).slice(-2))
            }
            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 8
                Button {
                    variant: "tonal"
                    size: "sm"
                    iconPath: Icons.wifi
                    text: qsTr("Pair nearby instead")
                    onClicked: panel.showNearby = true
                }
                Button {
                    variant: "tonal"
                    size: "sm"
                    iconPath: Icons.desktop
                    text: qsTr("Pair a computer")
                    onClicked: panel.showLink = true
                }
            }
        }

        // ---- Compact horizontal QR layout (used in Walkthrough Step 4) ----
        Row {
            width: parent.width
            spacing: 24
            visible: panel.compact && (panel.state_ === "hosting" || panel.state_ === "starting" || panel.state_ === "idle") && !panel.showNearby

            Item {
                width: 164; height: 164
                anchors.verticalCenter: parent.verticalCenter
                QrCode {
                    anchors.fill: parent
                    visible: panel.state_ === "hosting"
                    path: Pairing.qrPath
                    modules: Pairing.qrSize
                    Accessible.role: Accessible.Graphic
                    Accessible.name: qsTr("Pairing QR code")
                }
                Spinner {
                    anchors.centerIn: parent
                    visible: panel.state_ !== "hosting"
                    width: 28; height: 28
                }
            }

            Column {
                width: Math.max(180, parent.width - 188)
                anchors.verticalCenter: parent.verticalCenter
                spacing: 10

                Txt {
                    width: parent.width
                    role: "title"
                    text: qsTr("Scan with your phone")
                }

                Column {
                    width: parent.width
                    spacing: 6
                    Repeater {
                        model: [qsTr("Open Noddy on your phone"), qsTr("Tap “Pair with PC”"), qsTr("Scan this QR code")]
                        delegate: Row {
                            required property int index
                            required property string modelData
                            spacing: 8
                            Rectangle {
                                width: 20; height: 20; radius: Theme.graphite ? Theme.radiusXs : 10
                                color: Theme.graphite ? "transparent" : Theme.secondaryContainer
                                border.width: Theme.graphite ? 1 : 0
                                border.color: Theme.outlineVariant
                                Txt { anchors.centerIn: parent; text: index + 1; role: "caption"; weight: 700 }
                            }
                            Txt { anchors.verticalCenter: parent.verticalCenter; text: modelData; role: "bodySmall"; muted: true }
                        }
                    }
                }

                Txt {
                    width: parent.width
                    role: "caption"
                    muted: true
                    visible: panel.state_ === "hosting"
                    text: qsTr("Code refreshes in %1:%2 · Works on this network")
                          .arg(Math.floor(panel.secondsLeft / 60)).arg(("0" + panel.secondsLeft % 60).slice(-2))
                }

                Button {
                    variant: "tonal"
                    size: "sm"
                    iconPath: Icons.wifi
                    text: qsTr("Pair nearby instead")
                    onClicked: panel.showNearby = true
                }
            }
        }

        // ---- Nearby devices ----
        Column {
            width: parent.width
            spacing: 10
            visible: panel.showNearby && (panel.state_ === "hosting" || panel.state_ === "starting")

            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                role: "body"
                muted: true
                text: qsTr("On your phone, open Noddy and choose “Pair nearby”. It shows up here.")
            }
            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                role: "bodySmall"
                muted: true
                text: qsTr("Pairing another computer? Open Noddy's pairing screen on it too.")
            }
            Repeater {
                model: Pairing.nearby
                delegate: Rectangle {
                    required property var modelData
                    width: parent.width
                    height: 56
                    radius: Theme.radiusMd
                    color: Theme.tileColor
                    border.width: Theme.graphite ? 1 : 0
                    border.color: Theme.outlineVariant
                    Avatar {
                        id: deviceIcon
                        anchors.left: parent.left; anchors.leftMargin: 12
                        anchors.verticalCenter: parent.verticalCenter
                        // A device nearby may be a phone or a computer; its kind isn't known before pairing.
                        iconPath: Icons.wifi
                    }
                    Txt {
                        anchors.left: deviceIcon.right; anchors.leftMargin: 12
                        anchors.right: pairButton.left; anchors.rightMargin: 12
                        anchors.verticalCenter: parent.verticalCenter
                        text: modelData.name
                        role: "title"
                    }
                    Button {
                        id: pairButton
                        anchors.right: parent.right; anchors.rightMargin: 10
                        anchors.verticalCenter: parent.verticalCenter
                        size: "sm"
                        text: qsTr("Pair")
                        onClicked: Pairing.pairNearby(modelData.id)
                    }
                }
            }
            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 8
                visible: Pairing.nearby.length === 0
                Spinner { width: 16; height: 16; anchors.verticalCenter: parent.verticalCenter }
                Txt { text: qsTr("Looking for devices…"); role: "bodySmall"; muted: true }
            }
            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                variant: "text"
                size: "sm"
                text: qsTr("Show the QR code")
                onClicked: panel.showNearby = false
            }
        }

        // ---- Another computer: paste its link, or copy this one's ----
        Column {
            width: parent.width
            spacing: 12
            visible: panel.showLink && (panel.state_ === "hosting" || panel.state_ === "starting")

            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                role: "body"
                muted: true
                text: qsTr("Open Noddy's pairing screen on the other computer and choose “Pair a computer”. Paste its link or type its internet code here, or send it yours.")
            }

            // ---- This computer's internet code, for a computer on another network ----
            Rectangle {
                width: parent.width
                height: internetColumn.implicitHeight + 24
                radius: Theme.radiusMd
                color: Theme.graphite ? "transparent" : Theme.surfaceContainerHigh
                border.width: Theme.graphite ? 1 : 0
                border.color: Theme.outlineVariant

                Column {
                    id: internetColumn
                    anchors.left: parent.left; anchors.right: parent.right
                    anchors.margins: 12
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 8

                    Txt {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        role: "label"
                        muted: true
                        text: qsTr("Over the internet")
                    }
                    Txt {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        visible: Pairing.internet === "on" && Pairing.internetCode.length > 0
                        role: "code"
                        size: 26
                        weight: 700
                        text: Pairing.internetCode
                        Accessible.name: qsTr("This computer's internet code: %1").arg(Pairing.internetCode)
                    }
                    Txt {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.WordWrap
                        role: "bodySmall"
                        muted: true
                        text: {
                            if (Pairing.internet === "off")
                                return qsTr("To pair with a computer on another network, anywhere in the world, turn on Connect over the internet in Settings on both computers.")
                            if (Pairing.internet === "restart")
                                return qsTr("Restart Noddy to finish turning on Connect over the internet. The other computer needs it on too.")
                            if (Pairing.internetCode.length === 0)
                                return qsTr("Getting a code…")
                            return qsTr("Send this code to the other computer's owner. They type it above on their pairing screen. It works while this screen is open, for up to 5 minutes, and they need Connect over the internet on too.")
                        }
                    }
                    // Copies the code: the field is only a vehicle for the clipboard.
                    TextInput {
                        id: ownCode
                        visible: false
                        readOnly: true
                        text: Pairing.internetCode
                    }
                    Button {
                        anchors.horizontalCenter: parent.horizontalCenter
                        visible: Pairing.internet === "on" && Pairing.internetCode.length > 0
                        variant: "tonal"
                        size: "sm"
                        iconPath: panel.codeCopied ? Icons.check : Icons.copy
                        text: panel.codeCopied ? qsTr("Copied") : qsTr("Copy code")
                        onClicked: {
                            ownCode.selectAll()
                            ownCode.copy()
                            panel.codeCopied = true
                            codeCopiedReset.restart()
                        }
                    }
                    Timer {
                        id: codeCopiedReset
                        interval: 2000
                        onTriggered: panel.codeCopied = false
                    }
                }
            }

            Rectangle {
                width: parent.width
                height: 40
                radius: Theme.graphite ? Theme.radiusSm : height / 2
                color: Theme.graphite ? "transparent" : Theme.surfaceContainerHighest
                border.width: linkInput.activeFocus ? 2 : (Theme.graphite ? 1 : 0)
                border.color: linkInput.activeFocus ? Theme.primary : Theme.outlineVariant
                TextInput {
                    id: linkInput
                    anchors.left: parent.left
                    anchors.leftMargin: 16
                    anchors.right: parent.right
                    anchors.rightMargin: 16
                    anchors.verticalCenter: parent.verticalCenter
                    font.family: Theme.fontUi
                    font.pixelSize: 14
                    color: Theme.surfaceContent
                    selectionColor: Theme.primaryContainer
                    selectedTextColor: Theme.primaryContainerContent
                    clip: true
                    inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase
                    Accessible.name: qsTr("The other computer's pairing link or internet code")
                    Keys.onReturnPressed: if (text.trim().length > 0) Pairing.pairLink(text)
                }
                Txt {
                    anchors.left: parent.left
                    anchors.leftMargin: 16
                    anchors.verticalCenter: parent.verticalCenter
                    visible: linkInput.text.length === 0
                    text: qsTr("noddy://pair?…  or  1234-5678-9012")
                    role: "bodySmall"
                    muted: true
                }
            }

            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 8
                Button {
                    variant: "tonal"
                    size: "sm"
                    iconPath: Icons.clipboard
                    text: qsTr("Paste")
                    onClicked: linkInput.paste()
                }
                Button {
                    size: "sm"
                    text: qsTr("Pair")
                    enabled: linkInput.text.trim().length > 0
                    onClicked: Pairing.pairLink(linkInput.text)
                }
            }

            // Copies this computer's own link: the field is only a vehicle for the clipboard.
            TextInput {
                id: ownLink
                visible: false
                readOnly: true
                text: Pairing.link
            }
            Timer {
                id: copiedReset
                interval: 2000
                onTriggered: panel.linkCopied = false
            }
            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                variant: "outline"
                size: "sm"
                iconPath: panel.linkCopied ? Icons.check : Icons.copy
                text: panel.linkCopied ? qsTr("Copied") : qsTr("Copy this computer's link")
                enabled: Pairing.link.length > 0
                onClicked: {
                    ownLink.selectAll()
                    ownLink.copy()
                    panel.linkCopied = true
                    copiedReset.restart()
                }
            }

            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                variant: "text"
                size: "sm"
                text: qsTr("Show the QR code")
                onClicked: panel.showLink = false
            }
        }

        // ---- Working ----
        Row {
            anchors.horizontalCenter: parent.horizontalCenter
            spacing: 10
            visible: panel.state_ === "connecting" || panel.state_ === "confirmed"
            Spinner { width: 18; height: 18; anchors.verticalCenter: parent.verticalCenter }
            Txt {
                anchors.verticalCenter: parent.verticalCenter
                role: "body"
                text: panel.state_ === "connecting"
                      ? qsTr("Connecting to %1…").arg(Pairing.peerName)
                      : qsTr("Waiting for %1…").arg(Pairing.peerName)
            }
        }

        // ---- Code check ----
        Column {
            width: parent.width
            spacing: 16
            visible: panel.state_ === "comparing" || panel.state_ === "confirmed"
            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                role: "body"
                muted: true
                text: qsTr("Make sure %1 shows the same code. This keeps anyone else from pairing in between.")
                      .arg(Pairing.peerName.length > 0 ? Pairing.peerName : qsTr("your phone"))
            }
            CodeDigits { anchors.horizontalCenter: parent.horizontalCenter; code: Pairing.code }
            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: 10
                visible: panel.state_ === "comparing"
                Button { variant: "outline"; text: qsTr("They don't match"); onClicked: Pairing.confirm(false) }
                Button { text: qsTr("Codes match"); onClicked: Pairing.confirm(true) }
            }
        }

        // ---- Outcome ----
        Column {
            width: parent.width
            spacing: 12
            visible: panel.state_ === "paired" || panel.state_ === "failed"
            Avatar {
                anchors.horizontalCenter: parent.horizontalCenter
                width: 56; height: 56
                emphasized: panel.state_ === "paired"
                iconPath: panel.state_ === "paired" ? Icons.check : Icons.warning
            }
            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.WordWrap
                role: "body"
                muted: panel.state_ === "failed"
                text: {
                    if (panel.state_ === "paired")
                        return qsTr("%1 is paired with this PC.").arg(Pairing.peerName)
                    switch (Pairing.failure) {
                    // The other device's "They don't match" and Cancel look the same from here.
                    case "rejected": return qsTr("Pairing was cancelled or the codes didn't match, so nothing was paired. Try again.")
                    case "declined": return qsTr("Pairing was declined on one of the devices.")
                    case "unreachable": return qsTr("Couldn't reach the other device. Make sure both devices are on the same network, or that Connect over the internet is on on both.")
                    case "nocode": return qsTr("No computer is waiting with that code. Check the digits, and that the other computer still shows its pairing screen.")
                    case "internetoff": return qsTr("Turn on Connect over the internet in Settings to pair with a computer on another network.")
                    case "expired": return qsTr("The code expired.")
                    default: return qsTr("Something went wrong. Try again.")
                    }
                }
            }
            Button {
                anchors.horizontalCenter: parent.horizontalCenter
                visible: panel.state_ === "failed"
                text: qsTr("Try again")
                iconPath: Icons.refresh
                onClicked: { panel.showNearby = false; panel.showLink = false; Pairing.start() }
            }
        }

        Button {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: panel.cancellable && panel.state_ !== "paired"
            variant: "text"
            text: qsTr("Cancel")
            onClicked: panel.cancelled()
        }
    }
}
