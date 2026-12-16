// Spotlight's side of bench/run.sh: queries the Spotlight index in-process
// through MDQuery (the API behind Spotlight, `mdfind`, and Raycast's file
// search), so no process-spawn cost is counted against it.
//
//   spotlight query <root> <q>...   paste + per-keystroke latency per query
//   spotlight apps <q>...           application search latency
//   spotlight fresh <dir>           ms until a newly created file is found
//
// Like the Glint side, every timing includes fetching the paths of the
// first 10 results.

import CoreServices
import Foundation

let runs = 7

func median(_ v: [Double]) -> Double { v.sorted()[v.count / 2] }

func escape(_ s: String) -> String {
    s.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
}

/// Run one synchronous query; returns (milliseconds, result count).
func run(_ query: String, scope: [String]?) -> (Double, Int) {
    let t = DispatchTime.now()
    guard let q = MDQueryCreate(kCFAllocatorDefault, query as CFString, nil, nil) else { return (0, 0) }
    if let scope { MDQuerySetSearchScope(q, scope as CFArray, 0) }
    MDQueryExecute(q, CFOptionFlags(kMDQuerySynchronous.rawValue))
    let n = MDQueryGetResultCount(q)
    for i in 0..<min(n, 10) {
        let item = unsafeBitCast(MDQueryGetResultAtIndex(q, i), to: MDItem.self)
        _ = MDItemCopyAttribute(item, kMDItemPath)
    }
    let ms = Double(DispatchTime.now().uptimeNanoseconds - t.uptimeNanoseconds) / 1e6
    return (ms, n)
}

func nameQuery(_ q: String) -> String { "kMDItemFSName == \"*\(escape(q))*\"cd" }
func appQuery(_ q: String) -> String {
    "kMDItemContentType == \"com.apple.application-bundle\" && kMDItemDisplayName == \"*\(escape(q))*\"cd"
}

func measure(_ q: String, scope: [String]?, make: (String) -> String) -> (Double, Double, Int) {
    _ = run(make(q), scope: scope)  // warm-up
    var paste: [Double] = [], keys: [Double] = [], hits = 0
    for _ in 0..<runs {
        let (ms, n) = run(make(q), scope: scope)
        paste.append(ms); hits = n
        var worst = 0.0
        for end in 1...q.count {
            worst = max(worst, run(make(String(q.prefix(end))), scope: scope).0)
        }
        keys.append(worst)
    }
    return (median(paste), median(keys), hits)
}

let args = Array(CommandLine.arguments.dropFirst())
switch args.first {
case "query":
    let root = args[1]
    for q in args.dropFirst(2) {
        let (p, k, n) = measure(q, scope: [root], make: nameQuery)
        print(String(format: "{\"tool\":\"spotlight\",\"test\":\"query\",\"q\":\"%@\",\"matches\":%d,\"ms\":%.3f,\"worst_key_ms\":%.3f}", escape(q), n, p, k))
    }
case "apps":
    for q in args.dropFirst() {
        let (p, k, n) = measure(q, scope: nil, make: appQuery)
        print(String(format: "{\"tool\":\"spotlight\",\"test\":\"apps\",\"q\":\"%@\",\"matches\":%d,\"ms\":%.3f,\"worst_key_ms\":%.3f}", escape(q), n, p, k))
    }
case "fresh":
    let dir = args[1]
    var times: [Double] = []
    for i in 0..<5 {
        Thread.sleep(forTimeInterval: 0.3)
        let name = "spotfresh\(getpid())x\(i).txt"
        let t = DispatchTime.now()
        FileManager.default.createFile(atPath: dir + "/" + name, contents: Data("x".utf8))
        var found = Double.infinity
        while true {
            let el = Double(DispatchTime.now().uptimeNanoseconds - t.uptimeNanoseconds) / 1e6
            if el > 30_000 { break }
            if run("kMDItemFSName == \"\(name)\"", scope: [dir]).1 > 0 { found = el; break }
            Thread.sleep(forTimeInterval: 0.005)
        }
        times.append(found)
    }
    print(String(format: "{\"tool\":\"spotlight\",\"test\":\"fresh\",\"ms\":%.1f}", median(times)))
default:
    FileHandle.standardError.write("usage: spotlight query|apps|fresh ...\n".data(using: .utf8)!)
}
