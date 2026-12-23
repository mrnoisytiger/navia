import AppKit
import SwiftUI

/// Artist, album and genre text in song rows are links. Hovering the text underlines it, and a click opens the page.
/// Each credited artist is its own link. Anything without a page stays plain text.
nonisolated enum SongLinks {
    static func artists(_ song: SongRow) -> [(range: Range<String.Index>, id: String)] {
        artists(in: song.artist, credits: song.credits)
    }

    /// ranges in `text` (a display artist like "A & B"), in order.
    static func artists(in text: String, credits: [FeaturedArtist]) -> [(range: Range<String.Index>, id: String)] {
        var out: [(Range<String.Index>, String)] = []
        var from = text.startIndex
        for credit in credits {
            guard let id = credit.artistID, !id.isEmpty, !credit.name.isEmpty,
                  let range = text.range(of: credit.name, options: .caseInsensitive, range: from..<text.endIndex) else { continue }
            out.append((range, id))
            from = range.upperBound
        }
        return out
    }
}

struct LinkPiece: Identifiable {
    let id: Int
    let text: String
    let route: Route?

    static func artist(_ song: SongRow) -> [LinkPiece] { artists(song.artist, credits: song.credits) }

    /// an album's artist text: one artist is a link over all of it, several each their own.
    static func artist(_ album: AlbumRow) -> [LinkPiece] {
        if album.credits.count < 2, let id = album.artistID, !album.artist.isEmpty { return [LinkPiece(id: 0, text: album.artist, route: .artist(id))] }
        return artists(album.artist, credits: album.credits)
    }

    static func artists(_ text: String, credits: [FeaturedArtist]) -> [LinkPiece] {
        var pieces: [LinkPiece] = []
        var at = text.startIndex
        for link in SongLinks.artists(in: text, credits: credits) {
            if at < link.range.lowerBound { pieces.append(LinkPiece(id: pieces.count, text: String(text[at..<link.range.lowerBound]), route: nil)) }
            pieces.append(LinkPiece(id: pieces.count, text: String(text[link.range]), route: .artist(link.id)))
            at = link.range.upperBound
        }
        if at < text.endIndex { pieces.append(LinkPiece(id: pieces.count, text: String(text[at...]), route: nil)) }
        return pieces
    }

    /// keeps ids unique.
    static func joined(_ groups: [[LinkPiece]], separator: String) -> [LinkPiece] {
        var out: [LinkPiece] = []
        for group in groups where !group.isEmpty {
            if !out.isEmpty { out.append(LinkPiece(id: out.count, text: separator, route: nil)) }
            for piece in group { out.append(LinkPiece(id: out.count, text: piece.text, route: piece.route)) }
        }
        return out
    }

    static func plain(_ text: String) -> [LinkPiece] { text.isEmpty ? [] : [LinkPiece(id: 0, text: text, route: nil)] }

    static func title(_ song: SongRow) -> LinkPiece {
        LinkPiece(id: 0, text: song.title, route: song.albumID.isEmpty ? nil : .album(song.albumID))
    }

    static func album(_ song: SongRow) -> LinkPiece {
        LinkPiece(id: 0, text: song.album, route: song.albumID.isEmpty ? nil : .album(song.albumID))
    }

    /// `name` and its line as VoiceOver reads them, a separator such as " • " read as a pause.
    static func spoken(_ name: String, _ line: [LinkPiece]) -> String {
        let text = line.map { $0.isSeparator ? ", " : $0.text }.joined()
        return text.isEmpty ? name : "\(name), \(text)"
    }

    var isSeparator: Bool { route == nil && text.trimmingCharacters(in: .whitespaces).count <= 1 }

    /// how many names a line like "With A, B, C and more" shows.
    static let namesShown = 3

    /// the first `namesShown` of `all`, joined by ", ", set into the translated sentence's `{names}`: `few`, or `many`
    /// when some are left out. empty when `all` is.
    static func names<Name>(_ all: [Name], few: String, many: String, piece: (Name) -> (text: String, route: Route?)) -> [LinkPiece] {
        guard !all.isEmpty else { return [] }
        let parts = (all.count > namesShown ? many : few).components(separatedBy: "{names}")
        var out = parts.count == 2 ? plain(parts[0]) : []
        for (k, name) in all.prefix(namesShown).enumerated() {
            if k > 0 { out.append(LinkPiece(id: out.count, text: ", ", route: nil)) }
            let shown = piece(name)
            out.append(LinkPiece(id: out.count, text: shown.text, route: shown.route))
        }
        if parts.count == 2, !parts[1].isEmpty { out.append(LinkPiece(id: out.count, text: parts[1], route: nil)) }
        return out
    }
}

extension View {
    /// for a button whose label holds a `LinkedText`, which a button's label drops: VoiceOver reads `spoken`, and
    /// `elements`, laid out as the label with a stand-in for its art, become its children, so each link stays a link.
    func linkedLabel(_ spoken: String, @ViewBuilder elements: () -> some View) -> some View {
        accessibilityLabel(Text(spoken)).accessibilityChildren(children: elements)
    }
}

/// link pieces on one line, or running text over up to `lines` lines. a click opens the link, but with Command or
/// Shift it goes to `modifiedClick` to extend the row selection. plain pieces let clicks through to the row.
struct LinkedText: View {
    let pieces: [LinkPiece]
    let shell: ShellModel
    var lines = 1
    var modifiedClick: (NSEvent.ModifierFlags) -> Void = { _ in }

    var body: some View {
        if lines > 1 {
            LinkLines(pieces: pieces, lines: lines, open: open)
                .fullTextHelp(pieces.map(\.text).joined())
        } else {
            LinkRow {
                ForEach(pieces) { piece in
                    if let route = piece.route {
                        LinkPieceView(text: piece.text) { open(route) }
                    } else {
                        Text(piece.text).lineLimit(1).truncationMode(.tail).allowsHitTesting(false)
                            .layoutValue(key: LinkRowSeparator.self, value: piece.isSeparator)
                    }
                }
            }
            .fullTextHelp(pieces.map(\.text).joined())
            .clipped()
        }
    }

    private func open(_ route: Route) {
        let flags = NSEvent.modifierFlags.intersection([.command, .shift, .control])
        if flags.isEmpty { shell.go(route) } else { modifiedClick(flags) }
    }
}

/// pieces as one wrapping text, cut with an ellipsis after `lines` lines. only the links take the pointer and clicks.
private struct LinkLines: View {
    let pieces: [LinkPiece]
    let lines: Int
    let open: (Route) -> Void
    @State private var hovered: Int?
    @State private var drawn = LinkRects()

    var body: some View {
        pieces.reduce(Text(verbatim: "")) { text, piece in
            let run = Text(verbatim: piece.text)
            return Text("\(text)\(piece.route == nil ? run : run.customAttribute(LinkRun(index: piece.id)))")
        }
        .lineLimit(lines)
        .truncationMode(.tail)
        .fixedSize(horizontal: false, vertical: true)
        .textRenderer(LinkUnderlineRenderer(hovered: hovered, ink: nil, rects: drawn))
        .onContinuousHover { phase in
            switch phase {
            case let .active(point): hovered = drawn.link(at: point)
            case .ended: hovered = nil
            }
        }
        .linkPointer(hovered != nil)
        // off the links, a click goes on to the card or row around the text.
        .gesture(SpatialTapGesture().onEnded { tap in
            if let i = drawn.link(at: tap.location), let route = pieces.first(where: { $0.id == i })?.route { open(route) }
        }, isEnabled: hovered != nil)
        .accessibilityRepresentation {
            HStack(spacing: 0) {
                ForEach(pieces) { piece in
                    if let route = piece.route {
                        Text(piece.text).accessibilityAddTraits(.isLink).accessibilityAction { open(route) }
                    } else {
                        Text(piece.text)
                    }
                }
            }
        }
    }
}

/// marks the glyphs of the `index`th link for the renderer.
struct LinkRun: TextAttribute {
    let index: Int
}

/// where each link was last drawn, in the text's own space, for hover and clicks.
final class LinkRects: @unchecked Sendable {
    fileprivate var rects: [(index: Int, rect: CGRect)] = []

    func link(at point: CGPoint) -> Int? {
        rects.first { $0.rect.contains(point) }?.index
    }
}

/// draws the text and underlines the hovered link, in `ink` or else the text's own color.
struct LinkUnderlineRenderer: TextRenderer {
    let hovered: Int?
    let ink: Color?
    let rects: LinkRects

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        var found: [(index: Int, rect: CGRect)] = []
        for line in layout {
            for run in line {
                context.draw(run)
                guard let link = run[LinkRun.self] else { continue }
                let bounds = run.typographicBounds
                found.append((link.index, bounds.rect))
                if link.index == hovered {
                    let y = bounds.origin.y + T.linkUnderlineGap
                    context.fill(Path(CGRect(x: bounds.rect.minX, y: y, width: bounds.width, height: T.linkUnderline)), with: ink.map { .color($0) } ?? .foreground)
                }
            }
        }
        rects.rects = found
    }
}

/// Lays pieces out at their own widths like one line of text. The piece at the edge truncates and later ones get no
/// room. An HStack would squeeze every name.
nonisolated private struct LinkRow: Layout {
    /// each piece measured once, until the pieces change.
    func makeCache(subviews: Subviews) -> [CGSize] { subviews.map { $0.sizeThatFits(.unspecified) } }
    func updateCache(_ cache: inout [CGSize], subviews: Subviews) { cache = makeCache(subviews: subviews) }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) -> CGSize {
        let width = cache.reduce(0) { $0 + $1.width }
        return CGSize(width: min(width, proposal.width ?? width), height: cache.map(\.height).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) {
        let ideals = cache.map(\.width)
        var widths: [CGFloat] = []
        var x: CGFloat = 0
        for ideal in ideals {
            let room = bounds.width - x
            var width = min(ideal, max(0, room))
            if width < ideal && width < 24 { width = 0 }
            widths.append(width)
            x += width
        }
        for i in subviews.indices.dropFirst() where widths[i] == 0 && subviews[i - 1][LinkRowSeparator.self] { widths[i - 1] = 0 }
        if let last = widths.lastIndex(where: { $0 > 0 }), widths[last] >= ideals[last],
           widths.indices.contains(where: { $0 > last && ideals[$0] > 0 }) {
            widths[last] = ideals[last] - 1
        }
        x = bounds.minX
        for (i, (view, width)) in zip(subviews, widths).enumerated() {
            guard width > 0 else {
                view.place(at: CGPoint(x: bounds.maxX, y: bounds.minY), proposal: .zero)
                continue
            }
            view.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(width: width, height: cache[i].height))
            x += width
        }
    }
}

/// Marks a separator piece (" • ", ", "), so it goes when the name after it doesn't fit.
nonisolated private struct LinkRowSeparator: LayoutValueKey {
    static let defaultValue = false
}

private struct LinkPieceView: View {
    let text: String
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.rowHover) private var rowHover

    var body: some View {
        Text(text)
            .underline(hovering && rowHover != false)
            .lineLimit(1)
            .truncationMode(.tail)
            .allowsHitTesting(false)
            .overlay { if rowHover != false { target } }
            .accessibilityAddTraits(.isLink)
            // a tap gesture alone doesn't answer an accessibility press.
            .accessibilityAction { action() }
    }

    // the text's own width, a few points taller than the line so it's easy to hit.
    private var target: some View {
        Color.clear
            .contentShape(Rectangle())
            .onHover { hovering = $0 }
            .linkPointer(hovering)
            .onTapGesture(perform: action)
            .onDisappear { hovering = false }
            .padding(.vertical, -3)
    }
}

extension EnvironmentValues {
    /// whether this `SelectableRow` shows its controls, nil outside one. SwiftUI looks for the pointer through the whole
    /// window each time a view with `onHover` moves, so no other row has any.
    @Entry var rowHover: Bool?
}

extension View {
    func linkPointer(_ on: Bool = true) -> some View {
        pointerStyle(on ? .link : nil)
            .onContinuousHover { phase in
                guard on, case .active = phase else { return }
                NSCursor.pointingHand.set()
                #if DEBUG
                LinkPointerLog.note()
                #endif
            }
    }
}

#if DEBUG
@MainActor enum LinkPointerLog {
    static let on = UserDefaults.standard.bool(forKey: "naviaLogLinkPointer")
    static func note(_ source: String = "swiftui") {
        guard on else { return }
        DispatchQueue.main.async { NSLog("link pointer %@: %@", source, NSCursor.current == NSCursor.pointingHand ? "hand" : "other") }
    }
}
#endif
