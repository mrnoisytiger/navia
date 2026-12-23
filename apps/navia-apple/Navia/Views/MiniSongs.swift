import AppKit
import SwiftUI

/// Selected rows of a small SwiftUI song list, with the same rules as `SongsTable`. Rows are identified by
/// position, because one song can appear twice.
@Observable final class RowSelection {
    private(set) var selected: Set<Int> = []
    @ObservationIgnored private var anchor: Int?
    @ObservationIgnored private var monitor: Any?

    func click(_ index: Int, modifiers: NSEvent.ModifierFlags) {
        if modifiers.contains(.shift), let anchor {
            let range = min(anchor, index)...max(anchor, index)
            set(Set(range))
            return
        }
        if modifiers.contains(.control) || modifiers.contains(.command) {
            var next = selected
            if next.remove(index) == nil { next.insert(index) }
            set(next)
        } else {
            set([index])
        }
        anchor = index
    }

    /// Right-clicking a row outside the selection makes it the selection.
    func selectForMenu(_ index: Int) {
        guard !selected.contains(index) else { return }
        set([index])
        anchor = index
    }

    func clear() { set([]); anchor = nil }

    /// the row under the pointer, among the rows sharing a box. one box for all would redraw every row at each step of a scroll.
    @Observable fileprivate final class Hover { var row: Int? }
    @ObservationIgnored private lazy var hovers = (0..<64).map { _ in Hover() }
    @ObservationIgnored private var hovered: Int?

    /// the list isn't scrolling.
    fileprivate(set) var atRest = true

    func isHovered(_ row: Int) -> Bool { box(row).row == row }

    /// the mask keeps any row inside the 64 boxes, a negative one too.
    private func box(_ row: Int) -> Hover { hovers[row & 63] }

    /// hovered in a list at rest, where a row shows its buttons. a list scrolling under a still pointer would build and drop
    /// a row's buttons every few frames.
    func showsControls(_ row: Int) -> Bool { isHovered(row) && atRest }

    fileprivate func hover(_ row: Int?) {
        guard row != hovered else { return }
        if let hovered { box(hovered).row = nil }
        if let row { box(row).row = row }
        hovered = row
    }

    /// Selects exactly these rows, as when a move carries the selection to their new places.
    func select(_ rows: Set<Int>) {
        set(rows)
        anchor = rows.min()
    }

    private func set(_ new: Set<Int>) {
        selected = new
        if new.isEmpty {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        } else if monitor == nil {
            // Clicking outside the list clears the selection. Menus track their own events, so they don't reach this.
            monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak self] event in
                guard let self, let root = event.window?.contentView?.superview else { return event }
                if let hit = root.hitTest(root.convert(event.locationInWindow, from: nil)) as? ClickCatchingView, hit.selection === self { return event }
                self.clear()
                return event
            }
        }
    }

    isolated deinit { if let monitor { NSEvent.removeMonitor(monitor) } }
}

/// what a list's `SelectableRow`s do, by row.
struct RowActions {
    let play: (Int) -> Void
    let menu: (Int) -> [MenuEntry]
    var hold: (Int) -> RowHold? = { _ in nil }
    /// given the row last clicked.
    var onDelete: ((Int) -> Void)?
}

extension View {
    /// one AppKit view behind a whole list takes its rows' clicks, keys, menus, lifts and hover. one in each row would be
    /// made and laid out again every time the row scrolls in. it lies under the rows, so their fills and plain text stay out
    /// of hit testing. `row` finds the row at a point of the list, nil between rows.
    func rowClicks(_ selection: RowSelection, _ actions: RowActions, row: @escaping (CGPoint, CGSize) -> Int?) -> some View {
        modifier(RowClicks(selection: selection, actions: actions, row: row))
    }
}

private struct RowClicks: ViewModifier {
    let selection: RowSelection
    let actions: RowActions
    let row: (CGPoint, CGSize) -> Int?
    @Environment(\.isSnapshot) private var isSnapshot

    func body(content: Content) -> some View {
        content.background { if !isSnapshot { ClickCatcher(selection: selection, actions: actions, row: row) } }
    }
}

private struct ClickCatcher: NSViewRepresentable {
    let selection: RowSelection
    let actions: RowActions
    let row: (CGPoint, CGSize) -> Int?

    func makeNSView(context: Context) -> ClickCatchingView { ClickCatchingView() }

    func updateNSView(_ view: ClickCatchingView, context: Context) {
        view.selection = selection
        view.actions = actions
        view.row = row
        // the rows may have moved under a still pointer, and this runs while SwiftUI draws.
        DispatchQueue.main.async { [weak view] in view?.refreshHover() }
    }
}

/// Press-and-hold on a reorderable row: holding still 180 ms or moving 6 px lifts it. Quick, double, modifier and
/// right clicks keep their usual meaning.
struct RowHold {
    static let holdSeconds = 0.18
    static let movePoints: CGFloat = 6
    /// True when a plain click shouldn't select at once, because the row is part of a multi-selection that may be
    /// dragged. The click then selects on release if nothing lifted.
    var deferClick: () -> Bool
    /// The row lifts. The drag owns the pointer until release or Esc.
    var lift: (NSEvent) -> Void
}

final class ClickCatchingView: NSView {
    weak var selection: RowSelection? {
        didSet { if let oldValue, oldValue !== selection { leave(oldValue) } }
    }
    var actions: RowActions?
    var row: (CGPoint, CGSize) -> Int? = { _, _ in nil }
    /// the row Return and Delete act on.
    private var clicked: Int?
    private var press: (event: NSEvent, row: Int, hold: RowHold, deferred: Bool, timer: Timer)?

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? {
        row(at: convert(point, from: superview)) == nil ? nil : super.hitTest(point)
    }

    /// every way to a row comes through here. a view that doesn't clip can be asked about points outside its bounds, and
    /// its `visibleRect` reaches past them too.
    private func row(at point: NSPoint) -> Int? { bounds.contains(point) ? row(point, bounds.size) : nil }

    private func row(under event: NSEvent) -> Int? { row(at: convert(event.locationInWindow, from: nil)) }

    /// this view can go or change lists while SwiftUI draws, when nothing observed may change.
    private func leave(_ selection: RowSelection) {
        DispatchQueue.main.async { selection.hover(nil) }
    }

    private var area: NSTrackingArea?
    private weak var watched: NSClipView?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        let new = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(new)
        area = new
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let watched { NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification, object: watched) }
        watched = window == nil ? nil : enclosingScrollView?.contentView
        guard let watched else { selection.map(leave); return }
        watched.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification, object: watched)
    }

    @objc private func scrolled() {
        if selection?.atRest == true { selection?.atRest = false }
        refreshHover(reached: hoverReached)
        NSObject.cancelPreviousPerformRequests(withTarget: self, selector: #selector(rested), object: nil)
        perform(#selector(rested), with: nil, afterDelay: T.rowHoverRest, inModes: [.common])
    }

    @objc private func rested() {
        refreshHover()
        selection?.atRest = true
    }

    override func mouseMoved(with event: NSEvent) { hover(at: event.locationInWindow) }
    override func mouseEntered(with event: NSEvent) { hover(at: event.locationInWindow) }
    override func mouseExited(with event: NSEvent) { selection?.hover(nil) }

    /// whether a click at the pointer last reached this list. finding out walks the whole window, so a scroll under a still
    /// pointer goes by the last answer.
    private var hoverReached = false

    fileprivate func refreshHover(reached: Bool? = nil) {
        guard let window, window.isKeyWindow else { selection?.hover(nil); return }
        hover(at: window.mouseLocationOutsideOfEventStream, reached: reached)
    }

    /// `location` is in the window.
    private func hover(at location: NSPoint, reached: Bool? = nil) {
        let point = convert(location, from: nil)
        guard visibleRect.contains(point) else { hoverReached = false; selection?.hover(nil); return }
        hoverReached = reached ?? reachable(location)
        selection?.hover(hoverReached ? row(at: point) : nil)
    }

    /// over a row's own button or link, the scroll view's content answers instead of this view.
    private func reachable(_ location: NSPoint) -> Bool {
        guard let root = window?.contentView?.superview, let list = enclosingScrollView?.documentView else { return true }
        return root.hitTest(root.convert(location, from: nil))?.isDescendant(of: list) == true
    }

    override func mouseDown(with event: NSEvent) {
        guard let row = row(under: event) else { return }
        window?.makeFirstResponder(self)
        clicked = row
        let plain = event.modifierFlags.intersection([.command, .control, .shift, .option]).isEmpty
        guard plain, event.clickCount == 1, let hold = actions?.hold(row) else { click(row, event); return }
        let deferred = hold.deferClick()
        if !deferred { click(row, event) }
        let timer = Timer.scheduledTimer(withTimeInterval: RowHold.holdSeconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.liftNow() }
        }
        press = (event, row, hold, deferred, timer)
    }
    private func click(_ row: Int, _ event: NSEvent) {
        let flags = event.modifierFlags.intersection([.command, .control, .shift])
        if event.clickCount >= 2 && flags.isEmpty { actions?.play(row) } else { selection?.click(row, modifiers: flags) }
    }
    override func mouseDragged(with event: NSEvent) {
        guard let press else { return }
        let a = press.event.locationInWindow, b = event.locationInWindow
        if hypot(b.x - a.x, b.y - a.y) >= RowHold.movePoints { liftNow() }
    }
    override func mouseUp(with event: NSEvent) {
        guard let press else { return }
        press.timer.invalidate()
        self.press = nil
        if press.deferred { click(press.row, press.event) }
    }
    private func liftNow() {
        guard let press else { return }
        press.timer.invalidate()
        self.press = nil
        press.hold.lift(press.event)
    }
    private func rowMenu(_ event: NSEvent) -> NSMenu? {
        guard let row = row(under: event), let actions else { return nil }
        selection?.selectForMenu(row)
        return makeMenu(actions.menu(row))
    }
    override func rightMouseDown(with event: NSEvent) {
        guard let menu = rowMenu(event) else { return }
        NSMenu.popUpContextMenu(menu, with: event, for: self)
    }
    /// Control-click selects instead of opening a menu.
    override func menu(for event: NSEvent) -> NSMenu? {
        event.type == .leftMouseDown ? nil : rowMenu(event)
    }
    override func keyDown(with event: NSEvent) {
        if let clicked, event.keyCode == 36 || event.keyCode == 76 { actions?.play(clicked) }
        else if let clicked, event.keyCode == 51 || event.keyCode == 117, let onDelete = actions?.onDelete { onDelete(clicked) }
        else { super.keyDown(with: event) }
    }
}

/// shared by the mini lists and the queue.
struct SelectableRow<Lead: View, Text1: View, Trailing: View>: View {
    let index: Int
    let selection: RowSelection
    let height: CGFloat
    let radius: CGFloat
    let hoverFill: Color
    let selectedFill: Color
    let leadWidth: CGFloat
    let onPlay: (Int) -> Void
    var leadPad: CGFloat = 0
    var trailPad: CGFloat = 0
    /// the song the row shows, so it lights when that song is queued or added to a playlist.
    var flashID: String? = nil
    @ViewBuilder var lead: Lead
    @ViewBuilder var text: Text1
    @ViewBuilder var trailing: Trailing
    @Environment(\.underCover) private var covered

    var body: some View {
        let selected = selection.selected.contains(index)
        let hovering = selection.isHovered(index)
        let controls = selection.showsControls(index)
        HStack(spacing: T.miniRowGap) {
            ZStack {
                lead
                if controls {
                    Button { onPlay(index) } label: {
                        RowPlayGlyph(size: T.rowPlayGlyph).frame(width: leadWidth, height: leadWidth).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help(L("Play"))
                }
            }
            .frame(width: leadWidth, height: leadWidth)
            // The plain text stays out of hit testing, so its links can take clicks.
            text
            trailing
        }
        .environment(\.rowHover, controls)
        .padding(.leading, leadPad)
        .padding(.trailing, trailPad)
        .frame(height: height)
        .background(RoundedRectangle(cornerRadius: radius, style: .continuous).fill(selected ? (covered ? T.rowSelectedMuted.color : selectedFill) : hovering ? hoverFill : .clear).allowsHitTesting(false))
        .background { if let flashID { RowFlashFill(id: flashID, radius: radius) } }
    }
}

/// click to cancel.
struct DownloadProgressButton: View {
    let fraction: Double
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            ZStack {
                Circle().stroke(T.t2.color.opacity(0.35), lineWidth: 2)
                Circle().trim(from: 0, to: max(0.03, fraction)).stroke(T.t1.color, style: StrokeStyle(lineWidth: 2, lineCap: .round)).rotationEffect(.degrees(-90))
                Image(systemName: "xmark").font(.system(size: T.rowRemoveGlyph, weight: T.glyphWeight)).foregroundStyle(T.t2.color)
            }
            .frame(width: T.px(20), height: T.px(20))
            .frame(height: T.iconButtonH)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(label)
        .accessibilityLabel(label)
    }
}

/// A titled block of two-column song rows, lined up with shelf headings. Shows nothing without songs.
struct SongShelf: View {
    let title: String
    var note: String? = nil
    let songs: [SongRow]
    let shell: ShellModel
    var showAlbum = true

    var body: some View {
        if !songs.isEmpty {
            VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                VStack(alignment: .leading, spacing: T.px(2)) {
                    SectionTitle(title: title)
                    if let note { Text(note).font(.navia(T.textSM)).foregroundStyle(T.t2.color) }
                }
                .padding(.leading, T.gutter)
                SongColumnsView(songs: songs, shell: shell, showAlbum: showAlbum, source: PlaySource(name: title))
            }
        }
    }
}

struct SongColumnsView: View {
    let songs: [SongRow]
    let shell: ShellModel
    var showAlbum = true
    var one = false
    var gutter: CGFloat = T.gutter
    var playsAlone = false
    /// What the rows play from when it isn't the page itself (a shelf's name).
    var source: PlaySource? = nil
    var played: ((SongRow) -> Void)? = nil
    var nearEnd: (() -> Void)? = nil
    /// quiet rows holding the list's room while its songs are on the way.
    var placeholders = 0
    @State private var selection = RowSelection()
    @Environment(\.pageContext[atMost: 1000]) private var narrow
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let columns = one || narrow ? 1 : 2
        let rows = (max(songs.count, songs.isEmpty ? placeholders : 0) + columns - 1) / columns
        Group {
            if isSnapshot {
                VStack(spacing: 0) { rowsView(rows, columns: columns) }
            } else {
                LazyVStack(spacing: 0) { rowsView(rows, columns: columns) }
            }
        }
        .rowClicks(selection, RowActions(play: play, menu: menuEntries, hold: hold)) { [count = songs.count] point, size in
            RowPlace.row(at: point, in: size, height: T.miniRowH, columns: columns, gap: T.songColumnGap, count: count)
        }
        .padding(.horizontal, gutter)
    }

    private func rowsView(_ rows: Int, columns: Int) -> some View {
        ForEach(0..<rows, id: \.self) { row in
            HStack(spacing: T.songColumnGap) {
                ForEach(row * columns..<(row + 1) * columns, id: \.self) { index in
                    if index < songs.count {
                        MiniSongRow(song: songs[index], index: index, shell: shell, showAlbum: showAlbum, selection: selection,
                                    play: { play($0) })
                            .frame(maxWidth: .infinity)
                    } else if songs.isEmpty && index < placeholders {
                        RowPlaceholder(artLead: T.miniRowLead, gap: T.miniRowGap).frame(height: T.miniRowH)
                    } else {
                        Color.clear.frame(maxWidth: .infinity, maxHeight: 1)
                    }
                }
            }
            .onAppear { if row == rows - 1 { nearEnd?() } }
        }
    }

    private func play(_ index: Int) {
        guard songs.indices.contains(index) else { return }
        playsAlone ? shell.playAlone(songs[index]) : shell.play(songs, at: index, from: source)
        played?(songs[index])
    }

    private func menuEntries(at index: Int) -> [MenuEntry] {
        if selection.selected.count > 1, selection.selected.contains(index) {
            return SongMenu.several(selection.selected.sorted().filter { $0 < songs.count }.map { songs[$0] }, shell: shell)
        }
        return SongMenu.single(songs[index], shell: shell, play: { play(index) })
    }

    /// A held row, or the selection it's in, lifts out as songs to drop on a playlist or the queue. These lists don't
    /// reorder.
    private func hold(_ index: Int) -> RowHold {
        RowHold(deferClick: { [selection] in selection.selected.count > 1 && selection.selected.contains(index) },
                lift: { [selection, songs, shell] event in
                    let rows = selection.selected.count > 1 && selection.selected.contains(index) ? selection.selected.sorted() : [index]
                    if rows.count == 1 { selection.select([index]) }
                    guard let view = event.window?.contentView else { return }
                    SongDragSource.shared.begin(rows.filter { $0 < songs.count }.map { songs[$0] }, fromQueue: false, event: event, in: view, shell: shell)
                })
    }
}

private struct MiniSongRow: View {
    let song: SongRow
    let index: Int
    let shell: ShellModel
    let showAlbum: Bool
    let selection: RowSelection
    let play: (Int) -> Void
    @Environment(\.pageInk) private var ink

    var body: some View {
        SelectableRow(index: index, selection: selection, height: T.miniRowH, radius: T.rMD, hoverFill: ink.row.color,
                      selectedFill: shell.theme.rowSelected.color, leadWidth: T.thumb,
                      onPlay: play, leadPad: T.miniRowLead, trailPad: T.px(12), flashID: song.id) {
            ArtworkView(url: song.artworkURL, size: .square(T.thumb))
                .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
                .allowsHitTesting(false)
        } text: {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: T.rSM) {
                    TitledText(title: song.title, explicit: song.isExplicit, size: T.textMD, weight: T.rowTitleWeight)
                        .foregroundStyle((song.id == shell.player.current?.id ? shell.theme.accentSoft : T.t1).color)
                    ProviderTag(id: song.id)
                }
                    .allowsHitTesting(false)
                LinkedText(pieces: subtitle, shell: shell) { selection.click(index, modifiers: $0) }
                    .font(.navia(T.textMD)).foregroundStyle(ink.t2.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(clock(Double(song.duration))).font(.navia(T.textMD).monospacedDigit()).foregroundStyle(ink.t2.color).padding(.trailing, T.rowTimeGap)
                .allowsHitTesting(false)
        } trailing: {
            SongActions(song: song, shell: shell)
        }
    }

    /// "Artist, Artist • Album", or just the artists, each linking to its page.
    private var subtitle: [LinkPiece] {
        guard showAlbum, !song.album.isEmpty else { return LinkPiece.artist(song) }
        return LinkPiece.joined([LinkPiece.artist(song), [LinkPiece.album(song)]], separator: " • ")
    }
}

struct SongActions: View {
    let song: SongRow
    let shell: ShellModel

    var body: some View {
        HStack(spacing: 0) {
            if song.isDownloaded {
                Color.clear.frame(width: T.actionW, height: 1)
            } else if let progress = shell.library.downloadProgress(song: song) {
                DownloadProgressButton(fraction: progress, label: L("Cancel Download")) { shell.library.setDownloaded(songs: [song], false) }
                    .frame(width: T.actionW)
            } else {
                IconButton(symbol: "arrow.down", label: L("Download"), width: T.actionW) { shell.library.setDownloaded(songs: [song], true) }
            }
            if shell.library.favoritesOn {
                IconButton(symbol: "heart", label: L("Favorite"), active: song.isFavorite, width: T.actionW, pop: true) { shell.library.toggleFavorite(song: song) }
            }
            MenuIconButton(symbol: "ellipsis", label: L("More"), width: T.actionW) { SongMenu.single(song, shell: shell) }
        }
        .padding(.trailing, T.songActionsPad)
    }
}

struct StillSong: Identifiable {
    let id: String
    let title: String
    let artist: String
    let album: String
    let duration: Int?
    var artworkURL: URL? = nil
    var explicit = false
    var dimmed = false

    init(_ song: SongRow) {
        id = song.id
        title = song.title
        artist = song.artist
        album = song.album
        duration = song.duration
        artworkURL = song.artworkURL
        explicit = song.isExplicit
    }

    init(id: String, title: String, artist: String, album: String, duration: Int?, dimmed: Bool) {
        self.id = id
        self.title = title
        self.artist = artist
        self.album = album
        self.duration = duration
        self.dimmed = dimmed
    }
}

struct StillSongRows<Trailing: View>: View {
    let songs: [StillSong]
    @ViewBuilder var trailing: (StillSong) -> Trailing

    var body: some View {
        LazyVStack(spacing: 0) {
            ForEach(songs) { song in
                HStack(spacing: T.px(12)) {
                    HStack(spacing: T.px(12)) {
                        ArtworkView(url: song.artworkURL, size: .square(T.thumb))
                            .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
                        VStack(alignment: .leading, spacing: 0) {
                            HStack(spacing: T.rSM) {
                                TitledText(title: song.title, explicit: song.explicit, size: T.textMD, weight: T.rowTitleWeight).foregroundStyle(T.t1.color)
                                ProviderTag(id: song.id)
                            }
                            Text(song.album.isEmpty ? song.artist : "\(song.artist) • \(song.album)")
                                .font(.navia(T.textMD)).foregroundStyle(T.t2.color).lineLimit(1).truncationMode(.tail)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Text(song.duration.map { clock(Double($0)) } ?? "").font(.navia(T.textMD).monospacedDigit()).foregroundStyle(T.t2.color)
                    }
                    .opacity(song.dimmed ? T.rowUnavailableOpacity : 1)
                    trailing(song)
                }
                .frame(height: T.miniRowH)
            }
        }
    }
}

extension StillSongRows where Trailing == EmptyView {
    init(songs: [StillSong]) { self.init(songs: songs) { _ in EmptyView() } }
}

struct WideSongRow: View {
    let song: SongRow
    let shell: ShellModel
    let action: () -> Void
    @Environment(\.pageInk) private var ink

    var body: some View {
        HoverCard(action: action, menu: { SongMenu.single(song, shell: shell) }) { hovering in
            tile {
                ZStack {
                    ArtworkView(url: song.artworkURL, size: .square(T.wideRowThumb))
                        .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
                    if hovering { RowPlayGlyph(size: T.tilePlayGlyph) }
                }
            }
            .background(RoundedRectangle(cornerRadius: T.rMD, style: .continuous).fill((hovering ? T.hover : ink.row).color))
            .contentShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
        }
        .linkedLabel(LinkPiece.spoken(song.title, LinkPiece.artist(song))) { tile { Color.clear.frame(width: T.wideRowThumb, height: T.wideRowThumb) } }
    }

    private func tile(@ViewBuilder art: () -> some View) -> some View {
        HStack(spacing: T.px(12)) {
            art()
            VStack(alignment: .leading, spacing: T.px(1)) {
                HStack(spacing: T.rSM) {
                    TitledText(title: song.title, explicit: song.isExplicit, size: T.textMD, weight: T.rowTitleWeight)
                        .foregroundStyle(T.tEm.color)
                    ProviderTag(id: song.id)
                }
                LinkedText(pieces: LinkPiece.artist(song), shell: shell).font(.navia(T.textMD)).foregroundStyle(ink.t2.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, T.wideRowPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct RowPlayGlyph: View {
    let size: CGFloat

    var body: some View {
        Image(systemName: "play.fill").font(.system(size: size)).foregroundStyle(T.tOnArt.color).shadow(T.hoverPlayShadow)
    }
}
