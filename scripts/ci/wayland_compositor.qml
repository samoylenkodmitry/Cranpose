// A Wayland compositor in one window of an X server, for the robots that need
// one (with_wayland_compositor.sh). It puts its windows side by side and gives
// the focus to the newest one. F6 takes the pointer from the windows, as a
// dialog of the compositor would. F7 gives it back.

import QtQuick
import QtQuick.Window
import QtWayland.Compositor
import QtWayland.Compositor.XdgShell

WaylandCompositor {
    socketName: "cranpose-robot"

    WaylandOutput {
        sizeFollowsWindow: true
        window: Window {
            id: desktop
            property bool pointerTaken: false

            width: 1200
            height: 760
            visible: true

            Repeater {
                model: windows
                ShellSurfaceItem {
                    shellSurface: modelData
                    // The window that leaves the pointer's place loses the
                    // pointer. One that is disabled lets go of a held button.
                    x: index * 600 + (desktop.pointerTaken ? desktop.width * 2 : 0)
                    onSurfaceDestroyed: windows.remove(index)
                    Component.onCompleted: takeFocus()
                }
            }

            Shortcut {
                sequence: "F6"
                onActivated: {
                    desktop.contentItem.enabled = false
                    desktop.pointerTaken = true
                    desktop.contentItem.enabled = true
                }
            }
            Shortcut {
                sequence: "F7"
                onActivated: desktop.pointerTaken = false
            }
        }
    }

    ListModel { id: windows }

    XdgShell {
        onToplevelCreated: (toplevel, xdgSurface) => windows.append({ shellSurface: xdgSurface })
    }
}
