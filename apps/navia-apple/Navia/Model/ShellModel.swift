import AppKit
import NaviaCoreFFI
import Observation
import SwiftUI

enum DiscoverTab: String {
    case forYou = "for-you", new, radio
}

enum Route: Equatable, Hashable {
    /// Search with nothing typed yet. `genres` is the same page reached from the sidebar's Genres row.
    case browse(genres: Bool = false)
    case search(String)
    case home
    case discover(DiscoverTab)
    case albums(AlbumScope)
    case album(String)
    case artists
    case artist(String)
    /// an artist's full Top Songs list.
    case artistTop(String)
    case songs(genre: String?)
    case liked
    case playlists
    case playlist(String)
    case publicPlaylist(String)
    case settings
    case equalizer
    case downloads
    case cachedSongs
    case shares
    case smartEditor(String?)
    case mix(String)
    /// Deezer's album id.
    case upcoming(UInt64)

    var isLongList: Bool {
        switch self {
        case .albums, .artists, .songs, .liked, .playlists, .discover: true
        default: false
        }
    }

    init(startName: String?) {
        guard let start = startName, !start.isEmpty else { self = .home; return }
        let parts = start.split(separator: ":", maxSplits: 1).map(String.init)
        let value = parts.count > 1 ? parts[1] : nil
        switch parts[0] {
        case "home": self = .home
        case "browse": self = .browse()
        case "genres": self = .browse(genres: true)
        case "search": self = .search(value ?? "")
        case "discover": self = .discover(DiscoverTab(rawValue: value ?? "") ?? .forYou)
        case "albums":
            switch value {
            // `albums:<artist id>[:singles|compilations|appears|all]` is one section of an artist's albums, or all of them.
            case let value?:
                let pieces = value.split(separator: ":", maxSplits: 1).map(String.init)
                let section: DiscographySection? = switch pieces.count > 1 ? pieces[1] : "" {
                case "singles": .singlesAndEPs
                case "compilations": .compilations
                case "appears": .appearsOn
                case "all": nil
                default: .albums
                }
                self = .albums(.artist(pieces[0], section))
            default: self = .albums(.all)
            }
        case "album": self = .album(value ?? "")
        case "artists": self = .artists
        case "artist": self = .artist(value ?? "")
        case "artist-top": self = .artistTop(value ?? "")
        case "songs": self = .songs(genre: value)
        case "liked": self = .liked
        case "playlists": self = .playlists
        case "playlist": self = .playlist(value ?? "sample")
        case "public-playlist": self = .publicPlaylist(value ?? "")
        case "settings": self = .settings
        case "equalizer": self = .equalizer
        case "downloads": self = .downloads
        case "cached": self = .cachedSongs
        case "shares": self = .shares
        case "smart": self = .smartEditor(value)
        case "mix": self = .mix(value ?? "")
        case "upcoming": self = .upcoming(UInt64(value ?? "") ?? 0)
        default: self = .home
        }
    }

    /// The page, ignoring its parameters. A page keeps its state while only the parameters change.
    var pageKey: String {
        switch self {
        case .browse(genres: true): "genres"
        case .browse, .search: "search"
        case .home: "home"
        case .discover: "discover"
        case .albums(let scope): "albums-\(scope)"
        case .album(let id): "album-\(id)"
        case .artists: "artists"
        case .artist(let id): "artist-\(id)"
        case .artistTop(let id): "artist-top-\(id)"
        case .songs(let genre): "songs-\(genre ?? "")"
        case .liked: "liked"
        case .playlists: "playlists"
        case .playlist(let id): "playlist-\(id)"
        case .publicPlaylist(let id): "public-playlist-\(id)"
        case .settings: "settings"
        case .equalizer: "equalizer"
        case .downloads: "downloads"
        case .cachedSongs: "cached"
        case .shares: "shares"
        case .smartEditor(let id): "smart-\(id ?? "")"
        case .mix(let id): "mix-\(id)"
        case .upcoming(let id): "upcoming-\(id)"
        }
    }
}

enum BetweenSongs: String { case gapless, crossfade, smart, mix }

enum PlayerMode: String { case dock, bar }
enum MiniLine: String { case lyrics, album }
enum IslandFullScreen: String { case hide, hover }

/// The display with the camera, all displays, the one with the menu bar, or one display by its id, remembered with
/// its name for while it's away.
enum IslandDisplay: Equatable {
    case automatic, all, main
    case one(id: String, name: String)

    init(key: String?) {
        switch key {
        case "all": self = .all
        case "main": self = .main
        case let key? where key.hasPrefix("one:"):
            let rest = key.dropFirst(4)
            let parts = rest.split(separator: "|", maxSplits: 1).map(String.init)
            self = parts.count == 2 ? .one(id: parts[0], name: parts[1]) : .automatic
        default: self = .automatic
        }
    }

    /// The choice without the remembered name.
    var id: String {
        switch self {
        case .automatic: "automatic"
        case .all: "all"
        case .main: "main"
        case let .one(id, _): "one:\(id)"
        }
    }

    var key: String {
        switch self {
        case .automatic: "automatic"
        case .all: "all"
        case .main: "main"
        case let .one(id, name): "one:\(id)|\(name)"
        }
    }
}
enum LyricSweep: String { case off, words, all }
enum TopNav: String { case always, auto, off }
enum PlayerView: String { case lyrics, artwork, queue }

enum ScrobbleChoice: String {
    case off, server, listenBrainz = "listenbrainz"

    var coreMode: NaviaCoreFFI.ScrobbleMode {
        switch self {
        case .off: .off
        case .server: .server
        case .listenBrainz: .listenBrainz
        }
    }

    var reportingMode: ScrobbleChoice { CoreLogin.reportOverride && self == .off ? .server : self }
    var reportingOn: Bool { !CoreMode.useSample && (CoreLogin.reportOverride || (self != .off && !CoreMode.isTestRun)) }
}

@Observable final class ShellModel {
    /// The signed-in account's models. They change on sign-in, sign-out and server change, and `sessionEpoch` then
    /// rebuilds every page.
    private(set) var library: any LibraryViewModel
    private(set) var songs: any SongsViewModel
    private(set) var player: any PlayerViewModel
    private(set) var sessionEpoch = 0
    /// nil for sample data or before sign-in.
    private(set) var activeLogin: CoreLogin?
    /// replaces the whole shell while it shows.
    private(set) var connect: ConnectModel?
    private(set) var confirmation: ConfirmRequest?
    private(set) var newPlaylistOpen = false
    /// Rules from Save as Smart Playlist, in Navidrome's JSON, with a note on what didn't carry over.
    var smartPrefill: (rules: String, dropped: String?)?
    private(set) var shareRequest: ShareRequest?
    private(set) var info: InfoTarget?
    private(set) var about: AboutSubject?
    private(set) var stopDownload: StopDownloadRequest?
    /// Adding songs a playlist already holds asks first.
    private(set) var duplicates: DuplicatesRequest?
    let songDrag = SongDragModel()
    let duetLight = DuetLight()
    @ObservationIgnored var selectedSong: SongRow?
    /// From Add to Playlist. The new playlist gets these songs and this name, and the page stays put.
    private(set) var newPlaylistSeed: (songs: [SongRow], name: String)?
    /// check runs: the cover slot New Playlist or Edit Details opens on.
    var coverSlotSeed: Int?
    /// check runs: a bump presses the dialog's Create or Save, since a sent click takes the focus.
    var dialogSubmit = 0
    /// rules (Navidrome's JSON) to save as a new smart playlist of the user's own.
    private(set) var smartSaveAs: String?
    let theme = Theme()
    let equalizer = EqualizerStore()
    let popups = PopupCenter()

    private(set) var route: Route {
        didSet {
            tellHome()
            ArtworkLoader.shared.trimRows()
            MemoryRelief.pageChanged(bigPageClosed: oldValue.isLongList && route != oldValue)
        }
    }
    /// counts page changes, which way the last one went (1 forward, -1 Back), when, and whether it was a switch between
    /// the sidebar's pages (`go(_:switching:)`), for the page's entrance.
    private(set) var pageEntry: (count: Int, direction: CGFloat, since: Date, switched: Bool) = (0, 1, Date(), false)
    @ObservationIgnored private var backStack: [HistoryStep] = []
    @ObservationIgnored private var forwardStack: [HistoryStep] = []
    private(set) var pageMemory = PageMemory()
    private(set) var canGoBack = false
    private(set) var canGoForward = false

    var sidebarPreferred: Bool { didSet { UserDefaults.standard.set(sidebarPreferred, forKey: "sidebarOpen") } }
    var drawerOpen = false
    var playerMode: PlayerMode { didSet { UserDefaults.standard.set(playerMode.rawValue, forKey: "playerMode") } }
    var compactRows = false

    var playerView: PlayerView { didSet { UserDefaults.standard.set(playerView.rawValue, forKey: "playerView") } }
    var expanded = false
    private(set) var roundupStory: RoundupStory?
    @ObservationIgnored private var roundupResumes = false
    @ObservationIgnored private var roundupOpening: Task<Void, Never>?
    /// show what's left of the song instead of its length; a click on the times switches it.
    var timeShowsRemaining = UserDefaults.standard.bool(forKey: "timeShowsRemaining") {
        didSet { UserDefaults.standard.set(timeShowsRemaining, forKey: "timeShowsRemaining") }
    }
    /// nothing animates while the window is live-resized.
    var liveResizing = false
    var titleAreaH: CGFloat = 0
    var windowButtonsMidY: CGFloat = 0
    var chromeRowH: CGFloat { inFullScreen || windowButtonsMidY <= 0 ? T.topbarH : windowButtonsMidY * 2 }
    @ObservationIgnored var pageLeading: CGFloat = 0
    var sidebarFits = true
    var sidebarShown: Bool { sidebarFits ? sidebarPreferred : drawerOpen }
    var topNav: TopNav { didSet { UserDefaults.standard.set(topNav.rawValue, forKey: "topNav") } }
    var topPillShown: Bool {
        switch topNav {
        case .always: true
        case .auto: !sidebarShown
        case .off: false
        }
    }

    func toggleSidebar() {
        if sidebarFits { sidebarPreferred.toggle() } else { drawerOpen.toggle() }
    }

    /// grows it out of the player and back.
    func setExpanded(_ on: Bool) {
        guard on != expanded, on == false || player.current != nil else { return }
        withAnimation(ExpandClip.animation) { expanded = on }
    }

    /// lyricists, or composers when it has none; nil when the server credits neither.
    func writers(of songID: String) -> String? {
        guard let core = (library as? CoreLibraryModel)?.core, let song = core.songDetails(id: songID) else { return nil }
        for role in ["lyricist", "composer"] {
            let names = song.credits.filter { $0.role == role }.flatMap(\.names).map(\.name).filter { !$0.isEmpty }
            if !names.isEmpty { return names.joined(separator: ", ") }
        }
        return nil
    }

    /// set by `RootView`.
    var dockFits = true
    var playerViewShown: Bool { expanded || (playerMode == .dock && dockFits) }

    /// shows the view (docking the player, or full screen when too narrow), or goes back to artwork if already showing.
    func togglePlayerView(_ view: PlayerView) {
        if playerViewShown && shownPlayerView == view { playerView = .artwork; return }
        playerView = view
        guard !playerViewShown else { return }
        if dockFits { playerMode = .dock } else { setExpanded(true) }
    }
    /// A song without lyrics shows artwork without changing the saved view. lyrics stays while a new song's lyrics load,
    /// since core rows only learn they have lyrics once they arrive.
    var shownPlayerView: PlayerView {
        playerView == .lyrics && (!player.mayHaveLyrics || player.station != nil) ? .artwork : playerView
    }


    /// The saved dock width, in token pixels.
    var dockWidthSaved: CGFloat { didSet { UserDefaults.standard.set(Double(dockWidthSaved), forKey: "dockWidth") } }
    /// The width while dragging, or nil. Saving and other expensive work wait for the end of the drag.
    var dockDragWidth: CGFloat?
    /// before the room rules are applied.
    var dockTokenWidth: CGFloat { dockDragWidth ?? dockWidthSaved }

    var language: String {
        didSet {
            setLanguage(language)
            UserDefaults.standard.set(language, forKey: "language")
        }
    }

    private static func migrateInterfaceSize(_ defaults: UserDefaults) {
        guard !defaults.bool(forKey: "interfaceSizeRebased") else { return }
        if defaults.object(forKey: "interfaceSize") as? Int == 95 { defaults.set(100, forKey: "interfaceSize") }
        defaults.set(true, forKey: "interfaceSizeRebased")
    }

    private static func migrateLyricSweep(_ defaults: UserDefaults) {
        guard !defaults.bool(forKey: "lyricSweepMigrated") else { return }
        defaults.set(LyricSweep.words.rawValue, forKey: "lyricSweep")
        defaults.set(true, forKey: "lyricSweepMigrated")
    }

    var interfaceSize: Int {
        didSet {
            T.zoom = CGFloat(interfaceSize) / 100
            UserDefaults.standard.set(interfaceSize, forKey: "interfaceSize")
        }
    }

    var lyricBlur: Bool { didSet { UserDefaults.standard.set(lyricBlur, forKey: "lyricBlur") } }
    /// glow, word lift, springy line moves, gap bars and the previous line's peek; neither the sweep nor the backing line.
    var lyricEffects: Bool { didSet { UserDefaults.standard.set(lyricEffects, forKey: "lyricEffects") } }
    var lyricSweep: LyricSweep { didSet { UserDefaults.standard.set(lyricSweep.rawValue, forKey: "lyricSweep") } }
    var lyricSweepOn: Bool { lyricEffects && lyricSweep != .off }
    var lyricPaceOn: Bool { lyricEffects && lyricSweep == .all }
    /// off, bracketed backing vocals stay inline, as written.
    var backingVocalsLine: Bool { didSet { UserDefaults.standard.set(backingVocalsLine, forKey: "backingVocalsLine") } }
    var lyricLayer: LyricLayer? { didSet { UserDefaults.standard.set(lyricLayer?.key ?? "off", forKey: "lyricLayer") } }
    var lyricLayerLast: LyricLayer? { didSet { UserDefaults.standard.set(lyricLayerLast?.key, forKey: "lyricLayerLast") } }

    func shownLyricLayer(in layers: [LyricLayer]) -> LyricLayer? {
        guard let chosen = lyricLayer, !layers.isEmpty else { return nil }
        return layers.contains(chosen) ? chosen : defaultLyricLayer(in: layers)
    }

    func defaultLyricLayer(in layers: [LyricLayer]) -> LyricLayer? {
        layers.first { $0.kind == .translation && $0.language == currentLanguage() } ?? layers.first
    }

    func toggleLyricLayer(_ layers: [LyricLayer]) {
        withAnimation(T.toggle) {
            lyricLayer = shownLyricLayer(in: layers) != nil ? nil : lyricLayerLast.flatMap { layers.contains($0) ? $0 : nil } ?? defaultLyricLayer(in: layers)
        }
    }

    func chooseLyricLayer(_ layer: LyricLayer?) {
        withAnimation(T.toggle) {
            lyricLayer = layer
            if let layer { lyricLayerLast = layer }
        }
    }

    var betweenSongs: BetweenSongs {
        didSet {
            UserDefaults.standard.set(betweenSongs.rawValue, forKey: "betweenSongs")
            applyCrossfade()
        }
    }
    var crossfadeSeconds: Int {
        didSet {
            UserDefaults.standard.set(crossfadeSeconds, forKey: "crossfadeSeconds")
            applyCrossfade()
        }
    }

    /// Crossfade and Smart both fade. Smart plays a song that continues the album gapless.
    private var crossfadeMs: Int { betweenSongs == .gapless ? 0 : crossfadeSeconds * 1000 }
    private func applyCrossfade() { player.setCrossfade(ms: crossfadeMs, smart: betweenSongs == .smart || betweenSongs == .mix, mix: betweenSongs == .mix) }

    /// nil for the system default.
    var outputDevice: String? {
        didSet {
            UserDefaults.standard.set(outputDevice, forKey: "outputDevice")
            player.setOutputDevice(outputDevice)
            airplay.outputChanged(outputDevice)
            applyEqualizer()
        }
    }
    var airplay: AirPlayModel { .shared }
    /// The system's outputs, loaded when Settings, the Equalizer or an Output button first shows.
    private(set) var outputOptions: [(id: String, name: String)] = []
    @ObservationIgnored private var outputsLoaded = false
    @ObservationIgnored private var outputsLoading = false
    /// a change that came while the list was being read, so it's read once more.
    @ObservationIgnored private var outputsChanged = false
    /// rereads the list as devices come and go, so the equalizer follows the output that plays.
    @ObservationIgnored private var outputWatch: OutputDevicesWatch?

    /// `refresh` reads the list again, for a device plugged in since.
    func loadOutputs(refresh: Bool = false) {
        if outputsLoading, refresh { outputsChanged = true }
        guard !outputsLoading, refresh || !outputsLoaded else { return }
        outputsLoading = true
        let sample = CoreMode.useSample
        Task.detached(priority: .utility) { [weak self] in
            let list: [(id: String, name: String)] = sample ? [(id: "speakers", name: "Sample speakers"), (id: "headphones", name: "Sample headphones")] : PlaybackHelpers.systemOutputs()
            await MainActor.run {
                self?.outputsLoading = false
                self?.outputsLoaded = true
                self?.outputOptions = list
                if !sample { self?.equalizer.noteOutputs(Dictionary(list.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })) }
                self?.applyEqualizer()
                if self?.outputsChanged == true {
                    self?.outputsChanged = false
                    self?.loadOutputs(refresh: true)
                }
            }
        }
    }

    /// The Output menu in the dock and bar. This Mac's outputs come first, then the AirPlay receivers.
    func outputMenu() -> [MenuEntry] {
        let onAirPlay = airplay.activeID != nil
        var entries = [MenuEntry(title: L("System default"), checked: !onAirPlay && outputDevice == nil) { [weak self] in self?.outputDevice = nil }]
        entries += outputOptions.map { option in
            MenuEntry(title: option.name, checked: !onAirPlay && outputDevice == option.id) { [weak self] in self?.outputDevice = option.id }
        }
        entries.append(.divider)
        entries.append(MenuEntry(title: L("AirPlay"), isHeader: true))
        let receivers = airplay.receivers.sorted { a, b in
            let rank = { (r: AirPlayModel.Receiver) in r.support != .ready ? 2 : r.found ? 0 : 1 }
            return rank(a) != rank(b) ? rank(a) < rank(b) : a.name.localizedStandardCompare(b.name) == .orderedAscending
        }
        if receivers.isEmpty {
            entries.append(airplay.searching
                ? MenuEntry(title: L("Looking for AirPlay devices…"), enabled: false)
                : MenuEntry(title: L("No AirPlay devices found"), enabled: false, subtitle: L("Devices on the same network show up here.")))
        }
        for receiver in receivers { entries.append(outputEntry(receiver)) }
        return entries
    }

    private func outputEntry(_ r: AirPlayModel.Receiver) -> MenuEntry {
        let why: String? = switch r.support {
        case .ready: r.found ? nil : L("Not found. It may be asleep.")
        case .restricted: L("Only accepts its owner’s devices")
        case .needsPtp: L("Not supported yet: needs PTP timing")
        case .airplay1: L("Not supported yet: AirPlay 1 only")
        case .password: L("Not supported yet: needs a password")
        }
        if let why { return MenuEntry(title: r.name, enabled: false, reason: why, subtitle: why) }
        let here = airplay.activeID == r.id ? r.state : nil
        let detail = switch here {
        case .connecting: airplay.lost ? L("Reconnecting…") : L("Connecting…")
        case .failed: L("Couldn’t reconnect")
        default: r.needsPin && !r.paired ? L("{model} · Asks for a code once", ["model": r.model]) : r.model
        }
        let airplay = airplay
        return MenuEntry(title: r.name, checked: here == .playing, subtitle: detail.isEmpty ? nil : detail) { airplay.pick(r) }
    }

    func outputLabel(_ id: String) -> String {
        if id == eqOutputDefault { return L("System default") }
        return outputOptions.first { $0.id == id }?.name ?? id
    }

    /// bypass when it's off.
    func applyEqualizer() {
        player.applyEqualizer(equalizer.state.plan(for: playingOutput, sampleMode: CoreMode.useSample))
    }

    func toggleEqualizer() {
        equalizer.updateAndSave { $0.enabled.toggle() }
        applyEqualizer()
    }

    /// on the current output's profile, made first if it has none.
    func toggleReverb() {
        equalizer.updateAndSave { state in
            state.ensureProfile()
            var profile = state.current
            profile.reverb.toggle()
            state.current = profile
        }
        applyEqualizer()
    }

    /// a chosen output that's unplugged plays on the system default, so that's the profile heard.
    private var playingOutput: String {
        guard let device = outputDevice, !outputsLoaded || outputOptions.contains(where: { $0.id == device }) else { return eqOutputDefault }
        return device
    }

    /// A short message over the page. It clears itself, and hovering keeps it.
    private(set) var toast: String?
    /// The toast's single action, such as Undo. Running it closes the toast.
    private(set) var toastAction: ToastAction?
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    @ObservationIgnored private var heldToast = 0

    struct ToastAction {
        let label: String
        let run: @MainActor () -> Void
    }

    func openRoundup(year: Int) {
        guard roundupOpening == nil, roundupStory == nil else { return }
        let library = library
        roundupOpening = Task { [weak self] in
            async let field = RoundupFieldPipeline.make()
            let roundup = await library.loadRoundup(year: year)
            let art = await RoundupStory.loadArt(roundup?.artURLs ?? [])
            let pipeline = await field
            guard let self, !Task.isCancelled else { return }
            self.roundupOpening = nil
            guard let roundup, roundup.cards.count > 1 else { return }
            self.roundupResumes = self.player.isPlaying
            if self.player.isPlaying { self.player.togglePlayPause() }
            let device = self.outputDevice.flatMap { $0.hasPrefix(AirPlayModel.idPrefix) ? nil : $0 }
            let story = RoundupStory(roundup: roundup, art: art, listener: self.activeLogin?.user, field: pipeline, sound: self.player.makeRoundupSound(device: device))
            story.onEnd = { [weak self] in self?.closeRoundup() }
            self.player.takeover = PlaybackTakeover(toggle: { [weak story] in
                                                        if let story { story.setPaused(!story.paused) }
                                                    },
                                                    play: { [weak story] in story?.setPaused(false) },
                                                    pause: { [weak story] in story?.setPaused(true) },
                                                    next: { [weak story] in story?.next() },
                                                    previous: { [weak story] in story?.back() })
            withAnimation(T.easeInOut(T.roundupFade)) { self.roundupStory = story }
        }
    }

    func closeRoundup() {
        player.takeover = nil
        roundupStory?.sound?.stop()
        if roundupResumes, !player.isPlaying { player.togglePlayPause() }
        roundupResumes = false
        withAnimation(T.easeInOut(T.roundupFade)) { roundupStory = nil }
    }

    func showToast(_ text: String) { showToast(text, action: nil) }

    /// A toast with an action stays longer, so there's time to reach its button.
    func showToast(_ text: String, action: ToastAction?) {
        heldToast &+= 1
        toast = text
        toastAction = action
        holdToast(hovered: false)
    }

    func holdToast(hovered: Bool) {
        toastTask?.cancel()
        guard !hovered, toast != nil else { return }
        let seconds = toastAction == nil ? T.toast : T.toastAction
        toastTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            self?.toast = nil
            self?.toastAction = nil
        }
    }

    func runToastAction() {
        guard let action = toastAction else { return }
        toastTask?.cancel()
        toast = nil
        toastAction = nil
        action.run()
    }

    /// Shows a message until `dismissToast` is called with the returned token. A newer message replaces it.
    func holdToast(_ text: String) -> Int {
        toastTask?.cancel()
        heldToast &+= 1
        toast = text
        toastAction = nil
        return heldToast
    }

    func dismissToast(_ token: Int) {
        guard token == heldToast else { return }
        toast = nil
        toastAction = nil
    }

    private(set) var listenAlongAsk: String?
    /// The same confirm for a Spotify friend, by Discord id.
    private(set) var listenAlongFriendAsk: String?
    func askListenAlong(_ user: String) { listenAlongAsk = user }
    func askListenAlongFriend(_ id: String) { listenAlongFriendAsk = id }
    func closeListenAlong() { listenAlongAsk = nil; listenAlongFriendAsk = nil }

    /// Clears the queue at once. Undo puts the songs back at the top of Next in Queue.
    func clearQueued() {
        let songs = player.clearQueued()
        guard !songs.isEmpty else { return }
        showToast(L("Queue cleared"), action: ToastAction(label: L("Undo")) { [weak self] in self?.player.queueSongs(songs, at: 0, queued: true) })
    }

    /// Clears the rest of the list at once. Undo puts it back right after Next in Queue.
    func clearList() {
        let name = player.queueSource?.title
        guard let undo = player.clearList() else { return }
        let text = name.map { L("Cleared {name}", ["name": $0]) } ?? L("Up Next cleared")
        showToast(text, action: ToastAction(label: L("Undo")) { undo() })
    }

    func toggleRecommending(_ kind: NotRecommendedItem, id: String, name: String) {
        guard let list = library.notRecommended else { return }
        if list.contains(kind, id) { return allowRecommending(kind, id: id) }
        Task { [weak self] in
            guard await list.add(kind, id), let self else { return }
            self.player.recommendationsChanged()
            let text = kind == .song ? L("You'll hear less of “{name}”", ["name": name]) : L("You'll hear less of {name}", ["name": name])
            self.showToast(text, action: ToastAction(label: L("Undo")) { [weak self] in self?.allowRecommending(kind, id: id) })
        }
    }

    private(set) var notRecommendedOpen = false
    func openNotRecommended() { notRecommendedOpen = true }
    func closeNotRecommended() { notRecommendedOpen = false }

    private(set) var shortcutsOpen = false
    func openShortcuts() {
        guard connect == nil else { return }
        showMainWindow()
        shortcutsOpen = true
    }
    func closeShortcuts() {
        GlobalKeys.shared.cancel()
        shortcutsOpen = false
    }

    /// in front, from the mini player or another app.
    func showMainWindow() {
        if MiniPlayer.shared.isOpen { MiniPlayer.shared.close() }
        NSApp.unhide(nil)
        MiniPlayer.shared.mainWindow?.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }

    func allowRecommending(_ kind: NotRecommendedItem, id: String) {
        guard let list = library.notRecommended else { return }
        Task { [weak self] in
            if await list.remove(kind, id) { self?.player.recommendationsChanged() }
        }
    }

    var windowTranslucency: Bool { didSet { UserDefaults.standard.set(windowTranslucency, forKey: "windowTranslucency") } }
    /// overrides the saved choice without changing it.
    var systemReduceTransparency = NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency
    var inFullScreen = false

    /// False while the window can't be seen, such as when minimized, covered, on another Space or hidden.
    /// Nothing redraws for position or animates then. Set through `setWindowShown`.
    private(set) var windowShown = true
    /// when the window was last shown, so the lyrics land on the current line instead of gliding to it.
    @ObservationIgnored private(set) var shownAt: CFTimeInterval = 0

    @ObservationIgnored private var releasedWhileHidden = false
    @ObservationIgnored private(set) var hiddenReleases = 0

    func setWindowShown(_ shown: Bool, putAway: Bool = false) {
        if shown != windowShown {
            if shown {
                shownAt = CACurrentMediaTime()
                releasedWhileHidden = false
                HiddenMemory.shared.set(false)
                InAppBackdrops.pause(false, in: MiniPlayer.shared.mainWindow)
            }
            var transaction = Transaction(animation: nil)
            transaction.disablesAnimations = true
            withTransaction(transaction) {
                windowShown = shown
                player.setViewsLive(viewsLive)
            }
        }
        if !shown, putAway, !releasedWhileHidden {
            releasedWhileHidden = true
            releaseHidden()
        }
    }

    private func releaseHidden() {
        hiddenReleases += 1
        ArtworkLoader.shared.clear()
        BannerImages.shared.clear()
        library.releaseHidden()
        player.releaseHidden()
        RowCaches.releaseHidden()
        if !windowShown, !miniPlayerShown { HiddenMemory.shared.set(true) }
        if !windowShown { InAppBackdrops.pause(true, in: MiniPlayer.shared.mainWindow) }
        MemoryRelief.afterRelease()
    }

    var miniOnMinimize: Bool { didSet { UserDefaults.standard.set(miniOnMinimize, forKey: "miniOnMinimize") } }

    var miniLine: MiniLine { didSet { UserDefaults.standard.set(miniLine.rawValue, forKey: "miniLine") } }

    private(set) var miniPlayerShown = false

    func setMiniPlayerShown(_ shown: Bool) {
        guard shown != miniPlayerShown else { return }
        miniPlayerShown = shown
        if shown { HiddenMemory.shared.set(false) }
        player.setViewsLive(viewsLive)
    }

    var islandShown: Bool { didSet { UserDefaults.standard.set(islandShown, forKey: "islandShown") } }
    var islandGlow: Bool { didSet { UserDefaults.standard.set(islandGlow, forKey: "islandGlow") } }
    /// the open island's line follows the lyrics, else it shows the album.
    var islandLyrics: Bool { didSet { UserDefaults.standard.set(islandLyrics, forKey: "islandLyrics") } }
    /// Apple's banners and logos on artist pages, and the albums' motion covers.
    var artistArt: Bool { didSet { UserDefaults.standard.set(artistArt, forKey: "artistArt"); appleArtChanged() } }
    var albumArt: Bool { didSet { UserDefaults.standard.set(albumArt, forKey: "albumArt"); appleArtChanged() } }
    /// the full screen player shows an album's video in its cover's place.
    var expandedVideo: Bool { didSet { UserDefaults.standard.set(expandedVideo, forKey: "expandedVideo") } }
    /// that video shows in its 3:4 version where there is one.
    var expandedVideoTall: Bool { didSet { UserDefaults.standard.set(expandedVideoTall, forKey: "expandedVideoTall") } }

    private func appleArtChanged() {
        setAppleArtSwitches(artists: artistArt, albums: albumArt)
        AppleArt.shared.forgetAll()
    }
    var islandFullScreen: IslandFullScreen { didSet { UserDefaults.standard.set(islandFullScreen.rawValue, forKey: "islandFullScreen") } }
    var islandDisplay: IslandDisplay { didSet { UserDefaults.standard.set(islandDisplay.key, forKey: "islandDisplay") } }
    /// off, the resting island folds to the camera where the front app's menus would sit under it.
    var islandCoversMenus: Bool { didSet { UserDefaults.standard.set(islandCoversMenus, forKey: "islandCoversMenus") } }

    /// While the island is open the player's views stay live for its lyric and progress.
    private(set) var islandOpen = false

    func setIslandOpen(_ open: Bool) {
        guard open != islandOpen else { return }
        islandOpen = open
        player.setViewsLive(viewsLive)
    }

    private var viewsLive: Bool { windowShown || miniPlayerShown || islandOpen }

    /// in full screen there is no desktop behind the window.
    var translucencyActive: Bool { windowTranslucency && !systemReduceTransparency && !inFullScreen }
    /// full screen has no desktop behind it, so the window keeps the plain system color there.
    var systemBackdrop: Bool { !translucencyActive && !inFullScreen }

    private(set) var scrobbleMode: ScrobbleChoice {
        didSet { applyReporting() }
    }

    private static func storedScrobble() -> ScrobbleChoice {
        let defaults = UserDefaults.standard
        let key = AccountPrefs.key("scrobbleChoice")
        let stored = defaults.object(forKey: key)
        let mode: ScrobbleChoice
        if let raw = stored as? String {
            mode = ScrobbleChoice(rawValue: raw) ?? .server
        } else if stored as? Bool == false {
            mode = .off
        } else if let token = (defaults.dictionary(forKey: "listenBrainzTokens") as? [String: String])?[AccountPrefs.current], !token.isEmpty {
            mode = .listenBrainz
        } else {
            mode = .server
        }
        defaults.set(mode.rawValue, forKey: key)
        return mode
    }

    func chooseScrobble(_ mode: ScrobbleChoice) {
        UserDefaults.standard.set(mode.rawValue, forKey: AccountPrefs.key("scrobbleChoice"))
        scrobbleMode = mode
    }
    /// Discord status for this device. Off by default.
    var discordStatus: Bool {
        didSet {
            UserDefaults.standard.set(discordStatus, forKey: "discordStatus")
            player.setDiscordStatus(discordStatus)
        }
    }
    /// An https address Discord can load the server's covers from. Empty by default.
    /// `applyDiscordPublicAddress` hands it over once entered.
    var discordPublicAddress = "" {
        didSet { UserDefaults.standard.set(discordPublicAddress, forKey: "discordPublicAddress") }
    }
    func applyDiscordPublicAddress() { player.setDiscordPublicAddress(discordPublicAddress) }
    /// Where Discord covers come from: "auto" guesses from the server's address, or "server" or "search".
    var discordCoversFrom = "auto" {
        didSet {
            UserDefaults.standard.set(discordCoversFrom, forKey: "discordCoversFrom")
            player.setDiscordCoversFrom(discordCoversFrom)
        }
    }
    /// Whether the server's address counts as public for covers. Nil while the DNS lookup runs.
    private(set) var serverAddressPublic: (url: String, isPublic: Bool?)?
    func checkServerAddressPublic() {
        guard let url = activeLogin?.url, serverAddressPublic?.url != url else { return }
        serverAddressPublic = (url, nil)
        Task.detached(priority: .utility) { [weak self] in
            let isPublic = serverAddressIsPublic(serverUrl: url)
            await MainActor.run {
                guard let self, self.serverAddressPublic?.url == url else { return }
                self.serverAddressPublic = (url, isPublic)
            }
        }
    }
    /// the sync at launch happens either way.
    var backgroundSync: Bool {
        didSet {
            UserDefaults.standard.set(backgroundSync, forKey: "backgroundSync")
            library.setBackgroundSync(backgroundSync)
        }
    }

    private func applyReporting() {
        let core = (library as? CoreLibraryModel)?.core
        core?.setScrobbleMode(mode: scrobbleMode.reportingMode.coreMode)
        library.setReporting(scrobbleMode.reportingOn)
        listenBrainzConnected = false
        if scrobbleMode == .listenBrainz, canUseListenBrainz, let core,
           let token = listenBrainzTokens[AccountPrefs.current], !token.isEmpty {
            core.setListenbrainz(token: token)
            listenBrainzConnected = true
        }
    }

    private(set) var listenBrainzConnected = false
    private(set) var checkingListenBrainz = false

    private var listenBrainzTokens: [String: String] {
        get { UserDefaults.standard.dictionary(forKey: "listenBrainzTokens") as? [String: String] ?? [:] }
        set { UserDefaults.standard.set(newValue, forKey: "listenBrainzTokens") }
    }

    var canUseListenBrainz: Bool {
        !CoreMode.isTestRun && activeLogin != nil && !AccountPrefs.current.isEmpty && (library as? CoreLibraryModel)?.core != nil
    }

    func connectListenBrainz(_ token: String) {
        guard scrobbleMode == .listenBrainz, canUseListenBrainz, !token.isEmpty, !checkingListenBrainz, !listenBrainzConnected,
              let core = (library as? CoreLibraryModel)?.core else { return }
        let account = AccountPrefs.current
        checkingListenBrainz = true
        Task { @MainActor in
            let valid = await Task.detached(priority: .userInitiated) { core.validateListenbrainz(token: token) }.value
            guard core === (library as? CoreLibraryModel)?.core, account == AccountPrefs.current else { return }
            checkingListenBrainz = false
            guard valid else {
                showToast(L("Could not verify or save the ListenBrainz token."))
                return
            }
            listenBrainzTokens[account] = token
            applyReporting()
        }
    }

    func disconnectListenBrainz() {
        guard !CoreMode.isTestRun, !AccountPrefs.current.isEmpty else { return }
        listenBrainzTokens[AccountPrefs.current] = nil
        (library as? CoreLibraryModel)?.core?.setListenbrainz(token: nil)
        listenBrainzConnected = false
    }

    init() {
        AppTimeline.noteStart()
        // The User-Agent carries this build's version, so set it before any core or client exists.
        setAppVersion(version: AppUpdates.versionForAgent)
        AppUpdates.shared.startAutomaticChecks()
        if CoreMode.useSample {
            let library = SampleLibrary()
            self.library = library
            songs = library.allSongs
            player = SamplePlayerModel(library: library)
            scrobbleMode = .off
            activeLogin = nil
        } else {
            let login = CoreLogin.load()
            AccountPrefs.activate(login)
            let scrobble = Self.storedScrobble()
            let library = CoreLibraryModel(login: login, scrobbleMode: scrobble)
            _ = library.quality
            self.library = library
            songs = library.allSongs
            player = CorePlayerModel(library: library)
            scrobbleMode = scrobble
            activeLogin = login
            connect = login == nil ? ConnectModel(mode: .firstRun) : nil
        }
        discordStatus = UserDefaults.standard.bool(forKey: "discordStatus")
        discordPublicAddress = UserDefaults.standard.string(forKey: "discordPublicAddress") ?? ""
        discordCoversFrom = UserDefaults.standard.string(forKey: "discordCoversFrom") ?? "auto"
        backgroundSync = UserDefaults.standard.object(forKey: "backgroundSync") as? Bool ?? true
        let defaults = UserDefaults.standard
        language = defaults.string(forKey: "language") ?? "system"
        setLanguage(defaults.string(forKey: "language") ?? "system")
        route = Route(startName: defaults.string(forKey: "startRoute"))
        sidebarPreferred = defaults.object(forKey: "sidebarOpen") as? Bool ?? true
        topNav = defaults.string(forKey: "topNav").flatMap(TopNav.init(rawValue:)) ?? .auto
        playerMode = defaults.string(forKey: "playerMode").flatMap(PlayerMode.init(rawValue:)) ?? .dock
        playerView = defaults.string(forKey: "playerView").flatMap(PlayerView.init(rawValue:)) ?? .artwork
        dockWidthSaved = min(T.dockMaxW, max(T.dockMinW, CGFloat(defaults.object(forKey: "dockWidth") as? Double ?? T.dockW)))
        windowTranslucency = defaults.object(forKey: "windowTranslucency") != nil ? defaults.bool(forKey: "windowTranslucency") : true
        Self.migrateInterfaceSize(defaults)
        interfaceSize = min(130, max(70, defaults.object(forKey: "interfaceSize") as? Int ?? 100))
        T.zoom = CGFloat(min(130, max(70, defaults.object(forKey: "interfaceSize") as? Int ?? 100))) / 100
        lyricBlur = defaults.object(forKey: "lyricBlur") as? Bool ?? true
        lyricEffects = defaults.object(forKey: "lyricEffects") as? Bool ?? true
        Self.migrateLyricSweep(defaults)
        lyricSweep = switch defaults.object(forKey: "lyricSweep") {
        case let on as Bool: on ? .all : .off
        case let key as String: LyricSweep(rawValue: key) ?? .all
        default: .all
        }
        backingVocalsLine = defaults.object(forKey: "backingVocalsLine") as? Bool ?? true
        lyricLayer = defaults.string(forKey: "lyricLayer").flatMap(LyricLayer.init(key:))
        lyricLayerLast = defaults.string(forKey: "lyricLayerLast").flatMap(LyricLayer.init(key:))
        miniOnMinimize = defaults.bool(forKey: "miniOnMinimize")
        miniLine = defaults.string(forKey: "miniLine").flatMap(MiniLine.init(rawValue:)) ?? .lyrics
        islandShown = defaults.object(forKey: "islandShown") as? Bool ?? true
        islandGlow = defaults.object(forKey: "islandGlow") as? Bool ?? false
        islandLyrics = defaults.object(forKey: "islandLyrics") as? Bool ?? true
        let (artistArt, albumArt) = (defaults.object(forKey: "artistArt") as? Bool ?? true, defaults.object(forKey: "albumArt") as? Bool ?? true)
        self.artistArt = artistArt
        self.albumArt = albumArt
        expandedVideo = defaults.object(forKey: "expandedVideo") as? Bool ?? true
        expandedVideoTall = defaults.bool(forKey: "expandedVideoTall")
        setAppleArtSwitches(artists: artistArt, albums: albumArt)
        islandDisplay = IslandDisplay(key: defaults.string(forKey: "islandDisplay"))
        islandFullScreen = defaults.string(forKey: "islandFullScreen").flatMap(IslandFullScreen.init(rawValue:)) ?? .hide
        islandCoversMenus = defaults.object(forKey: "islandCoversMenus") as? Bool ?? true
        betweenSongs = defaults.string(forKey: "betweenSongs").flatMap(BetweenSongs.init(rawValue:)) ?? .gapless
        crossfadeSeconds = min(12, max(1, defaults.object(forKey: "crossfadeSeconds") as? Int ?? 6))
        outputDevice = defaults.string(forKey: "outputDevice")
        airplay.outputChanged(outputDevice)
        configureAirPlay()
        configureSession()
        tellHome()
        MemoryRelief.onPressure { [weak self] in self?.releaseHidden() }
        // Space plays and pauses everywhere except while typing.
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            // a recording shortcut field takes every key first.
            if GlobalKeys.shared.recording != nil { GlobalKeys.shared.press(event); return nil }
            if let self, self.zoomKey(event) { return nil }
            // ⌥⌘M toggles the mini player outside text fields. It's caught here, before the menus, so AppKit's
            // Minimize All, which has the same keys, never gets it.
            if let self, MiniPlayer.isShortcut(event) {
                if !(event.window?.firstResponder is NSText) { MiniPlayer.shared.toggle(shell: self) }
                return nil
            }
            if event.keyCode == 53, let self, self.confirmation != nil { self.dismissConfirmation(); return nil }
            if event.keyCode == 53, let self, self.newPlaylistOpen { self.closeNewPlaylist(); return nil }
            if event.keyCode == 53, let self, self.playlistImport != nil { self.closeImport(); return nil }
            if event.keyCode == 53, let self, self.airplay.pin != nil { self.airplay.cancelPin(); return nil }
            if event.keyCode == 53, let self, self.shareRequest != nil { self.closeShare(); return nil }
            if event.keyCode == 53, let self, self.info != nil { self.closeInfo(); return nil }
            if event.keyCode == 53, let self, self.about != nil { self.closeAbout(); return nil }
            if event.keyCode == 53, let self, self.stopDownload != nil { self.closeStopDownload(); return nil }
            if event.keyCode == 53, let self, self.duplicates != nil { self.closeDuplicates(); return nil }
            if event.keyCode == 53, let self, self.notRecommendedOpen { self.closeNotRecommended(); return nil }
            if event.keyCode == 53, let self, self.shortcutsOpen { self.closeShortcuts(); return nil }
            if event.keyCode == 53, let self, self.popups.quality != nil { self.popups.closeQuality(unlessPinned: false); return nil }
            // Space and ⌘ arrows are menu shortcuts too; in a text field or on a focused button they stay there.
            if let window = event.window, window.firstResponder is NSText || window.firstResponder is NSButton, NaviaCommands.passesToFocus(event) {
                window.sendEvent(event)
                return nil
            }
            guard event.keyCode == 49, event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
                  !(event.window?.firstResponder is NSText), !(event.window?.firstResponder is NSButton) else { return event }
            self?.player.togglePlayPause()
            return nil
        }
        NSEvent.addLocalMonitorForEvents(matching: [.flagsChanged, .leftMouseDown]) { event in
            let keys = GlobalKeys.shared
            guard keys.recording != nil else { return event }
            if event.type == .flagsChanged { keys.flags(event) } else { keys.click(event) }
            return event
        }
        NotificationCenter.default.addObserver(forName: NSWindow.didResignKeyNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { GlobalKeys.shared.cancel() }
        }
        GlobalKeys.shared.start(shell: self)
        NSEvent.addLocalMonitorForEvents(matching: .otherMouseDown) { [weak self] event in
            guard let self, !(event.window is MiniPanel), [3, 4].contains(event.buttonNumber) else { return event }
            if event.buttonNumber == 3 { self.goBack() } else { self.goForward() }
            return nil
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.systemReduceTransparency = NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency
            }
        }
        // The launch's account. Sign-ins go through `activate`.
        loadDeezerChoice()
        #if DEBUG
        CoreCheck.startIfRequested(shell: self)
        HoverLive.runIfRequested()
        #endif
    }

    /// Command or Control with plus, minus and 0 changes the interface size.
    private func zoomKey(_ event: NSEvent) -> Bool {
        let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard mods == .command || mods == .control || mods == [.command, .shift] || mods == [.control, .shift] else { return false }
        switch event.charactersIgnoringModifiers {
        case "=", "+": setInterfaceSize(interfaceSize + 5)
        case "-": setInterfaceSize(interfaceSize - 5)
        case "0": setInterfaceSize(100)
        default: return false
        }
        return true
    }

    /// Wires the AirPlay model to the shell for output changes, pausing when a receiver is lost, and the receiver's
    /// remote buttons and volume.
    private func configureAirPlay() {
        airplay.setOutput = { [weak self] in self?.outputDevice = $0 }
        airplay.onReceivers = { [weak self] in self?.equalizer.noteOutputs($0) }
        airplay.onLost = { [weak self] in
            guard let player = self?.player, player.isPlaying else { return }
            player.togglePlayPause()
        }
        airplay.onRemote = { [weak self] command in
            guard let player = self?.player else { return }
            switch command {
            case .playPause: player.togglePlayPause()
            case .play: if !player.isPlaying { player.togglePlayPause() }
            case .pause, .stop: if player.isPlaying { player.togglePlayPause() }
            case .next: player.next()
            case .previous: player.previous()
            case .volumeChanged(let volume): (player as? CorePlayerModel)?.showDeviceVolume(volume)
            }
        }
        #if DEBUG
        if let sample = UserDefaults.standard.string(forKey: "naviaAirPlaySample"), !sample.isEmpty { airplay.applySample(sample) }
        // `-naviaAirPlayMenuDump <file.json>` writes the Output menu's rows once the outputs load, since a native
        // menu's window can't be captured safely.
        if let path = UserDefaults.standard.string(forKey: "naviaAirPlayMenuDump"), !path.isEmpty {
            loadOutputs()
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(3))
                guard let self else { return }
                let rows: [[String: Any]] = self.outputMenu().map { e in
                    ["title": e.title, "subtitle": e.subtitle ?? "", "enabled": e.enabled, "checked": e.checked, "header": e.isHeader, "divider": e.isDivider]
                }
                let menu = makeMenu(self.outputMenu())
                let native = menu.items.map { ["title": $0.title, "subtitle": $0.subtitle ?? "", "header": $0.isSectionHeader, "enabled": $0.isEnabled, "state": $0.state == .on] as [String: Any] }
                let receiver = self.airplay.active
                let report: [String: Any] = ["rows": rows, "native": native, "active": receiver?.name ?? "", "activeState": receiver?.state?.rawValue ?? "", "lost": self.airplay.lost, "pin": self.airplay.pin?.phase == nil ? "" : "\(self.airplay.pin!.phase)"]
                if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: URL(fileURLWithPath: path)) }
            }
        }
        #endif
    }

    private func configureSession() {
        checkingListenBrainz = false
        applyReporting()
        applyCrossfade()
        if outputDevice != nil { player.setOutputDevice(outputDevice) }
        applyEqualizer()
        if outputDevice != nil { loadOutputs() }
        if outputWatch == nil { outputWatch = OutputDevicesWatch { [weak self] in self?.loadOutputs(refresh: true) } }
        library.setBackgroundSync(backgroundSync)
        player.setDiscordPublicAddress(discordPublicAddress)
        player.setDiscordCoversFrom(discordCoversFrom)
        player.setDiscordStatus(discordStatus)
        player.setViewsLive(viewsLive)
        (library as? CoreLibraryModel)?.onNotice = { [weak self] in self?.showToast($0) }
        (library as? CoreLibraryModel)?.onLoginRejected = { [weak self] in self?.loginRejected() }
        (library as? CoreLibraryModel)?.onSynced = { [weak self] newIds in
            if newIds { self?.forgetPins() }
            (self?.player as? CorePlayerModel)?.followNewIds()
        }
        (player as? CorePlayerModel)?.sourceProvider = { [weak self] in self?.routeSource() }
    }

    // MARK: Sign-in

    func openChangeServer() {
        connect = ConnectModel(mode: .change, address: activeLogin?.url ?? "", user: activeLogin?.user ?? "")
    }

    /// The server refused the saved login. Change Server opens with the problem, and its Cancel reads Browse
    /// Offline. Does nothing while a sign-in form is open.
    func loginRejected() {
        guard connect == nil else { return }
        let form = ConnectModel(mode: .change, address: activeLogin?.url ?? "", user: activeLogin?.user ?? "")
        form.noteRejected()
        connect = form
    }

    func cancelConnect() {
        guard connect?.mode == .change else { return }
        connect = nil
    }

    /// Saves the login and switches to that account. The old account's data stays in its own folder.
    /// After a first sign-in, the Deezer step follows if this account hasn't chosen.
    func signIn(address: String, user: String, password: String) async {
        let form = connect
        let signedIn = CoreMode.mayLogIn ? await NaviaCoreFFI.signIn(dataDir: CoreMode.dataDir, serverUrl: address, username: user, password: password) : nil
        guard connect === form else { return }
        let saved = LoginKeychain.save(.init(url: address, user: user, password: password))
        activate(CoreLogin(url: address, user: user, password: password, origin: .keychain), signedIn: signedIn)
        if !saved { showToast(L("Couldn't save this login in the Keychain, so Navia will ask again next launch")) }
        let core = (library as? CoreLibraryModel)?.core != nil
        if let form, form.mode == .firstRun, core, deezerChoice == nil {
            form.step = .deezer
        } else if let form, form.mode == .firstRun, asksSpotifyAccount {
            form.step = .spotifyAccount
        } else {
            connect = nil
        }
    }

    func answerDeezerStep(_ on: Bool) {
        setDeezerChoice(on)
        if asksSpotifyAccount { connect?.step = .spotifyAccount } else { connect = nil }
    }

    private var asksSpotifyAccount: Bool {
        guard let spotify = (library as? CoreLibraryModel)?.spotify else { return false }
        return !spotify.isOn && !UserDefaults.standard.bool(forKey: AccountPrefs.key(AccountPrefs.spotifyAsked))
    }

    /// the question may come over Home: for people who were signed in already, who never see the sign-in step.
    /// Autoplay takes a connected account's suggestions only while recommendations are on, so it isn't asked before.
    var spotifyAskDue: Bool {
        guard connect == nil, route == .home, deezerChoice == true, let library = library as? CoreLibraryModel, library.state == .ready, !library.isOffline else { return false }
        return !player.privateMode && asksSpotifyAccount
    }

    private(set) var spotifyAskOpen = false

    func openSpotifyAsk() {
        if spotifyAskDue { spotifyAskOpen = true }
    }

    /// asked once: an answer, a click outside, or an account connected.
    func noteSpotifyAsked() {
        UserDefaults.standard.set(true, forKey: AccountPrefs.key(AccountPrefs.spotifyAsked))
    }

    func answerSpotifyStep() {
        noteSpotifyAsked()
        if let spotify = (library as? CoreLibraryModel)?.spotify, spotify.state == .connecting { spotify.cancelSignIn() }
        connect = nil
        spotifyAskOpen = false
    }

    private(set) var deezerChoice: Bool?

    func setDeezerChoice(_ on: Bool) {
        deezerChoice = on
        // the album tables' Heat column comes and goes with it.
        NotificationCenter.default.post(name: .naviaSongColumnsChanged, object: nil)
        guard let model = library as? CoreLibraryModel, let core = model.core else { return }
        model.setDeezerOn(on)
        do { try core.setDeezerRecommendations(on: on) } catch { NSLog("navia: couldn't save the Deezer choice: \(error)") }
    }

    private func loadDeezerChoice() {
        deezerChoice = (library as? CoreLibraryModel)?.core?.deezerRecommendations()
    }

    func requestSignOut() {
        confirm(ConfirmRequest(title: L("Sign out?"), message: L("You'll need to sign in to {host} again. Your downloads stay on this device.", ["host": activeLogin?.host ?? L("this server")]),
                               confirmTitle: L("Sign Out"), compact: true) { [weak self] in self?.signOut() })
    }

    /// Downloads and other per-account data stay on this device.
    func signOut() {
        disconnectListenBrainz()
        LoginKeychain.delete()
        activate(nil)
        connect = ConnectModel(mode: .firstRun)
    }

    func openNewPlaylist() { newPlaylistSeed = nil; smartSaveAs = nil; newPlaylistOpen = true }
    func openNewPlaylist(songs: [SongRow], name: String) { newPlaylistSeed = (songs, name); smartSaveAs = nil; newPlaylistOpen = true }
    func openSmartSaveAs(name: String, criteria: String) { newPlaylistSeed = ([], name); smartSaveAs = criteria; newPlaylistOpen = true }
    func closeNewPlaylist() { newPlaylistOpen = false; newPlaylistSeed = nil; smartSaveAs = nil }

    private(set) var playlistImport: PlaylistImportFlow?
    func openImport() {
        let core = (library as? CoreLibraryModel)?.core
        playlistImport = PlaylistImportFlow(session: core.map { CoreImportSession(core: $0) })
    }
    func closeImport() {
        playlistImport?.cancel()
        playlistImport = nil
    }

    private(set) var editingPlaylist: PlaylistRow?
    func openEditPlaylist(_ playlist: PlaylistRow) { editingPlaylist = playlist }
    func closeEditPlaylist() { editingPlaylist = nil }

    /// fetches its songs first when none are stored yet.
    func playPlaylist(_ playlist: PlaylistRow, shuffle: Bool) {
        Task { @MainActor in
            let songs = await library.playlistSongsToPlay(id: playlist.id)
            guard !songs.isEmpty else { showToast(L("No songs to play")); return }
            player.nextSource = PlaySource(name: playlist.name, link: .playlist(playlist.id))
            playAll(songs, shuffle: shuffle)
        }
    }

    /// asks first, since it's removed from the server for everyone.
    func askDeletePlaylist(_ playlist: PlaylistRow) {
        let downloading = library.synced?.status(.playlist, playlist.id) != nil
        let removed = downloading ? Int(library.synced?.removalPlan(.playlist, playlist.id).remove ?? 0) : 0
        var message = L("It’s removed from the server for everyone.")
        if removed > 0 { message += " " + Ln("Its {count} downloaded song is removed from this device too.", "Its {count} downloaded songs are removed from this device too.", removed) }
        confirm(ConfirmRequest(title: L("Delete “{name}”?", ["name": playlist.name]), message: message, confirmTitle: L("Delete")) { [weak self] in
            self?.deletePlaylist(playlist, stopDownload: downloading)
        })
    }

    private func deletePlaylist(_ playlist: PlaylistRow, stopDownload: Bool) {
        Task { @MainActor in
            if let problem = await library.deletePlaylist(id: playlist.id) { showToast(problem); return }
            if stopDownload { library.synced?.turnOff(.playlist, playlist.id, keepSongs: false) }
            let account = library.accountKey
            SidebarOrder.save(SidebarOrder.load(account: account).filter { $0 != playlist.id }, account: account)
            if route == .playlist(playlist.id) || route == .smartEditor(playlist.id) { go(.playlists) }
        }
    }

    /// A toggle shows at once and goes back if the server refuses.
    private(set) var publicShown: [String: Bool] = [:]
    func isPublic(_ playlist: PlaylistRow) -> Bool { publicShown[playlist.id] ?? playlist.isPublic }

    func togglePublic(_ playlist: PlaylistRow) {
        let next = !isPublic(playlist)
        publicShown[playlist.id] = next
        Task { @MainActor in
            if let problem = await library.updatePlaylistDetails(id: playlist.id, name: nil, comment: nil, isPublic: next) {
                publicShown[playlist.id] = nil
                showToast(problem)
            }
        }
    }
    func openShare(_ request: ShareRequest) { shareRequest = request }
    func closeShare() { shareRequest = nil }

    /// Adds songs to a playlist, from Add to Playlist or a drop. Songs it already holds ask first, otherwise they're
    /// added with a toast. `saved` reports whether the songs went in.
    func addSongs(_ songs: [SongRow], toPlaylist target: PlaylistRef, saved: ((Bool) -> Void)? = nil) {
        guard !songs.isEmpty else { return }
        let held = library.alreadyInPlaylist(id: target.id, songs: songs)
        if !held.isEmpty {
            duplicates = DuplicatesRequest(target: target, songs: songs, fresh: songs.filter { !held.contains($0.id) })
            return
        }
        addSongsNow(songs, to: target, done: L("Added to {name}", ["name": target.name]), saved: saved)
    }

    var recommendationHome: String? {
        switch player.queueSource?.link {
        case .playlist(let id)?: library.playlistTargets().first { $0.id == id }?.name
        case .liked? where library.favoritesOn: L("Liked Songs")
        default: nil
        }
    }

    func keepRecommended(_ entry: QueueEntry) {
        let player = player
        switch player.queueSource?.link {
        case .playlist(let id)?:
            guard let target = library.playlistTargets().first(where: { $0.id == id }) else { return }
            addSongsNow([entry.song], to: target, done: L("Added to {name}", ["name": target.name])) { if $0 { player.keepRecommended(entryID: entry.id) } }
        case .liked? where library.favoritesOn:
            if !library.isFavorite(song: entry.song) { library.toggleFavorite(song: entry.song) }
            player.keepRecommended(entryID: entry.id)
            RowFlash.shared.flash([entry.song.id])
            showToast(L("Added to {name}", ["name": L("Liked Songs")]))
        default: break
        }
    }

    func answerDuplicates(_ request: DuplicatesRequest, skip: Bool) {
        duplicates = nil
        let name = request.target.name
        if skip {
            addSongsNow(request.fresh, to: request.target, done: Ln("Added {count} new song to {name}", "Added {count} new songs to {name}", request.fresh.count, ["name": name]))
        } else {
            addSongsNow(request.songs, to: request.target, done: L("Added to {name}", ["name": name]))
        }
    }

    func closeDuplicates() { duplicates = nil }

    private func addSongsNow(_ songs: [SongRow], to target: PlaylistRef, done: String, saved: ((Bool) -> Void)? = nil) {
        RowFlash.shared.flash(songs.map(\.id))
        Task { @MainActor in
            switch await library.addToPlaylist(id: target.id, songs: songs) {
            case .saved:
                showToast(done)
                saved?(true)
            case .changed(let message), .failed(let message):
                showToast(message)
                saved?(false)
            }
        }
    }

    /// Songs dropped on the queue at Up Next offset `at`, into Next in Queue or the list.
    func queueSongs(_ songs: [SongRow], at: Int, queued: Bool) {
        player.queueSongs(songs, at: at, queued: queued)
        RowFlash.shared.flash(songs.map(\.id))
    }

    /// Songs dropped on the queue tab or the bar's queue button go to the end of Next in Queue.
    func queueSongsAtEnd(_ songs: [SongRow]) {
        player.queueSongs(songs, at: player.queuedCount, queued: true)
        RowFlash.shared.flash(songs.map(\.id))
        showToast(player.sessionOn ? L("Added to the session queue") : L("Added to queue"))
    }
    func confirm(_ request: ConfirmRequest) { confirmation = request }

    /// The Download switch. On keeps the collection on this device and in sync. Off asks first when songs are here.
    func toggleCollectionDownload(_ kind: CollectionKind, id: String, name: String) {
        guard let synced = library.synced else { return }
        guard synced.status(kind, id) != nil else { synced.turnOn(kind, id); return }
        let plan = synced.removalPlan(kind, id)
        if plan.remove == 0 && plan.keep == 0 { synced.turnOff(kind, id, keepSongs: false); return }
        stopDownload = StopDownloadRequest(kind: kind, id: id, name: name, plan: plan)
    }

    func stopCollectionDownload(_ request: StopDownloadRequest, keepSongs: Bool) {
        stopDownload = nil
        library.synced?.turnOff(request.kind, request.id, keepSongs: keepSongs)
    }

    func closeStopDownload() { stopDownload = nil }

    func openInfo(_ target: InfoTarget) { info = target }
    func closeInfo() { info = nil }
    func openAbout(_ artist: String) { about = .artist(artist) }
    func openAbout(_ text: AboutText) { about = .text(text) }
    func closeAbout() { about = nil }

    /// keeps an artist's banner, page tone and top songs ready, for an artist about to be opened.
    func prefetch(artist id: String) {
        AppleArt.shared.prefetch(artist: id)
        library.prefetchTopSongs(artistID: id)
        if !(artistArt && AppleArt.shared.known(.artist, id: id)?.shows == true) {
            Task { if let photo = CoreArt.url(for: "ar-\(id)") { await PlaylistTints.shared.read(.photo(photo)) } }
        }
    }

    /// search results likely to be opened next: their records, once typing stops.
    func prefetchRecords(artists ids: [String]) {
        guard artistArt else { return }
        for id in ids { AppleArt.shared.prefetchRecord(artist: id) }
    }

    @ObservationIgnored private var hoverPrefetch: Task<Void, Never>?

    /// prefetch for the card under the pointer once it rests there, not for every card it sweeps over.
    func prefetch(hovering id: String?) {
        hoverPrefetch?.cancel()
        guard let id else { hoverPrefetch = nil; return }
        hoverPrefetch = Task { [weak self] in
            try? await Task.sleep(for: .seconds(T.hoverPrefetchWait))
            guard !Task.isCancelled else { return }
            self?.prefetch(artist: id)
        }
    }

    var sheetShown: Bool {
        confirmation != nil || newPlaylistOpen || playlistImport != nil || about != nil || connect != nil || notRecommendedOpen || shortcutsOpen || editingPlaylist != nil
            || shareRequest != nil || duplicates != nil || stopDownload != nil || listenAlongAsk != nil || listenAlongFriendAsk != nil
    }

    private func closeAccountSheets() {
        roundupOpening?.cancel()
        roundupOpening = nil
        if roundupStory != nil { closeRoundup() }
        confirmation = nil
        closeNewPlaylist()
        closeImport()
        closeEditPlaylist()
        closeShare()
        closeDuplicates()
        closeStopDownload()
        closeInfo()
        closeAbout()
        closeNotRecommended()
        closeListenAlong()
    }

    func infoShortcut() {
        if info != nil { info = nil; return }
        if case .artist = about { closeAbout(); return }
        guard !sheetShown else { return }
        if let song = selectedSong { info = .song(song.id); return }
        switch route {
        case .album(let id): info = .album(id)
        case .playlist(let id): info = .playlist(id)
        case .artist(let id): openAbout(id)
        default:
            if player.station == nil, let song = player.current { info = .song(song.id) }
        }
    }
    func dismissConfirmation() { confirmation = nil }

    private func activate(_ login: CoreLogin?, signedIn: NaviaSignIn? = nil) {
        closeAccountSheets()
        (player as? CorePlayerModel)?.shutdown()
        (library as? CoreLibraryModel)?.shutdown()
        popups.close()
        spotifyAskOpen = false
        expanded = false
        drawerOpen = false
        toast = nil
        toastAction = nil
        backStack.removeAll()
        forwardStack.removeAll()
        pageMemory = PageMemory()
        route = .home
        syncHistory()
        activeLogin = login
        AccountPrefs.activate(login)
        let scrobble = Self.storedScrobble()
        let next = CoreLibraryModel(login: login, scrobbleMode: scrobble, signedIn: signedIn)
        library = next
        tellHome()
        songs = next.allSongs
        player = CorePlayerModel(library: next)
        withMutation(keyPath: \.scrobbleMode) { _scrobbleMode = scrobble }
        configureSession()
        sessionEpoch &+= 1
        loadDeezerChoice()
    }

    func setInterfaceSize(_ percent: Int) {
        let next = min(130, max(70, percent))
        if next != interfaceSize { interfaceSize = next }
    }

    func dockPoints(pageWidth: CGFloat, tokens: CGFloat? = nil) -> CGFloat {
        let room = (pageWidth - T.panelGap - T.pageMinW) / T.scale
        return T.px(min(tokens ?? dockTokenWidth, max(T.dockMinW, room)))
    }

    func openSettings() {
        guard connect == nil else { return }
        go(.settings)
    }

    func openAlbums(_ scope: AlbumScope = .all, sort: AlbumSort) {
        albumsSortOnOpen = sort
        if case .albums(scope) = route { albumsSortOnOpen = nil }
        go(.albums(scope))
    }

    /// The sort a link asked the next Albums page to start with. Read once.
    func takeAlbumsSort() -> AlbumSort? {
        defer { albumsSortOnOpen = nil }
        return albumsSortOnOpen
    }

    @ObservationIgnored private var albumsSortOnOpen: AlbumSort?

    /// bumped each time Search is opened, so the field takes focus even when it's already showing.
    private(set) var searchFocus = 0
    /// a playlist page opened from a link pasted into Search (`openPastedPlaylist`).
    var linkPage: String?

    /// sidebar pins by account, read from the device the first time each is asked for.
    @ObservationIgnored private var pinsByAccount: [String: SidebarPins] = [:]
    private var pinsChanged = 0

    var sidebarPins: SidebarPins {
        _ = pinsChanged
        let account = library.accountKey
        if let pins = pinsByAccount[account] { return pins }
        let pins = SidebarPins.load(account: account)
        pinsByAccount[account] = pins
        return pins
    }

    private func forgetPins() {
        pinsByAccount.removeAll()
        pinsChanged &+= 1
    }

    func setSidebarPinned(_ row: PlaylistRef, _ on: Bool) {
        var pins = sidebarPins
        pins.set(row, on: on)
        pinsByAccount[library.accountKey] = pins
        pinsChanged &+= 1
        pins.save(account: library.accountKey)
    }

    /// "Pin to Sidebar" or "Unpin from Sidebar"; none for others' private playlists, which have no sidebar section.
    func pinEntry(_ id: String) -> MenuEntry? {
        guard let row = library.playlists.first(where: { $0.id == id }), row.section != .other else { return nil }
        let on = sidebarPins.isPinned(row)
        return MenuEntry(title: on ? L("Unpin from Sidebar") : L("Pin to Sidebar"), symbol: on ? "pin.slash" : "pin") { self.setSidebarPinned(row, !on) }
    }

    private func tellHome() {
        library.setHomeOnScreen(route == .home)
        library.pageOpened(route)
    }

    /// `switching`: from the sidebar or the top bar's pages, which cross-fade instead of entering.
    func go(_ next: Route, switching: Bool = false) {
        MiniPlayer.shared.close()
        setExpanded(false)
        drawerOpen = false
        info = nil
        about = nil
        selectedSong = nil
        leaveTransient()
        if case .browse = next { searchFocus += 1 }
        guard next != route, next != .liked || library.favoritesOn else { return }
        backStack.append(leave())
        forwardStack.removeAll()
        pageMemory = PageMemory()
        route = next
        pageEntry = (pageEntry.count + 1, 1, Date(), switching)
        syncHistory()
    }

    /// goes to `next` in place of the current page, without a history step, for search typing.
    func replace(_ next: Route) {
        guard next != route else { return }
        route = next
    }

    /// a page change closes what was opened over the page: pop-up lists and the New Playlist sheet.
    private func leaveTransient() {
        popups.close()
        if newPlaylistOpen { closeNewPlaylist() }
    }

    func goBack() {
        guard let previous = backStack.popLast() else { return }
        leaveTransient()
        forwardStack.append(leave())
        pageMemory = previous.memory
        route = previous.route
        pageEntry = (pageEntry.count + 1, -1, Date(), false)
        syncHistory()
    }

    func goForward() {
        guard let next = forwardStack.popLast() else { return }
        leaveTransient()
        backStack.append(leave())
        pageMemory = next.memory
        route = next.route
        pageEntry = (pageEntry.count + 1, 1, Date(), false)
        syncHistory()
    }

    /// the server turned favorites off: Liked Songs leaves the page and the history.
    func favoritesTurnedOff() {
        backStack.removeAll { $0.route == .liked }
        forwardStack.removeAll { $0.route == .liked }
        if route == .liked {
            // in place of Liked Songs, so Back can't return to it.
            pageMemory = PageMemory()
            route = .home
            pageEntry = (pageEntry.count + 1, 1, Date(), false)
        }
        syncHistory()
    }

    private struct HistoryStep {
        let route: Route
        let memory: PageMemory
    }

    private func leave() -> HistoryStep {
        pageMemory.freeze()
        return HistoryStep(route: route, memory: pageMemory)
    }

    private func syncHistory() {
        canGoBack = !backStack.isEmpty
        canGoForward = !forwardStack.isEmpty
    }

    /// from the top, or from a random song when shuffling.
    func playAll(_ songs: [SongRow], shuffle: Bool = false) {
        guard !songs.isEmpty else { return }
        player.play(songs, at: CorePlayerModel.startIndex(count: songs.count, shuffle: shuffle), shuffle: shuffle)
    }

    /// Plays a list named by its starter, such as a shelf or an artist radio, rather than by the page.
    func play(_ songs: [SongRow], at index: Int, from source: PlaySource?) {
        if let source { player.nextSource = source }
        player.play(songs, at: index, shuffle: nil)
    }

    /// Starts Artist Radio, named "<artist> Radio". The first request can take seconds.
    func startArtistRadio(_ artist: ArtistRow) {
        Task { [weak self] in
            guard let self, let songs = await self.artistRadio(artist) else { return }
            self.player.nextSource = PlaySource(name: artist.name, radio: true)
            self.player.play(songs, at: 0, shuffle: false)
        }
    }

    func artistRadio(_ artist: ArtistRow) async -> [SongRow]? {
        guard !radioRunning else { return nil }
        radioRunning = true
        let token = holdToast(L("Finding similar songs"))
        let songs = await library.artistRadio(for: artist)
        radioRunning = false
        guard !songs.isEmpty else {
            showToast(L("The server has no similar songs for that one"))
            return nil
        }
        dismissToast(token)
        return songs
    }

    func routeSource() -> PlaySource? {
        switch route {
        case .album(let id): library.album(id: id).map { PlaySource(name: $0.name, link: route) }
        case .playlist(let id): library.playlist(id: id).map { PlaySource(name: $0.name, link: route) }
        case .publicPlaylist(let id): library.spotify?.foundPlaylists[id].map { PlaySource(name: $0.name, link: route) }
        case .artist(let id): library.artist(id: id).map { PlaySource(name: $0.name, link: route) }
        case .artistTop(let id): library.artist(id: id).map { PlaySource(name: L("{artist} Top Songs", ["artist": $0.name]), link: route) }
        case .mix(let id): library.mix(id: id).map { PlaySource(name: $0.title, link: route) }
        case .liked: PlaySource(name: L("Liked Songs"), link: .liked)
        case .songs(let genre): PlaySource(name: genre ?? L("Songs"), link: route)
        default: nil
        }
    }

    func playAlone(_ song: SongRow) { player.playAlone(song) }

    func saveAsPlaylist(_ songs: [SongRow], name: String) async {
        do {
            _ = try await library.createPlaylist(name: name, songs: songs)
            showToast(L("Saved as {name}", ["name": name]))
        } catch {
            showToast((error as? LocalizedError)?.errorDescription ?? "\(error)")
        }
    }

    @ObservationIgnored private var radioRunning = false

    func startSongRadio(_ song: SongRow) {
        let library = library
        player.nextSource = PlaySource(name: song.title, radio: true)
        let token = holdToast(L("Finding similar songs"))
        let asked = player.playAsRadio(song) { [weak self] in
            let songs = await library.radioSongs(after: song)
            if let self {
                self.dismissToast(token)
                if songs.isEmpty, self.player.current?.id == song.id { self.showToast(L("The server has no similar songs for that one")) }
            }
            return songs
        }
        if !asked { dismissToast(token) }
    }

    func goToAlbum(of song: SongRow) { go(.album(song.albumID)) }

    /// Everyone credited on a song, or its display name when the server sends no credits.
    func artistTargets(of song: SongRow) -> [FeaturedArtist] {
        var seen = Set<String>()
        let credited = song.credits.filter { credit in
            guard let id = credit.artistID, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
            return seen.insert(id).inserted
        }
        if !credited.isEmpty { return credited }
        guard let artist = library.artist(named: song.artist) else { return [] }
        return [FeaturedArtist(name: artist.name, photoURL: artist.photoURL, artistID: artist.id)]
    }

    func goToArtist(_ target: FeaturedArtist) {
        guard let id = target.artistID else { return }
        go(.artist(id))
    }

    func goToArtist(of song: SongRow) {
        if let target = artistTargets(of: song).first { goToArtist(target); return }
        guard let source = externalProvider(id: song.id), let library = library as? CoreLibraryModel,
              let core = library.core, library.discoverExternal else { return }
        Task { [weak self] in
            let found = try? await core.externalSearch(query: song.artist, limit: 20)
            guard let self, (self.library as? CoreLibraryModel) === library, library.discoverExternal else { return }
            let matches = found?.artists.filter {
                externalProvider(id: $0.id) == source && $0.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    .caseInsensitiveCompare(song.artist.trimmingCharacters(in: .whitespacesAndNewlines)) == .orderedSame
            } ?? []
            if matches.count == 1 { self.go(.artist(matches[0].id)) } else { self.go(.search(song.artist)) }
        }
    }
}
@MainActor @Observable final class ExternalMedia {
    static let shared = ExternalMedia()
    func visible(_ songs: [SongRow]) -> [SongRow] {
        shown ? songs : songs.filter { externalProvider(id: $0.id) == nil }
    }
    var shown = UserDefaults.standard.object(forKey: "externalMedia") as? Bool ?? true {
        didSet { UserDefaults.standard.set(shown, forKey: "externalMedia") }
    }
    var songs = UserDefaults.standard.object(forKey: "externalSongTags") as? Bool ?? true {
        didSet { UserDefaults.standard.set(songs, forKey: "externalSongTags") }
    }
    var albums = UserDefaults.standard.object(forKey: "externalAlbumTags") as? Bool ?? true {
        didSet { UserDefaults.standard.set(albums, forKey: "externalAlbumTags") }
    }
    var artists = UserDefaults.standard.object(forKey: "externalArtistTags") as? Bool ?? true {
        didSet { UserDefaults.standard.set(artists, forKey: "externalArtistTags") }
    }
}
