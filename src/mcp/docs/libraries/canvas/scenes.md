# Canvas — Scenes

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/scenes.md` (working specs copied 2026-12-04)
**Audience:** Authors of canvas scenes.
**Scope:** Actor classes, the `canvasScene:` file, the `scene:` block, shared state, assets, layers and moving between scenes.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 2. The `CanvasDraw` Capability

**A class must claim `CanvasDraw` to be placed in a `scene:` block.** It is the only capability canvas defines.

```clean
can CanvasDraw:
	void draw()

	// Optional — a class implements only the hooks it needs:
	void onFrame(number dt)
	void onPointerDown(number x, number y)
	void onPointerMove(number x, number y)
	void onPointerUp(number x, number y)
	void onKeyDown(string key)
	void onKeyUp(string key)
	void onExit()
	void onPause()
	void onResume()
```

The plugin declares the capability with `draw()` as its one required method; the hooks are written as public methods with exactly these parameter types (another signature is `FRAME-CANVAS-E803`).

- `draw()` is the only required method (a class that can CanvasDraw without one is `FRAME-CANVAS-E804`). It runs once per frame, in the actor's local coordinate space.
- All other methods are optional. A class implements only the hooks it needs; the runtime skips the rest.
- `onFrame(number dt)` receives the frame delta in seconds and is where per-frame state updates belong. `dt` is a `number` of seconds.
- **Input hooks (`onPointerDown`, `onKeyDown`, …) are delivered to every actor that implements them**, scene instances and their composed children alike (§3). A pointer hook receives the position relative to the actor's origin — the placement it was last drawn at — so an actor tests whether the point is on it itself (`x * x + y * y < radius * radius`). With a `camera:`, the position is first turned into scene units.
- Lifecycle hooks (`onExit`, `onPause`, `onResume`) fire on the entire scene and are delivered to every actor that implements them.

**Hooks run in a fixed order each frame:** every instance's `onFrame` in `scene:` order (children after their parent), then the `animState` transitions, then the camera, then every actor's `draw()` layer by layer.

`CanvasDraw` is a normal Clean capability ([Classes](../../language/types/classes.md)). Inheritance applies: `class Boss is Enemy` is an actor when `Enemy` is, and inherits its hooks.

---

## 3. Actor Classes

**A canvas actor is any class that claims `can CanvasDraw`.** It uses standard Clean class syntax ([Classes](../../language/types/classes.md)): fields (private by default, public under `public:`), an optional constructor, methods in a `functions:` block.

```clean
class Planet can CanvasDraw
	public:
		number radius = 40.0
		string color = "#3b82f6"
	number rotation = 0.0

	functions:
		public:
			void draw()
				canvas.rotate angle=rotation
				canvas.circle radius=radius color=color
				canvas.circle radius=radius * 0.6 color="rgba(255,255,255,0.15)"

			void onFrame(number dt)
				rotation = rotation + 30.0 * dt

			void onPointerDown(number x, number y)
				if x * x + y * y < radius * radius
					color = "#e94560"
```

**Rules:**

- **A scene's classes are declared in the scene file**, inside `canvasScene:` after `state:` ([Canvas — Library Scope](README.md#library-scope)). A class's parent is declared there too.
- Fields under `public:` may be set at instance-creation time in the `scene:` block; private fields may not (`FRAME-CANVAS-E809`).
- A class instantiated in `scene:` is built with no arguments: its constructor takes none (`FRAME-CANVAS-E807`), or, without a written constructor, every field has a starting value (the automatic constructor). The library builds the instance, then sets each field the instance declaration names (§5).
- `draw()` draws in the actor's **local coordinate space** — the origin `(0, 0)` is the actor's placement point in the scene. Absolute positioning is the scene's job (§5).
- Fields are per-instance. Two `Planet` instances in the same scene have independent `radius`, `color`, `rotation`.
- Standard class features apply: inheritance (`class Boss is Enemy`), more capabilities (`can CanvasDraw, Compare`), method overriding, private methods. Fields and methods are used by plain name; there is no `this`.
- A method's parameters are written `type name` without default values (`FRAME-CANVAS-E802`); `always:` blocks are not supported in a canvas class (`FRAME-CANVAS-E801`).

### Composing Actors

**An actor's `draw()` may draw other actors as its children with `canvas.render`.**

```clean
class SolarSystem can CanvasDraw
	Planet sun = Planet()
	Planet earth = Planet()
	Planet mars = Planet()

	constructor()
		sun.radius = 60.0
		sun.color = "#feca57"
		earth.radius = 25.0
		mars.radius = 18.0
		mars.color = "#e94560"

	functions:
		public:
			void draw()
				canvas.render sun at x=0 y=0
				canvas.render earth at x=150 y=0
				canvas.render mars at x=240 y=0
```

`canvas.render <actor> at x=<n> y=<n>` calls the child's `draw()` inside a transform that moves the origin to the given offset. The child's coordinate space is local to that offset.

**The child's `onFrame` and input hooks still fire, once per frame, at the scene level:** a field whose type is an actor class (or a `list` of one) is a child, and the parent passes every hook on to it after its own. A child's pointer position is relative to where it was last drawn.

---

## 4. Scene Declaration (`canvasScene:`)

**Every canvas file has exactly one `canvasScene:` block.** A second one in the same compilation is `FRAME-CANVAS-E411`.

### Syntax

```clean
canvasScene: width=800 height=600 fps=60 id="main"
```

### Attributes

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `width` | integer | 800 | Canvas width in pixels |
| `height` | integer | 600 | Canvas height in pixels |
| `fps` | integer | 60 | Target frame rate |
| `id` | string | `"canvas"` | Canvas element identifier for HTML binding |

The attributes are `name=value` pairs separated by blanks; `width`, `height` and `fps` take an integer literal or a variable name, `id` a string literal. Anything else in the header is `FRAME-CANVAS-E412`. **There is no `background=`:** a `Background` actor draws the background (`FRAME-CANVAS-E412` names it).

> **Decided:** the default `id` is `"canvas"` (old kept; a leading `_` would clash with the naming rule of batch 1, 2.6) (decision Group 1, CNV-06).

### Scene Body

**Only the declarations below are legal in a `canvasScene:` body, and they appear in this order** (another line, or one out of order, is `FRAME-CANVAS-E410`).

1. `state:` — scene-level shared variables
2. Class declarations (`class <Name> can CanvasDraw ...`, and helper classes)
3. `assets:` — asset preloading declarations
4. `layers:` — named render layer declarations
5. `animSprite ...` — animated sprite clip definitions
6. `particles ...` — particle emitter definitions
7. `tween ...` — named tween definitions
8. `timeline ...` — named timeline definitions
9. `animState ...` — animation state machine definitions
10. `path ...` — named path definitions
11. `gradient ...` — named gradient definitions
12. `customEase ...` — custom cubic bezier easing declarations
13. `camera:` — camera/viewport configuration
14. `init:` — one-time scene initialization logic
15. `scene:` — instance composition tree (**required, appears exactly once, always last**; without it `FRAME-CANVAS-E414`)

**There is no top-level `draw:`, `onFrame:` or input handler** (`FRAME-CANVAS-E413`, which names the actor form; `cln migrate --rule canvas-scene` rewrites a scene written that way). All per-frame drawing and updates live on actor classes.

### Minimal Example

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

### Full-Feature Example

```clean
libraries: canvas

canvasScene: width=800 height=600 fps=60 id="game"

	state:
		integer score = 0

	class Background can CanvasDraw
		public:
			string color = "#0f0e17"

		functions:
			public:
				void draw()
					canvas.clear color=color

	class Player can CanvasDraw
		public:
			number x = 100.0
			number y = 400.0

		functions:
			public:
				void onFrame(number dt)
					x = x + 60.0 * dt

				void draw()
					canvas.sprite "hero" x=x y=y clip=0

	class ScoreBoard can CanvasDraw
		functions:
			public:
				void draw()
					canvas.text value="Score: {score}" x=10 y=30 size=20 color="white"

	assets:
		spritesheet "hero" src="sprites/hero.png" frameWidth=48 frameHeight=64
		sound "jump" src="sounds/jump.wav"
		music "theme" src="music/theme.mp3"

	layers:
		layer "background" z=0
		layer "characters" z=20
		layer "hud" z=100

	init:
		audio.music.play "theme" loop=true volume=0.6

	scene:
		on layer "background":
			Background color="#0f0e17"
		on layer "characters":
			Player x=100 y=400
		on layer "hud":
			ScoreBoard
```

### Scene Lifecycle Hooks

**Three optional lifecycle events fire around scene transitions.** They are delivered to every actor in the scene that implements the corresponding method (`onExit()`, `onPause()`, `onResume()`).

```clean
class MusicPlayer can CanvasDraw
	functions:
		public:
			void draw()
				return

			void onExit()
				audio.music.fadeOut "theme" duration=0.5

			void onPause()
				audio.music.pause "theme"

			void onResume()
				audio.music.resume "theme"
```

`onExit` runs when the scene ends (`scene.change`, `scene.changeTo`, `scene.pop`), `onPause` when `scene.push` covers it or the tab is hidden, `onResume` when it is on top again.

**Scene-level `init:` runs once when the scene mounts, before any actor draws** and after the instances of `scene:` are built. It may not draw (`CANVAS001`).

---

## 5. The `scene:` Block — Instance Composition

**`scene:` is the only place where a scene's actors are created.** It is the tree of actor instances the runtime draws each frame.

### Instance Declaration Syntax

```text
<ClassName> [as "<name>"] <field-attr>* [at x=<n> y=<n>]
```

- `<ClassName>` — an actor class of the scene (another name is `FRAME-CANVAS-E805`)
- `as "<name>"` — optional; names the instance so tweens, timelines, `animState` conditions and the camera can use it as `<name>.<field>`. The name is a plain name (letters and digits), unique among the scene's names (`FRAME-CANVAS-E806`).
- `<field-attr>` — `<field>=<value>` for a `public:` field of the class, set after its constructor runs
- `at x= y=` — optional; the actor's placement in scene coordinates, default `x=0 y=0`. The values are read every frame, so they may name state.

### Examples

```clean
scene:
	Background color="#0f0e17"

	Planet radius=40 color="#3b82f6" at x=200 y=300
	Planet radius=60 color="#e94560" at x=500 y=300
	Planet radius=25 color="#feca57" at x=650 y=200

	Player as "hero" x=400 y=500

	ScoreBoard at x=10 y=30
```

**Field attributes and placement are different things.** In `Player as "hero" x=400 y=500`, `x` and `y` come before any `at`. They set the `public:` fields `x` and `y` of the `Player` instance. They do not place it: the instance stays at the default placement `x=0 y=0`. Placement is written only with `at x= y=`.

### Layer Scoping

**Instances inside `on layer "<name>":` are drawn on that layer.**

```clean
scene:
	on layer "background":
		Background color="#0f0e17"
		Stars count=200
	on layer "characters":
		Player x=100 y=400
		Enemy at x=600 y=200
	on layer "hud":
		ScoreBoard
		HealthBar
```

**A layer must be declared in the scene's `layers:` block** (`FRAME-CANVAS-E808`). Instances outside any `on layer "..."` scope render on the default (unnamed) layer, z=0. `on layer` is written only in `scene:` (inside a method it is `FRAME-CANVAS-E715`).

### Draw Order

**Actors draw layer by layer in ascending `z`, and in declaration order within a layer.** Layers are composited in the `z` order given in `layers:` (a `z` that is not an integer literal counts as 0). So a `Background` that runs `canvas.clear` on the lowest layer never wipes what a higher layer drew.

### Named Instances

**An instance declared with `as "<name>"` can be referenced from scene-level `tween`, `timeline` and `animState` blocks and from the camera.**

```clean
tween "shakeHero":
	hero.x from=400 to=410
	duration = 0.05
	repeat = 6
	yoyo = true

init:
	play tween "shakeHero"

scene:
	Player as "hero" at x=400 y=500
```

**Instances without `as "..."` are anonymous and cannot be referenced from outside.** A named instance's public fields are read and written by plain path (`hero.x`) in actor methods and `init:` too.

---

## 6. Scene-Level Shared State (`state:`)

**Variables in the scene-level `state:` block are shared by every actor in the scene.** Any actor may read or write them. Each line is `type name = value` (a missing starting value is `FRAME-CANVAS-E418`), of any type.

```clean
state:
	integer score = 0
	boolean gameOver = false
	string difficulty = "normal"
```

Actors use scene state directly by name:

```clean
class Enemy can CanvasDraw
	number x = 0.0

	functions:
		public:
			void onFrame(number dt)
				if gameOver
					return
				x = x + 40.0 * dt

			void draw()
				if difficulty == "hard"
					canvas.rect x=x y=0 width=20 height=20 color="#e94560"
				else
					canvas.rect x=x y=0 width=20 height=20 color="#3b82f6"
```

The scene's `state:` is module state of the scene's file ([State](../../language/state.md)). A number that a tween, timeline or `animate` drives is also kept in the runtime's store by name; the plugin reads it back before the actors run each frame and writes it after ([Animation §13](animation.md#13-tween-system)).

Use scene-level `state:` for values that several actors use (score, game phase, shared timers). Use per-actor fields for values one actor owns (its health, position, velocity).

---

## 7. Asset Preloading (`assets:`)

**The `assets:` block declares all media the scene uses, and every asset is loaded before the first frame.** The block is processed before `init:` runs.

Assets are declared once and referenced by name from any actor's `draw()` method. **Every asset kind is written `<kind> "<name>" src="<path>"`, and `src` is relative to `public/` for every kind.** An unknown kind is `FRAME-CANVAS-E501`.

#### `image`

```clean
assets:
	image "logo" src="images/logo.png"
	image "background" src="images/bg.jpg"
```

#### `spritesheet`

```clean
assets:
	spritesheet "hero" src="sprites/hero.png" frameWidth=48 frameHeight=64
	spritesheet "tiles" src="sprites/tiles.png" frameWidth=32 frameHeight=32
```

| Attribute | Type | Description |
|-----------|------|-------------|
| `src` | string | Path relative to `public/` |
| `frameWidth` | integer | Width of each frame in pixels (default 32) |
| `frameHeight` | integer | Height of each frame in pixels (default 32) |

#### `sound`, `music`, `font`

```clean
assets:
	sound "jump" src="sounds/jump.wav"
	music "theme" src="music/theme.mp3"
	font "title" src="fonts/BebasNeue.ttf"
```

---

## 8. Layers (`layers:`)

**`layers:` declares the scene's named render layers, which are composited in `z` order.**

```clean
layers:
	layer "background" z=0
	layer "characters" z=20
	layer "hud" z=100
```

Actors are placed on a layer in the `scene:` block with `on layer "name":` ([§5 Layer Scoping](#layer-scoping)). Layer names are case-sensitive.

---

## 23. Scene Management

**Each scene is its own `canvasScene:` file, and the `scene.*` commands move between them.** A scene `"Name"` is the module `Name.wasm` next to the first scene's module. Scene management commands are called from actor methods, `init:` or timeline `onComplete:` blocks; the change happens after the current frame or handler returns.

```clean
// Replace current scene entirely (destroys old scene state)
scene.change "GameScene"

// Overlay a new scene on top (old scene keeps running in background)
scene.push "PauseMenu"

// Remove top scene, return to the one below
scene.pop

// Animated transitions
scene.changeTo "GameOver" transition="fadeOut" duration=0.5
scene.changeTo "MainMenu" transition="slideLeft" duration=0.4
```

**`transition=` sets how the old scene gives way to the new one.** The default is `"none"`.

| Value | Effect |
|---|---|
| `"none"` | The new scene replaces the old one at once |
| `"fadeOut"` | The old scene fades to black, then the new one fades in |
| `"slideLeft"` | The new scene pushes the old one out to the left |
| `"slideRight"` | The new scene pushes the old one out to the right |
| `"slideUp"` | The new scene pushes the old one out upwards |
| `"slideDown"` | The new scene pushes the old one out downwards |

**`duration=` is a number of seconds.** The default is `0.3`.

**An unknown literal `transition=` value is the build error `CANVAS004` (`UnknownTransition`).**

> **Decided:** times are numbers of seconds — `duration` values (`500ms`) are not ported (batch 1 Group 3, gap CNV-27). A duration literal in a scene is the compile error `FRAME-CANVAS-E415`, which shows the number of seconds to write.

### Passing Data Between Scenes

**`scene.set` stores a value under a name; `scene.get` reads it in the next scene.**

```clean
// In the departing scene (from an actor method)
scene.set "level" value=3
scene.set "score" value=finalScore
scene.changeTo "GameOver" transition="fadeOut" duration=0.5

// In the receiving scene — read values in init:
init:
	integer level = scene.get "level"
	integer receivedScore = scene.get "score"
```

**The value has the type of the variable that receives it.** `scene.set` stores the value as text; `scene.get` converts it to the declared type of the receiving variable (`integer`, `number`, `boolean` — `"true"` — or `string`). A key that was never set reads as `0`, `0.0`, `false` or `""`. Values are dropped once the next scene's `init:` has run.

### Sharing State with the HTML Page Layer

**`page.set` and `page.get` share values with the page's `ui` code.**

```clean
page.set "score" value=finalScore
integer currentScore = page.get "score"
```

> **Not ported (class D):** new keeps these values as module state of the component; old stores them through the bridge functions `_page_set` / `_page_get` in frame.ui's page store. Gap CNV-13.
