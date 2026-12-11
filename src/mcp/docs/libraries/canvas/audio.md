# Canvas — Audio

**Status:** Old toolchain (compiler clean-language-compiler 0.33.229, frame.canvas 4.0.0)
**Mirrors:** new specs `components/framework/libraries/canvas/audio.md` (working specs copied 2026-12-04)
**Audience:** Authors of canvas scenes.
**Scope:** Sound effects, music and master volume in a canvas scene.
**Gap report:** `foundation/convergence/gaps/lib-canvas.md`

## 19. Audio

**Audio commands play the `sound` and `music` assets a scene declares.**

Audio commands may be called from `init:`, from actor methods, or from timeline `onComplete:` blocks. An attribute a command does not take is `FRAME-CANVAS-E705`.

### Sound Effects

**`audio.play` plays a `sound` asset once.** `volume` and `pitch` are optional (default 1.0).

```clean
audio.play "jump"
audio.play "explosion" volume=0.8
audio.play "hit" pitch=1.5
audio.play "coin" volume=0.6 pitch=1.2
```

### Music

**`audio.music.*` controls a `music` asset by name.**

```clean
audio.music.play "theme" loop=true volume=0.5
audio.music.stop "theme"
audio.music.pause "theme"
audio.music.resume "theme"
audio.music.fadeOut "theme" duration=2
audio.music.crossfade "theme" to="boss" duration=1.5
audio.music.setVolume "theme" volume=0.3
```

`loop` defaults to `true`. `duration=` of `fadeOut` and `crossfade` is a number of seconds (default 1); `crossfade` names both tracks (`FRAME-CANVAS-E742` without `to=`).

> **Decided:** times are numbers of seconds; `duration` values are not ported (batch 1 Group 3, gap CNV-27).

### Master Audio Controls

**These commands act on all audio at once.**

```clean
audio.setMasterVolume volume=0.8
audio.mute
audio.unmute
boolean muted = audio.isMuted()
```

`audio.masterVolume value=` is `FRAME-CANVAS-E743`, which names the new form.

> **Decided:** `audio.setMasterVolume volume=0.8` — a verb like the other commands, and the attribute `volume=` like everywhere else (decision Group 1, CNV-40, third way).

### Ranges and Errors

**A value outside its range raises an error.**

- `volume` ranges from 0.0 to 1.0.
- `pitch` is the playback rate and ranges from 0.25 to 4.0.

A literal out of range is the compile error `FRAME-CANVAS-E740`; any other value is checked when the command runs and raises ("volume 1.5 is out of range (0 to 1)").

**A `play` before the first user gesture raises an error `blocked-by-autoplay-policy: ...`** (`audio.play` and `audio.music.play`). Browsers block audio until the user has interacted with the page; the runtime reads `navigator.userActivation`. An error raised in a frame or a hook stops that frame or hook; the runtime logs it to the console and the next frame runs.

**The commands call the plugin's audio bridge functions**, implemented with the Web Audio API by the browser runtime ([Host Interfaces](host-functions.md)).
