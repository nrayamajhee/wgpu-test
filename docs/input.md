# Input (`src/input.rs`)

Decouples asynchronous browser DOM listeners from the synchronous per-frame
simulation loop via `EventQueue → InputState`.

## Pipeline

```mermaid
flowchart LR
    DOM["window listeners\nkeydown, keyup, mousemove, wheel, blur"] --> EQ["EventQueue\nRc&lt;RefCell&lt;Vec&lt;Event&gt;&gt;&gt;"]
    EQ -- "drain() once per frame" --> IS["InputState\nheld / pressed / released / mouse_delta / wheel"]
    IS --> Cam["Viewport::update"]
    IS --> Play["Player::update"]
```

## Key Types

- **`Event`**: `KeyDown(code)` (auto-repeats filtered out), `KeyUp(code)`,
  `MouseMove(dx, dy)`, `Wheel(delta_y)`, and `Blur` (releases every held key
  when the tab loses focus).
- **`EventQueue`**: cloneable shared queue (`Rc<RefCell<Vec<Event>>>`).
  `EventQueue::register` attaches window listeners once at startup; the frame
  loop calls `events.drain()` once per animation frame.
- **`InputState`**:
  - Preserves **ordering** within a frame: a tap that goes down and up between
    two frames still registers in `just_pressed`.
  - Runs `InputState::apply` even while paused so keys released during a pause
    are never stuck down afterwards.
  - Calls `InputState::clear_edge_events()` after each fixed-timestep physics
    sub-step so one-shot actions (`Space` jump, `F` board/exit) fire at most
    once per rendered frame while `held` keys stay active across sub-steps.

UI-level controls (pause, fullscreen, window resize) live separately in
[`ui::AppState`](ui/README.md).
