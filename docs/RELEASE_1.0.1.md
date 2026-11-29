# ArcVu 1.0.1

A fix and polish release of the digital analogue meter by OpenGrid. It has been tested with the checks listed below, not yet in every host.

## What changed

- Requires macOS 15 or later. The 1.0.0 notes said macOS 11, but that download also needed macOS 15.
- The macOS installer holds the plug-ins only. The Standalone app and the bundle archive are no longer part of the download.
- Saved sessions, presets and the copy/paste setup now carry a version number, so later builds can add settings without dropping the ones you saved. Sessions saved by 1.0.0 still load. Sessions saved by 1.0.1 do not restore their ArcVu settings in 1.0.0.
- Fewer rare crashes and glitches: the meter is locked between the audio thread and the editor, a fault inside the meter can no longer take the host down, large host blocks no longer allocate on the audio thread, and the window zoom is saved once a second instead of on every resize step.
- Lit keys and jewel lamps from GoodLookin DRI 0.2.1.
- The source builds without private repositories.

## Formats and requirements

- macOS 15 or later, Apple Silicon and Intel: VST3, Audio Unit, CLAP, LV2 and AAX.
- Windows 10 or later, x64: VST3, CLAP and LV2. The installer is not code signed, so Windows shows a warning before it runs. The Microsoft Visual C++ 2015-2022 runtime is required.
- Linux x86_64, built on Ubuntu 22.04: VST3, CLAP and LV2.

## Install

- macOS: open the `.pkg` (or the DMG that holds it). It installs all the plug-in formats.
- Windows: run the `-setup.exe`.
- Linux: unpack the `.tar.gz` and follow `usr/share/doc/arcvu/INSTALL.txt`.

## Checks it passed

- The published files: the Rust unit tests (74) and the state, real-time and key test modes on macOS, Windows and Linux.
- The 1.0.1 code on macOS, on the 17 November build, before the changes to the minimum macOS version and the packaging: the offscreen editor audit (983 checks, 0 failures), the detector test modes, `auval` for the Audio Unit, and the REAPER host suite for CLAP (all 9 checks).

## Known limits

- In the REAPER host suite, VST3, Audio Unit and LV2 fail the "state survives save and reopen" check. The signed 1.0.0 release fails the VST3 check the same way in the same REAPER, and the same code passes in CLAP and in a headless round trip, so it is a host-side difference that has not been explained. The Audio Unit and LV2 results match what 1.0.0 showed in October.
- AAX is signed with PACE but has not been verified in Pro Tools. Studio One and Logic were not tested.
- `pluginval` and `clap-validator` were not run.
- The Windows and Linux builds have not been loaded in any host.
- The macOS 15 minimum is declared by the binaries; testing was done on macOS 15.

## Files

`ArcVu-1.0.1-macos.pkg`, `ArcVu-1.0.1-macos.dmg`, `ArcVu-1.0.1-macos.sha256`, `ArcVu-1.0.1-windows-x64-setup.exe`, `ArcVu-1.0.1-linux-x86_64.tar.gz` (each with its `.sha256`), `ArcVu-User-Manual.pdf`, `opengrid-manifest.json`.
