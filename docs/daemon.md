# Daemon

What the daemon process is and does: the process model, the tray, start on login, notifications, the capture worker, logging, updates and the pipe a window reaches it through. Why it is built this way is in [decision 0024](decisions/0024-one-binary-three-processes.md) and [0009](decisions/0009-capture-worker-only-while-league-runs.md). Which process owns which concern is the table in [CLAUDE.md](../CLAUDE.md).

## Process model

The app records unattended, so its natural resting state is running with no window. One binary runs as three processes: `kage --daemon` owns the supervisor, the database, the recorder and the tray with no windows at all; `kage` with no arguments is the window, a client of the daemon over a local pipe that can exit without stopping a recording; and `kage --capture-worker` is the capture worker ([The capture worker](#the-capture-worker)).

**What this buys is not memory.** A *hidden* window keeps WebView2 fully resident, so "minimise to tray" reclaims nothing on its own, and while the window is open two processes cost *more*, by a second host process. What the split buys is **crash isolation**: a WebView2 crash, or the WebView2 Runtime auto-updating underneath the app, cannot take down an in-progress recording. It also lets the window be genuinely absent rather than merely invisible. The idle-RAM win that matters comes from the capture worker running only while League does.

### The `core` module is the precondition

Tauri v2 has no way to invoke a registered command by name from Rust, since
`generate_handler!` only dispatches from a webview's IPC. A daemon therefore
cannot reuse `#[tauri::command]` functions at all.

So the logic moved into `src-tauri/src/core/`, as free functions over a plain
`Ctx { recorder, supervisor, db, recordings_dir, ffmpeg }`, and `lib.rs` keeps
only thin wrappers. No command takes an `AppHandle` to
re-derive `recordings_dir` / `ffmpeg_path` on every call; both are resolved
once at startup into `Ctx`.

**`core` must never name a `tauri` type.** Same rule, and the same reason, as
`Supervisor::on_library_changed`: this module is unit-testable, and
making Wry reachable from a module with tests drags the Win32 GUI stack into the
`cargo test` binary, which carries no application manifest, so `comctl32`
resolves to v5 and the binary dies at load with `STATUS_ENTRYPOINT_NOT_FOUND`.
The one command that emits a Tauri event does it through a type-erased closure
handed in at startup.

`AppState` is consequently a newtype that `Deref`s to `Ctx`, which is what keeps
the dev portal's many `state.db` / `state.supervisor` field reads compiling
unchanged.

**Some commands deliberately did not move**: `open_recordings_folder`,
`open_link_page` and `dev_open_portal`. They drive the desktop shell, one an opener call and one a
window, and an Explorer window launched from a background daemon can open
behind the foreground app. They stay in the UI process, which only needs
`recordings_dir` to do its job.

### The `rpc` passthrough

Built. `bridge.ts` sends every production command through one Tauri command,
`invoke("rpc", { command, args })`, and `core::dispatch` routes it by name. The
UI now registers two commands instead of twenty-three, and
`dev_registered_commands` derives its list from `core::command_names()`, the
same macro invocation that generates the `match` arms, so the Rust half of the
drift check cannot go stale. Adding a command is two edits (a table row and
`src/dev/registry.ts`) rather than four.

A few commands stay directly registered: `open_recordings_folder`,
`open_link_page` and `dev_open_portal` drive the desktop shell, and `dev_registered_commands` has to,
because `devportal.ts` detects whether the portal exists by watching that call
reject in a shipped build. Routing it through `rpc` would make it reject in
*every* build and permanently hide the button.

**The cost, stated plainly.** `#[tauri::command]` would generate argument
deserialization, camelCase→snake_case mapping included. The passthrough owns
that, and a wrong name or type is a runtime failure rather than a compile
error. Two things hold it down: the table is the only place it's written, and
`every_command_round_trips` exercises every entry with the payload the frontend
really sends. Note the rename applies to *argument names* only; types nested
inside an argument keep their own serde attributes, and because those fields are
usually `Option`, a mis-cased nested key is silently dropped rather than
rejected. That was equally true of the Tauri macro, but it is worth knowing when
adding a nested argument type.

`dispatch` is async because `lcu_status` is; everything else is blocking work,
so `rpc` sends it to `spawn_blocking` and only awaits the one command that needs
it. `core` itself still names no async runtime, so callers choose the thread.

### Launch modes and the window

`main.rs` reads a `Launch` mode out of argv before anything else: `--daemon`,
or nothing. Parsing lives in `src-tauri/src/launch.rs`, pure and unit-tested, and names no `tauri` type. `--hidden` is not a flag: an unknown argument is ignored.

**The flags are an on-disk contract.** `auto-launch` writes the flag into `HKCU\…\Run` once, at enable time; a flag that changes meaning later silently strands every user who turned autostart on before the change. See [Start on login](#start-on-login).

**The main window is created in Rust, not by `tauri.conf.json`.** `app.windows`
is now `[]`. Tauri creates entries in that array automatically, before `setup`
runs, so there was no way to *not* have a window, and `"visible": false` is
not a substitute: it still constructs the WebView2 instance and pays its full
cost, which is exactly what starting in the tray is meant to avoid. The label
stays `"main"` so `capabilities/default.json` matches unchanged.

Building it from `setup` is safe. The hazard `dev_open_portal` documents,
building a window re-entrantly from inside a WebView2 IPC callback and getting a
blank window, applies to windows created from a command, which `setup` is not.
A window created later from a tray click will have to respect it.

**The default size is derived from the frontend, not picked by eye.** At
1340×850 the content column (`--content-max: 1120px`) opens at full width with
a margin either side, and the height leaves room for the taskbar and the title
bar on a 1080p desktop. It is also the size the review view is laid out
for: the player, its timeline and the review rail beside them all fit with
nothing below the fold, and the marker list is a tab in that rail rather than a
list under the player ([frontend.md](frontend.md)).


### The tray, and what the close button does

The tray is the app's resting state, with three items: Open Kage,
Settings, Quit. A "Start/Stop recording" item was considered and rejected,
because `start_recording` races the state machine, which doesn't know about the
call (`Supervisor::start_recording` spells out the divergence); promoting a
known-broken dev affordance into the product is not a feature.

**Close is a preference, defaulting to "close the window".** The three values
are `close-window`, `hide` and `quit`, in `settings_kv` under `closeAction`,
parsed by `core::CloseAction`, which falls back to the default on anything it
doesn't recognise, because that table is schemaless and shared across versions,
so a downgrade will one day read a value written by a newer build.

The default is `close-window`, not `hide`, and the difference is the whole
point: a *hidden* window keeps WebView2 fully resident and reclaims nothing.
Destroying the webview while the process lives on is what actually gets the
footprint down, and the recording is unaffected either way. `hide` stays
available for instant reopening. Measured on macOS: a window costs 4 WebKit
handles, and a start that builds none costs 0.

On Windows a window that is hidden, or minimised, also has its page hidden
(`ui/page.rs`), so that playback pauses and the page's timers slow
([frontend.md](frontend.md)). Nothing here has measured what that does to
memory.

Keeping the process alive after its last window closes is
`RunEvent::ExitRequested`. The discriminator is the exit code: `None` means
user interaction, which here is the last window closing, and gets vetoed with
`api.prevent_exit()`; `Some(_)` means a programmatic `AppHandle::exit`, which
is how the tray's Quit gets out. No "am I quitting?" flag is needed.

**With no recorder there is no tray icon**, so the window's process must not be
left with nothing on screen. What closing or hiding does depends on the
connection (`ui::quit::on_close`):

| The recorder | What closing or hiding does |
|---|---|
| Connected | closes or hides the window, and the process stays |
| Stopped by a library problem | ends the process. This also ends the retries |
| Reconnecting | closes or hides, and the process stays, so that a recorder that crashed during a game comes back |
| From another build | closes or hides, and the process stays |

A process with no visible window also ends by itself when it meets a library
problem, or when a daemon it started could not be launched or ended with an
error before `hello`. Waiting for the next allowed start, or for a slow daemon,
is not a failure, and neither is a daemon that exits with 0, which found another
one. A minimised window counts as visible: the taskbar reaches it. Each way of
ending writes its own line to the UI's log.

**The window's Quit is `quit_app`**, which runs in the window's process. From
that moment the process starts no more daemons; the check, the start and the
stored child share one lock (`daemon::spawn`), so none slips through.

- Connected: the recorder is asked to stop, with the question first while a
  game is being recorded, and then the process ends.
- Not connected, with nothing answering on the endpoint and no daemon this
  process started still running: the process ends.
- Otherwise it waits for the connection, at most 30 seconds (chosen, not
  measured), then goes on as above. After that it says that the recorder is
  still starting, stays open and may start daemons again. **A daemon is never
  killed**: it could be in the middle of a migration.

A connection lost while the recorder is being asked goes through the same steps,
with the wait counted afresh. A recorder from another build is not quit: it is
running and may be recording. A second Kage window's process, or a login start,
can still launch a recorder just after a Quit found none.

The daemon's `DaemonShuttingDown` for Quit or an update also stops further
starts before the window's process ends.

**Quit finalizes first.** `Supervisor::finalize_for_shutdown` runs the same
finalize the state machine does, so quitting mid-match writes the row and its
markers instead of leaving a fragmented MP4 for the next startup's `reconcile`
to adopt without them. It runs on a blocking thread, never the main one: tray
menu handlers run on the main thread, and that finalize includes an ffmpeg
remux and a retention sweep, so inline it would freeze the tray and every window
for seconds.

**The tray's "Settings" has two paths** because the window may not exist. A
live window gets a `navigate` event; a cold one is created at
`index.html#settings`, since a frontend that hasn't loaded cannot be listening
for an event yet. `router.ts`'s `initRouting` handles both, and deliberately
ignores a `#review` fragment, because the review view with no recording loaded
is not a state worth restoring into.

`tray.rs` has **no tests and must not grow any**, for the reason
`state_machine::supervisor::on_library_changed` documents: it is reachable only
from `run()`, which is dead code in a test build and gets stripped, keeping the
Win32 GUI import stack out of the test binary. The one testable thing,
`CloseAction` parsing, lives in `core`, which names no `tauri` type.

### Start on login

Recording unattended is worth very little if the user has to remember to launch
the recorder first. `daemon::autostart` registers the app under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` with `--daemon`, so a
login start is the recorder and nothing else: no window, no WebView2, nothing
that costs anything until it is asked for.

`tauri-plugin-autostart` could not be the fix because its API hangs off an
`AppHandle` and the daemon builds no Tauri app. `auto-launch`, the crate that
plugin wraps, was already in the tree through it, so the daemon uses that
directly and the plugin is gone. That keeps the behaviour rather than
reimplementing it, and one part of that behaviour is worth naming: `is_enabled`
consults Task Manager's `StartupApproved\Run` override, so an entry that exists
but has been switched off from the Startup tab reads as disabled, which is
exactly what "the registry is the source of truth" has to mean.

**The entry's *name* is as much a contract as its value.** The plugin filed it
under `productName`, and `is_enabled` looks a value up by name without checking
the path, so the daemon uses the same string or every entry written before this
becomes invisible and the checkbox silently unticks itself. It is scoped by
build for the reason the pipe is: the devtools bundle overrides `productName`,
installs beside the release build, and would otherwise share one login entry
with it.

**Off until asked for, and never written by the installer.** Nothing registers
at install or first run; the entry appears only when the settings toggle is
turned on. An app that quietly adds itself to startup is one the user finds in
Task Manager and uninstalls.

**The registry is the source of truth, and this is the one setting not mirrored
into `settings_kv`.** Every other preference is ours alone, but this one has a
second owner: the user can delete the entry from Task Manager's Startup tab, and
policy or another install can remove it. A cached copy in SQLite would be a
checkbox confidently describing a login start that will never happen, so
`get_autostart` reads the platform live and `set_autostart` **re-reads after
writing** and returns that, not what was asked for. A `Run` write can be
overruled; reporting success on "the call didn't error" is how the checkbox
starts lying.

**The arguments are kept current.** The argument list is an on-disk contract. `auto-launch` writes it once, when the box is ticked, and Windows hands it back to whatever build is installed years later. So `RegistryAutostart::refresh_if_enabled`, called when the daemon starts, rewrites an **already enabled** entry with the current arguments. It only touches an entry that is already enabled, because start-on-login is the user's choice: it changes what an entry says, never whether one exists. It writes unconditionally rather than reading first and comparing, because `enable()` on an enabled entry is a plain overwrite. It is not unit tested, because it writes to the real `Run` key of whoever runs the suite; what is tested is that the arguments it writes parse back to a daemon start, so it cannot replace one broken entry with another. An unknown argument is ignored, so an entry with arguments this build does not know is an ordinary start and opens a window, which starts a daemon, which corrects the entry.

`core` can't name an `AppHandle`, so the plugin sits behind a `core::Autostart`
trait implemented by `daemon::autostart::RegistryAutostart` and set by `daemon::start`, the same seam shape as
`set_library_changed_notifier`. `Ctx::new` leaves it `None`, which does double
duty: the commands are unit-testable against a fake, and **`cargo test` cannot
reach a real registry**. A test that ran `set_autostart` for real on a
developer's Windows box would leave that machine launching the app on every
login, so `None` refuses the write rather than defaulting to the live one.

### Notifications

The window is closed most of the time, so a recording that saved, or failed,
has nowhere to show up. Four kinds, in `settings_kv`, all defaulting sensibly
so none needs a migration: **finished** and **failed** on, **started** off (the
user is about to be in a game and does not want a popup over it), plus a
one-time "still running in the tray" notice the first time the window is
closed while a recorder is connected. The window's own library connection is
read-only, so the mark that it was shown is written by the recorder
(`set_ui_pref`). A master switch silences everything including that notice, because off
has to mean off.

A fifth, **unlinked**, is raised when the server stops accepting this PC's
device token ([the device account](#the-device-account)). It is gated by the
master switch only: it says uploads have stopped, and a person has no other way
to find out. Unlinking by hand raises nothing.

A sixth, **first upload**, is raised when the first upload on this install
reaches `done`: "Your first recording is in the cloud." Later ones upload
without a notification. "First" counts per install, so it is kept in the
`settings_kv` key `cloud.firstUpload.seen` and never repeats: not after a
restart, a relink, another account or a deleted cloud copy. It follows the
master switch and "Recording finished", which therefore also governs this one.
It is set quietly, with nothing shown, when notifications are off at the first
upload, or when an earlier build had already finished an upload.

A seventh, **storage full**, is raised when creating an upload is refused with
`409 QUOTA_EXCEEDED`: "Cloud storage is full" ("There is not enough room left
to upload a recording. Kage tries again when there is room."). It is raised once
until an upload finishes since, kept per install in the `settings_kv` key
`cloud.storageFull.said` across restarts and blanked when an upload finishes
(not by adoption, claim or a repeated `done` event). A `413 VOD_TOO_LARGE`
refusal means one file exceeds the plan's limit and raises nothing. It follows
the master switch and "Recording problems" (`notifyRecordingFailed`), which
therefore also governs this one (its hint in Settings does not mention cloud
storage yet). A refusal silenced by the settings does not set the key, so the
next refusal after the setting is turned on is still announced.

An eighth, **library closed**, is raised when the daemon cannot open the library
and is about to exit ([a library that cannot be
opened](#a-library-that-cannot-be-opened)). It is gated by the master switch
only. The daemon has no `Ctx` then, so it reads the preferences from the library
on a connection of its own (`db::read_ui_prefs`); if they cannot be read, the
defaults apply and it is shown. It is shown from a thread of its own that the
daemon waits on for at most three seconds.

"Reset one-time notices" **blanks** the close-to-tray key
(`notice.closeToTray.seen`) rather than deleting it: `set_ui_pref`
only writes, and adding a delete command would mean editing the dispatch table
and the dev registry for one button. So an empty value counts as unseen. It
does not blank `cloud.firstUpload.seen` or `cloud.storageFull.said`. There
is a test pinning that, because getting it backwards makes the reset button do
nothing.

The notice is marked seen *before* it is shown, not after; otherwise a broken
notification backend would retry on every close forever.

**Where this actually works.** The daemon raises the recording notifications
(started, saved or problem, failed) and the cloud ones (unlinked, first upload,
storage full) itself, and the library one, through `notify-rust`
(`src-tauri/src/daemon/notify.rs`): `tauri-plugin-notification` needs an
`AppHandle`, and the daemon builds no Tauri app. On Windows,
`daemon::notify::app_id` sets the toast's AppUserModelID to
`daemon::IDENTIFIER` only for an installed build; it tests the name of the
exe's own folder and sets none when that is `debug` or `release`, so a Windows
dev run may show nothing. Windows resolves that id through the Start-menu
shortcut NSIS creates, which is why real presentation can only be checked on an
installed build. The window process keeps the plugin registered for one thing,
the one-time close-to-tray notice (`src-tauri/src/notify.rs`).

**Display-only, deliberately.** Nothing promises that clicking a toast does
anything, and the tray icon is the way back in. `notify-rust`'s Windows backend
does wire `on_activated` on its toast, and `show()` returns the
`NotificationHandle` that holds the receiver for it; `daemon::notify` drops that
handle, so nothing listens. Keeping it would mean holding each handle alive and
pumping its receiver, a block of Windows-only code that neither a development
machine nor a dev build can verify, for the saving of one tray-icon click. A
toast clicked after the process has exited would need a registered COM
activator CLSID on the shortcut as well, which this app does not have.

Everything in `daemon::notify` and the window's `notify.rs` is best-effort: a notification that fails to show is
a logged warning, never an error that propagates. It is feedback *about* a
recording and must never be able to affect one. Like `tray.rs`, it carries no
tests; the decisions live in `core::NotificationPrefs`, which is tested.

**A recording that lost something gets one toast, not two** ([0011](decisions/0011-failure-shown-absence-not.md)). The
finalize hands its capture problems to the notifier with the recording, and
`daemon::notify` shows the problem notification instead of "Recording saved",
under the *failed* preference; the wording is `recorder::problem`'s, and
tested there. A start the backend refuses was already a "Recording problem"
toast, and now names the Windows build as well.

### One notifier, one seam

`Supervisor` has a single notifier (`Callbacks::on_event`, given at
construction) over a `SupervisorEvent` enum of `LibraryChanged`,
`RecordingStarted`, `Finalized` and `RecordingFailed`, rather than a callback
per signal. The finalize toast needed to know *what* was
written, which a bare "something changed" callback cannot say, and adding a
second one-off notifier would have meant a third later. `Finalized` carries the
recording's capture problems beside it, for the same reason. When the recorder moves
into its own process this seam becomes a socket write, and there should be
exactly one place to change it.

### The supervisor's locks

The supervisor has ten mutexes. The state machine and the moment it last moved
share one (`machine`); the rest stand alone: `recorder` (shared with `Ctx`),
`last_finalized`, `session`, `pending_game`, `lockfile`, `rank_before`,
`gameflow_task`, `live_client_task` and `waiting_start` (a start the game window
was not ready for, being retried). `pending_game` and `rank_before` are
reset together but read at different moments, so they stay apart.

**The order** is one total order, and a thread only waits for a lock later than
every lock it holds:

`recorder` → `machine` → `last_finalized` → `session` → `pending_game` →
{`lockfile`, `rank_before`, `gameflow_task`, `live_client_task`, `waiting_start`}

`start_recording` holds `recorder` from its first line to its last, and
`stop_recording` takes `recorder` before `session`, so a stop sees the outcome
of a start whole. A retry asks under that lock whether its wait is still live
before it reads or says anything, and a game's first start drops any wait an
earlier game left.

The last five are leaves. `try_lock` sites cannot wait at all. Every nesting in
`supervisor.rs` follows it, and the argument is written on the `Supervisor`
struct so a change can be checked against it.

**The database** is called under the recorder lock (a start, the finalize,
retention) or under no supervisor lock, never under `machine`, `session`,
`last_finalized` or `pending_game`, and nothing in `db` calls back into the
supervisor.

**The callbacks** (`Callbacks`: the notifier, the contract-event sink and the
settle requester) are given when the supervisor is built, through
`Supervisor::with_callbacks`, which hands them a `Weak` to the supervisor. The
daemon builds the supervisor inside the `Arc::new_cyclic` that builds `Ctx`, so
the notifier can hold a `Weak<Ctx>` and the settle requester a
`Weak<Supervisor>`. Each callback returns at once, may be called with the
recorder lock held, and must not take the recorder lock or call a supervisor
method that does. None takes a supervisor lock when called.

**Outside `supervisor.rs`**, no code holds the recorder lock across a call into
the supervisor. `core` (`is_recording`, `start_recording`, `stop_recording`,
`get_capture_status`, and `capture_check` through
`Supervisor::with_recorder_and_state`, which holds the recorder for the length of
a check and takes `machine` under it, in the documented order), `dev/info.rs`, `update.rs`, `lib.rs` and
`release_before_exit` each take it alone. It must stay so: `dispatch`,
`finalize_for_shutdown` and anything that starts or stops a recording take the
recorder themselves, and the lock is not re-entrant.

**A poisoned lock** is recovered and logged once for each lock, for each
supervisor, rather than panicking every later call. The flag is left set. For
the shared recorder lock that means, until the daemon restarts: `is_recording`,
`start_recording`, `stop_recording`, `get_capture_status` and the dev health
view return an error; the update gate and `quit_recorder` count it as
recording, so an update does not install and a quit needs `force`; and the
release at exit and before an install is skipped with a warning. The log line
for the recorder says so. Recovery does not retry the call that panicked, and
the task it ran on has ended: a panic inside a dispatch on the lockfile watch's
task ends that watch, and nothing restarts it.

### The window is a client of the daemon

The daemon runs, serves clients, and owns the recording ([The pipe](#the-pipe)). The window is a client: `invoke('rpc', ...)` forwards over the pipe rather than dispatching in the window's process, and the window builds no capture backend, starts no supervisor, and runs no startup reconcile or retention pass. Killing it stops nothing.

The window starts a daemon when none answers (`daemon::spawn`), so a first launch on a machine where start-on-login was never enabled still works. `connect_or_start` is the connect factory the reconnect loop calls again on every backoff round, so it is rate limited: at most one daemon is started every fifteen seconds, so a daemon that cannot start is one console flash and not a strobe, and a daemon killed mid-game still comes back quickly. The spawned child's handle is kept, after the connection succeeds too, because the endpoint is bound before the library is opened. A daemon that *exited* is a different problem from one that is slow: when a connection fails the window gives a held child up to a second to end and reads its exit code.

### A library that cannot be opened

The daemon binds its endpoint, then opens the library. If that fails it logs why, raises the notification while it still holds the endpoint, so that no second daemon starts meanwhile, and exits with a code naming the reason (`daemon::library_problem`):

| Exit code | Reason |
|---|---|
| 4 | the copy made before a migration failed ([data-model.md](data-model.md#the-copy-made-before-a-migration)) |
| 5 | a migration failed |
| 6 | the library is from a newer version |
| 7 | it could not be opened for another reason |
| 2 | every other failure to start, not the library |

An open window that started that daemon shows the same words in its strip, "Kage is not recording" followed by what went wrong and what to do, and the status bar says the recorder is not running.

**The retries.** After a library problem the window waits one minute before starting another daemon, then doubles the wait each time up to 30 minutes: a failed migration copies the whole library on every try, and the window's process outlives its window. Any other case keeps fifteen seconds. The problem and the longer wait are forgotten when a session reaches `hello`, and when a started daemon ends with any other exit code. A newly opened Kage starts a daemon at once.

**One notification.** A window that retries passes `--library-told=<exit code>`, and the daemon stays quiet if its problem is that one. A different problem notifies again. The argument is never written to the registry. Only a window's own retries are quiet: opening Kage after a failed start at login may notify a second time. With notifications off nothing is raised, and the window and `daemon.log` still say it.

### The seams the daemon has to set

`Ctx` carries type-erased seams for what `core` may not name itself: the library-changed notifier, the autostart implementation, the update requester and the quit requester. Each is set by the process that can provide it, and `core` refuses when one is absent. `daemon::start` is the single place that fills them. They are `Option`s by design, because `None` is a legitimate state in the window, in the tests and off Windows, so an unset seam refuses with a *message* and does not fail to compile: a command whose seam the daemon forgot ships as a feature that politely says it is unavailable. The compiler cannot catch that. A test that the daemon sets every seam any command it dispatches can reach would, and does not exist yet; the seams are a short list, the commands are a generated table and `daemon::start` is one place, so all three facts it needs exist. The quit requester matters most: the window's Quit has to end the daemon, and the tray's `request_quit` finalises through the daemon's supervisor, which is the one that holds the recording.

### The tray owns the main thread

A tray icon is a window-station object: its messages arrive on the thread that
created it, and that thread must be pumping a message queue or nothing ever
fires. So the daemon's main thread runs `GetMessage`/`DispatchMessage` and the
tokio runtime lives beside it. That is the concrete reason `daemon::run` is not
a `#[tokio::main]`, and it is why startup is split into `start`, which sets
everything up on the runtime, and a main thread that then waits.

`tray-icon` and `muda` rather than Tauri's wrappers around them, because the
daemon has no Tauri. They are the same crates by the same authors, already in
the tree through Tauri, so this adds no dependency.

**Menu handlers must not block.** They run on the pump's thread, inside
`DispatchMessage`, so each one sends a `TrayCommand` and returns. The exception
is the quit confirmation, which is a `MessageBoxW` and is supposed to block:
that is what a modal is, and the question it asks decides whether a game is
lost.

**Open and Settings cross a process boundary.** The tray is the daemon's and cannot show a window directly. The daemon publishes `Event::ShowUi` instead,
which a connected UI answers by showing itself, and starts a UI when none is
connected. It knows which case it is in by asking whether anything is subscribed
to its events, because a UI that is running is by definition connected.

It is not a state change like everything else on the wire; it is a request. The alternative was a second channel between the two processes, which
is a worse answer to "how does one process ask another for a window" than the
channel that already exists.

**Notifications are raised in the daemon.** The daemon shows the recording
notifications itself, through `notify-rust` (`src-tauri/src/daemon/notify.rs`),
because `tauri-plugin-notification` needs an `AppHandle` and the daemon builds
no Tauri app.

### The tray icon is the daemon's, and only the daemon's

Two processes each building an identical icon would mean two icons in the notification area whenever both run, which is whenever the window is open at all. What stays in `tray.rs` is what the window still needs: showing itself, and the close button's Quit. Those are still the tray's requests; they arrive from another process as an `Event::ShowUi` off the pipe.

### The capture worker

The own backend's capture does not run in the daemon. `kage.exe
--capture-worker` is a third mode of the same binary, and the session thread
that holds every D3D11, Media Foundation and WinRT object runs in it.
`OwnRecorder`, in the daemon, is a thin client: the child process, the job
object it sits in, and its stdin and stdout.

**Why a process.** Not responsiveness: capture was already on threads of its
own, so it never blocked the daemon. The reason is **crash isolation**. A driver fault inside an encoder MFT takes down whatever process the MFT is loaded in, and that
process should not be the one holding the supervisor, the library and a game's
markers. In the worker it costs the worker. The recording it was writing is
fragmented, so it plays up to its last complete fragment, and the daemon keeps
it.

**Why a flag and not a bin target.** Tauri's bundler installs every bin target
the package builds, so a helper binary would be installed behind the Start Menu shortcut. A second
binary would be a second executable in every install, with its own installer
and updater story. A flag on the one binary has neither: `main.rs` dispatches
`--capture-worker` before anything else is built, and the worker takes no
single-instance lock, builds no tray, opens no database and binds no pipe. It
writes `worker.log` (`worker-devtools.log` in a devtools build) beside the
other two.

**Only while League runs, or for a capture check.** The worker is spawned when needed and is never permanently running. So it follows the pre-warm exactly (`recorder::own::worker::lifetime`, pure and
unit-tested):

- `prepare`, which the supervisor calls when the League client opens, spawns
  it; `start` spawns it if it is not up.
- `release`, which the supervisor calls when the client closes, ends it. During
  a recording the release is remembered and carried out after `stop` has
  finalized. A `prepare` or `start` in between (the client came back) forgets
  it.
- With no League client there is no worker, and idle RAM is what it was. A
  capture check the user starts brings one up for its length and releases it
  afterwards if the state is `Idle` ([decision 0031](decisions/0031-capture-check-records-its-own-window.md)); with the client open it is left warm.

**The protocol** is the session thread's own `Command`s and their answers, one
JSON value per line on the worker's stdin and stdout, after a `Hello` that
carries a protocol version (`own::worker::protocol`, shared by both sides). The
session thread did not change: it still receives `Command`s on a channel, and
the worker's loop (`own::worker::serve`) holds the other end. `Start` takes two
lines from the daemon, the path, the audio plan and the video parameters (protocol 2) and then the origin, because the file's t = 0
is still the last thing the daemon's `start` reads: QPC is one clock for the
whole machine, so the instant the daemon reads is the one the worker places
tick 0 at.

**Nothing else may write to the worker's stdout.** The worker takes the handle
for itself before it does anything else and points the process's standard
output at stderr, so a stray `println!` or a library that logs to stdout lands
in stderr instead of in the channel. The daemon drains the worker's stderr into `daemon.log` on a thread,
which is where a panic's report ends up too. So `collect_output` has nothing to
do for this backend: nothing waits in a pipe for a command to fetch it.

**EOF is a shutdown, never a panic.** The worker's loop treats the end of stdin
as `Release`: a recording in flight is finalized, and the worker exits 0. An `unwrap` on a closed pipe would take the worker down mid-file.

**A dead daemon leaves no worker.** The daemon puts each worker in a job object
with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and holds the only handle, so however
the daemon ends (a crash, Task Manager, the installer), the handle closes and
Windows ends the worker. There is a moment between the spawn and the assignment
when the worker is not yet in the job; EOF covers it, because a dead daemon's
end of the stdin pipe closes too. The worker is spawned with `CREATE_NO_WINDOW`.

**A dead worker never takes the daemon with it.** Every call has a timeout
(replies are read on a thread and handed over on a channel), and every failure
ends the same way: the worker is killed if it is still there, reaped, and
logged with its exit code. Then:

- mid-recording, `stop` hands over the file on disk rather than an error, with
  a warning, and runs the same faststart remux a clean stop does. Only a worker
  that died before writing a byte is an error;
- the next `prepare` or `start` spawns a fresh worker. A worker found dead
  between calls is noticed at the next one and replaced, so a worker that died
  idle does not cost the next game.

**A worker that dies mid-recording is noticed at once, not at the stop.** If
it were found at the next call, that call would be the end of the game: the
header would say Recording for the rest of it, the notice would come when the
game ended, and the card's length would be the game's rather than the file's.
The reply thread already sees EOF the moment the worker's stdout closes, which
it only does by exiting, so it says so (`Recorder::watch_capture`), and the
supervisor asks the recorder (`Recorder::capture_lost`, once per recording) and
sends `StateEvent::CaptureLost`. That is a transition of its own, `Recording →
WaitingForGame` with a stop, rather than a reuse of `Finalizing`, because the
game has not ended: the gameflow watch and the Live Client poll stay up, and
the next poll starts a fresh worker and a second recording of the rest of the
game, the way a daemon restarted mid-game resumes one. The first recording is
repaired and finished by id at once, with the file's own length
(`RecordingOutput::duration_s`) and an `EndedEarly` problem naming where it
stopped.

That finalize runs on the async runtime's blocking pool, not on a thread of
its own. The daemon's settle requester would call `tokio::spawn`, which
panics on a thread with no runtime, and it runs under the recorder lock, so a
panic there poisons the lock and costs that finalize. The supervisor recovers
the lock and logs it ([The supervisor's locks](#the-supervisors-locks)), so
later starts still work, but the resume the panic cut short does not happen.
The `Settler` therefore spawns through a handle captured at startup, the daemon
logs panics to `daemon.log`, and the check logs whether it is resuming.

The restart is bounded, three per game (`machine::MAX_CAPTURE_RESTARTS`): a
worker that dies on every first frame would otherwise cost a short file and a
notification a second for the rest of the game. After the third the poll is
stopped as well, and the game is waited out in `WaitingForGame`. The two
recordings of one game share its gameflow identity (game id, queue) and are
otherwise separate library entries, exactly as the daemon-restart case leaves
them; how the library should show a game recorded in two parts is not decided
yet.

**The installer and the updater.** The worker's image name is the main
executable's, so Tauri's template, which kills `${MAINBINARYNAME}.exe` by name
before it replaces anything, ends it with the app and the daemon; the devtools
build's worker is `kage-dev.exe`, so the kill cannot reach across
builds. The updater's `Recorder::release` before install sends it `Release` and waits for it.

**What CI covers.** CI spawns the real binary in this mode on
`windows-latest` (`tests/capture_worker.rs`): the handshake, a `prepare`, a
clean exit on `Release` and on EOF. The worker appearing and going with the client, a killed worker mid-game and a killed daemon have been run on hardware ([measurement.md](measurement.md#63-the-exit-run)).

---

### The device account

Which Kage account this PC uploads to is the daemon's, because an upload outlives
the window. The code is `src-tauri/src/cloud/account/`; the routes and the
server's side are in [cloud.md](cloud.md#routes).

- **One secret, one place.** The device token is kept in a `TokenStore`: Windows
  Credential Manager in a shipped daemon (`credential_manager.rs`, a generic
  credential persisted for this machine, target `<identifier>/cloud/device-token`
  so a devtools build never reads the release build's), and in memory everywhere
  else and in every unit test. It is never in SQLite, a log line, an event, a
  command result or an error message. `DeviceToken` has no `Display` and no
  `Serialize`, and prints as redacted.
- **Pinned to its address.** The token is stored with the `cloud.api_base` it
  was issued by. If the setting has changed since, every call refuses and sends
  nothing; unlinking is the exception, and revokes at the stored address, so
  the token is not left live on a server this PC can no longer reach by
  accident. The address must be `https` (`http` only to this machine) and no
  redirect is followed. An unusable address falls back to the default for
  every call but linking, which refuses: a token pasted for one server is not
  sent to another.
- **Link, status, unlink.** `cloud_link_start` asks the server for a code and
  runs one attempt as its own task, in memory, which polls for the token
  ([cloud.md](cloud.md#linking-with-a-code)); closing the window does not stop
  it. A devtools build can also paste a token (`cloud_link_with_token`). Both
  store a token only after `GET /v1/me` accepts it as a device token. `cloud_unlink` sends
  `DELETE /v1/device`, then deletes the token locally whatever the server
  answered, including no answer. `cloud_status` sends nothing when not linked,
  and reads the plan and usage from the upload queue's cache when it holds
  them, asking `GET /v1/me` only when it holds none. Linked means a token is
  stored, and nothing else.
- **Delete a VOD.** `Account::delete_vod` is `DELETE /v1/vods/{id}` for
  `cloud_delete_vod`: a `204` is success, a `404` and a `403` have their own
  text, and nothing is written. The queue is asked for a sync after a success,
  and the sync drops the `done` row.
- **A `401` unlinks, once.** Any call made through `Account::send` that gets a
  `401` removes the token only if it is still the one that was rejected, so
  several calls failing together, or a late one for a replaced token, unlink at
  most once and never remove a newer link. The caller that removed it raises the
  one "unlinked" notification. A `403` is handled only when linking. A call
  still out when the person unlinks comes back `401` too; that raises nothing,
  and an answer that arrives for a link already gone is dropped.
- **What the server says is scrubbed.** Its request id, error code, message
  and display name have the token blanked before they reach a log line, an
  error or `settings_kv`, in case a server echoes what it was sent.
- **Not proved by the Linux gate.** The in-memory store covers the logic;
  `cloud::account::credential_manager::tests` is the check for the real store,
  and only the Windows CI job runs it.

---


### Upload transfer

`cloud::transfer` sends one recording's bytes and finishes the upload. The queue
calls one entry point per plan action, sending the file the row's `source_path`
names, which is the audio upload copy when the audio choice made one; each
answers with an outcome and the queue decides what follows. It holds no HTTP
client: `kage-api` is called through `Account::send`, so the `401` rule applies,
and the object store through `Account::put_part`.

- **The token never reaches the store.** A part goes to its signed address with
  `Content-MD5` and no `Authorization` and no `X-Kage-Client`, and no redirect
  is followed. The address must be `https`, or `http` to this machine.
- **A signed address is never logged, stored or put in an error.** It carries
  the store's credentials. A network error is described without its URL.
- **A part is stored as it finishes.** Its ETag, as received, is checked against
  the part's MD5 first. Dropping a run loses only the parts in flight. After the
  first failure no new part starts, and the ones in flight finish.
- **The upload cap paces part bodies only.** With `cloud.max_upload_kbps` set,
  a part body is streamed in 64 KiB chunks, each let through one bucket shared
  by the parts in flight, with a fixed `Content-Length` so the store sees the
  same `PUT` as an unpaced one. The part timeout is the larger of 30 minutes and
  twice the time the cap alone needs for every part in flight. API calls and
  review data are not paced, and a cap set while a part is sending applies from
  the next part.
- **What it writes to the row.** Stored parts and the sent byte count; an
  attempt, with the time from `plan::retry_at`, when a run is to be tried again;
  `failed` and `over_quota`, because the plan function has no input for a
  refusal that is never retried. A stored part clears the attempt count, so ten
  attempts is ten failures in a row.
- **What it leaves alone.** Read-only, address changed, unlinked and client too
  old write nothing and record no attempt.

## Logging

`main.rs` sets `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`, which is what stops a console window flashing over the game. It also means a **release build has no console at all**: `eprintln!` and `println!` write to a closed handle, on the one machine where capture problems actually happen. The log file is therefore the only record of why anything went wrong.

`log.rs` provides that record: a file under `app_data_dir()/logs/`, **written in release builds**, plus one way to write to it.

- **The log ships; the viewers do not.** CLAUDE.md forbids attaching the devtools build to a release, so a devtools-only log could never observe a real failure. The panels that read and present it stay behind `--features devtools`, which keeps the shipped surface to one file and no UI.
- **`error!` / `warn!` / `info!` / `debug!`, each taking the `[tag]` the codebase already wrote by hand.** The tags (`state_machine`, `lcu`, `retention`, `recorder`, …) were already consistent and already greppable; the facade keeps them and adds a timestamp and a level. `error!` is reserved for what a user actually feels: a lost recording, a library that will not open, a deletion that did not free space. Everything that degraded and carried on is `warn!`.
- **`debug!` is off by default**, and exists for the high-volume stream: the per-poll Live Client Data tracker (`live-poll`, shipped; see [recording-pipeline.md](recording-pipeline.md#3-events--markers)). At `info` it would rotate a session's real errors out of the file within one game. `KAGE_LOG_LEVEL=debug` turns it on. The exception is a poll failure that ends a recording, which is a `warn`: it has to be in the log at the default level, because nobody turns `debug` on before a recording is lost.
- **A thing that happens on a timer should say so once, not once per event.** The LCU event socket lives two to three minutes and is then re-established. Each connection writes one `info!` when it ends, carrying how long it lived, the frame counts by kind, and the close code and reason if the peer sent one. Counting frames rather than logging each is the point: the question is about a whole connection, and a line per frame would bury the answer in the thing it explains. It is at `info` rather than `debug`, since a line nobody has enabled cannot explain a session that has already happened.
- **Rotation is 5 MiB × 3.** About two play sessions of history, which is the window a capture bug is diagnosed in.
- **Nothing here may fail the app.** A read-only data dir, a locked file, a full disk: each degrades to "no file logging this session", never to an error a caller has to handle. `write` returns `()` and swallows I/O errors, because recording a game matters more than recording *about* recording one. A failed write drops the sink for the rest of the session rather than retrying every line, because the usual causes do not fix themselves.

### Reading it back

Nothing in the shipped app reads the log; the viewers are behind `devtools`, so a release build carries the file and no UI. The dev portal's Log panel reads it through `dev_read_log`, which filters **in Rust**: the file is capped at 5 MiB, which is far too much to hand a webview in one string.

The *parsing* lives in `log.rs` beside the formatter that defines the format, not in `dev/`. A reader that re-describes the format somewhere else drifts from it the first time either changes; a round-trip test through the real `format_line` is what stops that.

Levels include and tags exclude, which looks inconsistent and is not. Levels are four known values a panel can list up front, so ticking them is an inclusion. Tags are discovered *from the file*, so a panel cannot say "everything except the noisy ones" as an inclusion list until it has already read the file once, and the noisy one (`live-poll`) is exactly what should be hidden on the very first render.


### Why not `tracing`

`tracing`, and `log` + `fern`, both do this and more. What was needed was a timestamp, a level, a tag and a file that rotates; `tracing`'s value is spans and structured fields, and nothing in this app has asked for either. This project has kept its dependency tree deliberately small ([decision 0002](decisions/0002-tauri-and-a-lightweight-budget.md)), and a date crate would have been a second dependency purely to format a timestamp, so `log.rs` hand-rolls Howard Hinnant's `civil_from_days`, which is the same closed form a date crate would run, and pins it with tests for the leap-year and century rules. Revisit when something genuinely wants spans.

### The three things that deliberately do not go through it

- `launch.rs`'s unsupported-mode message, which runs in `run()` **before** `setup` and so before `log::init`: there is no file yet, and it exits immediately.
- The two lines reporting that logging itself could not start. Saying so through the log would say nothing.
- The `SchemaTooNew` block, which is a wall of actionable prose aimed at a person in a terminal. That one keeps its `eprintln!` *and* gets an `error!` line, so the fact is recorded and the explanation is still readable.


## Updates

CI publishes an NSIS installer for a stable release (a pushed tag) and for an alpha (a manual run on `main`) ([ci-and-releases.md](ci-and-releases.md)), and the daemon fetches the manifest itself and tells an installed build about them. The obvious configuration, an updater that installs on its own, is wrong for this app, and each choice below is a decision.

### It notifies; it does not auto-install

**The NSIS updater exits the app and runs the installer.** That is not a
detail of the implementation, it is what installing on Windows *is*: the
running binary cannot replace itself, so the process ends and a separate
installer takes over. Do that while a game is being captured and the recording
in flight is gone, which is the one outcome this whole application exists to
prevent.

So `update::installable` is a gate, `core::install_update` refuses when it
says no, and a person clicks the button. The three states that refuse are
`WaitingForGame`, `Recording` and `Finalizing`, plus the recorder's own
`is_recording()`. Two sources rather than one, because they disagree for a
moment around a start, and either saying yes is enough to refuse. A needless
refusal costs one more click. A wrong permit costs the game.

`WaitingForGame` is in that list even though nothing is recording yet: the
game is loading and capture starts the moment Live Client Data answers.

The gate is checked twice, in the frontend and again in `core::install_update`,
because the button was rendered at some earlier moment and a game can start
between a glance and a click. What performs the install then finalises
the recording anyway, the same call, for the same reason, as
`tray::request_quit`: in a shipped build that is `daemon::update::install`,
which finalises the recording and releases the capture backend before
`launch_installer`.

An "install on quit" variant was considered and dropped. It needs no gate,
because quitting has already stopped everything, but it turns Quit into a
several-minute operation the user did not ask for, at the exact moment they
wanted the app gone.


### The check runs in the daemon

The daemon fetches the manifest itself (`daemon::update::spawn_checks`, which checks 30 s after launch and every six hours after that, and `daemon::update::check`). It does not use `tauri-plugin-updater`: that plugin's API hangs off an `AppHandle`, and the daemon builds no Tauri app. The question "may this install run now" is also answered by whether a game is being recorded, and the daemon is the process that knows.

The check is two pure functions and a fetch. `update::evaluate` reads the manifest Tauri's format already publishes and decides what it means; `update::is_newer` compares with semver rather than as text, because `0.10.0` sorts before `0.9.0` as a string and the first double-digit minor version would have silently stopped offering updates to everybody. Both are tested against documents rather than a network.

The stable endpoint is written in Rust as well as in `tauri.conf.json`, because the daemon cannot read the plugin's config. A test pins the two together, the same way `daemon::IDENTIFIER` is pinned: a mismatch would not crash, it would quietly check the wrong place forever.

### Installing one

`daemon::update::install` runs it: `reqwest` fetches the artifact, `minisign-verify` checks it against the baked public key, the bytes are written to a temp directory, and the daemon runs them with `/S /UPDATE /R` and exits.

**`/R` is what starts the app again.** Without it the update completes and nothing comes back, so the machine has no recorder until someone launches it by hand. All three flags are parsed by the generated `installer.nsi`, so this list is a contract with the bundle rather than with NSIS in general.

**`/R` carries no `/ARGS`, on purpose.** It relaunches the main binary with no arguments, which is `Launch::Ui`, a window. `/ARGS --daemon` would read as more correct, since the daemon is what was updating, but someone pressed Install in a window and watched it disappear; bringing back an invisible background process and nothing else is indistinguishable from an update that broke the app. A window comes back, finds nothing listening, and starts a daemon through `connect_or_start`, so both exist a second later and the visible one is the one that was asked for.

**`installMode: "passive"` in `tauri.conf.json` is dead config.** It is read by `tauri-plugin-updater`, which does not perform the install. The bundle's script parses `/P` for passive mode, which would show a progress bar, but `/S` is what has been observed installing correctly on real hardware, and changing it means verifying the change.

**The artifact is the installer.** Since Tauri v2, `createUpdaterArtifacts` emits `<app>_<version>_x64-setup.exe` beside a `.sig` signing those exact bytes, and the manifest's `url` points at the `.exe`. There is no archive to unpack. The file name is taken from the manifest's URL, reduced to its final component and required to end in `.exe`, so it has nowhere else to go.

Three things about the order are deliberate. **The manifest is re-read rather than remembered**, because it owns the download URL and its signature and holding one for up to six hours across a release means installing something the endpoint has moved on from. **Nothing is written where it could be run until it verifies**: a download that does not verify is not an update. The public key is a second copy of what `tauri.conf.json` carries, pinned by a test, so a mismatch fails closed. **The refusal while recording is `core::install_update`'s gate**, and it is the reason the whole updater is in this process: `installable` takes the supervisor's view *and* the recorder's own, and either saying yes is enough to refuse. The download and signature check are covered against a local server and the refusal paths are covered; the step from a verified file to a running installer needs a published release and an installed build, and is not covered by a test and is not on the release checklist.

### Quiet about interrupting, not about telling

These are two different questions, and they get different answers.

**Interrupting: as little as possible.** An alpha is published whenever a person
starts a run, which can be often, so on that channel "a newer version exists"
can be true most days. A toast,
a system notification or a modal on each of them is a thing the user learns to
dismiss without reading, and the one time it matters, they dismiss that too.
So the entire announcement is a dot on the settings button.

That argument is specifically about **alpha**. A stable release is a
deliberate act, possibly weeks apart, and the risk there runs the other way:
a dot on a gear is easy to sit beside for a month. Whether stable eventually
deserves something louder is open, and belongs with the channel picker.

Notifications in particular stay out of it. A Windows toast for an update is
an interruption that leaves the app to say something the app could say
better, and it competes for the same channel the *recording* notifications use,
the ones that report a capture failing, which are worth reading.

**Telling: everything it knows.** The panel in Settings → About carries the
version, what changed, and the button. The changelog is not decoration:
installing means restarting mid-session, possibly between games, and that is
the user's call to make. A version number alone is not enough to make it:
"0.9.0 is available" gives nobody a reason to say yes or later.

So the notes ride in `latest.json` (CI writes them from the same `git log` the
release page gets, minus the install caveats, which are written for someone
downloading an installer and are simply wrong in a running app) and are
rendered in the row. **As text nodes, never markup**: the manifest is fetched
over HTTPS but is *not* covered by the update signature; only the installer
it points at is. So everything in it is remote text this app did not write.
Building nodes rather than escaping a string means there is no escaping to get
wrong.

The one thing that does interrupt is the backend *refusing* an install,
because the user pressed a button and is owed an answer. A failed download
reports itself in the row instead, since they are already looking at it.

The check runs 30 s after launch and every six hours after that. Late enough
not to compete with the recorder backend coming up, the database opening or
the first paint; slack enough that it is not re-discovering the same answer
all day.

**And once more whenever Settings is opened**, throttled to one a minute.
Those two are not in tension: the six-hour loop is what feeds the *dot*, and
being slack about it is right. The panel is different: it is only read when
someone deliberately opens it, and that is exactly when it is worth being
right. Without this, an answer computed hours ago is what they read, and a
perfectly correct "Up to date." from before the last release looks
indistinguishable from a broken updater.

**"Not checked yet" is not "cannot check".** They are separate states. If they
shared one, a production build would report *"Updates are not available in this
build"* for the thirty seconds before its first check landed, the most alarming
possible wording for "hang on". `CheckResult::Pending` is the seed and renders
as "Checking…"; `Unsupported` is set explicitly, by the one place that decides
this build will never check.

### Windows only

`latest.json` carries a `windows-x86_64` entry and nothing else, which is the
whole story now that Windows is the only platform that builds. A binary
made anywhere else, such as a dev box's `cargo run`, finds no platform entry, and
the About block says updates are not available in this build.

Worth keeping in mind if a second platform is ever added: `.dmg` is not an
updatable bundle format. The updater wants a `.app.tar.gz`, which is a second
bundle target and a second signing path, not a line in the matrix.


### The capture worker and the installer

An installer cannot overwrite a file another process holds open, and the capture worker is another process. It runs the main executable, so the installer's own by-name kill ends it. An install is refused while a game is recorded in any case (above).

### The devtools bundle must never update itself

A dev bundle that updated itself would download the *production* installer and
replace itself with it. `tauri.devtools.conf.json` renames the product
precisely so the two can coexist ([dev-portal.md](dev-portal.md)), and this would undo that in one click.

So `updates_enabled()` is false under `--features devtools`, and the update
seam is never wired: `get_update_status` reports `Unsupported` and both other
commands refuse. It also means `npm run tauri:dev` never has an updater, which
is what you want locally.

Note that it is a **runtime** `cfg!` and not a `#[cfg]` around the wiring.
Compiling the wiring out under `devtools` would leave `CheckResult`'s variants
and `Ctx`'s two update setters constructed by nothing, which is dead code the
devtools clippy run fails the build over because it runs with `-D warnings`
and without `--all-targets`. This way both configurations compile the same
code and only the behaviour differs.

### Where the code is, and why it is split there

`src-tauri/src/update.rs` is pure: `evaluate`, `is_newer`, `decide`,
`installable` and `verify` read no clock, open no socket and name no `tauri`
type. That is the half that can lose a VOD if it is wrong, so it is the half
with the tests. The network half, which a shipped build uses, is
`src-tauri/src/daemon/update.rs`: `spawn_checks`, `check`, `requester` and
`install`.

`lib.rs` has a second network half, `run_update_check` and `run_update_install`
(with `updater_for_channel` and `record_update_result`), which uses
`tauri-plugin-updater` and an `AppHandle`. `wire_updates` runs in the window
process and sets a closure that calls them on the window's own `Ctx`, and the
updater plugin is registered. Nothing calls that closure: the window's `rpc`
sends every command on to the daemon, only `daemon::rpc` calls
`core::dispatch`, and a devtools build returns from `wire_updates` early. So
what a shipped build uses is the daemon's half, and the `lib.rs` one is
compiled and never run.

Between them sits a cell on `core::Ctx` and a single `UpdateRequest` closure,
the same shape as `set_library_changed_notifier` ("One notifier, one seam", above), filled by `daemon::update::requester`, rather than a trait, because a trait here would have to be `async` and
this project has no `async-trait` dependency.

That split buys something concrete beyond tidiness: all three commands are
**synchronous**, and `every_command_round_trips` really does invoke every
command in the dispatch table. With the seam unset, which is what `Ctx::new`
leaves, the update commands answer "not available in this build", so the test
suite never reaches GitHub and `install_update` can never restart the test
binary into an installer.


## The pipe

The command and event surface is a single declaration in Rust, generated into TypeScript and checked in CI. This section is the half that carries it: how a client reaches the daemon.

### Newline-delimited JSON, not a length prefix

Every frame is one `serde_json` value on one line. A length prefix would be
marginally cheaper and considerably harder to debug; this way the protocol can
be read with `cat`, replayed with `echo`, and diffed in a test failure as text.
Nothing here is on a hot path, and the busiest frame is a marker at roughly
1 Hz. JSON cannot contain a raw newline, so the delimiter cannot appear inside
a frame and reading a line is a complete framer.

### Requests carry ids because replies overtake each other

A slow `extract_audio_track` must not head-of-line block a status poll. Commands
are answered on whatever task finishes first, and the client matches a reply to
its request by `id` rather than by arrival order. The daemon never invents an
id; it echoes the one it was given.

Only `lcu_status` is genuinely async. Everything else is blocking work against
SQLite or the filesystem, and runs on `spawn_blocking`, because running it on
the runtime's worker threads would stall every other session behind the slowest
of them and make the ids a promise the transport could not keep.

### Events are a bounded broadcast, and lag is a frame

One broadcast per daemon, one receiver per session, bounded at 512 events. A
client that stops reading must not be able to grow the daemon's memory without
limit, which is exactly what an unbounded channel would let a hung UI do while a
game is being recorded. 512 is more than a whole game's markers and samples, so
a session has to be wedged rather than merely slow to lose anything.

When one falls behind, the oldest frames go and it is told how many, as
`Event::Lagged`. **Not a disconnect:** the client's right move is to re-`hello`
for a fresh snapshot, and it cannot decide that if the socket simply died.

A session subscribes to *topics*, never to individual events, which is what lets
a variant be added to an existing topic without a client change. Subscribing
replaces rather than adds, so narrowing and widening are the same operation and
there is no `unsubscribe` to keep in step.

### A skewed protocol refuses rather than adapts

`hello` carries a version and a mismatch is an error naming both sides. The
updater can replace the daemon under a running UI, so this is a real state
rather than a theoretical one, and a daemon that tried to speak an older dialect
would be guessing at frames it has never seen.

### The server is generic over the stream, and that is load-bearing

Production is a Windows named pipe. The tests drive the same `serve` over a
loopback TCP socket, in milliseconds. That is not a convenience: the alternative
is a protocol whose only exercise is on the Windows box, which is the loop the project is organised to stay out of. The transport is the one part of the daemon that can
be tested honestly without Windows, so it is.

**Loopback rather than a Unix socket.** A Unix socket is a local IPC primitive
like the named pipe, and it would keep the protocol in the dev loop. But CI runs
on `windows-latest` and nothing else, so Unix-only tests would never run there
at all. A loopback socket runs in both places. One Unix-socket test is kept,
gated to where it compiles, because what it proves is that `serve` is genuinely
generic, and that is the claim the named pipe rests on.

Test code that names `tokio::net::unix` must be gated, because it compiles
perfectly on a dev box and not on Windows. Cross-checking with `cargo check
--target x86_64-pc-windows-msvc` does not work either, because `ring` needs a C
toolchain for the target, which is the same reason the Windows build is never
cross-compiled. For anything that differs by platform, CI is the only check.

What still needs Windows is the Win32 message pump and the daemon actually recording a game.

### The endpoint is the single-instance lock, and there is no separate mutex

There is one lock and not two, and the lock is the endpoint: no named mutex is held alongside the pipe.

The thing worth protecting is the address. Two daemons are a problem precisely
because they would fight over one pipe, one database writer and one capture
device, and the pipe is the first of those to be contended. A mutex held while
the pipe failed to bind, or a pipe bound while the mutex was somehow free, are
both states where "is a daemon running" has two answers depending on which lock
you ask. Binding the address answers it once.

Windows gets that from `first_pipe_instance`, which fails with
`ERROR_ACCESS_DENIED` when another process already has a server on the name.
Unix gets it from `bind`, plus a probe: a socket file outlives the process that
created it, so `EADDRINUSE` on its own cannot tell a running daemon from a
crashed one's leftovers. Connecting separates them. Someone answers, or nobody
does and the file is stale and ours to remove. A daemon that could not tell
those apart would refuse to start after a single crash, forever, with nothing to
show for it but silence.

"Already running" is `Ok(None)` rather than an error, and the process exits 0.
A second launch must never signal the first to quit, because the first might be
recording, and a login start that found a daemon already up is a correct
outcome, not a failure to report.

### The name is scoped by build identity

`\\.\pipe\kage.gg.kagerec.<build>`, where the build is
`release` or `devtools`. Two daemons, one from each build, must not bind the
same name: whichever started first would silently own the other's clients,
which means a dev portal driving the release daemon's recorder, or the reverse.

The name carries the *release* identifier in both builds, even though the devtools build has its own identifier. The name is the
single-instance lock, and moving it would let a devtools daemon of the old
name and one of the new run side by side across an upgrade, which is the
two-daemons-one-game failure again.

### The pipe's ACL is explicit, not inherited

A named pipe created with no security attributes gets the creating process's
default DACL, which on a normal account grants that user and `SYSTEM` full
control. That is nearly what is wanted, and "nearly" is doing real work here:
the default comes from the token, can be widened by policy, differs for a
service account, and is written down nowhere a reader of this code would find
it.

So the daemon builds one: `D:P(A;;GA;;;<user>)(A;;GA;;;SY)(A;;GA;;;BA)`. A
protected DACL, so nothing is inherited and the list is the whole list, allowing
this user, Local System and the built-in administrators group. No `Everyone` and
no `Authenticated Users`, because another account signed in to the same machine
is exactly who this keeps out. System and Administrators are in rather than out
because both can take ownership of anything on the machine regardless, so
excluding them would buy nothing and would stop an administrator diagnosing a
stuck daemon.

It matters because the daemon is not a passive thing to connect to. Whoever
opens that pipe can start a recording, delete recordings, and run everything in
the command table.

**SDDL rather than hand-built ACLs.** `InitializeAcl` plus `AddAccessAllowedAce`
plus `SetSecurityDescriptorDacl` is four allocations and three chances to get a
length wrong, in `unsafe`, for what SDDL says in one line. The string is also
checkable against the live pipe with one PowerShell command, which is worth a
lot for something only verifiable on Windows. That read-back is not covered by
a test and is not on the release checklist.

**A failure degrades rather than refuses.** If the SID lookup or the descriptor
fails, the daemon logs it and creates the pipe with default attributes, which is
what it did before this existed. Refusing to start because it could not look up
its own SID would be the worse outcome.


## Paths, logs and data folders

### Paths without an `AppHandle`

The daemon builds no `tauri::App`, so it cannot ask one where anything is. It
resolves the same paths itself, following Tauri's rules rather than inventing
its own: `app_data_dir()` is `dirs::data_dir()` joined with the identifier, and
bundled resources sit beside the executable. `dirs` is the crate Tauri itself
uses, at the version it uses, and was already in the tree through it, so this is
the same function producing the same answer rather than a second implementation
of one rule.

The identifier is the one string both processes have to spell identically, and
it is now written in two places: `tauri.conf.json` (and, for the devtools
build, `tauri.devtools.conf.json`), which Tauri reads, and `daemon::IDENTIFIER`,
which the daemon reads. The UI resolves its data paths through the same
`Paths::resolve`, so within one build the two processes cannot disagree; the
configs still matter for what only Tauri decides, the asset-protocol scope
first. A test parses the first and
asserts the second, because getting this wrong would not crash anything. The
daemon would open a different database in a different folder and record
flawlessly into a library the UI has never heard of, which is the kind of bug
that is found weeks later by a user with no recordings.

### One log file per process

One log file shared by two processes would be two independent sinks appending to one file and, worse, each rotating the
other's file out from under it, since a rename is not something the other
process can be told about. So the stem names the role: `ui.log` and
`daemon.log`, both under `app_data_dir()/logs/`, which is what the ownership
table said all along. The dev portal lists its own files and picks the daemon's up through a directory scan.

**And one per build.** A devtools build writes `daemon-devtools.log` and
`ui-devtools.log`, the way its pipe name and Run value already carry the build,
and a release build keeps the names every shipped version has used. Each build
also has its own data folder (below), so the suffix is redundant, and it stays
because a file copied out of its folder still says which build wrote it. Each
process's first lines name its version, build and pid, because a file name
separates builds but not a reinstall, an update or a restart of the same one.

### Each build has its own data folder

The devtools build's identifier is `gg.kagerec.devtools`, set
in `tauri.devtools.conf.json` and mirrored by `daemon::IDENTIFIER` under
`--features devtools`. Everything under the app data folder is per build: the
library, the recordings, fixtures, the Data Dragon cache and the logs.

The first start also adopts the same build's ninja-recorder library, if there is
one and Kage has none: [data-model.md](data-model.md#adopting-a-ninja-recorder-library).

**Why.** The two builds install side by side and can run at once. If they
shared a data folder, both daemons would see the same game start from the same
client, derive the same file name from its start time, and record into one
path, so each game would leave corrupt files where two good ones were expected.
Remuxes would fail on a file the other daemon holds locked or has just
replaced, and both daemons would run the resume sweep over the same rows. So
each build has its own folder, as its logs and its pipe already do.

**Alternatives rejected.**

- *Put the build in the file name* (`recording-<ms>-devtools.mp4`) and scope the
  resume sweep to rows its own build created. That separates the files and
  nothing else: one database would still take two writers from two processes
  that each believe they own it (the ownership table in [CLAUDE.md](../CLAUDE.md)), both would run the
  startup reconcile over one folder and import each other's files, retention
  would delete from a list the other was still recording into, and every new
  per-recording writer would have to remember the build. The folder split
  separates all of it in one place, and matches how logs and the pipe already
  split.
- *Refuse to record when the other build's daemon is running.* It would keep
  the files apart, but side-by-side testing is exactly what the devtools build
  is for, and it would make recording depend on another process's state.

**The cost, accepted.** The portal no longer sees the release build's library.
A devtools install starts empty; its data comes from the Seed panel, games it records itself,
or recordings copied into its own folder and picked up by the startup
reconcile ([docs/dev-portal.md](dev-portal.md#it-has-its-own-library)).
Inspecting a release library now means copying it, which is also the safer way
to point a tool with raw SQL and a DB wipe at it.

**What moves with the identifier.** Tauri keys more than `app_data_dir()` off
it: the WebView2 profile (`%LOCALAPPDATA%\<identifier>`), the AppUserModelID the
installer gives the shortcut and `daemon::notify` attributes toasts to, and the
uninstaller's "delete application data" option. All of those are better split:
uninstalling the devtools build with that box ticked leaves the release
build's library alone. The install directory, uninstall entry and Run value were
already keyed off `productName` and do not move. Updates do not apply, since a
devtools build never updates itself ([Updates](#updates)).

**The recordings folder is not a setting**, so the two builds cannot be pointed
at one folder by configuration. If it ever becomes one, a folder shared between
builds is the shared-data failure again, and the setting needs to refuse it or say so.


## Startup and shutdown

### Startup and shutdown order

The log is opened first, before anything that can fail. In a release build
`main.rs`'s stderr goes nowhere, so a daemon that died before it had a log would
leave no trace anywhere, and the only symptom would be a window that flashed and
closed.

A second daemon, which finds the endpoint owned and exits, should still touch
nothing. It does not need to. Rotation happens on *write*, past 5 MiB, and the
quiet path writes nothing: it opens the file, finds the endpoint owned, and
exits. The "logging to ..." line is emitted after the bind succeeds rather than
at `init`, which is what keeps the second daemon silent.

The endpoint is still bound before the database, because binding it is the
single-instance check. Opening the database copies it first if there are
migrations to run, and a failure there ends the start
([A library that cannot be opened](#a-library-that-cannot-be-opened)).

Shutdown runs the other way: stop accepting, publish `DaemonShuttingDown` so a
connected UI can say why it is about to lose its connection instead of showing a
dead pipe, then finalize whatever recording is in flight. That last step is the
one worth the wait. Killing a daemon mid-game leaves a fragmented MP4 with no
row, recoverable only by the next startup's reconcile and stripped of its
markers, so a clean stop finalizes first and exits second.

Between the two it releases the capture backend. Without that, the
kill-on-close job would end the worker at exit: nothing would be lost, since the
recording had been finalized, but the worker would never run its own `Release`,
and a clean quit would look like a crash in both logs. The release is bounded at the
daemon, not only in the backend, because the own backend allows a worker 30 s
to exit and a wedged driver should not hold a quit that long: after five
seconds the daemon exits anyway and the job does what it always did. It runs on
a plain thread rather than `spawn_blocking`, because dropping the runtime waits
for blocking tasks and would undo the bound.

### The UI opens its log before the builder, for the same reason

The UI's log is opened by `run` before the builder, not as the opening
statement of Tauri's `setup` hook, which reads like the earliest point there is
and is not. Three plugins initialise before `setup` (opener, notification and
updater), the generated context loads before it, and the whole of
`tauri::Builder::build` runs before it, the windowing runtime included. Every
one of those can fail, and a failure there reaches a message on a stderr that a
`windows_subsystem = "windows"` build sends nowhere.

An app that flashes and closes with `app_data_dir()` not existing at all has
died in that window. The missing directory is the diagnosis: `log::init`
creates it, so its absence proves the process died before the first line of
`setup`.

So `run` opens the log before the builder, through
`daemon::Paths::resolve` rather than `app.path()`: there is no app yet, and
resolving those paths without one is what that function exists for. `build()`'s
failure is not an `expect`. It logs the reason and exits 3, beside
`daemon::run`'s 2 and the library's 1, so the three fatal starts stay
distinguishable to a caller that can see nothing but an exit code.

What this cannot cover is a process that dies in the loader, before `main` runs
at all. That leaves no log by construction, whoever opens it. The difference is
that the silence is itself a result: a launch that still writes nothing has
ruled out everything after the loader, which separates the loader from everything after it.

### A setting the daemon acts on gets its own command

`set_ui_pref` writes a `settings_kv` row and nothing else, which is enough for every key the daemon re-reads when it needs it. A setting where writing the row is not the change, because the daemon has to validate it, refuse it mid-game or replace live state, gets its own getter and setter, and the setter returns the daemon's state afterwards rather than an acknowledgement, the shape `set_autostart` has.
