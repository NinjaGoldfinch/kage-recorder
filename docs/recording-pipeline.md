# The recording pipeline

The core workflow: from "League isn't running" to "a tagged VOD is in the
library." This is the document to read before touching `state_machine/`,
`lcu/` or `live_client/`.

---

## 1. The happy path, end to end

```mermaid
sequenceDiagram
    autonumber
    participant U as Player
    participant C as League client
    participant G as Game process
    participant S as Supervisor
    participant R as Recorder
    participant D as SQLite
    participant UI as Library UI

    U->>C: Launch League
    Note over S: lockfile::watch polls every 2 s<br/>(backs off to 30 s while no client)
    C-->>S: lockfile appears (pid, port, password)
    S->>S: Idle → ClientRunning
    S->>C: gameflow::watch (WebSocket, polling fallback @ 1 s)

    U->>C: Start a game
    C-->>S: phase = InProgress
    S->>S: ClientRunning → WaitingForGame
    S->>G: live_client::poller::watch @ 1 Hz

    Note over G: loading screen, port 2999 not up yet
    G-->>S: first successful /allgamedata
    S->>S: WaitingForGame → Recording
    S->>R: start(RecordConfig)
    S->>D: begin_recording (row opened, finished_at NULL, audio layout from current_audio)
    S->>D: start_game (game, block, objective snapshot)
    S->>S: record started_at + first gameTime → TimeAlignment

    loop every second until the game ends
        G-->>S: allgamedata snapshot
        S->>S: MarkerTracker → new markers (kill, death, dragon …)
        S->>S: team_diff → one advantage sample
        S->>S: LiveSummary::absorb → champion, KDA, mode, outcome
        S->>S: scoreboard (last good) → items, trinket, spells, every player's runes
        S->>S: GameIdentity::absorb → game id, queue
        S->>D: write them as they arrive (so a crash keeps them)
        S->>D: archive the raw snapshot, at most once a minute (#349)
        opt the response is unreadable (not a 404)
            G-->>S: something that does not parse
            S->>S: mark the session "unreadable since the last sample"<br/>(first one of the game saved to logs/)
        end
    end

    C-->>S: phase = EndOfGame (or 2999 stops responding)
    S->>S: Recording → Finalizing
    S->>R: stop()
    R-->>S: finalized MP4 path
    S->>D: finalize_recording, one transaction: the row,<br/>markers + samples against the final alignment,<br/>and the game (champion, matchup, result, end, widen block)
    S->>D: archive the last raw snapshot with players (#349), after the commit
    S->>D: retention::enforce_now
    S-->>UI: emit "library-changed"
    UI->>D: list_recordings
    S->>S: Finalizing → ClientRunning
    Note over S,D: settle, off this path: trim, then the summary,<br/>each result recorded, then recordingSettled
```

## 2. The state machine

`state_machine::machine::StateMachine::handle` is a pure function with no I/O,
no clock and no async, which is why the whole edge-case matrix below is covered
by unit tests that need neither League nor Windows.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> ClientRunning: lockfile appears<br/>▸ StartGameflowWatch
    ClientRunning --> Idle: lockfile gone<br/>▸ StopGameflowWatch
    ClientRunning --> ClientRunning: lockfile changed (client restart)<br/>▸ Stop + StartGameflowWatch
    ClientRunning --> WaitingForGame: phase InProgress / Reconnect<br/>▸ StartLiveClientPoll
    WaitingForGame --> ClientRunning: phase left the game<br/>(dodge, FailedToLaunch)<br/>▸ StopLiveClientPoll
    WaitingForGame --> Idle: lockfile gone<br/>▸ Stop watch + poll
    WaitingForGame --> Recording: Live Client Data reachable<br/>▸ StartRecording
    Recording --> Finalizing: phase EndOfGame<br/>or Live Client Data gone<br/>▸ StopRecording
    Recording --> WaitingForGame: capture lost (worker died)<br/>▸ StopRecording<br/>(+ StopLiveClientPoll once<br/>3 restarts are spent)
    Finalizing --> ClientRunning: FinalizeComplete
    Finalizing --> Idle: FinalizeComplete<br/>+ client vanished
```

**Actions, not side effects.** `handle` returns a `Vec<Action>`
(`StartGameflowWatch`, `StopLiveClientPoll`, `StartRecording`, …). The
supervisor is the only thing that executes them, so "what should happen" and
"how it happens" are testable apart from each other.

### Which signal drives which transition

| Signal | Source | Cadence |
|---|---|---|
| `LockfileChanged` | `lcu::lockfile::watch` | poll every 2 s, backing off to 30 s while absent. A lockfile whose pid has exited counts as absent: a client that crashes or is killed leaves the file behind |
| `GameflowPhase` | `lcu::gameflow::watch` | LCU WebSocket, falling back to 1 s polling. Both read the *current* phase on connect, not just changes to it. The socket lasts two to three minutes and is re-established; see below |
| `LiveClientUp` / `LiveClientDown` | `live_client::poller::watch` | 1 Hz. `Down` needs 5 consecutive *transport* failures, ~5 s; backoff to 10 s only once down |
| `FinalizeComplete` | the supervisor itself, after `stop()` and teardown | once per game |
| `CaptureLost` | the supervisor, when `Recorder::capture_lost` reports the recording's capture gone: asked the moment the own backend's worker pipe closes (`Recorder::watch_capture`), and on every Live Client poll as a net under that | at most once per recording |

Alongside those, one request that drives no transition: entering
`WaitingForGame` also fires a single `GET /lol-gameflow/v1/session` to learn
*which* game is starting: `gameId`, the real `queueId`, and whether it is a
custom. See "Identifying the game" below.

#### The gameflow socket is short-lived, and that is absorbed by design

An alpha.49 log showed the LCU event socket living two to three minutes and
then being re-established, repeatedly (#146). Nothing breaks, because the
reconnect reads the current phase over HTTP immediately after subscribing and
`last` de-duplicates, so a change landing in the two-second gap is picked up by
that read rather than lost. That ordering is the one "Subscribes to phase-change
events, **and reads the phase we are already in**" already argues for.

It was invisible for a different reason: a stream that simply ends falls out of
the read loop and returns `Ok(())`, which the caller treats as nothing worth
mentioning. Two of the three closes in that log produced no line at all, and the
only reason anyone noticed was that #142 had made the *reconnect* announce
itself. Each connection now logs one line when it ends, carrying how long it
lived, how many frames of each kind it saw, and the close code and reason if the
peer sent one. The read loop used to discard `Message::Close` along with
everything that was not text, which is exactly the frame that answers why.

**Pongs are not ours to send.** A plausible reading of the code is that nothing
writes after the initial subscribe, so an LCU ping would go unanswered and the
server would drop us on a timer. That is not what happens: tungstenite queues a
pong for every ping and flushes it from inside `read`, which is what
`ws.next()` drives, so replying manually is wrong rather than missing. The ping
and pong counts are in the close line so a real session can show whether the
client pings at all.

### The capture backend's warm window

Orthogonal to the transitions above, and driven off the resulting state rather
than off any `Action`: the supervisor calls `Recorder::prepare` on every state
except `Idle`, and `Recorder::release` on `Idle`. In practice that means the
Windows backend is warm for exactly as long as the League client is running,
because holding it from launch to exit is the largest single item on the
idle-RAM budget ([architecture.md](architecture.md#the-recorder-trait-boundary)).

`prepare` is only a pre-warm, and `start` brings the backend up itself if it has
to, so a client that goes straight into a game is safe, and `release` is a no-op
while a recording is in flight.

While recording, every fifth Live Client poll (the first, the sixth, and so on;
about every five seconds) also calls `Recorder::collect_output`. It drives no
transition either. It exists for a backend whose worker's output only leaves
its IPC pipe while a command is waiting for a reply, which the backend earlier
releases recorded with was (#221); the own backend's worker writes its own log
and leaves the default no-op. The call uses `try_lock`, so a recorder that is busy
starting or stopping is skipped rather than waited for.

### Edge cases the pure tests cover

| Case | Behaviour |
|---|---|
| Game crashes mid-match | Live Client Data stops responding → `LiveClientDown` → finalize normally; footage up to the crash is kept |
| Client crashes mid-match | lockfile disappears → finalize, then `Idle` |
| Client crashes before the game loads | `WaitingForGame` → `Idle`, nothing recorded, nothing to finalize |
| Reconnect to a game in progress | Identical to a fresh start; the machine has no memory of *how* it reached `WaitingForGame`, so recording begins when 2999 answers (later than a from-the-start recording), and carries only the events after that (see "A recording started mid-game") |
| Practice Tool | Reports the same `InProgress`/`Reconnect` phases, so it is not special-cased |
| Dodge / cancelled champ select | `WaitingForGame` bounces back to `ClientRunning` without ever recording |
| Client restart during finalize | Handled regardless of ordering against `FinalizeComplete` |
| Capture worker dies mid-game (#299) | `CaptureLost` → `WaitingForGame` at once, stopping the recording: the file is repaired and the row finished by id with the file's own length and an "ended early" problem. The watchers stay up, so the next poll records the rest of the game into a second recording |
| Capture worker keeps dying | Restarted at most 3 times per game (`MAX_CAPTURE_RESTARTS`); the next loss also stops the Live Client poll, so the game is waited out in `WaitingForGame` and its end returns to `ClientRunning`. Refilled for the next game |
| Capture lost as the game ends | Whichever event arrives first wins; `CaptureLost` outside `Recording` is a no-op, and the recorder reports a loss only once |

### Known gaps

Two cases are **not** verified, both because they need a live client on real hardware, and neither comes up in ordinary play. **Spectator mode:** no phase beyond `InProgress` and `Reconnect` is special-cased, so if spectating also reports `InProgress` it would be recorded, and that can only be confirmed live. **Machine sleep:** the poller's backoff and the lockfile watch should recover after wake, but it has not been simulated.

## 3. Events → markers

Each 1 Hz snapshot goes through `live_client::events`, which owns all three
halves of the transform: discrete events become markers, the same snapshot
yields one row of the advantage time series, and it also updates the
match summary the finalize writes onto the `recordings` row.

```mermaid
flowchart TB
    SNAP["/liveclientdata/allgamedata"] --> ID["Match activePlayer against allPlayers"]
    SNAP --> EV["the events list"]
    ID --> CL
    EV --> DIS["First poll only: disown events<br/>from before capture began<br/><small>game time, not video time (#199)</small>"]
    DIS --> DEDUP["Drop events already seen<br/><small>matched on EventID; the endpoint<br/>returns the whole list every poll</small>"]
    DEDUP --> CL{"classify_event<br/><small>are we named in it?</small>"}
    CL -->|"no"| DROP["dropped<br/><small>never becomes a marker</small>"]
    CL -->|"killer / victim / assister"| K["kill · death · assist"]
    CL -->|"killer / assister"| O["dragon · baron · herald · voidgrubs<br/>turret · inhibitor"]
    CL -->|"acer / recipient"| M["ace · multikill · first_blood"]
    K --> AL
    O --> AL
    M --> AL
    style DROP fill:#eceff1,stroke:#90a4ae
    AL["TimeAlignment::video_time_s<br/><small>game time → video time</small>"] --> MK["Marker rows"]
    ID --> TD["team_diff<br/><small>gold estimate, kills, CS</small>"]
    SNAP --> TD
    TD --> SM["Sample rows @ 1 Hz"]
    ID --> SS["self_summary<br/><small>champion, KDA, mode</small>"]
    EV --> GE["GameEnd → Result<br/><small>Win / Lose, else unknown</small>"]
    GE --> SS
    SS --> ABS["LiveSummary::absorb<br/><small>newer wins, but a known<br/>value is never given back,<br/>and a Viego stays a Viego</small>"]
    ABS --> ROW["recordings row @ finalize"]
```

`find_us`, the `Match activePlayer against allPlayers` step above, is
shared by `team_diff` and `self_summary`, so there is one answer in the
module to "which of these ten players are we" and one place to fix it.

**Why `absorb` and not just the last snapshot.** `GameEnd` appears in the
event list on one poll and the game process routinely exits before the next
one lands, so the poll that carries the outcome is often the last that ever
succeeds. Reading metadata off the final snapshot alone would lose the
result of most games. A value once known is therefore never overwritten
with `None`.

**`champion` has one more exception: a Viego stays a Viego** (#203). Viego's
passive takes over a champion he helped kill, and while it lasts Live Client
Data reports him under that champion's name, so a game that ended
mid-possession used to land the possessed champion on the row. No other
champion changes mid-game, so `settle_champion` believes any poll that says
Viego and, once one has, ignores every other name. Viego is recognised by
`rawChampionName` (`game_character_displayname_Viego`, independent of the
client's language) or by name, and stored as `Viego`. A recording that starts
mid-possession, as one does after a daemon restart, is corrected when the
possession ends; one that sees only the possession cannot be, and relies on the
deferred patch's `correct_champion` (see [data-model.md](data-model.md)).

**Marker kinds** (`MarkerKind::as_str`, matching `markers.kind` in SQLite):
`kill`, `death`, `assist`, `dragon`, `baron`, `herald`, `voidgrubs`,
`turret`, `inhibitor`, `ace`, `multikill`, `first_blood`. `custom` exists
in the schema for hand-added markers. The review draws neither `ace`,
`multikill` nor `first_blood`, which repeat a kill it already shows, but they
are still recorded (see [frontend.md](frontend.md)).

**A kill, death or assist names champions as well as players.** The event
carries only names, so `classify_event` looks each one up in `allPlayers`
(`champion_of`) and adds `victim_champion` / `killer_champion` to the payload
beside `victim` / `killer`. A name that is not a player, such as a turret,
gets `null`.

### What ends a recording, and what must not

`LiveClientDown` transitions `Recording → Finalizing`, so whatever decides
to fire it decides when a VOD stops. It used to fire on the **first** failed
poll, which cost a real game half an hour of footage after 543 consecutive
successful polls ([#74](https://github.com/NinjaGoldfinch/ninja-recorder/issues/74)).

Two rules now stand between a failed request and a finalize.

**A response we could not read never ends a recording.** It is proof of the
opposite: something answered, so the game is running. It is also the one
failure guaranteed to repeat, since a payload the parser cannot read will not
start parsing next second, so treating it as "game over" turns a cosmetic
problem into a lost game. `LiveClientError::means_endpoint_gone` draws the
line: only a request that got **no response at all** (connection refused, or
the 3-second timeout) counts. An HTTP error status came from a live server
and does not.

**Five consecutive transport failures, not one.** The trade is asymmetric:
being too tolerant costs a few seconds of post-game screen on the end of a
VOD, being too strict costs the VOD. While still hoping, the poller stays at
its normal 1 Hz rather than backing off. The exponential backoff exists for
the long stretch between games, and applying it here would stretch five
failures across fifteen seconds instead of five.

The dev portal can also record that socket's whole output to disk without filtering (`dev::events`, [dev-portal.md](dev-portal.md)). It is a second connection rather than a tap on this one, because this watch's lifetime belongs to the state machine and a debug tool has no business in the path that decides when recordings start.

Underneath both, **every list in a snapshot** is parsed leniently
(`events::lenient_list`): an entry whose shape we cannot read is dropped and
the rest of the snapshot survives. This used to be true of the event list
alone, on the theory that everything in `allPlayers` was defaulted, but
`default` only covers a *missing* key. In #305 a list arrived as a JSON
object 38 seconds into a Practice Tool game, and every poll for the rest of
the game failed to parse: no markers, no samples, no scoreboard. So
`allPlayers`, each player's `items`, each event's `Assisters`, and the stored
scoreboard's `players`, `items`, `spells` and `spell_ids` all accept an array,
an object (read as its values, in numeric key order when the keys are
numbers), or null, missing or a scalar (read as empty). The first coercion of
each field is logged once, at warn, naming the field. `Stolen` and
`KillStreak` additionally accept whichever spelling the client uses, since
Riot has historically sent booleans in this API as the strings
`"True"`/`"False"`.

**A response that still fails names where.** `client::parse_all_game_data`
parses through `serde_path_to_error`, so the warning reads
`failed to parse response json at allPlayers[0].items: …` rather than "line
237 column 12" of a response nobody kept. The poller also writes **the first
unreadable response of each game** to `logs/live-client-unreadable.json`
(overwritten by the next game that has one, capped at 1 MiB), so a report from
a real box comes with the payload.

**An unreadable stretch is game, and the trim is told so.** The poller reports
each unreadable response (not a 404, which is the API saying the game is over)
to the supervisor, which marks the session until the next sample. At finalize
the mark is stored as `RecordingDiagnostics::unreadable_at_end`, and the trim
cuts a post-game tail only when it is `false`: the last sample is the last
*readable* moment, and in #305 the tail measured from it was 43 seconds of
real gameplay ([decision 0021](decisions/0021-dead-ends-skipped-not-cut.md)).

**That leniency is load-bearing right now, not defensive.** It was written
from documentation, and the captured game confirms it: `Stolen` arrives as the
string `"False"` six times in
`fixtures/live-client/captured-allgamedata.json`. `flexible_bool` absorbs it,
nothing fails, and nothing said so until `shapes::mistyped_fields` existed,
which is the exact silent loss #113 was about. A field Riot spells that way
*without* a lenient reader waiting costs the whole event instead.

**What it drops is recoverable afterwards, and that is deliberate.** Dropping
the entry is right while a game is running, and #74 is what happens when one bad
event takes the whole payload with it, but it used to leave nothing behind
except a `debug!` line in a log nobody kept, so the shape that caused it was
gone with the game. Fixture capture writes the raw payload
([league-client.md](league-client.md#fixtures)), so re-parsing it reproduces the
same failure exactly: `shapes::unreadable_events` re-runs the parse over every
captured payload and reports each shape it could not read, with the JSON that
broke it. See [dev-portal.md](dev-portal.md) for where that surfaces.

That pairs with `shapes::unmodelled_events`, and the pair is the whole
diagnosis: one lists events that parsed perfectly well and then classified to
nothing, the other lists events that never parsed at all. The two failures look
identical from the outside, in that neither produces a marker, and have
completely different fixes.

Two more sit alongside them. `shapes::mistyped_fields` reports a modelled field
whose JSON type is not the one modelled, and marks whether a lenient reader
absorbed it. A *tolerated* mismatch is a value silently lost rather than an
event dropped, and it is invisible everywhere else. `shapes::unread_event_keys`
reports keys on events that nothing reads, which is what a new field from Riot
looks like. Both are scoped to the events array rather than the whole payload:
the capture carries 171 distinct key paths and almost all of them are
unmodelled on purpose, so the same check over `activePlayer` and `allPlayers`
would be hundreds of lines nobody reads. Over events it reports nothing on the
real capture, which is what makes a line worth acting on.

**The ladder is read when the game starts, not only when it ends.** The
gameflow session resolved at `InProgress` is where `game_id` and `queue` come
from, and when the queue has a ladder the standing at that moment is read
alongside them and held for the finalize. That reading is the *before* half of
#164's LP measurement, and game start is the only moment it is true: by the
time the game ends the number has already moved. It is best effort and comes
after the identity is stored, because a standing that cannot be read costs a
delta while the identity it is keyed by is what the whole row depends on.

**Riot's `lane`/`role` pair is an inference, and it is measurably unreliable.**
A captured ranked game put a jungler with Smite and 154 camps at
`BOTTOM`/`SUPPORT` and a bot-lane Ashe at `JUNGLE`, leaving one side holding two
supports and the other two junglers. The `timeline` block it comes from arrives
with every per-minute delta map empty, which is what a field the API has stopped
maintaining looks like.

Two things follow. `position` accepts the client's current spelling as well as
the old one. It sends `SUPPORT` where this was written for `DUO_SUPPORT`, so
every support was falling through and being labelled `Bottom`, in the `role`
column as well as in the matchup. And `discard_implausible_positions` drops a
side's positions wholesale when two players share one: five players share five
positions, so a duplicate is proof the inference is wrong rather than a close
call. A missing position empties the matchup, which announces itself; a wrong
one shows a plausible opponent who is not the one you played.

The guess is now the last fallback for the scoreboard's `position`. The first
choice is the end-of-game block's `detectedTeamPosition`, read from the
archived `eog` document (so a block that was not this game's is never used) and
joined to the match-history participant by `puuid`, or by summoner id when
neither side has a `puuid`. A player whose join is ambiguous, whose `championId`
or `isPlayerTeam` disagrees with the participant, or whose side names one
position twice, gets no end-of-game position. The recording's `role` column is
unchanged.

### What each poll leaves behind

Markers and samples are the *product* of a poll. They are not a record of
what the poll **showed**, and the difference matters: a game where the
champion came out NULL, or the markers landed twenty seconds out, or the
recording stopped early leaves nothing behind that says why.

So every poll also writes one distilled line to the log
([daemon.md](daemon.md#logging)), tagged `live-poll`:

```
game=1512.3 cap=1530.0 off=17.70 matched=yes champ=Ahri kda=3/1/2 gold=450 lvl=11 events=12 new=2
```

- `game` / `cap`: the game clock the poll reported, and how long capture
  had been running when it landed. The pair is what the offset is derived
  from
- `off`: the alignment in force, or `-` while the clock has not been seen
  to advance. `-` is not `0.00`: "not yet known" and "aligned" are
  different states and reading one as the other is how a marker ends up in
  the wrong place
- `matched`: whether we could be found in `allPlayers`. `no` silently
  empties champion, KDA and the advantage curve, and the Practice Tool
  ambiguity means it is a real recurring state, not a corner case
- `events` / `new`: how many events the payload carried, and how many the
  `MarkerTracker` had not already seen

The key set and order are fixed even when a value is unknown, so the
stream is greppable and parseable; unknown reads as `-`.

**Distilled rather than raw, deliberately.** A real `allgamedata` response
is tens of kilobytes and arrives at 1 Hz, so keeping every payload would
cost hundreds of megabytes per game. A trace line is about 120 bytes, roughly
200 KB across a game. When the raw stream is genuinely wanted,
that is what fixture capture is for
([league-client.md](league-client.md#fixtures)), and it is on by default until
v1.0.

It is written at `debug`, which is **off** unless
`KAGE_LOG_LEVEL=debug` asks for it: at 1 Hz it would otherwise
rotate a session's real errors out of the file within a single game.

A poll that **fails** is logged too, and that one is not at `debug`. The
first failure after a healthy run is what ends a recording
([#74](https://github.com/NinjaGoldfinch/ninja-recorder/issues/74)), so it
is a `warn` carrying the error, which is what separates "the endpoint went
away" from "the payload would not parse", a distinction that cost a real
game before the error was being recorded at all. Failures *before* the
endpoint has ever answered stay at `debug`: the poller starts when gameflow
says `InProgress`, which is before the game has finished loading, so those
are expected.

### A marker is a seek target, so it has to be about the player

Every kind above is gated on the recording player appearing in the event, as
killer, victim, assister, acer or recipient. An event nobody asked us
about is dropped at classification and never reaches the database.

This is not a size optimisation. Markers drive the review timeline and the
`[`/`]` navigation, so an objective taken while the player was on the other
side of the map is a stop that shows them something they had no part in.
Being on the team that took it is not taking part in it: the filter reads
the event's own name fields, not team membership.

The cost is that it is **irreversible per recording**. Live Client Data is
gone once the game ends, so a marker not captured cannot be recovered for
that VOD. An enemy Baron taken in our absence is dropped along with our
own team's uncontested turrets, and "why did we lose that Baron" is not a
question this VOD can answer afterwards. That trade was made deliberately;
[league-client.md](league-client.md#live-client-data)
records why.

`Stolen` rides in the payload of the neutral objectives rather than
becoming a kind of its own: a stolen Baron is still a Baron, and the
review list renders the flag as a suffix.

### Timestamp alignment

Recording starts on the loading screen, before game time 0, so event times
and video times do not share an origin.

```
offset     = elapsed_since_record_start − gameTime   (sampled at one poll)
video_time = max(0, game_time + offset)
```

A positive offset is the normal loading-screen case (recording ran for a few
seconds before the clock started). A negative offset means recording started
*after* game time 0, which is a reconnect. The clamp to 0 keeps a backdated
event at game start from producing a negative seek target.

```
video time  0s        8s                              40s
            ├─────────┼───────────────────────────────┤
            │ loading │ game in progress              │
recording   ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
            ▲         ▲                    ▲
   Recorder::start    gameTime 0           kill at gameTime 12
                      (offset = +8s)       → video time 20s
```

#### Which poll the offset is measured at

The offset above is only correct if `elapsed` and `gameTime` are sampled at
the same instant *and* `gameTime` is really a clock. Neither holds on the
first poll:

- Recording starts **on** the first successful poll (`WaitingForGame +
  LiveClientUp -> StartRecording`, dispatched synchronously), so `elapsed` at
  that poll is ~0.
- That poll lands on the loading screen, where `gameTime` is a frozen `0`
  rather than a running clock.

`0 − 0 = 0` claims the video and the game start together, which puts every
marker one whole loading screen early. A rise in `gameTime` is not enough
either: `gameTime` likely ticks once while the game loads (0, about 0.1, then
frozen), and a start measured at that tick is under a second into the video.
That is the likely cause of recordings with a long loading screen and nothing
cut; it is read from the code and was seen in no log.

So there are two things. `AlignmentTracker` re-measures on **every** advancing
poll, which absorbs drift a single offset cannot: a game pause freezes the
clock while the video keeps rolling, and dropped encoder frames skew a fixed
offset over a long game. And the **game's start** is measured separately, by
one rule (`game_start.rs`):

- three readings in a row, whose offsets (video time − game time) lie within
  1 s of each other;
- and whose game clock advances at about real speed from each to the next,
  checked step by step: game time over video time between **0.5 and 1.5**;
- the start is the **median** of the three offsets, so rows placed through it
  measure back to the same value.

No such run is **not measured**, which is not zero: the trim cuts neither end,
no gold curve is written, `recordingOffsetMs` is `null` and the player starts
at 0. The finalize logs the start, or why it was not measured, at info.

The rule's limits:

- The speed bounds are proposed and not measured.
- Two real-speed steps while the game loads, followed by a freeze, would still
  be taken for the start. It is not known to happen.
- A pause before the first three running polls (only a custom game can be
  paused) moves what was seen before it by the length of the pause.

```mermaid
flowchart TB
    P["poll: (gameTime, elapsed)"] --> R{"start not yet proven, and<br/>the last three polls are<br/>a running clock?"}
    R -->|"yes"| M["start = median of the three offsets"]
    P --> Q{"gameTime ><br/>previous gameTime?"}
    Q -->|"no: loading screen,<br/>or paused"| H["hold the last alignment<br/><small>None if there isn't one yet</small>"]
    Q -->|"yes"| N["alignment = elapsed − gameTime<br/><small>proven if there is a start</small>"]
    H --> S["stamp markers/samples from<br/>this poll with that alignment"]
    N --> S
    M --> F
    S --> F["finalize: video_time = game_time + alignment<br/><small>with a start: a proven stamp, else the start<br/>without: the stamp, else the first advance, else 0</small>"]
```

The **match summary** rides the same path for the same reason, and needs no
mapping: champion, KDA, game mode, outcome and the scoreboard are written to
the open row as the polls establish them, and only when a poll establishes something new. See
[data-model.md](data-model.md) for why that write is an assignment rather than
a merge. The **game identity** rides with it, absorbed from the
gameflow session rather than from the poll, which is why a killed daemon
leaves a row that knows which game it was.

**Markers and samples are stored with `game_time_s` and mapped twice.** Each
is written once as its poll produces it, against the alignment known then, and
once at finalize. Once a start is proven, everything seen before the proof,
the tick's own sample included, is resolved against the start; everything after
keeps the alignment of its own poll. If no start is ever proven, each keeps its
own poll's alignment, one seen before the clock moved takes the first
advance's, and if the clock never moved at all the fallback is a 1:1 mapping.
Such a marker is still collected (and still fed to `MarkerTracker`, so its
event ID is deduped). Nothing is dropped.

Twice, because a marker is written to the database as soon as the poll that
found it returns, against whatever alignment is known then, and rewritten at
finalize (#150). The first write is what survives a killed daemon; the second
is what makes the position right. Recovery keeps the live positions, and its log
line gives the start its samples measure. The start-up pass of the same start
then moves the rows from before the run to that start, never below 0
([The start repair](data-model.md#the-start-repair)). Where no start was
measured they stay where the polls wrote them.

The finalize deletes and re-inserts rather than trying to work out which rows
changed: only those seen before the proof move.

A reconnect's first poll reports a clock already at, say, 600, which is
indistinguishable from a frozen one until it ticks. That costs one poll of
accuracy (sub-second) instead of the minutes a wrong offset would cost.

#### A recording started mid-game

A reconnect, or a daemon killed mid-game and replaced by one that identifies
the same game, starts a recording whose first poll carries **the whole game's
event list**. `MarkerTracker` dedupes on `EventID` against its own memory, and
a new recording's tracker has none, so every earlier event used to become one
of its markers, and each one clamped to 0:00 at finalize (#199). The recording
that was running when they happened already has them.

So on the recording's first poll, and only that one,
`MarkerTracker::disown_earlier_events` marks as seen every event from before
capture began: earlier than `gameTime − elapsed` at that poll, less a 2 s
tolerance. The comparison is between two readings of the game clock and never
involves the alignment, for two reasons:

- On that first poll no alignment is proven yet, so the live write resolves
  1:1 and an inherited event does not *look* early. A filter on a negative
  video time would only have caught it at finalize.
- When the alignment is wrong, as it may be in a Practice Tool whose clock
  pauses or skips (#198), a video-time filter would drop the recording's own
  events too.

Only the first poll's list is disowned from, because the list is cumulative:
everything a recording could have inherited is already on it, and an event
that first appears later happened while it was recording, whatever its
timestamp says. A Live Client outage inside one recording keeps its session
and tracker, so the polls after it change nothing. A recording that starts on
the loading screen sees a frozen `gameTime` of 0 with capture already running,
which puts the estimate below 0 and disowns nothing. Every error in the
estimate (a pause, a slow first poll) makes it earlier than the truth, which
keeps more rather than less.

Samples need no equivalent. The endpoint has no history for the curve, so a
sample is only ever the state at the poll that took it.

## 4. Finalize

`Supervisor::stop_recording` is the one place a recording becomes a library
entry. It is four steps, and only the first and last do I/O the supervisor
owns:

1. **Stop.** Take the session, read its clock, stop the recorder, and read the
   file's size, the time, the Windows build and the supervisor's copy of the
   game identity.
2. **Decide.** `state_machine::finalize::decide` is pure. From the session, what
   `Recorder::stop` returned and those readings it returns either `NotSaved`
   or everything to store: the row, the markers and samples with their
   video positions resolved, the game's facts, and the warnings to log.
3. **Store.** `Db::finalize_recording` writes the row, the markers, the samples
   and the game in **one transaction** on the writer connection. The live
   document is archived after the commit, best effort.
4. **Publish.** `last_finalized`, retention, `libraryChanged`, `Finalized`,
   `recordingStopped`, `captureProblems`, then one settle request, which runs
   the trim and the summary (section 4b).

It is no longer the place the **row** is created. Since #150 the row exists
from the moment capture starts, hidden from the library by a NULL
`finished_at`, so that markers have somewhere to go as they arrive. What
happens here is that the row is completed: see
[data-model.md](data-model.md), "A recording row outlives the process that
opened it", for the three writers and why this one matches by id.

**A transaction that fails rolls back all of it**, and nothing retries in the
same run. The file stays on disk. `last_finalized` keeps the path and the
markers with `recording_id: None`, and the events go out in the same order
with `recording_id: None`: the "Recording saved" notification still shows, the
About line says "DB WRITE FAILED", no settle is requested, and the
recording is not in the library until the next daemon start. What is left
depends on how the row was written:

- **A row the session opened** stays unfinished and hidden, with the markers
  and samples written during the game. At the next start `recover_unfinished`
  finishes it from the file, looking at the path the row was opened with, which
  is the final path for the shipped backend. What it gets back is the markers
  and samples at their live positions, which the start-up pass of the same start
  then corrects for the rows from before the run: each moves to the measured
  start, never below 0, and where no start was measured they stay
  ([The start repair](data-model.md#the-start-repair)). It also gets the live
  summary and the audio layout from the start; a duration from ffmpeg's probe
  of the file and `finished_at` from its mtime. What it does not get is
  `diagnostics_json`, so no capture problems on the row and no tail evidence
  for the trim, and its game still has no end time.
- **A recording with no opened row** (written by path) keeps nothing but the
  file. Its markers, samples and summary were only in memory, and `reconcile`
  imports the file bare at the next start or rescan.

```mermaid
flowchart TB
    S["take session; read its clock<br/><small>duration_s, before the remux inflates it</small>"] --> A["Recorder::stop()"]
    A --> R["read file size, one clock reading,<br/>windows_build, pending game"]
    R --> DEC{"finalize::decide<br/><small>pure</small>"}
    DEC -->|"NotSaved"| Z["log; keep last_finalized empty<br/><small>toast; recordingStopped crashed;<br/>captureProblems: notSaved</small>"]
    DEC -->|"store"| D["finalize_recording<br/><small>row by id (or by path when there is no id)<br/>+ markers + samples + game,<br/>one transaction</small>"]
    D -->|"err"| E["recording_id = None<br/><small>row stays unfinished for recovery;<br/>UI shows DB WRITE FAILED</small>"]
    D -->|"ok"| F["archive the live document<br/><small>best effort, after the commit</small>"]
    E --> H
    F --> H["last_finalized = {path, markers}"]
    H --> I["retention::enforce_now"]
    I --> J["emit library-changed"]
    J --> J2["notify Finalized, with its capture problems<br/><small>one toast: saved, or saved without …</small>"]
    J2 --> J3["publish recordingStopped,<br/>then captureProblems if it lost anything"]
    J3 --> K["request_settle(recording_id, game_id)<br/><small>off this path, nothing is sent without an id</small>"]
    K --> T["trim, the post-game tail only<br/>if unreadable_at_end is false (#305)"]
    T --> L["deferred LCU patch<br/><small>only if the game and the client are known, see below</small>"]
    L --> W["recordingSettled<br/><small>once the pass has recorded every step</small>"]
    style Z fill:#ffebee,stroke:#c62828
    style E fill:#fff3e0,stroke:#ef6c00
```

### What the recording lost, and who is told

`RecordingOutput::problems` is what the backend reports it lost to a
**failure**, as against what the preset asked for and the machine did not
have: game audio that Windows refused to capture, a microphone that stopped
part-way, a recording that ended before the game did. Discord not running is
not in it ([decision 0011](decisions/0011-failure-shown-absence-not.md)). The finalize does three things with the list,
and nothing at all when it is empty:

- stores it in `diagnostics_json` with the Windows build, which is what the
  library row and the review page read afterwards;
- hands it to the notifier with `Finalized`, which shows "Recording saved
  without game audio: … Please report this with your Windows version" instead
  of "Recording saved". A problem the backend recognised as the user's or the
  machine's doing (a device disconnected, the microphone blocked in Windows'
  privacy settings) is said in plain words with its fix, and without the
  report line ([decision 0011](decisions/0011-failure-shown-absence-not.md), #296);
- publishes `captureProblems` with the row's id, after `recordingStopped`, for
  the strip in an open window.

A `sourceSubstituted` problem is not a loss: another device was recorded in
place of the chosen microphone ([decision 0029](decisions/0029-chosen-microphone-found-stood-in-or-waited-for.md)).
The notification leaves it out of "saved without …" and, when it is all there
is, is titled "Recording saved with another microphone"; the strip says it as its
own sentence; the library's "Recorded without" line leaves it out. It asks for
no report. A build from before it reads the stored problems only as plain JSON,
and the window ignores a kind it does not know, so a downgrade drops the line
and nothing else.

A start the backend refuses has no row. It is the "Recording problem" toast it
always was, now naming the Windows build, beside the crashed `recordingStopped`
and a `captureProblems` with no id carrying `notStarted`. A stop that keeps
nothing is the same with `notSaved`.

A start whose game window is not ready is not that: it is one
`captureProblems` with a `waitingForWindow` problem and no toast, then retried
while the game runs ([capture.md](capture.md#a-game-window-that-is-not-ready)).
A game that ends first is the `notStarted` above, once, with no
`recordingStopped`.

### The review's game (WS9)

Beside `begin_recording`, `start_game` opens a `games` row in one
transaction. The row is linked to the recording, placed in a block by the
2-hour rule, and snapshotted against the objectives active at that moment.
The snapshot is why this happens at start and not at finalize: an objective
retired mid-game was still what the game was played against. At finalize
`finalize_recording` copies the champion, lane opponent, result and end time
onto the game and widens its block to cover it, in the same transaction as the
row. Those copies are what the review
keeps once the VOD is deleted; while the recording exists, the review form
reads through to it, because the deferred LCU patch below corrects the
recording, not the game.

The start-insert logs and carries on. A game that failed to open is made from
the recording inside the finalize's transaction, with no objective snapshot,
because which objectives were active by then is not known. A failure in the
finalize itself does not carry on: it rolls back with the row (see above). See
[data-model.md](data-model.md), "The review tables outlive the recording".

**Finalize rewrites markers, so their ids change.** A note linked to a marker
loses the link (`ON DELETE SET NULL`). P0 writes no notes, so nothing is lost
today; P1, which adds timestamped notes, has to write them only after
finalize or re-link them.

### Identifying the game

Working out which `gameId` just ended is what kept `lcu::match_data` unwired
for months. The client will simply tell you while the game is still running,
so the answer is read once per game rather than deduced afterwards.

```mermaid
sequenceDiagram
    participant GF as gameflow watch
    participant SUP as Supervisor
    participant LCU as /lol-gameflow/v1/session
    participant DB as recordings row

    GF->>SUP: phase InProgress
    Note over SUP: StartLiveClientPoll
    SUP->>SUP: clear pending_game
    SUP->>LCU: GET session
    LCU-->>SUP: gameId · queue.id · isCustomGame
    Note over SUP: loading screen…
    SUP->>SUP: StartRecording (session created)
    Note over SUP: game…
    SUP->>DB: finalize reads pending_game
```

`pending_game` lives on the supervisor, not on `RecordingSession`. The read
happens when gameflow reaches `InProgress`, and recording does not begin
until Live Client Data answers a loading screen later, so there is no
session to put it in yet. Reading it back at finalize also removes the race:
by then the request has resolved either way.

It is **best-effort**. A game that cannot be identified still records, it
just lands without a `game_id` or `queue`. Losing footage over a missing
queue label would be an absurd trade.

`queue` id `0` is kept, because it is the real id for a custom game and the
library labels it "Custom"; only negatives mean "no queue". A `gameId` of
`0` is discarded, because the session exists in the lobby too and zero
means "no game" rather than game number zero.

**Where the row's metadata comes from.** `champion`, `kda_*`, `win` and
`game_mode` are captured *during* the game from Live Client Data, folded
into the session on every poll by `events::self_summary` and written at
finalize. Nothing about that path needs the LCU, so it works in Practice
Tool and customs too.

`game_id` and `queue` come from the gameflow session read above. They are
written twice: the finalize writes them, and the patch below confirms them.

### The deferred LCU patch

`role` and `patch` have no Live Client Data equivalent, and only the LCU can
answer for them. But at the instant `Recording → Finalizing` fires the
client is still in `WaitingForStats`: match history 404s, and the same
transition emits `StopGameflowWatch`, tearing down the task that owned the
LCU connection. Fetching inline would block the finalize behind a request
that is *expected* to fail.

So the row is written from the live values exactly as before, and
`match_summary::patch` fills the rest in afterwards.

```mermaid
sequenceDiagram
    participant SUP as Supervisor
    participant MS as match_summary::patch
    participant EOG as /lol-end-of-game/v1/eog-stats-block
    participant MH as /lol-match-history/v1/games/{id}
    participant DB as recordings row
    participant UI as frontend

    SUP->>MS: SummaryRequest {recording_id, game_id, is_custom, live}, after the trim
    Note over SUP: finalize returns, nothing waits
    loop 2s · 4s · 8s · 15s · 15s · 15s, then give up
        MS->>EOG: GET (our own block, no participant join)
        EOG-->>MS: win · championId · KDA
        MS->>MH: GET (skipped for a custom game)
        MH-->>MS: queueId · role · gameVersion
    end
    MS->>DB: update_match_metadata
    MS->>UI: library-changed
```

**The eog block is tried first, not second.** It is *our own* stats block,
so `teams[].isPlayerTeam` + `isWinningTeam` gives the outcome with no
participant matching at all, which removes the most fragile step in the
whole path (see #59, where a join key that did not exist made every fetch
fail). It is also populated during `EndOfGame`, so it usually answers on the
first attempt. Match history is authoritative but arrives late, and is the
only source for `role` and `patch`; it fills the gaps the block left.

Where both answer, the block wins, because it cannot have matched the wrong
player. Where they *disagree*, that is logged loudly, because the two are
views of one game, so a contradiction almost certainly means the wrong `gameId`
was matched, and that is worth knowing before it mislabels a library.

The retry schedule is a pure function (`match_summary::next_delay`) with a
roughly 60-second ceiling. Past it, the patch gives up **silently**: the row
already carries champion, KDA and outcome from the live path, and a missing
queue id is not worth interrupting the next game over. A 404 or a 5xx is
"not ready yet" and is waited out; an auth failure or no response at all is
"will never work" and stops immediately.

Two skips, both normal and neither logged: no `recording_id` (the row write
itself failed) and no `game_id` (the gameflow read lost its race, or there
was no client, which is simply what Practice Tool looks like).

### What happens when the app does not survive that minute

The schedule runs **in memory**, so a quit, a crash or an in-app update
inside it takes the unfinished patch with it. That mattered more than it
sounds: the gold curve is written by this path and by nothing else, and the
row shows no sign of the gap, because champion, KDA and outcome all come from
the live path at finalize. The failure therefore looks arbitrary, when what it
turns on is "did the app stay open for a minute after the game ended" (#137).

Two things are stored now and one is still derived. **Stored:** the first
pass, as `summary_state` (section 4b), so a recording that has not finished its
first pass is known to be unsettled. **Still derived, for the sweep:** a
*finished* recording with a `game_id` that is missing its `patch`, or that has
live samples but no gold curve in a mode that can have one, *is* an unfinished
patch, and the row already says everything needed. That rule is written once,
as the SQL both `Db::recordings_awaiting_summary` (the sweep's selection) and
`Db::summary_complete` (the pass's per-row answer) use. The sweep also requires
that no step is pending, so it never touches a recording whose first pass is
still running, and after an attempt it turns a `failed` summary into `done`
when the row is now complete.

Those two signals are chosen because the patch can clear both (#201).
`patch` is the one column only match history writes, so its absence means
the summary never landed; once it has, `role`, `queue` and `win` hold
whatever that answer said. Asking for them directly kept every Practice
Tool, ARAM and Arena row in the sweep, because none of those ever has a
`role`, and each was re-fetched and re-written at every client connection for
two days. The curve is only owed when there are live samples to align it
through, and when the game has an enemy team to subtract: a Practice Tool
timeline has none, so `gold_series` returns nothing and the row is excluded by
its `game_mode`.
`write_gold_series` also needs a measured start, which this rule does not ask
for: a recording with samples and no measured start is asked about on each
connect until it is 48 hours old, and gets no curve.
What the curve signal is for is a timeline that lagged the summary: `patch`
logs that failure and writes the metadata anyway, leaving a row with its
`patch` and no curve. An open row
(`finished_at IS NULL`) is never a candidate: that is the game being played,
and match history cannot know about it yet.

`match_summary::resume_pending` runs that query when a client becomes
reachable, which is `start_gameflow_watch` rather than startup: the app can
start long before League does, and a sweep at boot would find nothing and
never run again.

Two bounds keep it from becoming a permanent tail of doomed work:

- **48 hours.** The LCU forgets old games, so a recording it can never
  complete has to drop out rather than be retried at every client start. A
  recording that drops out keeps the `failed` summary it already had.
  Settings → Storage → *fill in* stays the unbounded, deliberate version.
- **Single-shot, not the retry schedule.** `patch` retries because it runs
  seconds after a game ends, while the client is still assembling the result.
  By the time this runs the game is minutes or hours old: the LCU either has
  it or never will, and waiting sixty seconds per recording to re-learn that
  would make a client restart cost minutes of pointless requests.

**What the patch will not touch.** It is a plain `UPDATE` of the post-game
columns, never a re-`insert_recording`. That method's `ON CONFLICT(path)`
takes `pinned`, `size_bytes`, `started_at` and `duration_s` from `excluded`,
so re-upserting a summary would unpin the recording and zero its size. Zero
rows changed is a no-op, not an error: retention runs during the same
finalize, and the user can delete a card at any time.

`champion` is the one column the patch leaves alone when it is already set.
The LCU answers with a champion *id*, which `lcu::champions` turns into a
name by asking the client's own asset store
(`/lol-game-data/assets/v1/champion-summary.json`, fetched once per client
session and cached against its lockfile). It reads that entry's `name`, never
its `alias`, because `alias` is where the legacy internal spellings live
(`MonkeyKing` beside `Wukong`) and one champion under two spellings would
split its games in two everywhere the library sorts and filters. The store
also repeats display names across ids (a `Jade_*` block in the 60000s), which
id → name does not mind and a name → id map could not survive. Filling only
when the column is NULL is the second half of the same guarantee: the two
writers can disagree without the column ever holding both.

An id the store has never heard of, a client that went away, a shape that
would not parse: each of those resolves to no name rather than a wrong one,
and none of them stops the rest of the patch. The outcome and the queue id
are worth more than the name.

**The gold curve rides along with the patch.** Kill and CS diffs are sampled
live at 1 Hz and are exact; gold is not a live number at all. The Live Client
Data API exposes no per-player gold, so it used to be estimated from summed
item prices, an estimate whose error was unbounded, signed in our favour and
time-varying ([decision 0019](decisions/0019-gold-curve-is-riots-number.md)). It now comes from
`/lol-match-history/v1/game-timelines/{gameId}`, which carries Riot's own
per-participant `totalGold` per frame, and lands as its own sparser rows in
`samples`, one a minute against one a second, with every other metric NULL.

The frames carry a game clock, so they go through the same game-time →
video-time alignment the 1 Hz samples did: the game's start, measured from the
stored live samples. A recording whose start was not measured (no samples, or
no running clock) gets no gold: there is no alignment to place frames through.

A frame from before the recording started is outside the video, but it is not
thrown away (#292). Capture starts when Live Client Data first answers, a
fraction of a second after the game clock, so the offset is always slightly
negative and the 0:00 frame always lands just before the video; dropping it
left the chart blank until 1:00. `match_summary::place_gold_frames` keeps
every frame inside the video and, when there is a frame on each side of the
start, adds a point at video time 0 with its gold interpolated linearly
between them. A mid-game start (#198) is the same rule between whichever two
minutes straddle it. Nothing is added when a frame lands exactly on 0, or when
no frame precedes the start. Frames after the video's end are kept, as they
always were. A curve written before this fix still starts at 1:00: Fill in
only asks for a curve when a row has none, so it does not rewrite these.

A custom or practice game gets none either, since it never
reaches match history, and that renders as "no gold data for this recording",
never as a flat zero line, because a zero line reads as "you were even".

**Known gap:** neither endpoint's shape has been seen off a real client.
Both are modelled from the LCU's own OpenAPI spec, so every field is
optional and an unrecognised response degrades to "this source knew less"
rather than failing. `dev_patch_match_summary` drives the whole path against
a live client without playing a game.

### The scoreboard is captured, not fetched

All ten champions, their KDA and CS, the items and spells they finished with,
and our own rune page come from the Live Client Data poll, the same 1 Hz
stream the markers and the advantage curve already ride. Nothing extra is
requested, and the LCU is not involved: it is written to the open row with the
match summary whenever a poll changes it, and again at finalize, from what the
game itself was saying while it was running. A daemon killed mid-game leaves
the scoreboard as it stood at the last poll, which is where the footage ends
too (#200).

**Last good, not last.** The poll carrying `GameEnd` is often the last one that
succeeds; the ones after it, during the end-of-game screen or as the process
exits, come back with no `allPlayers` at all. So a snapshot with no players
yields no scoreboard and the session keeps whatever it captured before;
overwriting would trade a real scoreboard for the absence of one. Same
asymmetry, and the same reason, as `LiveSummary::absorb`.

**Which of the ten is us is decided in Rust**, by the same `find_us` the
advantage curve uses, and stored as a flag on the player. That question already
had exactly one answer and must not grow a second one in the frontend out of
champion names.

## 4a. Labelling what predates all of this

Everything above only labels recordings made *after* it shipped. Older rows,
and anything `reconcile` imported from a folder the user pointed at, have no
`game_id`, because a finalize captures one *during* the game and these rows
never had one.

`backfill::run` is the manual pass that fixes them, triggered from settings and
never on startup: it is a bulk read against the user's client and the moment to
do that is theirs. One request for the match history and one for the summoner
cover the whole run, because the list response carries entire game documents:
forty unlabelled recordings cost two requests, not forty-two.

The only handle left is the clock, so `match_recording` compares windows: the
recording ran from some instant for some length, and so did a game. A game
counts when it overlaps by at least half of the shorter of the two windows,
which is loose enough for a recording that brackets the loading screen and
tight enough that consecutive games in one session do not brush each other.

```mermaid
flowchart TD
    START["rows missing anything<br/>the pass can fill"] --> EACH[for each row]
    EACH --> OVER{"games overlapping<br/>≥50% of the shorter window"}
    OVER -->|none| SKIP["unmatched<br/><small>older than the client's history,<br/>or a custom, or not a game</small>"]
    OVER -->|exactly one| PATCH["update_match_metadata<br/><small>same UPDATE the deferred patch uses</small>"]
    OVER -->|more than one| REFUSE["ambiguous: write nothing"]
    style REFUSE fill:#ffebee,stroke:#c62828
    style PATCH fill:#e8f5e9,stroke:#2e7d32
```

**It also rebuilds the scoreboard.** A recording made before the live capture
existed has no `scoreboard_json`, and the match-history document carries enough
to reconstruct one: every participant's champion id, items, spell ids, perks,
level and minion counts. That fills a gap and never corrects one, because
`fill_scoreboard` writes only where the column is NULL, because a scoreboard
captured live came from the game itself while a rebuilt one is Riot's account
of it afterwards, and the live one has things the rebuild does not.

The two differ in one visible way: match history reports spell **ids** where
the live client reports **names**. Both are stored as they arrive rather than
one being converted into the other, since converting would need Data Dragon in
a path that otherwise only talks to the League client.

**And the gold curve, where one is owed.** A row matched to a game can be
complete in every other column and still have lost its curve (#137), so the
candidate query flags it separately as `needs_gold`, by the same rule the resume
sweep uses: it has live samples to align the curve through, and its
`game_mode` is not `PRACTICETOOL`, whose timeline has no enemy team to subtract
and yields no points. Without samples `write_gold_series` would give up before
asking; without the mode check every Fill in spent a sides request and a
timeline request on each Practice Tool row and wrote nothing. Such a row is
still scanned, for the `role` it never has, and patched like any other; the
report only counts curves recovered, so it never calls the missing one a
failure.

**More than one match is refused, not resolved.** A card labelled with the
wrong game is worse than one left unlabelled: the value of this library is that
what it says about a VOD is true, and a wrong label is invisible, because
nobody re-checks a row that already looks plausible.

The report counts every outcome rather than only the successes. "Nothing to
fill in" and "nothing could be matched" look identical otherwise, and they mean
opposite things. The second says the recordings are older than the client's
own history, and re-running will never help.

## 4b. A recording settles

A recording is **settled** when no step after capture is pending. There are
three steps, each with a stored state on the row (`remux_state`, `trim_state`,
`summary_state`), one of `pending`, `done`, `failed` or `not_needed`. The
decision is `settle::next`, pure, with the states as data and no clock and no
client in it. It takes the first pending step in the order **remux, trim,
summary**, and says run it, record it as failed (a remux or a trim with no
ffmpeg), or settled. `settle::run::Settler` is the thin wrapper that does what
it says and records each result as it lands.

| Step | Where it runs | Written as |
|---|---|---|
| Remux | Inside the recorder's stop (Windows) and inside startup recovery, **before the row exists** | `done` or `failed` by the finalize or by recovery, `not_needed` for a backend with no file to remux. **Never pending**: it is recorded where it runs |
| Trim | `trim::trim_recording`, after the row is stored | `pending` when the recording has samples (they say where the game began), otherwise `not_needed`. A cut is `done`, nothing worth cutting is `not_needed`, as is a recording whose start was not measured (neither end is cut), an error is `failed` |
| Summary | `match_summary::patch`, with the request the finalize handed over | `pending` when the game has an id, otherwise `not_needed`. Complete is `done`, anything else is `failed` |

The `Run(Remux)` arm exists so `next` is total, and a row set to pending by
hand comes out faststart with `done`. Nothing writes that today.

```mermaid
stateDiagram-v2
    [*] --> pending: finalize or recovery writes it
    [*] --> not_needed: nothing to do, or a row from before
    pending --> done: ran and worked
    pending --> failed: ran and did not, or no ffmpeg
    pending --> not_needed: trim found nothing to cut
    failed --> done: summary only, the connect sweep completes it
```

**One pass, no waiting.** After the finalize, the pass runs the trim and then
the summary, one after the other, so the trim's rebase of the samples is over
before the gold series is written. The summary has one attempt: with the
request the finalize handed over, `patch` on its retry schedule, then the state
is recorded from whether the row now has everything the summary fills in
(`Db::summary_complete`). With no request (the start pickup, or a finalize with
no client) nothing is asked and the state is recorded from the row at once. So
every pass ends, and no pass waits for a client.

**The window waits for the file.** The remux and the trim each rename a new
file onto the recording's path, and the asset protocol (Tauri 2.11.6) opens the
path again for every range request, so a player that began on the old file
reads the new one's bytes at the old file's offsets. The row therefore carries
`file_pending`, derived by `settle::file_may_change` from `remux_state` and
`trim_state` (true while either is `pending`), and the review page loads no
file while it is true. The pass publishes `libraryChanged` after it stores a
remux or a trim state, whatever the outcome (done, not needed, failed, or no
ffmpeg), so the window learns that the file is final; the summary step sends
none. The page waits on this and not on `recordingSettled`, which follows the
summary and can be a minute later. Whether WebView2 would serve old bytes for
an unchanged asset address is still unverified, and this design does not depend
on it: no address is opened before the file is final.

**What `failed` means on the summary** is that the first pass ended without a
complete summary. It is the one state that can still change: the connect sweep
(`match_summary::resume_pending`) turns it into `done` when a later client
answers, within `RESUME_WINDOW` (48 h). A custom game ends there every time,
because match history never answers for one. The remux and trim states never
change once they are not pending, and the file does not change after
`recordingSettled`.

**At start**, `Settler::pick_up_at_start` runs a pass for every finished
recording with a pending step, which is a recording the last run did not
finish settling (a kill during the trim, a recovered row owing its summary).
Before the folder scan, `trim::restore_interrupted_trims` puts the original
back for any recording whose trim is still pending and whose `.untrimmed.mp4`
exists, and removes a stale `.trim.tmp.mp4`: a pending trim never committed its
rebase (`apply_trim` writes `done` in its own transaction), so the backup is
the untouched original, and trimming again from a file already cut would take
the length of the loading screen off the game itself and overwrite the only
copy of the original. `trim_recording` refuses a recording whose
`.untrimmed.mp4` is still beside it for the same reason, so a restore that
could not put the original back fails the trim and cuts nothing.
A `done` trim with a backup beside it (a kill after the commit, before the
backup was deleted) is left alone, and the folder scan still imports that
leftover, as it always did.

**`recordingSettled`** is published by the pass that takes a recording from
not settled to settled, and by nothing else. It is never sent for a row
migrated as settled, an import, or a recording that the finalize or recovery
wrote with nothing pending (from the finalize, that is one with no samples and
no game id). If a state cannot be written, the pass stops without
publishing and the row stays pending for the next start. A crash between the
last state write and the publish loses the event, so a reader takes the states
from the row at start and uses the event for what settles afterwards.

Nothing in catch-up, backfill or the folder scan changed. Catch-up still runs
on every client connect after the sweep, backfill is still manual, and neither
re-runs a remux, a trim or a summary pass.

## 5. Where recording can refuse to start

`retention::has_room_to_record` runs as a preflight from both
`Supervisor::start_recording` and the manual `start_recording` command, and
refuses below one hour of recording at the chosen video level on the
recordings volume: the level's bitrate plus one 160 kbps audio track, about
2.3, 3.7 and 5.5 GB (decimal) for Smaller, Standard and Sharper
(`retention::min_free_bytes_to_record`, from `video::params`). The level is read
once at the recording's start and used for both the floor and the encoder, so
they agree; a missing or unrecognised level is Standard. It fails *open* on a
stat error, because a check that could not run is not a reason to lose a game.
