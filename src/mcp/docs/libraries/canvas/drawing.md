# Canvas — Drawing

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/drawing.md` (working specs copied 2026-12-04)
**Audience:** Authors of canvas actors.
**Scope:** Drawing primitives, transforms, effects, gradients and animated sprites.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 9. Drawing Primitives (`canvas.*`)

**Drawing primitives are legal only inside the `draw()` method of a class that `can CanvasDraw`.**

**A primitive anywhere else is the compile error `CANVAS001` (`PrimitiveOutsideDraw`).** "Anywhere else" means `init:`, a timeline's `onComplete:`, any method other than `draw()`, and the `draw()` of a class that does not claim `CanvasDraw`. The fix is to move the primitive into an actor's `draw()`.

The library's own diagnostic codes:

| Code | Name | Meaning |
|------|------|---------|
| `CANVAS001` | PrimitiveOutsideDraw | A drawing primitive is used outside the `draw()` method of a class that can CanvasDraw |
| `CANVAS002` | CameraModeConflict | A camera sets both static fields (`x`, `y`) and follow fields (`followX`, `followY`) |
| `CANVAS003` | MissingAttribute | A required size attribute of a drawing primitive is missing |
| `CANVAS004` | UnknownTransition | A scene transition names a value that is not a known transition |
| `CANVAS005` | UnknownEase | An ease name is neither a built-in easing nor a `customEase` |

The plugin's other checks keep their `FRAME-CANVAS-E…` codes (for example `FRAME-CANVAS-E705`, an attribute a command does not take).

**A required size attribute that is missing is the build error `CANVAS003` (`MissingAttribute`).** The required size attributes are `width` and `height` of `canvas.rect`, `radius` of `canvas.circle`, and `rx` and `ry` of `canvas.ellipse`.

**A shape with no `color` and no `stroke` is filled black.** A shape with only a stroke (no `color`) has no fill and a black outline. `stroke` defaults to 1 when `strokeColor` is given. A shape with both `color` and `stroke` is filled, then outlined.

**Drawing primitives are relative to the actor's local origin.** The actor's placement (`at x= y=` in the `scene:` block, or the offset passed to `canvas.render`) translates the origin before the primitives execute.

### Coordinate Attribute Convention

**Every coordinate in this library is a named attribute.** This covers placement (`at x= y=`), primitives (`x=`, `y=`, `fromX=`, `toY=`, `x1=`, `y2=`, …), transforms (`canvas.translate x= y=`), gradients, paths and collisions.

- **Coordinates are always keyword attributes, never positional.** `canvas.rect x=100 y=200 width=80 height=40 color="red"` is legal; a positional value is `FRAME-CANVAS-E705`.
- **Coordinates are never bundled into a single value** (`at xy="200,300"` is not a form).
- **`z` is reserved.** In canvas 2D, `z` appears only on `layer` declarations ([Canvas §28](README.md#28-future-canvas3d)).
- **An attribute a command does not take is the compile error `FRAME-CANVAS-E705`**, which lists the ones it takes.

### 9.1 Clear

**`canvas.clear` fills the whole canvas with one color** (black without `color=`).

```clean
canvas.clear color="#1a1a2e"
```

**Call `canvas.clear` at most once per frame across all actors.** It is typically called from a dedicated `Background` actor on the lowest layer.

### 9.2 Rectangle

**`canvas.rect` draws a rectangle from its top-left corner.**

```clean
canvas.rect x=100 y=200 width=80 height=40 color="#3b82f6"
canvas.rect x=100 y=200 width=80 height=40 color="#3b82f6" cornerRadius=8
canvas.rect x=100 y=200 width=80 height=40 color="#3b82f6" stroke=2 strokeColor="#1d4ed8"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `x`, `y` | number | 0 (actor origin) | Position (top-left, relative to actor origin) |
| `width`, `height` | number | required | Dimensions |
| `color` | string | black if no stroke | Fill color |
| `gradient` | string | — | Name of a gradient, used as the fill ([§12](#12-gradients)) |
| `cornerRadius` | number | 0 | Rounded corners |
| `stroke` | number | 0; 1 with `strokeColor` | Outline width |
| `strokeColor` | string | black | Outline color |

### 9.3 Circle

**`canvas.circle` draws a circle around a centre point.**

```clean
canvas.circle x=200 y=200 radius=40 color="#e94560"
canvas.circle x=200 y=200 radius=40 color="#e94560" stroke=2 strokeColor="#991b1b"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `x`, `y` | number | actor origin | Centre of the circle |
| `radius` | number | required | Radius |
| `color` | string | black if no stroke | Fill color |
| `gradient` | string | — | Name of a gradient, used as the fill ([§12](#12-gradients)) |
| `stroke` | number | 0; 1 with `strokeColor` | Outline width |
| `strokeColor` | string | black | Outline color |

**Coordinates default to the actor's origin.** `canvas.circle radius=40 color="red"` draws a circle at the actor's local `(0, 0)`.

### 9.4 Line

**`canvas.line` draws a straight line between two points.**

```clean
canvas.line fromX=0 fromY=0 toX=400 toY=300 stroke=2 color="#3b82f6"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `fromX`, `fromY` | number | 0 | Start point |
| `toX`, `toY` | number | 0 | End point |
| `stroke` | number | 1 | Line width |
| `color` | string | black | Line color |

### 9.5 Triangle

**`canvas.triangle` draws a triangle from three corners.**

```clean
canvas.triangle x1=200 y1=100 x2=100 y2=300 x3=300 y3=300 color="#feca57"
canvas.triangle x1=200 y1=100 x2=100 y2=300 x3=300 y3=300 color="#feca57" stroke=2 strokeColor="#d97706"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `x1`, `y1`, `x2`, `y2`, `x3`, `y3` | number | 0 | The three corners |
| `color` | string | black if no stroke | Fill color |
| `stroke` | number | 0; 1 with `strokeColor` | Outline width |
| `strokeColor` | string | black | Outline color |

### 9.6 Ellipse

**`canvas.ellipse` draws an ellipse with separate horizontal and vertical radii.**

```clean
canvas.ellipse x=300 y=200 rx=80 ry=40 color="#a78bfa"
canvas.ellipse x=300 y=200 rx=80 ry=40 color="#a78bfa" stroke=2 strokeColor="#7c3aed"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `x`, `y` | number | actor origin | Centre of the ellipse |
| `rx`, `ry` | number | required | Horizontal and vertical radius |
| `color` | string | black if no stroke | Fill color |
| `stroke` | number | 0; 1 with `strokeColor` | Outline width |
| `strokeColor` | string | black | Outline color |

### 9.7 Text

**`canvas.text` draws a string.**

```clean
canvas.text value="Hello, World!" x=100 y=50 size=24 color="white"
canvas.text value="Score: 100" x=400 y=30 size=18 color="white" align="center"
canvas.text value="Lives" x=790 y=30 size=18 color="#e94560" align="right"
canvas.text value="Title" x=400 y=100 size=36 color="white" align="center" font="title"
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| `value` | any | required (`FRAME-CANVAS-E703`) | Text content; a value that is not text is converted with `.toString()` |
| `x`, `y` | number | 0 | Position |
| `size` | number | 16 | Font size in pixels |
| `color` | string | black | Text color |
| `align` | string | `"left"` | `"left"`, `"center"`, `"right"` |
| `baseline` | string | `"top"` | `"top"`, `"middle"`, `"alphabetic"` |
| `font` | string | system | Asset name of a `font` asset |

A literal `align=` or `baseline=` outside its list is `FRAME-CANVAS-E709`. With `baseline="top"`, `y` is the top of the text, as `y` is the top of `canvas.rect`.

### 9.8 Image

**`canvas.image` draws an `image` asset.**

```clean
canvas.image "logo" x=10 y=10
canvas.image "background" x=0 y=0 width=800 height=600
canvas.image "logo" x=10 y=10 alpha=0.5
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| first value | string | — | Name of an `image` asset ([Scenes §7](scenes.md#7-asset-preloading-assets)): a string literal, or a name or field path holding one (`canvas.image image x=0 y=0` in a reusable class). A literal that is not an image asset is `FRAME-CANVAS-E419`; a command without a first value is `FRAME-CANVAS-E710` |
| `x`, `y` | number | 0 | Position |
| `width`, `height` | number | the image's own size | Drawn size |
| `alpha` | number | 1 | Opacity, from 0 (invisible) to 1 (opaque) |

**If only one of `width` and `height` is given, the other keeps the image's aspect ratio.**

**Transparency is written `alpha`** on `canvas.image`, `canvas.sprite` and `canvas.group`; the `canvas.alpha` block takes `value=` (§11.1).

### 9.9 Sprite

**`canvas.sprite` draws one frame of a `spritesheet` asset, chosen by a state machine or by index.**

```clean
canvas.sprite "hero" x=0 y=0 state="playerFSM"
canvas.sprite "hero" x=0 y=0 clip=4
canvas.sprite "hero" x=0 y=0 state="playerFSM" flipX=true
canvas.sprite "hero" x=0 y=0 state="playerFSM" scaleX=2.0 scaleY=2.0
```

| Attribute | Type | Default | Description |
|-----------|------|---------|-------------|
| first value | string | — | Name of a `spritesheet` asset: a string literal, or a name or field path holding one (`FRAME-CANVAS-E713` without one) |
| `x`, `y` | number | 0 | Position of the frame's top-left corner |
| `state` | string | — | Animation state machine name (drives clip selection) |
| `clip` | integer | 0 | Static frame index (mutually exclusive with `state`) |
| `flipX` | boolean | false | Mirror horizontally |
| `flipY` | boolean | false | Mirror vertically |
| `scaleX` | number | 1.0 | Horizontal scale |
| `scaleY` | number | 1.0 | Vertical scale |
| `rotation` | number | 0 | Rotation in degrees |
| `alpha` | number | 1.0 | Opacity (0–1) |
| `tint` | string | — | Tint color |
| `tintStrength` | number | 1.0 | Tint blend amount |
| `anchorX`, `anchorY` | number | 0 | The point of the frame (fractions of its width and height) that `x`, `y` name and that rotation and scale turn around; the sheet must be a `spritesheet` asset |

`flipX`, `flipY` and `tint` apply with `state=` and with `clip=` alike.

### 9.10 Render Child Actor

**`canvas.render` draws another actor inside this one.**

```clean
canvas.render childActor at x=100 y=50
```

Draws another `CanvasDraw` instance at an offset within the current actor's local coordinate space (`at` defaults to `x=0 y=0`). Used to compose actors hierarchically (see [Scenes — Composing Actors](scenes.md#composing-actors)).

### 9.11 No `raw:` block

**Primitives are written directly in `draw()`; there is no `raw:` block.** A `raw:` line is `FRAME-CANVAS-E700`.

> **Decided:** `raw:` is not a form — inside `draw()` it would change nothing, so it would be a second way to write the same lines (decision Group 1, CNV-21, third way).

---

## 10. Transforms

**Transforms are legal only inside a `draw()` method.** They move, rotate and scale what is drawn after them. Each actor's `draw()` runs inside its own save / restore, so a transform never leaks into the next actor.

### 10.1 Save/Restore

**`canvas.save` records the current transform; `canvas.restore` returns to it.**

```clean
void draw()
	canvas.save
	canvas.translate x=offsetX y=offsetY
	canvas.rotate angle=rotation
	canvas.scale scaleX=2.0 scaleY=2.0
	// ... draw rotated/scaled content
	canvas.restore
```

**Always pair `canvas.save` with `canvas.restore`.** A `return` inside the method restores the saves and closes the effect blocks it is inside.

### 10.2 Translate, Rotate, Scale

**`translate` moves the origin, `rotate` turns by degrees, and `scale` stretches each axis.**

```clean
canvas.translate x=100 y=200
canvas.rotate angle=45.0                // degrees, clockwise around the implicit z axis
canvas.rotate angle=45.0 axis="z"       // explicit form; identical to the line above
canvas.scale scaleX=2.0 scaleY=2.0
```

**In canvas 2D the only legal value of `axis=` on `canvas.rotate` is `"z"`** (another value is `FRAME-CANVAS-E711`). Omitting `axis=` is the same as `axis="z"`.

**`canvas.scale` takes `scaleX=` and `scaleY=`**, the names `canvas.group` and `canvas.sprite` use for the same thing.

> **Decided:** `canvas.scale scaleX= scaleY=` — one pair of scale names everywhere (decision Group 1, CNV-22, third way).

### 10.3 Groups

**`canvas.group` is a block: its position, rotation, scale and alpha attributes apply to the drawing commands inside it.** The group's transform is restored automatically when the block ends.

```clean
canvas.group x=centerX y=centerY rotation=angle scaleX=s scaleY=s alpha=0.8:
	canvas.rect x=-40 y=-40 width=80 height=80 color="#3b82f6"
	canvas.text value="Group" x=0 y=0 size=16 color="white" align="center"
```

---

## 11. Effects

**An effect is a block inside `draw()`, and every drawing command inside the block receives the effect.** An effect command without a block is `FRAME-CANVAS-E704`.

### 11.1 Alpha

**`canvas.alpha` makes its contents partly transparent.** `value` is the opacity (required).

```clean
canvas.alpha value=0.5:
	canvas.rect x=100 y=100 width=200 height=200 color="#3b82f6"
	canvas.text value="Semi-transparent" x=200 y=200 size=16 color="white"
```

### 11.2 Glow

**`canvas.glow` adds a glow of `color`, with the given `blur`, around its contents.**

```clean
canvas.glow color="#3b82f6" blur=16:
	canvas.circle x=400 y=300 radius=20 color="white"
```

### 11.3 Shadow

**`canvas.shadow` draws a shadow, offset by `offsetX` and `offsetY`, under its contents.**

```clean
canvas.shadow blur=8 offsetX=2 offsetY=4 color="rgba(0,0,0,0.5)":
	canvas.rect x=100 y=100 width=200 height=100 color="white" cornerRadius=8
```

### 11.4 Blur

**`canvas.blur` blurs its contents by `radius`.**

```clean
canvas.blur radius=4:
	canvas.rect x=0 y=0 width=800 height=600 color="rgba(0,0,0,0.3)"
```

### 11.5 Blend Modes

**`canvas.blend` sets how its contents mix with what is already drawn.**

```clean
canvas.blend mode="screen":
	canvas.circle x=200 y=200 radius=100 color="#ff6b6b"
canvas.blend mode="multiply":
	canvas.rect x=150 y=150 width=100 height=100 color="#48dbfb"
```

**The available modes are:** `"normal"`, `"screen"`, `"multiply"`, `"overlay"`, `"darken"`, `"lighten"`, `"color-dodge"`, `"color-burn"`, `"hard-light"`, `"soft-light"`, `"difference"`, `"exclusion"`. A literal mode outside the list is `FRAME-CANVAS-E708`.

### 11.6 Clip / Mask

**`canvas.clip` shows its contents only inside a rectangle, a circle or a named path.**

```clean
canvas.clip rect x=100 y=100 width=200 height=200:
	canvas.image "background" x=0 y=0

canvas.clip circle x=300 y=300 radius=100:
	canvas.image "portrait" x=200 y=200

canvas.clip path "customShape":
	canvas.image "texture" x=0 y=0
```

The shape word comes first (without it `FRAME-CANVAS-E706`); `rect` needs `width` and `height`, `circle` needs `radius` (`CANVAS003`). The path is a scene-level `path` block ([Animation §16](animation.md#16-path-animation)).

---

## 12. Gradients

**Gradients are defined at scene level and used by name inside any actor's `draw()`.** `canvas.rect` and `canvas.circle` use one with `gradient="<name>"`; an undeclared name is `FRAME-CANVAS-E419`.

### 12.1 Linear Gradient

**A `linear` gradient runs from `x1`,`y1` to `x2`,`y2`; each `stop` gives a position along the gradient and its color.**

```clean
class SkyBackdrop can CanvasDraw
	functions:
		public:
			void draw()
				canvas.rect x=0 y=0 width=800 height=600 gradient="sky"

gradient "sky" linear x1=0 y1=0 x2=0 y2=600:
	stop 0.0 color="#0f172a"
	stop 1.0 color="#1e40af"
```

### 12.2 Radial Gradient

**A `radial` gradient spreads out from centre `cx`,`cy` to radius `r`.**

```clean
class GlowingOrb can CanvasDraw
	functions:
		public:
			void draw()
				canvas.circle x=400 y=300 radius=200 gradient="glow"

gradient "glow" radial cx=400 cy=300 r=200:
	stop 0.0 color="rgba(59,130,246,0.8)"
	stop 1.0 color="rgba(59,130,246,0)"
```

---

## 18. Sprites & Animated Sprites

**An `animSprite` is a named clip: a range of frames from a spritesheet, played at a set speed.** An [`animState`](animation.md#15-animation-state-machine-animstate) plays clips, and [`canvas.sprite … state=`](#99-sprite) draws its current frame.

### Defining Animated Sprite Clips

```clean
animSprite "heroIdle":
	sheet = "hero"
	frames = 0..3
	fps = 8
	loop = true

animSprite "heroRun":
	sheet = "hero"
	frames = 4..11
	fps = 14
	loop = true

animSprite "heroJump":
	sheet = "hero"
	frames = 12..15
	fps = 10
	loop = false
```

### `animSprite` Attributes

| Attribute | Type | Required | Description |
|-----------|------|----------|-------------|
| `sheet` | string | yes | Spritesheet asset name from `assets:` |
| `frames` | range `A..B` | yes | Frame indices to include (inclusive) |
| `fps` | number | yes | Playback frames per second |
| `loop` | boolean | yes | `true` = loops; `false` = plays once and freezes on last frame |

A clip without one of the four is `FRAME-CANVAS-E820`. `play animSprite "name"` restarts a clip from its first frame.
