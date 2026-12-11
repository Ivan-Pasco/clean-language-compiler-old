# Canvas — Camera and Collision

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/camera-and-collision.md` (working specs copied 2026-12-04)
**Audience:** Game and visualization developers using `frame.canvas`.
**Scope:** The camera, camera shake and collision tests.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 20. Camera & Viewport

**The `camera:` block sets which part of the scene is on screen.** It is one of the declarations of a `canvasScene:` body, placed after `customEase` and before `init:` ([Scenes §4](scenes.md#scene-body)).

**The camera is computed by the browser runtime** from the values the module gives it each frame ([Host Interfaces](host-functions.md)).

**A camera is either placed at a fixed position or made to follow a value.** Both forms take the same `bounds*` fields and `zoom`.

**Scene units are the canvas coordinate space.** They are the same units as `x` and `y` in drawing. Screen pixels are the pixels of the canvas on screen; they differ from scene units when `zoom` is not 1.

**Camera fields.** These are all the fields of `camera:`, each written `name = value` (another line is `FRAME-CANVAS-E811`). Values may be expressions on scene state or named instance fields; `x`, `y`, `followX`, `followY` and a `zoom` that is not a literal are read every frame.

| Field | Default | Meaning |
|---|---|---|
| `x`, `y` | `0`, `0` | Static camera: the scene point shown at the centre of the screen |
| `followX`, `followY` | — | Auto-follow camera: the scene point shown at the centre of the screen (example: the player's position) |
| `zoom` | `1.0` | Above 1 zooms in, below 1 zooms out |
| `smoothing` | `1` | Auto-follow camera: 0 to 1, the share of the remaining distance covered each 1/60 s |
| `deadzoneWidth`, `deadzoneHeight` | `0` | Auto-follow camera: size of the dead zone, in screen pixels |
| `boundsX`, `boundsY`, `boundsWidth`, `boundsHeight` | none | Both: a rectangle, in scene units, the view never leaves |

**`smoothing` is adjusted for frame rate.** The share covered is defined per 1/60 s and scaled to the real frame time, so the camera moves at the same speed at any frame rate. `1` snaps to the target with no smoothing. `smoothing`, `deadzoneWidth` and `deadzoneHeight` apply only to a camera that follows (`FRAME-CANVAS-E811` otherwise).

**The dead zone is a rectangle centred on the screen.** The camera moves only when the target leaves it. With the default `0` the camera always follows.

**The view never shows anything outside the bounds.** If the view is larger than the bounds rectangle, the view is centred on it. The four `bounds*` fields are given together (`FRAME-CANVAS-E811`). When they are omitted there are no bounds.

**A static field and a follow field in one camera is the build error `CANVAS002` (`CameraModeConflict`).** A camera uses either `x`, `y` or `followX`, `followY`, never both.

**The camera moves what actors draw and where particles appear.** Pointer hooks receive positions in scene units ([Scenes §2](scenes.md#2-the-canvasdraw-capability)).

### Static Camera Position

**A static camera sits at `x`, `y`.** Its fields can take variables, as here:

```clean
camera:
	x = camX
	y = camY
	zoom = camZoom
	boundsX = 0
	boundsY = 0
	boundsWidth = 3200
	boundsHeight = 600
```

### Auto-Follow Camera

**An auto-follow camera tracks `followX`, `followY`.** `smoothing` and the dead zone tune how it moves:

```clean
camera:
	followX = hero.x
	followY = hero.y
	smoothing = 0.08
	deadzoneWidth = 200
	deadzoneHeight = 100
	boundsX = 0
	boundsY = 0
	boundsWidth = 4800
	boundsHeight = 800
	zoom = 1.0
```

**There are no camera commands besides `camera.shake`:** the camera follows the variables its fields read. `camera.setPosition` and `camera.setZoom` are `FRAME-CANVAS-E743`.

### Camera Shake

**`camera.shake` shakes the camera for a short time.** Trigger it from an actor method.

| Parameter | Required | Default | Meaning |
|---|---|---|---|
| `intensity` | yes | — | Maximum offset, in scene units (example: `8`) |
| `duration` | yes | — | How long the shake lasts, in seconds (example: `0.4`) |
| `falloff` | no | `"linear"` | How the shake dies away: any easing name ([Animation §22](animation.md#22-easing-functions)) |

Without `intensity` or `duration` it is `FRAME-CANVAS-E744`; an unknown `falloff` name is `CANVAS005`.

```clean
class Player can CanvasDraw
	functions:
		public:
			void onFrame(number dt)
				if tookDamage
					camera.shake intensity=8 duration=0.4 falloff="easeOut"
					tookDamage = false

			void draw()
				canvas.sprite "hero" x=0 y=0 state="playerFSM"
```

> **Decided:** times are numbers of seconds; `duration` values are not ported (batch 1 Group 3, gap CNV-27).

---

## 21. Collision Detection

**Collision functions test whether two shapes overlap.** They are computed by the browser runtime.

**Every function returns `1` (collision) or `0` (no collision), except `collision.rayCircle`, which returns a distance.**

**Call them from actor methods**, typically `onFrame`. Each attribute is named (missing ones are 0); a test may also stand inside a larger expression (`if collision.circles ... == 1`).

| Function | Attributes | Returns |
|---|---|---|
| `collision.circles` | Circle 1: `x1`, `y1`, `r1` · circle 2: `x2`, `y2`, `r2` | `integer` 1 or 0 |
| `collision.rects` | Rect 1: `x1`, `y1`, `w1`, `h1` · rect 2: `x2`, `y2`, `w2`, `h2` | `integer` 1 or 0 |
| `collision.pointRect` | Point: `px`, `py` · rect: `rx`, `ry`, `rw`, `rh` | `integer` 1 or 0 |
| `collision.circleRect` | Circle: `cx`, `cy`, `r` · rect: `rx`, `ry`, `rw`, `rh` | `integer` 1 or 0 |
| `collision.pointCircle` | Point: `px`, `py` · circle: `cx`, `cy`, `r` | `integer` 1 or 0 |
| `collision.rayCircle` | Ray origin: `ox`, `oy` · direction: `dx`, `dy` · circle: `cx`, `cy`, `r` | `number` distance |

`r` is a radius, `w` a width and `h` a height.

**A rectangle's `x`, `y` is its top-left corner**, as in `canvas.rect`. **A circle's `x`, `y` is its centre**, as in `canvas.circle`.

**Touching edges count as a collision**, in every test.

**`collision.rayCircle` returns the distance along the ray to the first hit, in scene units.** It returns `-1` when the ray misses or the circle is behind the ray's start. `dx`, `dy` may have any non-zero length; the direction is normalized.

```clean
integer hit = collision.circles x1=ballX y1=ballY r1=20 x2=enemyX y2=enemyY r2=15
integer hit2 = collision.rects x1=playerX y1=playerY w1=32 h1=48 x2=blockX y2=blockY w2=64 h2=32
integer hit3 = collision.pointRect px=mouseX py=mouseY rx=btnX ry=btnY rw=120 rh=40
integer hit4 = collision.circleRect cx=ballX cy=ballY r=10 rx=wallX ry=wallY rw=20 rh=200
integer hit5 = collision.pointCircle px=mouseX py=mouseY cx=circX cy=circY r=40
number dist = collision.rayCircle ox=playerX oy=playerY dx=1 dy=0 cx=enemyX cy=enemyY r=30
```
