; Installer hooks, included by Tauri's generated installer.nsi through
; `bundle.windows.nsis.installerHooks` in tauri.windows.conf.json (#220).
;
; ## What they are for
;
; Releases before this one installed a second capture backend into
; `$INSTDIR\libobs`: a worker executable, the DLLs it loaded, and ffmpeg. This
; release ships none of that. ffmpeg is in `$INSTDIR\ffmpeg` now, and the
; installer's template only ever deletes the files it bundled itself, so an
; update over an earlier release would leave that whole folder behind for good.
;
; So the folder is removed here: after an install, which is what an in-app
; update runs, and after an uninstall, for an install that never updated.
;
; The capture worker this release has needs nothing here. It is the main
; executable run with `--capture-worker`, so its image name is
; `${MAINBINARYNAME}.exe` and the template's by-name kill ends it with the app
; and the daemon, before the executable they all run is replaced. It also lives
; in a kill-on-close job object the daemon owns, so the daemon dying ends it.
; The devtools build's worker is `kage-dev.exe`, so the kill cannot
; reach across builds.
;
; ## Why it retries
;
; A file a running process has loaded cannot be deleted. The earlier release's
; worker is stopped with its daemon, by the job object in the builds that had
; one and by its pipe closing in the builds before that, but not at once. By
; the time these hooks run the template has already closed the app, so the
; worker is on its way out, and the delete is retried for a few seconds until
; its files let go. The retry costs nothing when the first attempt succeeds,
; which is every install with no such folder and every one with no worker
; running. A folder that still cannot be removed is left, and said so in the
; installer's log: it is dead weight, and nothing in this release reads it.
;
; ## Not verified
;
; No gate runs makensis on Linux: CI's Windows build job is the first thing
; that compiles this, and nothing in CI runs an installer.
; docs/windows-verification.md section 10 says how to check it on a box.

; How many times to try removing the folder, and how long to wait between tries.
!define KAGE_RMDIR_TRIES 20
!define KAGE_RMDIR_WAIT_MS 500

; Removes $INSTDIR\libobs and everything in it (#308), if it is there.
;
; The folder was this application's alone, and nothing in it is user data: app
; data lives under %APPDATA%\<identifier>, not $INSTDIR, and is untouched.
!macro KAGE_REMOVE_EARLIER_CAPTURE_DIR
  Push $R5

  ${If} $INSTDIR != ""
  ${AndIf} ${FileExists} "$INSTDIR\libobs\*.*"
    StrCpy $R5 0
    ${Do}
      ClearErrors
      RMDir /r "$INSTDIR\libobs"
      ${IfNot} ${Errors}
      ${AndIfNot} ${FileExists} "$INSTDIR\libobs\*.*"
        ${Break}
      ${EndIf}
      IntOp $R5 $R5 + 1
      ${If} $R5 >= ${KAGE_RMDIR_TRIES}
        DetailPrint "Could not remove $INSTDIR\libobs; a file in it is still in use"
        ${Break}
      ${EndIf}
      Sleep ${KAGE_RMDIR_WAIT_MS}
    ${Loop}
  ${EndIf}

  Pop $R5
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro KAGE_REMOVE_EARLIER_CAPTURE_DIR
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro KAGE_REMOVE_EARLIER_CAPTURE_DIR
  ; The template's own `RMDir "$INSTDIR"` ran while libobs\ was still there,
  ; so it failed. Non-recursive: this only removes an empty folder.
  RMDir "$INSTDIR"
!macroend
