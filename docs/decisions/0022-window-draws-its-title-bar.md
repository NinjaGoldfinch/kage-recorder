# 0022. The window draws its own title bar

Status: accepted

Origin: the old design guide, §5.5, at the base commit. No issue is recorded there.

## Context

The native bar was a strip of 30-odd pixels that repeated the name in the header below it.

## Decision

The main window is built with `decorations(false)` and the app bar is the title bar. Tauri keeps the resize border and, on Windows 11, the shadow and rounded corners. Drag and double-click to maximise come from `data-tauri-drag-region="deep"`. The close button calls `window.close()`, so it raises `CloseRequested` and meets the close-to-tray setting and the quit prompt rather than becoming a second definition of closing. The capability grows by four permissions (minimise, toggle-maximise, close, start-dragging), on the main window only. The dev portal keeps its native frame.

## Consequences

- Snap layouts on hovering the maximise button are lost; getting them back needs a `WM_NCHITTEST` hook and is not worth it yet.
- `<body>` is exactly the window and `.app-scroll` scrolls, so a page scrollbar does not run through the bar.
