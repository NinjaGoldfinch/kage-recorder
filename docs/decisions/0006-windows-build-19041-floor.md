# 0006. Windows 10 build 19041 is the floor

Status: accepted

Origin: the old design guide, §2.4, at the base commit; ninja-recorder#237, ninja-recorder#291.

## Context

Microsoft documents process loopback from build 20348, which no Windows 10 client reaches. OBS enables its process-output source from 19041 on the grounds that it "seems to work earlier". With 20348 as the floor, every Windows 10 user could not record at all.

## Decision

The own backend needs build 19041 or newer (`recorder::own::select::MIN_BUILD`, pinned by a test), which admits every Windows 10 still in service and Windows 11. It is OBS's floor, not Microsoft's, and it is untested on Windows 10 hardware. The owner decided to lower it without a Windows 10 run. A devtools build with `KAGE_IGNORE_OS_FLOOR=1` offers the backend below the floor.

## Consequences

- If process loopback fails on a Windows 10 machine, the failure costs that source and not the recording, and it is shown in the app with the Windows build and the HRESULT ([0011](0011-failure-shown-absence-not.md)). That is the bug report.
- A Windows 10 22H2 run is worth recording, pass or fail, but it is not a gate.
