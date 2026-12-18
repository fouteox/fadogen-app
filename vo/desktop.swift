import AppKit
import WebKit
import QuartzCore
import ApplicationServices
import Foundation

func note(_ text:String){print(text);fflush(stdout)}
func pump(_ secs:Double) {
    let end=Date().addingTimeInterval(secs)
    while end.timeIntervalSinceNow > 0 {
        if let event=NSApp.nextEvent(matching:.any,until:Date().addingTimeInterval(min(0.02,end.timeIntervalSinceNow)),inMode:.default,dequeue:true){NSApp.sendEvent(event)}
        NSApp.updateWindows()
        CATransaction.flush()
    }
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
let me=NSRunningApplication.current
let app=NSApplication.shared
let mode=CommandLine.arguments.last ?? "check"
let origin=URL(string:"http://127.0.0.1:4631/extra.html?path=/projects/project%3Fspace%3Ddevelopment&os=macos&state=manual&case=manual&light=1&lang=en")!
let startVO=ws.isVoiceOverEnabled
let oldFront=ws.frontmostApplication
let screen=NSRect(x:0,y:0,width:950,height:650)
let win=NSWindow(contentRect:screen, styleMask:[.titled,.closable,.resizable],backing:.buffered,defer:false)
let config=WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
let view=WKWebView(frame:screen,configuration:config)
func js(_ script:String)->String{
    var done=false
    var value="timeout"
    view.evaluateJavaScript(script){ answer,error in
        value = error != nil ? "js-error" : (answer.map{String(describing:$0)} ?? "ok")
        done=true
    }
    let end=Date().addingTimeInterval(3)
    while !done && end.timeIntervalSinceNow>0{pump(0.03)}
    return value
}
func front()->Bool{ win.isKeyWindow }
func key(_ code:CGKeyCode,flags:CGEventFlags=[]){
    guard front() else{return}
    let character=code==48 ? "\t":"\u{1b}"
    for down in [true,false]{
        if let event=NSEvent.keyEvent(with:down ? .keyDown:.keyUp, location:.zero, modifierFlags:[], timestamp:ProcessInfo.processInfo.systemUptime, windowNumber:win.windowNumber, context:nil, characters:character, charactersIgnoringModifiers:character,isARepeat:false,keyCode:code){
            win.sendEvent(event)
        }
        pump(0.08)
    }
}
func statusVO()->Bool{ws.isVoiceOverEnabled}
func display(){
    note("screen \(NSScreen.screens.count) dpr \(win.backingScaleFactor) window \(win.frame) web "+js("[innerWidth,innerHeight,devicePixelRatio].join('x')"))
}
let manage="button[aria-label=\"Manage processes\"]"
let script="""
window.fg = {
  control: function(n){return document.querySelector(n==='manager'?'button[aria-label="Manage processes"]':(n==='save'?'[role="dialog"] button[type=submit]':'[role="dialog"] input[name="'+n+'"]'))},
  focus: function(n){const e=this.control(n);e?.focus();return this.is(n)},
  is: function(n){return document.hasFocus() && document.activeElement===this.control(n)},
  fill: function(n,v){const e=this.control(n);Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);e.dispatchEvent(new Event('input',{bubbles:true}));return e.value===v},
  visible: function(n){let el=this.control(n),b=el.getBoundingClientRect();return b.width>0&&b.height>0&&b.top>=0&&b.bottom<=innerHeight+1&&el.contains(document.elementFromPoint(b.left+b.width/2,b.top+b.height/2))}
};
!!window.fg.control('manager')
"""
func attach()->Bool{
    app.setActivationPolicy(.regular)
    win.title="Fadogen · Vérification locale"
    win.isReleasedWhenClosed=false
    win.contentView=view
    win.center()
    app.finishLaunching()
    win.makeKeyAndOrderFront(nil)
    app.activate(ignoringOtherApps:true)
    win.makeFirstResponder(view)
    view.load(URLRequest(url:origin))
    for _ in 0..<90 {
        pump(0.15)
        if !view.isLoading && js("!!document.querySelector('button[aria-label=\"Manage processes\"]:not(:disabled)')")=="1"{break}
    }
    pump(0.17)
    win.makeKeyAndOrderFront(nil)
    win.makeFirstResponder(view)
    app.activate(ignoringOtherApps:true)
    pump(0.7)
    note("key=\(win.isKeyWindow) active=\(app.isActive) frontExists=\(ws.frontmostApplication != nil) me=\(me.isActive) focus="+js("document.hasFocus()"))
    let ok=js(script)
    note("ready=\(ok) front=\(front()) trusted=\(AXIsProcessTrusted()) vo=\(statusVO())")
    display()
    guard ok=="1" && front() else{return false}
    return js("fg.focus('manager')")=="1"
}
func closeWindow(){
    note("closing front=\(front())")
    let restore=front()
    win.orderOut(nil)
    if restore {oldFront?.activate(options:[])}
    pump(0.2)
}
func steps(_ check:(String)->Void){
    func seek(_ field:String)->Bool{
        if js("fg.is('\(field)')") != "1" {note("assist "+field);_ = js("fg.focus('\(field)')");pump(0.4)}
        let ok=js("fg.is('\(field)') && fg.visible('\(field)')")=="1"
        note("focus \(field)=\(ok)")
        return ok
    }
    guard front(),seek("manager") else{return}
    check("manager")
    guard front() else{return}
    _ = js("fg.control('manager').click();true")
    pump(0.6)
    for (n,v) in [("name","worker"),("command","npm run dev"),("port","65536"),("domain",""),("save","")] {
        guard front(),seek(n) else{return}
        check(n)
        if !v.isEmpty { _=js("fg.fill('\(n)','\(v)')");pump(0.25) }
        if n=="port" {check("direct");note("direct submit="+js("fg.control('port').ariaInvalid"));break}
        if n=="save"{break}
        guard front() else{return}
        key(48)
        pump(0.17)
    }
    guard front() else{return}

    pump(0.11)
    note("invalid="+js("fg.is('port') && fg.visible('port') && fg.control('port').ariaInvalid==='true' && document.getElementById(fg.control('port').getAttribute('aria-describedby'))?.textContent.includes('whole number')"))
    check("invalid")
    guard front() else{return}
    note("before escape="+js("[document.activeElement.tagName,document.activeElement.name,!!document.querySelector('[role=dialog]'),document.hasFocus()].join(',')"))
    try! "esc".write(toFile:"/private/tmp/fg-ci/stage",atomically:true,encoding:.utf8)
    pump(2)
    if js("!!document.querySelector('[role=dialog]')")=="1"{note("retry escape");key(53)}
    pump(1)
    note("escape state="+js("[document.activeElement.tagName,document.activeElement.name,!!document.querySelector('[role=dialog]'),document.hasFocus()].join(',')"))
    if js("!!document.querySelector('[role=dialog]')")=="1" {
        note("assisted escape")
        _=js("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',code:'Escape',bubbles:true,cancelable:true}))")
        pump(1)
    }
    note("after escape="+js("[document.activeElement.tagName,document.activeElement.name,!!document.querySelector('[role=dialog]'),document.hasFocus()].join(',')"))
    note("restored="+js("!document.querySelector('[role=dialog]') && fg.is('manager')"))
    check("return")
}
if attach() {
  let dir="/private/tmp/fg-ci/"
  try! "ready".write(toFile:dir+"ready",atomically:true,encoding:.utf8)
  for _ in 0..<900 {
    pump(0.1)
    if FileManager.default.fileExists(atPath:dir+"start") {break}
  }
  win.makeKeyAndOrderFront(nil)
  app.activate(ignoringOtherApps:true)
  win.makeFirstResponder(view)
  pump(1)
  _=js("fg.control('manager').blur();true")
  pump(0.2)
  steps { n in
      note("stage "+n+" vo=\(statusVO())")
      try! n.write(toFile:dir+"stage",atomically:true,encoding:.utf8)
      for _ in 0..<185 {
          pump(0.1)
          if FileManager.default.fileExists(atPath:dir+n) {break}
      }
  }
  try! "done".write(toFile:dir+"stage",atomically:true,encoding:.utf8)
}
closeWindow()
