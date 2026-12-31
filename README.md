# Furlong

A plugin for [Hachimi Edge](https://github.com/kairusds/Hachimi-Edge) that shows
the race analysis of [hakuraku](https://hakuraku.moe/racedata) inside Uma Musume.
An overlay shows live standings, HP and skills while the race runs. Afterwards,
press **F8** and read the results. Nothing has to be exported or uploaded.

It is one file, written in Rust, for **Windows** and **Android**. It reads the
races from the game by itself; no other plugin is needed.

> **Status: not yet tried in the real game.** Drawing, input, recording, saving
> and the overlay were tested with a stand-in for the game, on Wine and on a virtual
> Android phone. The calculations were compared with hakuraku's own code. If
> something does not work, see [Problems](#problems).

## Demo

The live overlay during a race:

![Live overlay with standings, course, own umas and latest skills](docs/overlay.webp)

| Results | Replay | Graphs |
|---|---|---|
| ![Results with skills, HP and support cards](docs/results.webp) | ![Replay](docs/replay.webp) | ![Speed, HP and skills over the race](docs/graphs.webp) |

On a phone:

<img src="docs/phone-overlay.webp" width="280" alt="Overlay on a phone"> <img src="docs/phone-results.webp" width="280" alt="Results on a phone">

*The races are made up, and the track is a drawn background, not the game.*

## Installation on Windows

You need Uma Musume for Windows and Hachimi Edge.

1. Close the game.
2. Copy `furlong.dll` to the game folder, next to the game's `.exe`.
3. Open `hachimi\config.json` in the game folder and add the DLL to
   `load_libraries`. If there is no such entry, add it after the first `{`:

   ```json
   "load_libraries": ["furlong.dll"],
   ```

4. Start the game. Open the plugin with **F8**, or with *Furlong race analysis* in
   the menu of Hachimi Edge. *Settings* should say **Recording is ready**.

Note: Furlong does not work together with horseACT.

## Installation on Android

You need a 64-bit phone with Android 8 or newer, and
[UmaPatcher Edge](https://github.com/kairusds/UmaPatcher-Edge) or a fork of it.

1. Copy `libhachimi_furlong.so` to the phone.
2. Add it to the list of plugins in UmaPatcher Edge.
3. Patch and install the game as usual.
4. Start the game. After a while, a round **F** button appears at the edge of the
   screen.
   - **Tap** it to open the window. *Settings* should say **Recording is ready**.
   - **Hold** it to turn the overlay on or off.
   - **Drag** it to where it is not in the way. It can be resized or hidden in the
     settings;
     the menu of Hachimi Edge opens the window, too.

Drag the title of the window to move it and its lower right corner to resize it. The
settings have sliders for the size of the text, the button and the overlay.

To remove it, take it off the list and patch the game again. If the settings of
Hachimi Edge have a `load_libraries` entry that is not empty, add
`"libhachimi_furlong.so"` to it. Otherwise it is found by itself.

On Android the plugin only looks at the game and changes nothing in it. There are
two differences to Windows: support cards and inheritance may be missing for some
umas, and Team Trials are saved race by race.

## What it does

- **Overlay during races:** see [below](#the-overlay).
- **Results:** the table with time, start delay, last spurt, HP, duels, downhill,
  pace, ground lost on lanes, stats, mood and style. Open a row for skills with
  their effects, HP and spurt details, aptitudes, support cards and inheritance.
- **Replay:** the race from above with skills, blocking, slopes, speeds and
  position keeping, plus a map of the course.
- **Graphs:** speed, acceleration and HP of an uma over the race, with skills,
  blocking and other events.
- **Races:** everything recorded so far, by kind of race, with a search field.
- Works for Room Matches, Champions Meetings, Team Trials, practice and career
  races.
- Results of new races stay hidden until you ask for them. This can be turned
  off in the settings.

Not included: MultiRace, veterans, sim data and Uma logs; support card pictures;
and everything that hakuraku calculates on its servers (detailed simulation,
win rates and predictions, sharing).

Names and course data come from the global version of the game. New umas, skills
or courses show up as unknown until the data in `core/data` is updated.

## The overlay

It appears when the umas start running and leaves after the finish. It never gets
in the way of the mouse, and it only shows what has happened up to that moment.

- **Course:** race phase, metres to go, corners, slopes, and where the umas are.
- **Standings:** place, HP, speed, gap to the leader, what an uma is doing (last
  spurt, dueling, rushed, blocked, ...) and the skills that affect her. Yours are
  highlighted. A red frame marks a skill that was cast by an opponent.
- **Your umas:** exact HP, speed and target speed, and active skills with the time
  that is left.
- **Latest skills:** who has just used what.

**F9**, or holding the round button on a phone, turns it on and off, also during a
race. In the settings you can hide
panels and columns, change the size and the background, and choose **Move the
panels...** to drag them around. Upright and sideways windows each remember their
own positions.

Position keeping modes (Pace Up, Pace Down, ...) are estimated from the movement,
as on hakuraku's website.

## Where races are saved

On Windows in `Documents\Saved races`, which can be changed in the settings. On
Android in `Android/media/<the game>/hachimi/Saved races`.

The files can still be opened on hakuraku's website, and files from horseACT in the
same folder show up in the list, too.

The plugin sends nothing anywhere. The files contain the **trainer names** of
other players, though, so think before you share them. Player ids are left out.

## Problems

- **"Not possible with this version of the game"** in the settings: an update of
  the game changed something that the plugin needs. Races that are saved already
  can still be opened.
- **The overlay does not show up:** check that it is turned on in the settings, and
  press F9 once. If the race is in the list but the overlay stays away, the game has
  changed how it keeps the time of a race.
- **The round button does not show up:** wait half a minute after the start of the
  game. Then look for `furlong` in Hachimi Edge's log, and check that the plugin is
  turned on in UmaPatcher Edge.
- **F8 does nothing:** check the entry in `load_libraries`, and look for
  `furlong` in Hachimi Edge's log. Another program may use F8, too; the key can
  be changed in the settings, which you can reach through *Furlong race analysis* in
  Hachimi Edge's menu.
- **A race is missing:** the game only sets up a race that it shows. Races that
  are skipped completely may not be recorded.
- **The window is out of reach or has a useless size:** choose *Furlong: reset
  layout* in the menu of Hachimi Edge. *Reset layout* in the settings does the same.
- **The game crashes or closes by itself:** remove the plugin and please keep the
  log.

Plugins of any kind are not supported by the game's publisher. Use it at your own
risk.

## Building

With [Rust](https://rustup.rs) 1.92 or newer on Windows:

```bash
cargo build --release -p furlong
```

The DLL is then in `target\release`. From Linux, install `mingw-w64` and add
`--target x86_64-pc-windows-gnu`.

For Android, install the [NDK](https://developer.android.com/ndk/downloads) and
`rustup target add aarch64-linux-android`, then:

```bash
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android26-clang cargo build --release -p furlong --target aarch64-linux-android
```

Rename the result, `libfurlong.so`, to `libhachimi_furlong.so`.

```bash
cargo test -p furlong-core -p furlong-ui
```

| Folder | Contents |
|---|---|
| `core` | Reading race files and all calculations |
| `ui` | The window and the overlay, made with egui |
| `plugin` | The DLL: reading races and their clock, drawing, mouse and keyboard |
| `android-test` | An app that stands in for the game on Android |
| `tools` | Scripts for test data, licences and the Java part |

`plugin/examples/host` is the stand-in for the game. It runs on Windows and Wine:

```bash
cargo run -p furlong --example host -- <the DLL> <folder with sample races> <output folder>
```

Pictures of the interface can be made on any system:

```bash
cargo run -p furlong-ui --example screenshots -- <output folder>
```

## Credits and licences

- [hakuraku](https://github.com/ayaliz/hakuraku) by ayaliz (MIT): all
  calculations, the course and skill data, and the design of the page.
- [horseACT](https://github.com/ayaliz/horseACT) by ayaliz and
  [Hachimi Edge](https://github.com/kairusds/Hachimi-Edge) showed where the game
  keeps its races and their clock. No code was taken from them.
- The shaders are from [egui-directx11](https://crates.io/crates/egui-directx11)
  (MIT).
- `THIRD-PARTY-LICENSES.txt` has the licences of everything inside the plugin.

The code is under the MIT licence. The **pictures** of umas, skills and icons in
`ui/assets` belong to Cygames. They come from hakuraku's repository and are not
covered by the licence.

Not affiliated with Cygames, hakuraku, horseACT or Hachimi.
