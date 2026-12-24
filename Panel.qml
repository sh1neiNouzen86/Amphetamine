import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "components" as AmpUi

Panel {
  id: root
  moduleName: "io.github.sh1neinouzen86.amphetamine"
  ipcTarget: ""
  manageIpc: false

  implicitWidth: barButton.implicitWidth
  implicitHeight: barButton.implicitHeight

  readonly property color mutedColor: Util.alpha(Commons.Color.popups.text, 0.62)

  property bool showCountdown: setting("showCountdown", true) !== false
  property string configuredCtlPath: String(setting("ctlPath", "") || "")

  property bool popupOpen: false
  property bool ctlMissing: false
  property bool hasSnapshot: false

  // Live state (also directly overridable via `omarchy agent look plugin --set`)
  property bool effectiveActive: false
  property bool preventSleep: false
  property bool sessionRunning: false
  property int remainingSeconds: -1
  property int durationMinutes: -1
  property string sleepBlockMode: "prevent-display-sleep"
  property bool preventLidSleep: false
  property int batteryThreshold: 0
  property int batteryPercent: -1
  property string daemonVersion: "0.1.0"
  property var quickDurations: [15, 30, 60, 120]

  function close() { popupOpen = false }

  function formatCompactRemaining(secs) {
    if (secs < 0) return ""
    if (secs < 60) return secs + "s"
    var totalMins = Math.ceil(secs / 60)
    var h = Math.floor(totalMins / 60)
    var m = totalMins % 60
    if (h > 0 && m > 0) return h + "h " + m + "m"
    if (h > 0) return h + "h"
    return totalMins + "m"
  }

  function formatChip(minutes) {
    var m = Number(minutes) || 0
    if (m >= 60 && (m % 60) === 0) return (m / 60) + "h"
    if (m >= 60) return Math.floor(m / 60) + "h " + (m % 60) + "m"
    return m + "m"
  }

  function barText() {
    var glyph = root.effectiveActive ? "\u{F0176}" : "\u{F06CA}"
    if (root.showCountdown && root.sessionRunning && root.remainingSeconds >= 0) {
      return glyph + " " + root.formatCompactRemaining(root.remainingSeconds)
    }
    return glyph
  }

  function barTooltip() {
    if (root.ctlMissing) return strings.t("status.missing")
    if (root.sessionRunning && root.remainingSeconds >= 0) {
      return strings.t("tooltip.session").arg(root.formatCompactRemaining(root.remainingSeconds))
    }
    return root.effectiveActive ? strings.t("tooltip.active") : strings.t("tooltip.off")
  }

  function ctlRunnerScript() {
    var pluginDir = decodeURIComponent(Qt.resolvedUrl(".").toString().replace(/^file:\/\//, ""))
    if (root.configuredCtlPath.length > 0) {
      return 'exec "$1" "$@"'
    }
    return 'plugin_dir="$1"; shift; for p in "$(command -v amphetamine-ctl 2>/dev/null)" "$HOME/.local/bin/amphetamine-ctl" "$plugin_dir/target/release/amphetamine-ctl"; do ' +
           'if [ -n "$p" ] && [ -x "$p" ]; then exec "$p" "$@"; fi; done; exit 127'
  }

  function buildCtlCommand(args) {
    var pluginDir = decodeURIComponent(Qt.resolvedUrl(".").toString().replace(/^file:\/\//, ""))
    var firstArg = root.configuredCtlPath.length > 0 ? root.configuredCtlPath : pluginDir
    var cmd = ["sh", "-c", root.ctlRunnerScript(), "_", firstArg]
    for (var i = 0; i < args.length; i++) {
      cmd.push(String(args[i]))
    }
    return cmd
  }

  function runCtl(args) {
    Quickshell.execDetached(root.buildCtlCommand(args))
  }

  function launchApp(tab) {
    root.popupOpen = false
    var target = tab || "session"
    Quickshell.execDetached([
      "sh",
      "-c",
      'if command -v omarchy-amphetamine >/dev/null; then exec omarchy-amphetamine --tab "$1"; else exec "$HOME/.local/bin/omarchy-amphetamine" --tab "$1"; fi',
      "_",
      target
    ])
  }

  function ingestLine(line) {
    var trimmed = String(line || "").trim()
    if (trimmed.length === 0 || trimmed.charAt(0) !== "{") return
    try {
      var data = JSON.parse(trimmed)
      root.hasSnapshot = true
      root.ctlMissing = false
      root.effectiveActive = Boolean(data.effectiveActive)
      if (data.version) root.daemonVersion = String(data.version)
      if (data.settings) {
        root.preventSleep = Boolean(data.settings.preventSleep)
        root.sleepBlockMode = String(data.settings.sleepBlockMode || "prevent-display-sleep")
        root.preventLidSleep = Boolean(data.settings.preventLidSleep)
        root.batteryThreshold = Number(data.settings.batteryThreshold) || 0
        if (Array.isArray(data.settings.quickSessionDurations) && data.settings.quickSessionDurations.length > 0) {
          root.quickDurations = data.settings.quickSessionDurations.slice(0, 6)
        }
      }
      if (data.session) {
        root.sessionRunning = Boolean(data.session.isRunning)
        root.remainingSeconds = (data.session.remainingSeconds === null || data.session.remainingSeconds === undefined)
          ? -1 : Number(data.session.remainingSeconds)
        root.durationMinutes = (data.session.durationMinutes === null || data.session.durationMinutes === undefined)
          ? -1 : Number(data.session.durationMinutes)
      }
      if (data.battery) {
        root.batteryPercent = (data.battery.hardwarePercent === null || data.battery.hardwarePercent === undefined)
          ? -1 : Number(data.battery.hardwarePercent)
      }
    } catch (e) {
      // Ignore partial JSON lines
    }
  }

  Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Process {
    id: streamProc
    command: root.buildCtlCommand(["stream"])
    running: true
    stdout: SplitParser {
      onRead: function(line) { root.ingestLine(line) }
    }
    onExited: function(code) {
      if (code === 127) {
        root.ctlMissing = true
      } else {
        reconnectTimer.start()
      }
    }
  }

  Timer {
    id: reconnectTimer
    interval: 4000
    repeat: false
    onTriggered: {
      if (!streamProc.running && !root.ctlMissing) {
        streamProc.command = root.buildCtlCommand(["stream"])
        streamProc.running = true
      }
    }
  }

  WidgetButton {
    id: barButton
    bar: root.bar
    active: root.effectiveActive
    text: root.barText()
    tooltipText: root.barTooltip()
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.RightButton) {
        root.runCtl(["toggle"])
      } else if (mouseButton === Qt.MiddleButton) {
        root.launchApp("session")
      } else {
        root.popupOpen = !root.popupOpen
      }
    }
  }

  PopupCard {
    id: popup
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.popupOpen
    contentWidth: popup.fittedContentWidth(Style.space(300))
    contentHeight: popup.fittedContentHeight(contentCol.implicitHeight, Style.space(420))

    ColumnLayout {
      id: contentCol
      width: parent.width
      spacing: Style.space(10)

      // Header: Brand + version
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(6)

        AmpUi.PlainText {
          text: "\u{F140B} " + strings.t("title")
          font.pixelSize: Style.font.subtitle
          font.bold: true
          color: root.effectiveActive ? Commons.Color.accent : Commons.Color.popups.text
          Layout.fillWidth: true
        }

        AmpUi.PlainText {
          text: "v" + root.daemonVersion
          font.pixelSize: Style.font.caption
          color: root.mutedColor
        }
      }

      // Live status pill
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)

        Rectangle {
          width: Style.space(8)
          height: Style.space(8)
          radius: Style.space(4)
          color: root.effectiveActive ? Commons.Color.accent : root.mutedColor
          Behavior on color { ColorAnimation { duration: Style.duration(160) } }
        }

        AmpUi.PlainText {
          text: root.ctlMissing
            ? strings.t("status.missing")
            : (root.effectiveActive ? strings.t("status.active") : strings.t("status.off"))
          font.bold: root.effectiveActive
          Layout.fillWidth: true
        }
      }

      // Standing Prevent Sleep toggle row
      Rectangle {
        Layout.fillWidth: true
        implicitHeight: toggleRow.implicitHeight + Style.space(14)
        radius: Style.space(8)
        color: Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.06)

        RowLayout {
          id: toggleRow
          anchors.fill: parent
          anchors.margins: Style.space(8)
          spacing: Style.space(8)

          AmpUi.PlainText {
            text: strings.t("label.preventSleep")
            Layout.fillWidth: true
          }

          Rectangle {
            id: switchTrack
            width: Style.space(36)
            height: Style.space(20)
            radius: Style.space(10)
            color: root.effectiveActive
              ? Commons.Color.accent
              : Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.22)
            Behavior on color { ColorAnimation { duration: Style.duration(150) } }

            Rectangle {
              width: Style.space(14)
              height: Style.space(14)
              radius: Style.space(7)
              y: Style.space(3)
              x: root.effectiveActive ? (switchTrack.width - width - Style.space(3)) : Style.space(3)
              color: Commons.Color.popups.background
              Behavior on x { NumberAnimation { duration: Style.duration(150); easing.type: Easing.OutCubic } }
            }

            MouseArea {
              anchors.fill: parent
              cursorShape: Qt.PointingHandCursor
              onClicked: root.runCtl([root.effectiveActive ? "off" : "on"])
            }
          }
        }
      }

      // Timer readout
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(6)
        visible: root.effectiveActive || root.sessionRunning

        AmpUi.PlainText {
          text: "\u{F051B}"
          color: Commons.Color.accent
        }

        AmpUi.PlainText {
          text: (root.sessionRunning && root.remainingSeconds >= 0)
            ? strings.t("label.remaining").arg(root.formatCompactRemaining(root.remainingSeconds))
            : strings.t("label.indefinite")
          color: root.mutedColor
          Layout.fillWidth: true
        }
      }

      // Quick session actions (when idle) or Cancel/+15m (when session running)
      ColumnLayout {
        Layout.fillWidth: true
        spacing: Style.space(6)

        AmpUi.PlainText {
          visible: !root.sessionRunning
          text: strings.t("label.sessionDuration")
          font.pixelSize: Style.font.caption
          color: root.mutedColor
        }

        Flow {
          visible: !root.sessionRunning
          Layout.fillWidth: true
          spacing: Style.space(6)

          Repeater {
            model: root.quickDurations

            Rectangle {
              required property var modelData
              width: chipLabel.implicitWidth + Style.space(18)
              height: chipLabel.implicitHeight + Style.space(10)
              radius: Style.space(6)
              color: chipArea.containsMouse
                ? Qt.rgba(Commons.Color.accent.r, Commons.Color.accent.g, Commons.Color.accent.b, 0.22)
                : Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.08)

              AmpUi.PlainText {
                id: chipLabel
                anchors.centerIn: parent
                text: root.formatChip(modelData)
                font.pixelSize: Style.font.caption
                font.bold: true
              }

              MouseArea {
                id: chipArea
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: root.runCtl(["start", String(modelData)])
              }
            }
          }

          Rectangle {
            width: indefLabel.implicitWidth + Style.space(18)
            height: indefLabel.implicitHeight + Style.space(10)
            radius: Style.space(6)
            color: indefArea.containsMouse
              ? Qt.rgba(Commons.Color.accent.r, Commons.Color.accent.g, Commons.Color.accent.b, 0.22)
              : Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.08)

            AmpUi.PlainText {
              id: indefLabel
              anchors.centerIn: parent
              text: strings.t("label.indefinite")
              font.pixelSize: Style.font.caption
            }

            MouseArea {
              id: indefArea
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.runCtl(["start", "indefinite"])
            }
          }
        }

        RowLayout {
          visible: root.sessionRunning
          Layout.fillWidth: true
          spacing: Style.space(6)

          Rectangle {
            Layout.fillWidth: true
            height: cancelLabel.implicitHeight + Style.space(12)
            radius: Style.space(6)
            color: cancelArea.containsMouse
              ? Qt.rgba(Commons.Color.urgent.r, Commons.Color.urgent.g, Commons.Color.urgent.b, 0.28)
              : Qt.rgba(Commons.Color.urgent.r, Commons.Color.urgent.g, Commons.Color.urgent.b, 0.16)

            AmpUi.PlainText {
              id: cancelLabel
              anchors.centerIn: parent
              text: strings.t("label.cancelSession")
              font.pixelSize: Style.font.caption
              font.bold: true
              color: Commons.Color.urgent
            }

            MouseArea {
              id: cancelArea
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.runCtl(["cancel"])
            }
          }

          Rectangle {
            visible: root.remainingSeconds > 0
            width: extLabel.implicitWidth + Style.space(20)
            height: extLabel.implicitHeight + Style.space(12)
            radius: Style.space(6)
            color: extArea.containsMouse
              ? Qt.rgba(Commons.Color.accent.r, Commons.Color.accent.g, Commons.Color.accent.b, 0.26)
              : Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.10)

            AmpUi.PlainText {
              id: extLabel
              anchors.centerIn: parent
              text: strings.t("label.extend15m")
              font.pixelSize: Style.font.caption
              font.bold: true
            }

            MouseArea {
              id: extArea
              anchors.fill: parent
              hoverEnabled: true
              cursorShape: Qt.PointingHandCursor
              onClicked: root.runCtl(["extend", "15"])
            }
          }
        }
      }

      // Mode & battery metadata strip
      AmpUi.PlainText {
        Layout.fillWidth: true
        font.pixelSize: Style.font.caption
        color: root.mutedColor
        text: {
          var parts = [
            root.sleepBlockMode === "prevent-app-suspension"
              ? strings.t("label.modeSystem")
              : strings.t("label.modeDisplay")
          ]
          if (root.preventLidSleep) parts.push(strings.t("label.lidBlocked"))
          if (root.batteryThreshold > 0) {
            parts.push(strings.t("label.batteryStop").arg(Commons.I18n.formatNumber(root.batteryThreshold)))
          }
          return parts.join(" · ")
        }
      }

      // Divider
      Rectangle {
        Layout.fillWidth: true
        height: 1
        color: Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.12)
      }

      // Footer actions
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)

        Rectangle {
          Layout.fillWidth: true
          height: settingsLabel.implicitHeight + Style.space(10)
          radius: Style.space(6)
          color: settingsArea.containsMouse
            ? Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.12)
            : "transparent"

          AmpUi.PlainText {
            id: settingsLabel
            anchors.centerIn: parent
            text: "\u{F08BB} " + strings.t("action.settings")
            font.pixelSize: Style.font.caption
          }

          MouseArea {
            id: settingsArea
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: root.launchApp("settings")
          }
        }

        Rectangle {
          width: aboutLabel.implicitWidth + Style.space(18)
          height: aboutLabel.implicitHeight + Style.space(10)
          radius: Style.space(6)
          color: aboutArea.containsMouse
            ? Qt.rgba(Commons.Color.popups.text.r, Commons.Color.popups.text.g, Commons.Color.popups.text.b, 0.12)
            : "transparent"

          AmpUi.PlainText {
            id: aboutLabel
            anchors.centerIn: parent
            text: strings.t("action.about")
            font.pixelSize: Style.font.caption
            color: root.mutedColor
          }

          MouseArea {
            id: aboutArea
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: root.launchApp("about")
          }
        }
      }
    }
  }
}
