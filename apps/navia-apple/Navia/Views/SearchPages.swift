import SwiftUI

/// Search and Browse share one page and frame, so the field keeps its identity, focus and text as results appear.
struct SearchPage: View {
    let shell: ShellModel
    @State private var sort: SearchSort = .relevance
    @State private var descending = false
    @PageState("favoritesOnly") private var favoritesPicked = false
    @PageState("scope") private var scope = L("All Results")
    @State private var results: SearchResults?
    @State private var resultsFor: SearchKey?
    @State private var online = FoundPlaylists()
    @State private var onlineFor: OnlineKey?
    @State private var grown = Grown()
    @Environment(\.pageContext.gutter) private var gutter
    @Environment(\.pageContext.gridWidth) private var gridWidth
    @Environment(\.isSnapshot) private var isSnapshot
    @Environment(\.pageInk) private var ink

    /// only while the server has favorites on.
    private var favoritesOnly: Bool {
        get { favoritesPicked && shell.library.favoritesOn }
        nonmutating set { favoritesPicked = newValue }
    }

    private let scopes = [L("All Results"), L("Artists"), L("Albums"), L("Songs"), L("Playlists")]
    private var allResults: Bool { scope == L("All Results") }

    private var query: String {
        if case .search(let text) = shell.route { return text }
        return ""
    }

    /// everything a search depends on; a new key cancels the last search.
    private struct SearchKey: Hashable {
        let external: Bool
        let query: String
        let sort: SearchSort
        let favoritesOnly: Bool
        let limit: Int?
        let revision: Int
    }

    private var key: SearchKey { SearchKey(external: (shell.library as? CoreLibraryModel)?.discoverExternal == true, query: query, sort: sort, favoritesOnly: favoritesOnly, limit: limit, revision: shell.library.collectionRevision) }

    private struct Grown: Equatable {
        var under = ""
        var pages = 1
        var online = 1
    }

    private var growsUnder: String { [query, scope, String(favoritesOnly)].joined(separator: "\u{1}") }
    private var current: Grown { grown.under == growsUnder ? grown : Grown(under: growsUnder) }
    private var pages: Int { current.pages }
    private var limit: Int? { allResults ? nil : T.searchScopePage * pages }

    private func reachedEnd(_ kind: SearchFull, in results: SearchResults) {
        guard resultsFor == key, results.full.contains(kind) else { return }
        var next = current
        next.pages += 1
        grown = next
    }

    private func reachedOnlineEnd() {
        guard onlineFor == onlineKey, online.more else { return }
        var next = current
        next.online += 1
        grown = next
    }

    private struct OnlineKey: Hashable {
        let query: String
        let asks: Bool
        let pages: Int
    }

    private var onlineKey: OnlineKey { OnlineKey(query: query, asks: !favoritesOnly && shell.library.spotify?.isOn == true, pages: allResults ? 1 : current.online) }

    var body: some View {
        let searching = !query.isEmpty
        PageFrame(shell: shell, nav: .search, hasRight: true) {
            GlassGroup {
                sortButton
                if shell.library.favoritesOn {
                    GlassDivider()
                    MenuIconButton(symbol: "line.3.horizontal.decrease", label: L("Filter"), size: T.menuButtonGlyph) { filterEntries }
                }
            }
            .opacity(searching ? 1 : 0)
            .animation(T.ease(T.pageFade), value: searching)
            .allowsHitTesting(searching)
            .accessibilityHidden(!searching)
        } content: {
            if !searching {
                browse
            } else if let shown = isSnapshot ? (shell.library as? SampleLibrary)?.search(query, sort: sort, favoritesOnly: favoritesOnly) : results {
                let likely = likelyArtists(shown)
                resultsView(ordered(shown), settled: isSnapshot || resultsFor == key)
                    .task(id: likely) {
                        try? await Task.sleep(for: .seconds(T.searchPrefetchWait))
                        guard !Task.isCancelled else { return }
                        shell.prefetchRecords(artists: likely)
                    }
            } else {
                Color.clear
            }
        }
        .task(id: key) { await runSearch(for: key) }
        .onAppear { shell.library.warmSearch() }
        .task(id: onlineKey) { await askOnline(onlineKey) }
    }

    /// the top artist and the artists in view, likely to be opened next.
    private func likelyArtists(_ results: SearchResults) -> [String] {
        let columns = gridFit(width: max(T.gridCard, gridWidth - 2 * gutter), cell: T.gridCard, gap: T.cardGap).columns
        var ids: [String] = []
        if allResults, case .artist(let artist)? = results.top { ids.append(artist.id) }
        for artist in results.artists.prefix(columns) where !ids.contains(artist.id) { ids.append(artist.id) }
        return ids
    }

    private var sortButton: some View {
        SortButton(symbol: "arrow.up.arrow.down", label: L("Sort"), options: SearchSort.allCases, title: \.label, current: sort,
                   descending: sortDirection(sort.hasDirection, get: { descending }, set: { descending = $0 })) { if sort != $0 { sort = $0; descending = $0.startsDescending } }
    }

    private func ordered(_ r: SearchResults) -> SearchResults {
        guard sort.hasDirection, descending != sort.startsDescending else { return r }
        return SearchResults(top: r.top, topSongs: r.topSongs, artists: r.artists, albums: r.albums.reversed(), songs: r.songs,
                             playlists: sort == .name ? r.playlists.reversed() : r.playlists, full: r.full)
    }

    private var filterEntries: [MenuEntry] {
        [MenuEntry(title: L("Everything"), checked: !favoritesOnly) { favoritesOnly = false },
         MenuEntry(title: L("Favorites"), checked: favoritesOnly) { favoritesOnly = true }]
    }

    /// Runs after the view settles on a key. SwiftUI cancels it when the key changes, so an older search can't land.
    private func runSearch(for key: SearchKey) async {
        guard !key.query.isEmpty else {
            results = nil
            resultsFor = nil
            return
        }
        if results != nil {
            // Keys arrive faster than a full-text query on a big library, so only the end of a burst is worth asking for.
            try? await Task.sleep(for: .milliseconds(60))
            guard !Task.isCancelled else { return }
        }
        let found = await shell.library.searchResults(key.query, sort: key.sort, favoritesOnly: key.favoritesOnly, limit: key.limit)
        guard !Task.isCancelled, key == self.key else { return }
        results = found
        resultsFor = key
        guard key.external, !key.favoritesOnly, let library = shell.library as? CoreLibraryModel else { return }
        try? await Task.sleep(for: .milliseconds(250))
        let combined = await library.addingExternal(found, query: key.query, sort: key.sort, limit: key.limit)
        guard !Task.isCancelled, key == self.key else { return }
        results = combined
    }

    private func askOnline(_ key: OnlineKey) async {
        guard key.asks, !key.query.isEmpty, let spotify = shell.library.spotify else {
            online = FoundPlaylists()
            onlineFor = key
            return
        }
        if let kept = spotify.keptPlaylists(key.query, pages: key.pages) {
            online = kept
            onlineFor = key
            return
        }
        if onlineFor?.query != key.query {
            try? await Task.sleep(for: SpotifyAccountModel.searchPause)
            guard !Task.isCancelled else { return }
        }
        let found = await spotify.searchPlaylists(key.query, pages: key.pages)
        guard !Task.isCancelled else { return }
        online = found
        onlineFor = key
    }

    private var browse: some View {
        let page = shell.library.genrePage
        let history = shell.library.searchHistory
        return PageScroll(keep: "browse") {
            if !history.queries.isEmpty {
                VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                    ShelfHead(title: L("Recent Searches"), more: ShelfMore(title: L("Clear All")) { shell.library.clearSearchHistory() })
                    FlowChips(spacing: T.recentChipGap, lineSpacing: T.recentChipGap) {
                        ForEach(history.queries.prefix(T.recentQueriesShown), id: \.self) { query in
                            FilterChip(remove: { shell.library.forgetSearch(query) }, removeLabel: L("Remove from Recent Searches"), removeOnHover: true, action: {
                                shell.library.rememberSearch(query)
                                shell.go(.search(query))
                            }) { Text(query) }
                            .hoverMenu { [MenuEntry(title: L("Remove from Recent Searches")) { shell.library.forgetSearch(query) }] }
                        }
                    }
                    .padding(.horizontal, gutter)
                }
            }
            if !history.opened.isEmpty {
                VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                    ShelfHead(title: L("Recently Opened"), more: history.queries.isEmpty ? ShelfMore(title: L("Clear All")) { shell.library.clearSearchHistory() } : nil)
                    VStack(spacing: 0) {
                        ForEach(history.opened.prefix(T.recentOpenedShown)) { item in
                            RecentItemRow(item: item, shell: shell) { reopen(item) }
                        }
                    }
                    .padding(.horizontal, gutter)
                }
            }
            if page.all.isEmpty {
                LibraryEmptyState(library: shell.library, symbol: "guitars", title: L("No genres"))
            } else {
                if !page.top.isEmpty {
                    Shelf(title: L("Your Genres"), tiles: true) {
                        ForEach(page.top, id: \.name) { genre in GenreFanTile(genre: genre, shell: shell) { shell.go(.songs(genre: genre.name)) } }
                    }
                }
                if !page.browse.isEmpty {
                    Shelf(title: L("Browse by Genre"), tiles: true) {
                        ForEach(page.browse, id: \.name) { genre in GenreFanTile(genre: genre, shell: shell) { shell.go(.songs(genre: genre.name)) } }
                    }
                }
            }
        }
    }

    private func opened(_ item: RecentItem) { shell.library.rememberOpened(item, query: query) }

    private func reopen(_ item: RecentItem) {
        shell.library.rememberOpened(item, query: "")
        switch item {
        case .artist(let a): shell.go(.artist(a.id))
        case .album(let a): shell.go(.album(a.id))
        case .song(let s): shell.playAlone(s)
        case .playlist(let p): shell.go(.playlist(p.id))
        case .genre(let g): shell.go(.songs(genre: g.name))
        }
    }

    private func show(_ what: String) -> Bool { allResults || scope == what }

    private var noResultsTitle: String {
        if favoritesOnly {
            if scope == L("Artists") { return L("No favorite artists") }
            if scope == L("Albums") { return L("No favorite albums") }
            if scope == L("Songs") { return L("No favorite songs") }
            if scope == L("Playlists") { return L("No playlists") }
            return L("No favorite results")
        }
        if scope == L("Artists") { return L("No artists") }
        if scope == L("Albums") { return L("No albums") }
        if scope == L("Songs") { return L("No songs") }
        if scope == L("Playlists") { return L("No playlists") }
        return L("No results")
    }

    /// `settled` is false while a newer search is running, so "No results" never shows for a query not yet asked.
    private func resultsView(_ results: SearchResults, settled: Bool) -> some View {
        let top = allResults ? results.top : nil
        let topSongs: [SongRow] = switch top {
        case .artist(let artist)?: shell.library.topSongs(for: artist)
        default: results.topSongs
        }
        let showTop = top != nil
        var inCard = Set(topSongs.prefix(T.topResultSongs).map(\.id))
        if case .song(let song)? = top { inCard.insert(song.id) }
        let songs = results.songsListed(inCard: showTop ? inCard : [], allResults: allResults)
        let showSongs = show(L("Songs")) && !songs.isEmpty
        let showArtists = show(L("Artists")) && !results.artists.isEmpty
        let upcoming = favoritesOnly ? [] : shell.library.upcomingMatching(query)
        let showAlbums = show(L("Albums")) && !(results.albums.isEmpty && upcoming.isEmpty)
        let showPlaylists = show(L("Playlists")) && !results.playlists.isEmpty
        let onlinePending = !favoritesOnly && onlineKey.asks && !query.isEmpty && onlineFor?.query != query
        let online = favoritesOnly || onlinePending ? [] : online.playlists
        let showOnline = show(L("Playlists")) && (onlinePending || !online.isEmpty)
        let nothing = !showTop && !showSongs && !showArtists && !showAlbums && !showPlaylists && !showOnline
        let has = [L("Artists"): !results.artists.isEmpty, L("Albums"): !(results.albums.isEmpty && upcoming.isEmpty),
                   L("Songs"): !results.songs.isEmpty, L("Playlists"): !results.playlists.isEmpty || !online.isEmpty]
        let listed = scopes.filter { $0 == L("All Results") || $0 == scope || has[$0] == true }
        return PageScroll(keep: "results-\(scope)", row: {
            if listed.count > 1 {
                ChoiceChipRow(choices: listed.map { ChoiceChipRow<String>.Choice(value: $0, label: $0) }, chosen: scope, label: L("Filters")) { scope = $0 }
                    .padding(.horizontal, gutter)
            }
        }) {
            if allResults {
                if showTop, let top {
                    topResult(top, songs: topSongs)
                }
                if showSongs {
                    VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                        if showTop { ShelfHead(title: L("Songs"), action: { scope = L("Songs") }) }
                        SongColumnsView(songs: songs, shell: shell, playsAlone: true, played: { opened(.song($0)) })
                    }
                }
                if showArtists {
                    Shelf(title: L("Artists"), action: { scope = L("Artists") }) {
                        ForEach(results.artists) { artist in artistCard(artist, width: T.cardW) }
                    }
                }
                if showAlbums {
                    Shelf(title: L("Albums"), action: { scope = L("Albums") }) {
                        let shared = results.albums.sharedNames
                        ForEach(results.albums) { album in albumCard(album, width: T.cardW, shared: shared) }
                        ForEach(upcoming) { album in UpcomingCard(album: album, tag: true, shell: shell) { shell.go(.upcoming(album.id)) } }
                    }
                }
                if showPlaylists {
                    Shelf(title: L("Playlists"), action: { scope = L("Playlists") }) {
                        ForEach(results.playlists) { playlist in playlistCard(playlist, width: T.cardW) }
                    }
                }
                if showOnline {
                    Shelf(title: L("Playlists on Spotify"), action: { scope = L("Playlists") }, note: L("Only the songs in the library play")) {
                        if onlinePending {
                            ForEach(0..<T.lateShelfPlaceholders, id: \.self) { _ in CardPlaceholder(width: T.cardW) }
                        } else {
                            ForEach(online) { found in onlineCard(found, width: T.cardW) }
                        }
                    }
                }
            } else {
                if showSongs {
                    SongColumnsView(songs: songs, shell: shell, playsAlone: true, played: { opened(.song($0)) }, nearEnd: { reachedEnd(.songs, in: results) })
                }
                if showArtists {
                    let artists = results.artists
                    LazyCardGrid(count: artists.count) { index, width in
                        artistCard(artists[index], width: width)
                            .onAppear { if index == artists.count - 1 { reachedEnd(.artists, in: results) } }
                    }
                }
                if showAlbums {
                    let (albums, shared) = (results.albums, results.albums.sharedNames)
                    LazyCardGrid(count: albums.count + upcoming.count) { index, width in
                        if index < albums.count {
                            albumCard(albums[index], width: width, shared: shared)
                                .onAppear { if index == albums.count - 1 { reachedEnd(.albums, in: results) } }
                        } else {
                            UpcomingCard(album: upcoming[index - albums.count], tag: true, width: width, shell: shell) { shell.go(.upcoming(upcoming[index - albums.count].id)) }
                        }
                    }
                }
                if showPlaylists {
                    let playlists = results.playlists
                    VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                        if showOnline { ShelfHead(title: L("Playlists")) }
                        LazyCardGrid(count: playlists.count) { index, width in
                            playlistCard(playlists[index], width: width)
                                .onAppear { if index == playlists.count - 1 { reachedEnd(.playlists, in: results) } }
                        }
                    }
                }
                if showOnline {
                    VStack(alignment: .leading, spacing: T.shelfHeadGap) {
                        ShelfHead(title: L("Playlists on Spotify"), note: L("Only the songs in the library play"))
                        if onlinePending {
                            LazyCardGrid(count: T.lateShelfPlaceholders) { _, width in CardPlaceholder(width: width) }
                        } else {
                            LazyCardGrid(count: online.count) { index, width in
                                onlineCard(online[index], width: width)
                                    .onAppear { if index == online.count - 1 { reachedOnlineEnd() } }
                            }
                        }
                    }
                }
            }
            if nothing && settled {
                EmptyStateView(symbol: "magnifyingglass", title: noResultsTitle,
                               hint: allResults && !favoritesOnly ? L("Nothing matches “{query}”. Check the spelling, or try an artist or album name.", ["query": query]) : L("Nothing here for “{query}”. Try a wider filter.", ["query": query]),
                               actionTitle: !allResults || favoritesOnly ? L("Show All Results") : nil,
                               action: !allResults || favoritesOnly ? { scope = L("All Results"); favoritesOnly = false } : nil)
            }
        }
        .id(scope)
    }

    private func artistCard(_ artist: ArtistRow, width: CGFloat) -> some View {
        ArtistCard(artist: artist, width: width, shell: shell) { opened(.artist(artist)); shell.go(.artist(artist.id)) }
    }

    private func albumCard(_ album: AlbumRow, width: CGFloat, shared: Set<String>) -> some View {
        AlbumCard(album: album, width: width, shell: shell, showEdition: shared.contains(album.name.lowercased())) { opened(.album(album)); shell.go(.album(album.id)) }
    }

    private func playlistCard(_ playlist: PlaylistRow, width: CGFloat) -> some View {
        PlaylistCard(playlist: playlist, width: width, shell: shell) { opened(.playlist(playlist)); shell.go(.playlist(playlist.id)) }
    }

    private func onlineCard(_ found: FoundPlaylistInfo, width: CGFloat) -> some View {
        PlaylistCard(playlist: found.row, width: width, subtitle: found.owner.isEmpty ? "" : L("By {name}", ["name": found.owner]),
                     menu: { PublicPlaylistMenu.entries(id: found.id, name: found.name, shell: shell) }) { shell.go(.publicPlaylist(found.id)) }
    }

    private func topResult(_ top: RecentItem, songs: [SongRow]) -> some View {
        let shown = Array(songs.prefix(T.topResultSongs))
        let playable: [SongRow] = if case .song(let song) = top { [song] } else { songs }
        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: T.topResultSpace) {
                Button { openTop(top) } label: { topLabel(top) { topArt(top) } }
                    .buttonStyle(.plain)
                    .linkedLabel(LinkPiece.spoken(top.name, top.kind != .artist ? top.line : [])) {
                        topLabel(top) { Color.clear.frame(width: T.topResultArt, height: T.topResultArt) }
                    }
                    .hoverMenu { topMenu(top, toolbar: false) }
                Spacer(minLength: 0)
                GlassGroup {
                    TextPillButton(symbol: "play.fill", title: L("Play"), disabled: playable.isEmpty) { playTop(top, songs: playable) }
                }
                GlassGroup {
                    MenuIconButton(symbol: "ellipsis", label: L("More")) { topMenu(top, toolbar: true) }
                }
            }
            .padding(.leading, T.topResultInset)
            .padding(.trailing, T.topResultInsetEnd)
            .padding(.bottom, shown.isEmpty ? 0 : T.topResultSpace)
            if !shown.isEmpty {
                SongColumnsView(songs: shown, shell: shell, gutter: T.topResultSpace, playsAlone: true, played: { opened(.song($0)) })
            }
        }
        .padding(.top, T.topResultInset)
        .padding(.bottom, T.topResultSpace)
        .background(T.panel2.color, in: RoundedRectangle(cornerRadius: T.rLG, style: .continuous))
        .padding(.horizontal, T.gutter)
    }

    private func topLabel(_ top: RecentItem, @ViewBuilder art: () -> some View) -> some View {
        HStack(spacing: T.topResultArtGap) {
            art()
            VStack(alignment: .leading, spacing: 0) {
                Text(top.name).font(.navia(T.topResultName, T.strongWeight)).lineLimit(1).fullTextHelp(top.name)
                if top.kind != .artist {
                    LinkedText(pieces: top.line, shell: shell).font(.navia(T.textMD)).foregroundStyle(ink.t2.color)
                }
            }
        }
        .contentShape(Rectangle())
    }

    @ViewBuilder private func topArt(_ top: RecentItem) -> some View {
        if case .artist(let artist) = top {
            ArtworkView(url: artist.photoURL, kind: .artist, size: .square(T.topResultArt))
                .clipShape(Circle())
        } else {
            let shape = RoundedRectangle(cornerRadius: T.rSM, style: .continuous)
            ArtworkView(url: top.artworkURL, size: .square(T.topResultArt))
                .clipShape(shape)
        }
    }

    private func openTop(_ top: RecentItem) {
        opened(top)
        switch top {
        case .artist(let artist): shell.go(.artist(artist.id))
        case .album(let album): shell.go(.album(album.id))
        case .song(let song): shell.playAlone(song)
        default: break
        }
    }

    private func playTop(_ top: RecentItem, songs: [SongRow]) {
        if case .song(let song) = top {
            opened(top)
            shell.playAlone(song)
        } else {
            shell.player.play(songs, at: 0, shuffle: false)
        }
    }

    /// the "…" button's artist menu is the short one, a right-click gets the artist's full menu.
    private func topMenu(_ top: RecentItem, toolbar: Bool) -> [MenuEntry] {
        switch top {
        case .artist(let artist) where !toolbar: ArtistMenu.entries(artist, shell: shell)
        case .artist(let artist):
            [MenuEntry(title: L("Go to Artist")) { shell.go(.artist(artist.id)) },
             MenuEntry(title: L("Artist Radio"), enabled: !shell.library.similarSongs(for: artist).isEmpty) { shell.startArtistRadio(artist) }]
            + [shell.notRecommendedEntry(artist: artist)].compactMap { $0 }
            + [shell.shareEntry(artist: artist),
               SongMenu.info(artist: artist.id, shell: shell)]
        case .album(let album): AlbumMenu.entries(album, shell: shell)
        case .song(let song): SongMenu.single(song, shell: shell, play: { playTop(top, songs: [song]) })
        default: []
        }
    }
}

private struct RecentItemRow: View {
    let item: RecentItem
    let shell: ShellModel
    let open: () -> Void
    @State private var hovering = false
    @Environment(\.pageInk) private var ink

    var body: some View {
        HStack(spacing: 0) {
            Button(action: open) { label { cover } }
                .buttonStyle(.plain)
                .linkedLabel(LinkPiece.spoken(item.name, item.line)) { label { Color.clear } }
            ListRowButton(symbol: "xmark", help: L("Remove from Recently Opened"), label: L("Remove from Recently Opened")) { shell.library.forgetOpened(item) }
                .opacity(hovering ? 1 : 0)
                .padding(.trailing, T.px(12))
        }
        .frame(height: T.miniRowH)
        .background(RoundedRectangle(cornerRadius: T.rMD, style: .continuous).fill(hovering ? ink.row.color : .clear))
        .onHover { hovering = $0 }
        .hoverMenu { itemMenu + [.divider, MenuEntry(title: L("Remove from Recently Opened")) { shell.library.forgetOpened(item) }] }
    }

    private func label(@ViewBuilder art: () -> some View) -> some View {
        HStack(spacing: T.px(12)) {
            art().frame(width: T.thumb, height: T.thumb)
            VStack(alignment: .leading, spacing: 0) {
                Text(item.name).font(.navia(T.textMD, T.rowTitleWeight)).foregroundStyle(T.t1.color).lineLimit(1).fullTextHelp(item.name)
                LinkedText(pieces: item.line, shell: shell).font(.navia(T.textMD)).foregroundStyle(ink.t2.color)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, T.px(5))
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
    }

    private var itemMenu: [MenuEntry] {
        switch item {
        case .artist(let a): ArtistMenu.entries(a, shell: shell)
        case .album(let a): AlbumMenu.entries(a, shell: shell)
        case .song(let s): SongMenu.single(s, shell: shell)
        case .playlist(let p): shell.library.playlist(id: p.id).map { PlaylistMenu.entries($0, shell: shell) } ?? []
        case .genre(let g): GenreMenu.entries(g.name, shell: shell)
        }
    }

    @ViewBuilder private var cover: some View {
        switch item {
        case .artist(let a):
            ArtworkView(url: a.photoURL, kind: .artist).clipShape(Circle())
        case .playlist(let p):
            PlaylistCover(playlist: p, small: true).clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
        default:
            ArtworkView(url: item.artworkURL).clipShape(RoundedRectangle(cornerRadius: T.rSM, style: .continuous))
        }
    }
}
