# Canvas — Host Interfaces

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/host-functions.md` (working specs copied 2026-12-04)
**Audience:** Maintainers of the `frame.canvas` plugin and its browser runtime.
**Scope:** Which host (bridge) functions `frame.canvas` uses, and what the module computes itself.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 27. Host Interface Reference

**`frame.canvas` declares its own bridge functions; the browser runtime in `runtime/` implements all of them.**

- `plugin.toml [bridge]` lists the functions, each with `hosts = ["browser"]` and an entry in `foundation/spec/platform/function-registry.toml`: canvas setup and frame loop (`_canvas_init`, `_canvas_request_frame`, `_canvas_get_delta_time`, ...), drawing (`_canvas_rect_filled`, `_canvas_rect_stroke`, `_canvas_circle_gradient`, `_canvas_text_aligned`, ...), effects (`_canvas_alpha_begin` / `_end`, ...), layers, gradients, paths, sprites (`_sprite_draw_state_ex`, ...) and `animSprite`, tweens, timelines (`_timeline_resume`, ...), `animState`, particles, input events, audio (`_audio_*`), collision (`_collision_*`), camera (`_camera_*`), easing (`_ease_custom`), scenes (`_scene_*`) and the page bridge (`_page_set`, `_page_get`).
- `runtime/canvas-bridge.js` implements them; `runtime/loader.js` instantiates scene modules and runs the scene stack. Both are shipped as build artifacts (`frame-canvas-bridge.js`, `frame-canvas.js`) and added to pages by frame.ui. clean-server registers a no-op stub for each, so a server build that contains a scene still links.
- A `canvasScene:` block expands at compile time into: the `CanvasDraw` capability; each class of the scene (with generated public methods `__canvas_frame`, `__canvas_pointer`, `__canvas_keys`, `__canvas_life`, `__canvas_render` that the scene drives); module state (the scene's `state:`, the canvas id and one variable per `scene:` instance); `start:` code that registers the canvas, assets, layers and declarations, builds the instances and runs `init:`; the exported `_frame_callback` (each frame: `onFrame` hooks, `animState` transitions, camera, `draw()` per layer) and the exported handlers `_on_pointer_down`, `_on_key_down`, `_on_exit`, ... and `_timeline_done_<n>` (a timeline's `onComplete:`).
- A number that a tween, timeline or `animate` drives lives in the runtime's value store under its name (`panelX`, `hero.x`, or an instance key for an actor's own field); the generated `__canvas_pull` / `__canvas_push` read it back before the actors run and write it after.

**Tweens, timelines, `animState` clips, particles, collision tests, the camera and the easing curves are computed in the host (JavaScript), not in the module.** The actors, the `animState` transition conditions and `init:` run in the module.

> **Not ported (class D):** new's `canvas` library declares no host functions; it lowers drawing onto the `browser` world's `canvas` interface and sound onto `audio`, and computes collisions, tweens, timelines, state machines, the camera, particles, scene stacks and `page.*` values inside the component. Old keeps its own bridge functions and browser runtime. Gap CNV-50.

**Colours are strings passed to the host unchanged.** The plugin does not parse them; an invalid colour is ignored by the browser's 2D context.

> **Not ported (class D):** new parses CSS colours in the library (at build time for literals) and raises an error for an unparseable one. Gap CNV-51.

### Errors

**Drawing bridge functions return a status integer that the generated code ignores.** The audio commands check theirs: `-2` is a play blocked before the first user gesture and raises `blocked-by-autoplay-policy` ([Audio §19](audio.md#ranges-and-errors)); volume and pitch are checked in the module. Asset loading problems and unknown names are logged to the browser console by the runtime.

> **Not ported (class D):** new raises `canvas-error` / `audio-error` cases for surface, gradient, image and audio failures and reports asset failures once at scene start; they belong to the new host interface. Gap CNV-51.
