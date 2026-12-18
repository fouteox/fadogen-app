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

guard let app = NSWorkspace.shared.runningApplications.first(where: { $0.executableURL?.lastPathComponent.lowercased() == "fadogen" }) else {
    print("no-window")
    exit(0)
}
let root = AXUIElementCreateApplication(app.processIdentifier)
var items = [root]
if let current = attribute(root, kAXFocusedUIElementAttribute), CFGetTypeID(current) == AXUIElementGetTypeID() {
    items.append(current as! AXUIElement)
}
var visits = 0
while let item = items.popLast(), visits < 800 {
    visits += 1
    let named = [kAXTitleAttribute, kAXDescriptionAttribute, kAXHelpAttribute].contains {
        attribute(item, $0) as? String == "Manage processes"
    }
    let role = attribute(item, kAXRoleAttribute) as? String
    if role == kAXButtonRole && named {
        print(attribute(item, kAXFocusedAttribute) as? Bool == true ? "focused" : "found")
        exit(0)
    }
    if let children = attribute(item, kAXChildrenAttribute) as? [AXUIElement] {
        items.append(contentsOf: children)
    }
}
print("no-match")
