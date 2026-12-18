import AppKit
import ApplicationServices
import Foundation
func note(_ text:String){print(text);fflush(stdout)}
func pump(_ secs:Double) {
    let end=Date().addingTimeInterval(secs)
    while end.timeIntervalSinceNow > 0 {RunLoop.main.run(until: Date().addingTimeInterval(min(0.06,end.timeIntervalSinceNow)))}
}
func attr(_ item:AXUIElement,_ name:String)->CFTypeRef?{
    var value:CFTypeRef?
    guard AXUIElementCopyAttributeValue(item,name as CFString,&value) == .success else {return nil}
    return value
}
func walk(_ app:NSRunningApplication, max:Int=250, visit:(AXUIElement,String)->Bool) {
    var stack=[AXUIElementCreateApplication(app.processIdentifier)], seen=0
    while let el=stack.popLast(),seen<max{
        seen+=1
        let role=attr(el,"AXRole") as? String ?? ""
        if visit(el,role){return}
        if let children=attr(el,"AXChildren") as? [AXUIElement]{stack+=children}
    }
}
let ws=NSWorkspace.shared
let test="local.fadogen.audit.test"
let prefix="/private/tmp/fg-mac-native/"
func front()->Bool{ws.frontmostApplication?.bundleIdentifier==test}
func tools()->[NSRunningApplication]{ws.runningApplications.filter{ $0.bundleIdentifier?.lowercased().contains("voiceover")==true || $0.executableURL?.lastPathComponent=="VoiceOver"}}
func toggle(){
    for d in [true,false]{
        let e=CGEvent(keyboardEventSource:nil,virtualKey:96,keyDown:d)
        e?.flags=[.maskCommand,.maskSecondaryFn]
        e?.post(tap:.cghidEventTap)
        pump(0.12)
    }
}
func status()->Bool{ws.isVoiceOverEnabled}
let env=ProcessInfo.processInfo.environment
guard env["GITHUB_EVENT_NAME"]=="workflow_dispatch",env["RUNNER_ENVIRONMENT"]=="github-hosted",env["GITHUB_REF"]=="refs/heads/codex/edge-vohost" else {exit(2)}
let op=CommandLine.arguments[1]
func shortcut(_ code: CGKeyCode,_ mods: [(CGKeyCode, CGEventFlags)]) {
    var flags=CGEventFlags()
    func send(_ k:CGKeyCode,_ down:Bool) {
        let e=CGEvent(keyboardEventSource:nil,virtualKey:k,keyDown:down)
        e?.flags=flags
        e?.post(tap:.cghidEventTap)
        usleep(65000)
    }
    for (k,m) in mods {flags.insert(m);send(k,true)}
    send(code,true)
    send(code,false)
    for (k,m) in mods.reversed() {flags.remove(m);send(k,false)}
}
if op=="accept" {shortcut(36,[]);exit(0)}
if op=="caption" {shortcut(109,[(59,.maskControl),(58,.maskAlternate),(55,.maskCommand),(63,.maskSecondaryFn)]);exit(0)}
if op=="esc" {shortcut(53,[]);exit(0)}
if op=="toggle" {toggle();exit(0)}
if op=="inspect" || op=="enable" {
    print("trusted",AXIsProcessTrusted(),"VO",status(),"reader count",tools().count,"front",front(),"active",ws.frontmostApplication?.bundleIdentifier ?? "none")
    for vo in tools(){
        walk(vo){ el,role in
            if role=="AXButton",let title=attr(el,"AXTitle") as? String {
                print("button",title)
                if op=="enable",["Use VoiceOver","Turn On VoiceOver","Enable VoiceOver"].contains(title){
                    print("pressed",AXUIElementPerformAction(el,kAXPressAction as CFString).rawValue)
                    return true
                }
            }
            return false
        }
    }
} else if op=="phrase" {
    for app in NSRunningApplication.runningApplications(withBundleIdentifier:test) {
        let target=AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetAttributeValue(target,"AXManualAccessibility" as CFString,kCFBooleanTrue)
    }
    let board=NSPasteboard.general
    board.clearContents()
    shortcut(8,[(59,.maskControl),(58,.maskAlternate),(56,.maskShift)])
    pump(0.6)
    let speech=board.string(forType:.string) ?? ""
    let words=["manage processes","process name","command","port","serve on the project domain","save","65535","65536","invalid","whole number","indicated range","button","field","dialog"]
    print("voice",status(),"length",speech.count,"hits",words.filter{speech.lowercased().contains($0)})
    board.clearContents()
    for reader in tools() {
        var roles=Set<String>()
        walk(reader){el,role in
            roles.insert(role)
            for k in ["AXValue","AXTitle","AXDescription"] {
                guard let value=attr(el,k) as? String else{continue}
                let hits=words.filter{value.lowercased().contains($0)}
                if !hits.isEmpty {print("caption",role,hits)}
            }
            return false
        }
        print("roles",roles)
    }
    for a in NSRunningApplication.runningApplications(withBundleIdentifier:test) {
        if let focus=attr(AXUIElementCreateApplication(a.processIdentifier),"AXFocusedUIElement"){
            let ax=focus as! AXUIElement
            for key in ["AXRole","AXTitle","AXDescription","AXHelp","AXInvalid","AXDOMIdentifier","AXValue","AXDescription"] {if let v=attr(ax,key) as? String {print(key,String(v.prefix(105)))}}
        }
    }
}
