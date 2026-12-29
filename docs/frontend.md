# Frontend

Svelte 5, under `src/lib/`. The app renders **every** element it
has: `index.html`'s body is one `<div id="app-root">`, and what remains in its
head cannot move into a component, being the two stylesheets.

The player is the exception to everything below and stays an **imperative
island** on purpose: a `<video>`'s `currentTime` is not state anything should
be diffing.

The organising principle is the same on both sides: **state ownership, not
widgets**. Each module owns exactly one piece of mutable state and is the only
place that writes it. A store is that rule with runes rather than module
variables.

---

## Module graph

```mermaid
flowchart TB
    MAIN["main.ts<br/><small>composition root: owns nothing</small>"]
    ROUTER["router.ts<br/><small>owns: which view is showing</small>"]
    PREFS["prefs.ts<br/><small>owns: the preference cache</small>"]
    DESK["desktop.ts<br/><small>owns: the browser behaviours we suppress</small>"]
    APP["lib/App.svelte<br/><small>the root: title bar, then a scroll box<br/>of strips and views; quit dialog, toast</small>"]
    SHELL["lib/components/shell/<br/><small>AppBar (the title bar), ClientStatus,<br/>WindowControls, DaemonStrip,<br/>CaptureStrip, QuitDialog, Toast</small>"]
    CLIENTS["lib/stores/client.svelte.ts<br/><small>owns: the poll's raw client<br/>and recorder answers</small>"]
    SHELLP["lib/shell/<br/><small>client · pure, tested</small>"]
    STATUS["lib/stores/status.svelte.ts<br/><small>owns: the poll timer</small>"]
    DAEMONS["lib/stores/daemon.svelte.ts<br/><small>owns: whether the recorder is there</small>"]
    CAPS["lib/stores/capture.svelte.ts<br/><small>owns: what the last recording lost</small>"]
    QUITS["lib/stores/quit.svelte.ts<br/><small>owns: the two-process quit flow</small>"]
    TOASTS["lib/stores/toast.svelte.ts<br/><small>owns: the transient message</small>"]
    LIBV["lib/components/library/<br/><small>Library, Row, Toolbar, StatsBar,<br/>Perks, Build, StatLine, Matchup,<br/>Slot, RoleIcon, RowActions</small>"]
    LIBS["lib/stores/library.svelte.ts<br/><small>owns: the row set + every control</small>"]
    ICONS["lib/stores/icons.svelte.ts<br/><small>owns: when art has arrived</small>"]
    REVV["lib/components/review/<br/><small>Review (imperative island), Timeline,<br/>PlayerControls, KeyHelp, ReviewRail,<br/>MarkerList, Scoreboard, NoteEditor</small>"]
    REVS["lib/stores/review.svelte.ts<br/><small>owns: which recording, its markers,<br/>samples and window</small>"]
    SETV["lib/components/settings/<br/><small>Settings, Appearance, BackgroundTray,<br/>Notifications, AudioSettings, Capture, CaptureCheck, Storage,<br/>Advanced, About, Update, UpdateNotes, SettingRow,<br/>SettingsSection, Callout, controls/Select</small>"]
    SETS["lib/stores/settings.svelte.ts<br/><small>owns: autostart, audio, capture status,<br/>retention, the folder, mirrored prefs</small>"]
    UPD["lib/stores/update.svelte.ts<br/><small>owns: the update status</small>"]
    UPLS["lib/stores/uploads.svelte.ts<br/><small>owns: the upload queue and the cloud account,<br/>as the window holds them</small>"]
    TL["lib/timeline/<br/><small>window, rows, events, stem · pure, tested<br/>the rest is the kage-ui package</small>"]
    LIBP["lib/library/<br/><small>filters, sort, stats, scoreboard,<br/>build, problems · pure, tested</small>"]
    SETP["lib/settings/<br/><small>notes, backfill, retention, audio,<br/>capture, video, update, about · pure, tested</small>"]
    REVP["lib/review/<br/><small>hotkeys, idle, playback, rail, clock,<br/>facts, notes, board · pure, tested</small>"]
    REVR["lib/review/*.svelte.ts<br/><small>Player, PlayerAudio, NoteComposer<br/>owns: the player's elements and state,<br/>one per page</small>"]
    RFV["lib/components/reviewform/<br/><small>ReviewForm, RatingControl</small>"]
    RFS["lib/stores/gameReview.svelte.ts<br/><small>owns: the open game, its draft review,<br/>the autosave queue</small>"]
    OBV["lib/components/objectives/<br/><small>Objectives</small>"]
    OBS["lib/stores/objectives.svelte.ts<br/><small>owns: the objectives list and its tab</small>"]
    RFP["lib/reviewform/<br/><small>fields, ratings, autosave, autofill,<br/>sheet · pure, tested</small>"]
    BRIDGE["bridge.ts<br/><small>composition root: picks a transport,<br/>exposes the generated client</small>"]
    TRANSPORT["lib/transport/<br/><small>pipe.ts (live) · mock.ts<br/>invoke.ts kept for the dev portal</small>"]
    CONTRACT["lib/contract/<br/><small>GENERATED from Rust</small>"]
    FMT["format.ts<br/><small>pure formatters + label fallbacks</small>"]
    TYPES["types.ts<br/><small>mirrors the Rust serde structs</small>"]
    STYLES["lib/styles/<br/><small>main.css · dev.css</small>"]

    MAIN --> ROUTER
    MAIN --> APP
    ROUTER -.->|"mountApp / unmountApp"| APP
    MAIN --> PREFS
    MAIN --> STATUS
    MAIN --> DAEMONS
    MAIN --> CAPS
    MAIN --> QUITS
    MAIN --> DESK
    DESK --> BRIDGE
    BRIDGE --> TRANSPORT
    BRIDGE --> CONTRACT
    BRIDGE --> TYPES
    STATUS --> LIBS
    STATUS --> UPD
    STATUS --> CLIENTS
    STATUS --> BRIDGE
    APP --> SHELL
    APP --> LIBV
    APP --> REVV
    APP --> SETV
    APP --> RFV
    APP --> OBV
    LIBV --> RFS
    RFV --> RFS
    RFV --> RFP
    RFV --> FMT
    RFS --> RFP
    RFS --> BRIDGE
    RFS --> TOASTS
    OBV --> OBS
    OBS --> BRIDGE
    OBS --> RFP
    OBS --> TOASTS
    SHELL --> DAEMONS
    SHELL --> CAPS
    CAPS --> TRANSPORT
    CAPS --> LIBP
    REVV --> LIBP
    SHELL --> QUITS
    SHELL --> TOASTS
    SHELL --> UPD
    SHELL --> CLIENTS
    SHELL --> SHELLP
    SHELL --> ICONS
    SHELL --> LIBS
    SHELL --> SETS
    SHELL --> SETP
    LIBV --> LIBS
    LIBV --> LIBP
    LIBV --> ICONS
    LIBV --> REVS
    LIBV --> FMT
    LIBS --> LIBP
    LIBS --> BRIDGE
    REVV --> REVS
    REVV --> REVR
    REVR --> REVP
    REVR --> TL
    REVR --> REVS
    REVR --> RFS
    REVR --> TOASTS
    REVR --> BRIDGE
    REVV --> REVP
    REVV --> TL
    REVV --> FMT
    REVS --> BRIDGE
    SETV --> SETS
    SETV --> SETP
    SETV --> UPD
    SETV --> LIBS
    SETS --> PREFS
    SETS --> BRIDGE
    PREFS --> BRIDGE
    UPD --> BRIDGE
    UPD --> TOASTS
    FMT -.->|"type-only"| TYPES
    style MAIN fill:#ede7f6,stroke:#5e35b1
    style BRIDGE fill:#e3f2fd,stroke:#1565c0
    style APP fill:#fff3e0,stroke:#ef6c00
    style SHELL fill:#fff3e0,stroke:#ef6c00
    style DAEMONS fill:#fff3e0,stroke:#ef6c00
    style CAPS fill:#fff3e0,stroke:#ef6c00
    style QUITS fill:#fff3e0,stroke:#ef6c00
    style TOASTS fill:#fff3e0,stroke:#ef6c00
    style CLIENTS fill:#fff3e0,stroke:#ef6c00
    style SHELLP fill:#e8f5e9,stroke:#2e7d32
    style REVV fill:#fff3e0,stroke:#ef6c00
    style REVS fill:#fff3e0,stroke:#ef6c00
    style SETV fill:#fff3e0,stroke:#ef6c00
    style SETS fill:#fff3e0,stroke:#ef6c00
    style UPD fill:#fff3e0,stroke:#ef6c00
    style LIBV fill:#fff3e0,stroke:#ef6c00
    style LIBS fill:#fff3e0,stroke:#ef6c00
    style ICONS fill:#fff3e0,stroke:#ef6c00
    style STYLES fill:#fff3e0,stroke:#ef6c00
    style TL fill:#e8f5e9,stroke:#2e7d32
    style LIBP fill:#e8f5e9,stroke:#2e7d32
    style SETP fill:#e8f5e9,stroke:#2e7d32
    style REVP fill:#e8f5e9,stroke:#2e7d32
    style REVR fill:#fff3e0,stroke:#ef6c00
    style RFV fill:#fff3e0,stroke:#ef6c00
    style RFS fill:#fff3e0,stroke:#ef6c00
    style OBV fill:#fff3e0,stroke:#ef6c00
    style OBS fill:#fff3e0,stroke:#ef6c00
    style RFP fill:#e8f5e9,stroke:#2e7d32
```

Orange is a component or the store that feeds it, green is pure and directly
tested, and the two roots are the only modules that compose rather than own.

**Three modules sit outside the tree and are meant to.** `main.ts` composes,
`desktop.ts` suppresses browser behaviours at the document level, and
`router.ts` decides which view is showing. None is
a view and none looks up an element. Beside them sit the shared libraries the
components import: `bridge`, `format`, `prefs`, `icons`, `router` and `types`.
They are modules rather than markup and were never what "vanilla" meant here.

`types.ts` sits apart deliberately: putting each shape beside its first
consumer would make `bridge` -> `review` -> `bridge` a cycle.

**The dev portal is a second tree, not a branch of this one.** `dev.html`
mounts `lib/components/dev/DevApp.svelte`, which renders eleven panels against
`lib/dev/` and `src/dev/`; nothing in the app proper may import any of it,
because all of it is compiled out of a shipped build. It has its own document,
its own stylesheet and its own entry point, and
[docs/dev-portal.md](dev-portal.md) is its map.

### How a command reaches the backend

`bridge.ts` is a composition root rather than an implementation. It
picks a transport and exposes the generated client over it.

```
view  ->  client (generated)  ->  Transport  ->  invoke("rpc_call", …)  ->  daemon
                                            ->  fixtures                    in the vite dev server
```

**The transport is an interface with three implementations, and the live one
changed under every caller without one of them noticing.** `pipe.ts` is what a Tauri session uses: commands go to `rpc_call`, which forwards them
over the pipe to the daemon, and the short direct-command list stays here for
the ones that drive the desktop shell. `mock.ts` is in-memory. `invoke.ts` is
the old Tauri transport, which ran commands in the process hosting the webview;
nothing selects it any more, and it is kept because it is still the correct
transport for a process that owns its own `Ctx`.

That swap is the whole argument for having put an interface at this seam before
the daemon needed one. The views, the generated client and `call` are unchanged
by it.

**`daemon.ts` is the one thing that renders the connection itself.** A strip
under the app bar, shown when the daemon is not there and hidden when it is,
because that is a *state* rather than an event: a toast that vanished while the
recorder was still missing would be worse than saying nothing. Version skew gets
its own message and no button, since a UI and a daemon from different builds
cannot be made to agree by waiting, and the one thing the window must not do is
tell the daemon to quit while it may be recording. A library the recorder could
not open also gets its own message, worded by the Rust side so that the
notification says the same
([daemon.md](daemon.md#a-library-that-cannot-be-opened)); the window goes on
retrying while it is open.

**Quit is one command.** `stores/quit.svelte.ts` calls `quit_app`, which answers
`ending`, `recordingInFlight` or `stillStarting`
([daemon.md](daemon.md#the-tray-and-what-the-close-button-does)). On
`recordingInFlight` it asks the person and calls again with `force`. After a
second without an answer it says that it is waiting for the recorder, in a toast
that stays until the answer comes. A second Quit does nothing until the first
has finished.

**A capture failure gets a strip of its own** (#10, [decision 0011](decisions/0011-failure-shown-absence-not.md)).
`stores/capture.svelte.ts` subscribes to the `captureProblems` event and
`shell/CaptureStrip.svelte` shows it under the recorder strip, in the same
shape: "The last recording was saved without game audio (the failing call and
its HRESULT). If this keeps happening, please report it with your Windows
version (Windows build 19045)", or, for a game that was not recorded at all,
the same as an error. A problem the daemon recognised carries `explained`
(#296), and the strip says its plain words and fix instead, asking for a
report only if something it carries wants one: "The last recording was saved
without part of the microphone audio (the microphone was disconnected)." While
the daemon waits for the game window it says, as a warning: "The game window was
not ready when this game started (the reason). The recording starts when it
is." That wording stays true after a late start, so nothing clears it. Unlike the recorder strip it is an event rather than a
state, so it does not clear itself: it stays until it is dismissed, and the
next problem replaces it. The recording keeps the same list in its
`diagnostics_json`, and `library/problems.ts` turns that into the library row's
"Recorded without game audio" (in the slack column, with every reason in its
tooltip) and the review page's full line under the heading, so a window that was
closed at the time still says it. Every reason is untrusted text and is only
ever interpolated; `CaptureStrip.test.ts`, `Row.test.ts` and `Review.test.ts`
each feed one markup and check it comes out as text.

**It also decides when the views may fetch.** `whenDaemonReachable` runs its
caller once the daemon is reachable and again on every reconnect, and `main.ts`
puts the whole startup batch behind it: the library, the disk usage and the
preferences. They used to run on load, which is a race the window loses.
`DaemonLink::connect` returns immediately and keeps connecting in the
background, so the first paint happens before the handshake, and on a first
launch after an install the window is starting the daemon itself. Every one of
those fetches came back with "not connected to the recorder" and reported it as
a failure, so a healthy install opened with a red error box that cleared itself
a moment later.

Not making the call is the fix rather than swallowing its error, which keeps a
genuine failure on a live connection loud. The reconnect half is the part that
never worked at all: the strip cleared itself when the daemon came back and
nothing re-read anything, so a window that lost its recorder went on showing
whatever it held at the moment the connection died.

**`pipe.ts` also carries the other direction**, which `invoke.ts` never had to.
`subscribe` listens on three channels: `snapshot` replaces the frontend's world
on every handshake, `event` updates it, and `daemon-health` says whether there
is a connection at all. A snapshot is not an event and they are deliberately not
one channel: folding a fresh world in as though it were an update would merge it
into a stale one.

**The mock is a transport now, not a branch inside `call`.** It used to be two
thirds of `bridge.ts`, reachable only by being outside Tauri with
`import.meta.env.DEV` set. As a transport a test picks it explicitly, which is
what lets Vitest drive the *real* generated client with neither a daemon nor a
WebView2 behind it. It still tree-shakes out of a production build, because
`import.meta.env.DEV` is statically false there.

**`call` survives, deliberately.** The nine view modules are written against
it, and rewriting all of them has not been done. New code should prefer `client`, whose
method names, arguments and return types come from the Rust declaration; `call`
is what each view moves off as it is rewritten.

### Suppressed browser behaviour

`desktop.ts` is the only module that exists to make things *not* happen. A
webview arrives as a page, with selectable text, a browser context menu, drag
images and F5, and a window wants none of it. What each half handles:

| Behaviour | Where | Exemption |
|---|---|---|
| Text selection | `styles.css`, `user-select` | Form fields, `code`, anything with the `select-text` utility, and anything marked `.selectable` |
| Context menu | `contextmenu` | Text fields (it is the Cut/Copy/Paste menu there); every build that can inspect |
| Drag images | `dragstart` | Text fields |
| Middle-click autoscroll | `mousedown`, button 1 | none |
| Reload (F5, Ctrl+R) | `keydown` | Every build that can inspect |
| Print (Ctrl+P) | `keydown` | none |

"Every build that can inspect" means the vite dev server (`import.meta.env.DEV`)
or a `devtools` build, detected through `bridge.ts`'s `hasDevCommands` probe.
The flag is read when the event fires, not captured at init, so the few
milliseconds before that probe resolves simply behave like a shipped build.

The dev portal (`dev.html`) does none of this. It is a debugging
surface: log output and query results are there to be selected and copied, and
"Inspect element" is a feature of the window.

The reasoning behind all of it is in
[frontend.md](frontend.md#theming).

### The library is a list, not a grid

One row per game. A library is scanned rather than browsed. The question is
almost always "which game was that", answered by champion, result and roughly
when, and a card grid answers that in two dimensions when one would do. Rows
also left somewhere for the scoreboard, items and team compositions to go
without a second redesign (#85), which is where all three now are.

**The page.** An `h1` "Library" with four figures beside it: Games, Win rate,
Recorded and On disk. Each is a small label, the value and a small line, with no
tile, card or bar. The win rate's small line is only the wins and losses
(`7W 3L`), never a caption naming the filter. On disk stays because the status
bar that would carry it is in no task.

**A row is `DESIGN.md`'s match row**: a card with a 3px stripe at its left
edge, in `win`, `loss` or the muted neutral for a game with no result. In
order:

- **The game.** The result word, "Victory" or "Defeat", in `win` or `loss`;
  a pin icon follows it when the recording is pinned. Under it the queue and
  patch, the rank with its LP in the accent colour, and one small muted line of
  length, file size and age. A recording with no champion gets its title
  (`vodTitle`) on a line of its own, which for a file `reconcile` imported is
  the filename, and nothing else on the row identifies it; it truncates instead
  of widening the column.
- **Our champion.** A 56px portrait with the level on its bottom-right corner
  and the lane on its bottom-left (`RoleIcon`), then a 2×2 block of 28px
  summoner spells and runes (`Perks`). The opponent has no badge, since they
  played the same role.
- **Our score.** K/D/A, the ratio, and CS with CS per minute (`StatLine`). Our
  deaths are in `loss`, as `DESIGN.md` draws them, and the slashes are muted, so
  the eye lands on the middle number.
- **Our build**, 34px slots (below).
- **The opponent**, as text: "vs" and the champion's name, then their K/D/A.
  Their portrait, spells, runes, CS and build are not on the row; the review
  page's Scoreboard tab has them, for all ten players.
- **The capture note** (#10). A recording whose `diagnostics_json` lists
  capture problems says "Recorded without game audio", right-aligned,
  ellipsized, with every reason in its tooltip.
- **The menu**, behind a "…" button at the right end (below).

**An undecided row has the muted stripe and no word.** Nothing in the data
tells a remake from an unknown result, and `win === null` also covers an
imported file, so the row does not say "Remake". Undecided rows are left out of
the win rate, so an unknown never reads as a loss.

**The menu is not in `DESIGN.md`.** Upload (a recording with no upload), Copy
link (a done upload whose VOD has an address on the site, copied from the click
with a toast), Pin or Unpin, Delete and, in a devtools
build, "Inspect in dev portal" are in one menu behind an ellipsis button
(`RowActions`). It is a card with a tooltip's floating shadow, opening below the
button and to its left. Enter, Space or ArrowDown on the button opens it on the
first item, ArrowUp on the last; the arrows move with wrap-around, Home and End
jump; Escape closes it and returns focus to the button; Tab, focus leaving it
or a click outside closes it. Delete keeps its two steps: the first press arms
it ("Delete?") and keeps the menu open, the second deletes, and it disarms after
four seconds or when the menu closes. Nothing in the menu opens the review.

**The lane matchup, not the lobby.** The row shows the one opponent who
played your position. It used to show all ten portraits. Ten champions told you
who was in the game; one tells you who you actually played against, which is
what a person is reconstructing when they scan a library. "The Darius game" is a
matchup, not a lobby. The other nine are still in `scoreboard_json` for anything
that wants them.

**The opponent is looked up, never guessed.** Every player on the board carries
a `position`, so the enemy in our lane is a filter rather than an index into a
list whose order nothing promises. Where the position is missing, which covers
every recording made before the field existed and any mode with no positions to
assign, there is no matchup, and the block **says so in words**. Seven blank
boxes beside a "vs" read as art that failed to load, which is a bug report
waiting to happen; "No matchup recorded" reads as what it is. It is one cell
either way, so the columns after it stay put.

**The position has to survive the LCU rebuild.** The deferred patch replaces the
live scoreboard with the LCU's (#127), which is better at almost everything:
champion ids rather than display names, settled numbers rather than the last
poll. It is *worse* at position: that comes from Riot's `lane`/`role` inference
and is sometimes absent. Replacing the board wholesale therefore threw away the
positions the live capture had, and every patched recording lost its matchup.
`prefer_live_fields` keeps them. Our own entry is matched by `is_us` first,
because a Viego mid-possession is named as the possessed champion; everyone
else is matched on team **and** champion together since neither is unique
alone; a blind-pick game can have the same champion on both sides.

**The live value wins where both know**, which is the rule `role` has followed
all along: the inference is a fallback for a game the poller missed, never a
correction. Filling only the gaps left the quieter half of the bug in place:
an inference that confuses two lanes produces a *present but wrong* position,
the matchup then picks the enemy in the wrong lane, and the row shows a
plausible opponent who is not the one you played. An empty matchup announces
itself; a wrong one does not.

**Every row is drawn whole at every window size.** The sizes are fixed, not
scaled with the window: portrait 56px, spells and runes 28px, items 34px, the
score column 112px, gaps 12px across and 8px between rows. The library takes
the same column as the other views (`--content-max`). At the 960px minimum the
columns fit; where the opponent's name is long it truncates, which is the only
thing that gives. Nothing is hidden at any width. The game column is at least
112px and grows to its widest line, and a long imported filename is kept out of
that width.

**One grid for the whole list.** `.vod-list` owns the columns (result,
champion, score, build, opponent, slack, menu) and every row is
`grid-template-columns: subgrid`, so a column is the same width on every row by
construction, and a row with no scoreboard lines up with one that has
everything.

**Nothing is drawn outside the card, except the open menu.** Every row child is
`min-width: 0`. The row has no clip, so the menu can float out of it. The layout
gate checks box positions across every width from 960 to 2560, with a menu open
and a delete armed, and checks that the menu lies inside the window's width.

**The build is a 4×2 grid of 34px slots, and the trinket is always the fourth
box** (top right), so it is in the same place on every row whatever was bought.
The fourth column is a little wider and its slots sit against its right edge, so
the trinket and the boots stand clear of the items.
`library/build.ts` decides which item goes where:

```
Bot lane                 Every other role
┌────┬────┬────┬────┐    ┌────┬────┬────┬────┐
│ 1  │ 2  │ 3  │ T  │    │ 1  │ 2  │ 3  │ T  │    T = trinket
├────┼────┼────┼────┤    ├────┼────┼────┼────┘
│ 4  │ 5  │ 6  │ B  │    │ 4  │ 5  │ 6  │         B = the role quest's boots
└────┴────┴────┴────┘    └────┴────┴────┘
```

The eighth box exists only for a bot laner, holding the boots the role quest
moves out of the inventory (`role_item`, from match history only; #346). Every
other role's role slot holds a quest token rather than an item, so its grid
stops at seven: an empty eighth box would read as a missing item.

### What a row says when the data is missing

Match metadata arrives from two independent sources, Live Client Data
during the game and the LCU after it (see
[recording-pipeline.md](recording-pipeline.md) §4), so a row can carry
either, both or neither. `format.ts` owns the fallback chains rather than
scattering `??` through the row template:

| Slot | Chain | Why it stops there |
|---|---|---|
| Title (`vodTitle`) | `champion` → game mode → filename | Never empty. The filename is untrusted input, so the caller still escapes it |
| Heading (`vodHeading`) | `vodTitle` + ` vs <opponent>` + the outcome word | The long form, for the review view's heading and the row's accessible name, where there is room for what actually identifies a game. Each half is added only when known, so it degrades through `Viego vs Darius`, `Viego` plus the outcome, and `Viego` alone, rather than emitting `vs undefined`. An undecided game says nothing about a result, exactly as the row's own outcome word does |
| Queue (`queueOrModeLabel`) | `queue` id → `game_mode` | `CLASSIC` renders as "Summoner's Rift", the *map*: the mode string cannot tell blind from draft from ranked, and naming one would be a guess in a slot read as fact |
| Patch (`patchLabel`) | stored build → its first two parts, a major from 16 on shown ten higher | The column keeps the whole build string the game reported, because the build is what tells two sides of a hotfix apart. Riot numbers patches by year from 2026 while the build kept its old sequence, so build 16.19 is patch 26.19 (#280); majors below 16 predate that and show as they are. The label is what the patch filter lists and sorts, and the mapping keeps it numerically ordered |
| KDA (`formatKda`) | all three or nothing | A partial KDA reads as a real one. The ratio (`kdaRatio`) is the line under it, and a deathless game is named ("Perfect KDA") rather than divided by zero |
| CS per minute (`csPerMinute`) | CS ÷ length → nothing | Both players use the same game length. Either half missing leaves the CS alone rather than inventing a rate |
| Trinket (`buildBoxes`) | the scoreboard's `trinket` → the last item, if it is a known trinket → an empty box four | Every board written before #346 lacks the field, so the fallback is most of a library on the day the row shipped. A real item is never taken for the trinket: a player with no trinket gets an empty box four, not a shuffled build |
| Runes (`runesOf`) | the player's own page → `our_runes`, for us only → no rune column | Older boards carry only our page. The opponent's is never borrowed from ours; with no page, the rune column is left out, as for a game with no rune page at all (#281) |
| Role | Live Client Data's position → the LCU's inference → no badge | The live value is what the game assigned; the LCU's `timeline.lane`/`role` is Riot working it out afterwards and confuses top with jungle, so it fills a gap rather than correcting one. The badge sits on the portrait rather than in a slot of its own, so a row without one is still the same shape. The icon is the client's own, from Community Dragon, used as a CSS mask so the theme picks its colour; until it is cached there is no badge rather than a stand-in (see the art table below) |
| Outcome | the stripe, plus "Victory" or "Defeat" at the top of the game block | Undecided rows are excluded from the win rate too, so an unknown never reads as a loss; it gets the muted stripe and no word. There is no "Remake": nothing in the data tells one from an unknown result. The word is there because the stripe alone is colour only |
| Rank (`rankLabel`, `lpLabel`) | `tier` + `division` → the missing-value placeholder, on the game block's second line | The ladder a game was played at. That placeholder covers three different things the column cannot tell apart (a queue with no ladder, a player unranked in it, and a patch that landed too late for the reading to still describe the game) so the row does not pretend to. LP is shown only beside a tier, since a number with no scale is not a standing. Master and above have no division and are labelled with none |
| When (`formatRelative`) | relative inside a week → absolute date | "6 weeks ago" is worse than a date at that distance: nobody counts weeks, and the date is what a person searches their memory by. The absolute form is on the `title` either way |

An unrecognised queue id shows as `Queue 1234` and an unrecognised mode
shows as itself. Both are honest; neither invents a name.

### Which blanks the backfill can fill, and which are blank forever

A row made before the metadata pipeline shipped, or imported by `reconcile`
from a folder the user pointed at, starts with almost every slot missing. The
backfill (Settings → "Fill in missing match data"; mechanics in
[data-model.md](data-model.md)) fills some of that from the client's match
history. **It cannot fill all of it, and the difference is not arbitrary:** it
is exactly the line between what the game *reported afterwards* and what only
something watching *during* the game could have seen.

| Blank on the row | The backfill | Why |
|---|---|---|
| Champion, result, KDA | fills | Straight off the match-history document |
| Queue, role, patch | fills | Same document. `role` is Riot's own `lane`/`role` inference, not the live position; see the table above |
| CS | fills, with the scoreboard | Written only when there was no scoreboard at all |
| Items, spells, runes, the ten champions | fills | The scoreboard is rebuilt from the same document, so it arrives as champion *ids* rather than display names |
| The gold curve | fills **only if the recording's start was measured** | The curve has to be placed in the video, and the offset for that is the measured start of the existing samples (`sample_alignment_offset`). A recording that never had a live poller, or never saw its clock run, has none, and a guessed one would draw the right curve at the wrong times |
| Kill diff, CS diff curves | **never** | The advantage curve's other two metrics are the live poller's own arithmetic. Match history has no per-second series but gold |
| The marker timeline | **never** | Live Client Data is gone the moment the game ends, and it was the only thing that saw the events. See [league-client.md](league-client.md#live-client-data) |

The last two are the ones worth knowing before running it. A backfilled
recording gets a row that reads completely and a review view that is still
half empty: the gold curve draws, the other two metrics say they have no
data, and the timeline carries no glyphs at all. That is not a bug in the
backfill; those recordings never held the events, and nothing can put them
back.

Two properties inherited from the mechanism, because they show up as
surprises otherwise. **It only ever fills**, so a value already on the row
survives a run. It matches recordings to games on the clock, and filling a
gap on a heuristic is fair where overwriting good data on one is not. And it
**refuses outright when more than one game overlaps** a recording, so a row in
a back-to-back session can come back still blank; that is the refusal working,
not a miss.

### The filter bar

Five filters and a sort, all of them (with the figures above them) operating
client-side over the already-fetched row set. That is fine at solo-user
library sizes and would need real pagination if that stops being true.
Champion (a search box), result and pinned-only were there first; queue, role
and patch complete the set #85 called for, and every one of them reads a
column that already exists.

| Filter | Reads | Built from |
|---|---|---|
| Champion | `vodTitle(row)` | free text |
| Queue | `queueOrModeLabel(row)` | the rows in the library |
| Role | `role` | the rows in the library |
| Result | `win` | fixed: all / wins / losses, as a segmented control of buttons with `aria-pressed` |
| Patch | `patchLabel(row.patch)` | the rows in the library |
| Pinned only | `pinned` | a toggle button with a pin icon; an icon alone when the toolbar is narrow |

**The bar is one row at the smallest window.** With ranked, draft and ARAM games
the full row needs about 1029px. Where the toolbar itself is under 66rem (a
container query, so a scrollbar is counted), "Pinned only" gives way: it becomes
a 32px icon, its words kept for a screen reader and as its tooltip, and the four
selects and the result buttons lose some padding. The search box is never under
11.5rem at any width: Chromium keeps 14px for the clear button even when the
box is empty, and a narrower box cuts the placeholder. A longer queue name can
still wrap the row. `Toolbar.layout.test.ts` measures every width from 960px
(less a scrollbar) to 1150px.

**The three derived lists come from the data, not from a vocabulary.** Patch
is open-ended and could not be enumerated ahead of time at all. Queue ids are
a table `format.ts` only partly names, and `Queue 1234` is a real label a
hard-coded list would have no entry for. And a fixed list offers "Ranked Flex"
to somebody who has never queued it, which is a control that can only ever
empty the list. A facet with fewer than two things to choose between is
`disabled` rather than hidden, so the bar keeps one shape as a library grows,
unless it is the facet currently filtering, which is never disabled:
retention or a delete can take the library down to the one value already
selected, and greying the control there strands a selection with no way to
undo it.

They are derived from the **whole** library, not from what the other filters
leave. Facets that narrow as you use their neighbours are how a person ends up
holding a selection they can no longer see the way out of.

**Queue filters on the label, not the id**, because the label is what the row
shows, and it is the merged `queue`-then-`game_mode` chain, so a row with no
queue id still files under what it says. Two ids that print the same name
(1700 and 1710 are both "Arena") group together, which is the intent.

**"Unknown" is a value you can filter *to*,** offered only when something is
actually missing it. "Which of my games never got a role" is the question a
portrait with no lane badge prompts, and the backfill leaves plenty of them.
See [data-model.md](data-model.md) for what it can and cannot fill.

**An empty result says which kind of empty it is.** "Nothing recorded yet" and
"everything is filtered out" are different problems with different next steps,
and the first message used to be the only one there was, which read as data
loss the moment a filter matched nothing. The filtered case names the total it
is hiding and carries the Clear filters button, which resets the five filters
and deliberately leaves the sort alone: sort hides nothing, and resetting it
would throw away an order the user chose.

## Views

Five top-level sections in one document, toggled by `router.ts`: the library, the uploads, the review, the settings and the objectives. Before it
existed, each view flipped its own and its sibling's `hidden` attribute from
two files that knew nothing about each other.

```mermaid
stateDiagram-v2
    [*] --> library
    library --> review: click a VOD card
    review --> library: back (saves the review first)
    library --> uploads: Uploads tab
    uploads --> library: Library tab
    uploads --> settings: settings button
    library --> objectives: Objectives tab
    objectives --> library: Library tab, or back
    library --> settings: settings button
    review --> settings: settings button
    review --> objectives: Objectives tab
    settings --> library: close (always returns to library)
```

### The review form (WS9)

The review form for one game lives in the **rail beside the player**
(`review/ReviewRail.svelte`), and `objectives` is the list it reviews against.
P0 shipped the form as a view of its own, `game`, opened from a 📝 button on
each library row; P1 (#322) folded it into the player and removed both, so
opening a VOD is the only way in and the footage is on screen while notes are
written (#321 has the layout, and the alternatives it beat).

```mermaid
flowchart LR
    ROW["library row<br/>click"] --> OPEN["review.openRecording<br/>+ showView('review')"]
    OPEN --> PLAYER["Review.svelte<br/>loads the file"]
    PLAYER -->|same effect, untracked| LOAD["gameReview.openReviewForRecording<br/>flush · open_game_for_recording · get_game_review"]
    LOAD --> RAIL["ReviewRail<br/>Scoreboard tab: Scoreboard<br/>Review tab: ReviewForm<br/>Events tab: MarkerList"]
    BACK["← Back"] --> CLOSE["closeRecording + closeReview<br/>(flushes, then drops the game)"]
    LEAVE["app bar: Objectives / Settings<br/>(onViewChange)"] --> CLOSE
```

- **Leaving the review by any route closes it**, not only Back. Nothing
  navigates back to `review` except opening a recording, so a session left open
  behind Objectives or Settings has no way back. Left open, it kept playing
  hidden, answered the hotkeys, and broke the next open of the same recording:
  the unchanged row never re-ran the load effect, so the duration the store had
  just zeroed was never re-published and the player could neither play nor
  place a marker.

- **The rail has three tabs, and all stay mounted.** Review holds the form,
  Events the marker list and Scoreboard all ten players. A hidden tab keeps its half-typed text and its
  scroll position, which an `{#if}` would throw away. The save status sits in
  the tab bar, where it is visible from every tab.
- **The rail's tabs are Scoreboard, Review, Events.** A recording opens on its
  scoreboard, or on the form when it has none, until the person picks a tab;
  that one then stays from recording to recording.
- **The Scoreboard tab draws the board as it was saved** (`review/board.ts`,
  `Scoreboard.svelte`): a table a side, blue first, in lane order, our own row
  marked with `raised` and a `text-2` bar. It is laid out as the web app's is, two lines a player, with the lane
  where that has the Riot ID, because the recorder stores no names. Gold and
  damage come from match history alone, so a board that has only the live
  capture shows a dash for them until the match document is read.
- **The player's hotkeys stand down while a field has focus**, as they always
  have (`review/hotkeys.ts`, `typing`), so the form can sit beside a player
  that answers Space and the arrows. Two keys still work from inside a field:
  Ctrl+Space plays and pauses, and Escape hands focus back to the player.
- **They also stand down while a select's list is open.** With the customizable
  select, focus moves onto an `<option>`, not the `<select>`, so
  `hotkeyContext` reads an option inside a select as `inOptionList` and no key
  answers, Escape included: Space chooses, letters type ahead, and the list
  closes itself on Escape.
- **Space stands down on a focused button or select, except the timeline's.**
  Space is how a browser presses a focused button, so the player leaves it to
  one (`ownsSpace`). A marker glyph or note pin is a button too. A pointer press
  on one lets go of it (`pressedByPointer`: a click with a `detail` above 0),
  so no `:focus-visible` ring is drawn when the arrow keys or Space are used
  next. One reached with Tab keeps focus and the design system's ring, and
  there Space would press it again and snap the playhead back to it. They carry
  `data-space-plays`, which hands Space to the player; Enter still presses one.
  `Timeline.focus.layout.test.ts` checks both with real input in Chromium.
- **`n` makes a timed note at the playhead** (#258). It pauses and opens a
  small editor over the player (`NoteEditor.svelte`), with the text box focused
  and a dropdown for the kind: note (the default), mistake, good, question or
  takeaway. **One key and a picker**, rather than the spec's key per kind: `m`
  was already mute, and one key is less to remember. Enter saves, from the
  text box or the kind dropdown (picking a kind leaves the focus there),
  Shift+Enter starts a new line, and Escape cancels. The editor swallows its own keys, so
  typing never reaches the player's hotkeys. It sits over the player rather than
  in the rail, so it works in theatre mode without unfolding anything. The
  Events tab's "+ Note" button, beside the filter chips, does the same as `n`.
- **A note is stored in game time and drawn in video time.** It belongs to the
  game and outlives the recording, so `notes.ts_ms` is the game clock.
  `review/clock.ts` maps it both ways, `noteTimeAt` to stamp it and `videoAt` to
  place it. Both directions use the latest point *at or before* the position,
  not the nearest: with two points either side of a pause, "nearest" picks
  different points in the two clocks, and a note would read back up to the
  pause's length away. With nothing clocked, the game's
  `recording_offset_ms` places it, and failing that the video time is the game
  time. `review/notes.ts` places every note once, and the timeline and the
  Events tab both draw the placed list.
- **Notes are pins on the timeline and rows in the Events tab.** On the
  timeline they are pins along the graph's top edge, under the markers' lane
  and apart from the game's markers, so a pin covers none of them and a note is
  never clustered into a burst of kills. Hovering one opens the
  markers' own tooltip, not the system's, with the note cut to four lines, and
  a click seeks there. In the Events tab they are rows interleaved
  with the events in playback order, with a Notes chip of their own and the same
  two clocks in the same columns as an event. A note is cut to two lines until
  it is clicked, and the click that seeks to it opens it in full, one at a time;
  the playhead opens nothing, because rows changing height under a list that
  follows it would jump about. Edit and delete appear over the row's clocks
  on hover. Delete is immediate; edit pauses and opens the note in the editor
  `n` opens, over the player, where it has room. It edited in place in the
  rail at first, which left a long note three lines tall wherever its row
  happened to be scrolled.
- **The stamps the first `n` wrote are converted, once** (#258). Before timed
  notes, `n` typed `6:36 ` into the free notes. Opening a review that still has
  them turns each `m:ss text` line into a `note`-kind note and leaves the rest
  of the text where it was (`db::review::split_stamps`, in the same transaction
  as the open).
- **There is no free-notes box.** A moment is a timed note and the game as a
  whole is a takeaway, so the Review tab's Notes panel was one box too many.
  Its text was not dropped with it: the same open that converts stamps then
  moves whatever the free notes still hold into one takeaway, once
  (`convert_free_notes`, flagged by `notes_converted`), and empties them. The
  column stays, unwritten by the form, for overall notes somewhere else.
- **The Events tab is the marker list, made for a rail** (#326). Filter chips
  narrow it to fights, deaths, objectives or notes, each with its count. A burst of
  the same event collapses into one row ("Voidgrubs ×3"), but only when the
  label matches, so two different kills a few seconds apart stay two rows. The
  row the playhead most recently passed is lit and scrolled into view while
  the video plays, unless the pointer is over the list. `timeline/events.ts`
  holds all three decisions.
- **The announcer's markers are recorded and never drawn.** A multikill,
  first blood and an ace are each the same moment as a kill already on
  screen, so `kage-ui`'s `HIDDEN_KINDS` keeps them out of the
  timeline, the Events tab and `[`/`]`, through the store's `review.shown`.
  `review.markers` stays whole, because the game clock and note placement
  read every marker's two times.
- **Loads race, and the newer one wins.** Opening one VOD after another starts
  two loads; `gameReview` counts them and drops any answer that is not the
  latest's, so a slow daemon cannot put the previous game's review beside the
  next game's footage.

- **The whole review is saved at once.** The form edits a draft, and
  `reviewform/autosave.ts` writes all of it 600 ms after the last change. It
  never runs two saves at once, and the last value typed is always the last
  value written. The rail's tab bar shows Saved, Unsaved, Saving… or
  Not saved. Closing the player, or opening another game, flushes first.
- **Ticks and takeaways save as they happen.** A tick is optimistic and
  reverts if the save fails. A takeaway is edited in place, in the add box's
  own form: Enter saves, Shift+Enter is a new line, Escape puts the text back.
  An objective it was promoted to keeps its own text.
- **What the user wrote can be selected and copied.** The app is
  `user-select: none` by default, like a native window; takeaways, objectives
  and timed notes are on the list that opts back in. A note row seeks on
  click, so the click that ends a drag-selection is ignored.
- **A blank box means "not entered", never zero.** For deaths, that is what
  lets the form fall back to the death markers the recording counted.
  `reviewform/fields.ts` holds those rules, and the clear time's `m:ss` shape.
- **A review never saved starts from what the recording knows.**
  `reviewform/autofill.ts` sets the game rating to the result and deaths to
  the end-of-game stats, in the draft only. Nothing is written until a real
  edit, and each answer is tagged "auto" until it is changed
  ([decision 0027](decisions/0027-review-belongs-to-a-game.md)).
- **The clear time can be taken from the footage.** Pause on the clear and
  press ⏱: `review/clock.ts` turns the playhead into game time, using the
  nearest sample or marker because both carry both clocks. The form asks for
  that time through a callback when the button is pressed, rather than
  receiving the playhead as a prop, which would re-render it every frame.
- **The heading carries the game's facts.** `review/facts.ts` lists the date,
  queue, KDA, CS and rank, and each is shown only if it is known. The length is
  not one, since the player shows it, and the hour in the date has no leading
  zero (`formatDateTime`, which the library rows, the Uploads rows and the
  client card's last recording use too).
- **The spreadsheet is parsed here, not in the daemon.** The Objectives
  view reads the chosen CSV and `reviewform/sheet.ts` turns it into typed rows.
  The local timezone, DST included, is only known on this side, and it is
  what turns a spreadsheet's date and time into a moment. Unreadable rows are
  listed by line, and the rest are imported.
- **Both stores move on command results, not events.** No review event exists
  yet, because this form is the only writer. When P1 or P2 adds a second one,
  the stores should move to an event like everything else.

### The review fits the window

The review is the one view that does not scroll. The ruler under the advantage
curve is how a position in the game is read off the timeline at all, the rail
is where the review is written while watching, and having to scroll to either
defeats the page. So on any window at least 900×480 (the app's own minimum is
960×640) the review is exactly as tall as the window leaves it, and everything
in it is sized from the room it actually has.

```mermaid
flowchart TB
    VIEW[".review-view<br/><small>fills .app-scroll, the box under the title bar</small>"] --> HEAD[".review-header<br/><small>auto height</small>"]
    VIEW --> BODY[".review-body<br/><small>size container: cqw/cqh = the room left</small>"]
    BODY --> GRID[".review-layout<br/><small>player column | rail, minmax(22rem, 30rem)</small>"]
    GRID --> MAIN[".review-main<br/><small>inline-size container</small>"]
    GRID --> RAIL[".review-rail<br/><small>stretched to the row; panels scroll inside</small>"]
    MAIN --> AREA[".player-area<br/><small>size container, ≤ the video's height at full width</small>"]
    MAIN --> TL[".vod-timeline<br/><small>a card; its track 7rem, + up to 5.5rem of spare height</small>"]
    GRID --> KEYS[".review-keys<br/><small>one line, under both columns, from 672px of window height</small>"]
    AREA --> PLAYER[".player-wrap<br/><small>min(100cqw, 100cqh × ratio)</small>"]
```

A 16/9 player beside a rail fits one window shape exactly, and every other
shape has space left over in one direction. The layout decides where it goes
instead of leaving it as a gap:

- **Wider than that shape:** the player is as large as the height allows, the
  rail widens up to 30rem, and only then does the player's column grow; the
  video centres in it and the timeline takes the full width. The grid does the
  ordering: the column is `minmax(<fitted width>, 1fr)`, and a `fr` gets
  nothing until the rail has reached its maximum.
- **Taller than that shape:** the player is as wide as its column, and the
  timeline's track grows by the height left over, by up to 5.5rem. Anything
  beyond that goes under the layout (under the key hint, where it is drawn),
  never between the player and the timeline.

The rail and the timeline card end level at every shape. The key hint is a row
of its own under both columns, and `.review-layout` is no taller than the player
and the largest timeline need, so neither column has a strip the other lacks.

**A window under 672px tall has no key hint.** The markers' lane took 24px of
track, and at 960×640 the hint is what pays for it, so the player stays 501px
wide. The row is then empty and leaves no gap, and `?` lists every key.

**The cap is still a width, never a height.** `.player-wrap` is
`min(100cqw, 100cqh × --player-ratio)` inside `.player-area`, the largest box
of the recording's own shape that fits, so there is nothing to letterbox.
Capping the height directly is the version that looks right and is wrong: the
element keeps its full width, `object-fit: contain` letterboxes inside it, and
resizing the window grows and shrinks black bars, which is why the original
`max-height: 60vh` was removed ([frontend.md](frontend.md#theming)).
`Player.onLoadedMetadata` publishes the ratio on `.review-body` at `loadedmetadata`,
falling back to the 16/9 placeholder the video already uses, because the
column widths and the timeline's growth are worked out from it too.

Details that are load-bearing rather than tidy:

- **The height comes down an unbroken flex chain from `<body>`.** `body` is
  `100vh`, and `.app-scroll` (the box under the title bar), `.app-main`,
  `.review-view` and `.review-body` each flex to fill their parent. `.review-body` is a size container, so its content gives
  it no height: one plain block anywhere in that chain makes it zero, and the
  player and rail with it. `#app-root`, the element `App.svelte` mounts into,
  is `display: contents` for that reason, and `Review.layout.test.ts` builds
  the page under a real `#app-root` so a wrapper that breaks the chain fails
  the gate. Alpha.174 shipped with the harness leaving it out.
- **`--below-player` is the only estimate, and it is small.** It is the 1rem
  gap, the timeline card at its smallest (its padding, a one-line heading and
  a 7rem track) plus the one-line key hint, all fixed sizes inside this
  component, and it feeds only the column's width and the timeline's growth. It
  is 14.375rem, and 12.875rem in a window under 672px tall, where there is no
  hint; both measured, with the graph drawn: 230px at 960×672 and 206px at
  960×640. The heading keeps one line's height (`min-h-7`, the metric picker's)
  in every state, so a recording with no graph is the same height. The picker
  can have six buttons, which do not fit beside the figures in a small window
  as `kage-ui` draws them, and a second line would come out of the player. So
  under 46rem of column `layout.css` tightens the buttons and leaves the
  metric's name to the pressed one; under 34rem it tightens them again and
  cuts the gap beside the figures to a quarter; and under 31rem it leaves out
  the value at the end, which the curve's last point still shows and which
  comes back in a wider column. With those two steps no
  wrap was found with values of ±12.3k and the playhead at 20:00; a wider pair
  can still wrap, and the card is then one line taller than this value says.
  Text is a little wider on Windows than on Linux, so the first step starts
  some way above the width where the full buttons stop fitting, and a layout
  test widens the heading's letters and tries every column width.
  The package draws the picker as a `Select` when the buttons at its own size
  do not fit the heading, and no app window is that narrow (418 px at its
  narrowest for a 16:9 recording, 382 px for any shape); `Review.layout.test.ts`
  holds this.
  `Review.layout.test.ts` loads samples so the figures are
  there. Measure it again when the card's heading or padding changes, with a throwaway test that
  prints `.review-keys` bottom minus `.player-wrap` bottom. The player's own height is measured by layout (`.player-area` is a
  flex item), so an estimate a little off costs a sliver of width, never the
  ruler. It replaced `--player-chrome` and `--rail-chrome`, which summed the
  app bar, the padding and the header by hand, fit one window shape, and moved
  silently whenever anything above the player did.
- **The key hint never wraps.** A second line would be a line the estimate does
  not know about. It is `text-xs` at every size, one line, and cut with an
  ellipsis when the page is narrower than its text. Its two arrows are lucide
  icons, as in the key help, because the bundled fonts have none.
- **The fitted layout's rules are in `review/layout.css`,** which `Review.svelte`
  imports, so the app, the screenshot suite and the layout harness all get it.
  It is plain CSS in `rem` (the `@property`, `:has()` and container query rules
  do not belong in a component's `<style>`), and holds only the sizes that
  depend on each other. Colour, type and spacing are classes in the components.
- **The player card is a ring, not a border,** so the video fills `.player-wrap`
  exactly and the layout test's one-pixel check holds. In fullscreen its corner
  and ring are dropped.
- **`--spare-height` is a registered `<length>`.** It is computed on
  `.review-layout` against `.review-body`; unregistered, it would be
  substituted as text into `.timeline-body` and its `cqw` resolved against
  `.review-main`, the nearest container there.
- **Fullscreen sets `max-width: none` and its own size.** The `:fullscreen`
  rules come after the fitted ones and outrank them, since fullscreen has no
  timeline or rail to leave room for.

Below 900px wide or 480px tall the rail drops under the player, the page
scrolls, and the player keeps the `--player-chrome` cap, which is the player's
top edge and the card and hint under it (22.125rem, measured at 800×672,
800×700 and 800×900, where the sum was 354px; 19.625rem under 672px of height,
with no hint, measured at 800×671 and 700×600, where it was 314px). No app window
gets there; a browser pointed at the dev server can.

`Review.layout.test.ts` holds all of this in place: the real `Review` under the
real stylesheet, at every combination of eleven widths from 960 to 3440 and
eleven heights from 640 to 1440, with the rail open and in theatre mode. It
fails if the page scrolls, the ruler, hint or rail ends below the window, the
hint is drawn under 672px or missing from there up, the player is not the
recording's shape or is under 28rem, the graph is under 60px, the metric
buttons leave the figures' line, or space is left over that something should
have taken. The sizes with narrow player columns run again twenty minutes into
a game with a lead of 12.3k, with and without a one-line "Recorded without …"
warning.

**Theatre mode folds the rail away** (the panel button at the right of the review header, or
`t`), and the player column takes the width. The player's height cap still
binds, so the video grows only as far as the height allows and centres rather
than pushing the ruler down. The rail is hidden, not unmounted, so a half-typed
field survives it. Whether the rail is open is a layout preference of this
window's alone, so `review/rail.ts` keeps it in `localStorage` rather than in
SQLite with the real preferences.

### The player clips both ends

A recording brackets the game: it starts on the loading screen, twenty
seconds of a static splash, and it keeps rolling after the game window is
gone, which under WGC captures as *black*, not as a frozen last frame. Opening
a VOD used to land on the first, and playing one to the end used to land on
the second.

The review view treats the recording as a window instead,
`[game start − 1s, game end + 2s]`. Playback opens at its start, stops at its
end, the scrubber spans it, the ruler reads 0:00 at its start, and every seek
is clamped into it by a single `seekTo`.

**The file is untouched.** Both numbers come from the samples the timeline
already fetches: each carries a game clock and a video clock, so the offset
between them is the loading screen, and the last sample is the last thing the
game reported. The start is the offset of the first three samples, by game
time, that show a clock running at about real speed (`measuredStart`, the
window's copy of `game_start.rs`; see
[recording-pipeline.md](recording-pipeline.md#timestamp-alignment)). Where
there is no such run the player starts at 0. No column, no migration, and it works on recordings made long
before this existed.

**Four ways it declines to clip the tail**, each falling back to the end of
the file rather than to a guess:

| Condition | Why |
|---|---|
| No samples | A rescan import, or a game whose poller never came up. Nothing knows where its game ended |
| The diagnostics say `unreadable_at_end` | The Live Client poll answered with something unreadable after the last sample (#305), so what follows it is game, not the post-game screen. `review.svelte.ts` passes no game end at all (`unreadableAtEnd` in `timeline/window.ts`). A row that does not say keeps the old window |
| Tail shorter than `MIN_TRIM_S` (3 s) | Not worth rewriting a gigabyte for. The tail margin is zero ([decision 0021](decisions/0021-dead-ends-skipped-not-cut.md)), so this is the only thing that keeps a short one |
| Gap wider than `MAX_TAIL_CLIP_S` (60 s) | Not a post-game tail. A stretch of unreadable Live Client Data responses keeps recording and produces *no samples*, so real gameplay would sit after the last one, and cutting there would hide the game |

Playback is stopped at the window end from both the rAF loop and
`timeupdate`: the loop is smooth but only runs while frames are produced,
`timeupdate` fires at ~4 Hz regardless. Whichever arrives first wins.

See [decision 0021](decisions/0021-dead-ends-skipped-not-cut.md) for why the file is not cut, and
ninja-recorder#120 for cutting the tail out of it.

### Where each kind of art comes from

| Kind | Source | Keyed by |
|---|---|---|
| Champion | Data Dragon | display name → key (`Wukong` → `MonkeyKing`) |
| Item | Data Dragon | the numeric id the game reports |
| Rune | Data Dragon | rune or tree id → an icon *path*, from an unversioned part of the CDN |
| Summoner spell | Data Dragon | display name *and* numeric id → art key (`Flash`, `4`, `74`, `2202` → `SummonerFlash`) |
| Position | Community Dragon, at Data Dragon's patch | the role word → the client's file (`Support` → `position-utility.svg`), reduced to its lit shapes |
| Profile icon | Data Dragon | the `profileIconId` the LCU reports for the signed-in account, via `LcuStatus::profile_icon_id`; drawn in the client card, an initial where the CDN has no art yet |

**Each kind has one source and no fallback.** Positions are the only kind Data
Dragon does not publish, which is the only reason they come from somewhere
else; `RoleIcon` draws the file as a mask filled with `--text`, never as an
`<img>`, so the badge follows the theme rather than the client's gold.

Spells are the odd one out because `summoner.json` lists one entry per
game-mode *variant* rather than one per spell: `Flash` is `SummonerFlash`,
`SummonerFlash_Jade` and `SummonerCherryFlash`. `spell_art_map` collapses each
name onto the standard version, and maps every variant's id onto it as well, so
a live-captured scoreboard and one rebuilt from match history draw the same
picture from one cache file. Smite is folded the same way, since the jungle item
renames it `Primal Smite` mid-game and Data Dragon has no such entry. See
[decision 0020](decisions/0020-art-from-a-cdn-nothing-bundled.md).

### Art is asked for once per page, not once per icon

A row carries a champion portrait, two summoner spells, two rune icons, seven
item slots and ten more champion squares for the two team compositions. Forty
rows is therefore several hundred icons, and one IPC call each, every one a
CDN round trip the first time, would be a library that renders over several
seconds.

The team squares are the one set bounded by the *game* rather than by the
library: there are about 170 champions, a square is around 7 KB, and a library
of any size converges on the ones its owner actually meets. Ten times the names
asked for is not ten times the disk.

Items are asked for across the whole board on the same argument, because the
matchup draws the lane opponent's seven slots beside ours. `collect` takes every
player's items rather than `laneOpponent`'s, so it cannot disagree with the row
about who the opponent was, and the set converges on the item catalogue. It
once asked for ours alone, which left the opponent's slots blank except where
an item happened to appear in one of our builds elsewhere in the library.

So `icons.ts` collects what the visible rows want, asks once (`resolve_icons`),
and caches the answer for the session. Misses are cached too: a champion Data
Dragon has never heard of must not be asked about again on every render.

`fillInArt` walks the rows eight at a time and paints each chunk as it lands,
so the top of the list fills in while the bottom is still resolving. The
backend fans out within a chunk as well, six icons at a time; see
[decision 0020](decisions/0020-art-from-a-cdn-nothing-bundled.md).

**The row is correct before any of it arrives.** Slots render empty and are
filled in afterwards, which is also exactly what an offline session gets
forever. The row still says the champion, the KDA, the CS and the result in
words. Nothing about the layout depends on a picture turning up.

Empty slots hold their place rather than collapsing. A build with four items is
a different thing from a game with no scoreboard, and a strip that shrank to fit
would say neither.

The spell-and-rune block fills **down each column** rather than across each row:
spells on the left, runes on the right, which is how every scoreboard in the
game arranges them. The markup order is therefore load-bearing: spell 1, spell
2, keystone, secondary tree.

**The rune column is the one exception to holding its place.** A game with no
rune page, which is every augment mode such as ARAM Mayhem (#281), stores no
`our_runes` at all, and two empty frames would draw a page that never existed.
`Perks` leaves the column out instead. The column is `auto` in the list's
shared grid, so it is as wide as the widest row's and the build beside it does
not move.

The team block fills the other way, across each row, for the same reason: a
team is a line of five, so the line has to be what the eye picks up. Filling by
column there would interleave the two sides.

### The timeline is `kage-ui`'s

The graph, the glyphs, the clusters, the ruler, the metric picker and the
marker rules are the `kage-ui` package, which the web app draws its player with
too, so the two cannot drift apart. It is installed by git tag from
`package.json`, and a change to any of them is made there. The glyphs are in a
24px lane along the top of the track, above the graph, with a cluster's count
beside its icon. What is left here:

- `timeline/rows.ts` turns a `MarkerRow` and a `SampleRow` into the package's
  types. It is the only place that knows both.
- `timeline/window.ts` finds where the game starts and ends from the samples and
  the diagnostics, and re-exports the package's window arithmetic.
- `components/review/Timeline.svelte` is the package's component with the timed
  notes added, through its `layer` and `layerTip` snippets. The package knows
  nothing of notes.
- `styles/main.css` imports the package's utilities and names its `dist` as a
  source, because Tailwind does not scan `node_modules` by itself.

Beside the three team metrics the picker offers "Your gold" and "Your level".
Your gold is what was in hand at the time, not what had been earned. The
samples hold no CS of our own, so that one is never offered.

`src/lib/player-features.ts` marks each player feature the package names
(`PLAYER_FEATURES`) as `"on"`, `"not built"`, or `{ off: reason }`. Nothing
reads it at run time: the type checks fail on a missing or unknown mark, and a
change that adds or removes a feature on the page changes its mark.

### The cluster tooltip stays inside the timeline

Hovering a glyph lists the markers it collapsed. Two things keep that list from
escaping the window, and neither can be expressed in CSS alone.

**Horizontally it is clamped in pixels.** `left` used to be the glyph's own
percentage, which with `translateX(-50%)` put half the box outside the track
for any glyph near either end, and the page grew sideways to contain it, so
the window became scrollable. `placeTooltip` clamps to the tooltip's offset
parent instead, which needs the *rendered* width and therefore has to run after
the content is in. A tooltip wider than the timeline is pinned left rather than
centred, because the start of a marker list is the part worth reading.

**Vertically it is capped and scrolls.** A dense teamfight clusters into a list
long enough to run off the top of the window. Past the cap it scrolls rather
than truncating: every marker in a cluster is one the user asked about by
hovering it.

That scroll costs something, and the cost is why `pointer-events` is
conditional. The tooltip overlaps the top of the track, so making it hoverable
unconditionally would put a dead strip over the glyphs beneath it. It takes the
pointer **only when the content actually overflows** and there is a scrollbar
worth reaching, and `hideClusterTooltip` then has to let the pointer move into
it, since leaving the glyph is what normally dismisses it and the tooltip is not
inside the glyph container.

### What a marker says

Two shapes, and the split is about who the marker is *about*.

**Kills name champions**: `Killed Nautilus`, `Killed by Akali`, `Blitzcrank
killed Jarvan IV`. The champion is the whole content: it is never yours, and it
is what you would scrub for. The event names only the *player*, so
`classify_event` looks the name up in `allPlayers` and records the champion
beside it (`victim_champion`, `killer_champion`); the scoreboard stores no
names, so that is the one moment the two can be joined. A marker from before
that, or a killer that is not a player (a turret), has no champion, and the
label falls back to the name.

**Objectives name nobody**: `Dragon`, `Baron`, `Herald`, `Turret`,
`Inhibitor`. `classify_event` only writes one of these
when you took part. Every objective branch is gated on `took_part()`, so the
killer was always you or an ally you assisted. Printing it told you your own champion's name, which is the
one thing you already know.

The elemental dragon type went the same way. It says which drake, not which
moment, and `Fire Dragon` followed by a champion name was four words to say
`Dragon`. **Elder is the
exception** and stays `Elder Dragon`: it is a different objective rather than a
flavour of the same one, and it is a thing you would go looking for by name.

`(stolen)` survives on the three it can apply to, because a stolen Baron is the
moment, not a detail.

### An event carries two clocks, and both are shown

Every marker stores `game_time_s` and `video_time_s`, and the event list and
the timeline tooltip print both: the game clock first, the position in the
recording after it in the subtler colour.

They are not the same fact twice. **The game clock is what the event *is*:**
Live Client Data's own number, recorded as the event arrived, and the one a
person says out loud, as in "Baron at 24:30". **The video time is derived**,
being `game_time_s` mapped through whatever alignment was in force at the time,
with a fallback for a marker seen before the game clock ever moved (see
`PendingMarker::resolve`, and [recording-pipeline.md](recording-pipeline.md)
for why the mapping happens at finalize rather than at ingest). It is the half
that can be wrong.

That is why both are shown rather than the more meaningful one alone. A
recording brackets its game, opening on the loading screen, so the two
never agree, and the gap between them *is* the lead-in. It is also the only
place a bad alignment is visible from the UI: a kill the list calls 24:30 that
seeks to black is a story the two numbers tell together and neither tells
alone. The Diagnostics panel names an unproven alignment
([dev-portal.md](dev-portal.md)); this is what it looks like from the front.

The game clock's colour is scoped to the list. The timeline tooltip is a fixed
dark surface with a palette of its own, and the page's muted
grey, chosen against a light background, disappears into it; scoped, the
tooltip's copy simply inherits the tooltip's own text colour.

## Backend communication

Two directions, deliberately asymmetric.

```mermaid
flowchart LR
    subgraph FE["Frontend"]
        S["status.ts"]
        M["main.ts"]
        L["library.ts"]
    end
    subgraph BE["Rust"]
        CMD["Tauri commands"]
        SUP["Supervisor"]
    end
    S -->|"pull: lcu_status + game_state_status<br/>setTimeout chain, interval scales with state"| CMD
    L -->|"pull: list_recordings, get_disk_usage, …"| CMD
    SUP -->|"push: library-changed event"| M
    UPD["update.ts"]
    UPDBE["update check<br/><small>lib.rs, every 6h</small>"]
    UPDBE -->|"push: update-status-changed"| UPD
    S -->|"on a state change only"| UPD
    M --> L
```

**Pull for live state.** The header's summoner/phase/recording readout comes
from a `setTimeout` chain, not `setInterval`: `lcu_status` reads a lockfile
and makes two HTTPS round trips, and a slow tick under `setInterval` would
stack calls on top of each other. The interval scales with game state, and
stretches to 10 s while the window is hidden.

Because that delay is only chosen when the *next* timer is armed, a
`visibilitychange` listener re-polls immediately when the window comes back,
unless a poll is still waiting for its answer: that one picks the visible
interval when it ends, and a second call would start a second chain.
Otherwise the header could show up to 10 s of stale state while the in-flight
timer ran out. The 60 s safety refresh is skipped entirely while hidden: it
rebuilds the whole grid with `innerHTML`, and `library-changed` already covers
real changes. Skipping it leaves its timestamp stale on purpose, so the first
poll after the window returns catches up at once.

**Push for the library.** `library-changed` is one of two backend→frontend
events: the supervisor emits it after a finalize, and `set_retention_policy`
after a deletion. Polling `list_recordings` instead would rebuild the grid
every few seconds and fight scroll and focus.

**Push for updates.** `update-status-changed` is the other. The background
check runs every six hours ([daemon.md](daemon.md#updates)), which is
far too slow to poll for. But *whether the offered update can be installed*
depends on game state, which changes constantly. So `status.ts` also nudges
`update.ts` on a state **edge** and not every tick: without it the Install
button would sit enabled through a whole game and only refuse at the click.

**The release notes are built as nodes, never as markup.** `latest.json` is
fetched over HTTPS but is *not* covered by the update signature; only the
installer it points at is. So everything in the notes is remote text the app
did not write. `renderNotes` therefore drops the `## What's changed` heading,
turns `- ` lines into a list, and makes a paragraph of anything else, with
every string reaching the DOM through `textContent`.

The one exception is emphasis, and it is an exception in *parsing*, not in
trust. GitHub's generated notes end with `**Full changelog**: <url>`, which a
pure-`textContent` paragraph rendered with its asterisks showing. `inlineNodes`
splits those runs into `<strong>` elements built with `createElement` and
filled with `textContent`, so nothing from the manifest is ever interpreted as
HTML. Emphasis is the only inline syntax the notes contain, so it is the only
one handled. An unclosed `**` matches nothing and the line shows as written,
which is the same "shown rather than swallowed" rule the line types follow.

### Command surface

The names and arguments below are the IPC contract and have not changed, but
how they reach Rust has. `bridge.ts` sends all but three of them through a
single `rpc` command, `invoke("rpc", { command, args })`, which `core`'s
dispatch table routes by name
([daemon.md](daemon.md#process-model)).
Callers are unaffected: `call()` takes the same name and the same args object,
and forwards the args untouched.

The pipe transport has its own `DIRECT_COMMANDS`, in `transport/pipe.ts`, which
also holds `quit_app`.

The exceptions are in `DIRECT_COMMANDS` in `bridge.ts`:
`open_recordings_folder`, `open_link_page` and `dev_open_portal` drive the desktop
shell, so they stay in the UI process; `dev_registered_commands` must stay direct because
`devportal.ts` detects the portal's existence by watching that call *reject* in
a shipped build.

> **`src/types.ts` is no longer the source of truth either.** All
> 57 types crossing the boundary derive `ts_rs::TS` beside their serde derives,
> and the generator emits the TypeScript from those. The hand-written
> interfaces in `src/types.ts` are what that replaces.
>
> They agree today, checked rather than assumed: the generated `RecordingRow` uses
> `number` for every `i64`, which is what
> `JSON.parse` actually produces. ts-rs's *default* would have said `bigint`,
> which JSON cannot carry at all; `contract::types::config()` is where that is
> corrected and a test pins it.

> **This whole table is now generated, and `src/lib/contract/` is the output.**
> `cargo run --features contract-gen --bin gen-contract` emits
> `types.ts`, `client.ts`, `events.ts` and a barrel from the Rust declaration,
> and CI runs the same binary with `--check`, so a command added without
> regenerating cannot merge.
> The generated files are committed, which is what lets a frontend developer
> work without a Rust toolchain and makes a contract change reviewable as a
> diff. Biome does not format them: a formatter rewriting a generator's output
> is a loop.
>
> There is deliberately **no Rust-to-TypeScript type map in the generator**.
> The macros resolve the names where they still hold the real types, so
> `dispatch_table!` emits a manifest whose types are already rendered and every
> boundary type answers `ts_rs::TS::decl`. A third list able to disagree with
> the other two is the thing the design avoids.
>
> The generated client's **method name is the wire name**, `list_recordings`
> rather than `listRecordings`. Only the *arguments* are camelCased, because
> that is the only rename serde actually performs, and camel-casing the method
> too would add a second mapping to keep in step.

> **The `Returns` column is no longer the source of truth.** Every
> row of `dispatch_table!` declares its own return type, and the compiler checks
> the declaration against the function, so a wrong one is an `E0308` at the `?`,
> not a silent disagreement. `core::dispatch::contract_manifest()` is where that
> lives now, and the generator emits the TypeScript from it.
>
> This table survives because it carries the one thing the manifest does not:
> **which part of the UI uses each command.** Keep that column accurate. If the
> `Returns` column and the manifest ever disagree, the manifest is right, and
> the column should be corrected to match.

| Command | Returns | Used by |
|---|---|---|
| `list_recordings` | `Vec<RecordingRow>` | library grid |
| `rescan_recordings` | `ReconcileReport` | library toolbar → rescan |
| `backfill_match_metadata` | `BackfillReport` | settings → storage → fill in |
| `resolve_icons` | `IconSet` | library row art, after the list paints; the client card's profile icon |
| `get_recording_markers` | `Vec<MarkerRow>` | review timeline |
| `get_recording_samples` | `Vec<SampleRow>` | advantage curve |
| `get_disk_usage` | `DiskUsage` | library stats bar |
| `get_retention_policy` / `set_retention_policy` | policy / `EnforcementReport` | settings → storage |
| `preview_retention_policy` | dry-run deletion list | settings, while editing |
| `set_pinned` | nothing | the row menu's Pin |
| `delete_recording` | nothing | library card |
| `get_recordings_dir` / `open_recordings_folder` | path / nothing | settings |
| `get_ui_prefs` / `set_ui_pref` | `HashMap<String,String>` / nothing | `prefs.ts` |
| `get_autostart` / `set_autostart` | `AutostartStatus` | settings → background & tray |
| `get_audio_preset` / `set_audio_preset` | `AudioPreset` / nothing | settings → audio |
| `list_audio_inputs` | `Vec<AudioInputDevice>` | settings → microphone picker |
| `get_capture_status` | `CaptureStatus` | settings → advanced → capture; the client card's recorder row |
| `capture_check` | `CaptureCheckOutcome` | settings → capture → "Capture check". Takes about fifteen seconds and holds the recorder, so the window's other calls wait; a refusal is an answer |
| `get_capture_check` | `CaptureCheckReport` or null | the same card: the last report, kept by the daemon |
| `extract_audio_track` | path to a cached sidecar | review player, stem selection |
| `lcu_status` | `LcuStatus` | the title bar's client pill and card |
| `game_state_status` | `SupervisorStatus` | the client pill and card |
| `cloud_get_policy` / `cloud_set_policy` | `CloudPolicy` | Settings → Cloud's "Automatic upload", "Audio" and "Network" cards, over `stores/uploads.svelte.ts` (`policy`, read on connect; the window sends the whole struct back with each change and puts the stored value back on a refusal) |
| `cloud_status` / `cloud_unlink` | `CloudStatus` | Settings → Cloud (`Cloud.svelte`, over `stores/uploads.svelte.ts`); the dev portal's Commands panel drives them too. None returns the device token. `cloud_status` is read in `main.ts`'s `whenDaemonReachable` block, and `cloudAccountChanged` keeps it current; it reads the plan and usage from the upload queue's cache and asks the server only when there is none |
| `cloud_link_start` / `cloud_link_cancel` / `cloud_link_status` | `LinkState` | `LinkPc.svelte`; `cloudLinkChanged` keeps it current |
| `open_link_page` | nothing | `LinkPc.svelte`: a command of the window process, with no argument, that opens the waiting code's address |
| `cloud_link_with_token` | `CloudStatus` | devtools builds only, from the dev portal's Commands panel; the window never sends a token |
| `upload_enqueue` / `upload_cancel` / `upload_retry` / `upload_pause_all` / `upload_resume_all` / `upload_list` / `cloud_delete_vod` | `Enqueued` / nothing / whether a row changed / nothing / nothing / `Vec<UploadEntry>` / nothing | the Uploads view, the library row's Upload button and its menu item (`stores/uploads.svelte.ts`); the dev portal's Commands panel drives them too. Every one is an RPC to the daemon, `upload_cancel` is also the view's Remove for a failed or over-quota row, and `cloud_delete_vod` writes no row and deletes no file |
| `dev_open_portal` | nothing | the header's dev button, and the 🔎 on each library row (which passes a `recordingId` so the portal opens on it) |
| `get_update_status` | `UpdateStatus` | settings → About (version + changelog), and the badge on the gear |
| none | the `updateChannel` pref | the channel dropdown rides `get_ui_prefs`/`set_ui_pref`, so it needs no command of its own |
| `check_for_update` | nothing | settings → About → "Check now" |
| `install_update` | nothing | settings → About → "Install and restart"; ends the process |
| `start_recording` / `stop_recording` / `is_recording` | nothing | registered but unreferenced by the main UI, and since #282 by the dev portal's panels too: they reach the daemon's recorder around the supervisor ([dev-portal.md](dev-portal.md#the-recorder-panel-has-no-manual-controls)). Only the Commands panel can still invoke them |
| `open_game_for_recording` | the game's id | review rail, whenever the player opens a recording; makes the game for a recording from before WS9 |
| `get_game_review` / `save_game_review` | `GameReview \| null` / nothing | review form: load, then the debounced autosave of the whole `ReviewInput` |
| `set_objective_ticked` | nothing | review form → "Reviewing against" |
| `add_takeaway` / `update_takeaway` / `delete_takeaway` / `promote_takeaway` | `Takeaway` / `Takeaway` / nothing / `Objective` | review form → Takeaways |
| `list_objectives` / `create_objective` / `update_objective` / `set_objective_status` | `Vec<Objective>` / `Objective` | Objectives view |
| `split_block` / `merge_blocks` | new block id / nothing | nothing in the UI yet: the block view is WS9 P3. The dev portal's Commands panel drives them |
| `import_review_rows` | `ImportReport` | Objectives view → "Import spreadsheet…", with the rows `reviewform/sheet.ts` parsed from the chosen CSV |

**Start on login is the one setting that is not a pref.** It lives in the
platform's own store (`HKCU\…\Run` on Windows) which the user can also edit
from Task Manager, so `settings.ts` reads it from `get_autostart` when the view
loads instead of from the `prefs.ts` cache, and applies whatever
`set_autostart` reports *back* rather than the value it just sent
([daemon.md](daemon.md#process-model)).
It is one of two rows in the settings form that can come back disabled, when
the build has no autostart control or the read failed.

**The capture row is read-only.** `Settings.svelte` renders the Advanced
group, which holds only this row, in every build. There is one capture
backend, so there is nothing to choose: `Advanced.svelte` renders what
`get_capture_status` reports, which is the backend actually live. The row names
it in words ("Windows capture, hardware encoder", "Windows capture, software
encoder", "Cannot record on this PC", or "Windows capture. The encoder is chosen
when League opens." while the worker is idle), worked out by `settings/capture.ts`'s
`backendWords` from the structured fields and the prefix of
`CaptureStatus::active`. Under it, "For a bug report:" and the daemon's own
string (`CaptureStatus::active`), selectable so it can be copied. An unknown
string shows only that line. The two warnings are below. Earlier releases offered
a choice between two backends here and stored it under `capture_backend` in
`settings_kv`; nothing reads that key now, and a row left there is ignored.

**The refusal.** When `CaptureStatus` has `unavailable` set (a Windows below
build 19041), the daemon holds a recorder that refuses every game, and the row
shows a warning callout: "Nothing will be recorded", with the daemon's reason
(`settings/capture.ts`'s `refusalNote`).

**The software-encoding notice.** When `CaptureStatus` has
`software_encoding` set, the row shows a warning callout
(`settings/capture.ts`'s `softwareNote`) that recording is encoding in
software, because of the reason that field carries (the one the daemon's
line gives, #296), and costs more CPU: the UI's third of [capture.md](capture.md#encoders-and-defaults)'s rule that
the own backend's software fallback is never silent. The own backend only
learns its encoder when the League client opens, long after the view first
reads the status, so `status.svelte.ts` calls `refreshCaptureStatus` on every
game-state edge, next to `refreshUpdateStatus`; it does nothing until the view
has read the status once. The daemon keeps the flag set after the client
closes, so the notice is still there when Settings is opened after a game.
Every string in it that came from the daemon is interpolated, never rendered
as markup.

### Event surface

The other half of the contract. Commands are
the UI asking; events are the daemon telling. Before, the second kind
existed only as string constants at each `Emitter::emit` call site
(`LIBRARY_CHANGED_EVENT`, `UPDATE_STATUS_EVENT`), mirrored by hand in
TypeScript.

`contract::events`'s `contract_events!` table is now the single declaration.
Each row is `Variant { field: Type, … } => Topic`, and the enum, `topic()`,
`event_names()` and `event_manifest()` are all generated from it, so a variant
cannot be added without a topic, because that is a syntax error rather than a
convention.

> **Appendix B calls this "a small derive"; it is a `macro_rules!` instead.** A
> real derive needs a proc-macro crate, which would mean making `src-tauri` a
> workspace and taking `syn`, `quote` and `proc-macro2` to produce output a
> declarative macro produces already. `dispatch_table!` is the precedent: it
> declares the command half and emits its manifest beside it. The plan's output
> is unchanged; only the mechanism is.

Events are internally tagged, so one arrives as
`{"type":"stateChanged","state":"Recording","sinceMs":…}` and a generated
client gets a discriminated union it can switch on exhaustively.

**A client subscribes by topic, never by event name.** That is what lets a
variant be added to an existing topic without a client change.

| Topic | Carries | Subscribed by |
|---|---|---|
| `recording` | `StateChanged`, `RecordingStarted`, `RecordingStopped`, `MarkerAdded`, `SampleBatch`, `CaptureProblems`, `RecordingSettled` | main UI, dev portal |
| `lcu` | `LcuPhase` | main UI, dev portal |
| `library` | `LibraryChanged`, `MatchSummaryPatched`, `RetentionRan` | main UI, dev portal |
| `update` | `UpdateStatus` | main UI, dev portal |
| `cloud` | `CloudAccountChanged`, `UploadStateChanged`, `UploadProgress` | main UI (`stores/uploads.svelte.ts`), dev portal |
| `daemon` | `DaemonShuttingDown`, `Lagged` | dev portal; the transport handles `Lagged` itself by re-`hello`ing |

Three details are load-bearing:

- **`SampleBatch` is a batch on purpose.** A 35-minute game produces about
  2,000 advantage samples, and 2,000 notifications is a frame-rate problem in
  the UI for data drawn as one line.
- **`recording_id` is `Option<i64>` while a game is in flight.** The library
  row is written at finalize, so nothing has an id until then; a client
  correlates on `RecordingStarted.file_stem` until `RecordingStopped` names the
  row. That field is the stem rather than a path because `Recorder::start`
  returns `Ok(())`, so the file it wrote, extension included, is only known when
  `stop` returns.
- **`LcuPhase.phase` is `None` exactly when no client is running**, which is a
  different statement from `GameflowPhase::None`, which is a client sitting at
  the front page. A test pins the two apart.
- **`CaptureProblems` is once per recording, and only for a failure** (#10), with
  one stated exception: `waitingForWindow` is no recording and not a failure,
  once per wait for the game window. It
  follows `RecordingStopped` with the row's id, or stands beside a crashed one
  with no id when there is no recording (`notStarted`, `notSaved`). It carries
  the Windows build and a list of tagged `CaptureProblem`s whose `reason` is a
  Windows call's own message: untrusted text. A source the preset names that
  was simply not there is not a failure and is never in it ([decision 0011](decisions/0011-failure-shown-absence-not.md)). It is the fourteenth event; the other additions past Appendix B's
  twelve are `ShowUi` and `RecordingSettled`, the fifteenth. The four cloud
  events (`CloudAccountChanged`, `CloudLinkChanged`, `UploadStateChanged`,
  `UploadProgress`) make nineteen, on a sixth topic, `cloud`: `UploadProgress` comes up to twice a
  second during an upload, and on `library` it would wake every library
  listener that often. Their payloads and every place they are published from
  are in [cloud.md](cloud.md#contract-additions).
- **`RecordingSettled` is once per recording, from the pass that settled it**
  (`settle`, [recording-pipeline.md](recording-pipeline.md) section 4b). It
  carries the row's id and means no step after capture is pending: the file
  will not change again. **It is never sent** for a row migrated as settled, an
  import, or a recording that the finalize or recovery wrote with nothing
  pending (no samples and no game id). A crash
  between the last state write and the publish loses it, so a reader takes the
  states (`remux_state`, `trim_state`, `summary_state`) from the row at start
  and uses the event for what settles afterwards.

**Q7 is answered by the code rather than left open.** Issue #73 asks whether
`LcuPhase` carries the full `gameflow-phase` enumeration or "the subset
`lcu/gameflow.rs` models today". There is no subset: `GameflowPhase` already
names all fourteen phases the LCU defines and carries `Unknown(String)` for
anything a client update invents. The state machine *consumes* a subset, in
that `is_game_running_phase` matches two variants, but that is a reader
narrowing a full type, not a narrow type. So the event carries it whole.

### What emits them

The daemon gives the sink and the notifier to `Supervisor::with_callbacks` as
the supervisor is built, in `Callbacks::on_contract_event` and
`Callbacks::on_event`. They are closures the daemon makes, so `cargo test`
never builds them, which is what keeps Tauri's Wry window machinery, and the
whole Win32 GUI import stack behind it, out of the test binary. The sink is a
type-erased boxed closure, never an `AppHandle`
([supervisor.rs](../src-tauri/src/state_machine/supervisor.rs)'s `Callbacks`
comment records what happens when that rule is broken: the test binary died at
load with `STATUS_ENTRYPOINT_NOT_FOUND` before running a single test).

Everything goes out on one Tauri event, `event`, because the contract's own
discriminant is `type` and that is what a client switches on. The older channels (`library-changed`, `update-status-changed`) still fire beside it.

| Event | Emitted from | Wired |
|---|---|---|
| `StateChanged` | `dispatch_one`, on transitions that actually move | yes |
| `LcuPhase` | the gameflow watcher, and `stop_gameflow_watch` for `client_present: false` | yes |
| `RecordingStarted` / `RecordingStopped` | `start_recording` / `stop_recording` | yes |
| `MarkerAdded` | `on_snapshot`, one per marker a poll produced | yes |
| `LibraryChanged` | `emit_library_changed`; `settle/run.rs`, after a remux or trim state is stored | yes, `Finalized` and `Edited` |
| `RetentionRan` | the post-finalize enforcement pass | yes |
| `UpdateStatus` | `record_update_result` in `lib.rs` | yes |
| `SampleBatch` | nothing yet | no: the 5 s window needs a *subscriber* to batch for |
| `MatchSummaryPatched` | `settle/run.rs`, when the deferred patch lands | yes |
| `RecordingSettled` | `settle/run.rs`, from the pass that took a recording from owing a step to owing none | yes |
| `DaemonShuttingDown` | `daemon/mod.rs` and `daemon/update.rs`, as the daemon goes away | yes |
| `Lagged` | `daemon/rpc.rs`, when a subscriber fell behind the broadcast | yes |

Declaring an event nothing emits yet is the point rather than an oversight: the contract
is what the surface *is*, not what happens to be connected. They carry
`cfg_attr(not(test), allow(dead_code))` meanwhile, as `CLAUDE.md` describes.

**`SupervisorEvent` is not a second declaration of the wire.** It is internal:
it triggers the `library-changed` push, it carries
what a toast needs to describe itself, and it is deliberately absent from
`contract::types`' boundary list because it never crosses IPC. One declaration
of what crosses, one internal callback for what does not. Notifications are raised by the daemon.

**A marker published live is provisional.** `video_time_s` comes from the
alignment known at that poll, and a later poll can improve it, so a marker on
the wire mid-game can sit a fraction of a second from where the same marker
lands in the database, which resolves every marker against the final alignment.
The live value draws a timeline while the game runs; the row is what the library
reads.

### The snapshot, and why it is not a replay

Commands answer questions and events announce changes, which leaves one gap: a
client that has just connected knows nothing, and a client that reconnects after
a dropped pipe knows something out of date. `contract::snapshot::Snapshot` is
the answer to both. A client gets exactly one, then a stream of events, and it
**never replays history**. There is no backlog to drain, so there is no way to
be subtly behind.

| Field | Kept current afterwards by |
|---|---|
| `state` | `StateChanged` |
| `lcu` | `LcuPhase` |
| `currentRecording` | `MarkerAdded`, `SampleBatch` |
| `update` | `UpdateStatus` |
| `prefs` | nothing; the UI writes these and owns the echo |

The snapshot and the event surface describe the same state deliberately. A
field with no event would go stale without saying so, and an event with no
field would leave a reconnecting client with no baseline to apply it to.

**`seq` positions it in the stream.** An event numbered at or below it is
already reflected in the snapshot and is dropped; the first event a client
applies is `seq + 1`. Without that, a snapshot assembled while events were in
flight would be applied over newer state. The counter belongs to the transport, so `assemble` is handed one rather than inventing it.

**`lcu` is handed in for a sharper reason.** `core::lcu_status` is async,
discovers the lockfile itself and makes two HTTPS round trips; its own doc calls
it a smoke test. Putting that on every connect would make the handshake cost a
network request, and would re-derive what the state machine already knows from
`lcu::gameflow::watch`.

**`state` is the bare `GameState`, not `SupervisorStatus`.** The latter also
carries `last_finalized`, which is a whole recording including every marker of
the last game. A message sent on every connect must not grow with the length of
a game, and "what did the last game produce" is a library question that
`list_recordings` and `get_recording_markers` already answer. What is live
rather than stored is in `currentRecording`, which carries the file stem, the
running marker and sample counts, and the alignment offset (`null` until the
game clock is first seen to advance, which is not the same as `0`).

The type is declared for the same reason an event nothing emits yet is, which the table above records.

## The title bar

The main window has no native title bar (`lib.rs::create_main_window` builds it
with `decorations(false)`; [decision 0022](decisions/0022-window-draws-its-title-bar.md) has why).
`shell/AppBar.svelte` is the title bar instead, the full width of the window
and 44px tall:

```mermaid
flowchart LR
    BRAND["brand + version"] --> TABS["Library · Objectives<br/><small>tabs; the review lights Library</small>"]
    TABS --> FILL["empty bar<br/><small>drag here</small>"]
    FILL --> PILL["ClientStatus<br/><small>account pill + hover card</small>"]
    PILL --> ICONS["settings (update dot)<br/>dev portal, devtools only"]
    ICONS --> WC["WindowControls<br/><small>minimise · maximise · close</small>"]
```

- **The whole bar drags the window.** The header carries
  `data-tauri-drag-region="deep"`, and Tauri's drag script treats any button,
  link or element with a `tabindex` inside it as a hole, so the tabs and the
  pill need no marking. Double-clicking the bar maximises, which is the drag
  script too. The four window permissions this needs are in
  `capabilities/default.json`.
- **Close is `close()`.** `WindowControls.svelte` raises `CloseRequested`
  like the native button did, so close-to-tray, close-the-window and the quit
  prompt (`on_window_event` in `lib.rs`) are untouched. Outside Tauri the
  controls are left out.
- **The body does not scroll; `.app-scroll` does.** `<body>` is exactly the
  window, `#app-root` is `display: contents`, and everything under the bar
  (the two strips and the views) sits in one scroll box. A page scrollbar
  would otherwise run the window's height, through the bar and past the close
  button. The review's fitted layout takes its height from that box, and
  `Review.layout.test.ts` builds the same shell and fails if the box scrolls.

### The client pill

The pill shows the account and nothing else: the Riot ID, with the tag drawn
quieter, or "Connected" when the client has not said who is signed in. Without a
client it says "Checking client…" (before the first poll), "League closed" (no
lockfile) or "Can't reach client" (the client refuses); "Status unavailable"
when the poll itself failed. What the recorder is doing is the status bar's
([below](#the-status-bar)). `status.svelte.ts` keeps polling and writes the raw
`LcuStatus` and `SupervisorStatus` to `stores/client.svelte.ts`;
`lib/shell/client.ts` words them, and **the LCU's own phase names are never
shown**. The card's "Phase" row is where the phase is:

| LCU phase | Card's "Phase" row |
|---|---|
| `None` | In the client |
| `Lobby` | In a lobby |
| `Matchmaking` | Searching for a match |
| `ReadyCheck` | Accept or decline |
| `ChampSelect` | Champion select |
| `GameStart` | Loading screen |
| `InProgress` | In game |
| `WaitingForStats` / `PreEndOfGame` / `EndOfGame` | Waiting for stats / Honor and progression / Post-game lobby |
| `Reconnect` | Reconnect available |
| anything else, including `Unknown("…")` | the value split into words |

**The card** opens on hover or keyboard focus, and a click pins it until the
next click, Escape or a click elsewhere. It shows the Riot ID with the tag
drawn quieter, the account's profile icon, a five-step track (Lobby, Queue,
Select, In game, Post) outside the home screen, the phase, the recorder, and
the last recording's champion, result and age. **The recorder row says Ready**
unless there is something to say: "Recording" (in `ok`, like the status bar's dot) or "Saving…", "Not running" or
"Restart needed" when this window has lost the daemon, "Can't record" when the
capture backend cannot run here (`settings/capture.ts`'s `refusalNote`),
and "Software encoding" when the own backend fell back (its `softwareNote`).
The reason is the chip's tooltip. The capture status is read once the daemon
is reachable, since Settings only reads it when that view opens.

## The status bar

`shell/StatusBar.svelte` is a one-line footer under `.app-scroll`, on every view:
28px tall (`h-7`), a hairline border on top and the window's `bg` colour, from
tokens only. The owner approved it in the drafts of 2026-12-11
([decision 0032](decisions/0032-status-bar.md)). Nothing new crosses the
boundary: no command, no event.

| Zone | Says | Comes from |
|---|---|---|
| Left | a dot and "Waiting for a game"; green and "Recording" with the running time (`24:31`, tabular figures); a spinner and "Saving recording…"; "Can't record", "Not running", "Restart needed" or "Status unavailable" in `warn` | `recorderStatus` in `shell/client.ts`, over `client.game` and `client.elapsed` (the 1.5 s `game_state_status` poll), `daemon.health` and the capture status |
| Middle | one line about uploads, and the queue popover | `uploadLine` in `cloud/line.ts`, over `uploads.entries`, `uploads.status` and `uploads.progress` |
| Right | "Disk 199.3 GB free" and, while linked with a plan and a usage, "· Cloud 1.2 GB of 5.0 GB" ("· Cloud N GB · no limit" for a plan with no limit) | `storageParts`: `library.usage.free_bytes` (`get_disk_usage`) and `CloudStatus.usage` and `plan.quota_bytes` |

A divider separates the left zone from the middle. The clock sits outside the
live region, so a screen reader is not read a new time at every poll. The free
space is as fresh as the library's disk read (on mount, at a game's end, by the
60 s sweep and after settings changes), and a volume the daemon cannot read
reads as "Disk 0 MB free", as the library's own figure does.

**The middle line is one pure function, and the first rule that matches wins.**
A row's wait is read before its state, with the Uploads view's words
(`cloud/words.ts`); cancelled rows are ignored.

1. Hidden: nothing before both `upload_list` and `cloud_status` have answered,
   and nothing when the PC is not linked and there are no upload rows. The
   window cannot tell "never linked" from "unlinked", so rows are what tell them apart.
2. Not linked: "This PC is not linked", "N uploads wait", **Link in Settings**.
3. Failed: "N uploads failed" (`loss`; `warn` when every one is a recording too
   large for the plan, as its badge is), the name and short reason of the first
   that gave up, or of the first too large when none did ("first" in queue
   order), **Open Uploads**.
4. Storage full: "Cloud storage full" (`warn`), "N uploads wait for space · 4.9
   GB of 5.0 GB used" (the figures only when the plan and usage are known),
   **Manage**.
5. Paused by the user: "Uploads paused", "N waiting", **Resume**.
6. Paused for a game: "Uploads paused for the game", "{name} at 47%".
7. Uploading: "Uploading {name}", a progress bar, the percent, the rate, the time
   left and "N more queued".
8. Retrying: the name and "Attempt 3 did not go through. Next try at 12:14".
9. Waiting: any other live row (a trim not done, no disk space, an old
   version, a read-only account, a changed address, or a row behind another
   with nothing in flight): the name and its sentence.
10. Done: "All uploads done", or "Nothing in the queue" when nothing has ever
    finished. It carries no time: `UploadEntry` has no finish time.

**At 960px** the left and right zones are `flex-none whitespace-nowrap`: they
never shrink or wrap. In the middle the muted detail truncates first, then the
lead, down to 4rem; the progress bar, the percent and the action button never
shrink. No zone is hidden. `StatusBar.layout.test.ts` draws every fixture
(`src/status-bar-fixtures.ts`) from 960 to 1280px and at 1920px and fails if the
bar is not 28px, if anything but the popover leaves it, if the right zone wraps
or is clipped, the left is truncated, the action is cut or the lead is under
4rem. Opening a section of Settings from the bar is `openSettings` in
`stores/settingsSection.svelte.ts`.

**The popover** opens on a click on the line, never on hover, upward from the
bar (`card shadow-lg`, 20rem wide). Its header has "Uploads", the Pause all or
Resume all button and an "Open Uploads" link; below are up to four rows of the
queue (the recording, then the percent or the state's word, a bar under the
one in flight, and a muted second line) and "and N more". It closes on Escape,
on a click outside, or when an action is chosen. The Escape handler is on the
popover's own root and acts only while it is open, so a closed popover never
swallows the key the review's hotkeys listen for on `document`. The line's
Resume and the popover's Pause all / Resume all are disabled while the
recorder is away (the Uploads view's rule); Open Uploads, Manage and Link in
Settings only change the view and stay enabled. DESIGN.md has no menus section,
so the popover's look is the client card's, opened upward.

## Routing and the tray

`router.ts` owns which view is showing. `initRouting` adds two entry points the
tray needs: a `#settings` URL fragment read once at startup, for a window the
tray has just created, and a `navigate` event for a window that already exists.
A `#review` fragment is ignored, because the review view with no recording
loaded is not a state worth restoring into. `#game`, the review form's
fragment before it moved into the player, is no longer a view and is ignored
like any other unknown fragment; `#objectives` opens that list and `#uploads` opens the upload queue.

## The root, and how it mounts

One Svelte root is mounted beside the static shell in `index.html`, and the arrangement below is how the two agree on what is showing.

`router.ts` owns the join, because it already owned the only question the two
halves had to agree on, which is **which view is showing**. A second module
toggling `hidden` is the exact failure `showView` was written to end, and a
Svelte root that hid its own siblings would have been that failure with a
compiler in front of it.

| Export | What it does |
|---|---|
| `mountApp(component, host)` | brings the root up, once; a second call is refused rather than duplicating the tree |
| `unmountApp()` | takes it down, resolving `true` if there was anything to take down |
| `appMounted()` | whether it is currently up |

**A view registers itself.** There is no markup to look up any more, and a
Svelte view has no id to look up before it renders, so `App.svelte` hands its
node to `registerView` on mount. That
happens *after* `initRouting` has read the URL fragment, which is why
`registerView` sets `hidden` from the current view rather than trusting the
node's default: a window opened at `#settings` would otherwise show the
settings section and the library at once.

**The root goes up once and stays up.** It is deliberately not driven from
`showView`: `mount` and `unmount` destroy component state, so tying them to
view changes would throw away a view's scroll position and in-flight requests
every time the user glanced at Settings. Visibility stays what it has
always been, the `hidden` attribute on the host. `unmountApp` exists so that
mounting is reversible, which is what makes the root testable; nothing calls it
in normal use.

`main.ts` mounts last, after every `init*` has run, so a component throwing on
the way up cannot take a working frontend down with it. `src/main.boot.test.ts` loads the shipped `index.html` and the real `main.ts` together, dispatches `DOMContentLoaded` and asserts nothing threw and the Svelte root mounted, because no other gate looks at whether the frontend boots.

### What is not a component

`index.html`'s body is one `<div id="app-root">`; `App.svelte` renders the app bar, the daemon and capture strips, the views, the quit dialog and the toast. State lives in `stores/`, and the shell components are under `shell/`.

Two modules stay vanilla and are meant to: `main.ts` composes, and
`desktop.ts` suppresses browser behaviours at the document level. None of them is a view and none of them looks up an element.
Beside them sit the shared libraries the components import: `bridge`, `format`,
`icons`, `prefs`, `router` and `types`. They are modules rather than markup and
were never what "vanilla" meant here.

**The one deliberate exception in `<head>`.** The two stylesheets stay plain
`<link>`s, so both are in place before first paint. A stylesheet that arrived
over a JS import would paint unstyled first. See "Theming".

### The player is an island, and the island has a coastline

The player is not the same shape as the other views.

**A `<video>`'s position is not state.** `currentTime` changes sixty times a
second while playing, the element is its own source of truth, and every seek is
a command rather than an assignment. So the page holds a real element
reference and talks to it directly: the rAF playhead loop, the pointer-capture
scrubbing, the stem `<audio>`, fullscreen and the visibility pause are all
imperative and stay that way. The element reference and that imperative code
live in the `Player` rune store (`lib/review/player.svelte.ts`), one per
mounted page, with the sound in `PlayerAudio` and the note editor in
`NoteComposer` beside it. `Review.svelte` is markup and wiring over them.

What changed is that the island now has a defined coastline.

| Crosses the boundary | Direction |
|---|---|
| `playhead` (one number, from the rAF loop) | out, to `Timeline` |
| `review.window` | in, from the store |
| `markers`, `samples`, `metric` | in, from the store |
| `seekTo`, `onscrub` | in, as callbacks |

One number leaving per frame is the smallest seam that still lets the timeline
be declarative, and the timeline is the part that benefits most: its five graph
states used to be five early returns writing different text into three
different elements, and are now one `graphView` call returning which of five to
render.

**The store holds the recording, never the player.** `currentTime`, `paused`,
`volume`, the selected track and the fullscreen state all live in the `Player`
that holds the elements that own them. A `Player` belongs to the page that made
it and is not a shared store: putting any of this in `stores/` would be
claiming it is shared, and nothing else has any business reading it.

Two small corrections fell out of testing. `seekTo` and `togglePlay` both
guarded on `Number.isFinite(video.duration)`; they guard on
`review.window.span > 0` now, which is the same fact read from the side that
everything else in the component already reads, and is the reason an empty
window makes them no-ops rather than seeking to zero.

The `[` / `]` / `d` / `D` hotkeys are **the only marker navigation available in
fullscreen**, because the rich timeline is outside `.player-wrap` and is
therefore not rendered there. `lib/review/hotkeys.ts` is the decision and
`Player` acts on it, which is what finally made the guards testable: a
focused `<button>` must not swallow the arrows, because a timeline glyph
reached with Tab is one.

### Settings, and the three things that outlived it

Settings is a page heading, a list of nine sections down the left and the chosen section on the right as a card with a header. The list is Appearance, Audio, Capture, Background & tray, Notifications, Storage, Cloud, Advanced and About, each button holding the component of the same name (`Capture.svelte` holds two cards: "Video", with the video quality control and a table of what each level costs, over `lib/settings/video.ts`, and "Capture check" (`CaptureCheck.svelte`, over `lib/settings/captureCheck.ts`), a button that runs `capture_check` and the last report under it, from `loadCaptureCheck` and `runCaptureCheck` in the settings store); About holds `Update.svelte` and `UpdateNotes.svelte` too, over `lib/stores/update.svelte.ts`. The current section is local state in `Settings.svelte`, `Appearance` first. Every section stays mounted and the others are `hidden`, so each keeps its effects and timers (the Storage preview's debounce, the daemon-gated loads). While an update is on offer the About item carries the app bar's dot, since the view opens on a section that does not show it.

A section is `SettingsSection` (the card and its header), its rows are `SettingRow` (label and hint left, control right), and a note inside one is `Callout`. `controls/Select.svelte` is the select Settings and Objectives use: a `<select>` with a chevron, whose other props land on the `<select>`. Where the webview has the customizable select (`appearance: base-select`, Chromium 135) the open list is drawn from tokens by `.select-base` in `main.css`: a `surface` list, a `border-strong` edge, `raised` on the highlighted option, and on the chosen one `raised` with its inset ring. The open list is new and not in DESIGN.md. A webview without it keeps the native list and the chevron. Focus moves onto an `<option>` while the list is open; Enter, Space, Alt+ArrowDown, ArrowUp and ArrowDown open it (ArrowDown no longer changes the value of a closed select), type-ahead and the arrows move the highlight, Enter chooses and fires `change` once, and Escape closes with the value unchanged and focus back on the select (`Select.layout.test.ts`). The focused option keeps the `accent` focus ring, a mouse-opened list included. The library toolbar's two selects and the note editor's kind select are raw `<select>`s and keep the native list.

Three things sit beside it that are not part of the view:

**`status.ts` owns the poll timer and the app bar's two pills.**

**`appbar.svelte.ts` exists because the header is not a view.** The settings button and the update dot belong to the app bar, so a plain module toggles them. It uses `$effect.root`, which is what lets a plain module read a rune; the root is never torn down, which is right for elements that live as long as the window.

**Preferences are mirrored, not moved.** `prefs.ts` still owns them, still
writes through `savePref`, and still keeps the localStorage cache that is
readable before first paint. The store holds a reactive copy so controls
can bind to it, and `syncFromPrefs` fills it in when SQLite answers, which is
the same moment `settings.ts` used to re-apply every control by hand.

#### What `test-setup.ts` shims, and the one that is opt-in

`ResizeObserver`, `<dialog>`'s `showModal` and `close`, and an
inert `HTMLMediaElement`. All three are worth knowing about:

**`showModal` is overridden unconditionally.** jsdom *defines* it and then
throws from it, so a `typeof` guard installs nothing and the dialog silently
never opens.

**`HTMLMediaElement` does not play, and queues `pause`.** Nothing advances
`currentTime`; `play()` flips `paused` and fires `play` at once; `pause()`
flips `paused` at once and queues its `pause` event in a microtask; and
`load()` or assigning `src` drops a queued `pause` and fires none. A test
that depends on what the `pause` event does waits a microtask.

**`ResizeObserver` never fires on its own, and `resizeTo` is how a test makes
it.** Every element in jsdom is zero pixels wide, so an observer that invented
a callback would be inventing a layout, and every assertion downstream would
be measured against a number nobody chose. `resizeTo(element, width)` sets the
property and notifies whoever is observing it, which is what `bind:clientWidth`
needs, and it goes **in the test**, next to the assertion that depends on it.
That is the difference between stating an assumption and hiding one. It is
also what makes the marker glyphs reachable at all: `clusterMarkers` measures
in pixels and correctly returns nothing at zero width, so before it there was
no way to test the cluster tooltip through the component.

### Player tests that run in WebView2

The player's unit and component tests run in jsdom (`player.svelte.test.ts` and
the other `review/` tests), whose `HTMLMediaElement` plays nothing (above).
`scripts/player-webview2.mjs` is the only check that plays a file in WebView2,
in Windows CI only: a recording plays, leaving and reopening shows Play on a
paused video with the controls drawn, and a minimised window, and one hidden by
the close button, hides its page and has the player pause the video and resume
it. What WebView2 does with the queued `pause` event is recorded in the job log
([ci-and-releases.md](ci-and-releases.md#the-player-is-checked-in-webview2)).
`scripts/player-report.mjs`, which words those records and judges the two
trips out of sight, is tested by vitest.

### Two type gates, not one

`tsc` does not look inside `.svelte` files at all. `npm run check:svelte` is
therefore a separate CI gate from `npm run typecheck`, and it landed with the
first component rather than after it: without it the type gate would narrow
silently, view by view, as the migration proceeded. See
[docs/ci-and-releases.md](ci-and-releases.md) for why neither is spelled
`npx tsc`.

One consequence worth knowing before it costs an afternoon: **a `.svelte` file
needs a `<script>` block even when it is empty.** `svelte2tsx` emits a typed
component for a file that has one and an untyped one for a file that does not,
so deleting an empty block turns the importing module's `import` into an
implicit `any`. The error is reported against the importer and never mentions
the component.

## Uploads

`stores/uploads.svelte.ts` holds the queue (`upload_list`) and the account (`cloud_status`) as the daemon last said them: both are null before the first answer, and the views say "Reading the queue…" and "Reading the account…". `uploadProgress` sets the row in flight's figures; `uploadStateChanged` with a state of null removes the row, and any other state patches the row and reads the queue again, because the wait is not in the event (reads that pile up are folded into one more); `cloudAccountChanged` replaces the account; `cloudLinkChanged` replaces the link attempt; `lagged` re-reads the queue, the account and the attempt. When the daemon goes away the last answer stays on screen and the actions are disabled while its health is known and is not `connected`. The words are in `lib/cloud/words.ts`, pure and tested: the wait is read before the state, so a row backing off is Retrying whatever its state, and the row in flight is the one with no wait. The window never holds a device token or a device code.

## Screenshots of every view

`src/lib/App.screenshot.test.ts` mounts the whole window (`App.svelte` over the
mock transport, no daemon) in the layout gate's Chromium and compares each state
with a PNG in `screenshots/`. It runs under `vitest.screenshots.config.ts`, so
`npx vitest run` needs no browser. `just screenshots` rewrites the images;
`just test-screenshots`, part of `just check` on Linux, compares them with
`--update=none`, so a missing image fails instead of being written.

**What is captured**, each at 960×640 and 1920×1080 (114 images, 57 states): the library
empty and with rows, a row with no upload under the pointer (the Upload button), the uploads view with every kind of row, paused, and empty on a PC that is not linked, the review page with markers, with notes, with the scoreboard, with the key help open, with the player's controls (the recording still being finished, given a length) and with the video error under a path like a real one, each settings
section (the About one with the update notice; Cloud linked, linked with no plan, unlimited (the owner plan), with the Automatic upload card, the Audio card and the Network card in view, not linked, and with a code waiting, waiting while the server cannot be reached, expired, refused for too many devices and offline at the start; each image shows one section,
chosen through the list as a person would), the objectives, the client card
closed, in champion select and recording (each with the Kage account linked and named), linked without a name and not linked, the status bar's upload line in each of its states (`status-bar-*`: done, uploading, paused for a game, retrying, failed, storage full, not linked, paused by the user, paused on a metered connection and hidden) and with its popover open,, the Close button's list open (`settings-close-button-open`), and an info and an error toast. Every other image shows the bar too, on its own view. The
smallest size is the window's `min_inner_size`. The wide one is the most common
desktop resolution and is well past the 1120px column cap, so it shows
the capped layout. With no native title bar the viewport is the window's inner
size. There is one theme, so each state is recorded once.

**Two states the task names do not exist as such.** "A library row with a missing
file": `db::reconcile` removes a row whose file is gone and no row field marks
one, so the window shows an unreachable file only as the review page's "couldn't
be played" panel, which is in every image of an open review whose file the page
loads. That panel takes the player's controls away, so `review-controls` is the
image with the bar and its event dots. "The setup state": the window
has no setup view. The empty library with League closed is the first launch.

**Linux, x86_64 only.** Fonts and rasterisation differ between systems, so the
config refuses to load elsewhere and an image made on Windows or macOS is never
committed. Chromium's fontconfig file (`fixtures/fonts/screenshots.fonts.conf`)
declares no font directory, so Chromium takes no font from the machine and
every glyph comes from a font the window bundles: IBM Plex Sans and Mono,
loaded by `main.css` and waited for by `src/layout-fonts.ts`. What is left that can differ is the Chromium build (fixed by the
Playwright version in `package-lock.json`) and the CPU.

**What is fixed.** The clock (`Date` only, set to 2025-08-20 12:00 UTC, so
relative dates read the same and timers keep running); locale `en-GB`, time zone
UTC, dark colour scheme and scale factor 1; animation, transitions and the caret
(a style block, over `reducedMotion`); ids (the window draws none, and the
mock's counter starts afresh with the file); the pointer (nothing is clicked
except through the DOM, and only `library-row-upload-hover` moves it, then moves it away, so no hover state carries over). The art is
placeholder tiles: the mock has no `resolve_icons`, so the suite answers it with
a flat colour per key. The review's duration is set by the suite
(`setDuration`, with the row's own length), because no file plays and the timeline would draw
nothing. The version in the title bar and in Settings is `0.1.0`, set by the
suite's config whatever `package.json` says, so a release changes no image. `.video-error code`, which holds the test server's port, is masked,
except in `review-video-error`, whose address has none.

**The tolerance** is pixelmatch's: `threshold: 0.1` per pixel, anti-aliased
pixels ignored, and no mismatched pixel allowed. If a run differs from the
last on one machine, something is not pinned; fix that rather than loosen this.

**Glyphs the images do not show.** The suite loads no system font, so a glyph
Plex does not have draws as blank space. Look at an image before relying on an
arrow or an emoji in text (the “→” in “Settings → Cloud” and “Account → Devices” is one that draws as a box here; the words are the owner's and are kept); every control and marker is a lucide icon, which
draws. No font is added.

**A new state** is an entry in `STATES` in `src/screenshot-states.ts`, which the token test shares; `just screenshots` writes
its images. Every image carries the settings button's dot, because the mock
offers an update by default.

## Theming

There is one theme, dark, and one stylesheet. `index.html` links
`src/lib/styles/main.css` in `<head>`, so it blocks render and is in place before
first paint. **Nothing else should load it.** A second `<link>`, or a JS `import`
inside a component, arrives after first paint. The screenshot suite and the two
layout tests import it, because they do not load `index.html`. `dev.css` styles
the dev portal and loads only from `dev.html`; `index.html` links no `dev.css`
and `dev.html` no `main.css`, which `src/style-hooks.test.ts` asserts.

**What `main.css` holds.** Tailwind's theme, preflight and utilities, then
`ninja-design/theme.css` and `ninja-design/base.css`, the tokens and base rules
shared with the site, then the bundled fonts, then the shared utilities below
and the few rules a window needs that a page does not. Everything sits in a
layer, declared as `theme, base, components, utilities`. Preflight is in the
base layer, so it resets margins, headings, lists, images and buttons, and its
`[hidden]` rule (`display: none !important`) still beats a class that sets
`display`. In the base layer are also the window's selection rules (`:root` is
`user-select: none`; paths, IDs, form fields, code and the saved takeaway,
objective and note text are selectable), `body` as a `100vh` column that never
scrolls, and `#app-root` as `display: contents`. In the components layer are
`.app-scroll`, the box under the title bar that scrolls, and `.app-main`, the
views' column (`max-width: 70rem`, the old 1120px). It is not called `container`,
which is Tailwind's own utility.

**The three shared names are `ninja-design`'s.** `--font-sans`, `--font-mono`
and `--ease` were in both the old tokens and the package; the old tokens are
gone, so `font-sans` and `font-mono` resolve to `'IBM Plex Sans', system-ui,
sans-serif` and `'IBM Plex Mono', ui-monospace, monospace`.

**`body` is `ninja-design`'s 14px with a 20px line height.** The root stays at
the user agent's 16px, so a `rem` size does not move; text that inherits the
body's size went from 16/24 to 14/20.

**Fonts.** IBM Plex Sans and IBM Plex Mono, weights 400 and 500 only (no weight
is above 500), from `@fontsource/ibm-plex-sans` and `@fontsource/ibm-plex-mono`
(OFL-1.1, allowed in `deny.toml`). `main.css` imports each package's `400.css`
and `500.css`. Every `@font-face` there carries its subset's `unicode-range`, so
a window loads only the woff2 files its strings need, and every subset Plex
ships (Latin, Latin Extended, Cyrillic, Greek, Vietnamese) draws in Plex. Vite
bundles the files into the build; nothing is fetched at run time. The single
subset files (`latin-400.css` and the like) have no `unicode-range` and are not
used. `font-synthesis` is off, and `b`, `strong` and `th` are 500, so a weight
above 500 never draws.

**What `ninja-design/base.css` adds beyond `body`:** an `outline-color` of
`--color-accent` on every element, a `:focus-visible` outline, and
`html:has(dialog:modal) { overflow: hidden }`. The focus rule sets no
`border-radius`, so the outline follows each control's own `rounded-*` corner.

**Colour.** Two checks keep the window to the design's colours. `just colours`
(`scripts/colour-literals.mjs`) fails on a colour literal in `src/` (a hex, an
`rgb()`, `hsl()`, `oklch()` or other colour function with a figure, a CSS named
colour in a value position, or a Tailwind default-palette utility such as
`bg-slate-500`). It skips comments, the dev portal (`src/dev/`,
`src/lib/components/dev/` and `src/lib/styles/dev.css`) and `*.test.ts`, which
do not ship, and checks its own matcher on planted strings before it walks.
`src/lib/App.colours.screenshot.test.ts` renders every state the screenshot suite
has, at both sizes, and fails on any element whose computed colour (text,
background, the drawn borders and outline, and `fill`, `stroke` and `stop-color`
on elements that paint) is neither a `ninja-design` token nor one of the tints in
its `TINTS` table. Transparent passes, and `currentColor` is the element's own
text colour, which is checked itself. It does not check images and art tiles,
`box-shadow`, gradients, `::placeholder`, `::selection`, scrollbars or
`accent-color`. A tint is added to `TINTS` only when `DESIGN.md`'s Tints table or
this document states it; the ones in use that `DESIGN.md` does not list are
`loss/15` and `loss/50` (`btn-armed`), `win/15`, `warn/10` and `warn/40`, and a
team colour at 25% into `surface` (the timeline markers).

**Buttons.** Preflight makes a button inherit its font and colour and gives it
no fill, border or padding; `main.css` adds the pointer and the disabled look.
The shared utilities sit beside it, written once there with `@utility`, because
`ninja-design` publishes no classes: `card`, `control`, `raised-ring`, `chip`,
`btn`, `btn-primary`, `btn-secondary` and `btn-ghost` as `DESIGN.md`'s "Shared
utilities" table gives them, with its two white highlights written as
`--color-text` at 6% and 25%, so no colour is a literal. Two are this
application's own: `btn-danger` is a secondary button that turns `loss` on hover,
and `btn-armed` is the `loss` tint (15% fill, `loss` text, a 50% inset ring) for
a danger button waiting for its second press. Every button under `<main>` carries
`btn`; the only ones without it are in AppBar and ClientStatus, outside `main`.
Each view button sets its own height, so preflight's `font: inherit` changes no
button's height.

**Icons** are `@lucide/svelte` components (ISC, pinned in `package.json`),
imported one by one from `@lucide/svelte/icons/<name>` and always drawn with
`size={16} strokeWidth={1.5} aria-hidden="true"`, so they take `currentColor`.
The shell uses `square-play` (Library), `list-checks` (Objectives), `settings`,
`flask-conical` (the dev portal), `chevron-down` and `loader-circle` (the client
pill) and `arrow-right` (the card's link). Three things are drawn by hand and
stay: the brand mark (a ring and a dot, in `text-accent`), the window's three
caption glyphs, which copy the platform's, and the League glyph in the client
pill.

**The title bar** is not in `DESIGN.md` ("Not decided"), so this is new. It is
44px (`h-11`), `bg-bg` with a `border` hairline, and all of it is the drag
region. The caption buttons are 48px wide (on the 4px grid, where Windows uses
46), full height and square; at rest they are `text-2`, and on hover they turn
`raised` with `text`. Close fills `loss` with `text-bg` on hover, which stretches
`loss` to mean "ends something" (accepted by the owner, 2026-12-10). Two more
places differ from `DESIGN.md` on purpose, and both are new: the quit dialog does
not close on a backdrop click (the Dialog pattern says it does, but R1 changes no
behaviour), and the caption buttons draw their focus ring inside the button
(`-outline-offset-2`), because they sit at the window's edge.

Also new, from the same task: the client pill is a `chip` with a status dot
(`ok` online, `warn` error, a hollow `muted` ring closed, and `text` while
recording, because no token means "recording"); the client card, the toast and
the two strips are built from the Card and Tooltip patterns; and the pill's
spinner (`loader-circle` with `animate-spin`, off under reduced motion) is the
one thing in the window that moves, which is motion beyond `DESIGN.md`'s Motion
section. Every other control has a 150ms colour transition and the 0.98 press.

**Settings, the update views, the review form and Objectives** (R1-07) use the
utilities above and no longer have old-sheet rules: its Settings, Updates and
"Review form and objectives" sections are gone. Taken straight from
`DESIGN.md`: Cards (a settings section, an Objectives group), Headings, Fields
(`control`), the Segmented control's container and its Current item, Select, and
the Tag (the review's "auto"). **New, and not in `DESIGN.md`:**

- The settings layout: the list and the card (owner-approved from mockups,
  2026-12-11). `DESIGN.md` lists "a settings window" under "Not decided".
- The switch, `switch` in `main.css`, for every on/off setting and the retention
  limits. A track and a knob, `text-2` when on (never the accent, because a
  selection is not lavender), and the knob jumps rather than slides. There is no
  slider and no path picker: Storage shows the folder with an "Open folder"
  button.
- `Select`, the customizable select (`appearance: base-select`) with a `chevron-down`: a `surface` list with a `border-strong` edge, `raised` on the highlighted option and on the chosen one with its inset ring. The open list is new and not in DESIGN.md. A webview without it keeps the native list.
- `segmented`, the container only, with `btn` items: `btn-secondary` for the
  current one, `btn-ghost` for the rest, `font-normal`.
- The callout: a `raised` block with a ring inside a card, `warn`-tinted for a
  warning.
- The rating tones. A lit Win or Loss on Game and Lane is `win` or `loss` at 15%.
  A lit Neutral and every lit Mental answer is the current item, so `win` and
  `loss` only ever mean a result. `data-tone` stays as a hook.

Objectives keeps its layout, which waits for a redesign. It has the page heading
of Uploads and Settings, no Back button (it is a tab in the app bar), and section
headings in sentence case.

**The old sheet is gone.** Every field carries `control` (or is a checkbox, the
hidden file input, the volume range or the Select wrapper), so the old global
field rules, `.retention-form`, `.retention-field`, `.status` and `.hint` are
deleted. The three rules that
R1-07 kept for R1-06's components (`.save-status`, `.stamp-btn`,
`.note-editor-text`) are gone: they are classes in ReviewRail, MarkerList and
NoteEditor now. A native field has its own font, so `main.css` gives a `control`
field `font: inherit` in the base layer; without it a textarea falls back to a
font the screenshot suite does not have, and Chromium aborts. With no preflight,
a list or paragraph the new views use also sets its own margin.

**The review page** (R1-06) has no old-sheet rules: its Review view, In-player
controls, VOD timeline and Timed notes sections, the trailing rail and note
editor block, and the wider-column rules are deleted. Taken straight from `DESIGN.md`: Card (the player, the timeline, the
rail), Tabs (the rail), the Segmented control (the timeline's metric), Select
(speed, audio track and the note's kind), Fields (the note), Tooltip (the
timeline's tooltip and the playhead's time label), Charts (the team colours and
the fill, 50% of the colour at the far edge to 4% at the baseline), the team
colour 25% into `surface` for a marker, with its text in the team colour, and
the small count mark (a cluster's number). **New, and not in `DESIGN.md`**,
for the owner to record in ninja-design:

- The player: a card with the controls over the video on a `bg` scrim, every
  control a lucide icon, the time as `14:32 / 32:14` in tabular figures, and speed
  and audio track as two Selects in a floating panel behind the gear. The
  approved mockup puts them in the bar; the player can be 448px wide. The
  letterbox behind the video, in fullscreen and before it loads, is `bg`.
- The timeline: a card with a heading line (the figure at the playhead and at
  the end), the metric as a segmented control, the markers along the bottom and
  a playhead with a time label. **Our team is always `team-blue` and the enemy
  always `team-red`, whichever side of the map we played.** The area above the
  baseline is blue and below it red, so the graph has no legend. This departs
  from `DESIGN.md`, where `team-blue` is "the Blue side of the map", on purpose:
  the owner decided it (2026-12-15) and records it in ninja-design. With
  `our_team` null the graph is not drawn at all (the existing `noSide` state).
- The heading's two figures are coloured by sign: `team-blue` above zero,
  `team-red` below, `text-2` at zero (`figureTint`). The sign stays in the text,
  so colour is never the only signal.
- The marker tints and icons (`kage-ui`'s `MARKER_STYLE` and `markerTint`). Every marker except a death
  is ours and is `team-blue`; a death is theirs and `team-red`, whichever side of
  the map we played. With no side known every known kind is `text-2` and the icon
  alone tells them apart. An unknown kind is `circle-dot` in `muted`.
- The Events tab's dot uses the same team colours, by the same rule (the
  `side` it is given only says whether our team is known).
- The note tints (`review/notes.ts`). Every kind is neutral (`text-2`) and the icon
  and label tell the kinds apart: pencil, x, check, a question mark and a lightbulb.
  `NoteStyle.tint` is the one table to change.
- `text-2` for every marker when the side is unknown, and `bg` as the player's
  letterbox, both above.

A colour is named by its token and mapped to its full `var(--color-…)` in
`kage-ui`'s `TINT`, never built from the name: Tailwind emits a theme variable
only when a source file writes it out, so `var(--color-${tint})` would leave the
team colours out of the build.

**The layout harness loads `main.css`.** `vitest.layout.config.ts` has the
Tailwind plugin and the two layout tests import `main.css`, as the screenshot
suite does, so the shell and the shared buttons render styled
there. The review test's stand-in title bar is a 44px (`h-11`) element.

`localStorage` is a cache for preferences that are read before IPC answers.
SQLite stays the source of truth and wins any disagreement. The light theme's
cache key, `kage.theme`, is removed once at every start by `forgetThemeCache`,
and migration 23 deleted the `theme` row from `settings_kv`.

## Review player

- The player lives in `lib/review/player.svelte.ts` (`Player`), with its sound
  in `audio.svelte.ts` (`PlayerAudio`) and the note editor in
  `composer.svelte.ts` (`NoteComposer`). **A change of speed, volume or mute
  never reloads the file**: the load effect re-runs only when the open
  recording or the element changes.
- **The page loads no file while the row's `file_pending` is true** (the daemon
  still owes a remux or a trim, each of which renames a new file onto the
  path). It shows the "still being finished" panel (`.video-finishing`) and sets
  no `src`. When a library refresh brings the same row with `file_pending`
  false (`review/settling.ts`, `settledRow`), the page opens the recording
  again, which re-reads the markers and samples the trim rebased, and then
  loads the file. `openRecording` counts its opens so the first one's slower
  answer cannot replace the second's. Whether WebView2 serves old bytes for an
  unchanged asset address is unverified, and this does not depend on it.
- A plain `<video>` element. H.264/AAC MP4 decodes natively in the webview, so
  seeking and playback rate come for free.
- Video loads through Tauri's asset protocol (`convertFileSrc`), scoped in
  `tauri.conf.json` to `$APPDATA/recordings/*` and
  `$APPDATA/recordings/audio-tracks/*`. This needs the `protocol-asset` Cargo
  feature, not just the config entry. The second entry is not redundant:
  Tauri's scope matcher won't let `*` cross a `/`.
- **The controls live inside `.player-wrap`**, over a scrim at the bottom of
  the video, not in a bar beneath it. That is not cosmetic:
  `requestFullscreen` is called on `.player-wrap`, and anything outside the
  fullscreened subtree is not rendered at all, so controls beside the video
  simply vanished when you pressed `f`. The `:fullscreen` rules in
  `styles.css` are load-bearing for the same feature: without them
  `#review-video` keeps its `max-height: 60vh` and renders as a small
  rectangle in the middle of a black screen.
- **Two seek surfaces, one implementation.** The plain progress bar inside the
  player and the rich `#vod-timeline` below it both go through
  `Player.startScrub` and `Player.seekFromPointer` (over `pointerTime`),
  which take the element to measure against. The in-player bar has a dot for
  each event, or for each cluster of them, with its name on hover and on
  keyboard focus. A click seeks to it; a press that moves more than 4px is a
  scrub. The timeline has the metric graph, the marker glyphs and the ruler.
  The timeline is *outside* `.player-wrap`, so it is unavailable in
  fullscreen. There, marker navigation is the dots and the `[` / `]` / `d` /
  `D` hotkeys, which are bound at the document level and keep working.
- **The controls hide while the video plays**, and the pointer over the player
  with them, two seconds after the last pointer movement over the player or the
  last player key. `review/idle.ts` is the decision, a pure function of what is
  going on and the time since that activity; `Player` feeds it and holds the
  timer. They never hide while paused, while scrubbing, while the menu or the
  key help is open, while the pointer is on them, or while focus is inside
  them. A pointer press lets go of the control it focused (all but a select),
  or one click would hold them up for good. Hidden, they are transparent rather
  than gone, so Tab still reaches them and shows them again. Fullscreen follows
  the same rules.
- **A video error takes the controls away**, whatever else would keep them up.
  It is an input to `review/idle.ts`, and the page does not mount them, so Tab
  does not reach them either; they are back when another recording is loaded.
  The error panel then has the whole player, and scrolls from its first line
  when the message and the technical line (the error code, the browser's words
  and the address) are taller than it.
- **`?` lists every key** (`KeyHelp.svelte`, from `hotkeys.ts`'s `KEY_HELP`). It is
  a modal `<dialog>` inside `.player-wrap`, so it opens in fullscreen too, and
  the player's keys do nothing while it is up. In a window under 672px tall it
  is the only place the keys are listed. From there up the one-line hint under the
  timeline starts with it, because the hint is cut short in a small window.
- **Speed and audio-track pickers sit behind the gear button**, in a popover
  that closes on outside pointerdown, on Escape, on `fullscreenchange` and in
  `closeReview`. Escape is guarded on the menu actually being open, so it
  never shadows the user agent's own Escape-exits-fullscreen. Volume is an
  icon that expands into a slider on hover or focus, with an `.open` class
  held for the duration of a drag so it cannot collapse mid-drag.
- The fullscreen button's state is synced from a `fullscreenchange` listener
  rather than from the click handler, since Escape and the OS can both leave
  fullscreen without going through the app.
- Markers closer together than the timeline can resolve (common around a
  teamfight) collapse into one cluster glyph; `MARKER_PRIORITY` decides which
  icon the cluster shows.
- **Audio stems.** Track 0 is the combined mix and plays from the `<video>`
  itself, so most recordings need nothing here and the picker stays hidden
  (fewer than two tracks, or an unknown layout). Selecting any other track
  calls `extract_audio_track`, then plays the returned sidecar through a
  hidden `<audio>` synced against the muted video, since WebView2 offers no way
  to switch tracks within one element
  ([capture.md](capture.md#audio-tracks)).
- Because of that, **volume and mute are held as state, not read off the video
  element** (`PlayerAudio`'s `volume` / `muted` → `apply`). The video is
  muted whenever a stem is playing, and controls that read `video.muted` would
  render a muted player over audible sound. The `volumechange` listener was
  removed for the same reason: it would re-enter on the programmatic mute.

- **Playback stops while the window is hidden.** An open VOD otherwise keeps
  decoding video and playing its stem `<audio>` behind a minimised window,
  which is the largest thing the app can burn while it is out of the way.
  A `visibilitychange` listener pauses it and resumes only what it paused
  (`Player.listen`, `pausedByHide`), so a video the user had already paused
  stays paused; leaving the review or loading another file forgets that pause
  so the next recording does not start by itself.
  Pausing cascades through the existing `play`/`pause` handlers, so the rAF
  playhead loop stops with it, and `PlayerAudio.resume` hard-resyncs the stem on the
  way back, so it cannot return drifted.

- **How the page learns that its window is away.** WebView2 does not work it
  out: a minimised window's page stays `visible` until the host clears the
  controller's `IsVisible`. So on Windows the window process hides the webview,
  not the window, while the main window is minimised or hidden, and shows it
  when the window is back (`ui/page.rs`; the decision is `core::page_change`).
  Minimising and restoring reach it as `Resized`; the close button set to hide
  and the tray's Open and Settings call it themselves, since no event is known
  for those. It reads the window and the controller each time and remembers
  nothing, so a failed call is tried again at the next event and cannot leave a
  page that is believed to be shown. A page shown again is given the keyboard
  focus only if its window is in the foreground. Minimise and Close let go of
  focus after a pointer press, or Space would press them again on return;
  pressed from the keyboard they keep it, as `hotkeys.ts` rules for a button.
- **An unsaved review is written as the page hides**, and again as it comes
  back (`Review.svelte`). A hidden page's timers are slowed, and a save that
  failed while nobody could see its message is retried.

## Escaping, and why there is nothing left to call

`reconcile` imports any video file the user drops into the recordings folder,
so a displayed recording name is **not necessarily ours**, and `vodTitle`
falls back to a filename.

An earlier design answered that with two functions, one for text nodes and one for attribute values, and every interpolation site had to pick the right one. Getting it right forty times in a row was the only thing standing between a filename and the DOM.

**There are no escape helpers, and so no choice.** Svelte's default interpolation escapes what it renders. There is no escape helper to reach for, which is the point: the way to render an untrusted string is to
interpolate it.

Three tests hold the line, and they answer different questions:

| Test | Claim |
|---|---|
| `Row.test.ts` | the most exposed component renders a hostile title as text |
| `UpdateNotes.test.ts` | release notes, fetched over HTTPS but **not covered by the update signature**, render as a parsed structure rather than markup |
| `markup-guard.test.ts` | no component anywhere contains `{@html`, and nothing in `src/` assigns `innerHTML`, `outerHTML`, `insertAdjacentHTML` or calls `document.write` |

The first two are about the components most likely to be handed something
nasty. The third is the structural one, and it is the half a per-component test
can never cover: it says no *future* component can reopen the hole. It checks
that it is reading a real tree before it checks anything else, because a guard
whose glob matches nothing passes forever, and it carries its own proof that
the matcher bites.

If a case for `{@html}` ever genuinely arrives, it needs an entry in that
test's `ALLOWED` list with a reason, a sanitiser, and a test of its own.
The list is empty today. Adding to it should be a deliberate, reviewed act,
which is exactly what failing the guard makes it.
