# Documentation

Documents here describe the system as it is. The reasons for choices are short records in [decisions/](decisions/README.md); what came before is a paragraph each in [history.md](history.md). An old `§N` citation of the design guide in a code comment is looked up in [section-map.md](section-map.md).

## Map

```mermaid
flowchart TB
    R["README.md<br/><small>what it is, install, quickstart</small>"]
    A["architecture.md<br/><small>components, module map,<br/>trait boundaries, risks</small>"]
    P["recording-pipeline.md<br/><small>the core workflow:<br/>state machine, events, finalize</small>"]
    L["league-client.md<br/><small>LCU, Live Client Data,<br/>fixtures</small>"]
    CA["capture.md<br/><small>encoders, audio tracks,<br/>the clock</small>"]
    DM["daemon.md<br/><small>process model, tray, pipe,<br/>logging, updates</small>"]
    D["data-model.md<br/><small>schema, migrations,<br/>reconcile, retention</small>"]
    F["frontend.md<br/><small>module ownership, views,<br/>IPC surface, theming</small>"]
    V["dev-portal.md<br/><small>how to drive the backend<br/>without League</small>"]
    C["ci-and-releases.md<br/><small>job graph, versioning,<br/>releases</small>"]
    W["windows-verification.md<br/><small>the release checklist</small>"]
    M["measurement.md<br/><small>method, targets, results</small>"]
    DEC["decisions/<br/><small>why a choice was made</small>"]
    R --> A
    A --> P
    A --> D
    A --> F
    A --> CA
    A --> DM
    P --> L
    P --> W
    A --> V
    A --> C
    C --> W
    M --> W
    A -.->|"why?"| DEC
    P -.->|"why?"| DEC
```

| Read this | If you are |
|---|---|
| [architecture.md](architecture.md) | New to the codebase, or looking for where something lives, or for the risks |
| [recording-pipeline.md](recording-pipeline.md) | Touching `state_machine/`, `live_client/` or the finalize path |
| [league-client.md](league-client.md) | Touching `lcu/` or `live_client/`, or the fixtures |
| [capture.md](capture.md) | Touching `recorder/` or `mp4/`, or the audio presets |
| [daemon.md](daemon.md) | Touching `daemon/`, `core/`, the tray, logging, the pipe or the updater |
| [data-model.md](data-model.md) | Touching `db/` or `retention.rs`, or adding a migration |
| [frontend.md](frontend.md) | Touching anything under `src/` |
| [dev-portal.md](dev-portal.md) | Trying to exercise the backend without League running |
| [ci-and-releases.md](ci-and-releases.md) | Touching `.github/workflows/`, or cutting a release |
| [measurement.md](measurement.md) | Measuring memory, size or CPU, or looking for a result |
| [windows-verification.md](windows-verification.md) | Sitting in front of the Windows box before a release |
| [cloud.md](cloud.md) | Working on a K1 task: uploading to `kage-api` and keeping the two libraries in step |
| [REVIEW_RULES.md](REVIEW_RULES.md) | Reviewing a plan or a pull request |
| [licensing.md](licensing.md) | Changing how ffmpeg is bundled, or the licence |
| [decisions/](decisions/README.md) | About to argue with a decision |
| [history.md](history.md) | Asking where Kage came from |
| [section-map.md](section-map.md) | Holding an old design-guide or verification-document `§N` citation |
| [IMPLEMENTATION.md](IMPLEMENTATION.md) | Looking for the task list |

## Keeping these current

A change to behaviour and the document that describes it belong in the **same commit**. Documents are appended to: a heading that code cites is not renumbered, and a new section goes at the end. A changed decision gets a new record in [decisions/](decisions/README.md) and the old one is marked superseded. A diagram that lies is worse than no diagram.

Diagrams are [Mermaid](https://mermaid.js.org/) in fenced code blocks, which GitHub renders natively. No image files, no external tooling, and a diagram diffs as text in review.
