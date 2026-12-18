import Foundation
import Vision
import ImageIO
if ProcessInfo.processInfo.environment["RUNNER_ENVIRONMENT"] != "github-hosted" {exit(2)}
var prev=""
for filename in CommandLine.arguments.dropFirst() {
  autoreleasepool {
    let url=URL(fileURLWithPath:filename)
    guard let src=CGImageSourceCreateWithURL(url as CFURL,nil),let img=CGImageSourceCreateImageAtIndex(src,0,nil),let panel=img.cropping(to:CGRect(x:102,y:594,width:595,height:102)) else{return}
    let req=VNRecognizeTextRequest()
    req.recognitionLevel = .accurate
    let handler=VNImageRequestHandler(cgImage:panel)
    try? handler.perform([req])
    let line=(req.results ?? []).compactMap{$0.topCandidates(1).first?.string}.joined(separator:" ")
    if !line.isEmpty && line != prev {print("panel",filename,String(line.prefix(280)));prev=line}
  }
}
