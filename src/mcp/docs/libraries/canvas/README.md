# Canvas

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229)
**Mirrors:** new specs `components/framework/libraries/canvas/README.md` (working specs copied 2026-12-04)
**Audience:** Authors of games, animations and visualizations.
**Scope:** What the `frame.canvas` plugin is, where it applies, and the index of its pages, as the old compiler builds it today.
**Plugin:** `frame.canvas` 4.0.0 (`clean-framework/plugins/frame.canvas/`; browser runtime in `runtime/`)
**Old formal spec:** `foundation/docs/archive/spec/framework/frame-canvas-semantics.md`, `foundation/spec/framework/grammar/frame-canvas.ebnf`; prose `foundation/docs/archive/companions/framework-plugins/canvas.md`
**Gap report:** `foundation/convergence/gaps/lib-canvas.md` (decision 4.4 and Group 1 of `foundation/convergence/decisions/04-libraries.md`)

> **Section numbers.** The pages of this folder share one section numbering, the same as the new canvas pages, so links stay valid.

Every example on these pages compiles with the old compiler. Canvas runs only in the browser; the plugin's node tests (`runtime/tests/actor-scene.test.mjs` and the other suites there) compile scenes and run them in the real browser runtime over a recording 2D context. Old source files indent with tabs.

## Pages of this folder

| Page | Sections | What it covers |
|------|----------|----------------|
| [Canvas](README.md) (this page) | §1, §24, §26, §28 | Introduction and philosophy, plugin scope, integration with `frame.ui`, performance guidelines, the future `canvas3d` |
| [Scenes](scenes.md) | §2–§8, §23 | The `CanvasDraw` capability, actor classes, `canvasScene:`, the `scene:` block, shared `state:`, `assets:`, `layers:`, scene management |
| [Drawing](drawing.md) | §9–§12, §18 | Drawing primitives (`canvas.*`), transforms, effects, gradients, sprites and animated sprites |
| [Animation](animation.md) | §13–§17, §22 | Tweens, timelines, `animState`, path animation, particle systems, easing functions |
| [Audio](audio.md) | §19 | Audio |
| [Camera and Collision](camera-and-collision.md) | §20, §21 | Camera and viewport, collision detection |
| [Complete Example](example.md) | §25 | A mini space shooter, end to end |
| [Host Interfaces](host-functions.md) | §27 | Bridge functions |

---

## 1. Introduction & Philosophy

**frame.canvas draws games, animations and visualizations, and every visible thing in a scene is a class.**

**frame.canvas** is the animation and rendering plugin of the old toolchain. It is used for games, animations, data visualizations and interactive scenes.

### Class-First Composition

**Every visible thing on the canvas is a class.** A canvas scene is a tree of named class instances. Each instance draws itself, updates itself and responds to input. Primitives like `canvas.circle` and `canvas.rect` are the *implementation vocabulary* of a class's `draw()` method — they are never used at the top level of a scene.

*Informative.* When the unit of composition is a named class (a `Planet`, a `Ship`, a `Button`), the code reads as domain concepts, not as a sequence of low-level drawing calls. Three planets are three instances of one class, each with its own fields.

**A canvas actor is a normal Clean class that claims `can CanvasDraw`.** Canvas adds no new class-like construct; it uses the existing `class` ([Classes](../../language/types/classes.md)).

- **Actor** — one visible thing in a scene: an instance of a class that draws itself, updates itself and responds to input.
- **Capability** — a named set of methods a class promises to provide by writing `can <Name>`; `CanvasDraw` is the one canvas actors claim.

```clean
libraries: canvas

canvasScene: width=400 height=300

	class Square can CanvasDraw
		number angle = 0.0

		functions:
			public:
				void onFrame(number dt)
					angle = angle + 90.0 * dt

				void draw()
					canvas.rotate angle=angle
					canvas.rect x=-40 y=-40 width=80 height=80 color="#e94560"

	scene:
		Square at x=200 y=150
```

### Parts of the Library

**frame.canvas has three parts.** Scene and drawing (actor classes, drawing primitives, sprites, gradients, transforms, audio), animation (tweens, timelines, animation state machines, path animation), and effects and physics (particle systems and their forces, blur, glow and shadows). No bloom effect exists.

Animation builds on scene and drawing. Effects and physics build on both. A scene can use drawing alone, or drawing and animation without effects.

**Animation, particles, collisions and the camera are computed by the browser runtime, not by the module.** The module calls bridge functions (`_tween_play`, `_particles_emit`, `_collision_circles`, `_camera_shake`, ...) and `runtime/canvas-bridge.js` does the work ([Host Interfaces](host-functions.md)).

### Design Philosophy

*Informative.*

- **Class-first composition** — Every visible thing is a named class that `can CanvasDraw`
- **Declarative scenes** — `scene:` says what is on the canvas; the runtime decides when each actor draws
- **State-driven** — Redraws reflect state and fields; no manual invalidation
- **Asset-driven authoring** — Assets declared once in `assets:`, reused everywhere
- **Frame-rate independent** — All animation uses delta time. *Delta time (`dt`)* is the time since the previous frame, in seconds; `onFrame(number dt)` receives it.
- **No boilerplate** — A minimal canvas scene is one class and a two-line `scene:` block

### When to Use Canvas

| Use Canvas For | Use UI For |
|---------------------|-----------------|
| Games and interactive simulations | Forms, inputs, buttons |
| Custom data visualizations | Navigation, menus |
| Particle effects and animations | Text editing, accessibility |
| Physics simulations | Layout and responsive design |
| Sprite-based content | Standard web controls |
| Audio-reactive visuals | SEO-critical content |

### Library Scope

**A file uses canvas through its `libraries:` line; the plugin also owns `app/canvas/` and its subfolders.** `plugin.toml [paths]` lists the folders (`app/canvas`, `app/canvas/scenes`, ...), and a project file there needs no `libraries:` entry (`implicit_import = true`). A `canvasScene:` elsewhere compiles with the warning "canvasScene: blocks should be in app/canvas/". A single-file program names the library:

```clean
libraries: canvas
```

```text
myapp/
├── app/
│   ├── canvas/               // frame.canvas
│   │   └── scenes/
│   │       ├── GameScene.cln
│   │       └── MenuScene.cln
│   ├── ui/                   // frame.ui
│   └── data/                 // frame.data
```

**A scene's actor classes are declared in the scene file**, inside its `canvasScene:` block. Each scene file compiles to its own module (`cln compile app/canvas/scenes/Menu.cln -o public/Menu.wasm`).

> **Not ported (class D):** the new library architecture — `clean.toml [folders]` scope and actor files shared between the scenes of `app/canvas/` — is not ported; old keeps the plugin's `[paths]` and the `libraries:` line, and a scene declares its own actors. Gap CNV-02.

---

## 24. Integration with ui

**A scene draws into an HTML `<canvas>` element whose `id` it names.**

```html
<!-- app/ui/pages/game.html -->
<canvas id="game" width="800" height="600" data-scene="/public/GameScene.wasm"></canvas>
```

```clean
// app/canvas/scenes/GameScene.cln
canvasScene: width=800 height=600 id="game"
```

**The scene's `id` must match the HTML `<canvas id="...">` exactly** (case-sensitive). The page also names the scene's compiled module with `data-scene=`; frame.ui then adds the two runtime scripts (`/frame-canvas-bridge.js`, `/frame-canvas.js`) to the page and starts the scene. The page has no `<script>` of its own.

---

## 26. Performance Guidelines

**Keep each frame cheap: few draw calls, no per-frame setup, and shared resources declared once.**

1. **Use a dedicated `Background` actor for `canvas.clear`** — call it exactly once per frame on the lowest render layer.
2. **Use render layers** — Assigning actors to named render layers (`layers:`) avoids sorting by depth every frame.
3. **Pool particles** — Declare `particles` emitters at scene level; the runtime reuses particle slots.
4. **Use `animSprite`** — Instead of manual frame counters in `onFrame`.
5. **Save and restore around every transform block** — Never leave transforms active between actor draws. The runtime also wraps every actor's `draw()` in a save / restore.
6. **Pause timelines when offscreen** — In `onPause`, pause expensive timelines explicitly.
7. **Define gradients once** — Gradients are defined at scene level, not inside `draw()`.
8. **Minimize shadow and blur blocks** — These trigger compositing passes that are expensive on mobile.
9. **Use `collision.*` functions sparingly** — Batch collision checks and early-exit when objects are clearly distant.
10. **Keep draw calls under ~500 per frame** — Each `canvas.*` call crosses the WASM-to-host bridge.
11. **Prefer composition over deep actor trees** — Nested `canvas.render` calls are cheap, but ten levels of nesting add up. Flatten where practical.

---

## 28. Future: canvas3d

**3D will be a separate sibling library; these names are reserved so 2D does not take them.**

Canvas 3D will ship as a **sibling library**, not an evolution of canvas 2D. **A 2D actor cannot be used in a 3D scene, and a 3D actor cannot be used in a 2D scene.**

### 28.1 Reserved Names

**These names are reserved for the future 3D library.** In a scene, `canvas3d.*`, `Canvas3DDraw` and `camera3D` are the compile error `FRAME-CANVAS-E417` ("reserved for the future 3D library"); `canvasScene3D:` is a block no library handles.

| Reserved | Future meaning |
|----------|----------------|
| `canvas3d.*` | 3D drawing primitive namespace (`canvas3d.box`, `canvas3d.sphere`, `canvas3d.mesh`, …) |
| `Canvas3DDraw` | Capability claimed by 3D actor classes |
| `canvasScene3D:` | Top-level scene declaration for 3D scenes |
| `camera3D:` | 3D camera declaration |
| `light "..."`, `material "..."`, `shader "..."` | Scene-level light, material and shader declarations |
| `mesh "..."`, `texture "..."`, `skybox "..."`, `hdri "..."` (in `assets:`) | 3D assets |
| `axis="x"`, `axis="y"` | Additional legal values on `canvas.rotate` |

### 28.2 What Carries Over Conceptually

Actor classes (`can Canvas3DDraw` mirrors `can CanvasDraw`, same hooks), the `scene:` composition tree, assets, scene-level `state:`, tweens, timelines, `animState`, particles, the input model, scene management and `init:` will keep their names, semantics and shape.

### 28.3 What Does Not Carry Over

All `canvas.*` primitives, the 2D effects (`canvas.shadow`, `canvas.blur`, `canvas.blend`, `canvas.glow`, `canvas.alpha`), `canvas.ellipse`, the camera's `zoom`, `layers:` z-order compositing, `gradient` fills, `canvas.clip` and `animSprite` are 2D-only.

### 28.4 Constraints on Canvas 2D That This Section Justifies

- **[Coordinate Attribute Convention](drawing.md#coordinate-attribute-convention)** — every coordinate is a named attribute, never positional or packed, and `z` appears only on `layer` declarations. An unknown attribute is a compile error (`FRAME-CANVAS-E705`).
- **`axis=` on `canvas.rotate` ([Drawing §10.2](drawing.md#102-translate-rotate-scale))** — the only legal value in 2D is `"z"`; any other value is `FRAME-CANVAS-E711`.
