import AppKit
import Foundation
import NaviaCoreFFI
import Observation

/// Launch timing for diagnostics. `start` is taken as early as possible.
enum AppTimeline {
    nonisolated(unsafe) private(set) static var start = CFAbsoluteTimeGetCurrent()
    nonisolated(unsafe) private static var marks: [String: Double] = [:]

    static func noteStart() { start = CFAbsoluteTimeGetCurrent() }
    static func mark(_ name: String, rows: Int? = nil) {
        marks[name] = (CFAbsoluteTimeGetCurrent() - start) * 1000
        if let rows { marks["\(name)Rows"] = Double(rows) }
    }
    static var snapshot: [String: Double] { marks }
}

private nonisolated final class CoreBackgroundEvents: CoreListener, @unchecked Sendable {
    let handler: @Sendable (CoreEvent) -> Void
    init(_ handler: @escaping @Sendable (CoreEvent) -> Void) { self.handler = handler }
    func onEvent(event: CoreEvent) { handler(event) }
}

private nonisolated final class DownloadEvents: DownloadListener, @unchecked Sendable {
    let handler: @Sendable (DownloadEventRow) -> Void
    init(_ handler: @escaping @Sendable (DownloadEventRow) -> Void) { self.handler = handler }
    func onEvent(event: DownloadEventRow) { handler(event) }
}

/// The library on the real core. Big lists are read from the local SQLite database by range, and everything else
/// is computed once in the background and cached here.
@Observable final class CoreLibraryModel: LibraryViewModel {
    @ObservationIgnored let core: NaviaCore?
    @ObservationIgnored let shareLinks: ShareLinks?
    @ObservationIgnored let collection: LocalCollection
    @ObservationIgnored private let songsModel: CoreSongsModel
    @ObservationIgnored private var memo: [String: Any] = [:]
    @ObservationIgnored private var loading = Set<String>()
    /// keys whose load was started before the data changed (`forgetMemo`, `refreshMemo`): the value shows when it
    /// lands, and is loaded again on the next read.
    @ObservationIgnored private var outdated = Set<String>()
    @ObservationIgnored private var bumpPending = false
    @ObservationIgnored private var liveLists = NSHashTable<AnyObject>.weakObjects()
    @ObservationIgnored private var allAlbums: CoreAlbumsModel?
    @ObservationIgnored private var albumCache: [String: AlbumRow] = [:]
    @ObservationIgnored private var artistCache: [String: ArtistRow] = [:]
    @ObservationIgnored private var albumUse = RecentUse<String>(limit: CoreLibraryModel.rowsKept)
    @ObservationIgnored private var artistUse = RecentUse<String>(limit: CoreLibraryModel.rowsKept)
    private static let rowsKept = 2000
    @ObservationIgnored private var pageUse = RecentUse<String>(limit: 400)
    private static let pageKeys = ["externalAlbum:", "externalArtist:", "notes:", "info:", "top:", "albums:", "discography:", "artistSongs:", "artistSongs2:", "similar:",
                                   "similarArtists:", "moreBy:", "albumHeat:", "albumFooter:", "upcoming:", "upcomingPage:", "rules:"]
    @ObservationIgnored private var openedAt = (page: 0, album: 0, artist: 0)
    @ObservationIgnored private var indexRelease: Task<Void, Never>?
    private static let indexKeep: Duration = .seconds(300)
    @ObservationIgnored private let isTestRun = CoreMode.isTestRun
    /// Test runs skip artist biographies and top songs unless `NAVIA_TEST_EXTERNAL=1` is set. The core checks the
    /// same variable.
    @ObservationIgnored private let skipsInfoLookups = CoreMode.isTestRun && ProcessInfo.processInfo.environment["NAVIA_TEST_EXTERNAL"] != "1"

    /// Bumped when background results land, so pages reading through it rebuild.
    private(set) var dataRevision = 0
    private(set) var connected: Bool? {
        // Kept playlists and albums wait while the server is unreachable and catch up when it's back.
        didSet { if let connected, connected != oldValue { core?.setOnline(online: connected) } }
    }
    private(set) var synced: SyncedDownloads?
    /// the server lets this user favorite. its hearts, Liked Songs and the Favorites filters hide when it doesn't.
    private(set) var favoritesOn = true
    /// the server keeps what its players play, and shows this Navia's own session. sharing hides when it doesn't.
    private(set) var nowPlayingOn = true
    private var syncFailed = false
    /// refreshed on each `syncMeter` event.
    private(set) var syncProgress: SyncProgressRow?
    private var syncMeterViews = 0
    var syncMeterOnPage: Bool { syncMeterViews > 0 }
    func syncMeterVisible(_ on: Bool) { syncMeterViews = max(0, syncMeterViews + (on ? 1 : -1)) }
    private func refreshSyncProgress() {
        let running = core?.syncProgress(showAfterMs: 0) != nil
        if running != syncRunning { syncRunning = running }
        let next = core?.syncProgress(showAfterMs: UInt64(T.syncShowAfter * 1000))
        if next?.stage != syncProgress?.stage || next?.done != syncProgress?.done || next?.total != syncProgress?.total || (next == nil) != (syncProgress == nil) {
            syncProgress = next
        }
    }

    private(set) var deezerOn = false

    func setDeezerOn(_ on: Bool) {
        if on != deezerOn { deezerOn = on }
    }

    var isOffline: Bool { core != nil && (connected == false || offlineSwitch) }
    private(set) var offlineSwitch = false

    var state: LibraryState {
        _ = songsModel.totalCount
        guard core != nil else { return .noServer }
        if songsModel.totalCount > 0 { return .ready }
        if syncFailed { return .syncFailed }
        if syncFinishedObserved { return .ready }
        switch connected {
        case .some(false): return .unreachable
        case .some(true): return .syncing
        case nil: return .opening
        }
    }
    /// A sync has finished at least once, whether or not it found anything.
    private var syncFinishedObserved = false

    @ObservationIgnored private let login: CoreLogin?
    @ObservationIgnored private var qualitySettings: QualitySettings?
    /// Starts watching the metered signal the first time it's read.
    var quality: QualitySettings? {
        if let qualitySettings { return qualitySettings }
        guard let core else { return nil }
        let made = QualitySettings(core: core)
        qualitySettings = made
        return made
    }
    @ObservationIgnored private var playThresholdSettings: PlayThresholdSettings?
    var playThreshold: PlayThresholdSettings? {
        if let playThresholdSettings { return playThresholdSettings }
        guard let core else { return nil }
        let made = PlayThresholdSettings(core: core)
        playThresholdSettings = made
        return made
    }
    @ObservationIgnored private var storageSettings: StorageSettings?
    var storage: StorageSettings? {
        if let storageSettings { return storageSettings }
        guard let core else { return nil }
        let made = StorageSettings(core: core)
        made.onCleared = { [weak self] in
            // Images on screen stay. Anything asked for again comes from the server.
            CoreArt.shared.forgetFiles()
            AppleArt.shared.forgetAll()
            self?.cachedSongs = []
        }
        made.onSongsChanged = { [weak self] in self?.refreshCachedSongs() }
        storageSettings = made
        return made
    }
    /// Songs in the song cache as of the last check, so rows that play offline aren't dimmed.
    private(set) var cachedSongs: Set<String> = []
    private(set) var sources: PlaylistSources?
    private(set) var spotify: SpotifyAccountModel?
    private(set) var notRecommended: NotRecommendedModel?

    /// Asks the core which songs are cached, off the main thread. Called when the server goes away.
    private func refreshCachedSongs() {
        guard let core else { return }
        Task {
            let ids = await Task.detached(priority: .utility) { core.cachedSongIds() }.value
            cachedSongs = Set(ids)
        }
    }
    var serverLabel: String { login?.host ?? L("Not connected") }
    var reportsPlays: Bool { core?.reportsPlays() ?? false }
    func setReporting(_ on: Bool) { core?.setReporting(on: on) }
    func setBackgroundSync(_ on: Bool) { core?.setBackgroundSync(on: on) }
    var downloadedCount: Int { collection.downloadedSongs.count }

    /// Sizes come from the files. A song that has left the server stays listed, so its file can still be counted
    /// and removed.
    func downloadEntries() async -> [DownloadEntry] {
        guard let core else { return [] }
        let wanted = collection.downloadedSongs
        let rows: [DownloadEntry] = await Task.detached(priority: .userInitiated) {
            let sizes = Dictionary(core.downloadedEntries().map { ($0.id, $0.bytes) }, uniquingKeysWith: { a, _ in a })
            var known: [String: SongRow] = [:]
            for row in core.songsById(ids: Array(sizes.keys)).map({ SongRow(core: $0) }) { known[row.id] = row }
            return sizes.map { id, bytes in
                DownloadEntry(song: known[id] ?? SongRow(id: id, title: L("Unknown song"), artist: L("No longer on the server"), album: "", albumID: "", duration: 0, genre: "", year: nil, plays: 0, isFavorite: false, isDownloaded: true, artworkURL: nil, tintHex: nil), bytes: Int64(bytes))
            }
        }.value
        return foldedOrder(rows.filter { wanted.contains($0.song.id) }, by: \.song.title)
            .map { DownloadEntry(song: collection.apply($0.song), bytes: $0.bytes) }
    }

    var allSongs: any SongsViewModel { songsModel }
    var collectionRevision: Int { collection.revision }

    init(login: CoreLogin?, scrobbleMode: ScrobbleChoice, signedIn: NaviaSignIn? = nil) {
        self.login = login
        var opened: NaviaCore?
        var failure: String?
        if let login {
            do {
                opened = try openCore(serverUrl: login.url, username: login.user, password: login.password,
                                      options: CoreOptions(reportPlays: scrobbleMode.reportingMode == .server && scrobbleMode.reportingOn
                                                           && !UserDefaults.standard.bool(forKey: AccountPrefs.key("privateMode"))
                                                           && !UserDefaults.standard.bool(forKey: AccountPrefs.key("offline")),
                                                           dataDir: CoreMode.dataDir, testRun: CoreMode.isTestRun), signedIn: signedIn)
                opened?.setScrobbleMode(mode: scrobbleMode.reportingMode.coreMode)
            } catch {
                failure = "\(error)"
            }
        } else {
            failure = "not signed in"
        }
        if let failure, login != nil { Log.library.error("couldn't open the library: \(String(describing: failure), privacy: .public)") }
        core = opened
        AppleArt.shared.attach(opened)
        shareLinks = ShareLinks(core: opened)
        let collection = LocalCollection(favorites: [], downloaded: [], favoriteAlbums: [], favoriteArtists: [])
        self.collection = collection
        // Clears a setting older builds left behind.
        UserDefaults.standard.removeObject(forKey: AccountPrefs.key("albumPins"))
        songsModel = CoreSongsModel(core: opened, collection: collection)
        AppTimeline.mark("coreOpened")
        CoreArt.shared.reset(core: opened)
        CoreArt.shared.onTint = { [weak self] in self?.scheduleTintBump() }
        songsModel.toggle = { [weak self] id in self?.toggleStar(song: id) }
        songsModel.downloader = { [weak self] songs, on in self?.setDownloaded(songs: songs, on) }
        // Clears a setting older builds left behind.
        UserDefaults.standard.removeObject(forKey: AccountPrefs.key("generatedCovers"))
        collection.listen { [weak self] in self?.scheduleBump() }
        if let opened { followNewIds(opened) }
        loadFavorites()
        guard let opened else { return }
        synced = SyncedDownloads(core: opened)
        let sources = PlaylistSources(core: opened)
        sources.onChange = { [weak self] in self?.playlistChanged() }
        self.sources = sources
        let spotify = SpotifyAccountModel(core: opened, sources: sources)
        spotify.favoritesOn = favoritesOn
        spotify.onFavorites = { [weak self] in self?.loadFavorites() }
        self.spotify = spotify
        let notRecommended = NotRecommendedModel(core: opened)
        notRecommended.onChange = { [weak self] in self?.recommendationsChanged() }
        self.notRecommended = notRecommended
        watchDay()
        opened.setDownloadListener(listener: DownloadEvents { [weak self] event in
            Task { @MainActor in self?.onDownloadEvent(event) }
        })
        refreshDownloads()
        deezerOn = opened.deezerRecommendations() == true
        // before the background starts, so a launch with the switch on never tries the server
        offlineSwitch = UserDefaults.standard.bool(forKey: AccountPrefs.key("offline"))
        opened.setOffline(on: offlineSwitch)
        opened.startBackground(listener: CoreBackgroundEvents { [weak self] event in
            Task { @MainActor in self?.onCoreEvent(event) }
        })
        spotify.startLive()
        Task { await sources.refreshLinked() }
        activeWatch = NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in await self?.sources?.refreshLinked() }
        }
    }

    /// Stops this account's background work before another account takes over.
    func shutdown() {
        retryTask?.cancel()
        retryTask = nil
        if let activeWatch { NotificationCenter.default.removeObserver(activeWatch) }
        activeWatch = nil
        spotify?.stopLive()
        core?.shutdown()
        CoreArt.shared.reset(core: nil)
    }

    // MARK: Connection

    /// Messages shown as a toast by the shell. Unused when there is no server.
    @ObservationIgnored var onNotice: ((String) -> Void)?
    /// The server refused the saved login, once per launch, so the shell asks to sign in again.
    @ObservationIgnored var onLoginRejected: (() -> Void)?
    /// the library changed. true when the server gave this account's playlists or songs new ids.
    @ObservationIgnored var onSynced: ((Bool) -> Void)?
    @ObservationIgnored private var probing = false
    /// a refused login found by a check already asked to sign in again, so later checks don't reopen it.
    @ObservationIgnored private var refusalShown = false
    @ObservationIgnored private var retryTask: Task<Void, Never>?
    @ObservationIgnored private var activeWatch: NSObjectProtocol?
    @ObservationIgnored private var backgroundNeedsRestart = false

    /// Checks the server after a failure that could mean it's gone, and goes offline if so.
    func noteNetworkTrouble() { Task { await probe() } }

    /// a refused login gets one more check, and asks to sign in again if it's refused again.
    func retryConnection() async -> Bool {
        core?.retryConnection()
        return await probe(asked: true)
    }

    private var refreshing = false
    /// any library sync runs, shown on the meter or not.
    private var syncRunning = false

    func refreshNow() {
        guard let core, !refreshing else { return }
        refreshing = true
        Task {
            // a change sends `syncDone`, which reloads everything built from the library
            do { _ = try await core.checkForChanges() } catch { Log.library.error("refresh failed: \(String(describing: error), privacy: .public)") }
            refreshMemo("stations")
            scheduleBump()
            refreshing = false
        }
    }

    func isRefreshing(library: Bool) -> Bool { refreshing || library && syncRunning }

    func setOfflineSwitch(_ on: Bool) {
        guard let core, on != offlineSwitch else { return }
        offlineSwitch = on
        UserDefaults.standard.set(on, forKey: AccountPrefs.key("offline"))
        core.setOffline(on: on)
        if on {
            retryTask?.cancel()
            retryTask = nil
            if connected != false { refreshCachedSongs() }
            connected = false
        } else {
            Task { await probe() }
        }
    }

    /// `asked`: a retry someone asked for runs even while a check is under way, since that one may hang.
    @discardableResult private func probe(asked: Bool = false) async -> Bool {
        guard let core, asked || !probing else { return connected != false }
        probing = true
        let ok = await core.checkServer()
        probing = false
        if ok {
            refusalShown = false
        } else if core.loginRefused(), asked || !refusalShown {
            refusalShown = true
            onLoginRejected?()
        }
        let wasOffline = connected == false
        connected = ok
        if !ok && !wasOffline { refreshCachedSongs() }
        if ok {
            retryTask?.cancel()
            retryTask = nil
            if wasOffline { reconnected() }
        } else {
            scheduleRetry()
        }
        return ok
    }

    /// while offline, probes the server every 15 s, so the row clears by itself when the server returns.
    private func scheduleRetry() {
        guard retryTask == nil, !offlineSwitch else { return }
        retryTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard !Task.isCancelled, let self, self.connected == false else { return }
                await self.probe()
            }
        }
    }

    private func reconnected() {
        if backgroundNeedsRestart, let core {
            backgroundNeedsRestart = false
            core.restartBackground(listener: CoreBackgroundEvents { [weak self] event in
                Task { @MainActor in self?.onCoreEvent(event) }
            })
        }
        reloadLists()
    }

    private func onCoreEvent(_ event: CoreEvent) {
        switch event {
        case .connected(let ok):
            if !ok && connected != false { refreshCachedSongs() }
            connected = ok
            if !ok {
                Log.library.error("can't reach the server")
                backgroundNeedsRestart = true
                scheduleRetry()
            }
        case .syncProgress:
            refreshSyncProgress()
            if songsModel.totalCount == 0 { reloadLists() }
        case .syncMeter:
            refreshSyncProgress()
        case .syncFailed:
            syncFailed = true
        case .loginRejected:
            refusalShown = true
            onLoginRejected?()
        case .forYouChanged:
            refreshMemo("forYou:\(Self.localDay())")
            scheduleBump()
        case .homeChanged:
            refreshHomeRows()
            scheduleBump()
        case .syncDone:
            refreshSyncProgress()
            AppTimeline.mark("syncDone")
            if !syncFinishedObserved { syncFinishedObserved = true }
            forgetMemo()
            albumCache.removeAll()
            artistCache.removeAll()
            albumUse.removeAll()
            artistUse.removeAll()
            if let core { followNewIds(core) }
            loadFavorites()
            reloadLists()
            scheduleBump()
        }
    }

    private func reloadLists() {
        songsModel.reload()
        for case let list as CoreSongsModel in liveLists.allObjects { list.reload() }
        for case let list as CoreAlbumsModel in liveLists.allObjects { list.reload() }
    }

    /// Stars changed while reporting is off, as `kind:id` to a Bool. They stay on this device and are applied over
    /// the server's stars, so a refresh doesn't undo them.
    @ObservationIgnored private var localStars = CoreLibraryModel.storedStars()

    /// listen-along found this Navia's own session hidden or back.
    func refreshNowPlayingOn() {
        guard let core else { return }
        let on = !core.nowPlayingOff()
        if on != nowPlayingOn { nowPlayingOn = on }
    }

    private func followNewIds(_ core: NaviaCore) {
        let moved = AccountPrefs.followNewIds(core)
        if moved { localStars = Self.storedStars() }
        onSynced?(moved)
    }

    private static func storedStars() -> [String: Bool] { UserDefaults.standard.dictionary(forKey: AccountPrefs.key("localStars")) as? [String: Bool] ?? [:] }

    private func loadFavorites() {
        guard let core else { return }
        favoritesOn = !core.favoritesOff()
        nowPlayingOn = !core.nowPlayingOff()
        spotify?.favoritesOn = favoritesOn
        let collection = collection
        let local = localStars
        Task.detached(priority: .utility) {
            let order = core.starredSongIds()
            var (songs, albums, artists) = (Set(order), Set(core.starredAlbumIds()), Set(core.starredArtistIds()))
            for (key, on) in local {
                let parts = key.split(separator: ":", maxSplits: 1).map(String.init)
                guard parts.count == 2 else { continue }
                switch parts[0] {
                case "song": if on { songs.insert(parts[1]) } else { songs.remove(parts[1]) }
                case "album": if on { albums.insert(parts[1]) } else { albums.remove(parts[1]) }
                case "artist": if on { artists.insert(parts[1]) } else { artists.remove(parts[1]) }
                default: break
                }
            }
            let localLikes = local.compactMap { $0.value && $0.key.hasPrefix("song:") ? String($0.key.dropFirst(5)) : nil }.sorted()
            let finished = (songs, localLikes + order, albums, artists)
            await MainActor.run { collection.replaceFavorites(songs: finished.0, likedOrder: finished.1, albums: finished.2, artists: finished.3) }
        }
    }

    /// keeps a favorite on this device when plays aren't reported. with reporting on, the server holds it.
    private func noteLocalStar(_ key: String, _ on: Bool) {
        guard core?.reportsPlays() == false else { return }
        localStars[key] = on
        UserDefaults.standard.set(localStars, forKey: AccountPrefs.key("localStars"))
    }

    @Observable final class TintBox {
        var hex: String?
        init(_ hex: String?) { self.hex = hex }
    }

    /// one per tint a view shows as it changes, so a cover's tint landing redraws only the views showing that tint.
    @ObservationIgnored private var tintBoxes: [String: TintBox] = [:]
    @ObservationIgnored private var tintBumpPending = false

    func liveTint(_ key: String) -> String? {
        if let box = tintBoxes[key] { return box.hex }
        let box = TintBox(CoreArt.shared.tints[key])
        tintBoxes[key] = box
        return box.hex
    }

    private func scheduleTintBump() {
        guard !tintBumpPending else { return }
        tintBumpPending = true
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(24))
            guard let self else { return }
            self.tintBumpPending = false
            for (key, box) in self.tintBoxes {
                let hex = CoreArt.shared.tints[key]
                if box.hex != hex { box.hex = hex }
            }
        }
    }

    private func scheduleBump() {
        guard !bumpPending else { return }
        bumpPending = true
        Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(24))
            guard let self else { return }
            self.bumpPending = false
            self.dataRevision &+= 1
            // A list opened before the library loaded shows nothing until told.
            for case let list as CorePlaylistsModel in self.liveLists.allObjects where list.isEmpty {
                let rows = self.playlistRows()
                if !rows.isEmpty { list.setRows(rows) }
            }
        }
    }

    /// Returns the cached value, or starts computing it off the main thread and returns `fallback`.
    /// While `refreshMemo` reloads a value, the old one is the fallback.
    private func memoized<T: Sendable>(_ key: String, fallback: T, _ load: @escaping @Sendable () -> T) -> T {
        _ = dataRevision
        usedMemo(key)
        if let hit = memo[key] as? T { return hit }
        let fallback = (stale[key] as? T) ?? fallback
        guard let core, loading.insert(key).inserted else { return fallback }
        _ = core
        Task.detached(priority: .utility) { [weak self] in
            let value = load()
            await MainActor.run { self?.memoLanded(key, value) }
        }
        return fallback
    }

    @ObservationIgnored private var stale: [String: Any] = [:]

    private static let homeKeys = ["worldOf", "because", "artistStations", "essentials", "essentialsStored", "essential:", "onRepeat", "mixesInspired", "rotation", "taste:", "topAlbums:"]

    private func refreshHomeRows() {
        let isHome = { (key: String) in Self.homeKeys.contains { $0.hasSuffix(":") ? key.hasPrefix($0) : key == $0 } }
        for key in Set(memo.keys).union(loading) where isHome(key) { refreshMemo(key) }
    }

    func setHomeOnScreen(_ on: Bool) { core?.setHomeOnScreen(on: on) }

    private func recommendationsChanged() {
        refreshHomeRows()
        refreshMemo("forYou:\(Self.localDay())")
        scheduleBump()
    }

    private func refreshMemo(_ key: String) {
        if let old = memo.removeValue(forKey: key) { stale[key] = old }
        if loading.contains(key) { outdated.insert(key) }
    }

    private func memoizedRemote<T: Sendable>(_ key: String, fallback: T, _ load: @escaping @Sendable () async -> T) -> T {
        _ = dataRevision
        usedMemo(key)
        if let hit = memo[key] as? T { return hit }
        let fallback = (stale[key] as? T) ?? fallback
        guard core != nil, loading.insert(key).inserted else { return fallback }
        Task.detached(priority: .utility) { [weak self] in
            let value = await load()
            await MainActor.run { self?.memoLanded(key, value) }
        }
        return fallback
    }

    /// Empties the cache after the library changes or the day turns. Loads already running are dropped when
    /// they land and asked again on the next read.
    private func forgetMemo() {
        stale.merge(memo) { _, new in new }
        memo.removeAll()
        outdated.formUnion(loading)
    }

    /// stores a loaded value; one started before the data changed only stands in until it's loaded again.
    private func memoLanded(_ key: String, _ value: Any) {
        loading.remove(key)
        if outdated.remove(key) != nil {
            stale[key] = value
        } else {
            memo[key] = value
            stale[key] = nil
        }
        dropPages(pageUse.overflow())
        scheduleBump()
    }

    private func usedMemo(_ key: String) {
        if Self.pageKeys.contains(where: key.hasPrefix) { pageUse.touch(key) }
    }

    private func dropPages(_ keys: [String]) {
        for key in keys where !loading.contains(key) {
            memo[key] = nil
            stale[key] = nil
        }
    }

    private func keepRow<Row>(_ id: String, _ row: Row, in cache: inout [String: Row], use: inout RecentUse<String>) {
        cache[id] = row
        use.touch(id)
        use.overflow().forEach { cache[$0] = nil }
    }

    func pageOpened(_ route: Route) {
        openedAt = (pageUse.now, albumUse.now, artistUse.now)
        let usesIndexes: Bool = switch route {
        case .songs, .artists, .search, .browse: true
        default: false
        }
        indexRelease?.cancel()
        indexRelease = nil
        guard !usesIndexes, let core else { return }
        indexRelease = Task { [weak self] in
            try? await Task.sleep(for: Self.indexKeep)
            guard !Task.isCancelled else { return }
            self?.indexRelease = nil
            // the filter and search indexes, and the database's page caches.
            Task.detached(priority: .utility) { core.releaseHidden() }
        }
    }

    func releaseHidden() {
        dropPages(pageUse.unused(since: openedAt.page))
        albumUse.unused(since: openedAt.album).forEach { albumCache[$0] = nil }
        artistUse.unused(since: openedAt.artist).forEach { artistCache[$0] = nil }
        indexRelease?.cancel()
        indexRelease = nil
        guard let core else { return }
        Task.detached(priority: .utility) { core.releaseHidden() }
    }

    /// the search index is built when first needed, so Search starts it as it opens.
    func warmSearch() {
        guard let core else { return }
        Task.detached(priority: .userInitiated) { core.warmSearch() }
    }

    // MARK: Rows

    func applied(_ album: AlbumRow) -> AlbumRow { inList(album) }

    func applied(_ artist: ArtistRow) -> ArtistRow { inList(artist) }

    func inList(_ album: AlbumRow) -> AlbumRow {
        var out = album
        out.isFavorite = collection.favoriteAlbums.contains(album.id)
        out.tintHex = CoreArt.shared.tints[album.id]
        return out
    }

    func inList(_ artist: ArtistRow) -> ArtistRow {
        var out = artist
        out.isFavorite = collection.favoriteArtists.contains(artist.id)
        return ArtistRow(id: out.id, name: out.name, photoURL: out.photoURL, tintHex: out.photoURL.flatMap { CoreArt.shared.tint(for: $0) } ?? out.tintHex, bio: out.bio, isFavorite: out.isFavorite)
    }

    var discoverExternal: Bool { ExternalMedia.shared.shown && !isOffline && !skipsInfoLookups }

    func album(id: String) -> AlbumRow? {
        _ = dataRevision
        if externalProvider(id: id) != nil && !ExternalMedia.shared.shown { return nil }
        if albumCache[id] == nil, let core, let row = core.album(id: id).map({ AlbumRow(core: $0) }) {
            keepRow(id, row, in: &albumCache, use: &albumUse)
        } else {
            albumUse.touch(id)
        }
        guard var row = albumCache[id].map(applied) else { return nil }
        let notes = albumNotes(id)
        if !notes.isEmpty { row.blurb = notes }
        return row
    }

    @ObservationIgnored private var albumsReading = Set<String>()
    private var albumsRead = 0

    /// `album(id:)` for a page: a row not held yet is read off the main thread, nil meanwhile (`readingAlbum`).
    func albumSoon(id: String) -> AlbumRow? {
        _ = albumsRead
        if albumCache[id] != nil { return album(id: id) }
        guard let core else { return nil }
        if externalProvider(id: id) != nil {
            guard discoverExternal else { return nil }
            let key = "externalAlbum:\(id)"
            let rows = memoizedRemote(key, fallback: [AlbumRow]()) {
                guard let row = try? await core.externalAlbum(id: id) else { return [] }
                return [AlbumRow(core: row)]
            }
            if let row = rows.first { keepRow(id, row, in: &albumCache, use: &albumUse) }
            return rows.first
        }
        if albumsReading.insert(id).inserted {
            Task.detached(priority: .userInitiated) { [weak self] in
                let row = core.album(id: id).map { AlbumRow(core: $0) }
                await MainActor.run {
                    guard let self else { return }
                    self.albumsReading.remove(id)
                    if let row { self.keepRow(id, row, in: &self.albumCache, use: &self.albumUse) }
                    self.albumsRead &+= 1
                }
            }
        }
        return nil
    }

    func readingAlbum(_ id: String) -> Bool { albumsReading.contains(id) || loading.contains("externalAlbum:\(id)") }

    private func albumNotes(_ id: String) -> String {
        guard let core, !skipsInfoLookups else { return "" }
        return memoizedRemote("notes:\(id)", fallback: "") { (try? await core.albumNotes(albumId: id)) ?? "" }
    }

    func artist(id: String) -> ArtistRow? {
        _ = dataRevision
        if externalProvider(id: id) != nil {
            guard ExternalMedia.shared.shown else { return nil }
            if let row = artistCache[id] { return applied(row) }
            guard let core, discoverExternal else { return nil }
            return memoizedRemote("externalArtist:\(id)", fallback: [ArtistRow]()) {
                guard let row = try? await core.externalArtist(id: id) else { return [] }
                return [ArtistRow(core: row)]
            }.first
        }
        if artistCache[id] == nil, let core, let row = core.artist(id: id).map({ ArtistRow(core: $0) }) {
            keepRow(id, row, in: &artistCache, use: &artistUse)
        } else {
            artistUse.touch(id)
        }
        guard let row = artistCache[id] else { return nil }
        return withBio(applied(row))
    }

    func artist(named name: String) -> ArtistRow? {
        guard let core, let row = core.artistByName(name: name) else { return nil }
        let artist = ArtistRow(core: row)
        keepRow(artist.id, artist, in: &artistCache, use: &artistUse)
        return applied(artist)
    }

    func readingArtist(_ id: String) -> Bool { loading.contains("externalArtist:\(id)") }

    private func withBio(_ artist: ArtistRow) -> ArtistRow {
        guard let core, !skipsInfoLookups else { return artist }
        let info = memoizedRemote("info:\(artist.id)", fallback: CoreArtistInfo(biography: "", similar: [])) {
            let row = try? await core.artistInfo(artistId: artist.id)
            return CoreArtistInfo(biography: row?.biography ?? "", similar: row?.similar ?? [])
        }
        return ArtistRow(id: artist.id, name: artist.name, photoURL: artist.photoURL, tintHex: artist.tintHex, bio: info.biography, isFavorite: artist.isFavorite)
    }

    // MARK: Lists

    func albums(scope: AlbumScope) -> any AlbumsViewModel {
        if scope == .all, let allAlbums {
            allAlbums.reset()
            return allAlbums
        }
        let model = CoreAlbumsModel(core: core, library: self, scope: scope)
        liveLists.add(model)
        if scope == .all { allAlbums = model }
        return model
    }

    func artists() -> any ArtistsViewModel { CoreArtistsModel(core: core, library: self) }

    func playlistsList() -> any PlaylistsViewModel {
        let model = CorePlaylistsModel(rows: playlistRows())
        liveLists.add(model)
        let core = core
        Task.detached(priority: .utility) { [weak self] in
            guard core != nil else { return }
            let rows = await MainActor.run { self?.playlistRows() } ?? []
            await MainActor.run { model.setRows(rows) }
        }
        return model
    }

    private func playlistRows() -> [PlaylistRow] {
        guard let core else { return [] }
        return memoized("playlists", fallback: [PlaylistRow]()) {
            core.playlists().map { p in
                // The server's cover, or a grid of the songs' albums when it has none. This never calls `getPlaylist`, which
                // would re-evaluate a smart playlist on the server. So an unopened smart playlist without a cover stays a
                // placeholder.
                let cover = p.coverArt.flatMap { $0.isEmpty ? nil : CoreArt.url(for: $0) }
                let collage = core.playlistCoverAlbums(id: p.id).compactMap { CoreArt.url(for: $0) }
                return PlaylistRow(id: p.id, name: p.name, songCount: Int(p.songCount ?? 0), duration: Int(p.durationSeconds ?? 0),
                                   summary: p.comment ?? "", isSmart: p.smart,
                                   isPublic: p.public ?? false, rules: nil, isOwned: p.owned, ownerName: p.owner ?? "", isMine: p.mine,
                                   coverURL: cover, collage: collage, canReorder: !p.smart && p.readonly == false)
            }
        }
    }

    func playlist(id: String) -> PlaylistRow? {
        guard var row = playlistRows().first(where: { $0.id == id }) else { return nil }
        row.collage = playlistCollage[id] ?? row.collage
        if row.isSmart, let rules = smartRulesJSON(playlistID: id) {
            let names = playlists.map { (id: $0.id, name: $0.name) }
            row = PlaylistRow(id: row.id, name: row.name, songCount: row.songCount, duration: row.duration, summary: row.summary, isSmart: row.isSmart, isPublic: row.isPublic,
                              rules: smartRuleSummary(rules, playlists: names), isOwned: row.isOwned, ownerName: row.ownerName, isMine: row.isMine, coverURL: row.coverURL, collage: row.collage, canReorder: row.canReorder)
        }
        return row
    }

    @ObservationIgnored private var playlistCollage: [String: [URL]] = [:]

    var playlists: [PlaylistRef] {
        playlistRows().map { PlaylistRef(id: $0.id, name: $0.name, isMine: $0.isMine, isPublic: $0.isPublic, coverURL: $0.coverURL, isSmart: $0.isSmart, collage: playlistCollage[$0.id] ?? $0.collage) }
    }

    var accountKey: String { AccountPrefs.current.isEmpty ? "local" : AccountPrefs.current }

    var genres: [String] { genreRows().map(\.name) }
    private func genreRows() -> [CoreGenre] {
        guard let core else { return [] }
        return memoized("genres", fallback: [CoreGenre]()) { core.genres().map { CoreGenre(name: $0.name, songs: Int($0.songs)) } }
    }
    var genrePage: GenrePage {
        guard let core else { return GenrePage() }
        return memoized("genrePage", fallback: GenrePage()) {
            let page = core.genrePage()
            let entry = { (g: NaviaCoreFFI.GenreEntryRow) in GenreEntry(name: g.name, albums: Int(g.albums), covers: g.coverAlbumIds.compactMap { CoreArt.url(for: $0) }) }
            return GenrePage(top: page.top.map(entry), all: page.all.map(entry), browse: page.browse.map(entry))
        }
    }

    func localSongs(rows: [SongRow] = [], defaultSort: SongSort = .order, sortable: Bool = true, librarySort: Bool = true) -> LocalSongsModel {
        let model = LocalSongsModel(rows: rows, collection: collection, defaultSort: defaultSort, sortable: sortable)
        model.downloader = { [weak self] songs, on in self?.setDownloaded(songs: songs, on) }
        model.toggle = { [weak self] id in self?.toggleStar(song: id) }
        if let core, librarySort { model.sorter = { ids, column, ascending in core.sortSongIds(ids: ids, column: column, ascending: ascending).map { Int($0) } } }
        return model
    }

    func songs(forAlbum id: String) -> any SongsViewModel {
        let model = localSongs(librarySort: externalProvider(id: id) == nil)
        guard let core else { return model }
        let remote = discoverExternal && externalProvider(id: id) != nil
        model.startLoading()
        Task.detached(priority: .userInitiated) {
            let songs = remote ? (try? await core.externalAlbumSongs(id: id)) ?? [] : core.albumSongs(albumId: id)
            let rows = songs.map { SongRow(core: $0) }
            await MainActor.run { model.setRows(rows); model.finishLoading() }
        }
        return model
    }

    func songs(forPlaylist id: String) -> any SongsViewModel {
        let model = localSongs()
        guard let core else { return model }
        model.startLoading()
        Task.detached(priority: .userInitiated) { [weak self] in
            let stored = core.playlistSongs(id: id).map { SongRow(core: $0) }
            await MainActor.run { self?.setPlaylistRows(model, id, stored, loaded: !stored.isEmpty); self?.notePlaylistCollage(id, stored) }
            // test runs never fetch: fetching a smart playlist changes its stamp on the shared server.
            if (try? await core.refreshPlaylist(id: id)) != nil {
                let refreshed = core.playlistSongs(id: id).map { SongRow(core: $0) }
                await MainActor.run { self?.setPlaylistRows(model, id, refreshed, loaded: true); self?.notePlaylistCollage(id, refreshed) }
            } else {
                await MainActor.run { model.finishLoading() }
            }
        }
        return model
    }

    func setPlaylistRows(_ model: LocalSongsModel, _ id: String, _ stored: [SongRow], loaded: Bool = false) {
        model.setRows(spotify?.rows(id, stored: stored) ?? stored)
        if loaded { model.finishLoading() }
    }

    private func notePlaylistCollage(_ id: String, _ rows: [SongRow]) {
        playlistCollage[id] = Self.collage(rows)
        scheduleBump()
    }

    nonisolated private static func collage(_ rows: [SongRow]) -> [URL] {
        var seen = Set<URL>(), collage: [URL] = []
        for row in rows {
            if let url = row.artworkURL, seen.insert(url).inserted { collage.append(url) }
            if collage.count == 4 { break }
        }
        return collage
    }

    func likedSongs() -> any SongsViewModel {
        let model = localSongs(defaultSort: .liked)
        guard let core else { return model }
        model.followFavorites { ids in core.songsById(ids: ids).map { SongRow(core: $0) } }
        return model
    }

    func songs(forGenre genre: String) -> any SongsViewModel {
        let model = CoreSongsModel(core: core, collection: collection, genre: genre)
        model.toggle = { [weak self] id in self?.toggleStar(song: id) }
        model.downloader = { [weak self] songs, on in self?.setDownloaded(songs: songs, on) }
        liveLists.add(model)
        return model
    }

    // MARK: Shelves

    private func playedArtists(limit: UInt32) -> [CoreRanked] {
        guard let core else { return [] }
        return memoized("taste:\(limit)", fallback: [CoreRanked]()) {
            core.tasteArtists(limit: limit).map { CoreRanked(artist: ArtistRow(core: $0.artist), plays: Int($0.plays), ownAlbums: Int($0.ownAlbums)) }
        }
    }

    func topArtists(limit: Int) -> [ArtistRow] { playedArtists(limit: 200).prefix(limit).map { applied($0.artist) } }

    /// nil while they're asked. a prefetched answer shows at once, and an empty one shows as none while it's asked again.
    private func topSongRows(_ artist: ArtistRow) -> [SongRow]? {
        guard let core, !skipsInfoLookups else { return [] }
        let key = "top:\(artist.id)"
        let known = memo[key] != nil || stale[key] != nil
        let kept = known ? nil : core.topSongsKept(artistId: artist.id)
        if let kept, !kept.isEmpty { memo[key] = kept.map { SongRow(core: $0) } }
        let rows = memoizedRemote(key, fallback: [SongRow]()) {
            ((try? await core.topSongs(artistId: artist.id, artistName: artist.name)) ?? []).map { SongRow(core: $0) }
        }
        return known || kept != nil ? rows : nil
    }

    func prefetchTopSongs(artistID: String) {
        guard let core, !skipsInfoLookups else { return }
        core.topSongsPrefetch(artistId: artistID)
    }

    /// Essentials from the core (`library::essentials`): it asks the server about the top artists a few at once and
    /// keeps each answer for the day, so a relaunch shows today's tiles at once.
    func essentialsArtists(limit: Int) -> [ArtistRow] {
        guard !isTestRun, let core else { return [] }
        let stored = memoized("essentialsStored", fallback: [String]()) { core.essentialArtists() }
        let ids = memoizedRemote("essentials", fallback: stored) { await core.refreshEssentialArtists() }
        let byID = Dictionary(playedArtists(limit: 200).map { ($0.artist.id, $0.artist) }, uniquingKeysWith: { first, _ in first })
        return ids.compactMap { byID[$0] }.prefix(limit).map(applied)
    }

    func essentialsSongs(for artist: ArtistRow) -> [SongRow] {
        guard let core else { return [] }
        return memoized("essential:\(artist.id)", fallback: [SongRow]()) { core.essentialSongs(artistId: artist.id).map { SongRow(core: $0) } }.map { collection.apply($0) }
    }
    func topSongs(for artist: ArtistRow) -> [SongRow] { topSongsKnown(for: artist) ?? [] }
    func topSongsKnown(for artist: ArtistRow) -> [SongRow]? { topSongRows(artist)?.map { collection.apply($0) } }

    /// Rotates daily among the top five recent artists with four or more albums. The core picks by local date.
    func worldOf() -> (artist: ArtistRow, albums: [AlbumRow])? {
        guard let core else { return nil }
        let picked = memoized("worldOf", fallback: [ArtistRow]()) { core.worldOfArtist().map { [ArtistRow(core: $0.artist)] } ?? [] }
        guard let world = picked.first else { return nil }
        let artist = applied(world)
        return (artist, albums(for: artist))
    }

    func onRepeat() -> [SongRow] {
        guard let core else { return [] }
        return memoized("onRepeat", fallback: [SongRow]()) { core.onRepeat().map { SongRow(core: $0) } }.map { collection.apply($0) }
    }

    func mixesInspired() -> [SongRow] {
        guard let core else { return [] }
        return memoized("mixesInspired", fallback: [SongRow]()) { core.mixesInspired().map { SongRow(core: $0) } }.map { collection.apply($0) }
    }

    func backInRotation() -> [ArtistRow] {
        guard let core else { return [] }
        return memoized("rotation", fallback: [ArtistRow]()) { core.backInRotation().map { ArtistRow(core: $0) } }.map(applied)
    }

    /// Asks the server for similar artists off the main thread, at most once per artist per day, so Home paints
    /// first and the row arrives later.
    func becauseYouPlayed() -> (seed: ArtistRow, artists: [ArtistRow])? {
        guard let core else { return nil }
        let found = memoizedRemote("because", fallback: [ArtistRow]()) {
            guard let row = await core.refreshBecause() else { return [] }
            return [ArtistRow(core: row.seed)] + row.artists.map { ArtistRow(core: $0) }
        }
        guard let seed = found.first, found.count > 1 else { return nil }
        return (applied(seed), found.dropFirst().map(applied))
    }

    /// Today's Artist Radio stations, worked out off the main thread. At most one `getArtistInfo2` per candidate
    /// per day, plus Deezer when enabled.
    func artistStations() -> [ArtistStation] {
        guard let core else { return [] }
        let found = memoizedRemote("artistStations", fallback: [ArtistStation]()) {
            await core.artistStations().map { ArtistStation(seed: ArtistRow(core: $0.seed), neighbors: $0.neighbors.map { ArtistRow(core: $0) }) }
        }
        return found.map { ArtistStation(seed: applied($0.seed), neighbors: $0.neighbors.map(applied)) }
    }

    /// Days since 1970 in the user's time zone, from the core's clock.
    nonisolated static func localDay() -> Int { coreLocalDay() }

    func albums(for artist: ArtistRow) -> [AlbumRow] {
        guard let core else { return [] }
        let id = artist.id
        return memoized("albums:\(id)", fallback: [AlbumRow]()) {
            let list = core.albumOrder(order: .year, query: nil, filters: [], artistId: id)
            return core.albumsByRowid(rowids: list.rowids).map { AlbumRow(core: $0) }
        }.map(applied)
    }

    func discography(for artist: ArtistRow) -> ArtistDiscography? {
        guard let core else { return ArtistDiscography() }
        let id = artist.id
        let external = discoverExternal
        let key = "discography:\(external):\(id)"
        let found = memoizedRemote(key, fallback: ArtistDiscography()) {
            guard let found = try? await core.artistDiscography(artistId: id, external: external) else { return ArtistDiscography() }
            let parts = found.sections.map { part in
                DiscographyPart(section: DiscographySection(part.section), albums: part.albums.map { AlbumRow(core: $0) })
            }
            let latest = parts.lazy.flatMap(\.albums).first { $0.id == found.latest }
            return ArtistDiscography(parts: parts, latest: latest)
        }
        // Nil until the answer lands. An Optional `T` can't mark that, since a missing entry casts to `.some(nil)`.
        guard memo[key] != nil else { return nil }
        for part in found.parts {
            for row in part.albums where albumCache[row.id] == nil && externalProvider(id: row.id) != nil {
                keepRow(row.id, row, in: &albumCache, use: &albumUse)
            }
        }
        return ArtistDiscography(parts: found.parts.map { DiscographyPart(section: $0.section, albums: $0.albums.map(applied)) }, latest: found.latest.map(applied))
    }

    func playableSongs(for artist: ArtistRow) -> [SongRow] {
        let top = topSongs(for: artist)
        if !top.isEmpty { return top }
        guard let core else { return [] }
        let id = artist.id
        return memoized("artistSongs:\(id)", fallback: [SongRow]()) {
            core.artistAlbumSongs(artistId: id, limit: 500).map { SongRow(core: $0) }
        }.map { collection.apply($0) }
    }

    func playableSongsNow(for artist: ArtistRow) async -> [SongRow] {
        let known = playableSongs(for: artist)
        guard known.isEmpty, let core else { return known }
        let id = artist.id
        let rows = await Task.detached(priority: .userInitiated) { core.artistAlbumSongs(artistId: id, limit: 500).map { SongRow(core: $0) } }.value
        return rows.map { collection.apply($0) }
    }

    func recentAlbums(limit: Int) -> [AlbumRow] {
        guard let core else { return [] }
        return memoized("recent:\(limit)", fallback: [AlbumRow]()) { core.recentAlbums(limit: UInt32(limit)).map { AlbumRow(core: $0) } }.map(applied)
    }

    func newReleases() -> NewReleases {
        guard let core else { return NewReleases() }
        let found = memoized("newReleases:\(Self.localDay())", fallback: NewReleases()) {
            let row = core.newReleases()
            return NewReleases(albums: row.albums.map { AlbumRow(core: $0) }, year: row.year.map(Int.init))
        }
        return NewReleases(albums: found.albums.map(applied), year: found.year)
    }

    func topAlbums(limit: Int) -> [AlbumRow] {
        guard let core else { return [] }
        return memoized("topAlbums:\(limit)", fallback: [AlbumRow]()) { core.topAlbums(limit: UInt32(limit)).map { AlbumRow(core: $0) } }.map(applied)
    }

    /// For You from the core, worked out off the main thread. The first visit each day asks the server for the
    /// day's mixes and similar artists. Test runs use only what's stored.
    func forYou() -> ForYouRows? {
        guard let core else { return nil }
        // Not an optional value: a missing memo entry casts to an optional's nil and would count as found.
        var rows = memoized("forYou:\(Self.localDay())", fallback: ForYouRows(loaded: false)) { ForYouRows(core: core.forYou()) }
        guard rows.loaded else { return nil }
        rows.newToYou = rows.newToYou.map(applied)
        rows.unplayed = rows.unplayed.map(applied)
        rows.onThisDay = rows.onThisDay.map(applied)
        rows.notPlayedRecently = rows.notPlayedRecently.map(applied)
        rows.forgotten = rows.forgotten.map { collection.apply($0) }
        rows.mixes = rows.mixes.map { MixInfo(id: $0.id, isGenre: $0.isGenre, name: $0.name, songs: $0.songs.map { collection.apply($0) }, artists: $0.artists, seed: $0.seed, covers: $0.covers) }
        return rows
    }

    func mix(id: String) -> MixInfo? { forYou()?.mixes.first { $0.id == id } }

    func songs(forMix mix: MixInfo) -> any SongsViewModel { localSongs(rows: mix.songs) }

    func songRows(ids: [String]) async -> [SongRow] {
        guard let core, !ids.isEmpty else { return [] }
        let rows = await Task.detached(priority: .userInitiated) { core.songsById(ids: ids).map { SongRow(core: $0) } }.value
        let byID = Dictionary(rows.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return ids.compactMap { byID[$0].map { collection.apply($0) } }
    }

    func songs(forArtistTop rows: [SongRow]) -> any SongsViewModel { localSongs(rows: rows, sortable: false) }

    /// day-keyed rows are worked out again when the day changes; the core's clock decides, so they turn over together.
    private func watchDay() {
        Task { [weak self] in
            var day = Self.localDay()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(30))
                guard let self else { return }
                let today = Self.localDay()
                guard today != day else { continue }
                day = today
                self.forgetMemo()
                self.scheduleBump()
            }
        }
    }

    func latestSongs(limit: Int) -> [SongRow] {
        guard let core else { return [] }
        return memoized("latestSongs:\(limit)", fallback: [SongRow]()) {
            core.recentAlbums(limit: UInt32(limit)).compactMap { core.albumSongs(albumId: $0.id).first.map { SongRow(core: $0) } }
        }.map { collection.apply($0) }
    }

    var stations: [RadioStation] {
        guard let core else { return [] }
        return memoizedRemote("stations", fallback: [RadioStation]()) {
            ((try? await core.stations()) ?? []).map {
                RadioStation(name: $0.name, url: $0.url, homePageURL: $0.homePageUrl, homeHost: $0.homeHost, artURL: $0.artKey.flatMap(CoreArt.url(for:)))
            }
        }
    }

    func similarSongs(for artist: ArtistRow) -> [SongRow] {
        guard let core, !isTestRun else { return [] }
        let id = artist.id
        return memoizedRemote("similar:\(id)", fallback: [SongRow]()) {
            ((try? await core.similarSongs(artistId: id, limit: 40)) ?? []).map { SongRow(core: $0) }
        }.map { collection.apply($0) }
    }

    /// Asked off the main thread, at most once a day per artist. Deezer's related artists are merged in when
    /// enabled. Test runs only read what's stored.
    func similarArtists(for artist: ArtistRow) -> [ArtistRow] {
        guard let core else { return [] }
        let id = artist.id
        return memoizedRemote("similarArtists:\(id)", fallback: [ArtistRow]()) {
            await core.similarArtists(artistId: id).map { ArtistRow(core: $0) }
        }.map(applied)
    }

    func moreBy(album: AlbumRow) -> MoreBy? {
        guard let core else { return nil }
        let id = album.id
        // Not optional, because a missing memo entry would cast to nil and count as found.
        let found = memoized("moreBy:\(id)", fallback: [MoreBy]()) {
            core.moreBy(albumId: id).map { [MoreBy(artist: ArtistRow(core: $0.artist), albums: $0.albums.map { AlbumRow(core: $0) })] } ?? []
        }
        guard let more = found.first else { return nil }
        return MoreBy(artist: applied(more.artist), albums: more.albums.map(applied))
    }

    func albumHeat(album: AlbumRow) -> [String: UInt64] {
        guard let core, deezerOn else { return [:] }
        let id = album.id, key = "albumHeat:\(id)"
        let kept = memo[key] == nil ? Self.ranks(core.keptAlbumHeat(albumId: id)) : [:]
        return memoizedRemote(key, fallback: kept) {
            Self.ranks(await core.albumHeat(albumId: id))
        }
    }

    func albumFooter(album: AlbumRow) -> [String] {
        guard let core else { return [] }
        let id = album.id
        // offline has its own entry, so the labels shown then don't stand in for the copyright lines later.
        return memoizedRemote("albumFooter:\(id):\(isOffline)", fallback: []) { await core.albumFooter(albumId: id) }
    }

    func reaskMissingHeat(album: AlbumRow) {
        let key = "albumHeat:\(album.id)"
        guard (memo[key] as? [String: UInt64])?.isEmpty == true else { return }
        memo[key] = nil
        _ = albumHeat(album: album)
    }

    private nonisolated static func ranks(_ rows: [SongHeatRow]) -> [String: UInt64] {
        Dictionary(rows.map { ($0.songId, $0.rank) }, uniquingKeysWith: max)
    }

    /// test runs only read what's kept.
    func upcoming(for artist: ArtistRow) -> [UpcomingAlbum] {
        guard let core, deezerOn else { return [] }
        let id = artist.id
        return memoizedRemote("upcoming:\(id)", fallback: [UpcomingAlbum]()) { await core.upcomingForArtist(artistId: id).map(UpcomingAlbum.init(core:)) }
    }

    func upcomingHome() -> [UpcomingAlbum] {
        guard let core, deezerOn else { return [] }
        return memoizedRemote("upcomingHome", fallback: [UpcomingAlbum]()) { await core.upcomingHome().map(UpcomingAlbum.init(core:)) }
    }

    func yourTop() -> [TopList] {
        guard let core else { return [] }
        return memoized("yourTop:\(Self.localDay())", fallback: [TopList]()) { core.yourTop().map(TopList.init(core:)) }
            .map { TopList(range: $0.range, songs: $0.songs.map { collection.apply($0) }, albums: $0.albums.map(applied), artists: $0.artists.map(applied)) }
    }

    var artistPicksOffered: Bool {
        guard let core else { return false }
        return memoized(Self.picksKey, fallback: false) { core.artistPicksOffered() }
    }

    func artistOffer() -> [ArtistRow] {
        guard let core else { return [] }
        let limit = UInt32(T.pickOfferMax)
        return memoized("artistOffer", fallback: [ArtistRow]()) { core.artistOffer(offset: 0, limit: limit).map { ArtistRow(core: $0) } }.map(applied)
    }

    func saveArtistPicks(_ artists: [ArtistRow]) {
        guard let core else { return }
        core.saveArtistPicks(ids: artists.map(\.id))
        memoLanded(Self.picksKey, false)
    }

    func artistPicksLater() {
        guard let core else { return }
        core.artistPicksLater()
        memoLanded(Self.picksKey, false)
    }

    private static var picksKey: String { "artistPicksOffered:\(localDay())" }

    private var historyRevision = 0
    private var historyLanded = 0
    @ObservationIgnored private var historyKept: (revision: Int, data: Int, history: SearchHistory)?
    @ObservationIgnored private var historyAsked: (revision: Int, data: Int)?

    /// read off the main thread. the last one stands in until the new one lands.
    var searchHistory: SearchHistory {
        let (revision, data) = (historyRevision, dataRevision)
        _ = historyLanded
        guard let core else { return SearchHistory() }
        if let kept = historyKept, kept.revision == revision, kept.data == data { return kept.history }
        if historyAsked.map({ $0 != (revision, data) }) ?? true {
            historyAsked = (revision, data)
            Task.detached(priority: .userInitiated) { [weak self] in
                let row = core.searchHistory()
                await MainActor.run {
                    guard let self, self.historyAsked.map({ $0 == (revision, data) }) == true else { return }
                    self.historyKept = (revision, data, self.history(row))
                    self.historyLanded &+= 1
                }
            }
        }
        return historyKept?.history ?? SearchHistory()
    }

    private func history(_ row: SearchHistoryRow) -> SearchHistory {
        let genres = genrePage.all
        let opened: [RecentItem] = row.opened.compactMap { item -> RecentItem? in
            switch item {
            case .artist(let a): .artist(applied(ArtistRow(core: a)))
            case .album(let a): .album(applied(AlbumRow(core: a)))
            case .song(let s): .song(collection.apply(SongRow(core: s)))
            case .playlist(let p): playlist(id: p.id).map(RecentItem.playlist)
            case .genre(let name): .genre(genres.first { $0.name == name } ?? GenreEntry(name: name, albums: 0, covers: []))
            }
        }
        return SearchHistory(queries: row.queries, opened: opened)
    }

    private func historyChanged(_ change: (NaviaCore) -> Void) {
        guard let core else { return }
        change(core)
        historyRevision += 1
    }

    func rememberSearch(_ query: String) {
        guard !query.trimmingCharacters(in: .whitespaces).isEmpty else { return }
        historyChanged { $0.rememberSearch(query: query) }
    }

    func forgetSearch(_ query: String) { historyChanged { $0.forgetSearch(query: query) } }

    func rememberOpened(_ item: RecentItem, query: String) {
        historyChanged { core in
            if !query.trimmingCharacters(in: .whitespaces).isEmpty { core.rememberSearch(query: query) }
            core.rememberOpened(kind: item.kind, id: item.key)
        }
    }

    func forgetOpened(_ item: RecentItem) { historyChanged { $0.forgetOpened(kind: item.kind, id: item.key) } }

    func clearSearchHistory() { historyChanged { $0.clearSearchHistory() } }

    func roundupYears() -> [Int] {
        guard let core else { return [] }
        return memoized("roundupYears:\(Self.localDay())", fallback: RoundupYearsSlot(years: [])) {
            RoundupYearsSlot(years: core.roundupYears().map(Int.init))
        }.years
    }

    var roundupOffer: RoundupOffer? {
        guard let core else { return nil }
        return memoized("roundupOffer:\(Self.localDay())", fallback: RoundupOfferSlot(offer: nil)) {
            RoundupOfferSlot(offer: core.roundupOffer().map { RoundupOffer(year: Int($0.year), banner: $0.banner) })
        }.offer
    }

    func loadRoundup(year: Int) async -> Roundup? {
        guard let core else { return nil }
        return await Task.detached(priority: .userInitiated) { core.roundup(year: Int32(year)).map(Roundup.init(core:)) }.value
    }

    func roundup(year: Int) -> Roundup? {
        guard let core else { return nil }
        return memoized("roundup:\(year):\(Self.localDay())", fallback: RoundupSlot(roundup: nil)) {
            RoundupSlot(roundup: core.roundup(year: Int32(year)).map(Roundup.init(core:)))
        }.roundup
    }

    func upcomingMatching(_ query: String) -> [UpcomingAlbum] {
        guard let core, deezerOn else { return [] }
        return memoized("upcomingMatching:\(query)", fallback: [UpcomingAlbum]()) { core.upcomingMatching(query: query).map(UpcomingAlbum.init(core:)) }
    }

    func upcomingPage(_ id: UInt64) -> UpcomingPageState {
        guard let core, deezerOn else { return .missing }
        let page = memoizedRemote("upcomingPage:\(id)", fallback: UpcomingPageState.loading) {
            switch await core.upcomingPage(id: id) {
            case .upcoming(let album)?: .upcoming(UpcomingAlbum(core: album))
            case .onServer(let albumId)?: .onServer(albumId)
            case nil: .missing
            }
        }
        guard case .upcoming(var album) = page else { return page }
        album.tracks = album.tracks.map { album.unavailable.contains($0.id) ? $0 : collection.apply($0) }
        return .upcoming(album)
    }

    /// an announced album's tracks aren't all in the library, so they sort by their own fields.
    func songs(forUpcoming album: UpcomingAlbum) -> any SongsViewModel { localSongs(rows: album.tracks, librarySort: false) }

    func songs(by artist: ArtistRow, matching query: String) -> [SongRow] {
        guard let core else { return [] }
        let id = artist.id
        let rows = memoized("artistSongs2:\(id)", fallback: [SongRow]()) {
            core.artistAlbumSongs(artistId: id, limit: 2000).map { SongRow(core: $0) }
        }
        let needle = SearchNeedle(query)
        return Array(rows.lazy.filter { needle.matches(any: [$0.title, $0.album]) }.prefix(12)).map { collection.apply($0) }
    }

    func radioQueue(for song: SongRow) -> [SongRow]? {
        guard let artist = artist(named: song.artist) else { return nil }
        let similar = similarSongs(for: artist).filter { $0.id != song.id }
        return similar.isEmpty ? nil : [song] + similar
    }

    func addingExternal(_ local: SearchResults, query: String, sort: SearchSort, limit: Int?) async -> SearchResults {
        let count = limit ?? 20
        guard let core, discoverExternal, !Task.isCancelled,
              let more = try? await core.externalSearch(query: query, limit: UInt32(count)),
              !Task.isCancelled, discoverExternal else { return local }
        var artists = local.artists, albums = local.albums, songs = local.songs, full = local.full
        var artistIDs = Set(artists.map(\.id)), albumIDs = Set(albums.map(\.id)), songIDs = Set(songs.map(\.id))
        for result in more.artists where artistIDs.insert(result.id).inserted {
            let row = ArtistRow(core: result)
            keepRow(row.id, row, in: &artistCache, use: &artistUse)
            artists.append(applied(row))
        }
        for result in more.albums where albumIDs.insert(result.id).inserted {
            let row = AlbumRow(core: result)
            keepRow(row.id, row, in: &albumCache, use: &albumUse)
            albums.append(applied(row))
        }
        for result in more.songs where songIDs.insert(result.id).inserted { songs.append(collection.apply(SongRow(core: result))) }
        if artists.count >= count { full.insert(.artists) }
        if albums.count >= count { full.insert(.albums) }
        if songs.count >= count { full.insert(.songs) }
        switch sort {
        case .name: albums = foldedOrder(albums, by: \.name)
        case .year: albums.sort { ($0.year ?? 0) > ($1.year ?? 0) }
        case .relevance: break
        }
        return SearchResults(top: local.top, topSongs: local.topSongs, artists: artists, albums: albums, songs: songs, playlists: local.playlists, full: full)
    }

    func searchResults(_ query: String, sort: SearchSort, favoritesOnly: Bool, limit: Int?) async -> SearchResults {
        guard let core else { return SearchResults(top: nil, topSongs: [], artists: [], albums: [], songs: []) }
        let perKind = limit ?? 20
        let found = await Task.detached(priority: .userInitiated) {
            let found = core.search(query: query, limitPerKind: UInt32(perKind))
            return (found.artists.map { ArtistRow(core: $0) }, found.albums.map { AlbumRow(core: $0) }, found.songs.map { SongRow(core: $0) }, found.best, found.playlists.map(\.id))
        }.value
        var full: SearchFull = []
        if found.0.count >= perKind { full.insert(.artists) }
        if found.1.count >= perKind { full.insert(.albums) }
        if found.2.count >= perKind { full.insert(.songs) }
        if found.4.count >= perKind { full.insert(.playlists) }
        var artists = found.0.map(applied)
        var albums = found.1.map(applied)
        var songs = found.2.map { collection.apply($0) }
        var playlists: [PlaylistRow] = []
        let top: (item: RecentItem, favorite: Bool)? = switch found.3 {
        case .artist: artists.first.map { (.artist($0), $0.isFavorite) }
        case .album: albums.first.map { (.album($0), $0.isFavorite) }
        case .song: songs.first.map { (.song($0), $0.isFavorite) }
        default: nil
        }
        let shownTop = top.flatMap { !favoritesOnly || $0.favorite ? $0.item : nil }
        var topSongs: [SongRow] = []
        if case .album(let album) = shownTop { topSongs = albumSongsNow(id: album.id) }
        if favoritesOnly {
            topSongs = topSongs.filter(\.isFavorite)
            artists = artists.filter(\.isFavorite)
            albums = albums.filter(\.isFavorite)
            songs = songs.filter(\.isFavorite)
        } else if !found.4.isEmpty {
            let rows = Dictionary(playlistRows().map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            playlists = found.4.compactMap { id in
                guard var row = rows[id] else { return nil }
                row.collage = playlistCollage[id] ?? row.collage
                return row
            }
        }
        switch sort {
        case .name:
            albums = foldedOrder(albums, by: \.name)
            playlists = foldedOrder(playlists, by: \.name)
        case .year: albums.sort { ($0.year ?? 0) > ($1.year ?? 0) }
        case .relevance: break
        }
        return SearchResults(top: shownTop, topSongs: topSongs, artists: artists, albums: limit == nil ? Array(albums.prefix(Int(shelfCount.searchAlbums))) : albums, songs: songs, playlists: playlists, full: full)
    }


    // MARK: Smart playlists

    func smartRulesProblem(name: String, criteria: String) -> String? {
        guard core != nil else { return L("Saving needs the server.") }
        return NaviaCoreFFI.smartRulesProblem(name: name, criteria: criteria).map { L($0) }
    }

    func saveSmartPlaylist(id: String?, name: String, criteria: String) async -> Result<String, SmartSaveFailure> {
        guard let core else { return .failure(SmartSaveFailure(message: L("Saving needs the server."))) }
        let result: SmartSaveResult
        do { result = try await core.saveSmartPlaylist(id: id, name: name, criteria: criteria) } catch { return .failure(SmartSaveFailure(message: L("Couldn't save the playlist. {problem}", ["problem": error.localizedDescription]))) }
        if let problem = result.problem { return .failure(SmartSaveFailure(message: L(problem))) }
        // The rules as the server stored them. The core stores the evaluated songs.
        if let saved = result.id, let rules = result.rules { memo["rules:\(saved)"] = rules }
        playlistChanged()
        return .success(result.id ?? id ?? "")
    }

    func smartRulesJSON(playlistID: String) -> String? {
        // Test runs never read rules, since that logs in, except for a playlist the test made itself.
        guard let core, !isTestRun || ProcessInfo.processInfo.environment["NAVIA_TEST_PLAYLIST"] == playlistID else { return nil }
        let text = memoizedRemote("rules:\(playlistID)", fallback: "") { ((try? await core.playlistRules(id: playlistID)) ?? nil) ?? "" }
        return text.isEmpty ? nil : text
    }

    func smartPreview(editor: NaviaSmartEditor, maxRows: Int) async -> (preview: SmartPreviewResult, songs: [SongRow]) {
        guard let core else { return (SmartPreviewResult(rowids: [], matched: 0, sampled: 0, unchecked: [], checkable: false, sortUnchecked: []), []) }
        let result: (SmartPreviewResult, [SongRow]) = await Task.detached(priority: .userInitiated) {
            let preview = editor.previewLibrary(core: core, max: UInt32(maxRows))
            return (preview, core.songsByRowid(rowids: preview.rowids).map { SongRow(core: $0) })
        }.value
        return (result.0, result.1.map { collection.apply($0) })
    }

    // MARK: Downloads and radio

    @ObservationIgnored private var noRadio = Set<String>()
    private(set) var downloadProgressByID: [String: Double] = [:]

    func recommender(forPlaylist id: String) -> (() async -> [SongRow])? {
        guard let core else { return nil }
        let recommender = core.makeRecommender(playlistId: id)
        return { [collection] in await recommender.nextBatch().map { collection.apply(SongRow(core: $0)) } }
    }

    /// Similar songs from the core, without the song or its other versions, then the same artists' songs.
    /// Read-only, so test runs may ask too.
    func radioSongs(after song: SongRow) async -> [SongRow] {
        guard let core else { return [] }
        #if DEBUG
        if isTestRun, UserDefaults.standard.integer(forKey: "naviaTestRadioMs") > 0 {
            try? await Task.sleep(for: .milliseconds(UserDefaults.standard.integer(forKey: "naviaTestRadioMs")))
            return core.albumSongs(albumId: song.albumID).map { SongRow(core: $0) }.filter { $0.id != song.id }.prefix(5).map { collection.apply($0) }
        }
        #endif
        let rows = await core.radioSongs(songId: song.id).map { collection.apply(SongRow(core: $0)) }
        if rows.isEmpty { noRadio.insert(song.id) }
        return rows
    }

    func artistRadio(for artist: ArtistRow) async -> [SongRow] {
        guard let core, !isTestRun else { return [] }
        return await core.artistRadio(artistId: artist.id, artistName: artist.name).map { collection.apply(SongRow(core: $0)) }
    }

    func knownNoRadio(_ song: SongRow) -> Bool { noRadio.contains(song.id) }

    /// Only a finished file counts as downloaded.
    func refreshDownloads() {
        guard let core else { return }
        let collection = collection
        Task.detached(priority: .utility) {
            let done = core.downloadedSongIds()
            await MainActor.run { collection.replaceDownloads(Set(done)) }
        }
    }

    func onDownloadEvent(_ event: DownloadEventRow) {
        switch event {
        case .progress(let id, let done, let total):
            let fraction = total.map { $0 > 0 ? Double(done) / Double($0) : 0 } ?? 0
            downloadProgressByID[id] = max(fraction, downloadProgressByID[id] ?? 0)
        case .finished(let id, _):
            downloadProgressByID[id] = nil
            collection.setDownloaded([id], true)
        case .failed(let id, let message):
            downloadProgressByID[id] = nil
            collection.refreshRows()
            Log.library.error("download failed: \(message, privacy: .public)")
        case .removed(let id):
            downloadProgressByID[id] = nil
            collection.setDownloaded([id], false)
        }
    }

    // MARK: Favorites

    /// Stars change on the server, so they wait while offline. Explains why instead of doing nothing.
    private func starsAvailable() -> Bool {
        guard favoritesOn else { return false }
        guard isOffline else { return true }
        onNotice?(L("Favorites need the server. Try again when you're back online."))
        return false
    }

    func toggleFavorite(album id: String) {
        guard starsAvailable() else { return }
        collection.toggleFavorite(album: id)
        noteLocalStar("album:\(id)", collection.favoriteAlbums.contains(id))
        core?.sendStar(table: .album, id: id, on: collection.favoriteAlbums.contains(id))
    }

    func toggleFavorite(artist id: String) {
        guard starsAvailable() else { return }
        collection.toggleFavorite(artist: id)
        noteLocalStar("artist:\(id)", collection.favoriteArtists.contains(id))
        core?.sendStar(table: .artist, id: id, on: collection.favoriteArtists.contains(id))
    }

    private func toggleStar(song id: String) {
        guard starsAvailable() else { return }
        collection.toggleFavorite(song: id)
        noteLocalStar("song:\(id)", collection.favoriteSongs.contains(id))
        core?.sendStar(table: .song, id: id, on: collection.favoriteSongs.contains(id))
    }

    func toggleFavorite(song: SongRow) { toggleStar(song: song.id) }
    func isFavorite(song: SongRow) -> Bool { collection.favoriteSongs.contains(song.id) }
    func isDownloaded(song: SongRow) -> Bool { collection.downloadedSongs.contains(song.id) }
    func playsOffline(song: SongRow) -> Bool {
        isDownloaded(song: song) || cachedSongs.contains(song.id) || core?.isSongCached(id: song.id) == true
    }
    func downloadProgress(song: SongRow) -> Double? { downloadProgressByID[song.id] }
    func setDownloaded(songs: [SongRow], _ downloaded: Bool) {
        guard let core else { return }
        let ids = songs.map(\.id)
        if downloaded {
            let fresh = ids.filter { !collection.downloadedSongs.contains($0) }
            for id in fresh where downloadProgressByID[id] == nil { downloadProgressByID[id] = 0 }
            collection.refreshRows()
            Task.detached(priority: .utility) { _ = core.downloadSongs(ids: fresh) }
        } else {
            for id in ids { downloadProgressByID[id] = nil }
            collection.setDownloaded(ids, false)
            Task.detached(priority: .utility) { core.cancelDownloads(ids: ids); core.removeDownloads(ids: ids) }
        }
    }
    func savePlaylistOrder(id: String, expected: [String], order: [String]) async -> PlaylistEdit {
        guard let core else { return .failed(L("Test and read-only runs can't change playlists.")) }
        let result: PlaylistEditResult
        do { result = try await core.savePlaylistOrder(id: id, expected: expected, order: order) } catch {
            return .failed(L("Couldn't save the new order: {error}", ["error": error.localizedDescription]))
        }
        return edited(id, result, changed: L("This playlist changed on the server. Showing the latest order."), failed: { L("Couldn't save the new order: {error}", ["error": $0]) })
    }

    func playlistTargets() -> [PlaylistRef] {
        guard let core else { return [] }
        return core.playlistTargets().map { PlaylistRef(id: $0.id, name: $0.name) }
    }

    func addToPlaylist(id: String, songs: [SongRow]) async -> PlaylistEdit {
        guard let core else { return .failed(L("Playlists can't be changed without the server.")) }
        let name = playlist(id: id)?.name ?? ""
        let result: PlaylistEditResult
        do { result = try await core.addToPlaylist(id: id, songIds: songs.map(\.id)) } catch {
            return .failed(L("Couldn't add to {name}: {error}", ["name": name, "error": error.localizedDescription]))
        }
        playlistChanged()
        return edited(id, result, changed: "", failed: { L("Couldn't add to {name}: {error}", ["name": name, "error": $0]) })
    }

    func insertIntoPlaylist(id: String, expected: [String], songs: [SongRow], at: Int) async -> PlaylistEdit {
        guard let core else { return .failed(L("Playlists can't be changed without the server.")) }
        let name = playlist(id: id)?.name ?? ""
        let result: PlaylistEditResult
        do { result = try await core.insertIntoPlaylist(id: id, expected: expected, songIds: songs.map(\.id), at: UInt32(max(0, at))) } catch {
            return .failed(L("Couldn't add to {name}: {error}", ["name": name, "error": error.localizedDescription]))
        }
        playlistChanged()
        return edited(id, result, changed: L("This playlist changed on the server, so nothing was added. Showing the latest songs."), failed: { L("Couldn't add to {name}: {error}", ["name": name, "error": $0]) })
    }

    func alreadyInPlaylist(id: String, songs: [SongRow]) -> Set<String> {
        guard let core else { return [] }
        return Set(core.alreadyInPlaylist(id: id, songIds: songs.map(\.id)))
    }

    func removeFromPlaylist(id: String, expected: [String], places: [Int]) async -> PlaylistEdit {
        guard let core else { return .failed(L("Playlists can't be changed without the server.")) }
        let name = playlist(id: id)?.name ?? ""
        let result: PlaylistEditResult
        do { result = try await core.removeFromPlaylist(id: id, expected: expected, indexes: places.map { UInt32($0) }) } catch {
            return .failed(L("Couldn't remove from {name}: {error}", ["name": name, "error": error.localizedDescription]))
        }
        playlistChanged()
        return edited(id, result, changed: L("This playlist changed on the server, so nothing was removed. Showing the latest songs."), failed: { L("Couldn't remove from {name}: {error}", ["name": name, "error": $0]) })
    }

    /// The stored playlist changed, so lists and pages read it again.
    private func playlistChanged() {
        refreshMemo("playlists")
        scheduleBump()
    }

    private func edited(_ id: String, _ result: PlaylistEditResult, changed: String, failed: (String) -> String) -> PlaylistEdit {
        if case .saved = result { spotify?.edited(id) }
        return switch result {
        case .saved: .saved
        case .writesDisabled: .failed(L("Test and read-only runs can't change playlists."))
        case .readOnly: .failed(L("This playlist can't be changed."))
        case .changed: .changed(changed)
        case .failed(let message): .failed(failed(message))
        }
    }

    func storedPlaylistSongs(id: String) async -> [SongRow]? {
        guard let core else { return nil }
        return await Task.detached(priority: .userInitiated) { core.playlistSongs(id: id).map { SongRow(core: $0) } }.value
    }

    func createPlaylist(name: String, songs: [SongRow]) async throws -> String? {
        guard let core else { throw CoreCreateError.noServer }
        let created = songs.isEmpty ? try await core.createPlaylist(name: name) : try await core.createPlaylistWith(name: name, songIds: songs.map(\.id))
        if let problem = created.problem { throw CoreCreateError.failed(problem) }
        refreshMemo("playlists")
        scheduleBump()
        return created.id
    }

    var canChangePlaylistImages: Bool { core?.canChangePlaylistImages() ?? false }
    var canSaveSmartPlaylists: Bool { core?.canSaveSmartPlaylists() ?? true }
    var starRatingsOff: Bool { core?.starRatingsOff() ?? false }

    func setPlaylistImage(id: String, path: String) async -> String? {
        guard let core else { return L("Changing a cover needs the server.") }
        let problem = await Self.problem { try await core.setPlaylistImage(id: id, path: path) }
        refreshMemo("playlists")
        scheduleBump()
        return problem
    }

    func updatePlaylistDetails(id: String, name: String?, comment: String?, isPublic: Bool?) async -> String? {
        guard let core else { return L("Editing a playlist needs the server.") }
        let problem: String?
        do { problem = try await core.updatePlaylistDetails(id: id, name: name, comment: comment, public: isPublic) } catch { problem = "\(error)" }
        refreshMemo("playlists")
        scheduleBump()
        return problem.map(Self.detailsProblem)
    }

    func retitlePlaylistCover(id: String) async -> String? {
        guard let core else { return nil }
        let problem: String?
        do { problem = try await core.retitlePlaylistCover(id: id) } catch { problem = "\(error)" }
        refreshMemo("playlists")
        scheduleBump()
        return problem
    }

    func playlistSongsNow(id: String) -> [SongRow] { core?.playlistSongs(id: id).map { SongRow(core: $0) } ?? [] }
    func albumSongsNow(id: String) -> [SongRow] { core?.albumSongs(albumId: id).map { collection.apply(SongRow(core: $0)) } ?? [] }

    func playlistSongsToPlay(id: String) async -> [SongRow] {
        guard let core else { return [] }
        let songs: [SongRow] = await Task.detached(priority: .userInitiated) {
            let stored = core.playlistSongs(id: id)
            if !stored.isEmpty { return stored.map { SongRow(core: $0) } }
            _ = try? await core.refreshPlaylist(id: id)
            return core.playlistSongs(id: id).map { SongRow(core: $0) }
        }.value
        return ExternalMedia.shared.visible(songs)
    }

    func deletePlaylist(id: String) async -> String? {
        guard let core else { return L("Deleting a playlist needs the server.") }
        let problem: String?
        do { problem = try await core.deletePlaylist(id: id) } catch { problem = "\(error)" }
        refreshMemo("playlists")
        scheduleBump()
        guard let problem else { return nil }
        if problem.hasPrefix("Test and read-only") { return L("Test and read-only runs can't change playlists.") }
        let prefix = "The server didn't delete it: "
        return problem.hasPrefix(prefix) ? L("The server didn't delete it: {error}", ["error": String(problem.dropFirst(prefix.count))]) : problem
    }

    /// The core's English reasons, in the user's language.
    private static func detailsProblem(_ text: String) -> String {
        if text.hasPrefix("Test and read-only") { return L("Test and read-only runs can't change playlists.") }
        let prefix = "The server didn't save the change: "
        if text.hasPrefix(prefix) { return L("The server didn't save the change: {error}", ["error": String(text.dropFirst(prefix.count))]) }
        return text
    }

    func removePlaylistImage(id: String) async -> String? {
        guard let core else { return L("Changing a cover needs the server.") }
        let problem = await Self.problem { try await core.removePlaylistImage(id: id) }
        refreshMemo("playlists")
        scheduleBump()
        return problem
    }

    private static func problem(_ change: () async throws -> PlaylistImageResult) async -> String? {
        do { return try await change().problem } catch { return "\(error)" }
    }
}

nonisolated enum CoreCreateError: LocalizedError {
    case noServer, failed(String)
    var errorDescription: String? {
        switch self {
        case .noServer: L("Creating a playlist needs the server.")
        case .failed(let message): message
        }
    }
}

nonisolated struct CoreGenre: Sendable {
    let name: String
    let songs: Int
}

nonisolated struct CoreRanked: Sendable {
    let artist: ArtistRow
    let plays: Int
    let ownAlbums: Int
}

nonisolated struct CoreArtistInfo: Sendable {
    let biography: String
    let similar: [String]
}

extension DiscographySection {
    nonisolated init(_ section: ReleaseSection) {
        switch section {
        case .albums: self = .albums
        case .singlesAndEps: self = .singlesAndEPs
        case .compilations: self = .compilations
        case .appearsOn: self = .appearsOn
        }
    }
}
