# Cloud upload

What the recorder needs to know to upload a recording to `kage-api` and keep
its library in step with the cloud copy. Every K1 task in
[IMPLEMENTATION.md](IMPLEMENTATION.md) reads a section of this file by its
heading.

Unlike the other documents here, this one describes a system that does not
exist yet. Until the code lands:

- **Module, table, command and setting names are proposals.** When the code
  disagrees, the code is right and this file is corrected in the same change.
- **Routes and their bodies were checked against `kage-api`'s code on
  2026-12-07.** Where `kage-api` changes, it is right and this file is
  corrected.
- **Some parts belong to a later phase.** They are marked *later*. A K1 task
  does not build them, and K1-27 does not declare their commands early.

Capture is not touched. Everything here is additive and lives in the daemon,
because the daemon is the process that is alive when no window is open. A
recorder that is never linked behaves exactly as it does today and makes no
call to `kage-api`. No token is ever logged, stored in the database or sent to
the window.

## Where it sits

```mermaid
flowchart LR
    subgraph daemon["Kage daemon"]
        SUP["state_machine::Supervisor<br/>existing"]
        SET["settle<br/>existing"]
        DB["db::Db<br/>existing, plus one migration"]
        subgraph cloud["cloud:: new"]
            ACC["account<br/>device token, /v1/me"]
            PLAN["plan<br/>pure: what to do next"]
            Q["queue<br/>thin I/O around plan"]
            PREP["prepare<br/>pre-flight, hashes"]
            XFER["transfer<br/>parts, ETags"]
            SYNC["sync<br/>cloud library to local state"]
        end
        RPC["daemon pipe<br/>existing"]
    end
    Cred[("Windows<br/>Credential Manager")]
    Api["kage-api"]
    Store[("Object store")]
    UI["Kage window"]

    SUP -->|"phase changes"| Q
    SET -->|"recordingSettled"| Q
    Q --> PLAN
    Q --> PREP
    Q --> XFER
    Q <--> DB
    ACC <--> Cred
    ACC --> Api
    XFER --> Api
    XFER ==>|"signed part URLs"| Store
    SYNC --> Api
    SYNC --> DB
    UI <-->|"commands, events"| RPC
    RPC <--> Q
    RPC <--> ACC
```

The recorder's own rule applies: **a pure decision and a thin I/O wrapper.**
`cloud::plan::next` takes the queue rows, the game phase, the settings, the
account state, free disk space and the clock, and returns a list of actions. No
I/O and no clock read inside it. It is where the unit tests go. `cloud::queue`
only carries out the actions it returns.

`cloud::queue` is one task in the daemon. It keeps in memory the facts the plan
takes as inputs and nothing else decides: what the server said about a row
(finished, expired), which rows were started over once, that the server refused
this build's version, the game phase, the recordings whose review data is due,
and the time before which the server asked for no review data, and the
backoff of each skin call and owed review send that did not settle. A restart
forgets the started-over flag, the due reviews, those waits and those
backoffs; an owed review is stored and is not forgotten. Pause all is kept
in `settings_kv` (`cloud.paused`): the queue loads it when it starts and writes
it on each change, so a restart keeps it. A `403 ACCOUNT_READ_ONLY` on a create, or a `cloud.api_base` that is no
longer where the token was issued, leaves the row untouched with no attempt
recorded, and the plan has no input for either. So the queue holds it and feeds
the plan an unlinked account, which makes every row wait until the user resumes
all, retries, queues a recording or links or unlinks the account again.

The phase comes from the supervisor's events. A phase sets it; a stopped watch
(`phase: null`, published at every finalize, also when Live Client Data drops in
the middle of a game) leaves the last one in place; only the state machine going
idle, which means the League client is gone, clears it. Nothing is planned until
a phase has been heard or ten seconds have passed since the daemon started, so
a daemon restarted in a game does not resume a row before it knows a game is
on. When a game starts, the run in flight has five seconds to end by itself
and is then dropped, and only after that is the row written `paused`. A later
plan that asks again does not move the five seconds. Transfer cannot be asked
to stop, so the run may start parts during those seconds that are then dropped,
and a resume re-reads and hashes every part the server holds: a game's
five-second drop costs a re-hash of what was sent. A user's cancel during a
game sends its one `DELETE`. A recording deleted in mid-upload takes its row
with it, so that server upload is left to expire. A `failed` row whose file
changed size stays failed until it is cancelled and queued again, which starts
it fresh under the same `clientVodId`.

The bytes go straight from the recorder to the object store, through signed
URLs that `kage-api` hands out. `kage-api` never relays video. The recorder does
not know or care which storage provider is behind the URLs.

## The upload state machine

One row in `cloud_uploads` for each recording that is or was queued.

```mermaid
stateDiagram-v2
    [*] --> queued: the user clicks Upload, or an automatic policy
    queued --> preparing: no game in progress, linked, settled
    preparing --> uploading: pre-flight passed, server accepted, bytes reserved
    preparing --> over_quota: 409 QUOTA_EXCEEDED or 413 VOD_TOO_LARGE
    preparing --> failed: pre-flight refused the file
    uploading --> paused: a game started, or the user paused
    paused --> uploading: game over, or the user resumed
    uploading --> completing: every part has an ETag
    completing --> done: the server accepted the file
    uploading --> done: the server says the upload already finished
    uploading --> failed: attempts exhausted, or 410 and the retry also failed
    completing --> uploading: 400, the store refused the part list
    completing --> failed: 422 NOT_A_RECORDING, or 422 UPLOAD_MISMATCH twice
    over_quota --> queued: quota changed, or the user retries
    failed --> queued: the user retries
    failed --> cancelled: the user removes it
    over_quota --> cancelled: the user removes it
    queued --> cancelled: the user cancels
    preparing --> cancelled: the user cancels
    uploading --> cancelled: the user cancels, server upload aborted
    paused --> cancelled: the user cancels
    done --> [*]
    cancelled --> [*]
```

The states are exactly these nine: `queued`, `preparing`, `uploading`,
`paused`, `completing`, `done`, `failed`, `over_quota`, `cancelled`.

The ways into `queued` are the user asking and an automatic policy, which
queues a recording itself, with reason `auto`, when it settles or is pinned (see
"What triggers an upload"). A policy only ever creates a row where none exists.

### The order of a cancel

A cancel writes `cancelled` first and then sends `DELETE /v1/uploads/{id}`.
The row keeps its `upload_id`, which the abort reads, and the row is `cancelled`
whatever the abort's answer is:

- A stop of the daemon while the `DELETE` is out leaves a `cancelled` row.
  Nothing sends the `DELETE` again. The server's upload is not aborted, so it
  expires on its own after its idle expiry (48 hours) and only then releases the
  bytes it reserved. A test stops the queue during the `DELETE` and starts a
  second one over the same database.
- The abort answered, or could not be answered (`TryAgain`, `NotLinked`): the
  row stays `cancelled` and nothing more is written. A `404` is an answer.
- `AlreadyFinished` (`403`): the cloud holds the VOD, so the `cancelled` row
  becomes `done`, with the `vod_id` it already had. Its review data is due, and
  a sync is asked for.
- While the abort is out, a second cancel answers `Ok` and sends nothing (the
  row is already `cancelled`), and an enqueue of the same recording is refused
  with "the cancel is still being sent to the server; try again in a moment". A
  new create would clear the `upload_id` under the abort and race
  `AlreadyFinished`. Retry ignores a `cancelled` row, and a sync treats a row
  whose abort is out as busy.

### The rules `plan::next` encodes

K1-22 has a test case, as data, for every row.

| Rule | Detail |
|---|---|
| **Never during a game** | From champion select until the end-of-game screen, nothing is sent. A part in flight when a game starts is allowed to finish or is dropped after 5 seconds, whichever comes first. The Supervisor already knows the phase |
| **Not on a metered connection, if so chosen** | While Windows says the connection is metered and `cloud.metered` is `pause` (the default), nothing is sent, an upload in flight pauses and review data is held. The row waits `metered`. It is after the person's own pause and before the game in the order of reasons: client too old, unlinked, paused by the user, metered, game. A sync only reads and still runs. See "The upload cap and metered connections" under Settings |
| **Settled first** | A recording with a remux, trim or summary step still `pending` (`recordings.remux_state`, `trim_state`, `summary_state`) is never prepared. It stays `queued` and the window says why. The trim replaces the file, so uploading before it settles would send the wrong bytes |
| Review data | After `done`, and again when a rewritten scoreboard or gold curve is reported, one `PUT` per recording, one at a time, in a slot of its own that does not wait for an upload. The blockers above hold it: a game, pause all, unlinked, too old, and a metered connection when the choice is `pause`. One in flight when one comes up is stopped after the grace and is due again. A `429` wait holds it until the time the server named, six hours at most |
| The skin | Once a row has a usable `vod_id` and its recording has a skin, while the upload is `uploading`, `paused`, `completing` or `done`, one `PUT /v1/vods/{id}/skin`, in a slot of its own that does not wait for an upload and never changes one. **Never for a custom game** (`recordings.queue` 0, or the client's custom flag in the diagnostics, as the automatic upload reads it): no call, and nothing remembered. The blockers above hold it, as they hold the review data. Which `vod_id` it was settled for is kept in `cloud_uploads.skin_sent_for`, so a new `vod_id` sends it again and a restart does not. See "Sending the skin" |
| One upload at a time | Parts go in parallel inside one upload; recordings go one after another, oldest first, manual ahead of automatic |
| Backoff | 30 s, 2 min, 10 min, 1 h, then 6 h, capped. A `retryAfter` from the server overrides it. Ten failures in a row, then `failed`: a part that is stored clears the count, so a long upload on a link that keeps dropping is not failed while it still moves |
| Resume, never restart | After a daemon restart or a crash, `GET /v1/uploads/{id}` lists the parts the store holds, with their ETags and sizes. Only the missing or wrong ones are sent. Local `cloud_upload_parts` is a hint; the server's list is the truth |
| Already finished | A `403` on parts or cancel, a `ready` from `GET`, or a `200` repeat of `complete` all mean the upload finished, perhaps on an earlier attempt whose answer was lost. The row becomes `done` |
| Expired or failed attempt | `410 UPLOAD_EXPIRED`, or a first `422 UPLOAD_MISMATCH`, clears the part list and creates a new upload under the same `client_vod_id`. The server answers with a new `vodId` and `uploadId` |
| Unlinked | `401` on any call marks the account unlinked, pauses the queue and raises one notification. Nothing is retried until the user links again |
| Client too old | `426 CLIENT_TOO_OLD` stops the queue and tells the user to update. Nothing is retried until the recorder's version changes |
| Disk | A step that writes a copy of the file needs free space equal to the file plus the recording floor (`retention::min_free_bytes_to_record` for the current video quality), so a copy never leaves too little for the next game to record. No room means stay `queued` and say why. The audio copy (K2-08) is the trigger: the queue holds the bytes it asked for in memory and feeds them to `copy_bytes`; a change of policy clears them. The sum is a chosen bound, not a measurement |
| The file moved or was deleted | The row goes `cancelled`; the server upload is aborted if one exists |

## What triggers an upload

The Upload action on a recording calls `upload_enqueue` and always works,
whatever the policy. Linking an account does not start uploading anything.

An automatic policy, off by default (`cloud.policy`):

| Policy | Uploads |
|---|---|
| **Off** (default) | Nothing automatically |
| **Pinned only** | A recording when it is pinned |
| **Ranked only** | A finished ranked solo/duo or flex game, when it settles |
| **Everything** | Every finished recording when it settles |

Two filters apply to every automatic policy: a shortest game
(`cloud.min_duration_s`, default 5 minutes, which drops remakes; 0 turns it off)
and custom games (`cloud.include_custom`, default off). The Practice Tool is
excluded under every automatic policy, not only Everything. The shortest game is
limited to 3600 seconds: a chosen bound, not a measurement.

**What is proposed here, and not measured:** the rules below are the
recorder's own. Where the facts come from, and what a missing fact does, are
decisions of K2-07.

- **Where the facts come from.** All are read from the recording's row when the
  decision is made. *Ranked* is a `queue` of 420 or 440
  (`lcu::ranked::queue_type_for`); a recording with no queue id is not ranked.
  *Custom* is a `queue` of 0, or `is_custom` in the row's diagnostics (JSON that
  is missing or does not parse counts as not custom). The *Practice Tool* is
  `game_mode = 'PRACTICETOOL'`. `game_mode` comes only from Live Client Data, so
  a recording with none is caught by the custom flag alone (the League client
  marks the Practice Tool as a custom game): **with "custom games" on, a
  Practice Tool recording with no live data may be queued.** No other source is
  read. An unknown duration does not pass a shortest game above 0.
- **Once.** The decision is made when `recordingSettled` arrives, or when the
  recording is pinned, with what the row holds then. A queue id or duration that
  arrives later queues nothing. Under Ranked only and Everything a pin is not a
  trigger, so a recording the filters refused at settle is not queued by a later
  pin.
- **Nothing is back-filled.** Turning a policy on, or linking an account, queues
  nothing already recorded. Pinned only is the exception the pin makes: pinning
  a recording queues it, whenever it was recorded.
- **Unpinning cancels nothing.** An upload that a pin queued carries on.
- **An existing row is never queued again by a policy.** A row in any state
  (cancelled, failed, refused by the recorder's own check, over quota, done)
  stops the policy for that recording; the person's Upload or Retry is the way
  back. A `done` row that a sync removed because the cloud copy is gone leaves
  no row, so under Pinned only, unpinning and pinning that recording uploads it
  again: the pin is the act. Under Ranked only and Everything nothing happens,
  because a settle comes once.
- **Not while unlinked.** An unlinked PC queues nothing.
- **No event, no automatic upload.** `recordingSettled` is not published for a
  recording that finalize or recovery wrote with nothing pending, nor after a
  crash between the last state write and the event, so such a recording is never
  queued by Ranked only or Everything. A start-up scan would fix that, and would
  also back-fill old recordings, which is ruled out.
- **Quiet when the answer is no.** The queue logs a refusal at debug level
  only, a row it queues at info, and a policy or a row it cannot read as a
  warning.

## Tables

One appended migration adds two tables. A second, appended by the pre-flight, adds two nullable columns to `cloud_uploads` (`refused_bytes`, `refused_mtime`). A third adds one more, `visibility`, and a fourth adds `skin_sent_for`. A fifth adds `recordings.client_vod_id` and two columns that record the account of a row (`account_api_base`, `account_user_id`). A sixth adds `recordings.start_checked` ([data-model.md](data-model.md#the-start-repair)) and `review_owed_for`; nothing else existing changes shape.

```mermaid
erDiagram
    recordings ||--o| cloud_uploads : "uploaded as"
    cloud_uploads ||--o{ cloud_upload_parts : "has"

    recordings {
        INTEGER id PK
        TEXT path UK
        INTEGER size_bytes
        INTEGER pinned
        TEXT client_vod_id UK "nullable, minted at the first queue and kept"
        INTEGER start_checked "0 only for a row the start repair has yet to check"
    }
    cloud_uploads {
        INTEGER recording_id PK "FK, ON DELETE CASCADE"
        TEXT client_vod_id UK "always the recording's client_vod_id"
        TEXT vod_id "nullable until the server answers"
        TEXT upload_id "nullable"
        TEXT state "one of the nine states"
        TEXT source_path "the file being sent"
        INTEGER source_bytes
        INTEGER part_size "nullable, the server's choice"
        INTEGER bytes_sent
        INTEGER attempts
        INTEGER next_attempt_at "nullable, unix millis"
        TEXT last_error "nullable"
        TEXT reason "auto or manual"
        INTEGER queued_at "unix millis"
        INTEGER done_at "nullable, unix millis"
        INTEGER refused_bytes "nullable, the file's size when the pre-flight refused it"
        INTEGER refused_mtime "nullable, its modified time, unix millis"
        TEXT visibility "nullable, who can open the VOD as the last sync read it"
        TEXT skin_sent_for "nullable, the vod_id the skin call was settled for"
        TEXT account_api_base "nullable, the address of the link the row was uploaded under"
        TEXT account_user_id "nullable, the user.id of /v1/me read under that link"
        TEXT review_owed_for "nullable, the vod_id a review re-send is owed for"
    }
    cloud_upload_parts {
        INTEGER recording_id PK "FK, ON DELETE CASCADE"
        INTEGER part_number PK
        TEXT etag
        TEXT md5
    }
```

- **`state` is a `CHECK`** over the nine states, as every enum in the schema is.
- **`skin_sent_for` is the `vod_id` the skin call was settled for**, by a `204`,
  a `404` or a `400` ("Sending the skin"). The skin is due while it differs
  from `vod_id`. It is set to NULL wherever `vod_id` is written or cleared: a
  new upload is created, a start over, and a cancelled row queued again. So a
  new attempt always sends again, even if the server ever returned the same id.
  NULL has sent nothing, which is also what every row from before the column
  holds.
- **`review_owed_for` is the `vod_id` a re-send of the review data is owed
  for**, written by the start repair for a `done` row, in the repair's own
  transaction. It counts only while it equals `vod_id`, so nothing else has to
  clear it: a new VOD owes nothing, and a row that returns to the same VOD
  still does. "Sending the review data" says what clears it.
- **`recordings.client_vod_id` is the recording's one `clientVodId`.** It is
  minted (a UUID) the first time the recording is queued, in the same
  transaction that writes the row, and it is kept when the row is removed. Every
  later queue of the recording sends it, so a row lost or removed never makes a
  second VOD. It is unique where it is not NULL, and `cloud_uploads.client_vod_id`
  keeps its own `UNIQUE` and always equals it. The migration copies every
  existing row's id to its recording; a recording with no row has none until it
  is queued. A recording a sync adopts by time takes the VOD's `clientVodId`.
- **A row records the account it was uploaded to**: `account_api_base`, the
  stored link's address, and `account_user_id`, the `user.id` of a `GET /v1/me`
  answer read under that same link. Both are set together, or both are NULL.
  Never the device id or the token: linking the same account again gives a new
  device and token. The user id is the server's text, and is stored only when it
  is 1 to 128 ASCII letters, digits, `_` or `-` and is not the token. The queue
  writes it when a run ends and it holds that answer under the link the run began
  under; otherwise a sync claims the row ("Keeping the two libraries in step").
  A new upload, a start over, and a cancelled or `done` row queued again clear
  it. A row from before this change has none until a sync claims it.
- **The linked account's user is held in memory only**, with the link it was
  read under, and is used only while the stored link is that one. After a
  daemon start it is not known until the first `GET /v1/me` of a sync or a
  status: until then a row at the linked address is shown as before and its
  review data, skin and cloud delete wait.
- **`ON DELETE CASCADE` from `recordings` is deliberate.** When retention or the
  user removes a local recording, its upload rows go with it. The cloud copy
  does not: deleting a local file never deletes a cloud copy.
- **The device token is not in SQLite.** It lives in Windows Credential Manager
  and nowhere else. On other systems an in-memory store stands in, for tests.
  The database holds only the device id and the display name, in `settings_kv`,
  so the window can show "Linked as …".
- `source_path` is the recording itself. When the audio choice needs a copy, it
  is that copy, written beside the recording as `<stem>.upload.tmp`, deleted
  once the upload is done or cancelled ([Which audio is
  uploaded](#which-audio-is-uploaded)).
- Under the size limit, retention sheds recordings whose upload is `done`
  first, oldest first, then the others, oldest first. The age limit ignores
  upload state. A local delete never deletes the cloud copy.

## Creating an upload

```mermaid
sequenceDiagram
    autonumber
    participant Dm as Daemon
    participant A as kage-api
    participant S as Object store

    Note over Dm: Queued, settled, linked, no game in progress
    Dm->>Dm: Pre-flight: the recorder's own reader over the file
    Dm->>A: POST /v1/uploads (clientVodId, sizeBytes, durationS, recordedAt, game, video, audio)
    alt over quota or too large
        A-->>Dm: 409 QUOTA_EXCEEDED or 413 VOD_TOO_LARGE
        Note over Dm: The row parks as over_quota and the window says so
    else room
        A-->>Dm: 201 (vodId, uploadId, status, partSize, partCount, maxConcurrentParts, expiresAt)
    end

    loop batches of up to 100 part numbers
        Dm->>A: POST /v1/uploads/{id}/parts (partNumbers)
        A-->>Dm: 200 (urls, expiresAt)
        par up to maxConcurrentParts at once
            Dm->>S: PUT part n with Content-MD5
            S-->>Dm: 200 with ETag
        end
        Dm->>Dm: Check each ETag, store n and ETag in cloud_upload_parts
    end

    Dm->>A: POST /v1/uploads/{id}/complete (every part number and ETag)
    alt the size is right
        A-->>Dm: 200 (vodId, status ready, verification, sizeBytes, readyAt)
    else the store refused the part list
        A-->>Dm: 400 VALIDATION, the upload is still usable
    else wrong size
        A-->>Dm: 422 UPLOAD_MISMATCH, the attempt has failed
    end
    Dm->>A: PUT /v1/vods/{id}/review
```

### The request

`POST /v1/uploads`:

```json
{
  "clientVodId": "5f0c6a1e-9d6b-4c1e-8f43-2a0b7f6d7c11",
  "sizeBytes": 1843200000,
  "durationS": 1806.4,
  "recordedAt": 1764870000000,
  "clientSha256": "…",
  "game": {
    "platformId": "OC1", "gameId": 712345678, "queueId": 420,
    "gameMode": "CLASSIC", "isCustom": false,
    "champion": "Lee Sin", "role": "JUNGLE", "win": true,
    "kills": 7, "deaths": 3, "assists": 11, "patch": "16.23"
  },
  "video": { "codec": "h264", "width": 1920, "height": 1080, "fps": 60, "bitrateKbps": 8000 },
  "audio": [ { "index": 0, "name": "Everything", "codec": "aac", "bitrateKbps": 160 } ]
}
```

**Required:** `clientVodId`, `sizeBytes`, `durationS`, `recordedAt`, `video`
with all five of its fields, and `audio` with all four fields of each track.
**Optional:** `clientSha256`, and `game` with every field in it.

Where the recorder takes each field from:

| Field | From |
|---|---|
| `clientVodId` | `cloud_uploads.client_vod_id` |
| `sizeBytes` | The size of `source_path` when preparing starts |
| `durationS`, `recordedAt` | `recordings.duration_s`, `recordings.started_at` |
| `clientSha256` | The SHA-256 of the whole file, computed while preparing |
| `game.platformId` | The recording's platform (R2-04). Absent when the recording has none |
| `game.gameId`, `queueId`, `champion`, `role`, `win`, `patch` | `recordings.game_id`, `queue`, `champion`, `role`, `win`, `patch` |
| `game.kills`, `deaths`, `assists` | `recordings.kda_k`, `kda_d`, `kda_a` |
| `game.gameMode` | `recordings.game_mode`. Left out when the recording has none |
| `game.isCustom` | Not stored on `recordings` today; unknown which task adds it, if any. A left-out `isCustom` is stored by the server as `false`, not as unknown |
| `video`, `audio` | The recorder's own reader over the file that is uploaded, the copy when there is one (`mp4/media.rs`, read as [The shape check](#the-shape-check-run-first-by-the-recorder) says), and `recordings.audio_tracks_json` for track names |

A field of `game` the recorder does not know is left out, never sent as a
guess. Because the server reads a missing `isCustom` as `false`, a recording
known to be a custom game must say so.

### The answer

`201`, or `200` for a repeat:

```json
{
  "vodId": "01JE4W3M7Y8QK2V9T1B6N0R5XH",
  "uploadId": "01JE4W3M8A…",
  "status": "uploading",
  "partSize": 16777216,
  "partCount": 110,
  "maxConcurrentParts": 4,
  "expiresAt": 1765042800000
}
```

`status` is `uploading`, or `ready` on a repeat of an upload that has already
finished. A `ready` answer carries the `vodId` of the copy the server holds, and
the recorder stores it on the row (when it is shaped like one), so the row can be
sent its review data and skin and be cloud-deleted. kage-api answers `200` with
that VOD for a `clientVodId` that belongs to one of the user's `uploading` or
`ready` VODs, and `400 VALIDATION` ("clientVodId: already used for a file of a
different size.") when `sizeBytes` differs: the row is `failed` with the server's
text, and no new id is made, because the recording keeps its own. `expiresAt` is when the upload expires if nothing more happens.

### The rules the server holds an upload to

- **A repeat is safe.** `POST /v1/uploads` is idempotent on `clientVodId`: a
  repeat while the VOD is `uploading` or `ready` answers `200` with the same
  body. Only `sizeBytes` is compared; a different size is `400 VALIDATION`.
  After an attempt that failed, expired or was cancelled, the same
  `clientVodId` creates a new VOD and answers `201` with a new `vodId` and
  `uploadId`. An `uploading` VOD already past its expiry is expired first, so
  a repeat of it also answers `201`.
- **The server chooses the part size.** The recorder never does. Every part but
  the last has exactly `partSize` bytes. A file that would need more than
  10,000 parts is `413 VOD_TOO_LARGE`. A part is held in memory while it is
  sent, so the recorder refuses a part size above 1 GiB and the upload is
  `failed`.
- **Parts in flight:** at most `maxConcurrentParts`, which is 4. The create
  answer carries it and the recorder uses it, from 1 to 4. `GET` does not return
  it, so a resume uses 4.
- **A signed part URL lasts one hour.** The parts answer's `expiresAt` says
  when. A part that needs a new URL asks for one: the recorder treats a URL as
  stale five minutes before `expiresAt` (a chosen value, not a measurement),
  and asks for up to 100 part numbers at a time, lazily.
- **Integrity:** each part is sent with `Content-MD5`. The ETag that comes back
  is that part's MD5 as quoted lower-case hexadecimal, double quotes included.
  It is checked against the MD5, stored as received, and sent back as received
  at `complete`. A mismatch is a failed part, retried with backoff.
- **Idle expiry:** an upload with no activity for 48 hours is aborted by the
  server. Asking for part URLs counts as activity, and so does a `complete` the
  store refuses. A `GET` does not. A `complete` that succeeds ends the upload.
- **Types are strict.** `"1"`, `1.0` and `true` are not integers: each is
  `400 VALIDATION`. Unknown fields are ignored, so a newer recorder is not
  refused.
- **Body size:** a request body is at most 1 MiB, except the review data at
  2 MiB. Over the cap is `400 VALIDATION`.
- **No trailing slash** on a path. `/v1/vods/` is answered with a redirect
  outside the error envelope, not with the route.

| Field | Limit |
|---|---|
| `clientVodId` | 1 to 64 characters from `A-Z`, `a-z`, `0-9`, `_` and `-` |
| `sizeBytes` | An integer from 1 to 2^53 − 1 |
| `durationS`, `video.fps` | A finite number above 0 |
| `recordedAt`, `game.gameId`, `game.queueId`, `game.kills`, `game.deaths`, `game.assists`, `audio[].index` | An integer from 0 to 2^53 − 1 |
| `video.bitrateKbps`, `audio[].bitrateKbps` | An integer from 1 to 2^53 − 1 |
| `video.width`, `video.height` | An integer from 1 to 16384 |
| `clientSha256` | 64 lower-case hexadecimal digits |
| `game.platformId`, `game.gameMode`, `game.champion`, `game.role`, `game.patch` | At most 64 characters |
| `video.codec`, `audio[].codec` | At most 32 characters |
| `audio[].name` | At most 100 characters |
| `audio` | 1 to 8 tracks |

## Routes

The device routes, the only ones a recorder calls. The base address is the
`cloud.api_base` setting. Bodies are JSON with `camelCase` keys; times are Unix
milliseconds; identifiers are 26-character ULIDs. Every answer carries
`X-Request-Id`, equal to the `requestId` of an error.

| Method and path | Does | Answers | Phase |
|---|---|---|---|
| `POST /v1/device/code` | Ask for a code to link this PC with ([below](#linking-with-a-code)) | `200` | K4 |
| `POST /v1/device/token` | Poll for the token of an approved code | `200` | K4 |
| `GET /v1/me` | Who this device belongs to, its plan, usage and the server's limits | `200` | K1 |
| `DELETE /v1/device` | Unlink: revoke this device's own token | `204` | K1 |
| `POST /v1/uploads` | Create a VOD and its multipart upload, and reserve its bytes | `201`, or `200` for a repeat | K1 |
| `GET /v1/uploads/{id}` | The upload's state and the parts the store already holds | `200` | K1 |
| `POST /v1/uploads/{id}/parts` | Signed part URLs for up to 100 part numbers | `200` | K1 |
| `POST /v1/uploads/{id}/complete` | Finish: the server checks the size | `200` | K1 |
| `DELETE /v1/uploads/{id}` | Abort, and release the reservation | `204` | K1 |
| `PUT /v1/vods/{id}/review` | The review data, one document up to 2 MiB | `204` | K1 |
| `PUT /v1/vods/{id}/skin` | The champion skin for the VOD's cover, `{"skinId": 0 to 999}` | `204` | R5-01 |
| `GET /v1/vods` | This user's VODs, paged | `200` | K1 |
| `DELETE /v1/vods/{id}` | Delete the cloud copy | `204` | K1 |
| `POST /v1/vods/{id}/poster` | A signed PUT URL for a poster frame | | *later* |
| `PATCH /v1/vods/{id}` | Change `pinned` or visibility from the recorder | | *later* |

kage-api v0.4.0 retired share links: creating one answers `400`, and an old
`/v/<token>` link only redirects. The recorder never makes, calls or shows a
share link. A VOD has one address, `https://kagerec.gg/vod/<vodId>`, and its
visibility decides who it opens for ("What the window shows").

`{id}` under `/v1/uploads/` is the `uploadId`; under `/v1/vods/` it is the
`vodId`.

### Every call

- **`Authorization: Bearer kgd_…`**, exactly one header with one token, on every
  route but the two under `/v1/device/`, which take none. Anything
  else, or a token that is unknown or revoked, is `401`. A valid token that is
  not a device token is `403 FORBIDDEN`.
- **`X-Kage-Client: <app version>`**, exactly one, 1 to 64 characters. The
  server reads it as a PEP 440 version and may refuse a recorder below a floor
  with `426 CLIENT_TOO_OLD`. Once a floor is set, a missing, repeated or
  unreadable header counts as too old. No floor is set today. The recorder's
  version string must parse as PEP 440 (`0.3.0` and `0.3.0-alpha.1` both do),
  and a test pins that it does. The token is checked first, so a bad token is `401`, not `426`.
- **Rate limits.** Requests are counted per device token. A refused request is
  `429 RATE_LIMITED` with `retryAfter` and a `Retry-After` header. Counted
  answers carry `X-RateLimit-Limit`, `X-RateLimit-Remaining` and
  `X-RateLimit-Reset`; a `401`, `403` or `426` is not counted. The recorder does
  not need to know the limit: it waits `retryAfter`.
- **`Cache-Control: no-store`** is on `/v1/me`, the parts answer and
  `GET /v1/vods`.

### Linking with a code

The server mints the device token for a code that a person approves on the site.
Neither route takes `Authorization`; `X-Kage-Client` is sent as on every call.

**`POST /v1/device/code`**, body `{"deviceName": …, "appVersion": …}`:
`deviceName` is 1 to 64 characters with no control characters, `appVersion` at
most 32 and may be left out. It answers `deviceCode`, `userCode`,
`verificationUri` (the site's address followed by `/link?code=<userCode>`; the
site's address may carry a path), `interval` in seconds (5 today) and
`expiresIn` in seconds (600 today). `503 UPSTREAM_UNAVAILABLE`, with
`retryAfter`, means linking is not set up on that server. 10 a minute for each
address.

**`POST /v1/device/token`**, body `{"deviceCode": …}`. It answers
`428 AUTHORIZATION_PENDING` until the code is approved, then **once**
`{"deviceToken", "deviceId", "user": {"id", "displayName", "homeRegion"}}`.
`404` is a code that is unknown, expired or already used. `403 FORBIDDEN` is an
account at its device limit, and uses the code up. 30 a minute for each
address. The site has no way to refuse a code: an unapproved one only expires,
and an approved one that is not collected in time expires as well.

Both routes can answer `400`, `426 CLIENT_TOO_OLD` and `429` (with `retryAfter`
and a `Retry-After` header), as elsewhere.

**What the recorder does** (`cloud::account::code`):

- One attempt runs at a time, in the daemon's memory, so closing the window does
  not stop it and a daemon that stops forgets it. A second start answers the
  running one. Start is refused while linked and when `cloud.api_base` is
  unusable; every request of the attempt, a revoke included, goes to the address
  it started with, and the attempt fails if the setting changes. No redirect is
  followed.
- The name sent is `COMPUTERNAME`, else `HOSTNAME`, without control characters,
  trimmed and cut to 64 characters; `Windows PC` when there is none.
  `COMPUTERNAME` is the short name: at most 15 characters, usually upper case.
- The answer is checked before use: `deviceCode` at most 128 printable ASCII
  characters, `userCode` 4 to 16 ASCII letters, digits and hyphens, `interval`
  clamped to 1 to 60 seconds, `expiresIn` to at most an hour. A missing field or
  a zero fails the start.
- The code's life is counted from when it was asked for, on the monotonic and
  the wall clock, and ends when either says so.
- Polling carries on during a game and on a metered connection: they are small
  requests the person asked for, for ten minutes at most.

| Poll answer | Result |
|---|---|
| `428` | Wait `interval` |
| `200` with a token shaped `kgd_…` | Check it with `GET /v1/me` and store it |
| `200` that cannot be read, or another shape of token | Failed; this PC may be listed on the account |
| `404` before the code's deadline | Expired early: the code was used up, so this PC may be listed on the account |
| `404` at or after it | Expired |
| `403 FORBIDDEN` | The account has too many devices |
| `429` | Wait the longer of `retryAfter` and `interval` |
| `426` | This recorder is too old |
| `5xx`, or no answer | Keep waiting (longer for a `retryAfter`), and say the server cannot be reached |
| Anything else, a `403` with another code included | Failed |

A wait that would run past the deadline ends the attempt as expired. When asking
for the code, `503 UPSTREAM_UNAVAILABLE`, `404` and `405` mean the server does
not offer linking by code; `426`, `429` and no answer each have their own words.

**A lost answer.** If the server mints the token and the answer is lost, the
code is used up and nothing can fetch the token again. The next poll gets
`404`, and **the device stays on the account, counting towards its limit, until
it is unlinked there**. The same is true of a daemon that stops between the
token and the save, and of a revoke that never gets through.

**Storing.** The token is stored by the checks a pasted one passes
(`GET /v1/me`, then the store), and `user` and `deviceId` of the poll answer are
not used. If `/v1/me` cannot be asked (no answer, `5xx`, `429`) it is asked
again until the code's deadline; a `401`, a `403` or an unreadable answer ends
at once. A token that will not be stored is revoked with `DELETE /v1/device`,
tried up to three times. If none gets through, the window says that this PC may
be listed on the account.

**Cancel** stops the polling at once. A poll already sent is left to finish, and
a token it brings is revoked, not stored. If that revoke fails after a newer
attempt has started, only the log says so.

**The address opened.** For an API at `https://api.<host>`, the `https` address
must be on exactly `<host>`; for any other API address, on the API's own host.
Credentials in it are refused, as is one over 512 characters. A devtools build
whose API is a loopback address also accepts any loopback host and port, over
`http` too. An address that fails is neither opened nor shown; the code still
is. The window process opens it, through `open_link_page`, which takes no
argument, and the main window holds no `opener` permission.

**Secrets.** The device code and the token are never logged, stored in SQLite or
sent to the window, and every error of the poll is scrubbed of the device code.
The user code reaches the window and the dev portal and is neither logged nor
stored.

### `GET /v1/me`

```json
{
  "user":   { "id": "…", "displayName": "…", "homeRegion": "…" },
  "device": { "id": "…", "name": "…" },
  "plan":   { "id": "…", "status": "…", "quotaBytes": 0, "maxVodBytes": 0,
              "retentionDays": null, "maxDevices": 0 },
  "usage":  { "usedBytes": 0, "reservedBytes": 0, "vodCount": 0 },
  "limits": { "partSize": 16777216, "maxParts": 10000, "maxConcurrentParts": 4,
              "partUrlTtlS": 3600, "uploadIdleExpiryH": 48, "maxReviewBytes": 2097152 }
}
```

- The quota is `plan.quotaBytes`; used and reserved bytes are in `usage`.
- A plan with no storage limit sends a very large `plan.quotaBytes` (about 2^53) rather than a marker, and the recorder reads any `quotaBytes` of 2^50 (1 PiB) or more as no limit.
- `plan.maxVodBytes` is the limit behind `413 VOD_TOO_LARGE`, whose body carries
  no figures. `plan.retentionDays` may be `null`.
- `limits` are the server's current values. `partSize` and `uploadIdleExpiryH`
  are server settings and can change; the recorder uses what an upload's own
  answer says, and `limits` only to show the user.
- `device` is always an object for a device token. `user.displayName` is what
  the window shows as "Linked as …".

### `DELETE /v1/device`

`204`, no body. The token stops working at once; a repeat with it is `401`.

### `GET /v1/uploads/{id}`

```json
{ "uploadId": "…", "vodId": "…", "status": "uploading", "partSize": 16777216,
  "partCount": 110, "expiresAt": 1765042800000,
  "parts": [ { "partNumber": 1, "etag": "\"<32 hex>\"", "sizeBytes": 16777216 } ] }
```

- `parts` lists every part the store holds, with its ETag and size. On resume
  it replaces `cloud_upload_parts`: a part with the full size and the expected
  ETag is kept, any other is sent again.
- When `status` is `ready`, the upload has finished and `parts` is empty.
- `410 UPLOAD_EXPIRED` for an attempt that has failed: idle expiry, or a
  `422 UPLOAD_MISMATCH` earlier. A `GET` of an upload past its expiry expires it
  and answers `410`.
- `404` for an unknown id, another user's, or a cancelled upload.
- A `GET` does not extend the expiry.

### `POST /v1/uploads/{id}/parts`

Request `{"partNumbers": [1, 2, 3]}`: 1 to 100 integers, each from 1 to
`partCount`, with no repeats. Answer:

```json
{ "urls": [ { "partNumber": 1, "url": "…" } ], "expiresAt": 1765042800000 }
```

- `expiresAt` is when the URLs stop working, one hour from the call.
- Each call extends the upload's idle expiry by 48 hours.
- `403 FORBIDDEN` when the upload has already finished. This is not a failure:
  `GET` the upload, and on `ready` the row becomes `done`.
- `410` when the attempt has failed or expired; `404` when it was cancelled.

### `POST /v1/uploads/{id}/complete`

Request: every part, numbers 1 to `partCount` in ascending order, each with the
ETag exactly as the store returned it:

```json
{ "parts": [ { "partNumber": 1, "etag": "\"<32 hex>\"" } ] }
```

Answer:

```json
{ "vodId": "…", "status": "ready", "verification": "pending",
  "sizeBytes": 1843200000, "readyAt": 1765042800000 }
```

- **Repeatable.** On an upload already `ready` it answers `200` with the same
  body, so a lost answer is asked for again.
- **`400 VALIDATION` with a message starting "parts:"** means the store refused
  the part list: a wrong ETag or a missing part. The upload is still usable.
  `GET` it, send what is missing, and complete again.
- **`422 UPLOAD_MISMATCH`** means the object is not the declared size. The
  server deletes it, marks the attempt failed and releases its bytes. Starting
  again is a new `POST /v1/uploads` under the same `clientVodId`, which answers
  `201` with a new `vodId` and `uploadId`.
- `410` and `404` as for parts; `503 STORE_UNAVAILABLE` if the store fails.

### `DELETE /v1/uploads/{id}`

- `204`, including for an upload already cancelled or failed.
- `403 FORBIDDEN` when the upload has finished: the VOD is `ready`, and deleting
  it is `DELETE /v1/vods/{id}`.
- `503` if the store cannot be reached. Nothing has changed; retry.

### `DELETE /v1/vods/{id}`

- `204`, including for a VOD already being deleted or deleted. `404` for an
  unknown id or another user's.
- `403 FORBIDDEN` while the VOD is still uploading: cancel the upload instead.
- The VOD becomes `deleting`, and is listed as such until the server has
  removed its files.
- The recorder calls it from `cloud_delete_vod` only, through
  `Account::delete_vod`, which refuses an id that is not shaped like one before
  it builds the path.

### Versioning

`/v1` only grows: new routes and new optional fields do not change the version,
and a field is never removed or retyped inside `/v1`. The recorder therefore
ignores fields it does not know, and never fails on one. A breaking change
ships as a new version, and the server can refuse a recorder older than a
configured floor with `426 CLIENT_TOO_OLD`.

## Errors the recorder handles

Every error has one envelope:

```json
{ "error": { "code": "QUOTA_EXCEEDED", "message": "…", "requestId": "…",
             "quotaBytes": 0, "usedBytes": 0, "reservedBytes": 0, "neededBytes": 0 } }
```

Extra figures, where a code has them, sit inside `error` beside `code`.
`retryAfter`, in seconds, is present only on `429` and `503`. The `requestId`
goes into the log line, so a report can be matched to the server's log.

The codes and statuses are the server's. The state each one leads to is
proposed here, from the server's advice to clients.

| Code | Status | Where | What the recorder does |
|---|---|---|---|
| `UNAUTHORIZED` | 401 | Any call | Mark the account unlinked, once; pause the queue; one notification |
| `AUTHORIZATION_PENDING` | 428 | Polling for a token | Not approved yet: wait `interval` |
| `FORBIDDEN` | 403 | Polling for a token | The account has too many devices ([Linking with a code](#linking-with-a-code)) |
| `UPSTREAM_UNAVAILABLE` | 503 | Asking for a code | Linking is not offered by this server |
| `FORBIDDEN` | 403 | Linking | A token that is not a device token: refused, nothing stored. Any other call treats a `403` as a failure to retry, except as the rows below say |
| `FORBIDDEN` | 403 | Parts, cancel | The upload has already finished. `GET` it; on `ready` the row becomes `done` |
| `FORBIDDEN` | 403 | Deleting a VOD | It is still uploading: cancel the upload instead |
| `ACCOUNT_READ_ONLY` | 403 | Create | Park the upload and tell the user: watching works, uploading does not |
| `NOT_FOUND` | 404 | Any call | `failed`, no retry. During resume, the upload is gone: treat as `410` |
| `VALIDATION` | 400 | Complete, message starting "parts:" | The store refused the part list. `GET` the upload, send what is missing, complete again |
| `VALIDATION` | 400 | Anything else | `failed`, no retry. A recorder bug: log the message |
| `QUOTA_EXCEEDED` | 409 | Create | `over_quota`, and one "Cloud storage is full" notification until an upload finishes. The figures in the error are not kept, because no column holds them; `GET /v1/me` has them |
| `VOD_TOO_LARGE` | 413 | Create | `over_quota`. The body carries no figures: the reason is the plan's `maxVodBytes` from `/v1/me`, or more than 10,000 parts |
| `UPLOAD_EXPIRED` | 410 | Get, parts, complete | Clear the part list; a new `POST /v1/uploads` under the same `clientVodId`. If that also fails, `failed` |
| `UPLOAD_MISMATCH` | 422 | Complete | Start again once, as for `410`; `failed` if it repeats |
| `NOT_A_RECORDING` | 422 | Complete | `failed` with the check the message names. Not retried until the file changes |
| `CLIENT_TOO_OLD` | 426 | Any call | Stop the queue; tell the user to update |
| `RATE_LIMITED` | 429 | Any call | Wait `retryAfter` |
| `STORE_UNAVAILABLE` | 503 | Create, complete, cancel | Wait `retryAfter`, then go on with the backoff |
| `INTERNAL` | 500 | Any call | An attempt is recorded and the plan function's first backoff (30 seconds) is the retry; after that the schedule goes on. Log the `requestId` |
| No answer, or a network error | | | Back off. The queue waits; recording is never affected |

A failed part `PUT` to the object store is not an error from `kage-api`: it is
retried with the plan function's backoff, and a part whose ETag does not match
its MD5 counts as failed.

## Sending the review data

After `complete` answers `200`, one call: `PUT /v1/vods/{id}/review`, with what
the recorder already has in its library for that recording. The document is
camelCase JSON, except `scoreboard`, which is the recorder's own.

| Sent | Type | From | Used for |
|---|---|---|---|
| `schemaVersion` | Integer, 1 | A constant | So a reader knows what shape it holds |
| `recordingOffsetMs` | Integer, may be negative, or `null` | Worked out when the document is built, from the `(game_time_s, video_time_s)` of the samples it carries, gold-only rows left out: the measured start ([recording-pipeline.md](recording-pipeline.md#timestamp-alignment)), negated. Markers do not decide it. `null` when the start was not measured | Turning any game-clock time into a video time |
| `markers` | Array of objects | `markers`: `kind`, `gameTimeS`, `videoTimeS`, and `payload`, the parsed `payload_json` object (`null` if it does not parse) | The clickable timeline under the player |
| `samples` | Array of objects | `samples`: `gameTimeS`, `videoTimeS`, `ourTeam`, `goldDiff`, `killDiff`, `csDiff`, `ourGold` and `ourLevel`. All but the two times may be `null`. `goldDiff` is the column `gold_diff`, which an early migration renamed from `gold_diff_est` | The advantage graph |
| `scoreboard` | Object or `null` | `recordings.scoreboard_json`, parsed, in the recorder's own snake_case keys | The stats panel |

- The document is sent whatever the offset: an offset the recorder cannot work
  out is `null`, not a reason to hold the call back. `games.recording_offset_ms`
  is not read. It is filled only when a review is first opened, and one filled
  before a trim is stale, because the trim rebases `video_time_s`.
- The answer is `204`, no body.
- `Content-Type` is `application/json`. The whole body is at most 2 MiB
  (2,097,152 bytes) as sent; over it is `400 VALIDATION`, so the recorder does
  not send it, and logs the recording and the size.
- No number in the document may be `NaN` or infinite: that is `400`. A `NaN` or
  an infinite number, the times included, is sent as `null`, as is a value the
  recorder has no number for.
- It is accepted while the VOD is `uploading` or `ready`; in any other state it
  is `404`.
- The server does not look inside `markers` and `samples`. Their shape is
  pinned by the recorder's own tests and by `schemaVersion`.
- The call goes through the queue's rules, in a slot of its own: never from
  champion select to the end-of-game screen (one in flight when a game starts
  has five seconds, then is dropped and sent after the game), not while paused,
  unlinked or too old. A `401`, `426` or a changed address keeps it due. A
  `429` with a `retryAfter` of at least one second waits that long, six hours
  at most, and is sent after. A `retryAfter` of zero, or none, is a failure
  like any other, and any other failure is logged and dropped, unless the send
  is owed (below).
- A failed call does not keep the row from `done`. It is not retried unless it
  is owed. K1-26's sync sends the document for a `ready` VOD whose `review` is
  `null`.

**Never sent:** `diagnostics_json` and `audio_tracks_json` (both hold device
names), the archived match documents, and everything in the review tables
(ratings, notes, objectives, takeaways). A test pins the exact set of fields.

The call is repeatable, and the server replaces the document. **Markers are
never re-derived**: `finalize_recording` writes them and the samples, and
`apply_trim` rebases their `video_time_s` once. Both happen before a recording
settles, so before any upload. The one later write of them is the start repair
([data-model.md](data-model.md#the-start-repair)), which moves misplaced rows
once and owes the send itself. Otherwise what can change after `done` is the
scoreboard and the gold curve, and the document is sent again when one of these
writes them for a recording whose upload is `done`:

- `derive::rederive_outdated` rewrote its **scoreboard**, at daemon start and
  after a catch-up. A platform-only fill changes nothing that is sent and does
  not send it again.
- The connect sweep (`match_summary::resume_pending`) completed it, which writes
  the scoreboard and the gold curve.
- The manual backfill wrote its gold curve or filled its scoreboard.

A recording whose upload is not yet `done` sends the current data when it
completes. `MatchSummaryPatched` is not a trigger: it is published only inside
a settle pass while the summary is still pending, so the row is never `done`.

**The limit, stated plainly.** Which of those recordings are due is held in
memory. Such a re-send that is due when the daemon stops, or that fails, is
lost, and sync does not send it, because the VOD's `review` is no longer
`null`.

**An owed send is not lost.** The start repair stores it in
`cloud_uploads.review_owed_for`, and the queue reads it from the rows on every
pass. It is sent under the same rules as any other, for the linked account's
rows only:

- A delivery, a `404` or a `400` clears it. So does a document over 2 MiB,
  with a warning: it can never be sent as it is.
- A lost connection, a `5xx`, a `429` without a wait and any other answer keep
  it, and it is tried again after 30 seconds, 2 minutes, 10 minutes, 1 hour,
  then every 6 hours: the skin's schedule, held in memory, so a restart tries
  once at once.
- A `401`, a `426`, a changed address, a `429` with a wait, a game and a pause
  keep it through the holds and waits above.
- Another account's row sends nothing and stays owed. So does a row that
  records no account (every row from before migration 26): the send waits
  until a sync has claimed it.
- One send pays a recording that is due twice. A send already in flight when
  the debt is written does not clear it, and the owed one follows.
- Should the connection drop, or the daemon stop, after the server stored the
  document and before the debt is cleared, it is sent again. The server
  replaces the document.

## Sending the skin

`kage-api` renders a cover for each verified VOD from Match-v5, which has no
skin, so without this every cover shows the champion's base splash. The
recorder sends the skin its player wore, and the server draws the cover again
when it arrives: `PUT /v1/vods/{id}/skin`, the device token, body
`{"skinId": <integer 0 to 999>}`, answered `204`. The recorder never sends
`null`. The path, the body and what each status means are written once, in
`cloud/skin.rs`. **The route was built against this text before the server's
side was merged**, and `kage-api`'s `openapi.json` is the contract where it
differs.

**What is sent.** The skin **number** within the champion, as
`allPlayers[].skinID` of the Live Client Data reports it (Data Dragon's
`skins[].num`). A value of 1000 or more would be Riot's full skin id and is
reduced to its number; none has been seen. **A chroma is sent as the game
reported it** (23 for "Battlecast Nasus (Pearl)"): nothing in the recorder maps
it to its parent skin, and the server decides what art a number has.

**Which player.** `live_client::skin::our_skin`, one pure function used by the
polls and by the archive pass. It matches on the Riot ID and never on
`summonerName`, which is the champion's name for the other nine players and the
same for all ten in One for All. With a usable `activePlayer.riotId` (not empty
and not `#`) it matches on that alone, exactly, so another player who shares
our game name under another tag cannot make it ambiguous. Only without one does
a non-empty `riotIdGameName` stand in, and two entries that match give no skin.
A missing, non-integer or negative `skinID` is no skin. This is separate from
the scoreboard's and the library row's own matching, which is unchanged.

**Where it is kept.** `recordings.skin_num`, 0 to 999, NULL when it was never
read (which is not the base skin). Each poll writes the last value it read, and
a poll that cannot read it never clears it. Recordings from before the column
get it at the daemon's start and after a catch-up, from their archived `live`
document ([data-model.md](data-model.md#derived-data-is-re-derived-from-the-archive)).

**When.** Once a row has a usable `vod_id`, while it is `uploading`, `paused`,
`completing` or `done`, and its recording has a skin and is not a custom game,
one call is made, and `skin_sent_for` is set to that `vod_id`. A different
`vod_id` (an expired attempt, a requeue) sends it again; a restart does not.
**Never for a custom game**, read as the automatic upload reads one:
`recordings.queue` is 0, or the diagnostics say `is_custom`. Such a row makes no
call and keeps `skin_sent_for` NULL. A VOD uploaded before the skin was kept is
covered by the same rule: a row with a `vod_id`, a skin and nothing remembered
for that `vod_id` is sent once, by the queue's next pass after the archive pass.
Nothing else is swept.

**The queue's rules, in a slot of its own**, as the review data's: never from
champion select to the end-of-game screen, not while paused, unlinked, too old or
held by a metered connection. One in flight when a blocker comes up has the
usual grace and is then dropped and sent later. The call never holds, fails or
changes the upload: its state, attempts and `last_error` are not written.

| Answer | What the recorder does |
|---|---|
| `204` | Remembered for this `vod_id`. One log line: the recording, the VOD and the number |
| `404` | The VOD is not this account's, or is gone. Remembered for this `vod_id`, logged as a warning, not sent again for it |
| `400` | The body was refused. Remembered for this `vod_id`, logged as a warning, not sent again for it |
| `401`, `426`, a changed address | Held as every call is, and the skin stays due |
| `429` with a `retryAfter` of 1 s or more | Every skin waits that long, six hours at most |
| A network error, a `5xx`, a `429` without a wait | Tried again on the queue's backoff: 30 s, 2 min, 10 min, 1 h, then 6 h |
| `403`, any other status, an error on this PC | **The recorder's own choice, not the contract's:** tried again on the same backoff, so it stays due and is not dropped |

The backoff is held in memory, so a restart tries a failed call once at start.
That is harmless, because the same value sent twice changes nothing.

**Do not run a linked build that sends this against a `kage-api` without the
route.** It answers `404`, a `404` is remembered, and every existing VOD's skin
would be given up for its `vod_id`.

## Keeping the two libraries in step

`cloud::sync` runs at daemon start, after each completed upload, and every 30
minutes while linked. It reads `GET /v1/me` for the plan and usage, and pages
`GET /v1/vods` for the VODs. The reconciling is a pure function with a case for
each row.

`GET /v1/vods` takes `limit` (1 to 200, default 100) and `cursor`, the previous
page's `nextCursor`. It answers `{"vods": [ … ], "nextCursor": "…"}`, oldest VOD
first. A page can hold fewer than `limit` VODs with more to come: sync stops
only when `nextCursor` is `null`. Each VOD:

```json
{ "id": "…", "clientVodId": "…", "deviceId": "…", "status": "ready",
  "verification": "pending", "visibility": "private", "sizeBytes": 0, "durationS": 0.0,
  "recordedAt": 0, "createdAt": 0, "readyAt": null,
  "game": { "platformId": null, "gameId": null, "queueId": null, "gameMode": null,
            "isCustom": false, "champion": null, "role": null, "win": null,
            "kills": null, "deaths": null, "assists": null, "patch": null },
  "hasPoster": false, "pinned": false,
  "review": { "schemaVersion": 1, "updatedAt": 0 } }
```

- A recorder sees four statuses: `uploading`, `ready`, `failed` and `deleting`.
  A deleted VOD is not listed. `deleting` counts as absent.
- **One `clientVodId` can appear more than once:** a `failed` or `deleting` VOD
  and the newer one made under the same id after it. Sync matches on the
  `ready` or `uploading` one.
- `deviceId` names the device that uploaded it, or is `null`. `review` is `null`
  until review data has been sent, which tells sync whether to send it.
  `readyAt` is `null` until `ready`.

| Cloud says | Local says | Result |
|---|---|---|
| `ready`, and its `clientVodId` matches a local row | `uploading` or `completing` | Local becomes `done`. The answer to `complete` was lost |
| `ready`, `review` is `null` | `done` | Send the review data |
| Absent, `deleting` or only `failed` | `done`, for the listing's account | The local upload row is removed; the recording shows as not uploaded |
| Anything | `done`, for another account | Nothing: no removal, review data, skin, visibility change or cloud delete. `upload_list` leaves the row out |
| Absent, `deleting` or only `failed` | `done`, no account | Nothing: a row with no account is never removed |
| `ready`, and its `clientVodId` matches | `done`, no account | The row is claimed: it records the listing's account (and the listed `vodId` when it holds none), then it is treated as the listing's |
| `ready`, and its `clientVodId` is a recording's | No row, a `cancelled` one, `done` for another account, or `failed` with no server upload | The recording becomes `done` for the listing's account with the listed `vodId` ("Adoption") |
| `ready`, and its `clientVodId` is no recording's | No row, or a `cancelled` one, on the one recording that started when the VOD was recorded | The same, and the recording takes the VOD's `clientVodId` ("Adoption") |
| `ready` | No local recording, or none that matches | Nothing. The cloud copy outlives the local file, by design |
| Plan and usage, from `/v1/me` | Cached values | Replaced; `over_quota` rows are queued again if there is room now |

**The cloud never causes a local file to be deleted, and a local delete never
causes a cloud delete.** The two are joined only by the "uploaded" badge.

What is decided where the table is silent (K1-26):

- **Where it runs.** The queue task runs the two reads as a future it polls, the
  way it polls a review send, and carries out every change itself after the
  listing has ended, through the paths it already has. Nothing in `cloud::sync`
  writes the database, and a row with a run in flight is left to that run.
  `reconcile` is pure: it takes the listing, the rows and the time the listing
  began, and returns changes. The start, the timer and "after a completed
  upload" are inputs to `when`, also pure.
- **Never during a game.** Sync makes no call from champion select to the end
  of the game. One that comes due then runs once the game ends, and one in
  flight when a game starts is dropped and stays due: it only reads. It also
  waits for an account, for the queue to know the phase, and while the server
  has refused this build. Pause all does not stop it; any review data it makes
  due is still held by the plan while paused. Linking does not start a sync:
  the first timed one is thirty minutes after the link.
- **Plan and usage.** The last complete listing's `/v1/me` is kept in the
  daemon's memory, in the queue. No column and no setting hold it, and it is
  gone after a restart, an unlink or a `401`. `cloud_status` reads it (see
  "Contract additions").
- **Room.** `quotaBytes - usedBytes - reservedBytes`. `over_quota` rows are
  taken oldest queued first; each that fits is queued again and its bytes come
  off the room. A row larger than `maxVodBytes` is never queued again: a `413`
  on create is also written as `over_quota`. This re-queues a row the user
  already asked for, so it is not a new trigger. The room does not count rows
  queued here that the server has no reservation for yet, so a row queued again
  can meet `QUOTA_EXCEEDED` and go back to `over_quota`.
- **A listing is whole or it is nothing.** A page that fails, a `401`, a `429`,
  a `426`, a page that is not read exactly as described (a `vods` array, a
  `nextCursor` that is `null` or a non-empty string, and a string `id`,
  `clientVodId` and `status` on every VOD), a repeated cursor, more than 1,000
  pages, or the account or its address changing during the sync: no row is
  removed and none changes state. A `426` also stops every other call, as one
  on an upload does. A `429` waits for the later of its `retryAfter`, six hours
  at most, and the timer.
- **Visibility.** Each listed VOD's `visibility` (`private`, `unlisted`,
  `shared` or `public`) is kept in `cloud_uploads.visibility`, so a row shows
  it before the first sync of a run, and it is as old as the last sync.
  `NULL` means no sync has read it. A spelling this build does not know is
  stored and read as `unknown`, which is the recorder's own value and not the
  server's; the column's `CHECK`, `db::VodVisibility` and the contract's
  `VodVisibility` carry the same five spellings, and a test pins them. A
  missing key, `null` or a value that is not text changes nothing and never
  fails the page. It is written only for a `done` row, whose matched VOD is
  `ready` and whose ids agree, and only when it differs from the row's. A row
  the same pass marks `done` is written once it is done. A change is published
  as `uploadStateChanged`. A new or abandoned VOD (a create, a start over, a
  cancelled row queued again) clears it.
- **Reading a VOD.** A status this build does not know counts as present and
  causes nothing. A `review` key that is missing is not `null`. A VOD whose id
  is not the one the row holds is left alone, and the log names both.
- **Done rows.** A row that became `done` after the listing began is kept: the
  listing may predate it. For the same reason a review is not sent for it; the
  done path has made it due. A `done` row with no `done_at` is never removed.
  A removed row takes its parts with it; the recording and its file stay.
- **A different account.** A row records the account it was uploaded to, and
  sync works only with rows of the account it listed. `GET /v1/me` names the
  user (`user.id`); the account is that and the stored link's address. After an
  unlink and a link to another account, or to another server, a `done` row of
  the first is not removed, is sent no review data, skin or visibility change,
  and cannot be cloud-deleted (refused with no request). `upload_list` leaves
  it out, so the recording shows as not uploaded, with no `vodUrl`; queuing it
  starts it again on the linked account under the same `clientVodId`. Linking
  back to the first account makes the row the linked account's again, with its
  badge and link, and nothing is uploaded. An unfinished row starts over on the
  new account as before, now under the same `clientVodId`. A row follows the
  account that lists it: where a sync of one account finds the recording's
  `clientVodId` `ready`, the row becomes that account's ("Adoption"), and a
  sync of the other account takes it back the same way. A row of another account
  whose id the listing does not hold `ready` is left as it is.
- **A row with no account.** A row made before the account was recorded, or
  whose run ended while the user was not known, holds none. It is never removed
  and gets no review data, skin, visibility change or cloud delete until a sync
  whose listing has its VOD `ready` claims it. A row that no listing ever claims
  stays `done`, and still counts as uploaded for retention. `list` shows it as
  before, without a `vodUrl`: its `vodId` belongs to a server the row does not
  name.
- **When it happens.** Linking starts no sync, so a claim or an adoption comes
  with the sync at daemon start or up to thirty minutes after a link. A row lost
  before this change is recovered on whichever account syncs first.
- **Everything a listing writes is for the listing's account.** A sync that
  finds the linked account is not the one it read the listing for changes
  nothing, and says so in one log line. Claim, adoption and removal compare the
  listing's account, never a second read of the link. A key learned from a sync
  or a status, and a key that changes, publish `cloudAccountChanged` so the
  window lists again.

### Adoption

Sync marks a recording uploaded when the linked account already lists its copy.
It makes the recording `done` for the listing's account with the listed
`vodId`, size and visibility, clears a failure and its parts, removes an upload
copy the `failed` row names, and makes the review data due when the listed
`review` is `null`. Only a `ready` VOD whose ids are shaped like ids is adopted.

- **By id.** A `ready` VOD whose `clientVodId` is a recording's own, where the
  recording has no row, a `cancelled` one, a `done` one of another account, or a
  `failed` one with no `upload_id` (a create the server refused, such as the
  `400` for a different size). A `failed` row that holds an `upload_id` is the
  queue's own `GET` to settle, and a busy row is left to its run.
- **By recording time.** A `ready` VOD whose `clientVodId` is no recording's
  (no row and no recording holds it) goes to the one finished recording with no
  row, or a `cancelled` one, whose `started_at` equals the VOD's `recordedAt`,
  and whose platform and game id agree with the VOD's `game.platformId` and
  `game.gameId` where both sides know them. The recording's own id, if it has
  one, is not listed in any status. The VOD's `clientVodId` becomes the
  recording's. A recording with a `done` or `failed` row is never matched by
  time. Size is not compared: an upload copy is not the recording's size.
- **Ambiguity.** Two or more recordings for one VOD, or two or more VODs for
  one recording, adopt nothing. The sync logs one line with the count and the
  `recordedAt` values, never a listed id that fails its shape check.
- The log's summary line names each row claimed and each adopted, with `by id`
  or `by time`.

## What the server checks, and what the recorder does about it

The server does not trust the recorder, and does not need to. Two checks run on
the server; in the recorder they are states to show, not work to do.

| Server check | When | What the recorder sees | What it does |
|---|---|---|---|
| File shape | At `complete` | `422 NOT_A_RECORDING` naming the failing check | `failed` with that reason. Not retried for the same file. A file the recorder made failing here is a recorder bug |
| Match verification | Minutes to hours after upload | `verification` on each VOD in `GET /v1/vods` | *Later*: shown on the library row. Nothing else |

Neither is built in `kage-api` yet. Today `complete` checks only the size and
never answers `NOT_A_RECORDING`, and `verification` stays `pending`. The
recorder handles both from the start, so nothing changes in it when they arrive.

The recorder sends nothing extra for verification. The platform and game id it
already sends name the match.

### The shape check, run first by the recorder

Before an upload starts, the recorder's own reader (`mp4/media.rs`, which goes
into `moov` and each `trak`, and never reads `mdat`) runs over the file and
`cloud::preflight` refuses locally what the server would refuse, with the same
reason, so a failed faststart remux is caught before 2 GB is sent and not
after. A file that fails is marked `failed` without a byte being sent. The
checks run in this order and the first that fails is named.

| Check | Name | Passes when |
|---|---|---|
| Container | `container` | `ftyp` is the first box, and a brand in it is `isom`, `iso2` to `iso6`, `mp41`, `mp42`, `avc1` or `M4V ` |
| Index position | `indexPosition` | `moov` is whole and comes before the first `mdat`, and the file is not fragmented (no `mvex` in `moov`, no `moof`) |
| Video | `video` | Exactly one `vide` track, and its sample entry is `avc1` (H.264) |
| Audio | `audio` | One to eight `soun` tracks, all `mp4a` (AAC) |
| Duration | `duration` | `mvhd`'s duration is readable, within 2 seconds of the declared `durationS`, and at most 3 hours |
| Frame size | `frameSize` | The `avc1` entry's width is at most 3840 and its height at most 2160 (each limit on its own, so 2160 × 3840 fails) |
| Average bitrate | `averageBitrate` | `size × 8 / duration` between 0.5 and 40 Mbps |

**Index position is stricter than "moov first".** The recorder's own writer
leaves a fragmented file (`moov` with an `mvex`, then `moof` + `mdat` pairs),
which has its `moov` first. It is the file a failed faststart remux leaves, and
`recorder/remux.rs` says such a file cannot be scrubbed reliably, so it is
refused here. *Proposed for `kage-api`: the same rule.*

**How the figures are read.** `video` and `audio` in the create request come
from the same reading, and a figure the file does not give is a refusal, never
a guess:

- The duration is `mvhd`'s. A fragmented file has none, and is refused first.
- Frame size is the `avc1` entry's width and height, each 1 to 16384.
- fps is the video track's sample count (`stsz`) over that track's own `mdhd`
  duration, or over the movie's when `mdhd` says 0.
- Bitrate, for the video and for each audio track, is the track's sample bytes
  (`stsz`) × 8 / the same duration / 1000, rounded, and at least 1.
- The codecs are `h264` and `aac`, which the checks above have established.
- Audio names come from `recordings.audio_tracks_json` when it has as many
  tracks as the file has `soun` tracks, and otherwise `Everything`, `Track 2`
  and so on, as `db::reconcile::recovered_layout` gives them. The file's track
  count decides how many entries are sent. A name is a label, not a figure.

**The refusal's text.** The server's `422 NOT_A_RECORDING` carries the message
`<check>: <detail>`, for example `duration: 10.0 s in the file, 20.0 s
declared`. *This form is proposed for `kage-api`; its shape check does not
exist yet.* The recorder stores the row's `last_error` as `refused before
upload: NOT_A_RECORDING: <check>: <detail>`, so the window can tell which side
refused while the reason stays the same. A file whose boxes contradict
themselves is refused at `container` with `the boxes do not parse`. A file
that cannot be opened or read is not a refusal of the shape: the row is
`failed` with that reason and no stamp.

**Not retried until the file changes.** A refusal stores the file's size and
modified time (unix millis) on the row, in `refused_bytes` and `refused_mtime`,
only when both were the same before and after the read. `queue::
refused_file_unchanged` is the one function every way into the queue asks
(`enqueue`, `retry` and the automatic policy's own queueing): while the file's
size and modified time equal the stamp it answers `the file has not changed
since it was refused: <last_error>` and writes nothing. A file replaced by one
of the same size and modified time is not seen as changed; the server's own
check is the backstop. `sync`'s requeue only touches `over_quota` rows and does
not need the rule. The server's own `422 NOT_A_RECORDING` (transfer) writes
`failed` without a stamp, so it can be retried before the file changes; that is
in no task yet.

**The fixtures.** Two readers can drift, so both are tested against one set of
files with one table of expected results: `fixtures/preflight/cases.json`,
with the files beside it and a README saying how each was made. The files are
small and made by code in this repository (`cloud/preflight/tests.rs`): `good.mp4`
has the layout `recorder::remux::remux_faststart` gives, `fragmented.mp4` is
what the recorder's own `mp4::write::Writer` leaves, and each other bad file
differs from `good.mp4` by one thing. No recording of a real game is
committed: "real recordings" is read as files the recorder's own code makes.
`kage-api`'s tests copy them.

## Contract additions

Declared once in Rust and generated into TypeScript, as every other command and
event is. The mock transport answers every K1 command from fixtures.

| Command | Does | Phase |
|---|---|---|
| `cloud_status` | Linked or not, display name, plan, quota and usage, and whether uploads are paused (`uploads_paused`) | K1 |
| `cloud_link_start` | Ask for a code and start polling; answers the `LinkState`. While an attempt runs, answers it | K4 |
| `cloud_link_cancel` | Stop the attempt, or clear how it ended | K4 |
| `cloud_link_status` | Where the attempt stands, from memory, for a window opened again. A `linked` attempt with nothing stored any more (the credential removed outside Kage) is `idle` | K4 |
| `cloud_link_with_token` | Accept a pasted device token. Works only in a devtools build; a release build refuses before reading the argument. The row stays in both so the generated contract is the same | K1 |
| `cloud_unlink` | Revoke the token on the server, then delete it locally. Deletes it locally even if the server cannot be reached | K1 |
| `upload_enqueue` | Queue one recording by id | K1 |
| `upload_cancel`, `upload_retry` | One upload | K1 |
| `upload_pause_all`, `upload_resume_all` | The whole queue. The pause is kept across a restart, and a change arrives as `cloudAccountChanged` | K1 |
| `upload_list` | The queue, for the Uploads view | K1 |
| `cloud_delete_vod` | Delete the cloud copy of a recording | K1 |
| `cloud_get_policy` | The automatic upload policy as stored: trigger, shortest game in seconds, custom games | K2 |
| `cloud_set_policy` | Store the whole policy and answer what is stored. Refuses a shortest game over 3600 seconds and an upload limit outside 1000 to 1000000 kbps. Trigger, filters, the upload limit, the metered choice and the audio choice (`mix`, `game` or `all`), all one struct that the window sends back whole. The limit and the metered choice apply to every upload at once; the trigger and filters apply to recordings from now on | K2 |

| Event | When | Phase |
|---|---|---|
| `cloudAccountChanged` | Linked, unlinked, the plan or quota changed, or Pause all or Resume all changed `uploads_paused` | K1 |
| `cloudLinkChanged` | The attempt to link with a code moved on; carries the `LinkState` | K4 |
| `uploadStateChanged` | Any transition in the state machine | K1 |
| `uploadProgress` | At most twice a second: bytes sent, rate, time remaining | K1 |

No command or event carries the device token or the device code, and no command
logs its arguments. `LinkState` is `idle`, `asking`, `waiting` (`userCode`,
`address`, `shown`, `expiresAt`, `deviceName`, `unreachable`), `finishing`,
`linked`, `expired` (`early`), `tooManyDevices`, `clientTooOld`, `notAvailable`,
`unreachable`, `leftOnAccount` or `failed` (`message`). A test pins
every field of every type that crosses (`CloudStatus`, `CloudPlan`,
`CloudUsage`, `UploadEntry`, `UploadWait`, `Enqueued`, `UploadState`,
`VodVisibility`, `UploadReason`, `LinkState`, `CloudPolicy`, `UploadTrigger`, `MeteredChoice`, `AudioChoice` and the payload of each event) and fails when one is added.

All of these are RPCs to the daemon. The window never links the queue or the
capture backend.

### The commands

- **`upload_enqueue(recordingId)`** answers `new`, `requeued` or `alreadyQueued`.
  It is refused while a cancel of the same upload is still being sent. It sends
  the recording's own `clientVodId`, minting it the first time. A `done` row of
  another account is started again on the linked one (`requeued`) under the
  same id.
- **`upload_cancel(recordingId)`**, **`upload_retry(recordingId)`** (answers
  whether a row changed), **`upload_pause_all`**, **`upload_resume_all`**.
- **`upload_list`** answers one `UploadEntry` per row, with the state, the
  finished bytes, the attempts and the reason the row waits, when it does:
  `clientTooOld`, `unlinked`, `pausedByUser`, `metered`, `game`, `notSettled`,
  `noDiskSpace`, `backoff` (until), `behind` (the recording), `readOnly` or
  `addressChanged`. A `done` row also carries `visibility` (`private`,
  `unlisted`, `shared`, `public` or `unknown`; `null` until a sync has read it)
  and `vodUrl`, the VOD's address on the site, or `null` ("What the window
  shows"). The token stays inside `cloud::account`, which answers only the
  address of the stored link. A `done` row of another account is left out, so
  the recording reads as not uploaded, and a row with no account has no `vodUrl`.
- **`cloud_delete_vod(recordingId)`** is for a recording whose row is `done` for
  the linked account and has a `vod_id`; any other row is refused with no
  request. A row of another account is refused ("this copy was uploaded to
  another account"); one with no account, or while the linked user is not read
  yet, is refused with "not yet matched to the linked account; try again after
  the next sync", and asks for a sync. It calls
  `DELETE /v1/vods/{id}`: a `204` is success, a `404` is "the cloud has no such
  copy, or it belongs to another account", a `403` is "the upload has not
  finished; cancel it instead", and a `401` unlinks as every call does. It
  **writes no upload row and deletes no local file**: after a `204` it asks for a
  sync, and the sync drops the `done` row once the cloud lists the VOD
  `deleting` (which counts as absent). After a `404`, a `403` or no answer it
  asks for none. A game does not hold it back: it is one small request the user
  made, as a cancel is not held back. It cannot delete a cloud copy whose row is
  `done` with no `vod_id`, which is left open.
- **`cloud_status`** reads the plan and usage from the queue's cache when it
  holds them, and asks `GET /v1/me` only when it holds none. Linking keeps what
  the link read as the cache, so a status after a link asks nothing. What the
  cache costs: `cloud_status` no longer notices a revoked token or new usage by
  itself. The queue's next call does (a `401` unlinks, a sync reads the new
  usage), and the event follows. A stored link whose `api_base` is not the
  current `cloud.api_base` answers as it always did, with no plan and the
  address-changed error, so a cached plan never hides it. It also reports
  `uploads_paused`, read from `settings_kv` (`cloud.paused`) on every answer,
  linked or not. The queue writes the flag before it publishes and before it
  plans, so a `cloud_status` asked after `upload_pause_all` (same channel, so
  handled after it) reads the new value.

### The events

They go on a sixth topic, `cloud`. `uploadProgress` comes up to twice a second
during an upload, and on `library` it would wake every library listener that
often.

- **`cloudAccountChanged { status }`** carries the same `CloudStatus` as the
  command, built from what is stored and cached, with no call. It is also
  sent when Pause all or Resume all changes `uploads_paused`, and only on a
  change. That is not about the account; the name is kept so that no event is
  added. If the account cannot be read the event is not sent, and the window's
  re-read after the command covers it.
- **`uploadStateChanged { recordingId, state, bytesSent, sourceBytes }`**: the
  row changed, its state, why it waits or its visibility. `state` is `null` when the row is
  gone. The reason it waits is not in the payload: the window reads
  `upload_list`.
- **`uploadProgress { recordingId, bytesSent, sourceBytes, bytesPerSecond,
  secondsRemaining }`**.

`bytesSent` counts finished parts, the row's own `bytes_sent`. Bytes inside a
part in flight are not counted, so with 16 MiB parts the figure moves a part at
a time. The rate is over the last 60 seconds: from the newest sample at or
before the start of the window (or the oldest inside it) to the newest, needing
at least two parts stored since the samples began and a span of a second. Parts
the server already held (a resume, a repeat create) are not progress: the
samples start again from that count. Time remaining is the bytes left over the
rate, rounded up. Either is `null` while there is too little to say, and a slow
link may show no rate for a while, which is the honest answer. The 60 seconds and
the two a second (500 ms between events) are chosen values, not measurements.

The limit is on the event, not on one upload. A figure it holds back is sent
when the 500 ms are over, unless a newer event went first, so the stream ends at
the last stored count (the next `uploadStateChanged` carries the count too). The
limit is a pure function given the clock (`cloud::progress::Meter`); the queue's
loop owns the timer, and it runs only while an upload is in flight.

Every place each is published from:

| Event | From |
|---|---|
| `cloudAccountChanged` | a link, an unlink and a `401` unlink (`Handle::account_changed`, which the commands call only when the link or unlink succeeded, and the unlinked hook calls); a sync whose plan or usage differs from the cache, including the first after a start; pause all or resume all changing the flag (`Msg::PauseAll`, `Msg::ResumeAll`), and only on a change |
| `uploadStateChanged` | the queue: enqueue (unless `alreadyQueued`), cancel, retry (when a row changed), pause (when the state changes), fail, a pre-flight refusal (`failed`), `done` (also from an abort's `AlreadyFinished`), a row prepared or refused before the create, a sync's removal (`null`), requeue and visibility change; and a row's wait set, changed or cleared. Transfer: a refusal (`failed`, `over_quota`), the return to `uploading` after the store refused the part list, the start over, the create (`uploading`), a resume (`uploading`) and `completing` |
| `uploadProgress` | transfer: each part stored, and the part list replaced by what the server holds; the queue's timer, for a held figure |

A failed attempt records its failure without changing the state, and publishes
nothing itself: the backoff that follows it is a wait, and that is published.

The server's own text reaches the window in `plan.id`, `plan.status`,
`display_name`, `error` (of `CloudStatus`) and an entry's `lastError`. The
window interpolates each and never renders it as HTML. The daemon scrubs the
token out of each and shortens `plan.id` and `plan.status` to 64 characters and
`display_name` to 200, on every path that reads `/v1/me` (`status`, a link and a
sync's cache).

## Settings

Stored in `settings_kv`, as the other preferences are.

| Key | Default | Meaning | Phase |
|---|---|---|---|
| `cloud.api_base` | `https://api.kagerec.gg` | Where `kage-api` is. Overridable for development and self-hosting | K1 |
| `cloud.policy` | `off` | The trigger policy: `off`, `pinned`, `ranked` or `everything` | K2 |
| `cloud.min_duration_s` | `300` | Shortest recording uploaded automatically, in whole seconds | K2 |
| `cloud.include_custom` | `false` | Whether custom games upload automatically: `true` or `false` | K2 |
| `cloud.audio` | `mix` | Which audio tracks are uploaded: `mix`, `game`, or `all` | K2 |
| `cloud.max_upload_kbps` | none | A cap on the upload rate, in kilobits a second, 1000 to 1000000 (1 to 1000 Mbit/s); none (no key) means as fast as the connection allows. A value outside that reads as none | K2 |
| `cloud.metered` | `pause` | What to do on a connection Windows marks as metered: `pause` or `upload` | K2 |

`cloud.api_base` being a setting is deliberate. The recorder is open source and
someone may point it at their own server.

### The upload cap and metered connections

This is what K2-09 proposes; none of it is measured.

**The cap.** One bucket (`cloud/pace.rs`) is shared by every part sent at once,
so the limit is for the upload as a whole. A part body is streamed in 64 KiB
chunks, and each chunk waits for its turn: the bucket answers when the bytes may
go (`release = max(now, next_free)`, then `next_free = release + bytes / rate`).
It holds no credit, so idle time earns no burst, and over any window the bytes
released are at most the rate times the window plus one chunk. The decision is
pure (the time is an argument) and tested with four simulated parts; the thin
wrapper reads the clock and sleeps. Only part bodies are paced. API calls and
review data are not. The cap is on bytes handed to the request body, not on the
wire, so socket buffers may let the rate you see run above it for a moment.
A paced part is sent with a fixed `Content-Length`, as an unpaced one is, so the
store sees the same kind of `PUT`. A part gets the larger of the 30 minute
timeout and twice the time the cap alone needs for every part in flight
(`2 x parts at once x part size x 8 / cap`), so a slow cap cannot fail every
part on every attempt. A cap set or changed applies from the next part to
start, to every upload, a manual one too. The bounds (1 to 1000 Mbit/s) and the
window's starting value (10 Mbit/s) are chosen, not measured; the floor keeps
four 16 MiB parts sharing it, which take about 537 seconds, inside the timeout.

**Metered connections.** `cloud.metered` is `pause` or `upload`. Windows is
asked through `Windows.Networking.Connectivity`: the internet connection
profile's cost is metered when its type is `Fixed` or `Variable`, or when it is
roaming or over its data limit; `Unrestricted` and `Unknown` are not, and no
profile, or any error, is not metered. Off Windows a connection is never
metered. The queue reads this on every pass, and `NetworkStatusChanged` makes it
pass at once; while any upload row is live it also asks again every 60 seconds,
so a missed event costs at most a minute either way. The change is logged
("the connection is metered: uploads wait", "the connection is no longer
metered"). The check compiles only on Windows, and Windows CI and the owner's PC
are its test.

### Which audio is uploaded

A browser plays only the first audio track of an MP4, and the recorder's first
track is the full mix. A recording made with Discord or another application as
a source holds other people's voices. `cloud.audio` chooses between the mix only
(the default, decided by the owner), the game stem only (no microphone and no
voice chat leave the machine), and every track, with a plain note beside the
choice in Settings → Cloud. The note says the mix carries the microphone and any
voice chat.

- **When it is read.** The choice is read when preparing starts. A row that
  already holds a copy keeps it until the upload is done or cancelled, so a
  repeat create on the same `clientVodId` sends the same bytes.
- **The pure choice.** `cloud::audio::select` takes the choice, the recording's
  `audio_tracks_json` and the file's audio track count. `all` keeps the file.
  `mix` keeps the file when it has one track, and otherwise copies track 0.
  `game` copies the game stem, or keeps the file when that is its only track.
  `mix` without a usable layout (none, a broken one, or one whose track count
  differs from the file's) still copies track 0, named "Everything"; `game`
  needs a stored layout with as many tracks as the file. A file whose tracks
  cannot be counted is never sent under `mix` or `game`: the attempt fails and
  is tried again with a backoff.
- **The game stem** is the first track whose `sources` is exactly one index and
  that index names the game in the layout's `sources`. A layout `reconcile`
  recovered has no sources, so it has no game stem. For the Desktop preset the
  mix is "System audio", which carries whatever the PC plays, voice chat
  included.
- **Decided by the owner (2026-12-16):** under `game`, a recording with no game
  stem (no stored layout, a recovered one, a custom layout with no game-only
  track) fails closed. The row is `failed` with a reason that names the
  setting, no copy is made and nothing is sent. It carries no refusal stamp, so Retry works as soon
  as the choice changes. It never falls back to the mix, which would send what
  the person chose to keep on the PC.
- **The copy.** `<stem>.upload.tmp` beside the recording, made by stream copy
  through `lib.rs::ffmpeg_command` (`-c copy`, the kept tracks mapped in order,
  `+faststart`), never a re-encode. The recording is never opened for writing.
  `source_path` and `source_bytes` switch to the copy only once it is whole, so
  a finished copy the row names is reused as it is, and any other is deleted
  first. A copy that fails is a failed attempt with a backoff. A game starting
  drops the run; the copy's ffmpeg is killed and waited for and the partial file
  deleted.
- **Room.** The copy needs the recording's size plus the recording floor free.
  Without it the row stays `queued` and waits with `noDiskSpace`, and it is
  asked again on the next pass or when the policy changes. Both figures are a
  chosen bound, not a measurement; a copy with fewer tracks is smaller than the
  size asked for.
- **Life of the copy.** Deleted when the row is `done` or `cancelled`, when its
  recording is deleted, and at start-up for any recording whose copy no row in
  another state than `done` or `cancelled` names. A `failed` or `over_quota` row
  keeps its copy, so Retry sends the same bytes. A copy that is gone while the
  row holds no server upload puts `source_path` back to the recording and is made
  again; a row that holds a server upload is cancelled with the abort, as for a
  missing recording, because a part is never resumed against a re-made file. A
  copy that fails the shape check is deleted, `source_path` goes back to the
  recording and the refusal is remembered against the recording's size and
  modified time.
- **What the create says.** `video`, `audio` and `sizeBytes` describe the copy,
  and the tracks are named from the layout the copy keeps.

## What the window shows

**The library row's badge** is one word with an icon, in the slack column
beside "Recorded without…": Uploading with the percentage, Queued, Paused,
Retrying, Upload failed with a short reason under it ("Gave up after 10
tries", "Too large for your plan", "Storage full", "Refused"), and In the
cloud, which carries no date. Under it, a done row says its visibility when
a sync has read it: Private, Unlisted, Shared, Public, or "Visibility unknown"
for a value this build does not know. Its tooltip says what that means ("Only
you can open it.", "Anyone with the link can open it.", "You and the people you
shared it with can open it.", "Anyone can open it.") and that it is as of the
last sync. A row's wait is read before its state, because
the daemon leaves a failed attempt's state alone: a wait of `backoff` is
Retrying whatever the state, `pausedByUser` or the `paused` state is Paused,
`uploading` or `completing` with no wait is Uploading, and every other live
row is Queued. Colours: done and uploading `text-2`, queued, paused and
retrying `muted`, failed `loss`, storage full `warn`; nothing is in the accent.
A wait of `metered` is Paused too, with its own words as the badge's title
("Paused on a metered connection. It carries on when the connection is not
metered, or choose to upload on metered connections in Settings → Cloud."),
not "when you resume". A cancelled row has no badge.

**The client card's Kage account row** ends the card, under Last saved, in
place of the old "Recording settings" link. It reads `uploads.status` as the
cloud store holds it and fetches nothing. Linked, it shows the display name
("Linked" when there is none) and a Manage button, and a linked account whose
server could not be asked is still linked. Not linked, it shows a "Link to
Kage" button. Both open Settings → Cloud and close a pinned card. Before the
daemon has answered, the row says "Not known yet" and has no button, so the
card never claims linked or not linked early. The button says "Link to Kage",
not "Sign in", because it links this PC and signs nothing in. A long name is
truncated, with the whole name as its title.

**Settings → Cloud** has a Network card below Automatic upload, while linked,
which applies to every upload and so is locked only while the policy is unread
or the daemon is away. "Limit upload speed" is a switch and a whole number of
Mbit/s from 1 to 1000, sent as kilobits (turning it on starts at 10 Mbit/s);
under the field it says what the limit is in MB/s, the unit the progress is
shown in, and a stored limit that is not a whole number of Mbit/s shows rounded
and is sent back only when the field is edited. "On a metered connection" is
Pause or Upload.

**The status bar's upload line** (`StatusBar.svelte`, on every view) says one
thing about the queue, decided by `cloud/line.ts` in this order: not linked,
failed (a failed row, or one too large for the plan), storage full, paused by
the user, paused on a metered connection, paused for a game, uploading, retrying, any other wait, and done. A
PC that is not linked with no upload rows shows no line. Pressing the line opens
a short list of the queue with Pause all or Resume all and a way to the Uploads
view; the buttons read the same flag and the same offline rule as the Uploads
view. The right of the bar says the cloud's use, "Cloud 1.2 GB of 5.0 GB" ("Cloud 4.7 GB · no limit"
when the plan has no limit), from `CloudStatus.usage` and the plan's quota, while linked. `docs/frontend.md` ("The
status bar") has the rest.

**The Upload action** is a ghost button in the same slot for a recording with
no upload row (or a cancelled one, which `upload_enqueue` requeues). It shows
when the row is hovered or holds focus, with no transition, and "Upload" is in
the row's ⋯ menu too.

**The Uploads view** is the second tab, after Library. A heading with "Pause
all" / "Resume all"; one muted line, "One recording at a time, oldest first.
Nothing is sent from champion select until the end-of-game screen."; a card
with the plan's name and a usage bar (used, held for the upload in progress,
free; a plan with no limit draws no bar); "In the queue", a table of recording (the matchup, and a muted line of
queue, result and when), state (an icon and one word), progress (a bar and a
percentage, then the sentence that says why a row waits, or a failure's plain
words with the server's text under it), size and actions; and "Finished", the
newest five uploaded rows, each with "Delete cloud copy", which asks twice.
Below 1024px the Size column is left out and the size joins the recording's
line. The row in flight reads "893 MB of 1.9 GB · 4.3 MB/s · about 4 min
left". Actions follow what the daemon accepts: Cancel on every live row;
Retry now (and Cancel) on a row waiting `backoff` or `readOnly`; Retry and
Remove on `failed` and `over_quota`, where Remove is `upload_cancel`. A Retry
on a file the recorder's own check refused is refused by the daemon with its
reason, which is toasted. A cloud copy the daemon has been told to delete
stays `done` until the next sync drops it, and its button is disabled
meanwhile. "Pause all" / "Resume all" reads `uploads_paused` from `cloud_status` and
`cloudAccountChanged`, not the rows, so a paused queue with no row waiting
`pausedByUser` still reads "Resume all". The window re-reads `cloud_status`
after either command.

**Settings → Cloud** is a section after Storage. Linked: a card "Account"
("Linked as <display name>", an Unlink button that asks twice, the server
address read-only), and a card "Plan and storage" (plan, storage, largest upload (the
plan's `maxVodBytes`, the limit on one VOD), devices and the usage bar; a plan with no
limit reads "N GB used · no limit" and draws no bar) and a card "Automatic upload", laid out as Capture
is: "Upload automatically" (Off, Pinned, Ranked, Everything), "Shortest game" in
whole minutes (0 to 60; a stored value that is not a whole minute shows
rounded, and is sent back only when the person changes the field) and "Custom
games". The filters are disabled while the policy is Off, and every control
while the daemon is away or the policy is not read yet; a refusal from the
daemon puts the stored value back and is toasted. When the server could not be asked there is no plan
and no usage, and the rows say "Not known yet" in place of the bar. Not linked:
a card "Link this PC", which says that this PC's name is sent and has one button
of that name. Pressing it shows the code, the server's address as host and path
(`kagerec.gg/link`), when the code expires, "Open the page again" and Cancel,
and opens the address in the browser once; a window that later finds a code
waiting opens nothing. The card also shows asking, finishing, a server that
cannot be reached, and each ending in plain words with a way to ask again.
The daemon answers the press only once the server has (the request times out
after 15 seconds), and that window hears no event and can send nothing until
then, so it says it is asking with no Cancel; a window opened again while the
code is being asked for has one. There is no token field. The usage bar and
the progress bar are the window's own: DESIGN.md's Bars draw a share of a
maximum, and these are proposed extensions of it (a `text-2` fill, a two-part
usage bar, `warn` when full).

- **Notifications, from the daemon:** the first upload finishing is raised, once
  per install and never again after a restart, a relink or a deleted cloud
  copy. "This PC was unlinked" is raised. "Cloud storage is full" is raised once
  when creating an upload (`POST /v1/uploads`) is refused with `409
  QUOTA_EXCEEDED`, and not again until an upload has finished since: the
  `settings_kv` key `cloud.storageFull.said` holds `"1"` across restarts and is
  blanked when an upload finishes. It follows the master switch and "Recording
  problems" (`notifyRecordingFailed`); a refusal silenced by settings does not
  set the key. A `413 VOD_TOO_LARGE` refusal also sets `over_quota` on the row,
  because one file exceeds the plan's limit, and raises no notification. Not
  one per upload.
- **Copy link.** A done row with a `vodId` offers "Copy link", in the library
  row's menu (after Upload, before Pin) and on each "Finished" row (before
  "Delete cloud copy"), whatever its visibility: the owner can always open it,
  and the visibility shown is only as fresh as the last sync. It writes the
  address with `navigator.clipboard.writeText`, from the click, and a toast says
  "Link copied" or why it could not. While the cloud copy is being deleted the
  link is not offered. "Finished" also says the visibility and what it means
  in the Progress column, in muted text, or a dash when it is not read yet.
- **The address** is worked out by one pure function, `cloud::address::vod_address`,
  from the address stored with the current link (`StoredLink.api_base`, not a
  later `cloud.api_base`) and the row's `vodId`. `https://api.<host>` gives
  `https://<host>/vod/<vodId>`. It must be `https` with no port, credentials,
  query, fragment or path, a host name and not an IP address, and what follows
  `api.` must contain a dot. Any other address (the dev portal's fake server,
  loopback, a bare host) gives none, and no "Copy link" is shown. A row
  has an address only when its own account's address is the linked one: a row of
  another account is not listed, and a row that records no account has none
  until a sync claims it ("A different account"). With no link stored there is
  no address. The window
  re-reads the list on `cloudAccountChanged`, because the address follows the
  link.
- *Later*: the verification state on a row, the audio
  choice and the bandwidth cap in settings, and linking by code.

Each new view and state is in the screenshot suite. `UploadEntry` has no
finished time, so "Finished" is ordered by when the row was queued and "Delete
cloud copy" is offered on every done row, the daemon refusing one it cannot
find.

## Testing without a server

The devtools build has a fake `kage-api` and a fake object store, driven from
the dev portal's **Fake server** panel ([dev-portal.md](dev-portal.md)). None of
it is compiled into a build without `devtools`: `dev::fake_server` is behind
the feature, the `dev_fake_server_*` commands are in the portal's table only,
and a test in `core::dispatch` pins that a build without the feature answers
each of them as unknown.

**What is shared with the tests, and what is not.** `cloud::fake_wire` reads
one HTTP request and writes one answer, and is used by both fakes. It is
compiled for tests and for `devtools`, and it never panics on what a client
sends. The fake that the tests of `cloud::transfer`, `cloud::queue`,
`cloud::sync` and `core::cloud` use is not the one the portal runs. It is one
scripted handler per test, it keeps no state between calls and it unwraps
freely. The portal's fake is new: `dev::fake_server::api::FakeApi` is a state
machine with no socket and no clock, called with a request and the time, and
the listener around it owns the I/O.

**What it answers.** Every route of [Routes](#routes), with this document's
codes and bodies, in the error envelope with an `X-Request-Id`:

| Route | Answers |
|---|---|
| `POST /v1/device/code` | No token. `400` for a bad `deviceName` or `appVersion`; otherwise a code, whose `verificationUri` is the fake's own `/link?code=…`, with interval 5 and 600 seconds |
| `POST /v1/device/token` | No token. `428` while pending; once approved, the fake's token (made valid again) once; `403 FORBIDDEN` once refused; `404` when expired, used or unknown |
| `GET /link` | A plain page, so the opened address is not an error |
| any other `/v1` route with no, a repeated, a wrong or a revoked token | `401 UNAUTHORIZED` |
| `GET /v1/me` | The plan below, usage worked out from the VODs |
| `DELETE /v1/device` | `204`, and the token is revoked |
| `POST /v1/uploads` | `400 VALIDATION` for a body that breaks the limits table; `200` for a repeat; `413 VOD_TOO_LARGE` over the plan's `maxVodBytes` or 10,000 parts; `409 QUOTA_EXCEEDED` with its four figures when the knob is on or the plan is full; otherwise `201` |
| `GET /v1/uploads/{id}` | `404` for an unknown or cancelled upload, `410 UPLOAD_EXPIRED` for an expired one, and `ready` with no parts for a finished one |
| `POST /v1/uploads/{id}/parts` | `1` to `100` distinct integers up to `partCount`; `403` when ready, `410` when expired, `404` when cancelled. The URLs are `http://127.0.0.1:<port>/store/<uploadId>/<n>` and last an hour |
| `PUT /store/<uploadId>/<n>` | A plain answer, not the envelope: `400` for a `Content-MD5` that is not the body's, `404` for an upload that is not live, otherwise `200` with the part's MD5 as the `ETag`. The bytes are never kept; the store records the ETag and the size |
| `POST /v1/uploads/{id}/complete` | `400 VALIDATION` with a message starting `parts:` for a wrong ETag or a missing part; `422 UPLOAD_MISMATCH` for a wrong total, which fails the attempt; otherwise `200` with `verification: pending`, and a repeat answers the same |
| `DELETE /v1/uploads/{id}` | `403` when ready, otherwise `204` |
| `PUT /v1/vods/{id}/review` | `204` for a JSON object on an uploading or ready VOD |
| `PUT /v1/vods/{id}/skin` | `204` for `{"skinId": 0 to 999}` or `null` on an uploading or ready VOD, `404` for another VOD, `400 VALIDATION` for any other body. The value is not kept: the fake draws no cover |
| `GET /v1/vods` | Every VOD lists `visibility: private`. Oldest first, `limit` 1 to 200, an opaque cursor, `nextCursor` `null` at the end. A VOD being deleted is listed `deleting` once and then left out, so the sync path for a cloud copy that went away can be tried |
| `DELETE /v1/vods/{id}` | `403` while uploading, `404` if unknown, otherwise `204` and `deleting` |
| anything else | `404 NOT_FOUND` |

A body over 1 MiB (2 MiB for the review data) is `400 VALIDATION`, as above. An
upload with no activity for 48 hours is expired by the clock the fake is given,
and a repeat create of it answers `201`.

**Where it differs from the server.** The plan is fixed: id `fake`, 50 GiB of
quota, 8 GiB for one VOD, no retention limit, three devices, display name
`Fake Kage`. The part size is the smaller of 16 MiB and an eighth of the file,
so a file under 128 MiB still has several parts to stall (the server's is
16 MiB always). It has no rate limits, does not read `X-Kage-Client`, and keeps
no bytes.

**How the daemon is pointed at it.** *Start* binds 127.0.0.1 only, saves the
current `cloud.api_base` in `settings_kv` as `{"previous": null}` (absent) or
`{"previous": "<address>"}`, writes the fake's own address beside it, writes
the fake's address to `cloud.api_base`, and links the token
`kgd_devtools_fake_server` through `cloud_link_with_token`, so the queue is
told. It is refused while any link is stored. *Stop* unlinks through
`cloud_unlink` only when the stored link's address is the fake's, puts
`cloud.api_base` back (removing it when it was absent) only while it still
names the fake, removes the two saved keys and stops the listener. It works
after a restart, when nothing is listening, from what was saved. A link to
anywhere else is left alone, and the answer says so. The devtools build has its
own data folder, pipe and Credential Manager target, so none of this touches
the release build's token.

**The controls.** To try linking by code, start the fake, unlink in Settings,
press Link this PC, then use the panel's buttons.

- *Approve*, *Refuse* and *Expire* (`dev_fake_server_link_code`) act on the
  newest code still waiting. Refuse stands for the device limit.
- *Stall* holds every store `PUT` of one part number until *Release*, a re-sent
  one included. With no number it holds the next `PUT` to arrive, one only.
  *Release* lets every held `PUT` go and clears the stall; *Stop* does too. A
  held `PUT` let go after its upload expired is answered `404` and stores
  nothing.
- *Expire uploads* makes every upload in progress expired and fails its VOD,
  which frees its reserved bytes.
- *Quota exceeded* makes a create answer `409 QUOTA_EXCEEDED`, and `GET /v1/me`
  report a quota equal to what is used and reserved, so a sync sees no room.
- *Start a game* and *End the game* send the Simulate panel's own state events
  through `dev_dispatch_state_event`: `lockfile_present` first when the
  supervisor is idle, then `gameflow_phase ChampSelect`, and `gameflow_phase
  EndOfGame`. Champion select counts as a game to `plan::next` and does not
  start the recorder. A simulated phase is published as `LcuPhase`, as the real
  gameflow watcher does, because the queue hears a game only from that event.

Pre-flight runs before a create, so a recording the recorder's own reader
refuses never reaches the fake. A row queued against the fake keeps the fake's
upload id; cancel it before linking a real server, or the real server answers
`404` and the upload starts over under the same `clientVodId`.

## What this does not change

Capture, the `Recorder` trait, the state machine's existing transitions, the
existing tables, local retention's policy, the updater, and the split between
the daemon and the window. Recording depends on none of the cloud: if
`kage-api`, the object store or the network is down, the queue waits and
recording carries on.
