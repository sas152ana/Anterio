<p align="center">
  <a href="README.md"><img src="https://img.shields.io/badge/Language-English-blue?style=for-the-badge" alt="English"></a>
  <a href="README.ru.md"><img src="https://img.shields.io/badge/Язык-Русский-red?style=for-the-badge" alt="Русский"></a>
</p>

# Anterio

**Anterio** (`v2.0.0`) is a 3D sandbox, architectural scene editor, non-Euclidean 4D-portal builder, and multiplayer platform written in **Rust** on **OpenGL 3.3 Core**.

It combines fast, intuitive first-person 3D modeling, multithreaded physically based static light baking (Lightmap + GI + 3D light probes), real-time lighting and shadows (2-cascade CSM, colored stained-glass shadows, GPU Area Lights, multi-bounce planar mirrors), 10 isolated subspaces linked by seamless 4D portals, a cinematic camera system with `.mp4` video export, 3D mesh export (`.glb`, `.obj`, `.stl`), and encrypted multiplayer over direct UDP or Epic Online Services P2P/Relay—plus a dedicated headless CLI server.

---

<p align="center">
  <img src="https://github.com/user-attachments/assets/ef7f6050-4f2d-4713-b47d-c5bc7b6151af" width="32%" alt="Screenshot 1" />
  <img src="https://github.com/user-attachments/assets/df275679-d26e-4ca9-971e-edf26d1fed76" width="32%" alt="Screenshot 2" />
  <img src="https://github.com/user-attachments/assets/69d05a3e-e358-4d32-a84b-bc79076df742" width="32%" alt="Screenshot 3" />
  <br />
  <img src="https://github.com/user-attachments/assets/283d1f83-68ff-4fa0-bede-1a80e12c0918" width="32%" alt="Screenshot 4" />
  <img src="https://github.com/user-attachments/assets/8aca38fc-f0d8-42c0-a901-0017cb6daae9" width="32%" alt="Screenshot 5" />
  <img src="https://github.com/user-attachments/assets/b6753052-0547-409d-8a51-c8f0288d1cc0" width="32%" alt="Screenshot 6" />
</p>

---

## Table of Contents

1. [Key Features](#1-key-features)
2. [Game Modes, Camera, and 10 Subspaces](#2-game-modes-camera-and-10-subspaces)
3. [Non-Euclidean 4D Portals](#3-non-euclidean-4d-portals)
4. [Geometry, Materials, and World Physics](#4-geometry-materials-and-world-physics)
5. [Editor Tools (Creative)](#5-editor-tools-creative)
6. [Material Palette, Media Textures, and UV Editor](#6-material-palette-media-textures-and-uv-editor)
7. [Cinematic Camera and Sun Editor](#7-cinematic-camera-and-sun-editor)
8. [Graphics Pipeline, Lighting, and Audio](#8-graphics-pipeline-lighting-and-audio)
9. [Menus, File Browser, Player Profile, and Localization](#9-menus-file-browser-player-profile-and-localization)
10. [Multiplayer and Dedicated Server (`serverhost`)](#10-multiplayer-and-dedicated-server-serverhost)
11. [File Formats, 3D Export, and Configuration](#11-file-formats-3d-export-and-configuration)
12. [Complete Controls Guide (Default Bindings)](#12-complete-controls-guide-default-bindings)
13. [Building from Source and Epic Online Services Setup](#13-building-from-source-and-epic-online-services-setup)
14. [Architecture and Project Structure](#14-architecture-and-project-structure)

---

## 1. Key Features

* **Freeform 3D Building & CSG:** walls, boxes, hollow rooms, seamless orthogonal polylines (`Strip`) without corner overlap, voxel-style cube placement/carving, rectangular and 1°-quantized triangular cuts, plane slicing, arbitrary convex polyhedra, ground-plane hole punching, and animated swinging/sliding doors (including compound doors with handles/glass and synchronized double doors).
* **Free 3D Rotation:** blocks and building tools support both world-aligned boxes (AABB) and arbitrarily rotated boxes (quaternion OBB) as well as convex polyhedra, with nearest-vertex grid snapping down to `0.01 m`.
* **10 Subspaces & 4D Portals:** up to 10 isolated worlds (`#0..#9`) connected via seamless recursive portals (up to 12 levels deep) that carry the player, 3rd-person camera, sunlight, point/area lights, reflections, cine-camera paths, and 3D spatial audio across dimensions.
* **Advanced Lighting & Rendering:** background baking of `RGBA16F` 2D lightmap atlases and 3D voxel probes, 1–2 bounce Global Illumination (GI), 2-cascade CSM shadows, Beer–Lambert–Bouguer colored stained-glass shadows, GPU Area Lights, multi-bounce mirrors ("mirror inside mirror"), HDR Bloom, Khronos PBR Neutral Tone Mapping, and FXAA.
* **Live Media on Surfaces:** static images (15 formats), animated GIFs, streaming videos (17 formats with FFmpeg decoding and network clock sync), and audio files (16 formats) with 3D spatial attenuation and sound propagation through portals.
* **Secure Multiplayer:** authoritative server with X25519 ECDH + ChaCha20-Poly1305 AEAD encryption, HMAC-SHA256 authentication with automatic password-hash rotation, Direct UDP (IPv4/IPv6/DNS SRV) + Epic Online Services P2P/Relay (room codes `ANT-XXXX` behind NAT without port forwarding), chunked streaming of large media files, and a dedicated headless server mode.
* **20 Languages** with automatic OS locale detection and full BiDi/RTL, CJK, Indic, and emoji shaping via `cosmic-text`.

---

## 2. Game Modes, Camera, and 10 Subspaces

### Game Modes (`Tab`)
* **Creative Mode:**
  * Free flight without gravity or collisions. The mouse wheel adjusts flight speed from `0.5` to `100.0 m/s` (default `5.0 m/s`).
  * Uses bright, even creative lighting so enclosed dark interiors remain easy to edit without waiting for lightmap rebakes.
  * Unlocks all 11 editor tools, the Material Palette (`X`), Sun Editor (`Ctrl+E`), Cinematic Camera (`C`), and subspace switching (`Alt+0..9`).
  * In multiplayer, admins and the world owner can toggle their personal mode (`Tab`) independently of the global world mode.
* **Adventure Mode:**
  * Enables continuous player physics (`PlayerPhysics` with substeps up to `1/120 s` and anti-tunneling): gravity, jumping, crouching (`1.8 m ↔ 1.2 m` with ceiling checks), sprinting, automatic step-climbing up to `0.6 m`, slope clamping, falling through ground holes and floor portals, and swimming/ledge-climbing inside low-density media (`density` `0.25..0.99`).
  * Equips a **flashlight** in the character's right hand; its range (`0 – 150 m`, default `15 m`) is adjusted with the mouse wheel (turns off at `<= 1.0 m`).
  * Activates the full lighting pipeline (baked lightmaps, GI, 3D probes, stained glass, and mirror reflections).
  * `LMB` interacts with doors (including handles/glass in compound door groups and sliding doors tucked inside walls via a 2× expanded interaction hitbox).

### Camera Views (`F5`)
Cycles through three `CameraViewMode` options:
1. **First Person (`FirstPerson`)** — standard eye view with inverted crosshair.
2. **Third Person Back (`ThirdPersonBack`)** — trailing camera showing the player's 3D model and nameplate.
3. **Third Person Front (`ThirdPersonFront`)** — front-facing view of the character.

Third-person cameras resolve wall collisions and seamlessly peer and pass through 4D portals.

### 10 Independent Subspaces (`Alt+0` .. `Alt+9`)
Every world contains **10 isolated layers (`#0..#9`)**. Each subspace has its own geometry, `10×10×10 m` spatial grid chunks, physics, `y = 0` ground plane, shadows, audio isolation, and independent sun/sky cycle (`SubspaceEnv`). Edits to `#0`'s sun settings propagate automatically to uncustomized subspaces `1..9`.

---

## 3. Non-Euclidean 4D Portals

4D portals seamlessly connect any two locations within the same subspace or across different subspaces at arbitrary orientations.

* **Paired Architecture:** portals are created in linked pairs (`1 cm` / `0.01 m` thick) consisting of a **Blue ("From")** side and an **Orange ("To")** side. Crossing a portal applies a rigid basis transform $M_{A \to B}$ to camera position, view angles, physics velocity, and aligns feet cleanly onto the exit floor.
* **Automatic Wall Cloning:** placing a portal in an opening or on a wall automatically detects surrounding structural walls in the source subspace and clones them around the destination portal in the target subspace with the doorway cleanly cut out.
* **Ground-Level Portals:** horizontal portals placed at `y ≈ 0` automatically stencil-cut the infinite ground plane and establish a virtual collision shaft so the player can fall or descend cleanly through the floor.
* **Cross-Portal Graphics, Light, and Audio:**
  * Recursive portal rendering up to depth `12` with stencil/scissor/clip-plane masking and local mirrors inside portals.
  * When a player straddles a portal threshold, their 3D character model and nameplate render simultaneously on both sides with matching clip planes.
  * Sunlight (including portal shadow cascades), point lights, GPU Area Lights, flashlights, and 3D media audio propagate through portals.
* **Portal Inspector (`X` while pointing at or selecting a portal):**
  * Independently select **From (Blue) (`0..9`)** and **To (Orange) (`0..9`)** subspaces (supports batch-editing multiple selected portals).
  * Selecting the same subspace on both ends displays a warning and an **Apply** button to convert the pair into a **same-subspace local teleporter** (offsetting the exit side by `1 m`).
  * Action buttons: **Swap Sides**, **Bidirectional** (toggles two-way traversal, visibility, and light flow), and **Split to Subspaces** (restores a local teleporter back into an interdimensional link).

---

## 4. Geometry, Materials, and World Physics

### Three Entity Geometry Types (`Entity`)
1. **AABB** — axis-aligned bounding box.
2. **OBB** — arbitrarily rotated box represented by a quaternion (`rot`). Snapping back to `90°` multiples automatically bakes the rotation back into a canonical AABB.
3. **Convex Polyhedron (`PolyhedronData`)** — arbitrary closed convex 3D mesh with per-face normals, materials, and explicit 3D UV axes (`uv_origin`, `uv_u`, `uv_v`). If sliced back down to a rectangular box, it automatically simplifies into an OBB.

### Properties and Limits
* **Per-Face Materials:** each of the 6 box faces (or `N` polyhedron faces) stores its own RGB color, `Alpha` opacity, `Emit` self-illumination (turns the face into a real light source), `Gloss`, `Reflectivity` (`>= 0.30` enables planar mirror reflections), texture (image, GIF, video, or audio), UV transform, and tiling flag.
* **Density (`0.0..1.0`):** values `< 0.99` (e.g., `0.25..0.95`) turn a block into a passable fluid/medium (such as water) with swimming physics, underwater attenuation, surface ripples, and Snell's law total internal reflection when looking upward from underwater.
* **1000 m Size Limit (`MAX_OBJECT_SPHERE_DIAMETER = 1000.0 m`):** every created, resized, merged, sliced, or cut object is checked using Welzl's exact `f64` minimum enclosing sphere algorithm. Operations exceeding `1 km` are blocked (`NOTIF_OBJ_TOO_LARGE`), while shrinking existing oversized objects remains permitted.
* **Mesh Optimization (`ChunkMeshBuilder`):** hidden interior seams between opaque blocks and shared faces between identical transparent water/glass media are automatically culled; coplanar and intersecting faces (including angled OBBs, polyhedra, and walls overlapping slid-open doors) are automatically recessed to eliminate Z-fighting.

---

## 5. Editor Tools (`Creative`)

### Shared Building Aids
* **Smart Cursor:** snaps to nearby geometry vertices within `0.2 m` (hold `Ctrl` to disable vertex snapping).
* **Three Grid Steps:** `0.10 m` (default, yellow ground crosshair), `1.00 m` (`Shift`, orange crosshair), `0.01 m` (`Ctrl`, cyan crosshair).
* **Live Guides:** hovering a block face displays yellow edge-distance rulers to all 4 edges; hovering `y = 0` draws a graduated metric ground crosshair with exact coordinates.
* **Free Tool Angle (`Alt+T`):** supported on `Wall`, `Box`, `Room`, `Strip`, `Cube`, `Cut`, `Slice`, `Portal`, and `Polyhedron`—lets you rotate the tool's construction plane using Arrow keys (`5°`, `Shift` = `15°`, `Ctrl` = `1°`, `Alt+Arrows` = local axes, `R` = `90°`, `Ctrl+R` = reset).

### All 11 Tools

| Key | Tool | Behavior |
| :--- | :--- | :--- |
| `Esc` / re-press tool key | **Select** | `LMB` selects object/group & highlights face; `Ctrl+LMB` multi-selects; `RMB` drag draws box-selection (left-to-right blue = enclosed only, right-to-left green = intersecting). |
| `1` | **Wall** | 2-click wall using `default_thickness` (pause menu slider `0.01..1.00 m`, default `0.10 m`); `Q` cycles axis constraint. |
| `2` | **Box** | 2-click box (if both clicks lie on the same plane, a 3rd step extrudes height). |
| `3` | **Room** | Same as `Box`, generating a hollow 6-wall room (floor, ceiling, 4 walls of `default_thickness`). |
| `4` | **Strip** | Multi-segment orthogonal polyline wall with clean L-corners and zero overlap: `LMB` adds points (magnet-snaps to start within `0.15 m`), `RMB`/`Backspace` undoes last point, double-click/`Enter` extrudes height. |
| `5` | **Cube** | `RMB` places a cube (inheriting the hovered block's `group_id`); `LMB` carves a cube (`Alt` cuts all overlapping blocks, otherwise respects selection). Size: `0.1 m` (default), `0.5 m` (`Shift`/`Alt`), `0.01 m` (`Ctrl`). |
| `6` | **Cut** | `Q` toggles **Rectangle** (2 clicks) and **1° Triangle** (3 clicks with `1°` angle/length quantization and angle arcs). Cuts blocks/groups (`Alt` cuts all connected blocks, including OBBs/polyhedra) or creates a ground hole (`is_hole`) when clicking `y = 0`. |
| `7` | **Slice** | Instantly splits the hovered object/group (or connected blocks with `Alt`) with a plane on `LMB`; `Q` toggles vertical/horizontal. Preserves UVs on AABBs, OBBs, and polyhedra. |
| `8` | **Polyhedron** | `LMB` places 3+ points (`RMB`/`Backspace` removes last point, `Q` cycles plane, `Alt+T` free angle); `Enter` creates a flat prism (`default_thickness`) or full 3D convex hull. |
| `9` | **Portal** | 2 clicks place a `1 cm` portal pair from current subspace `S` to `(S+1)%10` with automatic wall cloning; `Q` cycles plane axis. |
| `T` | **Door Creator** | `Q` toggles **Swing** vs **Slide**. Shows the closest hinge edge + yellow 90° swing preview arc, or slide direction quadrant (`90%` of width/height). `LMB` locks target (clicking an existing door removes its door state); `Enter` creates single, compound (frame/handle/glass group), or synchronized double doors. `Alt+RMB` tests any door in any creative tool. |

### `Select` Submodes and Operations
* **Move (default):** Arrow keys move selection along `XZ` / `XY` / `YZ` (`Q` cycles plane).
* **Resize (`E`):** Arrow keys extrude/shrink the selected face or `X/Y/Z` axis (`Q` toggles face vs axis; `Alt+Arrows` resizes symmetrically on all axes). Textures preserve world position and scale.
* **FreeRotate (`Ctrl+T`):** Arrow keys rotate around world axes by `5°` / `15°` (`Shift`) / `1°` (`Ctrl`), or local part axes with `Alt+Arrows`.
* **Additional Actions:** `R` rotates `90°`; `Ctrl+R` resets rotation to `0°` (`Shift+Ctrl+R` snaps to nearest `90°`); `F` mirrors; `G` groups/ungroups (preserving nested `group_history`); `Ctrl+M` merges touching aligned blocks; `Ctrl+C`/`X`/`V`/`Del` clipboard & delete (preserving local portal pairing); `Enter` on selected ground holes punches through all floor/ceiling layers in `Y ∈ [-0.2, +0.2]`; `Alt+T` toggles open/closed state on selected doors.

---

## 6. Material Palette, Media Textures, and UV Editor

### Material Palette (`X` / Eyedropper `Alt+X`)
* **Single `X`:** opens the palette (auto-selecting the hovered face if nothing is selected; opens Portal Inspector on portals).
* **Quick Double-Tap `X` (< 500 ms):** immediately applies the last brush settings without opening the UI.
* **Eyedropper (`Alt+X`, or `Ctrl+X` with empty selection):** samples color, texture, tiling, density, reflectivity, and volume from the hovered or selected face.

**Palette Controls (`ColorPicker`):**
* 2D HSV picker + Hue bar + 9 sliders: `Hue`, `Sat`, `Val`, `Opacity` (`A`), `Emit` (`E`), `Gloss` (`G`), `Dens` (`D`), `Mirr` (`M`), and `Vol` (`L` — video/audio playback volume).
* Editable **`Data`** field for direct entry/copying of numeric material values, **30 history slots** (with texture thumbnails and music-note icons for audio files), and **`Full`** / **`Tile`** toggles.
* **Media Loading:** large files exceeding `12 MB` (images/GIFs/audio) or `30 MB` (video) trigger `MediaCompressModal`, offering fast background compression via `ffmpeg` before loading.

### UV Editor (active while Palette is open)
* `W/A/S/D` — pan texture UV.
* `Arrow keys` — scale UV (`Shift` inverts scale direction, `Ctrl` uses fine step).
* `R` / `Ctrl+R` — rotate UV `+90°` / `-90°`.
* **`Ctrl+T` — Precision Texture Rotation Mode:** displays a 3D angle gizmo on the face; `←` / `→` rotate by `5°` (`15°` with `Shift`, `1°` with `Ctrl`), `Enter` confirms, `Esc` cancels.
* `F` / `Ctrl+F` — flip UV horizontally / vertically.
* `Delete` — clear texture; `Ctrl+Z` / `Ctrl+Y` — local palette undo/redo; `Esc` — close and revert unsaved session edits.

---

## 7. Cinematic Camera and Sun Editor

### Cinematic Camera (`C`)
* Supports unlimited camera paths (`M` opens the path manager), Catmull–Rom interpolation with speed-heatmap visualization, adjustable spline tension/continuity, and looping (`L`).
* **Portal-Aware Paths:** splines and playback seamlessly stitch across local and interdimensional 4D portals.
* Controls: `Enter` adds/edits/saves keyframe; `Del` deletes selected keyframes; `RMB` unlocks cursor for box selection; `Ctrl+A` selects all; `↑/↓` adjusts duration; `Ctrl+←/→` spline smoothness; `Ctrl+↑/↓` velocity smoothing; `Shift+←/→` reorders keyframes; `P` live preview; `F` cycles render FPS (`30 / 60 / 120`); `U` toggles player visibility during render; `C` renders an H.264 `.mp4` video via `ffmpeg` with progress bar (`Esc` cancels).

### Sun Editor (`Ctrl+E`)
* Per-subspace controls (`#0..#9`; admin-only in multiplayer): `↑/↓` adjusts time of day (`0..360°`), `←/→` adjusts azimuth (`0..360°`), `Ctrl+↑/↓` sets time speed (including reverse), `Enter` applies, `Esc` reverts.

---

## 8. Graphics Pipeline, Lighting, and Audio

* **Three-Tier Lighting Pipeline:**
  1. **Background Lightmap & Probe Baker (`LightmapBaker` / `LightmapManager`):** uses `rayon` to bake `2048×2048` 2D atlases (`RGBA16F` direct light + Contact AO, `RGBA8` sky visibility + sun openness, up to `16` layers) and 10 per-subspace `TEXTURE_3D` voxel probe grids for dynamic entities and players. Features 1–2 bounce GI, edge-aware À-Trous wavelet denoising, thin-wall (1–2 cm) leak clamping, Beer–Lambert–Bouguer textured stained-glass filtering, two-phase prioritized baking around camera/portals, incremental door rebaking, and strip-by-strip GPU staging (`512` rows/frame) to prevent frame hitches.
  2. **Async Light Worker (`LightWorker`, 10–120 Hz):** computes dynamic point lights (up to `32`, packing up to `11` nearest occluders per light), **GPU Area Lights** (up to `16` analytical rectangular emitters for large objects `> 3.5 m` and doors), AABB/OBB/polyhedron occluders, and cross-portal light propagation.
  3. **Real-Time Shadows (`ShadowSystem`):** 2-cascade CSM (`1024..4096`) with double-precision texel snapping, 3-pass colored stained-glass shadow maps, portal shadow cascade atlas, overhead sky map (`512×512`), and screen-space `32×32 px` light tile mask.
* **Reflections & Post-Processing:** hardware occlusion-queried planar reflections with up to 4-level mirror bounce, 5-mip HDR Bloom, Khronos PBR Neutral Tone Mapping, FXAA, procedural starfield, and two-layer clouds.
* **Audio Engine (`AudioEngine`):** `44.1 kHz` procedural synthesis for 11 UI/world sound events with two-pass RMS normalization + streaming spatial playback for video/audio textures (`50 m` range, inverse-square rolloff, stereo panning, and 1-hop `0.90` propagation through 4D portals). Outputs via WinMM `waveOut` on Windows and `pw-cat` / `paplay` / `aplay` on Linux.

---

## 9. Menus, File Browser, Player Profile, and Localization

* **Worlds Menu (`WorldsMenu`):** stores up to 40 recent worlds (`settings/recent_worlds.json`), lazily extracts `preview.jpg` thumbnails from `.ant` archives, supports world creation, launching (`Enter` / double-click), preview clearing, renaming, hiding, and deletion, plus automatic `60 s` background autosave.
* **File Browser (`FileDialog`):** list and grid views, drag-to-reorder and independently resizable 4 columns (`Name`, `Date`, `Type`, `Size`), drives/mounts and 6 OS user folders (`Desktop`, `Documents`, `Downloads`, `Pictures`, `Videos`, `Music`), background thumbnail worker, and live bottom-left preview pane (images, animated GIFs, video playback, audio playback/duration, `.ant` previews).
* **Player Profile & Customization (`PlayerSettingsMenu`):**
  * Nickname (validated to fit inside the 4-line overhead nameplate) and account password.
  * Two switchable 3D character models with a dual-axis rotatable live 3D preview:
    * **Robot (`Robot`)** — chamfered mechanical avatar with glossy visor and 6 presets.
    * **Furry (`Furry`)** — smooth lofted anthropomorphic model with tuft, cheek tufts, 5-layer oval eyes, 4 fur patterns (`Classic`, `TwoTone`, `Striped`, `Solid`), 6 species presets, and morph sliders (*Muzzle Length*, *Ear Size*, *Tail Size*).
  * Per-zone HSV/RGB color and emission controls across 4 material regions.
* **20 Languages:** `English`, `Русский`, `简体中文`, `繁體中文`, `Español`, `Português`, `Français`, `Deutsch`, `العربية`, `हिन्दी`, `日本語`, `한국어`, `Italiano`, `Türkçe`, `Polski`, `Українська`, `Tiếng Việt`, `Bahasa Indonesia`, `ไทย`, `বাংলা`.
* **Graphics & Controls Menus:** 4 graphics presets + 18 fine-tuning options; context-aware keybinding remapper with `L/R` modifier separation and master volume slider (`0..100%`).

---

## 10. Multiplayer and Dedicated Server (`serverhost`)

### GUI Hosting and Joining
* **Direct UDP:** supports IPv4, IPv6 (`[::1]:port`), domain names with DNS SRV (`_anterio._udp.<domain>`), live server ping, and `LAN` / `WAN (0.0.0.0:27015)` hosting with automatic LAN & public WAN IP detection (STUN/HTTP).
* **Epic Online Services (`P2P / Relay`):** works behind NAT without port forwarding; supports public or private rooms with `ANT-XXXX` codes, room browser, auto/forced relays, and live transport diagnostics.
* **Server Administration:** online player list with ping and subspace indicator, admin grant/revoke, kick, world `Creative / Adventure` toggle, personal admin mode (`Tab`), client-side world download, per-player selection locks, and automatic rollback of uncommitted live edits on disconnect.
* **Security:** ephemeral **X25519 ECDH** key exchange, **ChaCha20-Poly1305 AEAD** packet encryption with 256-bit anti-replay window, 4096-round password stretching, and HMAC-SHA256 challenge-response authentication. Clients store up to 16 previous password verifiers (`settings/player_auth_history.json`) for seamless auto-rotation; per-world accounts live inside `players.json` within `.ant`.

### Dedicated Console Server (`serverhost`)
Launch headless without a window or GPU using `anterio --serverhost` (or `anterio serverhost`).

**CLI Flags:**
* `--world <path>` (load `.ant`/`.json` or initialize a new world)
* `--name <name>`, `--password <pass>`, `--port <port>` (default `27015`), `--maxplayers <N>` (default `32`)
* `--lan` / `--wan` / `--eos` / `--eos-code <CODE>` / `--eos-public` / `--force-relays`
* `--mode <creative|adventure>`, `--autostart`

**Interactive Console Commands:**
`help`, `status`, `name <text>`, `password <pass|none>`, `port <port>`, `bind <lan|wan>`, `eos <off|public|private|relays_auto|relays_force>`, `maxplayers <N>`, `load <path>`, `save [path]`, `new [path]`, `mode <creative|adventure>`, `fog <m>`, `thickness <m>`, `sub <0..9>`, `time <0..360>`, `tilt <-89..89>`, `speed <-25..25>`, `sun [0..9] <time> <tilt> <speed>`, `admin <add|remove|list> [nick]`, `players`, `kick <nick>`, `say <msg>`, `start`, `stop`, `exit`.

---

## 11. File Formats, 3D Export, and Configuration

* **`.ant` Project Container (ZIP):** stores `scene.json`, deduplicated `textures/tex_*` (videos and compressed audio stored uncompressed via `Stored`; images and `wav`/`flac`/`aiff` via `Deflated`), embedded `players.json`, and `preview.jpg`. Plain `.json` projects are also supported.
* **3D Export (`ExportManager`):** exports geometry (AABBs, OBBs, convex polyhedra with UVs, and ground-plane cutouts for holes and floor portals) to **`.glb`** (glTF 2.0), **`.obj`**, and binary **`.stl`**. Multi-subspace worlds split automatically into `<stem>_sub{id}.<ext>`.
* **Settings Files (`settings/`):** `graphics_settings.json`, `controls_settings.json`, `language_settings.json`, `player_profile.json`, `player_auth_history.json`, `recent_worlds.json`, `file_dialog_settings.json`, and `servers.json`.

---

## 12. Complete Controls Guide (Default Bindings)

All controls can be customized in **Controls & Audio**.

### General & Movement
| Action | Default Key | Context |
| :--- | :--- | :--- |
| Move Forward / Backward / Left / Right | `W` / `S` / `A` / `D` | All 3D modes |
| Jump / Fly Up / Swim Up | `Space` | All 3D modes |
| Crouch / Fly Down / Dive | `LShift` | All 3D modes |
| Sprint | `Ctrl (L/R)` | Adventure |
| Flight Speed / Flashlight Range | `Mouse Wheel` | `Creative` & `CineCam` / `Adventure` |
| Toggle `Creative ↔ Adventure` | `Tab` | Gameplay modes |
| Cycle Camera View (1st / 3rd Back / 3rd Front) | `F5` | Gameplay modes |
| Pause / Cancel / Back to `Select` | `Esc` | All modes |
| Toggle Fullscreen | `F11` | Global |
| Quick Save | `Ctrl+Alt+S` | `Creative` / `CineCam` |
| Switch Subspace `#0..#9` | `Alt+0` .. `Alt+9` | `Creative` / `CineCam` / `SunEditor` |

### Editing Modifiers
| Action | Default Key | Purpose |
| :--- | :--- | :--- |
| Fine Grid & Step (`0.01 m` / `1°`) | `Ctrl` | Disables vertex magnet snap, fine increments |
| Coarse Step (`1.00 m` / `15°`) | `Shift` | `1 m` grid, `15°` angle step, `0.5 m` cube |
| Alt Modifier | `Alt` | Cut connected blocks, ground hole mode, symmetric resize, local rotation axes, door test (`Alt+RMB`) |
| Multi-Select | `Ctrl + LMB` | Toggle objects and faces in selection |

### Tools, Selection, and Palette
| Key | Action |
| :--- | :--- |
| `1` – `9`, `T` | `1` Wall, `2` Box, `3` Room, `4` Strip, `5` Cube, `6` Cut, `7` Slice, `8` Polyhedron, `9` 4D Portal, `T` Door Creator |
| `E` / `Ctrl+T` | Toggle `Select` submodes: `Resize` / `FreeRotate` |
| `Q` | Cycle axis/plane (or `Cut` shape, `Slice` orientation, `Door` Swing/Slide) |
| `Alt+T` | Free tool angle (or toggle open/closed on selected doors) |
| `Arrow Keys` | Move, resize, or rotate (in `FreeRotate` or Free Tool Angle) |
| `R` / `Ctrl+R` | Rotate `90°` / Reset rotation to `0°` (`Shift+Ctrl+R` snaps to nearest `90°`) |
| `F` / `G` / `Ctrl+M` | Mirror / Group-Ungroup / Merge touching blocks |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` / `Del` | Copy / Cut (Eyedropper if selection empty) / Paste / Delete |
| `Enter` | Punch layers by selected ground holes (`Select`) / Confirm (`Strip`, `Polyhedron`, `Door`) |
| `X` / `Alt+X` | Material Palette or Portal Inspector (double-tap `X` = quick paint) / Eyedropper |
| `C` / `Ctrl+E` | Enter Cinematic Camera / Open Sun Editor |

### UV Editor (while Palette `X` is open)
| Key | Action |
| :--- | :--- |
| `W` / `S` / `A` / `D` | Pan texture UV |
| `Arrow Keys` | Scale UV (`Shift` inverts; in `Ctrl+T` mode `←/→` rotate texture) |
| `R` / `Ctrl+R` | Rotate UV `+90°` / `-90°` |
| `Ctrl+T` | Toggle Precision Texture Rotation (`1° / 5° / 15°`) |
| `F` / `Ctrl+F` | Flip UV horizontally / vertically |
| `Del` / `Enter` | Remove texture / Apply palette |

### Cinematic Camera (`CineCam`) & Sun Editor (`SunEditor`)
| Key | Action |
| :--- | :--- |
| `Enter` | Add / edit / save keyframe (`CineCam`) or Apply (`SunEditor`) |
| `Delete` | Delete selected keyframes |
| `M` / `L` / `P` / `F` / `U` / `C` | Path list / Loop / Preview / Render FPS / Players in render / Render `.mp4` |
| `Ctrl+A` / `RMB` | Select all keyframes / Unlock cursor for box selection |
| `↑` / `↓` | Segment or loop duration (`CineCam`) / Time of day (`SunEditor`) |
| `←` / `→` | Sun azimuth (`SunEditor`) |
| `Ctrl+←` / `Ctrl+→` | Spline smoothness (`CineCam`) |
| `Ctrl+↑` / `Ctrl+↓` | Velocity continuity (`CineCam`) / Time speed (`SunEditor`) |
| `Shift+←` / `Shift+→` | Move selected keyframe earlier / later |

---

## 13. Building from Source and Epic Online Services Setup

### Prerequisites
* **Rust toolchain** (edition `2024`, [rustup.rs](https://rustup.rs/)).
* System OpenGL build dependencies (Windows SDK for `rc.exe` on Windows; X11/Wayland/OpenGL dev libraries on Linux).
* *(Optional for single-step Windows + Linux cross-builds via `build_release.bat`)*: **`zig`**, **`cargo-zigbuild`** (`cargo install cargo-zigbuild`), and the **`x86_64-unknown-linux-gnu`** target (`rustup target add x86_64-unknown-linux-gnu`).

### Epic Online Services Configuration (`eos_config.json` & EOS SDK)
In the public repository, `eos_config.json` contains empty placeholder fields and EOS SDK binaries are omitted (LAN and Direct UDP work out of the box without them). **To enable Epic Games Services rooms and P2P/Relay networking**, configure EOS prior to building:
1. Create a product in the **Epic Games Developer Portal** (`dev.epicgames.com/portal`) and obtain `product_id`, `sandbox_id`, `deployment_id`, `client_id`, and `client_secret` (with Peer-to-Peer policy and relays enabled).
2. Populate those fields in **`eos_config.local.json`** (untracked, takes priority at compile time) or **`eos_config.json`**, or set `ANTERIO_EOS_PRODUCT_ID`, `ANTERIO_EOS_SANDBOX_ID`, `ANTERIO_EOS_DEPLOYMENT_ID`, `ANTERIO_EOS_CLIENT_ID`, and `ANTERIO_EOS_CLIENT_SECRET`.
3. Download the official **EOS C SDK** `.zip` from the Developer Portal and drop the archive into `third_party/eos/` (or place `EOSSDK-Win64-Shipping.dll` / `libEOSSDK-Linux-Shipping.so` into `third_party/eos/` or the repository root; you can also pass `ANTERIO_EOS_SDK_URL` / `ANTERIO_EOS_SDK_DIR`). `build_release.bat` / `build_release.sh` automatically extract the libraries, and `build.rs` embeds the obfuscated credentials, EOS SDK, and Zlib-compressed `ffmpeg` (auto-downloaded into `third_party/ffmpeg/`) into the release binary.

### Build & Run Commands

```bash
# Debug build & run
cargo run

# Release build for the host OS (embeds EOSSDK and ffmpeg)
cargo build --release

# Launch the dedicated console server
cargo run --release -- --serverhost --world my_world.ant --wan --autostart

# Build standalone Windows + Linux release binaries into dist/ (from Windows)
build_release.bat

# Run the full unit and integration test suite
cargo test
```

> `build.rs` supports `ANTERIO_EMBED_EOS_SDK=0|1` and `ANTERIO_EMBED_FFMPEG=0|1` overrides. `[profile.release]` enables `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, and `panic = "abort"`.

---

## 14. Architecture and Project Structure

```text
anterio/
├── src/
│   ├── main.rs / lib.rs / window.rs — entry point (GUI & --serverhost), winit + glutin OpenGL 3.3 window
│   ├── app.rs                       — main loop, UI states, tools, portal rendering, media streaming
│   ├── config.rs                    — engine limits (1000 m sphere, shader budgets) & GraphicsSettings
│   ├── controls.rs                  — context-sensitive input & chord binding system
│   ├── i18n.rs + i18n_lang_*.rs     — 20-language localization (10 dictionary modules)
│   ├── audio/mod.rs                 — procedural SFX synthesis & 3D spatial mixer (WinMM / PipeWire / Pulse / ALSA)
│   ├── camera/                      — fps_camera.rs, cine_camera.rs (splines & 4D portal stitching)
│   ├── io/                          — project_file.rs (.ant/.json), export_3d.rs (.glb/.obj/.stl), video_export.rs (.mp4)
│   ├── math/                        — ray.rs (AABB/OBB/polyhedra/Welzl sphere), grid.rs, spline.rs, matrix.rs
│   ├── net/                         — crypto.rs, protocol.rs, transport.rs (Renet + UDP/EOS), eos_*, server.rs, client.rs, headless.rs, address.rs, auth_store.rs
│   ├── physics/player_physics.rs    — swept & SAT physics, step climbing, swimming, holes, and portal transitions
│   ├── render/                      — shader.rs, lightmap.rs, shadows.rs, postprocess.rs, player_model.rs, texture_manager.rs, text.rs, buffer.rs, sky.rs, floor.rs, batch_renderer.rs, sprite_renderer.rs, cube_renderer.rs, profiler.rs
│   ├── scene/                       — entity.rs, scene.rs, chunk.rs, spatial_grid.rs, undo.rs, light_worker.rs
│   ├── tools/                       — wall_box_room.rs, strip.rs, cube.rs, cut_slice.rs, polyhedron.rs, portal.rs, door.rs
│   └── ui/                          — worlds_menu.rs, file_dialog.rs, color_picker.rs, player_menu.rs, network_menu.rs, controls_menu.rs, portal_inspector.rs, cine_menu.rs, media_modal.rs, hud.rs, widgets.rs, net_widgets.rs
├── tests/                           — 21 integration test suites (test_stage1 .. test_stage22)
├── third_party/                     — ffmpeg (auto-downloaded) and optional eos/ SDK binaries
├── build.rs                         — embeds icon.ico, EOS keys, EOSSDK, and Zlib-compressed ffmpeg
├── build_release.bat / .sh          — release build scripts producing dist/anterio.exe and dist/anterio
├── Cargo.toml                       — dependencies and release optimization profile
└── eos_config.json                  — Epic Online Services configuration (populated before build)
```
