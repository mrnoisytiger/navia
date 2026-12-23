import Foundation
import NaviaCoreFFI
import Observation

@MainActor protocol HiddenRelease: AnyObject { func releaseHidden() }

/// every live row cache, so a hidden release reaches them all.
@MainActor enum RowCaches {
    static let live = NSHashTable<AnyObject>.weakObjects()
    static func releaseHidden() { live.allObjects.compactMap { $0 as? HiddenRelease }.forEach { $0.releaseHidden() } }
}

/// rows loaded on demand off the main thread, so memory doesn't grow with the library.
@MainActor final class RowCache<Row: Sendable>: HiddenRelease {
    private var rows: [UInt32: (row: Row, used: UInt64)] = [:]
    private var inFlight = Set<UInt32>()
    private var wanted: [UInt32] = []
    private var loading = false
    private var tick: UInt64 = 0
    private let limit = 512
    /// rows kept through a hidden release: the ones last read, about a screen's worth, so coming back draws at once.
    private let keptHidden = 96
    private let fetch: @Sendable ([UInt32]) -> [(UInt32, Row)]
    var onLoaded: (([UInt32]) -> Void)?

    init(fetch: @escaping @Sendable ([UInt32]) -> [(UInt32, Row)]) {
        self.fetch = fetch
        RowCaches.live.add(self)
    }

    func row(_ id: UInt32) -> Row? {
        guard let entry = rows[id] else { return nil }
        tick &+= 1
        rows[id]?.used = tick
        return entry.row
    }

    /// Asks for these ids. Fast scrolling only needs the newest requests, so older ones are dropped.
    func want(_ ids: some Sequence<UInt32>) {
        for id in ids where rows[id] == nil && !inFlight.contains(id) {
            inFlight.insert(id)
            wanted.append(id)
        }
        if wanted.count > 512 {
            let dropped = wanted.prefix(wanted.count - 512)
            dropped.forEach { inFlight.remove($0) }
            wanted.removeFirst(dropped.count)
        }
        pump()
    }

    private func pump() {
        guard !loading, !wanted.isEmpty else { return }
        loading = true
        let batch = wanted
        wanted = []
        let fetch = self.fetch
        Task.detached(priority: .userInitiated) { [weak self] in
            let found = fetch(batch)
            await MainActor.run {
                guard let self else { return }
                self.loading = false
                batch.forEach { self.inFlight.remove($0) }
                for (id, row) in found {
                    self.tick &+= 1
                    self.rows[id] = (row, self.tick)
                }
                self.trim()
                self.onLoaded?(found.map(\.0))
                self.pump()
            }
        }
    }

    private func trim() {
        guard rows.count > limit else { return }
        trim(to: limit * 3 / 4)
    }

    private func trim(to kept: Int) {
        guard rows.count > kept else { return }
        let keepAfter = kept > 0 ? rows.values.map(\.used).sorted()[rows.count - kept] : .max
        rows = rows.filter { $0.value.used >= keepAfter }
    }

    func releaseHidden() { trim(to: keptHidden) }

    func invalidate() {
        rows.removeAll()
    }
}

@MainActor final class RowVersions {
    @Observable final class Run { var version = 0 }
    private var runs: [Int: Run] = [:]
    private let span = 32

    func read(_ index: Int) {
        let key = index / span
        if let run = runs[key] { _ = run.version; return }
        let run = Run()
        runs[key] = run
        _ = run.version
    }

    func bump(_ indices: some Sequence<Int>) {
        for key in Set(indices.map { $0 / span }) { runs[key]?.version &+= 1 }
    }
}

@Observable final class CoreSongsModel: SongsViewModel {
    @ObservationIgnored private let core: NaviaCore?
    @ObservationIgnored private let collection: LocalCollection
    @ObservationIgnored private let cache: RowCache<SongRow>
    @ObservationIgnored private var order: [UInt32] = []
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var firstListReported = false

    private(set) var count = 0
    private(set) var totalCount = 0
    private(set) var revision = 0
    private(set) var isLoading = true
    private var rowsLoaded = 0
    var editRevision: Int { collection.revision &+ rowsLoaded }

    var query = "" { didSet { if query != oldValue { rebuild() } } }
    var sort: SongSort = .added { didSet { if sort != oldValue { if descending != sort.startsDescending { descending = sort.startsDescending } else { rebuild() } } } }
    var descending = SongSort.added.startsDescending { didSet { if descending != oldValue { rebuild() } } }
    var ownSort: SongSort { .added }
    func canSort(_ sort: SongSort) -> Bool { sort != .genre }
    var filter: SongFilter = .all { didSet { if filter != oldValue { rebuild() } } }
    @ObservationIgnored var filterSettings: [SongFilterSetting] = [] { didSet { rebuild() } }

    /// The current list's row ids, for handing a window of them to the player.
    var rowids: [UInt32] { order }

    init(core: NaviaCore?, collection: LocalCollection, genre: String? = nil) {
        self.core = core
        self.collection = collection
        if let genre { filterSettings = [SongFilterSetting(id: .genre, value: .list(values: [genre]))] }
        cache = RowCache { ids in
            guard let core else { return [] }
            return core.songsByRowid(rowids: ids).map { ($0.rowid ?? 0, SongRow(core: $0)) }
        }
        cache.onLoaded = { [weak self] _ in self?.rowsLoaded &+= 1 }
        collection.listen { [weak self] in
            guard let self, self.filter == .favorites || self.filterSettings.contains(where: { $0.id == .favorite || $0.id == .downloaded }) else { return }
            self.rebuild()
        }
        rebuild()
    }

    func reload() {
        cache.invalidate()
        rebuild()
    }

    private func rebuild() {
        generation &+= 1
        let generation = generation
        var settings = filterSettings
        if filter == .favorites, !settings.contains(where: { $0.id == .favorite }) { settings.append(SongFilterSetting(id: .favorite, value: .on)) }
        if filter == .downloaded, !settings.contains(where: { $0.id == .downloaded }) { settings.append(SongFilterSetting(id: .downloaded, value: .on)) }
        let (core, sort, query, narrowed) = (core, sort, query, !query.isEmpty || !settings.isEmpty)
        let reversed = descending != songOrderDescending(order: Self.orderBy(sort))
        Task.detached(priority: .userInitiated) { [weak self] in
            guard let core else { return }
            var order = core.songOrderWithFilters(order: Self.orderBy(sort), query: query, filters: settings)
            if reversed { order.reverse() }
            await MainActor.run {
                guard let self, generation == self.generation else { return }
                self.order = order
                self.count = order.count
                self.isLoading = false
                if !narrowed { self.totalCount = order.count }
                self.revision &+= 1
                if !order.isEmpty, !self.firstListReported {
                    self.firstListReported = true
                    AppTimeline.mark("firstList", rows: order.count)
                }
            }
        }
    }

    /// The list's sort in the core's terms, for Save as Smart Playlist.
    var orderBy: SongOrderBy { Self.orderBy(sort) }

    nonisolated private static func orderBy(_ sort: SongSort) -> SongOrderBy {
        switch sort {
        case .order, .liked, .plays, .playCount: .mostPlayed
        case .added, .dateAdded: .added
        case .title: .title
        case .artist: .artist
        case .album: .album
        case .year: .year
        case .time: .duration
        case .genre: .title
        }
    }

    func song(at index: Int) -> SongRow? {
        guard order.indices.contains(index) else { return nil }
        if let row = cache.row(order[index]) { return collection.apply(row) }
        cache.want(order[max(0, index - 16)..<min(order.count, index + 48)])
        return nil
    }

    func toggleFavorite(at index: Int) { if let song = song(at: index) { toggle(song.id) } }
    @ObservationIgnored var toggle: (String) -> Void = { _ in }

    @ObservationIgnored var downloader: (([SongRow], Bool) -> Void)?
    func setDownloaded(at index: Int, _ downloaded: Bool) {
        if let song = song(at: index) { downloader?([song], downloaded) }
    }
    var allDownloaded: Bool { false }
    func setAllDownloaded(_ downloaded: Bool) {}

    /// for lists small enough to hold; the Songs page never calls this.
    func allSongs() -> [SongRow] {
        guard let core else { return [] }
        return core.songsByRowid(rowids: order).map { collection.apply(SongRow(core: $0)) }
    }

    func entireList() -> [SongRow] { allSongs() }
}

@Observable final class CoreAlbumsModel: AlbumsViewModel {
    @ObservationIgnored private let core: NaviaCore?
    @ObservationIgnored private let library: CoreLibraryModel
    @ObservationIgnored private let scope: AlbumScope
    @ObservationIgnored private let cache: RowCache<AlbumRow>
    @ObservationIgnored private var order: [UInt32] = []
    @ObservationIgnored private var position: [UInt32: Int] = [:]
    @ObservationIgnored private let versions = RowVersions()
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private weak var listSongs: LocalSongsModel?
    /// the artist's albums by release type, asked once for the page.
    @ObservationIgnored private var discography: DiscographyRow?
    @ObservationIgnored private var artistRows: [AlbumRow]?
    @ObservationIgnored private var guestIDs = Set<String>()
    @ObservationIgnored private var appearances: Set<UInt32> = []

    private(set) var count = 0
    private(set) var totalSongs = 0
    private(set) var revision = 0
    private(set) var isLoading = true
    private(set) var parts: [DiscographySection] = []

    var query = "" { didSet { if query != oldValue { rebuild() } } }
    var part: DiscographySection? { didSet { if part != oldValue { rebuild() } } }
    var sort: AlbumSort { didSet { if sort != oldValue { if descending != sort.startsDescending { descending = sort.startsDescending } else { rebuild() } } } }
    var descending = AlbumSort.plays.startsDescending { didSet { if descending != oldValue { rebuild() } } }
    var filterSettings: [SongFilterSetting] = [] { didSet { rebuild() } }

    init(core: NaviaCore?, library: CoreLibraryModel, scope: AlbumScope) {
        self.core = core
        self.library = library
        self.scope = scope
        sort = .plays
        cache = RowCache { ids in
            guard let core else { return [] }
            return core.albumsByRowid(rowids: ids).map { ($0.rowid ?? 0, AlbumRow(core: $0)) }
        }
        cache.onLoaded = { [weak self] ids in
            guard let self else { return }
            self.versions.bump(ids.compactMap { self.position[$0] })
        }
        library.collection.listen { [weak self] in
            guard let self, self.filterSettings.contains(where: { $0.id == .favorite || $0.id == .downloaded }) else { return }
            self.rebuild()
        }
        isLoading = core != nil
        rebuild()
    }

    func reload() {
        cache.invalidate()
        discography = nil
        rebuild()
    }

    func reset() {
        // only what differs: a set alone tells observers, and this runs while the page is built.
        if part != nil { part = nil }
        if !query.isEmpty { query = "" }
        if !filterSettings.isEmpty { filterSettings = [] }
        if sort != .plays { sort = .plays }
        if descending != sort.startsDescending { descending = sort.startsDescending }
    }

    private func rebuild() {
        generation &+= 1
        let generation = generation
        let external = library.discoverExternal
        let (core, sort, query, filters, scope, part, known) = (core, sort, query, filterSettings, scope, part, discography)
        let reversed = descending != sort.startsDescending
        Task.detached(priority: .userInitiated) { [weak self] in
            guard let core else { return }
            var rowids: [UInt32]
            var totalSongs: Int
            var discography = known
            var merged: [AlbumRow]?
            if case .artist(let id, let section) = scope {
                if discography == nil { discography = try? await core.artistDiscography(artistId: id, external: external) }
                let shown = section ?? part
                let sections = (discography?.sections ?? []).filter { shown == nil || DiscographySection($0.section) == shown }
                let wanted = Set(sections.flatMap(\.rowids))
                rowids = core.albumOrder(order: Self.orderBy(sort), query: query, filters: filters, artistId: nil).rowids.filter { wanted.contains($0) }
                // the release day orders an artist's albums within a year too.
                if sort == .year {
                    let listed = Set(rowids)
                    rowids = (discography?.newest ?? []).filter { listed.contains($0) }
                }
                if reversed { rowids.reverse() }
                totalSongs = core.albumsByRowid(rowids: rowids).reduce(0) { $0 + Int($1.songCount ?? 0) }
                if external, filters.isEmpty {
                    let albums = sections.flatMap(\.albums)
                    let extra = albums.filter { $0.rowid == nil && (query.isEmpty || $0.name.localizedStandardContains(query)) }
                    if !extra.isEmpty {
                        let local = Dictionary(albums.compactMap { album in album.rowid.map { ($0, album) } }, uniquingKeysWith: { first, _ in first })
                        var rows = (rowids.compactMap { local[$0] } + extra).map { AlbumRow(core: $0) }
                        if sort == .year || sort == .name {
                            rows.sort { a, b in
                                let (first, second) = reversed ? (b, a) : (a, b)
                                if sort == .name { return first.name.localizedStandardCompare(second.name) == .orderedAscending }
                                if first.year != second.year { return (first.year ?? 0) > (second.year ?? 0) }
                                return (first.releaseDay ?? 0) > (second.releaseDay ?? 0)
                            }
                        }
                        merged = rows
                        totalSongs = rows.reduce(0) { $0 + $1.songCount }
                    }
                }
            } else {
                let list = core.albumOrder(order: Self.orderBy(sort), query: query, filters: filters, artistId: nil)
                rowids = reversed ? list.rowids.reversed() : list.rowids
                totalSongs = Int(list.totalSongs)
            }
            let position = Dictionary(rowids.enumerated().map { ($1, $0) }, uniquingKeysWith: { a, _ in a })
            let found = discography
            let artistRows = merged
            await MainActor.run {
                guard let self, generation == self.generation else { return }
                self.discography = found
                self.artistRows = artistRows
                let sections = found?.sections ?? []
                self.guestIDs = Set(sections.filter { $0.section == .appearsOn }.flatMap(\.albums).map(\.id))
                self.appearances = Set(sections.filter { $0.section == .appearsOn }.flatMap(\.rowids))
                let parts = sections.map { DiscographySection($0.section) }
                if self.parts != parts { self.parts = parts }
                self.order = rowids
                self.position = position
                self.count = artistRows?.count ?? rowids.count
                self.isLoading = false
                self.totalSongs = totalSongs
                self.revision &+= 1
                self.loadSongs()
            }
        }
    }

    func listedAlbumsSongs() -> any SongsViewModel {
        if let listSongs { return listSongs }
        let model = library.localSongs()
        listSongs = model
        loadSongs()
        return model
    }

    private func loadSongs() {
        guard let model = listSongs, let core else { return }
        let (rowids, generation) = (order, generation)
        Task.detached(priority: .userInitiated) { [weak self] in
            let albums = Dictionary(core.albumsByRowid(rowids: rowids).map { ($0.rowid ?? 0, $0.id) }, uniquingKeysWith: { a, _ in a })
            let rows = rowids.compactMap { albums[$0] }.flatMap { core.albumSongs(albumId: $0).map { SongRow(core: $0) } }
            await MainActor.run {
                guard let self, generation == self.generation else { return }
                model.setRows(rows)
            }
        }
    }

    nonisolated private static func orderBy(_ sort: AlbumSort) -> AlbumOrderBy {
        switch sort {
        case .plays: .mostPlayed
        case .recent: .recentlyAdded
        case .name: .name
        case .year: .year
        }
    }

    func isAppearance(at index: Int) -> Bool {
        _ = revision
        if let artistRows { return artistRows.indices.contains(index) && guestIDs.contains(artistRows[index].id) }
        return order.indices.contains(index) && appearances.contains(order[index])
    }

    func album(at index: Int) -> AlbumRow? {
        _ = revision
        if let artistRows { return artistRows.indices.contains(index) ? library.inList(artistRows[index]) : nil }
        versions.read(index)
        guard order.indices.contains(index) else { return nil }
        if let row = cache.row(order[index]) { return library.inList(row) }
        cache.want(order[max(0, index - 12)..<min(order.count, index + 36)])
        return nil
    }
}

/// Every artist, most played first, narrowed by the page search and the Artists filters. The search uses the
/// core's index, which folds case, accents and punctuation and matches each word as a prefix.
@Observable final class CoreArtistsModel: ArtistsViewModel {
    private var rows: [ArtistRow] = []
    private var countsByID: [String: ArtistCountsRow] = [:]
    private(set) var isLoading = true
    @ObservationIgnored private let core: NaviaCore?
    @ObservationIgnored private let library: CoreLibraryModel
    @ObservationIgnored private var generation = 0
    var count: Int { rows.count }
    var query = "" { didSet { if query != oldValue { rebuild() } } }
    var filterSettings: [SongFilterSetting] = [] { didSet { rebuild() } }

    init(core: NaviaCore?, library: CoreLibraryModel) {
        self.core = core
        self.library = library
        isLoading = core != nil
        rebuild()
    }

    private func rebuild() {
        generation &+= 1
        let (core, generation) = (core, generation)
        let query = query.trimmingCharacters(in: .whitespaces)
        let filters = filterSettings
        Task.detached(priority: .userInitiated) { [weak self] in
            guard let core else { return }
            let found = filters.isEmpty ? core.rankedArtists(query: query.isEmpty ? nil : query, limit: nil) : core.rankedArtistsWithFilters(query: query.isEmpty ? nil : query, filters: filters)
            let list = found.map { ArtistRow(core: $0.artist) }
            let needCounts = await MainActor.run { self?.countsByID.isEmpty ?? false }
            let counts = needCounts ? core.artistCounts() : nil
            await MainActor.run {
                if let counts, let self, self.countsByID.isEmpty { self.countsByID = counts }
                guard let self, generation == self.generation else { return }
                self.rows = list
                self.isLoading = false
            }
        }
    }

    func artist(at index: Int) -> ArtistRow? { rows.indices.contains(index) ? library.inList(rows[index]) : nil }
    func counts(of id: String) -> ArtistCountsRow? { countsByID[id] }
}

/// the Playlists page list, for the core and for sample data.
@Observable final class CorePlaylistsModel: PlaylistsViewModel {
    private var all: [PlaylistRow] = []
    private var visible: [PlaylistRow] = []
    private(set) var count = 0
    var query = "" { didSet { if query != oldValue { rebuild() } } }
    var sort: PlaylistSort = .library { didSet { if sort != oldValue { if descending != sort.startsDescending { descending = sort.startsDescending } else { rebuild() } } } }
    var descending = false { didSet { if descending != oldValue { rebuild() } } }
    var kind: PlaylistKind = .all { didSet { if kind != oldValue { rebuild() } } }
    var scope: PlaylistScope = .all { didSet { if scope != oldValue { rebuild() } } }
    var downloadedIDs: Set<String> = [] { didSet { if downloadedIDs != oldValue && scope == .downloaded { rebuild() } } }
    private(set) var hasOthers = false

    init(rows: [PlaylistRow]) { all = rows; rebuild() }

    func setRows(_ rows: [PlaylistRow]) { all = rows; rebuild() }
    var isEmpty: Bool { all.isEmpty }

    private func rebuild() {
        let needle = SearchNeedle(query)
        hasOthers = all.contains { $0.section != .mine }
        var found = all.filter { scope.includes($0, downloaded: downloadedIDs) && (kind == .all || $0.isSmart == (kind == .smart)) && needle.matches($0.name) }
        switch sort {
        case .library: break
        case .name: found = foldedOrder(found, by: \.name)
        case .songs: found.sort { $0.songCount > $1.songCount }
        }
        if sort.hasDirection, descending != sort.startsDescending { found.reverse() }
        visible = found
        count = found.count
    }

    func playlist(at index: Int) -> PlaylistRow? { visible.indices.contains(index) ? visible[index] : nil }
}

extension PlaylistScope {
    func includes(_ row: PlaylistRow, downloaded: Set<String>) -> Bool {
        switch self {
        case .all: true
        case .mine: row.section == .mine
        case .shared: row.section == .shared
        case .downloaded: downloaded.contains(row.id)
        }
    }
}
