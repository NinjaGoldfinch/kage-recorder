# 0011. A capture failure is shown to the user; an absence is not

Status: accepted

Origin: the old design guide, §2.6, at the base commit; ninja-recorder#10, ninja-recorder#296, ninja-recorder#298.

## Context

A source that does not open costs itself and any stem it alone fed, not the recording. Until it was told to the user the only trace was a log line, so a Windows 10 machine whose process loopback is refused would have produced recordings with no game audio and nobody the wiser. But a preset names sources the machine may simply not have (Discord not running, no microphone), and saying so after every game would teach people to ignore the notice.

## Decision

Something that was there and could not be captured is reported, in release and devtools builds alike: a desktop notification in place of "Recording saved", a strip above the views, and a line on the recording. A source that was not there is logged and nothing else. The rule is `own::problem`, pure and tested. A source lost while finding what to capture is an absence, except the game, whose window started the recording. A source lost while opening what was found, or that stops part-way, is a failure. Failures that are not bugs (a device unplugged, microphone access blocked) are explained in plain words and do not ask for a report. A device that comes back is reattached, and the gap is still reported.

## Consequences

- A problem travels as data, one tagged enum, and each side words it. Its reason is untrusted text and is interpolated, never rendered as markup.
- The strip is dismissed by hand: it is a fact about the last recording and does not clear itself.
- What the user is told, and when, is in [recording-pipeline.md](../recording-pipeline.md#what-the-recording-lost-and-who-is-told).
