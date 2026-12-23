import NaviaCoreFFI
import SwiftUI

/// Every artist as a grid or a split view, narrowed by the filter row and the page search together.
struct ArtistsPage: View {
    let shell: ShellModel
    @State private var holder = Once<any ArtistsViewModel>()
    @State private var filtersHolder = Once<FiltersModel>()
    @State private var any = false
    @State private var selected: String?
    @AppStorage("artistLayout") private var layout = PageLayout.grid.rawValue
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.pageMemory) private var memory

    var body: some View {
        let artists = holder.get("artists", in: memory, read: { $0.query }, restore: { $0.query = $1 }) { shell.library.artists() }
        let filters = filtersHolder.get("filters", in: memory, read: { $0.pageState }, restore: { $0.pageState = $1 }) {
            let model = FiltersModel(core: (shell.library as? CoreLibraryModel)?.core, page: .artists)
            model.onChange = { [weak artists] settings in artists?.filterSettings = settings }
            return model
        }
        let narrowed = !artists.query.isEmpty || filters.isFiltering
        PageFrame(shell: shell, nav: .none, title: L("Artists"), detail: narrowed ? Ln("{count} match", "{count} matches", artists.count) : artists.count == 0 ? nil : Ln("{count} artist", "{count} artists", artists.count), hasRight: any, refresh: .library) {
            LayoutToggle(layout: $layout)
            SearchPill(placeholder: L("Search Artists"), text: Binding(get: { artists.query }, set: { artists.query = $0 }), accent: shell.theme.accent)
        } content: {
            Group {
                if layout == PageLayout.split.rawValue && artists.count > 0 {
                    split(artists, filters: filters)
                } else {
                    PageScroll(row: { filterRow(filters) }) {
                        results(artists, filters: filters)
                    }
                }
            }
            .task(id: any) { await filters.load() }
        }
        // The search shows once the library has artists, and stays while it narrows them.
        .onChange(of: artists.count > 0, initial: true) { _, has in if has { any = true } }
    }

    @ViewBuilder private func filterRow(_ filters: FiltersModel) -> some View {
        if !filters.available.isEmpty {
            FilterRow(shell: shell, filters: filters)
                .padding(.horizontal, T.gutter)
        }
    }

    /// The filter row, then the shown artists beside the chosen one's page. With none chosen, or the choice filtered
    /// out, the first artist shows.
    private func split(_ artists: any ArtistsViewModel, filters: FiltersModel) -> some View {
        let current = selected.flatMap { id in (0..<artists.count).lazy.compactMap { artists.artist(at: $0) }.first { $0.id == id } } ?? artists.artist(at: 0)
        return VStack(alignment: .leading, spacing: 0) {
            filterRow(filters)
                .padding(.top, PagePadding.rowTop)
                .padding(.bottom, T.filterRowGap)
                .padding(.trailing, dockUnder)
            SplitView(top: 0) {
                ForEach(0..<artists.count, id: \.self) { index in
                    if let artist = artists.artist(at: index) {
                        let counts = artists.counts(of: artist.id)
                        SplitItem(on: artist.id == current?.id, last: index == artists.count - 1, title: artist.name,
                                  subtitle: counts.map { "\(albumCount(Int($0.albums))) • \(songCount(Int($0.songs)))" } ?? "",
                                  action: { selected = artist.id }) {
                            ArtworkView(url: artist.photoURL, kind: .artist).clipShape(Circle())
                        }
                        .hoverMenu { ArtistMenu.entries(artist, shell: shell) }
                    }
                }
            } detail: {
                if let current {
                    ArtistDetail(shell: shell, artist: current, embedded: true, scrollTop: 0,
                                 logo: shell.artistArt ? AppleArt.shared.logoSize(artist: current.id, embedded: true) : nil).id(current.id)
                }
            }
        }
    }

    @ViewBuilder private func results(_ artists: any ArtistsViewModel, filters: FiltersModel) -> some View {
        if artists.count == 0 && artists.isLoading {
            PageLoadingView()
        } else if artists.count == 0 && filters.isFiltering {
            EmptyStateView(symbol: "magnifyingglass", title: L("No artists match"),
                           hint: artists.query.isEmpty ? L("No artists fit these filters.") : L("Nothing matches “{query}” with these filters.", ["query": artists.query]),
                           actionTitle: L("Clear All")) {
                artists.query = ""
                filters.clear()
            }
        } else if artists.count == 0 && !artists.query.isEmpty {
            EmptyStateView(symbol: "magnifyingglass", title: L("No artists match"), hint: L("Nothing here matches “{query}”.", ["query": artists.query]),
                           actionTitle: L("Clear Search")) { artists.query = "" }
        } else if artists.count == 0 {
            LibraryEmptyState(library: shell.library, symbol: "music.microphone", title: L("No artists"))
        } else {
            LazyCardGrid(count: artists.count) { index, width in
                if let artist = artists.artist(at: index) {
                    ArtistCard(artist: artist, width: width, shell: shell) { shell.go(.artist(artist.id)) }
                }
            }
        }
    }
}

struct ArtistPage: View {
    let shell: ShellModel
    let id: String
    @State private var scroll = BannerScroll()
    @State private var head = ArtistHead()

    var body: some View {
        if let artist = shell.library.artist(id: id) {
            // a banner answering while the page is scrolled comes in once it's back at its top, so nothing under the
            // pointer moves.
            AppleArtRead(shell: shell, kind: .artist, id: artist.id, logo: max(T.appleLogoMaxW, T.appleLogoMaxH),
                         box: { $0.bannerArtBox }, head: head, settles: scroll.atTop) { shown in
                let banner = shown.flatMap { shown in (shell.library as? CoreLibraryModel)?.core.map { ArtistBanner(shown: shown, scroll: scroll, core: $0, artistID: artist.id) } }
                let waiting = head.waiting
                PageFrame(shell: shell, nav: .icons) {
                    ArtistDetail(shell: shell, artist: artist, banner: banner, waiting: waiting, scroll: scroll,
                                 logo: shell.artistArt ? AppleArt.shared.logoSize(artist: artist.id, embedded: false) : nil).id(artist.id)
                }
                // the tone waits with the page for Apple's answer, and a banner's takes the photo's place.
                .pageTone(id: artist.id, cover: waiting || banner?.shown.toneHex != nil ? .none : artist.photoURL.map { .photo($0) } ?? .none,
                          over: waiting ? nil : banner?.shown.toneHex, overColor: .own, reach: .whole)
            }
        } else {
            PageFrame(shell: shell) {
                PageScroll {
                    if (shell.library as? CoreLibraryModel)?.readingArtist(id) == true {
                        PageLoadingView()
                    } else {
                        EmptyStateView(symbol: "music.microphone", title: L("This artist isn't in the library"))
                    }
                }
            }
        }
    }
}

/// one artist's page without its frame. `embedded` is the split view's version, without the photo's colors.
struct ArtistDetail: View {
    let shell: ShellModel
    let artist: ArtistRow
    var embedded = false
    /// `PageScroll.top`, set when the page sits below other content.
    var scrollTop: CGFloat? = nil
    /// Apple's banner, which takes the place of the photo and its colors.
    var banner: ArtistBanner? = nil
    /// the page waits for Apple's answer: laid out and loading, not shown yet.
    var waiting = false
    var scroll: BannerScroll? = nil
    /// the logo's size at its source, where it takes the name's place beside the photo.
    var logo: CGSize? = nil
    @PageState private var query: String

    init(shell: ShellModel, artist: ArtistRow, embedded: Bool = false, scrollTop: CGFloat? = nil, banner: ArtistBanner? = nil, waiting: Bool = false, scroll: BannerScroll? = nil, logo: CGSize? = nil) {
        self.shell = shell
        self.artist = artist
        self.embedded = embedded
        self.scrollTop = scrollTop
        self.banner = banner
        self.waiting = waiting
        self.scroll = scroll
        self.logo = logo
        _query = PageState(wrappedValue: "", "query-\(artist.id)")
    }
    @Environment(\.pageContext.end) private var end
    @Environment(\.pageContext.gutter) private var gutter
    @Environment(\.pageContext[atMost: 620]) private var narrow
    @Environment(\.pageContext[atMost: 900]) private var tight
    @Environment(\.pageInk) private var ink

    var body: some View {
        let library = shell.library
        let needle = SearchNeedle(query)
        // Nil while the server's list is loading, so neither albums nor "nothing here" show.
        let discography = library.discography(for: artist)
        let loading = discography == nil
        let parts = (discography?.parts ?? []).map { part in
            DiscographyPart(section: part.section, albums: needle.isEmpty ? part.albums : part.albums.filter { needle.matches($0.name) })
        }.filter { !$0.albums.isEmpty }
        let known = library.topSongsKnown(for: artist)
        // while they're asked, quiet rows hold the section's room so nothing below jumps when they land.
        let placeholders = known == nil && needle.isEmpty ? T.artistTopRows : 0
        let top = known ?? []
        let songs = needle.isEmpty ? Array(top.prefix(T.artistTopRows)) : library.songs(by: artist, matching: query)
        let latest = needle.isEmpty ? discography?.latest : nil
        return PageScroll(photo: embedded ? nil : artist.photoURL, top: scrollTop, keep: "artist-\(artist.id)", banner: banner, scroll: scroll) {
            if let banner { bannerHeader(artist, banner: banner) } else { header(artist, top: top) }
            if !songs.isEmpty || latest != nil || placeholders > 0 {
                columns(songs: songs, placeholders: placeholders, latest: latest, needle: needle.folded)
            }
            if needle.isEmpty { UpcomingShelf(albums: library.upcoming(for: artist), shell: shell) }
            ForEach(parts) { part in
                // with more than one release type, the first one's button opens them all.
                let all = needle.isEmpty && parts.count > 1 && part.id == parts.first?.id
                Shelf(title: part.section.title, action: needle.isEmpty ? { shell.openAlbums(.artist(artist.id, part.section), sort: .year) } : nil,
                      more: all ? ShelfMore(title: L("See Discography")) { shell.openAlbums(.artist(artist.id, nil), sort: .year) } : nil) {
                    let shared = part.albums.sharedNames
                    ForEach(part.albums) { album in AlbumCard(album: album, shell: shell, showEdition: shared.contains(album.name.lowercased())) { shell.go(.album(album.id)) } }
                }
            }
            // Similar Artists last, once answered. Hidden when empty.
            if needle.isEmpty {
                let similar = library.similarArtists(for: artist)
                if !similar.isEmpty {
                    Shelf(title: L("Similar Artists")) {
                        ForEach(similar) { other in ArtistCard(artist: other, shell: shell) { shell.go(.artist(other.id)) } }
                    }
                }
            }
            if !needle.isEmpty && songs.isEmpty && parts.isEmpty && !loading {
                EmptyStateView(symbol: "magnifyingglass", title: L("No matches"), hint: L("Nothing by {name} matches “{query}”.", ["name": artist.name, "query": query]), compact: true, actionTitle: L("Clear Search")) { query = "" }
            }
            if needle.isEmpty && top.isEmpty && placeholders == 0 && (discography?.parts ?? []).isEmpty && !loading {
                EmptyStateView(symbol: "music.microphone", title: L("No songs or albums"), compact: true)
            }
        }
        .padding(.trailing, end)
        .opacity(waiting ? 0 : 1)
        .allowsHitTesting(!waiting)
        .animation(T.ease(T.landFade), value: waiting)
    }

    /// The header, with the uncropped photo beside the name and controls, over the page glow.
    private func header(_ artist: ArtistRow, top: [SongRow]) -> some View {
        let library = shell.library
        let current = library.artist(id: artist.id) ?? artist
        let info = VStack(alignment: .leading, spacing: T.artistHeadTitleGap) {
            PhotoTitle(artist: artist, size: logo, embedded: embedded)
            actionBar(artist, current: current)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        return Group {
            if narrow {
                VStack(alignment: .leading, spacing: T.artistHeadGap) { ArtistPhoto(url: artist.photoURL); info }
            } else {
                HStack(alignment: .bottom, spacing: T.artistHeadGap) { ArtistPhoto(url: artist.photoURL); info }
            }
        }
        .padding(.horizontal, gutter)
    }

    private func actionBar(_ artist: ArtistRow, current: ArtistRow) -> some View {
        ActionRow(spacing: T.px(10), pushTrailing: !tight) {
            playActions(artist, current: current)
        } trailing: {
            searchPill
        }
    }

    private func playActions(_ artist: ArtistRow, current: ArtistRow) -> some View {
        let library = shell.library
        return PlayActions(songs: library.playableSongs(for: artist), shell: shell) {
            if library.favoritesOn {
                IconButton(symbol: "heart", label: L("Favorite"), active: current.isFavorite, inGlass: true, pop: true) { shell.library.toggleFavorite(artist: artist.id) }
            }
            if ArtistAbout.of(current, shell: shell) != nil {
                IconButton(symbol: "info.circle", label: L("About {name}", ["name": artist.name]), inGlass: true) { shell.openAbout(artist.id) }
            }
            if embedded {
                IconButton(symbol: "arrow.up.right", label: L("Go to Artist"), inGlass: true) { shell.go(.artist(artist.id)) }
            }
            MenuIconButton(symbol: "ellipsis", label: L("More")) { ArtistMenu.entries(current, shell: shell) }
        }
    }

    private var searchPill: some View {
        SearchPill(placeholder: L("Search Artist"), text: $query, accent: shell.theme.accent)
    }

    /// over Apple's banner: the logo or the name, and the actions centered over its lower part.
    private func bannerHeader(_ artist: ArtistRow, banner: ArtistBanner) -> some View {
        let current = shell.library.artist(id: artist.id) ?? artist
        return BannerHead {
            VStack(spacing: T.artistHeadTitleGap) {
                AppleTitle(name: artist.name, size: banner.shown.logo, logo: banner.shown.art?.logo, under: banner.shown.art?.picture)
                    .onGeometryChange(for: CGRect.self, of: { $0.frame(in: .named(BannerScroll.space)) }) { box in
                        if banner.scroll.title != box { banner.scroll.title = box }
                    }
                if tight {
                    VStack(spacing: T.px(10)) {
                        HStack(spacing: T.px(10)) { playActions(artist, current: current) }
                        searchPill
                    }
                } else {
                    ZStack {
                        HStack(spacing: T.px(10)) { playActions(artist, current: current) }
                        searchPill.frame(maxWidth: .infinity, alignment: .trailing)
                    }
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, gutter)
            .padding(.bottom, T.appleBannerContentBottom)
        }
    }

    /// Top Songs and Latest Release in two equal columns, or stacked when narrow.
    private func columns(songs: [SongRow], placeholders: Int, latest: AlbumRow?, needle: String) -> some View {
        let stacked = tight || latest == nil || (songs.isEmpty && placeholders == 0)
        return Group {
            if stacked {
                VStack(alignment: .leading, spacing: T.artistColumnsStackGap) { songsColumn(songs, placeholders, needle); latestColumn(latest) }
            } else {
                HStack(alignment: .top, spacing: T.artistColumnsGap) {
                    songsColumn(songs, placeholders, needle).frame(maxWidth: .infinity, alignment: .topLeading)
                    latestColumn(latest).frame(maxWidth: .infinity, alignment: .topLeading)
                }
            }
        }
        .padding(.horizontal, gutter)
    }

    @ViewBuilder private func songsColumn(_ songs: [SongRow], _ placeholders: Int, _ needle: String) -> some View {
        if !songs.isEmpty || placeholders > 0 {
            VStack(alignment: .leading, spacing: T.px(12)) {
                SectionTitle(title: needle.isEmpty ? L("Top Songs") : L("Songs"), action: needle.isEmpty ? { shell.go(.artistTop(artist.id)) } : nil)
                SongColumnsView(songs: songs, shell: shell, one: true, gutter: 0, placeholders: placeholders)
            }
        }
    }

    @ViewBuilder private func latestColumn(_ latest: AlbumRow?) -> some View {
        if let latest {
            VStack(alignment: .leading, spacing: T.px(14)) {
                SectionTitle(title: L("Latest Release"))
                Button { shell.go(.album(latest.id)) } label: {
                    HStack(alignment: .top, spacing: T.px(25)) {
                        ArtworkView(url: latest.artworkURL, size: .square(T.cardW))
                            .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
                        VStack(alignment: .leading, spacing: 0) {
                            if let year = latest.year { Text(String(year)).font(.navia(T.latestYearText, T.latestYearWeight)).foregroundStyle(ink.t2.color).padding(.bottom, T.px(8)) }
                            Text(latest.name).font(.navia(T.latestTitleText, T.latestTitleWeight))
                            Text(songCount(latest.songCount)).font(.navia(T.latestCountText)).foregroundStyle(ink.t2.color)
                        }
                        .padding(.top, T.px(2))
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .hoverMenu { AlbumMenu.entries(latest, shell: shell) }
            }
        }
    }
}

/// the name beside the photo, or Apple's logo for the artist.
private struct PhotoTitle: View {
    let artist: ArtistRow
    let size: CGSize?
    let embedded: Bool
    @Environment(\.displayScale) private var scale

    var body: some View {
        let side = UInt32((max(T.appleLogoMaxW, T.appleLogoMaxH) * scale).rounded(.up))
        AppleTitle(name: artist.name, size: size, logo: size == nil ? nil : AppleArt.shared.logo(artist: artist.id, side: side),
                   photo: embedded ? nil : artist.photoURL, alignment: .leading)
            .task(id: size == nil ? nil : "\(artist.id)@\(side)") {
                if size != nil { await AppleArt.shared.loadLogo(artist: artist.id, side: side) }
            }
    }
}

/// the banner header's room, the banner's height, with its content at the foot.
private struct BannerHead<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.pageContext.bannerHeight) private var height

    var body: some View {
        content.frame(maxWidth: .infinity, minHeight: height, alignment: .bottom)
            .coordinateSpace(.named(BannerScroll.space))
    }
}

/// The artist's photo uncropped, `heroArt` tall, up to `artistArtMaxRatio` wide, rounded and shadowed. Square while
/// loading, and a placeholder without one.
struct ArtistPhoto: View {
    let url: URL?
    @State private var aspect: CGFloat = 1

    var body: some View {
        ArtworkView(url: url, kind: .artist, size: CGSize(width: T.heroArt * min(aspect, T.artistArtMaxRatio), height: T.heroArt))
            .clipShape(RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
            .shadow(T.shadowArt)
            .task(id: url) {
                guard let url, let image = await ArtworkLoader.shared.load(url, pixels: CoreArt.shapePixels, remember: false), image.size.height > 0 else { aspect = 1; return }
                aspect = image.size.width / image.size.height
            }
    }
}

/// the server's top songs for an artist that are in the library, in the server's order.
struct TopSongsPage: View {
    let shell: ShellModel
    let id: String

    var body: some View {
        if let artist = shell.library.artist(id: id) {
            let top = shell.library.topSongs(for: artist)
            PageFrame(shell: shell, nav: .icons) { TopSongsList(shell: shell, artist: artist, top: top).id(top.map(\.id)) }
        } else {
            PageFrame(shell: shell) {
                PageScroll { EmptyStateView(symbol: "music.microphone", title: L("This artist isn't in the library")) }
            }
        }
    }
}

/// rebuilt when the server's answer arrives, so its model holds the full list.
private struct TopSongsList: View {
    let shell: ShellModel
    let artist: ArtistRow
    let top: [SongRow]
    @State private var holder = Once<any SongsViewModel>()
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.pageContext.windowHeight) private var windowHeight
    @Environment(\.pageContext.hasBar) private var hasBar
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let songs = holder.get { shell.library.songs(forArtistTop: top) }
        let summary = songsAndLength(top.count, seconds: top.reduce(0) { $0 + $1.duration })
        let header = VStack(alignment: .leading, spacing: T.headActionsGap) {
            CoverHead(title: L("Top Songs")) {
                ArtworkView(url: artist.photoURL, kind: .artist)
                    .clipShape(RoundedRectangle(cornerRadius: T.rMD, style: .continuous))
            } meta: {
                LinkedText(pieces: [LinkPiece(id: 0, text: artist.name, route: .artist(artist.id)), LinkPiece(id: 1, text: " • \(summary)", route: nil)], shell: shell)
                    .font(.navia(T.textMD))
            }
            HStack(spacing: T.actionRowGap) {
                PlayActions(songs: top, shell: shell) { EmptyView() }
                Spacer(minLength: 0)
            }
        }
        .padding(.leading, T.gutter)
        .padding(.trailing, T.gutter + dockUnder)
        .padding(.top, PagePadding.top)
        .padding(.bottom, T.sectionGap)
        .background(alignment: .top) { if let url = artist.photoURL { PageGlow(url: url, windowHeight: windowHeight) } }
        if isSnapshot || top.isEmpty {
            header.frame(maxHeight: .infinity, alignment: .top)
        } else {
            SongsTable(songs: songs, shell: shell, revision: songs.revision, editRevision: songs.editRevision,
                       nowPlayingID: shell.player.current?.id, pageHeader: AnyView(header),
                       bottomInset: PagePadding.bottom(hasBar: hasBar), sort: nil)
        }
    }
}
