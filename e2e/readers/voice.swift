import AppKit
import ApplicationServices

let env = ProcessInfo.processInfo.environment
guard env["FADOGEN_DISPOSABLE_E2E"] == "1", env["FADOGEN_E2E_READERS"] == "1",
      env["GITHUB_EVENT_NAME"] == "workflow_dispatch", env["RUNNER_ENVIRONMENT"] == "github-hosted",
      env["GITHUB_REF"] == "refs/heads/codex/edge-readers", AXIsProcessTrusted() else {
    print("unavailable")
    exit(0)
}

func key(_ key: CGKeyCode, _ flags: CGEventFlags) {
    for down in [true,false] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: down)
        event?.flags = flags
        event?.post(tap: .cghidEventTap)
        usleep(100000)
    }
}

let workspace = NSWorkspace.shared
let action = CommandLine.arguments.last
let readers = workspace.runningApplications.filter { $0.executableURL?.lastPathComponent == "VoiceOver" }
let active = workspace.isVoiceOverEnabled || !readers.isEmpty
if action == "begin" {
    guard !active else { print("already-on"); exit(0) }
    let launch = Process()
    launch.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    launch.arguments = ["/System/Library/CoreServices/VoiceOver.app"]
    try launch.run()
    launch.waitUntilExit()
    guard launch.terminationStatus == 0 else { print("failed"); exit(0) }
    print("requested")
} else if action == "end" {
    if workspace.isVoiceOverEnabled { key(96, .maskCommand) } else { for reader in readers { reader.terminate() } }
    print("finished")
} else if action == "check" {
    print(workspace.isVoiceOverEnabled ? "enabled" : active ? "launched" : "off")
} else if action == "select" {
    if let front = workspace.frontmostApplication,
       front.bundleIdentifier?.lowercased().contains("voiceover") == true {
        key(9, [])
        sleep(2)
    }
    guard let app = workspace.runningApplications.first(where: { $0.executableURL?.lastPathComponent.lowercased() == "fadogen" }) else {
        print("no-app")
        exit(0)
    }
    let element = AXUIElementCreateApplication(app.processIdentifier)
    AXUIElementSetAttributeValue(element, "AXManualAccessibility" as CFString, kCFBooleanTrue)
    AXUIElementSetAttributeValue(element, kAXFrontmostAttribute as CFString, kCFBooleanTrue)
    app.activate(options: [.activateAllWindows])
    sleep(1)
    print(app.isActive ? "active" : "selected")
} else if action == "copy" {
    guard active else { print("reader-off"); exit(0) }
    guard let app = workspace.runningApplications.first(where: { $0.executableURL?.lastPathComponent.lowercased() == "fadogen" }),
          app.isActive else {
        print("no-active-app")
        exit(0)
    }
    let board = NSPasteboard.general
    board.clearContents()
    let count = board.changeCount
    for (code, down) in [(59,true),(58,true),(56,true),(8,true),(8,false),(56,false),(58,false),(59,false)] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(code), keyDown: down)
        if code == 8 { event?.flags = [.maskControl, .maskAlternate, .maskShift] }
        event?.post(tap: .cghidEventTap)
        usleep(65000)
    }
    sleep(1)
    guard board.changeCount != count, let phrase = board.string(forType: .string) else {
        print("no-phrase")
        exit(0)
    }
    print(phrase.localizedCaseInsensitiveContains("Manage processes") ? "name-present" : "other-speech")
    board.clearContents()
}
