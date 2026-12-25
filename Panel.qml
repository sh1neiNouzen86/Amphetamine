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
  readonly property color subtleBg: Util.alpha(Commons.Color.popups.text, 0.06)
  readonly property color pillBg: Util.alpha(Commons.Color.popups.text, 0.09)
  readonly property color dividerColor: Util.alpha(Commons.Color.popups.text, 0.10)

  property bool showCountdown: setting("showCountdown", true) !== false
  property string configuredCtlPath: String(setting("ctlPath", "") || "")

  property bool popupOpen: false
  property bool ctlMissing: false
  property bool hasSnapshot: false

  // Live state (also directly overridable via `omarchy agent look plugin --set`)
  property bool effectiveActive: false
  property bool preventSleep: false
  property bool launchAtLogin: false
  property bool sessionRunning: false
  property int remainingSeconds: -1
  property int durationMinutes: -1
  property int defaultSessionDuration: -1
  property string sleepBlockMode: "prevent-display-sleep"
  property bool preventLidSleep: false
  property int batteryThreshold: 0
  property int batteryPercent: -1
  property string batteryStatusText: ""
  property string shortcutLabel: "Super+Shift+A"
  property string daemonVersion: "0.1.1"
  property var quickDurations: [15, 30, 60, 120]

  readonly property var batteryPresets: [0, 5, 10, 15, 20, 25, 30]
  readonly property var defaultDurationPresets: [-1, 15, 30, 60, 120, 240]
  readonly property var quickPresetSets: [
    { label: "15/30/60/120", csv: "15,30,60,120", values: [15, 30, 60, 120] },
    { label: "10/20/45/90", csv: "10,20,45,90", values: [10, 20, 45, 90] },
    { label: "15/30/60/120/240", csv: "15,30,60,120,240", values: [15, 30, 60, 120, 240] }
  ]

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

  function arraysEqual(a, b) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false
    for (var i = 0; i < a.length; i++) {
      if (Number(a[i]) !== Number(b[i])) return false
    }
    return true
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
        root.launchAtLogin = Boolean(data.settings.launchAtLogin)
        root.sleepBlockMode = String(data.settings.sleepBlockMode || "prevent-display-sleep")
        root.preventLidSleep = Boolean(data.settings.preventLidSleep)
        root.batteryThreshold = Number(data.settings.batteryThreshold) || 0
        root.defaultSessionDuration = (data.settings.defaultSessionDuration === null || data.settings.defaultSessionDuration === undefined)
          ? -1 : Number(data.settings.defaultSessionDuration)
        var rawShortcut = String(data.settings.shortcut || "").trim()
        root.shortcutLabel = rawShortcut.length > 0 ? rawShortcut : "Super+Shift+A"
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
        root.batteryStatusText = data.battery.hardwareStatus ? String(data.battery.hardwareStatus) : ""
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

  // Reusable compact toggle switch inside the floating card
  component InlineSwitch: Rectangle {
    id: sw
    property bool checked: false
    signal toggled()

    implicitWidth: Style.space(34)
    implicitHeight: Style.space(18)
    radius: Style.space(9)
    color: sw.checked ? Commons.Color.accent : Util.alpha(Commons.Color.popups.text, 0.22)
    Behavior on color { ColorAnimation { duration: Style.duration(150) } }

    Rectangle {
      width: Style.space(12)
      height: Style.space(12)
      radius: Style.space(6)
      y: Style.space(3)
      x: sw.checked ? (sw.width - width - Style.space(3)) : Style.space(3)
      color: Commons.Color.popups.background
      Behavior on x { NumberAnimation { duration: Style.duration(150); easing.type: Easing.OutCubic } }
    }

    MouseArea {
      anchors.fill: parent
      cursorShape: Qt.PointingHandCursor
      onClicked: sw.toggled()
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
    contentWidth: popup.fittedContentWidth(Style.space(356))
    contentHeight: popup.fittedContentHeight(contentCol.implicitHeight, Style.space(680))

    ColumnLayout {
      id: contentCol
      width: parent.width
      spacing: Style.space(9)

      // Header: Brand + status badge + version
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)

        AmpUi.PlainText {
          text: "\u{F140B} " + strings.t("title")
          font.pixelSize: Style.font.subtitle
          font.bold: true
          color: root.effectiveActive ? Commons.Color.accent : Commons.Color.popups.text
          Layout.fillWidth: true
        }

        Rectangle {
          width: badgeText.implicitWidth + Style.space(12)
          height: badgeText.implicitHeight + Style.space(4)
          radius: Style.space(4)
          color: root.effectiveActive
            ? Util.alpha(Commons.Color.accent, 0.20)
            : root.pillBg

          AmpUi.PlainText {
            id: badgeText
            anchors.centerIn: parent
            text: root.effectiveActive ? strings.t("status.awakeBadge") : strings.t("status.offBadge")
            font.pixelSize: Math.max(9, Style.font.caption - 1)
            font.bold: true
            color: root.effectiveActive ? Commons.Color.accent : root.mutedColor
          }
        }

        AmpUi.PlainText {
          text: "v" + root.daemonVersion
          font.pixelSize: Style.font.caption
          color: root.mutedColor
        }
      }

      // Main status & toggle card
      Rectangle {
        Layout.fillWidth: true
        implicitHeight: mainCardCol.implicitHeight + Style.space(16)
        radius: Style.space(8)
        color: root.subtleBg

        ColumnLayout {
          id: mainCardCol
          anchors.fill: parent
          anchors.margins: Style.space(8)
          spacing: Style.space(7)

          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(8)

            ColumnLayout {
              Layout.fillWidth: true
              spacing: Style.space(1)

              AmpUi.PlainText {
                Layout.fillWidth: true
                text: strings.t("label.preventSleep")
                font.bold: true
              }

              AmpUi.PlainText {
                Layout.fillWidth: true
                text: root.ctlMissing
                  ? strings.t("status.missing")
                  : (root.sessionRunning && root.remainingSeconds >= 0
                      ? strings.t("label.remaining").arg(root.formatCompactRemaining(root.remainingSeconds))
                      : (root.effectiveActive ? strings.t("status.active") : strings.t("status.off")))
                font.pixelSize: Style.font.caption
                color: root.effectiveActive ? Commons.Color.accent : root.mutedColor
              }
            }

            InlineSwitch {
              checked: root.effectiveActive
              onToggled: root.runCtl([root.effectiveActive ? "off" : "on"])
            }
          }

          // Quick session chips (idle) or Cancel / +15m (running)
          Flow {
            visible: !root.sessionRunning
            Layout.fillWidth: true
            spacing: Style.space(5)

            Repeater {
              model: root.quickDurations

              Rectangle {
                required property var modelData
                readonly property bool selected: root.effectiveActive && !root.sessionRunning && root.defaultSessionDuration === Number(modelData)
                width: chipLabel.implicitWidth + Style.space(14)
                height: chipLabel.implicitHeight + Style.space(8)
                radius: Style.space(6)
                color: selected
                  ? Commons.Color.accent
                  : (chipArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.24) : root.pillBg)

                AmpUi.PlainText {
                  id: chipLabel
                  anchors.centerIn: parent
                  text: root.formatChip(modelData)
                  font.pixelSize: Style.font.caption
                  font.bold: true
                  color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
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
              readonly property bool selected: root.effectiveActive && !root.sessionRunning && root.defaultSessionDuration < 0
              width: indefLabel.implicitWidth + Style.space(14)
              height: indefLabel.implicitHeight + Style.space(8)
              radius: Style.space(6)
              color: selected
                ? Commons.Color.accent
                : (indefArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.24) : root.pillBg)

              AmpUi.PlainText {
                id: indefLabel
                anchors.centerIn: parent
                text: strings.t("label.indefinite")
                font.pixelSize: Style.font.caption
                font.bold: parent.selected
                color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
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
              height: cancelLabel.implicitHeight + Style.space(10)
              radius: Style.space(6)
              color: cancelArea.containsMouse
                ? Util.alpha(Commons.Color.urgent, 0.28)
                : Util.alpha(Commons.Color.urgent, 0.16)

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
              width: extLabel.implicitWidth + Style.space(18)
              height: extLabel.implicitHeight + Style.space(10)
              radius: Style.space(6)
              color: extArea.containsMouse
                ? Util.alpha(Commons.Color.accent, 0.26)
                : root.pillBg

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
      }

      // POWER SETTINGS (inline)
      AmpUi.PlainText {
        text: strings.t("section.power").toUpperCase()
        font.pixelSize: Math.max(9, Style.font.caption - 1)
        font.bold: true
        color: root.mutedColor
      }

      Rectangle {
        Layout.fillWidth: true
        implicitHeight: powerCol.implicitHeight + Style.space(16)
        radius: Style.space(8)
        color: root.subtleBg

        ColumnLayout {
          id: powerCol
          anchors.fill: parent
          anchors.margins: Style.space(8)
          spacing: Style.space(8)

          // Sleep block mode segmented buttons
          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(4)

            AmpUi.PlainText {
              text: strings.t("label.sleepMode")
              font.pixelSize: Style.font.caption
              color: root.mutedColor
            }

            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(5)

              Rectangle {
                Layout.fillWidth: true
                height: modeDispText.implicitHeight + Style.space(9)
                radius: Style.space(6)
                readonly property bool selected: root.sleepBlockMode !== "prevent-app-suspension"
                color: selected ? Commons.Color.accent : (modeDispArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.18) : root.pillBg)

                AmpUi.PlainText {
                  id: modeDispText
                  anchors.centerIn: parent
                  text: strings.t("label.modeDisplay")
                  font.pixelSize: Style.font.caption
                  font.bold: parent.selected
                  color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
                }

                MouseArea {
                  id: modeDispArea
                  anchors.fill: parent
                  hoverEnabled: true
                  cursorShape: Qt.PointingHandCursor
                  onClicked: root.runCtl(["set", "mode", "prevent-display-sleep"])
                }
              }

              Rectangle {
                Layout.fillWidth: true
                height: modeSysText.implicitHeight + Style.space(9)
                radius: Style.space(6)
                readonly property bool selected: root.sleepBlockMode === "prevent-app-suspension"
                color: selected ? Commons.Color.accent : (modeSysArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.18) : root.pillBg)

                AmpUi.PlainText {
                  id: modeSysText
                  anchors.centerIn: parent
                  text: strings.t("label.modeSystem")
                  font.pixelSize: Style.font.caption
                  font.bold: parent.selected
                  color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
                }

                MouseArea {
                  id: modeSysArea
                  anchors.fill: parent
                  hoverEnabled: true
                  cursorShape: Qt.PointingHandCursor
                  onClicked: root.runCtl(["set", "mode", "prevent-app-suspension"])
                }
              }
            }
          }

          Rectangle { Layout.fillWidth: true; height: 1; color: root.dividerColor }

          // Prevent lid-close sleep
          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(8)

            AmpUi.PlainText {
              text: strings.t("label.lidSleep")
              font.pixelSize: Style.font.caption
              Layout.fillWidth: true
            }

            InlineSwitch {
              checked: root.preventLidSleep
              onToggled: root.runCtl(["set", "lid-sleep", root.preventLidSleep ? "false" : "true"])
            }
          }

          Rectangle { Layout.fillWidth: true; height: 1; color: root.dividerColor }

          // Low-battery auto-stop presets
          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(4)

            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(6)

              AmpUi.PlainText {
                text: strings.t("label.batteryStop")
                font.pixelSize: Style.font.caption
                color: root.mutedColor
                Layout.fillWidth: true
              }

              AmpUi.PlainText {
                text: root.batteryPercent >= 0
                  ? strings.t("label.batteryLive").arg(Commons.I18n.formatNumber(root.batteryPercent)).arg(root.batteryStatusText || "")
                  : strings.t("label.batteryDesktop")
                font.pixelSize: Math.max(9, Style.font.caption - 1)
                color: root.mutedColor
              }
            }

            Flow {
              Layout.fillWidth: true
              spacing: Style.space(4)

              Repeater {
                model: root.batteryPresets

                Rectangle {
                  required property int modelData
                  readonly property bool selected: root.batteryThreshold === modelData
                  width: batText.implicitWidth + Style.space(12)
                  height: batText.implicitHeight + Style.space(7)
                  radius: Style.space(5)
                  color: selected ? Commons.Color.accent : (batArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.18) : root.pillBg)

                  AmpUi.PlainText {
                    id: batText
                    anchors.centerIn: parent
                    text: modelData === 0 ? strings.t("label.batteryOff") : (Commons.I18n.formatNumber(modelData) + "%")
                    font.pixelSize: Math.max(9, Style.font.caption - 1)
                    font.bold: parent.selected
                    color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
                  }

                  MouseArea {
                    id: batArea
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.runCtl(["set", "battery-threshold", String(modelData)])
                  }
                }
              }
            }
          }
        }
      }

      // SESSION SETTINGS (inline)
      AmpUi.PlainText {
        text: strings.t("section.session").toUpperCase()
        font.pixelSize: Math.max(9, Style.font.caption - 1)
        font.bold: true
        color: root.mutedColor
      }

      Rectangle {
        Layout.fillWidth: true
        implicitHeight: sessionCol.implicitHeight + Style.space(16)
        radius: Style.space(8)
        color: root.subtleBg

        ColumnLayout {
          id: sessionCol
          anchors.fill: parent
          anchors.margins: Style.space(8)
          spacing: Style.space(8)

          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(4)

            AmpUi.PlainText {
              text: strings.t("label.defaultDuration")
              font.pixelSize: Style.font.caption
              color: root.mutedColor
            }

            Flow {
              Layout.fillWidth: true
              spacing: Style.space(4)

              Repeater {
                model: root.defaultDurationPresets

                Rectangle {
                  required property int modelData
                  readonly property bool selected: root.defaultSessionDuration === modelData
                  width: defDurText.implicitWidth + Style.space(12)
                  height: defDurText.implicitHeight + Style.space(7)
                  radius: Style.space(5)
                  color: selected ? Commons.Color.accent : (defDurArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.18) : root.pillBg)

                  AmpUi.PlainText {
                    id: defDurText
                    anchors.centerIn: parent
                    text: modelData < 0 ? strings.t("label.indefShort") : root.formatChip(modelData)
                    font.pixelSize: Math.max(9, Style.font.caption - 1)
                    font.bold: parent.selected
                    color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
                  }

                  MouseArea {
                    id: defDurArea
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.runCtl(["set", "default-duration", modelData < 0 ? "none" : String(modelData)])
                  }
                }
              }
            }
          }

          Rectangle { Layout.fillWidth: true; height: 1; color: root.dividerColor }

          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(4)

            AmpUi.PlainText {
              text: strings.t("label.quickChips")
              font.pixelSize: Style.font.caption
              color: root.mutedColor
            }

            Flow {
              Layout.fillWidth: true
              spacing: Style.space(4)

              Repeater {
                model: root.quickPresetSets

                Rectangle {
                  required property var modelData
                  readonly property bool selected: root.arraysEqual(root.quickDurations, modelData.values)
                  width: qpText.implicitWidth + Style.space(11)
                  height: qpText.implicitHeight + Style.space(7)
                  radius: Style.space(5)
                  color: selected ? Commons.Color.accent : (qpArea.containsMouse ? Util.alpha(Commons.Color.accent, 0.18) : root.pillBg)

                  AmpUi.PlainText {
                    id: qpText
                    anchors.centerIn: parent
                    text: modelData.label
                    font.pixelSize: Math.max(9, Style.font.caption - 1)
                    font.bold: parent.selected
                    color: parent.selected ? Commons.Color.background : Commons.Color.popups.text
                  }

                  MouseArea {
                    id: qpArea
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: root.runCtl(["set", "quick-durations", modelData.csv])
                  }
                }
              }
            }
          }
        }
      }

      // GENERAL SETTINGS (inline)
      AmpUi.PlainText {
        text: strings.t("section.general").toUpperCase()
        font.pixelSize: Math.max(9, Style.font.caption - 1)
        font.bold: true
        color: root.mutedColor
      }

      Rectangle {
        Layout.fillWidth: true
        implicitHeight: generalCol.implicitHeight + Style.space(16)
        radius: Style.space(8)
        color: root.subtleBg

        ColumnLayout {
          id: generalCol
          anchors.fill: parent
          anchors.margins: Style.space(8)
          spacing: Style.space(7)

          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(8)

            AmpUi.PlainText {
              text: strings.t("label.launchAtLogin")
              font.pixelSize: Style.font.caption
              Layout.fillWidth: true
            }

            InlineSwitch {
              checked: root.launchAtLogin
              onToggled: root.runCtl(["set", "launch-at-login", root.launchAtLogin ? "false" : "true"])
            }
          }

          Rectangle { Layout.fillWidth: true; height: 1; color: root.dividerColor }

          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(8)

            AmpUi.PlainText {
              text: strings.t("label.shortcut")
              font.pixelSize: Style.font.caption
              color: root.mutedColor
              Layout.fillWidth: true
            }

            Rectangle {
              width: scText.implicitWidth + Style.space(12)
              height: scText.implicitHeight + Style.space(5)
              radius: Style.space(4)
              color: root.pillBg

              AmpUi.PlainText {
                id: scText
                anchors.centerIn: parent
                text: root.shortcutLabel
                font.pixelSize: Math.max(9, Style.font.caption - 1)
              }
            }
          }
        }
      }

      // Footer
      RowLayout {
        Layout.fillWidth: true
        spacing: Style.space(8)

        Rectangle {
          Layout.fillWidth: true
          height: openWinLabel.implicitHeight + Style.space(9)
          radius: Style.space(6)
          color: openWinArea.containsMouse ? root.pillBg : "transparent"

          AmpUi.PlainText {
            id: openWinLabel
            anchors.centerIn: parent
            text: strings.t("action.openApp")
            font.pixelSize: Style.font.caption
            color: root.mutedColor
          }

          MouseArea {
            id: openWinArea
            anchors.fill: parent
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: root.launchApp("session")
          }
        }

        Rectangle {
          width: aboutLabel.implicitWidth + Style.space(18)
          height: aboutLabel.implicitHeight + Style.space(9)
          radius: Style.space(6)
          color: aboutArea.containsMouse ? root.pillBg : "transparent"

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
