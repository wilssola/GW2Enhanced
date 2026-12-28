# DLAA and DLSS

Two switches at the top of the Graphics tab, one at a time, both off by default. They need an NVIDIA RTX graphics card.

- **DLAA** (`dlaa=1`): NVIDIA's DLSS at the screen's own resolution, as the antialiasing of the 3D scene. It costs GPU time.
- **DLSS** (`dlss=1`): the engine draws the 3D scene smaller and DLSS makes the screen's picture of it. The interface keeps its full
  resolution. It takes work off the graphics card, so it can only raise the frame rate where the card is the limit; in crowded places the
  processor often is. `dlss_mode` is `quality` (default, 1/1.5 of each side), `balanced` (0.58) or `performance` (0.5).

If both keys are 1, DLSS wins. They have nothing to do with DLSS 5, and frame generation is not part of this.

## Using it

1. Install the `All` or the `Graphics` package: NVIDIA's `nvngx_dlss.dll` comes with it, in `GW2Graphics`. For a build of your own see
   [NVIDIA's library](#nvidias-library).
2. In the game's graphics options set Antialiasing to None. For DLAA also set Render Sampling to Native; DLSS chooses the size itself.
3. Turn on "DLAA on" or "DLSS on".

They work with "Graphics on" off, and together with every effect when it is on. The mod's own SMAA rests while one of them runs (a second
pass would only soften the picture); its sharpening stays.

On Linux, Proton has to offer NVIDIA's API to the game.

### When a box is locked

A box whose needs are not met is off and locked, and the reason is below it. The player's choice stays in `config.ini` and comes back by
itself.

| Reason | Which | How it is known |
|---|---|---|
| no RTX card, an old driver or Windows, `nvngx_dlss.dll` missing | both | NGX's own answer (`NVSDK_NGX_D3D11_GetFeatureRequirements`), asked once, on a thread of its own (`ngx.rs`) |
| the game's Antialiasing is not None | both | the frame: SMAA has passes between the combine and the copy, FXAA is a pixel shader (`8857d659`) |
| the game's Render Sampling is not Native | DLAA | the frame: the size of the scene, except while DLSS sets it |

The last two are read from the frames (`runtime/src/gameoptions.rs`). Another choice counts after 30 frames in a row that show it; frames
without a 3D scene (loading screens, the map) change nothing. The log has a `game options:` line at each change.

### "Restart the game to see the effects."

The effects need the scene in float, and the engine makes its render targets when the game starts. If "Graphics on" is turned on later, the
panel says so until such a scene exists. The engine also makes them again when the size of the scene changes, so DLSS or Render Sampling can
bring the effects without a restart.

## NVIDIA's library

`nvngx_dlss.dll` (59 MB) is not in this repository. `graphics\scripts\fetch-dlss.ps1` downloads it and its license from
[NVIDIA's repository](https://github.com/NVIDIA/DLSS), pinned to a version and checked by SHA-256, into `graphics\vendor\dlss`.
`scripts\package.ps1` runs it and puts both files in the `GW2Graphics` folder of the `All` and `Graphics` packages, from where the installer
copies them into the game. For a build of your own, run the script and copy the DLL there.

**Whoever publishes a package with it has to read and accept [NVIDIA's license](https://github.com/NVIDIA/DLSS/blob/v310.9.16/LICENSE.txt)
first**, and check the rules of the site it goes to (Nexus Mods asks for the owner's permission for files made by others). The Graphics tab
has a line of credit. Without the file nothing breaks: the two boxes are locked and say that it is missing.

## How it works

The crate `graphics/antialias` (`gw2antialias`) does the work; `runtime/src/antialias.rs` hands it the calls that `d3d.rs` hooks.

| File | What |
|---|---|
| `antialias.rs` | the choice between the two, the start and end of a frame |
| `dlaa.rs`, `dlss.rs` | what belongs to only one of them |
| `scene.rs`, `frame.rs`, `picture.rs`, `edges.rs`, `output.rs` | both: the passes of a frame, the movement of the picture, the inputs, the result |
| `finished.rs` | both: the engine's finished picture and the draw that puts it on the screen |
| `float_scene.rs` | both: a scene the mod keeps in float |
| `movers.rs`, `objects.rs`, `vstwin.rs`, `dxbc.rs` | both: the vectors of characters and objects |
| `render_scale.rs` | DLSS: the size of the scene |
| `ngx.rs` | NVIDIA's library: the driver's `_nvngx.dll`, called without the SDK's static library |

**Movement.** The viewport of the opaque and the effects pass is moved by part of a pixel each frame (`RSSetViewports`); no constant or
shader of the engine changes. A viewport moved left or up leaves the last column or row undrawn, which `edges.rs` fills from its neighbour.

**Vectors.** The camera's come from the depth and the view-projection matrix of this frame and the last, read from the vertex constants.
Characters and moving objects are drawn once more, with a copy of the engine's vertex shader that also gives the last position
(`vstwin.rs`). Each draw is paired with the same one of the last frame. Animated meshes alternate between two vertex buffers, so what is
left over is paired by its vertex shader and index count.

**Where the picture is made.**

| | Scene in 8 bits | Scene in float (Graphics on) |
|---|---|---|
| DLAA | at the end of the effects pass, back into the same target | from the finished picture |
| DLSS | from the finished picture | from the finished picture |

The finished picture is the one after the engine's bloom, tone and combine. The first draw of the interface's pass copies it to the
screen's target (or enlarges it), and what was in that target before is lost. So the result goes in right after that draw, before
anything of the interface. In float the library must not run earlier: the effects take their light from pixels far brighter than white, and
it dims small ones among them, which would weaken bloom and halo.

**The size of the scene.** The engine's Render Sampling knows 0.7, 1 and 1.5. `render_scale.rs` sets other values through the engine's own
function, between two frames, and gives the player's value back when DLSS goes off. The functions are found by signature. Without them
(after a patch) the modes do not work, the panel says so, and Subsample can be used instead.

**The effects and a smaller scene.** The classifier knows two sizes (`classify::Sizes`). What is measured in pixels follows the screen, not
the scene, so that a mode does not change the look: the halo, the local tone mapping and the engine's bloom blur (`bloomblur.rs`, a
substitute for `b73c3be3` only while the scene is smaller). The world's textures get NVIDIA's mip bias (`aniso.rs`).

## Checked in the game

On one computer (an RTX card, 2560x1440, Linux with Proton), one place, 2026-12-28, over several starts of the game:

- Average brightness of the picture against both off, scale 0 to 255: within 0.3 in DLAA and the three modes, with Graphics on and off.
  Small, very bright spots can differ more (about 5).
- With the camera still the picture moves at most 0.02 of a pixel from frame to frame.
- The rim light marks the same characters in every mode.
- Every choice of Antialiasing and Render Sampling locks and unlocks the boxes as described above, also while DLSS runs.

Not checked: Windows, the frame rate, HDR output, the fur's strands (they were not drawn in that place, with DLAA and DLSS off either), and
the package with the translation and the textures.

## Known limits

- The game's own depth of field works in pixels of the smaller scene, so its blur is wider with DLSS. The same holds for the reach of the
  mod's reflections and sharpening.
- Only what has a skeleton or a place of its own gets vectors of its own; effects such as particles have the camera's.
- The interface is not touched, and neither are screens without a 3D scene.
