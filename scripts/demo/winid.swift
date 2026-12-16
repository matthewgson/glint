import CoreGraphics
let owner = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "glint"
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
for w in list where (w[kCGWindowOwnerName as String] as? String) == owner {
  let b = w[kCGWindowBounds as String] as! [String: Any]
  if (w[kCGWindowLayer as String] as? Int ?? 0) > 0 && (b["Height"] as? Double ?? 0) > 30 { print(w[kCGWindowNumber as String]!); break }
}
