import AVKit
import AppKit

/// Watching a torrent's video while HyperDownload fetches it (rf-app look/stream.rs): the add-on
/// serves the file at a local address with ranges, fetching the pieces asked for first. What
/// macOS plays itself (MP4, MOV, M4V) opens in a player window; anything else (MKV, AVI…) goes
/// to IINA or VLC when one is installed, which play the address the same way.
@MainActor
enum StreamPlayer {
    nonisolated private static let videos: Set<String> = ["mp4", "m4v", "mov", "mkv", "avi", "webm", "ts", "m2ts", "wmv", "flv", "mpg", "mpeg", "ogv", "3gp"]
    private static let native: Set<String> = ["mp4", "m4v", "mov"]
    /// IINA, then VLC.
    private static let players = ["com.colliderli.iina", "org.videolan.vlc"]
    private static var windows: [NSWindow] = []

    nonisolated static func canWatch(_ path: String) -> Bool { videos.contains((path as NSString).pathExtension.lowercased()) }

    static func play(_ url: URL, name: String) {
        // only the add-on's own stream on this machine (as on Windows)
        guard url.scheme == "http", url.host == "127.0.0.1" else { return }
        if native.contains((name as NSString).pathExtension.lowercased()) { return openWindow(url, name: name) }
        if let app = players.lazy.compactMap({ NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) }).first {
            NSWorkspace.shared.open([url], withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
            return
        }
        let a = NSAlert()
        a.messageText = String(localized: "macOS can’t play this video itself")
        a.informativeText = String(localized: "“\(name)” can be watched while it downloads with IINA or VLC, once one of them is installed. The file opens as usual when it has finished.")
        a.runModal()
    }

    private static func openWindow(_ url: URL, name: String) {
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 540), styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView], backing: .buffered, defer: false)
        w.title = name
        w.isReleasedWhenClosed = false
        let view = AVPlayerView()
        view.controlsStyle = .floating
        view.allowsPictureInPicturePlayback = true
        let player = AVPlayer(url: url)
        view.player = player
        w.contentView = view
        w.center()
        windows.append(w)
        var token: NSObjectProtocol?
        token = NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: w, queue: .main) { _ in
            MainActor.assumeIsolated {
                player.pause()
                windows.removeAll { $0 === w }
                if let token { NotificationCenter.default.removeObserver(token) }
            }
        }
        w.makeKeyAndOrderFront(nil)
        player.play()
    }
}

/// HyperDownload's page (rf-app downloads_view.rs, `rustyfiles:downloads`, the sidebar's row
/// above Trash once the add-on is installed): what is downloading, with pause, resume and stop,
/// and what was downloaded. The running add-on is asked every 0.6 s while the page is shown; it
/// is never started from here (a page that only looks must not start it).
@MainActor
final class DownloadsPageView: FlippedView {
    /// A download the add-on is working on (downloads_view.rs `Live`).
    struct Live: Equatable {
        var gid: String
        var torrent: Bool
        var name: String
        var status: String
        var total: UInt64
        var done: UInt64
        var speed: UInt64
        var links: UInt64
        var error: String
        var choosing: Bool
        var seeding: Bool
        var uploaded: UInt64
        var searching: Bool

        init(_ v: [String: Any]) {
            func num(_ k: String) -> UInt64 { (v[k] as? String).flatMap { UInt64($0) } ?? (v[k] as? NSNumber)?.uint64Value ?? 0 }
            torrent = v["hdKind"] as? String == "torrent"
            let file = ((v["files"] as? [[String: Any]])?.first?["path"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            if torrent {
                let title = (v["hdTitle"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                name = title ?? ((v["bittorrent"] as? [String: Any]).flatMap { ($0["info"] as? [String: Any])?["name"] as? String }) ?? ""
            } else {
                let uri = (((v["files"] as? [[String: Any]])?.first?["uris"] as? [[String: Any]])?.first?["uri"] as? String)
                name = file.map { ($0 as NSString).lastPathComponent } ?? uri.map(HyperDownload.label(of:)) ?? ""
            }
            gid = v["gid"] as? String ?? ""
            status = v["status"] as? String ?? ""
            total = num("totalLength")
            done = num("completedLength")
            speed = num("downloadSpeed")
            links = num("connections")
            error = v["errorMessage"] as? String ?? ""
            choosing = v["hdChoice"] as? Bool == true
            seeding = v["hdSeeding"] as? Bool == true
            uploaded = num("uploadLength")
            // a magnet still getting its file list from the peers (downloads_view.rs `is_searching`)
            searching = torrent && status == "waiting" && total == 0 && !choosing && error.isEmpty
        }
    }

    private let addLink = PlainButton(String(localized: "Add link"), action: nil)
    private let scroll = NSScrollView()
    private let content = DrawnView()
    private var liveRows: [String: LiveRowView] = [:]
    private var doneRows: [DoneRowView] = []
    private var live: [Live]?
    private var finished: [DownloadsHistory.Entry] = []
    private var free: Int64?
    private var timer: Timer?
    private var fetching = false
    private var rpc: HyperDownload.Rpc?

    private static let liveH: CGFloat = 62
    private static let doneH: CGFloat = 44
    private static let headH: CGFloat = 64
    private static let sectionH: CGFloat = 40

    override init(frame: NSRect) {
        super.init(frame: frame)
        addLink.action = { [weak self] in
            let downloads = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0]
            HyperDownload.askLink(into: downloads, window: self?.window)
        }
        content.drawer = { [weak self] in self?.drawContent() }
        scroll.documentView = content
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.scrollerStyle = .overlay
        [addLink, scroll].forEach(addSubview)
        NotificationCenter.default.addObserver(self, selector: #selector(statusChanged), name: .rfStatusCenterChanged, object: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    /// Shown: the add-on is asked at once and then every 0.6 s.
    func start() {
        readFinished()
        poll()
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in MainActor.assumeIsolated { self?.poll() } }
    }

    override func viewDidHide() {
        super.viewDidHide()
        timer?.invalidate()
        timer = nil
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { timer?.invalidate(); timer = nil }
    }

    /// A download of ours ended (a card changed): the finished list is read again.
    @objc private func statusChanged() {
        guard !isHidden else { return }
        let before = finished.map(\.label)
        readFinished()
        if finished.map(\.label) != before { rebuild() }
    }

    private func readFinished() {
        finished = DownloadsHistory.all.filter { $0.finished != nil }
        let downloads = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0]
        free = (try? downloads.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]))?.volumeAvailableCapacityForImportantUsage
    }

    private func poll() {
        guard !fetching else { return }
        fetching = true
        let known = rpc
        Task.detached(priority: .utility) {
            let (r, list) = Self.fetch(known)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.fetching = false
                self.rpc = r
                if list != self.live {
                    let shape = list?.map(\.gid) != self.live?.map(\.gid) || (list == nil) != (self.live == nil)
                    self.live = list
                    if shape { self.rebuild() } else { self.updateLive() }
                }
            }
        }
    }

    /// One look at the add-on: its downloads, or nil when it is not running.
    nonisolated private static func fetch(_ known: HyperDownload.Rpc?) -> (HyperDownload.Rpc?, [Live]?) {
        let r = known.flatMap { (try? $0.call("aria2.getVersion")) != nil ? $0 : nil } ?? HyperDownload.running()
        guard let r else { return (nil, nil) }
        var all: [[String: Any]] = []
        for (m, p) in [("aria2.tellActive", [Any]()), ("aria2.tellWaiting", [0, 1000] as [Any])] {
            if let a = (try? r.call(m, p)) as? [[String: Any]] { all += a }
        }
        return (r, all.map(Live.init))
    }

    private func command(_ method: String, _ gid: String) {
        guard let rpc else { return }
        Task.detached(priority: .utility) { _ = try? rpc.call(method, [gid]) }
    }

    /// The rows made again (downloads came or went).
    private func rebuild() {
        let gids = Set(live?.map(\.gid) ?? [])
        for (g, v) in liveRows where !gids.contains(g) { v.removeFromSuperview(); liveRows[g] = nil }
        for d in live ?? [] where liveRows[d.gid] == nil {
            let v = LiveRowView()
            v.onToggle = { [weak self] d in self?.command(d.status == "paused" || d.status == "error" ? "aria2.unpause" : "aria2.pause", d.gid) }
            v.onStop = { [weak self] d in self?.command("aria2.remove", d.gid) }
            liveRows[d.gid] = v
            content.addSubview(v)
        }
        doneRows.forEach { $0.removeFromSuperview() }
        doneRows = finished.prefix(200).map { e in
            let v = DoneRowView(e)
            v.onForget = { [weak self] e in
                DownloadsHistory.forget(e)
                self?.readFinished()
                self?.rebuild()
            }
            content.addSubview(v)
            return v
        }
        updateLive()
        needsLayout = true
        needsDisplay = true
    }

    private func updateLive() {
        for d in live ?? [] { liveRows[d.gid]?.d = d }
    }

    // MARK: layout and drawing

    private var liveTop: CGFloat { Self.sectionH }
    private var liveHeight: CGFloat { (live ?? []).isEmpty ? 40 : CGFloat(live!.count) * Self.liveH }
    private var doneTop: CGFloat { liveTop + liveHeight + 12 + Self.sectionH }

    override func layout() {
        super.layout()
        let s = addLink.intrinsicContentSize
        addLink.frame = NSRect(x: bounds.width - 24 - s.width, y: (Self.headH - s.height) / 2, width: s.width, height: s.height)
        scroll.frame = NSRect(x: 0, y: Self.headH, width: bounds.width, height: max(bounds.height - Self.headH, 0))
        let w = scroll.contentSize.width
        let doneHeight = finished.isEmpty ? 40 : CGFloat(doneRows.count) * Self.doneH
        content.frame = NSRect(x: 0, y: 0, width: w, height: max(doneTop + doneHeight + 16, scroll.contentSize.height))
        let rowW = w - 48
        for (i, d) in (live ?? []).enumerated() {
            liveRows[d.gid]?.frame = NSRect(x: 24, y: liveTop + CGFloat(i) * Self.liveH, width: rowW, height: Self.liveH - 4)
        }
        for (i, v) in doneRows.enumerated() {
            v.frame = NSRect(x: 24, y: doneTop + CGFloat(i) * Self.doneH, width: rowW, height: Self.doneH - 4)
        }
        content.needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let p = Palette.of(self)
        Draw.icon("download", in: NSRect(x: 24, y: 16, width: 32, height: 32), size: 22, color: DownloadsPageView.ember)
        Draw.text("HyperDownload", in: NSRect(x: 64, y: 14, width: bounds.width - 200, height: 22), font: Metrics.textSmMedium, color: p.text)
        let running = live.map { let n = $0.count; return String(localized: "\(n) downloading") } ?? String(localized: "Not running")
        Draw.text(running, in: NSRect(x: 64, y: 34, width: bounds.width - 200, height: 16), font: Metrics.textXs, color: p.textSecondary)
    }

    /// HyperDownload's ember (its logo's colour, downloads_view.rs `ember`).
    static let ember = NSColor(srgbRed: 1, green: 0x6a / 255.0, blue: 0x1a / 255.0, alpha: 1)

    private func drawContent() {
        let p = Palette.of(self)
        let w = content.bounds.width
        func section(_ title: String, beside: String?, right: String?, y: CGFloat) {
            Draw.text(title, in: NSRect(x: 24, y: y + 12, width: 200, height: 20), font: Metrics.textSmMedium, color: p.text)
            if let beside {
                let tw = Draw.textWidth(title, font: Metrics.textSmMedium)
                Draw.text(beside, in: NSRect(x: 24 + tw + 8, y: y + 12, width: 300, height: 20), font: Metrics.textXs, color: p.textSecondary)
            }
            if let right { Draw.text(right, in: NSRect(x: w - 324, y: y + 12, width: 300, height: 20), font: Metrics.textXs, color: p.textSecondary, align: .right) }
        }
        section(String(localized: "Downloading"), beside: live.map { "\($0.count)" }, right: nil, y: 0)
        if (live ?? []).isEmpty {
            let line = live == nil
                ? String(localized: "HyperDownload is not running now: it starts by itself when a download begins.")
                : String(localized: "Nothing is downloading now. Paste a link into any folder, or add one here.")
            Draw.text(line, in: NSRect(x: 32, y: liveTop + 8, width: w - 64, height: 20), font: Metrics.textSm, color: p.textSecondary)
        }
        let total = finished.reduce(UInt64(0)) { $0 + ($1.size ?? 0) }
        let n = finished.count
        // (entries from before 1.1.7 have no size: only their count then)
        let summary = finished.isEmpty ? nil : total == 0 ? "\(n)" : String(localized: "\(n) files, \(formatSize(bytes: total))")
        let freeText = free.map { String(localized: "\(formatSize(bytes: UInt64(max($0, 0)))) free (Downloads)") }
        section(String(localized: "Finished"), beside: summary, right: freeText, y: doneTop - Self.sectionH)
        if finished.isEmpty {
            Draw.text(String(localized: "Finished downloads are listed here, with the space they take."), in: NSRect(x: 32, y: doneTop + 8, width: w - 64, height: 20), font: Metrics.textSm, color: p.textSecondary)
        }
    }
}

/// A view that draws with a closure (the page's section titles under its rows).
final class DrawnView: FlippedView {
    var drawer: (() -> Void)?
    override func draw(_ dirtyRect: NSRect) { drawer?() }
}

/// One download being worked on: its name, sizes, speed, a bar, and pause or resume and stop.
@MainActor
final class LiveRowView: HoverView {
    var d: DownloadsPageView.Live? { didSet { if d != oldValue { refresh() } } }
    var onToggle: ((DownloadsPageView.Live) -> Void)?
    var onStop: ((DownloadsPageView.Live) -> Void)?
    private let toggle = IconButton(icon: "pause", size: NSSize(width: 28, height: 28), iconSize: 14)
    private let stop = IconButton(icon: "x", size: NSSize(width: 28, height: 28), iconSize: 14, tooltip: String(localized: "Stop"))

    init() {
        super.init(frame: .zero)
        toggle.tint = { $0.textSecondary }
        stop.tint = { $0.textSecondary }
        toggle.action = { [weak self] _ in if let d = self?.d { self?.onToggle?(d) } }
        stop.action = { [weak self] _ in if let d = self?.d { self?.onStop?(d) } }
        [toggle, stop].forEach(addSubview)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    private func refresh() {
        let resumable = d?.status == "paused" || d?.status == "error"
        toggle.icon = resumable ? "play" : "pause"
        toggle.toolTip = resumable ? String(localized: "Resume") : String(localized: "Pause")
        needsDisplay = true
    }

    override func layout() {
        super.layout()
        stop.frame = NSRect(x: bounds.width - 8 - 28, y: (bounds.height - 28) / 2, width: 28, height: 28)
        toggle.frame = stop.frame.offsetBy(dx: -30, dy: 0)
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let d else { return }
        let p = Palette.of(self)
        if hovered { Draw.roundedRect(bounds, radius: Metrics.radiusSmall, fill: p.hover) }
        Draw.roundedRect(NSRect(x: 8, y: (bounds.height - 32) / 2, width: 32, height: 32), radius: 8, fill: p.pressed)
        Draw.icon(d.torrent ? "magnet" : "file-down", in: NSRect(x: 8, y: (bounds.height - 32) / 2, width: 32, height: 32), size: 16, color: p.textSecondary)
        let x: CGFloat = 52, right = bounds.width - 76
        let paused = d.status == "paused", failed = d.status == "error"
        let sizes = d.searching ? "" : d.total > 0 ? "\(formatSize(bytes: d.done)) / \(formatSize(bytes: d.total))" : formatSize(bytes: d.done)
        let speed = paused ? String(localized: "Paused") : d.seeding ? String(localized: "Seeding") : d.speed > 0 ? formatSize(bytes: d.speed) + "/s" : ""
        var eta = ""
        if !paused, d.speed > 0, d.total > d.done { eta = StatusCenter.duration(Double(d.total - d.done) / Double(d.speed)) }
        let n = Int(d.links)
        let caption: String = if d.searching { String(localized: "Looking for peers…") }
            else if d.choosing { String(localized: "Waiting for the files to be chosen") }
            else if d.seeding { String(localized: "\(n) peers") + " · " + String(localized: "\(formatSize(bytes: d.uploaded)) uploaded") }
            else if failed { d.error }
            else if d.torrent { String(localized: "\(n) peers") }
            else { String(localized: "\(n) connections") }
        let numbers = [sizes, speed, eta].filter { !$0.isEmpty }.joined(separator: " · ")
        let nw = min(Draw.textWidth(numbers, font: Metrics.textXs), 260)
        Draw.text(d.name, in: NSRect(x: x, y: 8, width: right - x - nw - 12, height: 20), font: Metrics.textSmMedium, color: p.text, truncation: .byTruncatingMiddle)
        Draw.text(numbers, in: NSRect(x: right - nw, y: 8, width: nw, height: 20), font: Metrics.textXs, color: paused ? p.textSecondary : p.text, align: .right)
        let cw = min(Draw.textWidth(caption, font: Metrics.textXs), 220)
        let bar = NSRect(x: x, y: 36, width: max(right - x - cw - 12, 40), height: 6)
        Draw.roundedRect(bar, radius: 3, fill: p.divider)
        if d.searching {
            // still: a stripe in the middle says it is looking, in place of an empty 0 %
            Draw.roundedRect(NSRect(x: bar.minX + bar.width * 0.35, y: bar.minY, width: bar.width * 0.3, height: bar.height), radius: 3, fill: DownloadsPageView.ember.withAlphaComponent(0.7))
        } else if d.total > 0 {
            let f = CGFloat(min(Double(d.done) / Double(d.total), 1))
            Draw.roundedRect(NSRect(x: bar.minX, y: bar.minY, width: bar.width * f, height: bar.height), radius: 3, fill: failed ? p.danger : DownloadsPageView.ember.withAlphaComponent(paused ? 0.5 : 1))
        }
        Draw.text(caption, in: NSRect(x: right - cw, y: 30, width: cw, height: 18), font: Metrics.textXs, color: failed ? p.danger : p.textSecondary, align: .right)
    }
}

/// One finished download: its name, size and folder; show in folder and drop from the list.
@MainActor
final class DoneRowView: HoverView {
    let e: DownloadsHistory.Entry
    var onForget: ((DownloadsHistory.Entry) -> Void)?
    private let there: Bool
    private let show = IconButton(icon: "folder-open", size: NSSize(width: 28, height: 28), iconSize: 14, tooltip: String(localized: "Show in folder"))
    private let forget = IconButton(icon: "x", size: NSSize(width: 28, height: 28), iconSize: 14, tooltip: String(localized: "Remove from list"))

    init(_ e: DownloadsHistory.Entry) {
        self.e = e
        there = FileManager.default.fileExists(atPath: e.file.path)
        super.init(frame: .zero)
        show.tint = { $0.textSecondary }
        forget.tint = { $0.textSecondary }
        show.action = { [weak self] _ in
            guard let self else { return }
            if self.there { NSWorkspace.shared.activateFileViewerSelecting([self.e.file]) } else { NSWorkspace.shared.open(URL(fileURLWithPath: self.e.folder)) }
        }
        forget.action = { [weak self] _ in if let self { self.onForget?(self.e) } }
        [show, forget].forEach(addSubview)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func layout() {
        super.layout()
        forget.frame = NSRect(x: bounds.width - 8 - 28, y: (bounds.height - 28) / 2, width: 28, height: 28)
        show.frame = forget.frame.offsetBy(dx: -30, dy: 0)
    }

    override func mouseDown(with event: NSEvent) {
        // a double click opens the file, as in a folder
        if event.clickCount == 2, there { NSWorkspace.shared.open(e.file) }
    }

    override func draw(_ dirtyRect: NSRect) {
        let p = Palette.of(self)
        if hovered { Draw.roundedRect(bounds, radius: Metrics.radiusSmall, fill: p.hover) }
        let icon = NSWorkspace.shared.icon(forFile: there ? e.file.path : e.folder)
        icon.draw(in: NSRect(x: 12, y: (bounds.height - 24) / 2, width: 24, height: 24), from: .zero, operation: .sourceOver, fraction: there ? 1 : 0.4, respectFlipped: true, hints: nil)
        let right = bounds.width - 76
        var info: [String] = []
        if !there { info.append(String(localized: "Deleted")) }
        if let s = e.size { info.append(formatSize(bytes: s)) }
        if let f = e.finished { info.append(ItemDisplay.date(Int64(f.timeIntervalSince1970 * 1000), style: AppSettings.dateStyle)) }
        let line = info.joined(separator: " · ")
        let lw = min(Draw.textWidth(line, font: Metrics.textXs), 280)
        Draw.text(e.label, in: NSRect(x: 48, y: 4, width: right - 48 - lw - 12, height: 18), font: Metrics.textSm, color: there ? p.text : p.textSecondary, truncation: .byTruncatingMiddle)
        Draw.text((e.folder as NSString).abbreviatingWithTildeInPath, in: NSRect(x: 48, y: 22, width: right - 48 - lw - 12, height: 16), font: Metrics.textXs, color: p.textSecondary, truncation: .byTruncatingMiddle)
        Draw.text(line, in: NSRect(x: right - lw, y: 4, width: lw, height: 18), font: Metrics.textXs, color: p.textSecondary, align: .right)
    }
}
