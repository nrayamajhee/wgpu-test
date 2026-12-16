# UI (`src/ui/`)

DOM overlays and reactive application state built with `fluid` signals. The UI
layer **never touches the WebGPU `Renderer` directly** — it writes only to
`AppState`, which `run_loop` polls each frame.

## Submodules

| File | Key Types | Responsibility |
|---|---|---|
| `src/ui/app_state.rs` | `AppState` | Reactive `fluid` signals for `paused`, `fullscreen`, and `size`; listens to `pointerlockchange`, `fullscreenchange`, `resize`, and `KeyP` |
| `src/ui/pause_menu.rs` | `PauseMenu` | Pause overlay shown while `AppState::paused()` is true, with **Resume** (requests pointer lock), **Fullscreen**, **Docs** (`href="docs/"`, mdBook), and **API Docs** (`href="docs/api/"`, rustdoc) buttons |
| `src/ui/fps_counter.rs` | `FpsCounter` | Top-right HUD displaying instantaneous display-synced FPS (`1000 / frame_dt_ms`, capped at `240`) and a 60-frame rolling SVG cubic Bézier chart using Catmull-Rom tangents |

## Pause & Pointer Lock Flow

```mermaid
flowchart LR
    Click["Resume button / KeyP"] --> Lock["canvas.request_pointer_lock()"]
    Lock --> PLC["document: pointerlockchange"]
    Esc["Esc / KeyP"] --> Unlock["exit_pointer_lock()"]
    Unlock --> PLC
    PLC --> Sig["AppState.paused = pointer_lock_element().is_none()"]
    Sig --> Overlay["PauseMenu (.overlay.shown)"]
    Sig --> Loop["run_loop gates simulation & camera orbit"]
```
