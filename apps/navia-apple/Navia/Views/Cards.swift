import NaviaCoreFFI
import SwiftUI

struct ProviderTag: View {
    let id: String
    var enabled = ExternalMedia.shared.songs

    var body: some View {
        if enabled, ExternalMedia.shared.shown, let provider = externalProvider(id: id) {
            Text(verbatim: provider).font(.navia(T.badgeText, T.labelWeight))
                .foregroundStyle(T.explicitInk.color).padding(.horizontal, T.rSM)
                .background(T.explicitFill.color, in: RoundedRectangle(cornerRadius: T.rSM)).fixedSize()
        }
    }
}

private struct CardBody<Art: View>: View {
    let width: CGFloat
    let title: String
    var sub: String?
    var centered = false
    var explicit = false
    var providerID: String?
    /// A subtitle with links, used instead of `sub`. A click outside the link text opens the card.
    var subLinks: [LinkPiece]? = nil
    var shell: ShellModel? = nil
    /// A kept playlist's or album's download mark, before the subtitle.
    var download: (kind: CollectionKind, id: String)? = nil
    @ViewBuilder var art: Art
    @Environment(\.pageInk) private var ink

    var body: some View {
        VStack(alignment: centered ? .center : .leading, spacing: 0) {
            art
            HStack(spacing: T.rSM) {
                TitledText(title: title, explicit: explicit, size: T.cardText, weight: T.cardTitleWeight)
                if let providerID { ProviderTag(id: providerID, enabled: true) }
            }.padding(.top, T.cardTextGap)
            HStack(spacing: T.downloadMarkGap) {
                if let download, let shell { DownloadMark(kind: download.kind, id: download.id, shell: shell) }
                if let subLinks, let shell, !subLinks.isEmpty {
                    LinkedText(pieces: subLinks, shell: shell).font(.navia(T.cardText)).foregroundStyle(ink.t2.color)
                } else if let sub, !sub.isEmpty {
                    Text(sub).font(.navia(T.cardText)).foregroundStyle(ink.t2.color).lineLimit(3).multilineTextAlignment(centered ? .center : .leading).fullTextHelp(sub)
                }
            }
        }
        .frame(width: width, alignment: centered ? .center : .leading)
        .contentShape(Rectangle())
    }
}

struct HoverCard<Label: View>: View {
    let action: () -> Void
    var hoverKey: String? = nil
    var menu: (() -> [MenuEntry])? = nil
    @ViewBuilder let label: (Bool) -> Label
    @State private var hovering = false

    var body: some View {
        let card = Button(action: action) { label(hovering || HoverDebug.forced(hoverKey)) }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
        if let menu { card.hoverMenu(menu) } else { card }
    }
}

struct AlbumCard: View {
    let album: AlbumRow
    var width: CGFloat = T.cardW
    var byArtist = false
    var released = false
    let shell: ShellModel
    var showEdition = false
    let open: () -> Void

    var body: some View {
        let hover = HoverCard(action: open, menu: { AlbumMenu.entries(album, shell: shell) }) { hovering in
            card { CoverArt(url: album.artworkURL, width: width, label: album.isNewRelease ? L("New||release") : nil, lifted: hovering) }
        }
        Group {
            if let links { hover.linkedLabel(LinkPiece.spoken(album.name, links)) { card { Color.clear.frame(width: width, height: width) } } } else { hover }
        }
        .collectionDrag({ .album(album, shell: shell) }, shell: shell)
    }

    private var when: String? { released ? album.releaseDay.map(fmtDay) ?? album.year.map(String.init) : album.year.map(String.init) }
    private var edition: String? { showEdition ? album.edition : nil }

    private var links: [LinkPiece]? {
        byArtist ? nil : LinkPiece.joined([LinkPiece.artist(album), LinkPiece.plain(when ?? ""), LinkPiece.plain(edition ?? "")], separator: " • ")
    }

    private func card(@ViewBuilder art: () -> some View) -> some View {
        let parts: [String] = byArtist
            ? [when, edition, songCount(album.songCount)].compactMap { $0 }
            : [album.artist, when, edition].compactMap { $0 }
        return CardBody(width: width, title: album.name, sub: parts.joined(separator: " • "), explicit: album.isExplicit, providerID: ExternalMedia.shared.albums ? album.id : nil, subLinks: links, shell: shell, download: (.album, album.id), art: art)
    }
}

/// `tag`: for lists shared with library albums.
struct UpcomingCard: View {
    let album: UpcomingAlbum
    var tag = false
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let open: () -> Void
    /// turns over at the release, the one moment the card itself changes.
    @State private var releases = 0

    var body: some View {
        HoverCard(action: open, menu: { UpcomingMenu.entries(album, shell: shell) }) { hovering in
            let _ = releases
            let left = TimeLeft(album, now: Date())
            CardBody(width: width, title: album.title, sub: releaseLine(album, left: left, short: true), explicit: album.isExplicit) {
                CoverArt(url: album.coverURL, width: width, label: tag || left.out ? left.tag : nil, countdown: tag || left.out ? nil : album, lifted: hovering)
            }
        }
        .task(id: album.releaseMoment) {
            let wait = album.releaseMoment.timeIntervalSinceNow
            guard wait > 0 else { return }
            try? await Task.sleep(for: .seconds(wait))
            if !Task.isCancelled { releases += 1 }
        }
    }
}

private struct CoverArt: View {
    let url: URL?
    let width: CGFloat
    let label: String?
    /// ticks only the label, once a second, while it counts down.
    var countdown: UpcomingAlbum? = nil
    let lifted: Bool

    var body: some View {
        ArtworkView(url: url, size: .square(width))
            .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
            .overlay(alignment: .bottomLeading) {
                if let countdown { CoverCountdown(album: countdown) } else if let label { CoverLabel(text: label).monospacedDigit() }
            }
    }
}

private struct CoverCountdown: View {
    let album: UpcomingAlbum
    @Environment(\.motionLive) private var live

    var body: some View {
        TimelineView(.seconds(live: live)) { context in CoverLabel(text: TimeLeft(album, now: context.date).short).monospacedDigit() }
    }
}

struct ArtistCard: View {
    let artist: ArtistRow
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let open: () -> Void

    var body: some View {
        HoverCard(action: open, menu: { ArtistMenu.entries(artist, shell: shell) }) { _ in
            CardBody(width: width, title: artist.name, centered: true, providerID: ExternalMedia.shared.artists ? artist.id : nil) {
                ArtworkView(url: artist.photoURL, kind: .artist, size: .square(width))
                    .clipShape(Circle())
            }
        }
        // a pointer resting on the card is the best sign the page opens next.
        .onHover { shell.prefetch(hovering: $0 ? artist.id : nil) }
    }
}

struct PlaylistCard: View {
    let playlist: PlaylistRow
    var width: CGFloat = T.gridCard
    var shell: ShellModel? = nil
    var subtitle: String? = nil
    var menu: (() -> [MenuEntry])? = nil
    let open: () -> Void

    var body: some View {
        HoverCard(action: open, menu: menu ?? shell.map { shell in { PlaylistMenu.entries(playlist, shell: shell) } }) { _ in
            CardBody(width: width, title: playlist.name, sub: subtitle ?? playlistSubtitle(playlist), shell: shell, download: (.playlist, playlist.id)) {
                PlaylistCover(playlist: playlist).sized(width)
            }
        }
        .collectionDrag({ shell.map { .playlist(playlist, shell: $0) } }, shell: shell)
    }
}

extension MixInfo {
    /// "A, B, C and more", each artist a link when a song of the mix credits it with a page.
    var artistPieces: [LinkPiece] {
        LinkPiece.names(artists, few: "{names}", many: L("{names} and more")) { name in
            (name, songs.lazy.compactMap(\.credits.first).first { $0.name == name }?.artistID.map(Route.artist))
        }
    }
}

/// a mix or station tile over its line of artists, two lines at most, each artist a link.
private struct TileCard<Tile: View>: View {
    let width: CGFloat
    let line: [LinkPiece]
    let shell: ShellModel
    @ViewBuilder let tile: Tile

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            tile
            if !line.isEmpty {
                LinkedText(pieces: line, shell: shell, lines: T.tileLines).font(.navia(T.cardText)).foregroundStyle(T.t2.color).padding(.top, T.cardTextGap)
            }
        }
        .frame(width: width, alignment: .leading)
        .contentShape(Rectangle())
    }
}

struct MixCard: View {
    let mix: MixInfo
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let open: () -> Void

    var body: some View {
        let photo = mix.seed?.photoURL
        let line = mix.artistPieces
        VividRead(picture: photo ?? mix.covers.first) { bottom in
            HoverCard(action: open, hoverKey: "mixTile", menu: { SongMenu.several(mix.songs, shell: shell, list: SongList(source: PlaySource(name: mix.title, link: .mix(mix.id)), saves: true)) }) { hovering in
                TileCard(width: width, line: line, shell: shell) { tile(photo: photo, bottom: bottom, hovering: hovering && !LowPower.shared.on) }
            }
            .linkedLabel(LinkPiece.spoken(mix.title, line)) {
                TileCard(width: width, line: line, shell: shell) { Color.clear.frame(width: width, height: width) }
            }
        }
        .collectionDrag({ .mix(mix) }, shell: shell)
    }

    private func tile(photo: URL?, bottom: RGBA?, hovering: Bool) -> some View {
        let pad = width * T.stationPad
        return ZStack(alignment: .bottomLeading) {
            VividGradient(bottom: bottom)
            if let photo { wash(photo, bottom: bottom, hovering: hovering) } else { fan(hovering: hovering && !Motion.isReduced) }
            Text(mix.name).font(.navia(width * T.stationName, T.titleWeight)).tracking(-0.01 * width * T.stationName)
                .foregroundStyle(T.tEm.color).lineLimit(1).truncationMode(.tail).fullTextHelp(mix.title)
                .frame(width: width - pad * 2, alignment: .leading)
                .padding(.leading, pad).padding(.bottom, width * T.stationNameBottom)
        }
        .frame(width: width, height: width)
        .overlay(alignment: .topLeading) { CoverLabel(text: L("Mix"), style: .mark(symbol: "shuffle", width: width)) }
        .overlay(alignment: .topTrailing) { BrandCorner(width: width) }
        .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
        .animation(T.ease(T.med), value: hovering)
    }

    private func wash(_ photo: URL, bottom: RGBA?, hovering: Bool) -> some View {
        let inset = hovering ? width * T.stationInset : 0
        let side = width - inset * 2
        return ZStack {
            ArtworkView(url: photo, kind: .artist, size: .square(side)).grayscale(1).contrast(T.mixWashContrast)
            VividGradient(bottom: bottom).blendMode(.color)
            VividGradient(bottom: bottom).opacity(T.mixWashTint)
            LinearGradient(stops: [.init(color: T.scrim.color, location: 0), .init(color: T.scrim.color.opacity(0), location: T.stationMarkShadeEnd)], startPoint: .top, endPoint: .bottom)
            LinearGradient(stops: [.init(color: T.scrim.color, location: 0), .init(color: T.scrim.color.opacity(0), location: T.mixWashShadeEnd)], startPoint: .bottom, endPoint: .top)
        }
        .compositingGroup()
        .frame(width: side, height: side)
        .clipShape(RoundedRectangle(cornerRadius: hovering ? inset : T.rMD, style: .continuous))
        .frame(width: width, height: width)
    }

    private func fan(hovering: Bool) -> some View {
        CoverFan(covers: mix.covers, side: width * T.mixFanSize, rest: T.mixFan, spread: T.mixFanHover, single: T.mixFanSingle, hovering: hovering)
            .position(x: width / 2, y: width * T.mixFanMid)
            .frame(width: width, height: width)
            .allowsHitTesting(false)
    }
}

struct CoverFan: View {
    let covers: [URL]
    let side: CGFloat
    let rest: [T.FanCard]
    let spread: [T.FanCard]
    let single: T.FanCard
    let hovering: Bool

    var body: some View {
        let cards = covers.prefix(rest.count)
        ZStack {
            ForEach(Array(cards.enumerated()), id: \.element) { index, url in
                let card = cards.count == 1 ? single : (hovering ? spread : rest)[index]
                ArtworkView(url: url, size: .square(side))
                    .clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
                    .artShadow()
                    .rotationEffect(.degrees(card.degrees), anchor: .bottom)
                    .offset(x: card.x * side, y: card.y * side)
                    .zIndex(Double(cards.count - index))
            }
        }
        .frame(width: side, height: side)
    }
}

struct VividGradient: View {
    let bottom: RGBA?

    var body: some View {
        if let bottom {
            LinearGradient(colors: [PictureColors.vividTop(bottom).color, bottom.color], startPoint: .top, endPoint: .bottom)
        } else {
            T.panel2.color
        }
    }
}

struct VividRead<Content: View>: View {
    let picture: URL?
    @ViewBuilder let content: (RGBA?) -> Content
    @State private var read: (picture: URL, color: RGBA)?

    var body: some View {
        content(picture.flatMap { PlaylistTints.shared.cachedVivid($0) ?? (read?.picture == $0 ? read?.color : nil) })
            .task(id: picture) {
                guard let picture else { return }
                if let found = await ArtRetry.until({ await PlaylistTints.shared.readVivid(picture) }) { read = (picture, found) }
            }
    }
}

struct BrandCorner: View {
    let width: CGFloat
    var ink: RGBA = T.tOnArt

    var body: some View {
        let mark = width * T.coverBrandLockup
        ZStack(alignment: .topTrailing) {
            Color.clear
            NaviaLockup(mark: mark, color: ink)
                .alignmentGuide(.top) { $0[VerticalAlignment.center] - mark / 2 }
        }
        .padding(.top, width * T.coverBrandTop)
        .padding(.trailing, width * T.coverBrandEnd)
        .frame(width: width, height: width)
        .allowsHitTesting(false)
    }
}

struct CoverLabel: View {
    enum Style { case chip, mark(symbol: String, width: CGFloat) }
    let text: String
    var style: Style = .chip

    var body: some View {
        switch style {
        case .chip:
            Text(text)
                .font(.navia(T.textXS, T.labelWeight))
                .foregroundStyle(T.tOnArt.color)
                .padding(.horizontal, T.coverLabelPadX)
                .padding(.vertical, T.coverLabelPadY)
                .background(Capsule().fill(T.scrim.color))
                .glassEdge(Capsule())
                .padding(T.coverLabelInset)
        case let .mark(symbol, width):
            let size = width * T.coverMarkText, glyph = width * T.coverMarkGlyph
            HStack(spacing: width * T.coverMarkGap) {
                Image(systemName: symbol).resizable().scaledToFit().frame(width: glyph, height: glyph)
                Text(text).font(.navia(size, T.labelWeight)).tracking(T.coverMarkTracking * size).textCase(.uppercase)
            }
            .foregroundStyle(T.coverMarkInk.color)
            .padding(width * T.coverMarkInset)
        }
    }
}

func playlistSubtitle(_ playlist: PlaylistRow) -> String {
    playlist.isMine || playlist.ownerName.isEmpty ? songCount(playlist.songCount) : "\(songCount(playlist.songCount)) • \(L("By {name}", ["name": playlist.ownerName]))"
}

/// A tile with light text on a tint, such as genre tiles and Artist Radio. It shows `T.panel2` until the tint is
/// known, then the tint darkened enough for light text, as a gradient along `tileFillAngle`.
struct TileFill: View {
    let tint: Tint?
    let width: CGFloat
    let height: CGFloat

    var body: some View {
        if let vivid = tint?.playerVivid {
            let (l, c, h) = OKLCH.from(vivid)
            let shade = OKLCH.rgb(l: l * T.tileFillShade, c: c, h: h)
            // Like CSS's gradient line, through the center at the angle and long enough that the corners land on 0% and 100%.
            let a = T.tileFillAngle * .pi / 180
            let (dx, dy) = (sin(a), -cos(a))
            let half = (abs(width * dx) + abs(height * dy)) / 2
            LinearGradient(colors: [vivid.color, shade.color],
                           startPoint: UnitPoint(x: 0.5 - dx * half / width, y: 0.5 - dy * half / height),
                           endPoint: UnitPoint(x: 0.5 + dx * half / width, y: 0.5 + dy * half / height))
                .transition(.opacity)
        } else {
            T.panel2.color
        }
    }
}

/// One Artist Radio station on Home, with the seed artist and its neighbors that have photos.
struct ArtistStation: Identifiable, Equatable, Sendable {
    let seed: ArtistRow
    let neighbors: [ArtistRow]
    var id: String { seed.id }
}

/// An Artist Radio tile on Home, on the tint of the seed's photo. The seed's round photo sits in front of up to two
/// neighbors, which spread on hover. The name shrinks, then truncates, to fit. A click starts the seed's radio.
struct ArtistStationCard: View {
    let station: ArtistStation
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let play: () -> Void
    @State private var hex: String?

    var body: some View {
        let line = LinkPiece.names(station.neighbors, few: L("With {names}"), many: L("With {names} and more")) { ($0.name, .artist($0.id)) }
        HoverCard(action: play, hoverKey: "stationTile", menu: { ArtistMenu.radio(station.seed, shell: shell) }) { hovering in
            TileCard(width: width, line: line, shell: shell) { tile(hovering: hovering && !LowPower.shared.on) }
        }
        .linkedLabel(LinkPiece.spoken(L("Play {name}", ["name": L("{name} Radio", ["name": station.seed.name])]), line)) {
            TileCard(width: width, line: line, shell: shell) { Color.clear.frame(width: width, height: width) }
        }
        .task(id: station.seed.photoURL) {
            guard let url = station.seed.photoURL else { return }
            let source = PlaylistCoverSource.image(url)
            if let known = PlaylistTints.shared.cached(source) { hex = known } else { hex = await PlaylistTints.shared.read(source) }
        }
    }

    private func tile(hovering: Bool) -> some View {
        let tint = hex.map { Tint(hex: $0) }
        let inset = hovering ? width * T.stationInset : 0
        let ink = (tint?.playerVivid ?? T.panel2).mixed(with: RGBA(0, 0, 0), amount: T.stationShade)
        let pad = width * T.stationPad
        let photo = width - inset * 2
        return ZStack(alignment: .bottomLeading) {
            TileFill(tint: tint, width: width, height: width)
            ZStack {
                ArtworkView(url: station.seed.photoURL, kind: .artist, size: .square(photo))
                LinearGradient(stops: [.init(color: ink.color, location: 0), .init(color: ink.color.opacity(0), location: T.stationShadeEnd)],
                               startPoint: .bottom, endPoint: .top)
                LinearGradient(stops: [.init(color: T.scrim.color, location: 0), .init(color: T.scrim.color.opacity(0), location: T.stationMarkShadeEnd)],
                               startPoint: .top, endPoint: .bottom)
            }
            .frame(width: photo, height: photo)
            .clipShape(RoundedRectangle(cornerRadius: hovering ? inset : T.rMD, style: .continuous))
            .frame(width: width, height: width)
            if !station.neighbors.isEmpty { faces(hovering: hovering).padding(.leading, pad).padding(.bottom, width * T.stationFacesBottom) }
            Text(station.seed.name).font(.navia(width * T.stationName, T.titleWeight)).tracking(-0.01 * width * T.stationName)
                .foregroundStyle(T.tEm.color).lineLimit(1).truncationMode(.tail).fullTextHelp(station.seed.name)
                .frame(width: width - pad * 2, alignment: .leading)
                .padding(.leading, pad).padding(.bottom, width * T.stationNameBottom)
        }
        .frame(width: width, height: width)
        .overlay(alignment: .topLeading) { CoverLabel(text: L("Radio"), style: .mark(symbol: "dot.radiowaves.left.and.right", width: width)) }
        .overlay(alignment: .topTrailing) { BrandCorner(width: width) }
        .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
        .animation(T.ease(T.med), value: hovering)
    }

    /// each face grows from its bottom-left corner; a later one also shifts right by its place times the spread.
    private func faces(hovering: Bool) -> some View {
        let face = width * T.stationFace
        return HStack(spacing: width * T.stationFaceGap) {
            ForEach(Array(station.neighbors.prefix(3).enumerated()), id: \.element.id) { index, n in
                ArtworkView(url: n.photoURL, kind: .artist, size: .square(face))
                    .clipShape(Circle())
                    .scaleEffect(hovering ? T.stationFaceHover : 1, anchor: .bottomLeading)
                    .offset(x: hovering ? CGFloat(index) * width * T.stationFaceSpread : 0)
            }
        }
    }
}

struct PlayTile: View {
    let artist: ArtistRow
    let band: String
    let title: String
    let subtitle: String
    var width: CGFloat = T.cardW
    let shell: ShellModel
    let songs: () -> [SongRow]

    var body: some View {
        HoverCard(action: { shell.player.play(songs(), at: 0, shuffle: false) },
                  menu: { SongMenu.several(songs(), shell: shell, list: SongList(source: PlaySource(name: title), saves: true,
                                                                                 artist: MenuEntry(title: L("Go to Artist")) { shell.go(.artist(artist.id)) })) }) { hovering in
            let tint = (shell.library.liveTint("ar-\(artist.id)") ?? artist.tintHex).flatMap(RGBA.init(hex:)) ?? T.tintFallback
            let bandH = width * 0.31
            CardBody(width: width, title: title, sub: subtitle) {
                ZStack(alignment: .top) {
                    tint.color
                    VStack(spacing: 0) {
                        ZStack(alignment: .bottomLeading) {
                            tint.mixed(with: T.essentialsPaper, amount: 0.32).color
                            Text(band).font(.system(size: width * 0.136, weight: T.labelWeight)).tracking(-0.025 * width * 0.136)
                                .foregroundStyle(T.essentialsInk.color)
                                .padding(.horizontal, width * 0.036)
                                .padding(.bottom, width * 0.03)
                        }
                        .frame(height: bandH)
                        ArtworkView(url: artist.photoURL, kind: .artist, focusY: 0.2, size: CGSize(width: width, height: width - bandH))
                    }
                }
                .frame(width: width, height: width)
                .overlay(alignment: .topTrailing) { BrandCorner(width: width, ink: T.essentialsInk) }
                .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
                .compositingGroup()
            }
        }
        .accessibilityLabel(L("Play {title}", ["title": title]))
    }
}

/// an image set in `Assets.xcassets`, sized for page headers.
nonisolated enum BundledCover: Hashable, Sendable {
    case likedSongs
    var asset: String { "LikedSongs" }
}

struct PlaylistCover: View {
    var collage: [URL] = []
    var coverURL: URL? = nil
    var small = false
    /// A quiet corner mark for a list the app made, such as "Mix". Hidden at the small size.
    var label: String? = nil
    /// Navia's own cover from the asset catalog, in place of the server's.
    var bundled: BundledCover? = nil
    /// plays an animated server image (the page header).
    var animates = false
    /// fills the frame it's given, cells cropped at `focusY`, square-cornered and unmarked: a sheet's cover band.
    var band = false
    var side: CGFloat? = nil

    /// Navia's bundled cover, so it's the same on every server.
    static var likedSongs: PlaylistCover {
        var cover = PlaylistCover()
        cover.bundled = .likedSongs
        return cover
    }

    private init() {}

    init(mix: MixInfo) {
        collage = mix.covers
        label = L("Mix")
    }

    init(playlist: PlaylistRow, small: Bool = false, animates: Bool = false) {
        collage = playlist.collage
        coverURL = playlist.coverURL
        self.small = small
        self.animates = animates
    }

    init(ref: PlaylistRef, small: Bool = false) {
        collage = ref.collage
        coverURL = ref.coverURL
        self.small = small
    }

    var body: some View {
        if band {
            GeometryReader { geo in
                serverCover(geo.size)
                    .frame(width: geo.size.width, height: geo.size.height, alignment: .topLeading)
                    .clipped()
            }
        } else if let side {
            square(side)
        } else {
            GeometryReader { square($0.size.width) }.aspectRatio(1, contentMode: .fit)
        }
    }

    private func square(_ side: CGFloat) -> some View {
        serverCover(.square(side))
            .frame(width: side, height: side, alignment: .topLeading)
            .overlay(alignment: .bottomLeading) {
                if let label, !small { CoverLabel(text: label) }
            }
            .clipShape(RoundedRectangle(cornerRadius: small ? T.sidebarCoverR : T.rMD, style: .continuous))
    }

    func asBand() -> PlaylistCover {
        var cover = self
        cover.band = true
        return cover
    }

    func sized(_ side: CGFloat) -> PlaylistCover {
        var cover = self
        cover.side = side
        return cover
    }

    private var focusY: CGFloat? { band ? T.sheetCoverFocusY : nil }

    /// the server's image, else the album grid, else a plain placeholder.
    @ViewBuilder private func serverCover(_ size: CGSize) -> some View {
        if let bundled {
            // pre-sized for the page header, decoded once and cached by the system.
            Image(bundled.asset).resizable().interpolation(.high).aspectRatio(contentMode: .fill).frame(width: size.width, height: size.height).clipped()
        } else if let coverURL {
            ArtworkView(url: coverURL, focusY: focusY, animates: animates, standIn: AnyView(albumCover(size)), size: size)
        } else {
            albumCover(size)
        }
    }

    @ViewBuilder private func albumCover(_ size: CGSize) -> some View {
        if collage.count == 1 {
            ArtworkView(url: collage[0], focusY: focusY, size: size)
        } else if !collage.isEmpty {
            collageGrid(size)
        } else {
            ArtworkView(url: nil, size: size)
        }
    }

    /// Cells in reading order, repeating so none is empty, as Navidrome tiles its own.
    private var cells: [URL] { Self.gridCells(collage) }

    nonisolated static func gridCells<Tile>(_ tiles: [Tile]) -> [Tile] {
        switch tiles.count {
        case 1: [tiles[0], tiles[0], tiles[0], tiles[0]]
        case 2: [tiles[0], tiles[1], tiles[1], tiles[0]]
        case 3: [tiles[0], tiles[1], tiles[2], tiles[0]]
        default: Array(tiles.prefix(4))
        }
    }

    private func collageGrid(_ size: CGSize) -> some View {
        VStack(spacing: 0) {
            ForEach(0..<2, id: \.self) { row in
                HStack(spacing: 0) {
                    ForEach(0..<2, id: \.self) { col in
                        ArtworkView(url: cells[row * 2 + col], focusY: focusY, size: CGSize(width: size.width / 2, height: size.height / 2))
                    }
                }
            }
        }
    }
}
