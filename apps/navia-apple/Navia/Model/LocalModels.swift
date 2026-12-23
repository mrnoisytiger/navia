import Foundation
import Observation
import NaviaCoreFFI

/// Favorites, downloads and cover choices, shared by every list so they all agree.
@Observable final class LocalCollection {
    private(set) var revision = 0
    private(set) var favoriteSongs: Set<String> = []
    private(set) var downloadedSongs: Set<String> = []
    private(set) var favoriteAlbums: Set<String> = []
    private(set) var favoriteArtists: Set<String> = []
    /// Song ids in like order, newest first. May hold stale ids, so read `likedIDs` instead.
    @ObservationIgnored private var likedOrder: [String] = []
    @ObservationIgnored private var listeners: [() -> Void] = []

    init(favorites: [SongRow], downloaded: [SongRow], favoriteAlbums: Set<String>, favoriteArtists: Set<String>) {
        favoriteSongs = Set(favorites.map(\.id))
        likedOrder = favorites.map(\.id)
        downloadedSongs = Set(downloaded.map(\.id))
        self.favoriteAlbums = favoriteAlbums
        self.favoriteArtists = favoriteArtists
    }

    /// runs after any change, so filtered lists can rebuild. the listener must capture itself weakly.
    func listen(_ action: @escaping () -> Void) { listeners.append(action) }

    /// Replaces the favorites after a server refresh, leaving downloads and covers alone.
    func replaceFavorites(songs: Set<String>, likedOrder: [String], albums: Set<String>, artists: Set<String>) {
        favoriteSongs = songs
        self.likedOrder = likedOrder
        favoriteAlbums = albums
        favoriteArtists = artists
        changed()
    }
    /// after asking the core which files are finished.
    func replaceDownloads(_ ids: Set<String>) {
        guard ids != downloadedSongs else { return }
        downloadedSongs = ids
        changed()
    }

    private func changed() { revision &+= 1; listeners.forEach { $0() } }

    func apply(_ song: SongRow) -> SongRow {
        var out = song
        out.isFavorite = favoriteSongs.contains(song.id)
        out.isDownloaded = downloadedSongs.contains(song.id)
        return out
    }

    /// Rows repaint when a download starts or fails, not only when it finishes.
    func refreshRows() { changed() }

    func toggleFavorite(song id: String) {
        flip(&favoriteSongs, id)
        if favoriteSongs.contains(id) { likedOrder.removeAll { $0 == id }; likedOrder.insert(id, at: 0) }
        changed()
    }

    /// Favorited song ids, newest first. Favorites missing from the order go last.
    var likedIDs: [String] {
        var seen = Set<String>()
        var ids = likedOrder.filter { favoriteSongs.contains($0) && seen.insert($0).inserted }
        ids += favoriteSongs.subtracting(seen).sorted()
        return ids
    }

    func toggleFavorite(album id: String) { flip(&favoriteAlbums, id); changed() }
    func toggleFavorite(artist id: String) { flip(&favoriteArtists, id); changed() }
    func setDownloaded(_ ids: [String], _ on: Bool) {
        for id in ids { if on { downloadedSongs.insert(id) } else { downloadedSongs.remove(id) } }
        changed()
    }

    private func flip(_ set: inout Set<String>, _ id: String) { if set.remove(id) == nil { set.insert(id) } }
}

/// A song list held in memory, for album and playlist pages and for sample mode.
@Observable final class LocalSongsModel: SongsViewModel {
    private var all: [SongRow]
    @ObservationIgnored private var haystacks: [String]
    @ObservationIgnored private var visible: [Int] = []
    @ObservationIgnored private let collection: LocalCollection
    @ObservationIgnored private let defaultSort: SongSort
    @ObservationIgnored private let sortable: Bool
    /// Set on the real core, where a download is a real file. Sample mode only flips the flag.
    @ObservationIgnored var downloader: (([SongRow], Bool) -> Void)?
    /// Set on the real core, where a favorite also goes to the server. Sample mode only toggles the flag.
    @ObservationIgnored var toggle: ((String) -> Void)?
    /// set on the real core, which sorts a column the way the Songs page does: the places of the ids in order.
    @ObservationIgnored var sorter: (([String], SongColumnBy, Bool) -> [Int])? { didSet { sorted = nil; rebuild() } }
    @ObservationIgnored private var sorted: (sort: SongSort, descending: Bool, order: [Int])?
    @ObservationIgnored private var likedFetch: (@Sendable ([String]) -> [SongRow])?
    @ObservationIgnored private var likedShown: [String]?
    @ObservationIgnored private var likedGeneration = 0

    private(set) var count = 0
    private(set) var revision = 0
    private(set) var isLoading = false
    var editRevision: Int { collection.revision }
    var totalCount: Int { all.count }

    var query = "" { didSet { if query != oldValue { rebuild() } } }
    var sort: SongSort { didSet { if sort != oldValue { if descending != sort.startsDescending { descending = sort.startsDescending } else { rebuild() } } } }
    var descending = false { didSet { if descending != oldValue { rebuild() } } }
    var ownSort: SongSort { defaultSort }
    func canSort(_ sort: SongSort) -> Bool { sortable }
    var filter: SongFilter = .all { didSet { if filter != oldValue { rebuild() } } }

    init(rows: [SongRow], collection: LocalCollection, defaultSort: SongSort = .plays, sortable: Bool = true) {
        all = rows
        self.collection = collection
        self.defaultSort = defaultSort
        self.sortable = sortable
        sort = defaultSort
        descending = defaultSort.startsDescending
        haystacks = normalizeTexts(texts: rows.map { "\($0.title) \($0.artist) \($0.album)" })
        followVisibility()
        collection.listen { [weak self] in
            guard let self, self.filter != .all else { return }
            self.rebuild() // Only filtered lists change shape when a favorite or download changes.
        }
    }

    /// Keeps this list equal to the favorites, newest first, fetching only rows it doesn't have.
    func followFavorites(fetch: @escaping @Sendable ([String]) -> [SongRow]) {
        likedFetch = fetch
        isLoading = true
        collection.listen { [weak self] in self?.syncFavorites() }
        syncFavorites()
    }

    private func syncFavorites() {
        let want = collection.likedIDs
        guard want != likedShown, let fetch = likedFetch else { return }
        likedShown = want
        likedGeneration &+= 1
        let generation = likedGeneration
        let known = Dictionary(all.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let missing = want.filter { known[$0] == nil }
        guard !missing.isEmpty else {
            setRows(want.compactMap { known[$0] })
            isLoading = false
            return
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let found = fetch(missing)
            await MainActor.run {
                guard let self, generation == self.likedGeneration else { return }
                let fetched = Dictionary(found.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
                self.setRows(want.compactMap { known[$0] ?? fetched[$0] })
                self.isLoading = false
            }
        }
    }

    private func followVisibility() {
        _ = withObservationTracking { ExternalMedia.shared.shown } onChange: { [weak self] in
            Task { @MainActor in self?.followVisibility() }
        }
        rebuild()
    }

    /// A drag destination must be an unfiltered list position.
    var showsListOrder: Bool { count == all.count && sort == .order && filter == .all && query.trimmingCharacters(in: .whitespaces).isEmpty }

    /// Moves songs, by index in the list's own order, to before `before`. Only in list order, unfiltered.
    func move(_ rows: [Int], before: Int) {
        guard showsListOrder else { return }
        let order = movedOrder(len: UInt64(all.count), positions: rows.map { UInt64($0) }, before: UInt64(before)).map { Int($0) }
        guard !order.isEmpty else { return }
        setRows(order.map { all[$0] })
    }

    func insert(_ songs: [SongRow], at place: Int) {
        guard showsListOrder else { return }
        var rows = all
        rows.insert(contentsOf: songs, at: min(max(0, place), rows.count))
        setRows(rows)
    }

    func startLoading() { isLoading = true }
    func finishLoading() { isLoading = false }

    /// once they've loaded in the background.
    func setRows(_ rows: [SongRow]) {
        all = rows
        placeholders = Set(rows.lazy.map(\.id).filter(Self.isPlaceholder))
        haystacks = normalizeTexts(texts: rows.map { "\($0.title) \($0.artist) \($0.album)" })
        sorted = nil
        rebuild()
    }

    /// every row in the current sort, worked out again only when the sort or the rows change.
    private func order() -> [Int] {
        if let sorted, sorted.sort == sort, sorted.descending == descending { return sorted.order }
        var indices = Array(all.indices)
        if let column = sort.tableColumn {
            if let sorter, !all.contains(where: { externalProvider(id: $0.id) != nil }) {
                indices = sorter(all.map(\.id), column, !descending)
            } else {
                indices = Self.sampleSort(all, column, ascending: !descending)
            }
        } else if sort.hasDirection, descending != sort.startsDescending {
            // the list's own order: Recently Liked and Date Added read it newest first.
            indices.reverse()
        }
        sorted = (sort, descending, indices)
        return indices
    }

    /// rows without the library behind them: sample data and announced albums.
    private static func sampleSort(_ rows: [SongRow], _ column: SongColumnBy, ascending: Bool) -> [Int] {
        func text(_ row: SongRow) -> String? {
            switch column {
            case .title: row.title
            case .artist: row.artist
            case .album: row.album
            case .genre: row.genre
            default: nil
            }
        }
        // text columns rank by the core's name order, so numbers sort by value here too.
        var rank = [Int](repeating: 0, count: rows.count)
        if [.title, .artist, .album, .genre].contains(column) {
            for (place, index) in naturalOrder(texts: rows.map { text($0) ?? "" }).enumerated() { rank[Int(index)] = place }
        }
        func key(_ row: SongRow, _ at: Int) -> (Int, Double, String) {
            switch column {
            case .title, .artist, .album, .genre: (rank[at], 0, "")
            case .year: (0, Double(row.year ?? 0), "")
            case .duration: (0, Double(row.duration), "")
            case .added: (0, 0, row.added ?? "")
            case .plays: (0, Double(row.plays), "")
            }
        }
        let keys = rows.indices.map { key(rows[$0], $0) }
        return rows.indices.sorted { a, b in
            let (x, y) = (keys[a], keys[b])
            if x == y { return a < b }
            return ascending ? x < y : x > y
        }
    }

    private func rebuild() {
        let needle = SearchNeedle(query)
        var indices = order().filter { needle.matches(folded: haystacks[$0]) }
        if !ExternalMedia.shared.shown { indices.removeAll { externalProvider(id: all[$0].id) != nil } }
        if filter == .favorites {
            indices = indices.filter { collection.favoriteSongs.contains(all[$0].id) }
        } else if filter == .downloaded {
            indices = indices.filter { collection.downloadedSongs.contains(all[$0].id) }
        }
        visible = indices
        count = indices.count
        revision &+= 1
    }

    func song(at index: Int) -> SongRow? {
        visible.indices.contains(index) ? collection.apply(all[visible[index]]) : nil
    }

    func toggleFavorite(at index: Int) {
        guard visible.indices.contains(index) else { return }
        let id = all[visible[index]].id
        if let toggle { toggle(id) } else { collection.toggleFavorite(song: id) }
    }

    func setDownloaded(at index: Int, _ downloaded: Bool) {
        guard visible.indices.contains(index) else { return }
        if let downloader { downloader([collection.apply(all[visible[index]])], downloaded) } else { collection.setDownloaded([all[visible[index]].id], downloaded) }
    }

    @ObservationIgnored private(set) var placeholders: Set<String> = []
    nonisolated static func isPlaceholder(_ id: String) -> Bool { id.hasPrefix(SpotifyAccountModel.missingPrefix) }

    func allSongs() -> [SongRow] { visible.filter { !placeholders.contains(all[$0].id) }.map { collection.apply(all[$0]) } }
    func entireList() -> [SongRow] { all.filter { !placeholders.contains($0.id) }.map { collection.apply($0) } }
    func serverPlace(_ place: Int) -> Int? {
        guard all.indices.contains(place), !placeholders.contains(all[place].id) else { return nil }
        return placeholders.isEmpty ? place : all[..<place].count { !placeholders.contains($0.id) }
    }
    func serverCount(before place: Int) -> Int { all.prefix(max(0, place)).count { !placeholders.contains($0.id) } }
    func row(atPlace place: Int) -> SongRow? { all.indices.contains(place) ? all[place] : nil }
    func listPlace(of index: Int) -> Int? { visible.indices.contains(index) ? visible[index] : nil }

    var allDownloaded: Bool {
        !all.isEmpty && all.allSatisfy { placeholders.contains($0.id) || collection.downloadedSongs.contains($0.id) }
    }

    func setAllDownloaded(_ downloaded: Bool) {
        let songs = entireList()
        if let downloader { downloader(songs, downloaded) } else { collection.setDownloaded(songs.map(\.id), downloaded) }
    }
}
