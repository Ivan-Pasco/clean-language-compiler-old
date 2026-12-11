# Canvas — Complete Example

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/example.md` (working specs copied 2026-12-04)
**Audience:** Authors of canvas scenes.
**Scope:** One complete scene that combines the features of the other canvas pages.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 25. Complete Example: Mini Space Shooter

**This scene shows shared `state:`, actor classes with `onFrame` and key hooks, primitives, an animated sprite driven by an `animState`, sound and music, assets, layers, a particle emitter declaration and named instances.**

**Some declarations are not used by the rest of the scene.** The `spritesheet "ship"` asset (the player is drawn as a triangle), the `sound "explode"` asset, the `particles "explosion"` emitter and the `"effects"` layer are declared but never referenced. They show the declaration syntax only.

The scene compiles with the old compiler (`cln compile app/canvas/scenes/SpaceShooter.cln -o public/SpaceShooter.wasm`); the plugin's runtime tests run scenes like it in the browser runtime.

```clean
// app/canvas/scenes/SpaceShooter.cln
libraries: canvas

canvasScene: width=800 height=600 fps=60

	state:
		integer score = 0
		boolean gameOver = false
		boolean moveLeft = false
		boolean moveRight = false

	class Background can CanvasDraw
		functions:
			public:
				void draw()
					canvas.clear color="#0a0a1a"

	class Player can CanvasDraw
		public:
			number x = 400.0
			number y = 500.0

		functions:
			public:
				void onFrame(number dt)
					if gameOver
						return
					if moveLeft
						x = x - 240.0 * dt
					if moveRight
						x = x + 240.0 * dt
					if x < 20.0
						x = 20.0
					if x > 780.0
						x = 780.0

				void draw()
					canvas.triangle x1=x y1=y - 20 x2=x - 12 y2=y + 16 x3=x + 12 y3=y + 16 color="#94a3b8"

	class Enemy can CanvasDraw
		number x = 400.0
		number y = 80.0
		number vx = 80.0
		boolean alive = true

		functions:
			public:
				void onFrame(number dt)
					if alive == false
						return
					x = x + vx * dt
					if x > 760.0
						vx = 0.0 - math.abs(vx)
					if x < 40.0
						vx = math.abs(vx)

				void draw()
					if alive
						canvas.sprite "enemy" x=x - 14 y=y - 14 state="enemyFSM"

	class Bullet can CanvasDraw
		number x = 0.0
		number y = 0.0
		boolean active = false

		functions:
			public:
				void onFrame(number dt)
					if active == false
						// Auto-fire when idle
						x = 400.0
						y = 470.0
						active = true
						audio.play "laser" volume=0.5
					else
						y = y - 500.0 * dt
						if y < -10.0
							active = false

				void draw()
					if active
						canvas.rect x=x - 3 y=y - 12 width=6 height=20 color="#48dbfb" cornerRadius=3

	class HUD can CanvasDraw
		functions:
			public:
				void draw()
					canvas.text value="SCORE {score}" x=10 y=30 size=18 color="white"
					if gameOver
						canvas.text value="GAME OVER" x=400 y=300 size=52 color="#e94560" align="center"

	class InputController can CanvasDraw
		functions:
			public:
				void draw()
					return

				void onKeyDown(string key)
					if key == "ArrowLeft"
						moveLeft = true
					if key == "ArrowRight"
						moveRight = true

				void onKeyUp(string key)
					if key == "ArrowLeft"
						moveLeft = false
					if key == "ArrowRight"
						moveRight = false

	assets:
		spritesheet "ship" src="sprites/ship.png" frameWidth=32 frameHeight=48
		spritesheet "enemy" src="sprites/enemy.png" frameWidth=28 frameHeight=28
		sound "laser" src="sounds/laser.wav"
		sound "explode" src="sounds/explode.wav"
		music "battle" src="music/battle.mp3"

	layers:
		layer "background" z=0
		layer "enemies" z=10
		layer "bullets" z=20
		layer "player" z=30
		layer "effects" z=40
		layer "hud" z=100

	animSprite "enemyFly":
		sheet = "enemy"
		frames = 0..3
		fps = 8
		loop = true

	particles "explosion":
		emitter:
			rate = 0
			burst = 30
			shape = "circle radius=8"
		lifetime = 0.4..0.8
		initial:
			speed = 80..300
			angle = 0..360
			spin = -180..180
			size = 4..12
			color = ["#ff6b6b", "#feca57", "#ff8c00", "white"]
		overLifetime:
			size = 1.0 to 0.0
			alpha = 1.0 to 0.0
		forces:
			drag = 0.94
		shape = "circle"

	animState "enemyFSM":
		state "fly":
			play animSprite "enemyFly"

		initial = "fly"

	init:
		start animState "enemyFSM"
		audio.music.play "battle" loop=true volume=0.5

	scene:
		on layer "background":
			Background
		on layer "enemies":
			Enemy as "boss"
		on layer "bullets":
			Bullet as "shot"
		on layer "player":
			Player x=400 y=500
		on layer "hud":
			HUD
			InputController
```

**Times are numbers of seconds** (`lifetime = 0.4..0.8`), and the classes have no `private:` section and no empty `constructor()`: fields are private unless they stand under `public:`, and a class whose fields all have starting values is built by the automatic constructor ([Classes](../../language/types/classes.md)).

> **Decided:** times are numbers of seconds; `duration` values are not ported (batch 1 Group 3, gap CNV-27).
