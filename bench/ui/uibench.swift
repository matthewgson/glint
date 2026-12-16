// End-to-end launcher benchmark: keystroke-to-photon latency and result
// quality, measured identically for any launcher (Glint, Raycast, ...).
//
// It posts real key events (the launcher's hotkey, then the query one key at
// a time), records the launcher area of the main display with ScreenCaptureKit
// at the display's refresh rate, and times each step from the moment the
// event was posted to the display timestamp of the frames that changed.
// After each query it OCRs the final frame (Vision) to see what was listed.
//
// TAKES OVER KEYBOARD AND SCREEN while it runs. Needs Accessibility (to post
// events) and Screen Recording permission for the terminal running it.
//
//   uibench <launcher> <mode> <queries,comma,separated> <reps> <out.jsonl> [targets,…]
//     launcher: glint | raycast | spotlight
//     mode:     root | files      (files: Raycast's "Search Files" command)

import AppKit
import CoreGraphics
import CoreMedia
import Foundation
import ScreenCaptureKit
import Vision

setvbuf(stdout, nil, _IOLBF, 0)

// MARK: - time

var timebase = mach_timebase_info_data_t()
mach_timebase_info(&timebase)
func ms(_ dt: UInt64) -> Double { Double(dt) * Double(timebase.numer) / Double(timebase.denom) / 1e6 }
func now() -> UInt64 { mach_absolute_time() }
func sleep(_ s: Double) { Thread.sleep(forTimeInterval: s) }

// MARK: - keys

let keycodes: [Character: CGKeyCode] = [
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12,
    "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23,
    "9": 25, "7": 26, "8": 28, "0": 29, "o": 31, "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40,
    "n": 45, "m": 46, " ": 49, "-": 27, ".": 47,
]
let src = CGEventSource(stateID: .hidSystemState)

func press(_ code: CGKeyCode, _ flags: CGEventFlags = [], text: String? = nil) {
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down)!
        e.flags = flags
        if let text {
            let u = Array(text.utf16)
            e.keyboardSetUnicodeString(stringLength: u.count, unicodeString: u)
        }
        e.post(tap: .cghidEventTap)
        if down { usleep(8000) }
    }
}
func type(_ ch: Character) { press(keycodes[Character(ch.lowercased())] ?? 0, text: String(ch)) }
let esc: CGKeyCode = 53

// MARK: - screen recording

struct Change { let t: UInt64; let w: Int; let h: Int }

final class Recorder: NSObject, SCStreamOutput {
    let lock = NSLock()
    var changes: [Change] = []
    var prev: [UInt8] = []
    var last: CGImage?
    var width = 0, height = 0

    func stream(_ stream: SCStream, didOutputSampleBuffer sb: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen,
              let atts = CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
              let info = atts.first,
              let raw = info[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
              let t = info[.displayTime] as? UInt64,
              let pb = sb.imageBuffer else { return }
        CVPixelBufferLockBaseAddress(pb, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pb, .readOnly) }
        let w = CVPixelBufferGetWidth(pb), h = CVPixelBufferGetHeight(pb)
        let bpr = CVPixelBufferGetBytesPerRow(pb)
        let base = CVPixelBufferGetBaseAddress(pb)!.assumingMemoryBound(to: UInt8.self)
        var cur = [UInt8](repeating: 0, count: w * h)
        for y in 0..<h {
            let row = base + y * bpr
            for x in 0..<w { // luma-ish: B+G+R / 3
                let p = row + x * 4
                cur[y * w + x] = UInt8((Int(p[0]) + Int(p[1]) + Int(p[2])) / 3)
            }
        }
        var minX = w, minY = h, maxX = -1, maxY = -1
        if prev.count == cur.count {
            for y in 0..<h {
                for x in 0..<w where abs(Int(cur[y * w + x]) - Int(prev[y * w + x])) > 12 {
                    if x < minX { minX = x }; if x > maxX { maxX = x }
                    if y < minY { minY = y }; if y > maxY { maxY = y }
                }
            }
        }
        var img: CGImage?
        let ci = CIImage(cvPixelBuffer: pb)
        img = CIContext().createCGImage(ci, from: ci.extent)
        lock.lock()
        if maxX >= 0 { changes.append(Change(t: t, w: maxX - minX + 1, h: maxY - minY + 1)) }
        prev = cur; last = img; width = w; height = h
        lock.unlock()
    }

    /// Changes after `t0` and before `t1`, ignoring a blinking caret (a
    /// sliver a few pixels wide).
    func changes(_ t0: UInt64, _ t1: UInt64) -> [Change] {
        lock.lock(); defer { lock.unlock() }
        return changes.filter { $0.t > t0 && $0.t <= t1 && !($0.w <= 4 && $0.h <= 60) }
    }
    func snapshot() -> CGImage? { lock.lock(); defer { lock.unlock() }; return last }
}

/// OCR the frame into visual rows (top to bottom), each row's pieces joined
/// left to right.
func ocr(_ img: CGImage) -> [String] {
    let req = VNRecognizeTextRequest()
    req.recognitionLevel = .accurate
    req.usesLanguageCorrection = false
    try? VNImageRequestHandler(cgImage: img).perform([req])
    let obs = (req.results ?? []).sorted { $0.boundingBox.midY > $1.boundingBox.midY }
    var rows: [(y: CGFloat, parts: [(x: CGFloat, s: String)])] = []
    for o in obs {
        guard let s = o.topCandidates(1).first?.string else { continue }
        let y = o.boundingBox.midY, x = o.boundingBox.minX
        if let i = rows.indices.last, abs(rows[i].y - y) < 0.012 {
            rows[i].parts.append((x, s))
        } else {
            rows.append((y, [(x, s)]))
        }
    }
    return rows.map { $0.parts.sorted { $0.x < $1.x }.map(\.s).joined(separator: "  ") }
}

/// Section headers and chrome that are not results.
let headers = ["files", "recent files", "applications", "folders", "commands", "settings", "claude code", "calculator",
               "results", "suggestions", "favorites", "recent", "documents", "images", "commands & settings"]
func isHeader(_ row: String) -> Bool {
    let r = row.lowercased().trimmingCharacters(in: .whitespaces)
    return headers.contains(r) || r.count <= 2
}

// MARK: - main

let a = CommandLine.arguments
guard a.count >= 6 else {
    print("usage: uibench <glint|raycast|spotlight> <root|files> <q1,q2,…> <reps> <out.jsonl> [target1,…]")
    exit(2)
}
let launcher = a[1], mode = a[2]
let queries = a[3].split(separator: ",").map(String.init)
let reps = Int(a[4]) ?? 3
let outPath = a[5]
let targets = a.count > 6 ? a[6].split(separator: ",").map(String.init) : []
let gap = 0.40 // seconds between keystrokes: long enough to see each settle

guard CGPreflightPostEventAccess(), CGPreflightScreenCaptureAccess() else {
    print("needs Accessibility and Screen Recording permission"); exit(1)
}
// Display: the built-in panel (120 Hz on recent MacBook Pros) unless
// UIBENCH_DISPLAY=main; in watch mode, the display under the mouse.
func pickDisplay() -> CGDirectDisplayID {
    var ids = [CGDirectDisplayID](repeating: 0, count: 8)
    var n: UInt32 = 0
    if CommandLine.arguments[1] == "watch" {
        let p = CGEvent(source: nil)!.location
        CGGetDisplaysWithPoint(p, 8, &ids, &n)
        if n > 0 { return ids[0] }
    }
    if ProcessInfo.processInfo.environment["UIBENCH_DISPLAY"] != "main" {
        CGGetActiveDisplayList(8, &ids, &n)
        if let b = ids.prefix(Int(n)).first(where: { CGDisplayIsBuiltin($0) != 0 }) { return b }
    }
    return CGMainDisplayID()
}
let display = pickDisplay()
let bounds = CGDisplayBounds(display)
let hz = CGDisplayCopyDisplayMode(display)?.refreshRate ?? 0
print("display \(display): \(Int(bounds.width))x\(Int(bounds.height)) pt @ \(Int(hz)) Hz")
let home = CGPoint(x: bounds.midX, y: bounds.midY)
if launcher != "watch" {
    CGWarpMouseCursorPosition(home) // launchers open on the mouse's screen
}
/// The run stops the moment someone touches the mouse.
func userIsBack() -> Bool {
    let p = CGEvent(source: nil)!.location
    return abs(p.x - home.x) > 3 || abs(p.y - home.y) > 3
}

let content = try await SCShareableContent.current
guard let scDisplay = content.displays.first(where: { $0.displayID == display }) else { exit(1) }
let filter = SCContentFilter(display: scDisplay, excludingWindows: [])
let cfg = SCStreamConfiguration()
let region = CGRect(x: bounds.width * 0.15, y: bounds.height * 0.05, width: bounds.width * 0.70, height: bounds.height * 0.72)
cfg.sourceRect = region
cfg.width = Int(region.width)
cfg.height = Int(region.height)
cfg.minimumFrameInterval = CMTime(value: 1, timescale: 240)
cfg.queueDepth = 8
cfg.showsCursor = false
cfg.pixelFormat = kCVPixelFormatType_32BGRA
let rec = Recorder()
let watchOnly = launcher == "watch" // passive self-test: record only, post nothing
let stream = SCStream(filter: filter, configuration: cfg, delegate: nil)
try stream.addStreamOutput(rec, type: .screen, sampleHandlerQueue: DispatchQueue(label: "frames", qos: .userInteractive))
let started = DispatchSemaphore(value: 0)
stream.startCapture { err in
    if let err { print("capture failed: \(err)"); exit(1) }
    started.signal()
}
started.wait()
sleep(1.0)

let out = FileHandle(forWritingAtPath: outPath) ?? {
    FileManager.default.createFile(atPath: outPath, contents: nil)
    return FileHandle(forWritingAtPath: outPath)!
}()
out.seekToEndOfFile()
func emit(_ d: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: d, options: [.sortedKeys])
    out.write(data); out.write("\n".data(using: .utf8)!)
}

/// Is the launcher's panel on screen? Every key except the hotkey is sent
/// only while it is, so no keystroke can land in another app (e.g. the
/// terminal running this benchmark, where Esc would interrupt it).
let owner = ["glint": "glint", "raycast": "Raycast", "spotlight": "Spotlight"][launcher] ?? launcher
func launcherVisible() -> Bool {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    return list.contains { w in
        let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
        return (w[kCGWindowOwnerName as String] as? String) == owner
            && (w[kCGWindowLayer as String] as? Int ?? 0) > 0
            && (b["Height"] as? Double ?? 0) > 40 // panels, not menu-bar items
            && (w[kCGWindowAlpha as String] as? Double ?? 1) > 0.01
    }
}

/// Send a key only if the launcher is still showing.
@discardableResult
func guarded(_ send: () -> Void) -> Bool {
    guard launcherVisible() else { return false }
    send()
    return true
}

func close() {
    for _ in 0..<3 {
        guard guarded({ press(esc) }) else { break }
        sleep(0.35)
    }
    sleep(0.4)
}

func waitVisible(_ timeout: Double) -> Bool {
    let end = Date().addingTimeInterval(timeout)
    while Date() < end { if launcherVisible() { return true }; sleep(0.02) }
    return false
}

/// Raycast's *Search Files*, opened as a user would: ⌘Space, type the
/// command name, check on screen that it is the top result, ↩. (Its deeplink
/// asks for confirmation when triggered from outside Raycast.)
func openRaycastSearchFiles() -> Bool {
    press(49, .maskCommand)
    guard waitVisible(1.5) else { return false }
    sleep(0.2)
    guarded { press(0, .maskCommand, text: "a") }; usleep(60000); guarded { press(51) }
    for ch in "search files" {
        guard guarded({ type(ch) }) else { return false }
        usleep(35000)
    }
    sleep(0.7)
    guard let img = rec.snapshot() else { return false }
    let rows = ocr(img).dropFirst().filter { !isHeader($0) }
    let squash = { (s: String) in s.lowercased().filter { $0.isLetter } }
    guard let top = rows.first, squash(top).hasPrefix("searchfiles") else {
        print("Search Files is not Raycast's top result (saw \(rows.first ?? "nothing")); not pressing ↩")
        return false
    }
    guard guarded({ press(36) }) else { return false }
    sleep(0.9)
    return launcherVisible()
}

func open() -> UInt64? {
    let t = now()
    switch (launcher, mode) {
    case ("raycast", "files"):
        if !openRaycastSearchFiles() { return nil }
    case ("raycast", _): press(49, .maskCommand)
    case ("glint", _): press(49, .maskAlternate)
    case ("spotlight", _): press(49, [.maskCommand, .maskAlternate]) // set via SPOTLIGHT_SHORTCUT if needed
    default: break
    }
    return t
}

if watchOnly {
    let t0 = now()
    sleep(Double(reps))
    for c in rec.changes(t0, now()) { print(String(format: "%8.1f ms  %4dx%-4d", ms(c.t - t0), c.w, c.h)) }
    if let img = rec.snapshot() { for l in ocr(img) { print("ocr:", l) } }
    exit(0)
}
close()
for rep in 0..<reps {
    for (qi, q) in queries.enumerated() {
        if userIsBack() {
            close()
            print("mouse moved: stopping so you get your Mac back")
            exit(3)
        }
        let t0 = open() ?? 0
        sleep(1.0)
        let opened = t0 == 0 || mode == "files" && launcher == "raycast" ? [] : rec.changes(t0, now())
        guard t0 != 0, launcherVisible() else {
            close()
            print("\(launcher): panel did not open for \(q); skipping (no keys sent)")
            emit(["launcher": launcher, "mode": mode, "q": q, "rep": rep, "open_failed": true])
            continue
        }
        // Clear any text left from a previous session (Raycast can keep it).
        guarded { press(0, .maskCommand, text: "a") }; usleep(60000); guarded { press(51) }; sleep(0.5)
        var keys: [[String: Double]] = []
        for (i, ch) in q.enumerated() {
            let t = now()
            guard guarded({ type(ch) }) else { break }
            // The last keystroke gets longer: results that arrive late count.
            sleep(i == q.count - 1 ? 1.5 : gap)
            let cs = rec.changes(t, now())
            if let first = cs.first, let lastC = cs.last {
                keys.append(["echo_ms": ms(first.t - t), "settle_ms": ms(lastC.t - t)])
            } else {
                keys.append(["echo_ms": -1, "settle_ms": -1])
            }
        }
        var lines: [String] = []
        if let img = rec.snapshot() { lines = ocr(img) }
        var row: [String: Any] = ["launcher": launcher, "mode": mode, "q": q, "rep": rep, "keys": keys]
        if let f = opened.first, let l = opened.last {
            row["open_first_ms"] = ms(f.t - t0); row["open_settle_ms"] = ms(l.t - t0)
        }
        if qi < targets.count, !targets[qi].isEmpty {
            let target = targets[qi].lowercased()
            // Rank among result rows: skip the search field (first row) and headers.
            let results = lines.dropFirst().filter { !isHeader($0) }
            row["target"] = targets[qi]
            let norm = { (s: String) in s.lowercased().filter { $0.isLetter || $0.isNumber } }
            row["target_line"] = results.firstIndex { norm($0).contains(norm(target)) }.map { $0 + 1 } ?? -1
        }
        row["ocr"] = Array(lines.prefix(14))
        emit(row)
        print("\(launcher)/\(mode) \(q) rep\(rep): open \(row["open_settle_ms"] ?? "-") ms, keys \(keys.map { Int($0["settle_ms"]!) })")
        close()
    }
}
let stopped = DispatchSemaphore(value: 0)
stream.stopCapture { _ in stopped.signal() }
stopped.wait()
