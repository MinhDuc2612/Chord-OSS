// Screen helper for macOS: lists the text in a window and sends real input.
// Usage: screen read <skipPid> [app] | click <pid> <x> <y> [button] [count]
//        screen type <pid> <text> | key <pid> <key> [modifiers...] | scroll <pid> <dy>
import AppKit
import ApplicationServices
import Vision

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

struct Window {
    let id: Int
    let pid: Int32
    let app: String
    let bounds: CGRect
}

/// Normal windows on screen, front first.
func windows() -> [Window] {
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    let list = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
    return list.compactMap { info in
        guard (info[kCGWindowLayer as String] as? Int) == 0,
            let id = info[kCGWindowNumber as String] as? Int,
            let pid = info[kCGWindowOwnerPID as String] as? Int32,
            let raw = info[kCGWindowBounds as String] as? NSDictionary,
            let bounds = CGRect(dictionaryRepresentation: raw),
            bounds.width > 100, bounds.height > 60
        else { return nil }
        let app = info[kCGWindowOwnerName as String] as? String ?? "?"
        return Window(id: id, pid: pid, app: app, bounds: bounds)
    }
}

func read(skip: Int32, app: String?) {
    guard CGPreflightScreenCaptureAccess() else {
        CGRequestScreenCaptureAccess()
        fail("Turn on Screen Recording for UAS Chord in System Settings, Privacy & Security, then open the app again.")
    }
    let wanted = app?.lowercased()
    guard let w = windows().first(where: {
        $0.pid != skip && (wanted == nil || $0.app.lowercased().contains(wanted!))
    }) else { fail("No open window found\(app.map { " for \($0)" } ?? "").") }

    let path = NSTemporaryDirectory() + "chord-\(UUID().uuidString).png"
    defer { try? FileManager.default.removeItem(atPath: path) }
    let shot = Process()
    shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    shot.arguments = ["-x", "-o", "-l", String(w.id), path]
    do { try shot.run() } catch { fail("Could not take a picture of the window.") }
    shot.waitUntilExit()
    guard let image = NSImage(contentsOfFile: path),
        let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
    else { fail("Could not take a picture of the window.") }

    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    do { try VNImageRequestHandler(cgImage: cg).perform([request]) } catch {
        fail("Could not read the text in the window.")
    }
    let app = w.app.replacingOccurrences(of: "\t", with: " ")
    print("\(app)\t\(w.pid)")
    for line in request.results ?? [] {
        guard let text = line.topCandidates(1).first?.string else { continue }
        let b = line.boundingBox  // 0 to 1, origin at the bottom left
        let x = w.bounds.minX + b.midX * w.bounds.width
        let y = w.bounds.minY + (1 - b.midY) * w.bounds.height
        let hw = b.width * w.bounds.width / 2
        let hh = b.height * w.bounds.height / 2
        print("\(Int(x))\t\(Int(y))\t\(Int(hw))\t\(Int(hh))\t\(text)")
    }
}

/// Bring the app to the front, so input goes to it and not to another app.
func focus(_ pid: Int32) {
    let prompt = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
    guard AXIsProcessTrustedWithOptions(prompt) else {
        fail("Turn on Accessibility for UAS Chord in System Settings, Privacy & Security.")
    }
    guard let app = NSRunningApplication(processIdentifier: pid) else { fail("That app is closed.") }
    app.activate(options: [.activateIgnoringOtherApps])
    AXUIElementSetAttributeValue(
        AXUIElementCreateApplication(pid), kAXFrontmostAttribute as CFString, kCFBooleanTrue)
    for _ in 0..<20 {
        usleep(50_000)
        if windows().first?.pid == pid { return }
    }
    fail("Could not bring the app to the front.")
}

let source = CGEventSource(stateID: .hidSystemState)

/// Holding Esc stops everything.
func checkStop() {
    if CGEventSource.keyState(.hidSystemState, key: 53) { fail("Stopped: you pressed Esc.") }
}

/// The person comes first: wait until the mouse and keyboard rest for a second.
func waitForPerson() {
    let anyInput = CGEventType(rawValue: ~0)!
    for _ in 0..<120 {
        checkStop()
        if CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: anyInput) > 1 { return }
        usleep(250_000)
    }
    fail("You are using the mouse or keyboard. Try again later.")
}

func click(_ p: CGPoint, _ button: String, _ count: Int) {
    let right = button == "right"
    let b: CGMouseButton = right ? .right : .left
    CGEvent(mouseEventSource: source, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: b)?
        .post(tap: .cghidEventTap)
    usleep(20_000)
    for i in 1...max(1, min(count, 3)) {
        for type: CGEventType in right ? [.rightMouseDown, .rightMouseUp] : [.leftMouseDown, .leftMouseUp] {
            let e = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: p, mouseButton: b)
            e?.setIntegerValueField(.mouseEventClickState, value: Int64(i))
            e?.post(tap: .cghidEventTap)
            usleep(25_000)
        }
    }
}

func type(_ text: String) {
    let units = Array(text.utf16)
    for start in stride(from: 0, to: units.count, by: 16) {
        checkStop()
        let part = Array(units[start..<min(start + 16, units.count)])
        for down in [true, false] {
            let e = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: down)
            e?.keyboardSetUnicodeString(stringLength: part.count, unicodeString: part)
            e?.post(tap: .cghidEventTap)
            usleep(5_000)
        }
    }
}

let keys: [String: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12,
    "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23,
    "9": 25, "7": 26, "8": 28, "0": 29, "o": 31, "u": 32, "i": 34, "p": 35, "return": 36, "enter": 36,
    "l": 37, "j": 38, "k": 40, "n": 45, "m": 46, "tab": 48, "space": 49, "delete": 51, "escape": 53,
    "left": 123, "right": 124, "down": 125, "up": 126, "home": 115, "end": 119, "pageup": 116,
    "pagedown": 121,
]

func press(_ key: String, _ modifiers: [String]) {
    guard let code = keys[key.lowercased()] else { fail("Unknown key: \(key)") }
    var flags: CGEventFlags = []
    for m in modifiers {
        switch m.lowercased() {
        case "cmd": flags.insert(.maskCommand)
        case "ctrl": flags.insert(.maskControl)
        case "alt": flags.insert(.maskAlternate)
        case "shift": flags.insert(.maskShift)
        default: fail("Unknown modifier: \(m)")
        }
    }
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
        e?.flags = flags
        e?.post(tap: .cghidEventTap)
        usleep(15_000)
    }
}

let args = Array(CommandLine.arguments.dropFirst())
guard args.count >= 2, let pid = Int32(args[1]) else { fail("bad arguments") }
if args[0] != "read" { waitForPerson() }
switch (args[0], args.count) {
case ("read", 2...): read(skip: pid, app: args.count > 2 ? args[2] : nil)
case ("click", 4...):
    guard let x = Double(args[2]), let y = Double(args[3]) else { fail("bad position") }
    let p = CGPoint(x: x, y: y)
    focus(pid)
    guard windows().first(where: { $0.bounds.contains(p) })?.pid == pid else {
        fail("Another window is over that place.")
    }
    click(p, args.count > 4 ? args[4] : "left", args.count > 5 ? Int(args[5]) ?? 1 : 1)
case ("type", 3): focus(pid); type(args[2])
case ("key", 3...): focus(pid); press(args[2], Array(args.dropFirst(3)))
case ("scroll", 3):
    guard let dy = Int32(args[2]) else { fail("bad distance") }
    focus(pid)
    CGEvent(scrollWheelEvent2Source: source, units: .pixel, wheelCount: 1, wheel1: dy, wheel2: 0, wheel3: 0)?
        .post(tap: .cghidEventTap)
default: fail("bad arguments")
}
