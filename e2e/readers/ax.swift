import AppKit
import ApplicationServices

guard AXIsProcessTrusted() else {
    print("not-authorized")
    exit(0)
}

func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else {
        return nil
    }
    return value
}

guard let app = NSWorkspace.shared.frontmostApplication,
      app.executableURL?.lastPathComponent.lowercased() == "fadogen",
      let value = attribute(AXUIElementCreateApplication(app.processIdentifier), kAXFocusedUIElementAttribute),
      CFGetTypeID(value) == AXUIElementGetTypeID() else {
    print("no-focused-element")
    exit(0)
}
let button = value as! AXUIElement
let named = [kAXTitleAttribute, kAXDescriptionAttribute].contains {
    attribute(button, $0) as? String == "Manage processes"
}
let role = attribute(button, kAXRoleAttribute) as? String
print(role == kAXButtonRole && named ? "focused" : "no-match")
