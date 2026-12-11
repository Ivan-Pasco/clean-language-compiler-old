# Canvas — Animation

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/animation.md` (working specs copied 2026-12-04)
**Audience:** Authors of canvas scenes.
**Scope:** Tweens, timelines, animation state machines, path animation, particles and easing.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 13. Tween System

**A tween moves a value from one number to another over time.** The value is a `number` or `integer` scene `state:` variable or a public number field of a named instance (`hero.x`, [Scenes §5](scenes.md#named-instances)); anything else is `FRAME-CANVAS-E810`.

**The runtime computes the animation and keeps the value in its store under its name.** Before the actors run each frame (and before an input hook or a timeline's `onComplete:`), the plugin reads every animated value back from the store; after them it writes the values back, so an actor's own change to the value is kept until a tween drives it again.

### 13.1 Named Tween Declaration

**Tweens are declared at scene level and started from `init:` or from actor methods.** Each line `<value> [from=] to=` names one value; the other lines are the settings.

```clean
tween "slideIn":
	panelX from=-400 to=0
	duration = 0.5
	ease = "cubicOut"

tween "popIn":
	ballRadius from=0 to=40
	duration = 0.8
	ease = "elasticOut"
	delay = 0.2

tween "loop":
	starAngle from=0 to=360
	duration = 4
	ease = "linear"
	repeat = -1        // -1 = loop forever

tween "yoyo":
	pulseRadius from=20 to=40
	duration = 0.6
	ease = "sineInOut"
	repeat = -1
	yoyo = true        // reverse on alternate cycles
```

### Named Tween Attributes

**Times are numbers of seconds**, here and everywhere in canvas: `duration`, `delay`, `stagger=`, the timeline's `at`, `overlap=` and `gap=`, and `seek … to=`. A duration literal (`500ms`) is `FRAME-CANVAS-E415`.

> **Decided:** times are numbers of seconds; `duration` values are not ported (batch 1 Group 3, gap CNV-27).

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `from` | number | current value | Starting value |
| `to` | number | — | Target value |
| `duration` | number | 0.5 | Seconds the tween runs |
| `ease` | string | `"linear"` | Easing function name ([§22](#22-easing-functions)) |
| `delay` | number | 0 | Seconds to wait before the tween starts |
| `repeat` | integer | 0 | `0` = play once, `N` = N extra repeats, `-1` = loop forever |
| `yoyo` | boolean | false | Reverse on even repeats |

### 13.2 Triggering Named Tweens

**Four commands start, stop, pause and resume a named tween.** An undeclared name is `FRAME-CANVAS-E419`.

```clean
init:
	play tween "slideIn"

class Controller can CanvasDraw
	functions:
		public:
			void draw()
				return

			void onKeyDown(string key)
				if key == "Space"
					pause tween "slideIn"
				if key == "r"
					stop tween "slideIn"
					play tween "slideIn"
```

| Command | Description |
|---------|-------------|
| `play tween "name"` | Start the tween from its `from` value |
| `stop tween "name"` | Stop it |
| `pause tween "name"` | Pause at current position |
| `resume tween "name"` | Resume a paused tween |

### 13.3 Inline Animate

**`animate` runs a one-off tween without declaring it.** It takes `from`, `to` and `duration` (both required, `FRAME-CANVAS-E745`) and `ease`. The value is a number field of the method's own class — each instance animates its own — or a scene state variable or named instance field.

```clean
class Button can CanvasDraw
	number scale = 1.0
	number alpha = 1.0

	functions:
		public:
			void onPointerDown(number x, number y)
				animate scale from=1.0 to=1.1 duration=0.1 ease="easeOut"
				animate alpha from=1.0 to=0.7 duration=0.1

			void draw()
				canvas.alpha value=alpha:
					canvas.rect x=0 y=0 width=120 * scale height=40 color="#3b82f6"
```

### 13.4 `together` and `stagger`

**`together:` starts several tweens at once; `together stagger=<s>:` starts them one after another, `s` seconds apart.** It is written wherever tweens start — `init:`, actor methods — and as a timeline step. It holds `play tween "name"` lines (anything else is `FRAME-CANVAS-E747`).

```clean
together:
	play tween "slideX"
	play tween "fadeIn"

together stagger=0.1:
	play tween "item1Alpha"
	play tween "item2Alpha"
	play tween "item3Alpha"
```

---

## 14. Timeline System

**A timeline runs several animations on a schedule.**

### 14.1 Timeline Syntax

**Each block of a timeline starts at a fixed time (`at`) or relative to the previous block (`after`).** A step holds `animate` lines and `play tween "name"` lines; `together [stagger=]:` is a step of its own.

```clean
timeline "intro":
	at 0:
		animate logoX to=400 duration=0.9 ease="elasticOut"
		animate logoAlpha to=1.0 duration=0.4 ease="easeIn"
	at 0.5:
		animate subtitleAlpha to=1.0 duration=0.5
	after:
		animate btn1Alpha to=1.0 duration=0.3 ease="easeOut"
	after overlap=0.1:
		animate btn2Alpha to=1.0 duration=0.3 ease="easeOut"
	after gap=0.1:
		play tween "btn3In"
	onComplete:
		ready = true
		audio.play "ding"
```

### Timeline Timing Keywords

| Keyword | Description |
|---------|-------------|
| `at <seconds>:` | Absolute time within the timeline |
| `after:` | Immediately after the previous `at` or `after` block ends |
| `after overlap=<s>:` | Start `s` seconds before the previous block ends |
| `after gap=<s>:` | Start `s` seconds after the previous block ends |
| `together [stagger=<s>]:` | The block's `play tween` lines start together (or staggered) |
| `onComplete:` | Body executes when the timeline reaches its end. It may hold any statement: write `state:` variables, play sound, change scene |

An unknown step is `FRAME-CANVAS-E621`; a line in a step other than `animate` or `play tween` is `FRAME-CANVAS-E622` (a bare `tween "name"` line is `FRAME-CANVAS-E825`).

### 14.2 Triggering Timelines

**Timelines use the same commands as tweens, plus `seek … to=` to jump to a point in the timeline.**

```clean
init:
	play timeline "intro"

class MenuController can CanvasDraw
	functions:
		public:
			void draw()
				return

			void onKeyDown(string key)
				if key == "Space"
					pause timeline "intro"
				if key == "c"
					resume timeline "intro"
				if key == "r"
					stop timeline "intro"
					play timeline "intro"
				if key == "f"
					seek timeline "intro" to=2
```

### 14.3 Timeline Callbacks

The `onComplete:` callback is described with the timing keywords in [§14.1](#timeline-timing-keywords).

### 14.4 Complete Timeline Example

**A timeline writes scene `state:` variables, and actors draw from them.**

```clean
libraries: canvas

canvasScene: width=800 height=500

	state:
		number logoX = -400.0
		number logoAlpha = 0.0
		number dividerW = 0.0
		boolean ready = false

	class Title can CanvasDraw
		functions:
			public:
				void draw()
					canvas.alpha value=logoAlpha:
						canvas.text value="SPACE VOYAGE" x=logoX y=160 size=52 color="white" align="center"

	class Divider can CanvasDraw
		functions:
			public:
				void draw()
					canvas.rect x=400.0 - dividerW * 0.5 y=220 width=dividerW height=2 color="#3b82f6"

	timeline "mainMenu":
		at 0:
			animate logoX to=400 duration=0.9 ease="elasticOut"
			animate logoAlpha to=1.0 duration=0.4 ease="easeIn"
		after:
			animate dividerW to=600 duration=0.5 ease="cubicOut"
		onComplete:
			ready = true

	init:
		play timeline "mainMenu"

	scene:
		Title
		Divider
```

---

## 15. Animation State Machine (`animState`)

**An `animState` switches between named animation states when conditions become true.** Each condition is a boolean expression on scene state or named instance fields, evaluated every frame.

### State Machine Syntax

```clean
animState "playerFSM":
	state "idle":
		play animSprite "heroIdle"

	state "walk":
		play animSprite "heroWalk"

	state "jump":
		play animSprite "heroJump"
		onComplete "fall"    // transition when current animSprite completes a full cycle

	state "fall":
		play animSprite "heroFall"

	transitions:
		"idle" to "walk" when speedX > 20
		"walk" to "idle" when speedX < 5
		"idle" to "jump" when jumping
		"walk" to "jump" when jumping
		"jump" to "fall" when velocityY > 0
		"fall" to "idle" when grounded and speedX < 5

	initial = "idle"
```

### State Machine Rules

- The state machine is started with `start animState "name"` in `init:` (or from an actor method).
- Transitions in the `transitions:` block are evaluated every frame, after the actors' `onFrame`, in declaration order.
- The first matching transition fires; only one transition fires per frame.
- `onComplete "stateName"` fires when the active `animSprite` finishes a full cycle (`loop = false` sprites only). The same is written in `transitions:` as `"jump" onComplete "fall"`.
- State names are strings; they must match a declared `state "..."` block exactly.
- `initial = "stateName"` sets the starting state.
- A transition is written `"from" to "to" when <condition>`; the arrow form `->` is `FRAME-CANVAS-E824`.

### Supported Transition Conditions

**A condition is any boolean expression**: a boolean variable, a comparison, or comparisons joined with `and`, `or` and `not`. The type checker checks it like any `if` condition.

| Syntax | Meaning |
|--------|---------|
| `when variableName` | True when the boolean variable is `true` |
| `when variable > value` | Numeric comparison |
| `when hero.vy > 0` | A named instance's public field |
| `when jumping and speedX > 1.0` | Several conditions |

> **Decided:** a condition is any boolean expression, not only one variable or one comparison (old kept; decision Group 1, CNV-33).

### Triggering and Querying

**`animState.current` returns the active state's name; `animState.force … to=` switches to a state at once.**

```clean
init:
	start animState "playerFSM"

class Hero can CanvasDraw
	number footstepTimer = 0.0

	functions:
		public:
			void onFrame(number dt)
				string currentState = animState.current "playerFSM"
				if currentState == "walk"
					footstepTimer = footstepTimer + dt

			void onPointerDown(number x, number y)
				animState.force "playerFSM" to="hurt"

			void draw()
				canvas.sprite "hero" x=0 y=0 state="playerFSM"
```

---

## 16. Path Animation

**A `path` block defines a curve, and a tween can move two values along it.** Curves are Bézier curves: smooth curves shaped by control points (`cp…`).

### Defining a Path

```clean
path "figure8":
	moveTo x=100 y=300
	curveTo x=400 y=300 cp1x=100 cp1y=100 cp2x=400 cp2y=100
	curveTo x=700 y=300 cp1x=400 cp1y=500 cp2x=700 cp2y=500
	curveTo x=400 y=300 cp1x=700 cp1y=100 cp2x=400 cp2y=100
	curveTo x=100 y=300 cp1x=400 cp1y=500 cp2x=100 cp2y=500
	closed = true
```

### Path Command Attributes

**Each line of a `path` block is one command** (another line is `FRAME-CANVAS-E730`).

| Command | Attributes | Description |
|---------|-----------|-------------|
| `moveTo` | `x`, `y` | Move to starting point |
| `lineTo` | `x`, `y` | Straight line segment |
| `curveTo` | `cp1x`, `cp1y`, `cp2x`, `cp2y`, `x`, `y` | Cubic bezier segment |
| `quadTo` | `cpX`, `cpY`, `x`, `y` | Quadratic bezier segment |
| `arcTo` | `x`, `y`, `radius`, `startAngle`, `endAngle` | Arc of the circle centred on `x`, `y`, from `startAngle` to `endAngle` (degrees, clockwise from the +x axis; default 0 to 360) |
| `closed` | `= true/false` | Close path back to start |

A `curveTo` without `cp1x` (the old quadratic form) and `closePath` are `FRAME-CANVAS-E822`.

**`arcTo` draws arcs and pie slices**, the basic shapes of charts:

```clean
path "slice":
	moveTo x=100 y=100
	arcTo x=100 y=100 radius=80 startAngle=0 endAngle=120
	closed = true
```

> **Decided:** `arcTo` (angles in degrees, like every other angle) is a `path` command, and there is no immediate path API (`canvas.beginPath`, `canvas.moveTo`, … are `FRAME-CANVAS-E700`) — a shape is declared once as a `path` and drawn with `canvas.drawPath` (decision Group 1, CNV-26, third way).

### Animating Along a Path

```clean
tween "orbitShip":
	along = "figure8"
	shipX to=0
	shipY to=0
	duration = 4
	ease = "linear"
	orient = shipAngle    // auto-rotate shipAngle to face direction of travel
	repeat = -1
```

**When `along` is set, the X and Y values take their positions from the path.** In the example they are `shipX` and `shipY`. The `to=` on each value line is ignored; the path position drives the value.

**The first value line is X, the second is Y.** Exactly two value lines are required, and the path must be declared in the scene (`FRAME-CANVAS-E821`).

**`orient = <variable>` names an angle value the tween also writes.** In the example it is `shipAngle`: the tween turns it to face the direction of travel. It must be a number state variable or named instance field. The angle is in degrees, like a sprite's `rotation`, with 0 facing right. `orient = true` is `FRAME-CANVAS-E821`.

### Drawing a Path as a Visible Line

**`canvas.drawPath` strokes a named path inside `draw()`.**

```clean
class PathVisualizer can CanvasDraw
	functions:
		public:
			void draw()
				canvas.drawPath "figure8" stroke=2 color="rgba(255,255,255,0.2)"
```

---

## 17. Particle Systems

**A `particles` block declares an emitter: where particles appear, how they start, how they change and which forces act on them.**

### Emitter Declaration

```clean
particles "confetti":
	emitter:
		rate = 80
		burst = 0
		shape = "point"

	lifetime = 1.5..3

	initial:
		speed = 150..400
		angle = -140..-40
		spin = -180..180
		size = 6..14
		color = ["#ff6b6b", "#feca57", "#48dbfb", "#ff9ff3", "#54a0ff"]

	overLifetime:
		size = 1.0 to 0.2
		alpha = 1.0 to 0.0

	forces:
		gravity = 300
		drag = 0.96

	shape = "circle"
```

**Two different keys are named `shape`.** `shape` inside `emitter:` is the spawn area ([Spawn Shape Values](#spawn-shape-values)); `shape` at the emitter's top level is how each particle is drawn: `"circle"` (default) or `"square"`.

**`lifetime` is how long each particle lives, a range of seconds `A..B`** (or one number).

**The `initial:` sub-block sets each particle's values when it is spawned.** (The same lines may also stand at the emitter's top level.) A range `A..B` gives the span a value is taken from; a list gives the choices. **Ranges and lists are picked at random**, per particle and per attribute.

| Attribute | Example | Description |
|-----------|---------|-------------|
| `speed` | `150..400` | Starting speed, in scene units per second |
| `angle` | `-140..-40` | Direction of travel, in degrees |
| `spin` | `-180..180` | Spin (rotation), in degrees per second; turns `"square"` particles |
| `size` | `6..14` | Starting size, in scene units |
| `radius` | `4` | Starting size as a radius (the size is twice it) |
| `color` | `["#ff6b6b", "#feca57"]` or `"#fff"` | Colors to choose from, or one color |

### `emitter:` Sub-block

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `rate` | number | 30 | Particles spawned per second (continuous mode) |
| `burst` | integer | 0 | Particles spawned on `emit` |
| `shape` | string | `"point"` | Spawn area shape |

### Spawn Shape Values

| `shape` value | Description |
|--------------|-------------|
| `"point"` | All particles spawn at the emit position |
| `"circle radius=50"` | Spawn anywhere inside a circle of radius 50 |
| `"rect w=200 h=10"` | Spawn anywhere inside a rectangle |

### `overLifetime:` Sub-block

**`overLifetime:` changes values from birth to death, each written `start to end`** (an arrow `->` is `FRAME-CANVAS-E823`).

| Attribute | Syntax | Description |
|-----------|--------|-------------|
| `size` | `1.0 to 0.2` | Size multiplier: 1.0 at birth, 0.2 at death |
| `alpha` | `1.0 to 0.0` | Opacity: 1.0 at birth, 0.0 at death |
| `speed` | `1.0 to 0.5` | Speed multiplier |
| `color` | `"#ffffff" to "#ff0000"` | Color, blended between two hex colors |

### `forces:` Sub-block

| Attribute | Type | Description |
|-----------|------|-------------|
| `gravity` | number | Downward acceleration, scene units per second² |
| `drag` | number | Velocity multiplier per frame (< 1.0 = friction) |
| `wind x=<n> y=<n>` | — | Constant directional force |
| `turbulence strength=<n> scale=<n>` | — | Random jitter force |
| `attractor x=<n> y=<n> strength=<n>` | — | Point attractor (negative strength repels) |

An unknown sub-block or attribute is `FRAME-CANVAS-E720` / `E721`.

### Triggering Emitters

**Emitters are started from actor methods (typically `onFrame` or an input hook) or from `init:`.** Particles are drawn by the runtime after the actors, in scene units under the camera.

```clean
class Fireworks can CanvasDraw
	functions:
		public:
			void draw()
				return

			void onPointerDown(number x, number y)
				emit particles "confetti" x=x y=y
```

| Command | Description |
|---------|-------------|
| `emit particles "name" x=<n> y=<n>` | One-time burst |
| `start particles "name" x=<n> y=<n>` | Continuous emitter |
| `stop particles "name"` | Stop continuous emitter |

---

## 22. Easing Functions

**An easing function shapes how a value moves over time.** Every easing function takes a normalized time `t` in the range `0.0..1.0`.

**An `ease = "<name>"` string names an easing function from the [Easing Reference](#easing-reference) without its `ease.` prefix, or a `customEase`.** For example, `ease = "cubicOut"` uses `ease.cubicOut`, and `ease = "snap"` uses `customEase "snap"`. **A literal name that is neither a built-in easing nor a `customEase` is the build error `CANVAS005` (`UnknownEase`)** — in tweens, `animate`, timeline steps and `camera.shake falloff=`.

```clean
tween "pop":
	ballRadius from=10 to=40
	duration = 0.8
	ease = "elasticOut"
```

**The `ease.*` functions can also be called directly** in a scene, for example in an actor's `onFrame()`; an unknown name is `CANVAS005`:

```clean
class Slider can CanvasDraw
	number timer = 0.0
	number totalDuration = 1.0
	number startX = 0.0
	number endX = 400.0
	number x = 0.0

	functions:
		public:
			void onFrame(number dt)
				timer = timer + dt
				number t = math.clamp(timer / totalDuration, 0.0, 1.0)
				number eased = ease.cubicInOut(t)
				x = startX + (endX - startX) * eased

			void draw()
				canvas.circle x=x y=0 radius=20 color="#3b82f6"
```

### Easing Reference

| Family | Functions |
|--------|-----------|
| Linear | `ease.linear` |
| Smooth | `ease.easeIn`, `ease.easeOut`, `ease.easeInOut` (the cubic curves) |
| Quad | `ease.quadIn`, `ease.quadOut`, `ease.quadInOut` |
| Cubic | `ease.cubicIn`, `ease.cubicOut`, `ease.cubicInOut` |
| Quart | `ease.quartIn`, `ease.quartOut`, `ease.quartInOut` |
| Quint | `ease.quintIn`, `ease.quintOut`, `ease.quintInOut` |
| Sine | `ease.sineIn`, `ease.sineOut`, `ease.sineInOut` |
| Expo | `ease.expoIn`, `ease.expoOut`, `ease.expoInOut` |
| Circ | `ease.circIn`, `ease.circOut`, `ease.circInOut` |
| Elastic | `ease.elasticIn`, `ease.elasticOut`, `ease.elasticInOut` |
| Bounce | `ease.bounceIn`, `ease.bounceOut`, `ease.bounceInOut` |
| Back | `ease.backIn`, `ease.backOut`, `ease.backInOut` |

### Custom Easing

**`customEase` defines a named easing curve from the two control points of a cubic Bézier curve.**

```clean
customEase "snap" x1=0.68 y1=-0.55 x2=0.265 y2=1.55

tween "popIn":
	btnScale from=0 to=1
	duration = 0.5
	ease = "snap"
```
