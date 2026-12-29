# Terra | A living planet from orbit to the forest floor

**Active roadmap • 16 December 2026 • [01 baseline](PLAN-01-RESULTS.md) • [02 flight guidance and landing trials](PLAN-02-RESULTS.md)**

Open on a planet with weather moving over it. Low cloud pours through a gap in
a coastal range. A high veil catches the last light beyond the terminator.
Fly toward that gap. The cloud bank grows into towers, the sun disappears,
and the ground comes back into view through broken mist. Below, a river winds
across a gravel plain into a shallow green sea. Land on the dry side. Hear the
water, walk beneath the trees, turn around and recognize the gap.

Pull back. Advance a million years, then fifty million. Watch the mountains
rise and wear down, the river find a new outlet, the forest retreat or follow
the rain. Return to the same latitude and longitude. The evidence of what
happened should be visible in the land.

**The goal is an extraordinary 3D planetary simulator that is a joy to fly,
walk through and watch evolve.** The terrain, weather and passage of time
are the experience. A particular seed may never produce the scene above.
Find and document where each phenomenon actually occurs. Never hand-paint a
hero valley or script a geological event into a benchmark.

### What gets built first

1. Make the globe irresistible, the controls obvious and the descent seamless.
   Prototype spatial audio on that first flight and refine it throughout.
2. Give clouds depth, light, motion and shadows from space to beneath the deck.
3. Give continents, mountains, valleys, rivers, ice and coasts distinct,
   Earth-like forms that survive close inspection.
4. Make the last hundred metres as compelling as the first twelve thousand
   kilometres. Build rich ground, forests, water, sound and responsive movement.
5. Make deep time visible, comparable and scientifically defensible.
6. Prove the result on unfamiliar worlds and ordinary hardware. Only then
   revisit foundations for medieval settlements.

No civilization implementation in this programme. No settlement schemas,
populations, roads, economy or NPC simulation. Keep the atlas, headless
science, free exploration and paused start. The river journey below is a
playability test, never a mandatory quest. A journal is optional later.

## Starting point and priorities

Read the working tree before each session. The baseline includes the walking
terrain and continuous navigation changes on top of `9a32374`. Earlier visual
experiments can be read with `git show 9a32374:PLAN-RESULTS.md`. Do not restore
the retired plans over current work.

| Already present | Gap to close | First owner |
| --- | --- | --- |
| One 4,200 m cloud shell fades away below 5,300 m and casts no shadows | Weather must surround the camera, light the landscape and stay coherent from space | `clouds.rs`, `clouds.wesl`, `lighting.rs` |
| One camera from orbit to a 1.68 m eye height, with a landing hold and transported horizon | A newcomer needs to understand a hold, choose a safe bank and recover when blocked | `terra-app/src/camera.rs`, `ui.rs` |
| An automated descent, short walk and ascent | The walk gate checks 0.5 m of progress after 1.4 s. It cannot establish that a 200 m excursion works | `terra-app/src/lab.rs` |
| Displayed ray hits, physical cell fields, canonical water and basin data | A player needs a readable answer to “where does this go?” and a way back | `ui.rs`, `terrain_render.rs`, `terra-landscape/src/macro_drainage.rs` |
| Filtered walking relief, shore berms and inferred channels | Recognizable banks and outlets across scales, including the old 1,880 km shoreline case | `regional.rs`, `surface.rs`, `cut.rs` |
| Ground cover, trees, rocks, shadows and material detail | Existing forest crops show similar blade clusters, simple trunk bases and broad uniform shadow. Test these in motion | `vegetation/ground_cover.rs`, `vegetation/mesh.rs`, `ground_surface.wesl` |
| Checkpoint v1 preserves world UUID and a deployment flag for a particular marker | User observations need independent identity, history and safe return | `terra-core/src/checkpoint.rs`, `simulation.rs`, app worker and UI |

Paths beginning with a crate are relative to `crates/`. See the
[architecture map](docs/02-architecture.md) for ownership. A historical
image suggests a question. Only a fresh paired run can settle it.

### Release order and dependencies

| Slice | Sessions | Playable result | Gate |
| --- | --- | --- | --- |
| A. First impression | 01–03 | An inviting globe, legible controls, grounded daylight | Cold start and slow uninterrupted descent recorded |
| B. Weather | 04–07 | Fly above, through and beneath one weather system | Matched cloud-on/off flight, shadow and Max recovery |
| C. Earth-like land | 08–11 | Distinct provinces, mountain chains, shores and connected rivers | Survey metrics, topology, hero and held-out views |
| D. Life at eye level | 12–14 | Convincing water, soil, woodland and local sound | Ground walk, reverse flight, rebase and seasonal comparison |
| E. Freedom to explore | 15–17 | Walk a bank, leave it and find it again | Full pilot route without forced poses |
| F. Millions of years | 18–20 | Watch and explain a changing landscape | Matched time series, checkpoint replay and physical budgets |
| G. Release | 21–22 | Smooth, scalable, repeatable exploration | Performance matrix and unassisted playtest |

Each number is one bounded objective. Take individual experiments within it
as separate sessions when needed. Record a result before moving on. Start
collecting time series in 01 and testing movement in 02. Fix a control or
frame-pacing regression where it first appears. Never wait for E or G to
restore playability. After 03, terrain work can proceed independently of
expensive cloud experiments. If volumetrics miss budget, ship the improved
low-cost sky and continue with land. If scope shrinks, cut the notebook,
extra effects and new simulation physics first.

## A. First impression

### 01 • Establish the journey and its failure points

**First change** — collect a reproducible baseline before changing rendering.

1. Run the short matrix below. Preserve manifests, stage logs, rays, uncropped
   images and the exact source state. Check that requested and actual viewports
   match. Record cold start, first globe, first usable input and settled cut.
2. Capture the same fixed-sun route with and without clouds. Include the
   horizon, zenith and a look back after passing through the deck. Record
   every abrupt change in exposure, detail, silhouette, motion or control.
3. Freeze a contact sheet with a wide globe, low orbit, oblique mountain,
   weather crossing, river, forest floor, bare bench and glacier. Keep a
   full-resolution frame beside each crop. Add a short motion sample or
   frame sequence through every transition.
4. Generate the age series in F for one stable location and one active
   boundary. Keep these inputs fixed for all following comparisons.
5. Play from a normal launch with no lab driver. Record time to look, steer,
   slow down, land, inspect and lift off, plus every confusing input.

**Exit** — publish the baseline sheet, frame distributions, three worst
transitions and the first change to test. Keep failed images. A time-out is a
result. A screenshot alone cannot pass a motion gate.

### 02a • Make the first minute understandable

1. In `ui.rs`, put one contextual instruction next to clearance and speed.
   Start with “Right-click to look · Q to descend”. Once captured offer F to
   inspect and Esc to release. Fade guidance after the action succeeds.
2. Derive a reason from the actual movement decision in `CameraRig::pilot`.
   Distinguish refining, wet ground, steep slope, trunk, shelter and Max.
   After sustained blocked input show the smallest useful remedy, for example
   “Water below · E to rise” or “Pause to refine the landing area”.
3. Keep world time and visible terrain time legible when the atlas is folded.
   Suppress guidance in clean captures. Respect Tab, keyboard focus, pointer
   capture and text entry. Keep scientific details one expansion away.
4. Give the inspection panel a first line such as “River · 0.6 m deep” only
   when a displayed hit supports it. Group elevation and water separately from
   cell averages. Show missing data explicitly. Audit the reach branch that
   currently unwraps a basin before exposing more combinations.

**Exit** — test all reasons with synthetic inputs, including recovery to clear
ground. Type in a checkpoint path with movement keys. Confirm no accidental
movement, pause, pick or pointer capture. Review at 1280×800 and high DPI.

### 02b • Fly anywhere without a mode switch

**Non-negotiable journey** — start at 12,000 km, pick an arbitrary direction,
dive obliquely, turn back through cloud, skim a ridge, settle on dry ground,
walk, then rise straight back to orbit. No loading screen, cut, camera swap,
automatic tour, forced landing pad or compulsory button to change modes.
Repeat away from every scenic bookmark.

1. Instrument requested velocity, actual displacement, support radius, eye
   clearance, heading, pitch, input age and first usable landing tile. Record
   against wall time during motion, including a missed frame. Test 30, 60
   and 120 Hz input sequences with identical total commanded motion.
2. Keep one planet-fixed eye and transported horizon. Test the current
   clearance-speed curve, 2–12 m walking blend and 4–75 m speed transition
   before tuning. Give scroll a readable speed multiplier and easy reset.
   Apply short easing to speed changes only. Mouse look, release, braking
   and reversing must feel immediate. Offer sensitivity, invert Y, reduced
   motion and a way to stop without reacquiring the pointer.
3. Predict a short corridor of future ground using heading, velocity and
   measured p95 tile readiness. Start with a horizon clamped to 0.25–2 s.
   Prioritize support under the pilot, then the projected landing area,
   then distant detail. Cancel obsolete prediction after a sharp turn.
   Retain a complete balanced cut and reserve nearby coverage behind the eye.
4. Brake progressively as available terrain runs out. Keep the hard safety
   floor until verified support exists. Preserve lateral movement and escape
   upward while waiting. Skimming wet terrain must never force walking.
   Remove visible holds through earlier preparation, never by bypassing safety.
5. Stress a diagonal canyon crossing, pole, cube edge, full-speed reversal,
   128 m and 4,096 m origin shifts, low frame rate, resize and loss of focus.
   Check for frozen controls, pitch flips, near-plane clipping, terrain passing
   through the eye, wind bursts and shadow jumps at every transition.

**Exit** — three uncut round trips, including one unscripted landing. Zero
missing nadir coverage on valid ground rays. Proposed targets on reference
hardware are p95 input-to-camera-update within one displayed frame, no
camera discontinuity on rebase and no visible landing stop at ordinary speed
on a warm route. Measure cold, boosted and Max holds separately. A visible
pause on a normal descent stays open even when collision safety passes.

### 03 • Establish daylight and planetary scale

- Lock FOV, exposure, sun direction, viewport and seed for comparison. Review
  the current Game light blend over 40–200 km separately from the calendar
  sun. Keep a useful survey view and a physically timed sunrise available.
- In `lighting.rs` and `sky_composite.wesl`, inspect clear-air radiance before
  grading. Capture noon rock, dark canopy, bright snow, the limb, twilight and
  the night hemisphere. Track luminance percentiles and clipped pixel fractions
  in fixed regions. Check sky transmittance against terrain at the horizon.
- Make foreground contrast, successive ridge haze and the thin orbital limb
  read at once. Avoid a global veil over nearby surfaces. If adaptation is
  needed, cap its range and rate, freeze it for comparisons and guard transitions
  between bright water and canopy. Provide a fixed exposure option.
- Verify direct light, sky fill and contact under foliage independently. Change
  one term per pair. Preserve linear HDR composition through the cloud pass
  and apply the display transform once.

**Exit** — rotate a full horizon at ground, 10 km and low orbit. Review bright
and dark transitions in motion. No sudden light switch, stripe, black daytime
mountain face, washed-out cloud highlight or luminous night ocean. Keep a
cloud-free control for every later lighting decision.

## B. Weather you can fly through

The existing shader shapes noise with weather and wind on a thin shell. Its
altitude fade is visible by design. Build a common atmosphere and weather
representation that works from either side and inside it. Keep the old path
available for comparison during development.

### 04 • Give weather a coherent shape

1. In `clouds.rs`, sample cloud fraction, moisture, precipitation and tangent
   wind into a modest filterable planet-fixed coverage field. Prototype at
   128² samples per face. Duplicate edge support or sample across faces.
   Validate all face joins, poles, units and interpolation before shading.
2. Derive continuous weights for low stratus, broken cumulus, vertically
   developed cloud and thin high wisps. Start with visual altitude envelopes
   of 0.5–2.5, 1–5, 2–11 and 7–12 km above sea datum respectively. Adjust for
   terrain smoothly. Allow a ridge inside cloud. Clip density inside solid
   earth. These are rendering hypotheses, not new measured climate fields.
3. Shape long systems with transported wind, clustered coverage with moisture
   and detail with band-limited erosion noise. Reserve clear sky. Check the
   area average against input cloud fraction across wet, arid and polar bands.
   Avoid a universal field of evenly spaced white blobs or fabricated cyclones.
4. Anchor detail in stable planetary coordinates with local precision. Derive
   advection from simulation time and wind with bounded periodic phase blending.
   Freeze the weather at pause. Keep parallax during camera motion. At large
   time jumps invalidate stale history and reveal the new field when ready.
5. Retain independent weather updates. Validate generation and UUID on every
   completion, including reloads of the same world. Bound in-flight updates
   and blend compatible fields only. No solid rebuild from a weather change.

**Exit** — fixed-pose clear, overcast, broken and high-cloud examples with
geographic coordinates. Record coverage histograms and before/after refresh
frames. No grid outline, seam, looping snap, camera-locked noise or apparent
wind from a rebase. Test pause, resume, reload and changing the overlay.

### 05 • Render volume above, inside and below

1. First prototype a constant-density curved slab. Intersect the view ray
   with outer and inner spheres, sort positive intervals, clip against opaque
   scene distance and the planet. Handle tangent rays, inside starts and peaks
   above cloud base. Compare transmittance with the analytic homogeneous case.
2. Integrate front to back in linear radiance. Accumulate scattered light and
   remaining transmission. Stop below 1% transmission. Skip empty spans using
   coverage bounds. Scale step length with distance and limit the horizon path.
   Prototype half linear resolution with 24–48 primary samples and 4–6 light
   probes in dense regions. Measure before adding further samples.
3. Add self-shadow, bright sun-facing rims, cool skylight underneath and a
   bounded multiple-scattering approximation. Avoid treating the base as a
   black ceiling. Match aerial perspective on the clear segment before and
   beyond the cloud. Verify mountains occlude the far bank correctly.
4. At orbital distance integrate the same coverage into a cheap optical-depth
   approximation. Crossfade by projected footprint using common density and
   light. At ground retain visible undersides on the inexpensive path. Never
   remove all weather at a fixed altitude simply because the pilot descends.
5. Add depth-aware reconstruction before temporal reuse. If needed, reproject
   history with previous camera transform, origin delta, wind and estimated
   cloud depth. Reject disocclusions, sharp weather changes, resolution or
   generation switches and teleports. Clamp outliers. Compare with history off.

**Exit** — inspect a continuous descent through 12, 8.3, 5.3, 4.2, 2 and
0.1 km above sea level over low terrain. Turn around inside the deck. Repeat
toward the sun and against dark mountains. Reject silhouette halos, trails,
sudden disappearance, double fog, near-plane holes and opaque horizon walls.
Record actual samples, active resolution, history rejection and image cost.

### 06 • Put cloud shadows on the same planet

- Project integrated opacity along the sun onto a coarse global field and,
  only if needed, a camera-near higher-resolution region. Stabilize texels in
  geographic space. Bound low-sun projection and handle the night side.
- Sample direct-light attenuation consistently on land, grounded ice, water
  and vegetation. Retain diffuse sky illumination. Keep the sun glint aligned
  with holes in cloud. Avoid darkening sky fill twice.
- Trace a single isolated cloud and compare its shadow centroid to the
  intersection of the sun ray with terrain. Move the camera while paused,
  then the weather with the camera fixed. Check a ridge and both sides of a
  cube edge. Record offsets in projected texels and visually inspect softness.
- If affordable, add localized rain shafts beneath precipitating regions.
  Drive the sound envelope from the same local input. Defer droplets and
  lens effects until rain, shadows and terrain agree.

**Exit** — the same bank casts the same shadow through a turn and rebase.
Aim for centroid error within two shadow texels on the isolated control.
No shadow in clear weather or when clouds are disabled. No terrain rebuild.

### 07 • Scale weather without breaking flight

| Proposed mode | Rendering policy | Fallback test |
| --- | --- | --- |
| Off / diagnostic | No cloud draw or residual attenuation | Matched clear frame and overlay |
| Low | Filtered layered coverage with underside and cheap interior extinction | Ground-to-orbit continuity |
| Balanced | Half-resolution volume near the viewer, integrated far field, coarse shadows | Normal pilot route |
| High | More light samples, finer shadow field and improved reconstruction | Sunset, mountain crossing, rotation |
| Max | Release weather resources, no cloud sampling, jobs or history | Six roots, then pause and repopulate |

Use sustained cost and hysteresis for any automatic adjustment. Reduce light
samples, shadow update rate and working resolution before removing weather
features. Prevent toggling every frame. Keep deterministic fixed quality in
the lab. Display the active fallback. Verify both the main and photo camera.
Compare memory after ten on/off and Max cycles against the first warmed cycle.

**Exit** — choose the default from measured image quality and motion cost.
A still with beautiful clouds and a stuttering descent fails. Keep cloud cost
separate from the no-cloud baseline.

## C. Earth-like land at every scale

### 08 • Establish a terrain reference set

- Freeze a rocky shelf, wet hills, dry basin and ice margin using the terrain
  survey path. Add a young fold belt, old rounded upland and wide floodplain.
  Record centre, extent, orientation, seed, age, sampling and sea datum.
- Compare with appropriately licensed real elevation and drainage windows
  from analogous environments. Check rights and redistribution terms before
  obtaining assets. Keep provenance and processing steps. If external data is
  unavailable, report internal comparisons only and leave calibration open.
- Match projection, extent, resolution, filtering and water masks. At 250 m
  and 1 km filtering compare relief percentiles, slope versus contributing
  area, ridge orientation, drainage density, sinuosity and shoreline length
  at the same ruler size. Track the area of unnaturally flat and extreme slopes.
- Review grayscale hillshade from opposing suns, cross sections and a moving
  low flight before colouring. Reserve seed 91007 at 73 Myr for evaluation.
  Select its windows by recorded geographic criteria before tuning. Never
  optimize against those held-out images.

**Exit** — a reference sheet and ranked discrepancies by landform. Predeclare
which metric should move and which must stay stable. Realism means a range of
credible shapes. Avoid fitting every mountain range to a single example.

### 09 • Build recognizable mountain ranges and lowlands

1. Inspect `macro_terrain.rs` and `macro_spline.rs` against the worst window.
   Distinguish a physical-grid triangle, interpolation overshoot, structural
   relief, short-wave detail and LOD loss by disabling one contribution at
   a time in a diagnostic run.
2. For directional artifacts test the unused off-diagonal strike terms in a
   local tangent frame. Compare ridge direction around a pole and across
   faces. Suppress unstable orientation when principal values coincide.
3. Connect main divides to spurs, saddles and tributary valleys. Vary ridge
   sharpness with deformation and erodibility. Protect broad basin floors,
   long coastal plains and subdued old terrain. Avoid extra noise everywhere.
4. In `regional.rs`, tie talus aprons, rock exposure and soil accumulation to
   local grade and curvature. Fade displacement at sharing boundaries and
   filter by represented spacing. Preserve parent controls and coast signs.
5. Before adopting any alternate reconstruction, compare the same physical
   snapshots, basin receivers, spill heights, dry area, mixed-level seams,
   heights under plants and collision. If geography or compatibility changes
   beyond the approved scope, keep the experiment isolated for review.

**Exit** — at least two mountain provinces and one plain can be distinguished
in neutral hillshade and natural light. Target closer agreement on the chosen
reference metrics without damaging the held-out controls. Report all deltas,
including worse ones. No physical history or RNG draw changes.

### 10 • Diagnose the coast before spending more triangles

1. Reproduce the old white/blue edge using the exact zoom direction below.
   Capture the initial settled pose separately from the 290 km route end.
   The default year-zero `orbit` at the same height is a different test.
2. On a fixed crop trace visible water boundaries against canonical wet/dry
   crossings from rays at the same pose. Log missing hits and ambiguous grazing
   rays separately. Overlay patch edges, levels and water coverage for review.
3. Classify each defect. If the canonical contour itself is angular, investigate
   the parent surface. If a drawn crossing misses it, inspect mixed-cell
   clipping and stitched edges. If geometry agrees but colour jumps, inspect
   atlas sampling, cover and shader masks. Change only the responsible layer.
4. Try one bounded correction. For geometric error, spend existing splits on
   the largest projected crossing errors and maintain a balanced complete cut.
   For a mask error, compare land-only, water-only and composite coverage in
   the lab. Retain the previous cut while staging. Avoid global tessellation
   increases and an independent shader coastline.
5. Repeat at 800×800, 1600×1580 and on an unseen coast. Pan through the seam,
   reverse and settle twice. Compare patch counts, build latency and memory.

**Exit** — report median, p95 and maximum nearest contour distance in pixels
in both directions, plus unmatched components. Proposed p95 goal ≤2 px on
resolved, non-grazing crossings. No cracks, false islands, lost lakes or
shoreline sign violations. Retain a failed crop if the target is missed.

### 11 • Follow water from divide to sea

1. Walk the receiver graph and pair it with longitudinal profiles of bed,
   water level, width and contributing area. Flag uphill segments, duplicate
   outlets, lost tributaries and disconnected wet spans. Distinguish actual
   dry reaches and storage from rendering holes. A core lake basin number
   and macro basin number can mean different things. Keep their provenance.
2. Improve `channel_direction` and `corridor` only where profiles justify it.
   Pin endpoints and confluences, limit meander amplitude by valley width,
   reduce it in steep confined channels and maintain downstream grade.
   Add asymmetric cut banks, point bars and floodplain terraces where slope
   and available space permit. Never fork a decorative stream from the shader.
3. At the mouth, test the last river sample, first ocean sample and adjacent
   dry shoulders together. Preserve lake spill controls and a continuous level
   where appropriate. Test river, lake and ocean precedence when they overlap.
4. Resolve the same wet edge in canonical samples, clipped triangles, picking,
   landing, plant rejection and audio. Retain the existing water-only update
   path. Distinguish a runoff-based flow estimate from a hydraulic simulation.
5. At ice margins compare bed, grounded ice top, snow, floating ice and liquid
   separately. Grounded ice must carry the camera. Recheck glacier recession
   for floating rocks, submerged trees and an old ice silhouette on bare bed.

**Exit** — present a connected longitudinal profile, three bank sections and
an uncut flythrough. Require zero new unexplained topology changes or mixed-LOD
cracks. Repeat on sparse terrain so a dry valley stays dry.

## D. Life at eye level

### 12 • Give surfaces weight and water movement

- In `material/ground_detail.rs` and `ground_surface.wesl`, develop wet silt,
  gravel, fractured rock, forest litter, grasses, snow and exposed ice as
  separate material studies. Review each at arm's length, 10 m, 100 m and
  1 km under diffuse and grazing light. Match average reflectance to the
  orbital palette before adding fine normal and roughness variation.
- Derive placement from drainage, substrate, exposure, slope and ecology.
  Accumulate damp dark sediment near a bank, coarse fragments below a cliff
  and thin litter in shade. Break texture repetition with stable orientation
  and scale variation. Filter normals and roughness with footprint. Reserve
  real silhouette-changing relief for the shared surface.
- Build on the current water roughness and analytical sky reflection. Give
  ocean swell a dominant wind direction, lakes shorter ripples and rivers
  downstream streaks. Start with filtered normals, Fresnel response, depth
  absorption and muted shallow sediment. Keep water geometry, shore hits
  and collision on the same surface. Limit foam to supported break zones.
- Check low sun, cloud shadow, calm wind and frozen water. Verify that glints
  disappear at distance without flicker. Check the handoff from the global
  water atlas to inland optics while descending.

**Exit** — blinded crops distinguish at least four substrates using shape and
light. No obvious tile repeat in a 360° turn, sparkling horizon, wet uphill
stripe or false water. Verify rebase at the same physical point.

### 13 • Make a forest feel inhabited by nature

1. Compare forest, sparse control and bare ground at matching solar angles.
   Track cover fraction, stand size, gap width, instance counts and visible
   triangles. Identify the first altitude at which the canopy changes identity.
2. Give stands a mix of ages, crown widths, gaps and edge density conditioned
   by existing ecological cover. Vary trunks, taper, branching, root flare,
   deadwood and understory with stable per-object variation. Check the base
   against placement height on slopes. Keep collision aligned with trunks.
3. Replace repeated isolated blade silhouettes with irregular clumps,
   flattened litter, small stones, soil gaps and shaded patches. Use
   `vegetation/ground_cover.rs` for bounded nearby detail. Keep distant canopy
   coverage consistent as individual geometry fades in.
4. Use one filtered local wind signal for broad crown movement, finer leaves,
   grass, cloud drift and rustle. Anchor stems and roots. Reduce movement
   with distance. Preserve plant identity on view reversal and across seasonal
   colour changes. Distinguish visual wind from physical changes in biomass.
5. Inspect shadow contact, leaf translucency and backlit edges. Reduce distant
   shadow geometry first under load. Never make collision depend on small
   decorative grass or release a visible trunk's blocker prematurely.

**Exit** — walk into shade, reverse, fly out and come back via
`forest-roundtrip`. Compare stable IDs and positions for an unchanged world,
including different job completion orders. No synchronized popping ring,
floating roots, doubled silhouettes or meadow on ice. Track memory and p99.

### 14 • Build a spatial soundtrack for the whole planet

**Audio is a release requirement.** A player with eyes closed should hear the
difference between a high windy pass, a sheltered wood and a gravel shore.
Turning toward the river should be useful. Silence in orbit should make the
first sound of air on descent memorable.

#### 14a • Prove the listening path early

Start a listening prototype after 02b, before 03. Revisit it in 04–13. The
active app has no established mixer. Check
`cargo tree --locked -p terra-app -i bevy_audio` and the manifest first. Evaluate Bevy's audio feature with a
small stereo scene before proposing another backend. Get approval for a new
dependency, tool or module split. Evaluate seamless loops, positional panning,
gain ramps, filtering, bus control, device loss and platform builds. Keep all
audio app-side. A headless simulation must produce identical results in silence.

Use camera-relative displacement from planet-fixed source positions. Derive
listener axes from the transported horizon and look direction. Compute velocity
before rebasing. Disable or tightly bound Doppler during high-speed travel.
An origin shift, checkpoint load or scenic jump must never create a blast.
Pass small immutable control values to the mixer. No terrain sampling, disk
I/O, allocation or waiting on a simulation lock in an audio callback.

#### 14b • Compose the descent

| Where | What the player hears | What controls it |
| --- | --- | --- |
| Orbit | Quiet, optional restrained harmonic score, gentle UI confirmation | Atmospheric ambience approaches silence above the atmosphere. Music has its own mute. |
| High descent | Air slowly gains breadth and texture | Local atmospheric envelope and compressed relative airspeed. Cap boost gain. |
| Cloud bank | Softer distant detail, gusts and rain only where supported | Local moisture, density and precipitation. Avoid a generic whoosh on every crossing. |
| Ridge to valley | Exposed crosswind gives way to sheltered detail | Smoothed terrain exposure and tangent wind. Check both sides of a ridge. |
| River or sea | A directional rush or distributed wash that stays with the bank | Nearest supported wet segments, kind, distance, slope and flow proxy. No surf on every pond. |
| Forest | Layered leaf movement, creaks and occasional twig detail | Nearby canopy cover and gusts. Avoid a repeating wall of identical birds. |
| On foot | Alternating contact, weight and scuff on stone, soil, snow or litter | Accumulated accepted walking distance and substrate. Silence when blocked, hovering or flying. |
| Deep time | Stable, quiet transition with optional musical movement | Fade local voices before Max. Never accelerate millions of footfalls or weather sounds. |

Use authored, recorded or synthesized original sounds with source and rights
recorded per asset. Start with wind, flowing water, shoreline, leaves and four
footstep surfaces. Prepare clean loop points, several independent lengths and
multiple contact variations. Avoid immediate repeats. Keep random choices
isolated from physical RNG. Commission or source a score only after the world
sounds convincing with music off. Use a sparse motif that can open out in
orbit and leave space for local sound beneath the canopy.

#### 14c • Spatialize, mix and test

- Begin with two broad ambience beds and a pool of 16 positional voices.
  Cluster extended rivers into a few persistent nearest segments. Crossfade
  between candidates with hysteresis. Virtualize inaudible voices. Update
  nearby source selection around 5–10 Hz, smoothly interpolate gains and
  directions every frame. Profile before raising the cap.
- Use sparse cached occlusion checks for prominent sources. Muffle a river
  behind a ridge without silencing the entire valley. Keep UI and music
  outside spatial attenuation. Limit simultaneous transients and prevent
  clipping when many sounds return after pause.
- Provide master, environment, movement, interface and music levels, mute,
  reduced dynamic range, mono compatibility and optional visual cues for
  directional events. Preserve user settings separately from planet saves.
  Simulation pause freezes climate evolution but allows live exploration,
  ambient loops and footsteps. Focus loss fades safely. No device means
  graceful silent play with a readable status.
- Record a repeatable stereo pass of the continuous descent, a stationary
  minute, a 360° turn, a blocked walk, a rebase and a Max cycle. Log bus
  peaks, active voices, dropouts and audio CPU time. Compare headphones,
  laptop speakers and mono. Start with a −1 dBTP output ceiling where
  true-peak metering is available. Label sample peaks separately.

**Exit** — blind listeners can locate the river side after a turn and identify
three environments. No audible loop seam, clipped sample, dropout, rebase
click, phantom footstep or wind spike during a ten-minute route. Disconnect
the device, restore it and launch without one. Exercise mute and focus loss.
A silent video cannot pass this gate.

## E. Play the landscape

### Expedition used for development

Use the existing valley, seed **31742**, frequency **35**, **45,000,000 years**.
Start near **0.0406805692° N, 46.0090535093° E**. The source for the poses is
`crates/terra-app/src/lab/ecological.rs`. Its flythrough covers 1.25 km and its
walk covers a short local stretch. The mouth is a separate pose. Prove the
connection before describing those shots as a continuous journey.

| Elapsed play time, proposed | Player action | Evidence of success |
| --- | --- | --- |
| 0–1 min | Open a scenic view or pick a basin in the atlas. Inspect a reach. | The view stays under player control. A short description identifies the displayed year, water and downstream direction where known. |
| 1–3 min | Pin a bend, close the panel, descend and slow down. | Bearing and distance converge. The destination stays attached across a terrain publication. The player can distinguish waiting from hitting water. |
| 3–6 min | Land beside the river. Walk at least 200 m along a surveyed route. | A distinctive bluff, bar or stand guides the return. The walk crosses a streaming boundary without flight, clipping or a forced teleport. |
| 6–8 min | Look upstream, record an observation, then follow the water toward its outlet by air. | The reach leads to a verified receiver or a clearly identified end. An intervening lake is explained. |
| 8–10 min | Advance time, pause and return. Compare the same location. | Both observations show their own dates and units. The player can explain one change or one stable feature. |
| Optional later persistence | Open the saved world and revisit the record. | The original note survives. A changed or submerged location has a safe viewing option. |

These times are playtest goals. Never accelerate the simulation behind the
player's back to hit them. Use a prepared world for timed tests and report
cold world creation separately.

### 15 • Survey a continuous route

1. Start at the valley fixture and inspect the proposed river from above.
2. Trace the proposed valley route using canonical samples. At 5 m intervals
   along each candidate bank record wetness, slope, available clearance and
   nearby obstacles. Walk the final line with real movement inputs so small
   obstacles between samples count. Freeze start direction, headings, turns,
   distances, end direction and an alternative dry landing in the result.
3. Verify downstream connectivity using receiver and basin data. Record each
   transition through a reach, lake, spillway or outlet. If the current mouth
   is unrelated, keep it as an independent regression case and select the
   actual connected outlet. If there is no walkable bank, keep the failed route
   as evidence and choose a documented control for the walking test.
4. Measure time spent waiting for terrain, stationary input against obstacles,
   camera height changes on publication and missing surface hits. Separate
   scripted pose changes from pilot input. Identify the worst five frames and
   align them with cut, upload, rebase and plant events.
5. If the current logs cannot distinguish these events, add narrowly scoped
   lab diagnostics in a separate change. Keep existing CSV columns and fixtures
   intact. Seek approval before changing an external format or flag.

**Exit** — another developer can reproduce the same starting shot, walk and
failure using a written route. Publish a table of observed values with unknowns
left blank. Keep visual tuning separate.

### 16 • Let the player keep one place

1. Add an app-local, in-memory “Mark this place” action beside inspection.
   Keep one active destination initially. Show replace, clear and focus.
   Clearing selection leaves the destination intact. Never commandeer the
   simulation's existing surface marker or shelter.
2. Capture the displayed world UUID, time, normalized planet-fixed direction,
   optional heading and the observed facts. Keep any reach or cell ID as
   evidence from that visit. Never use a tile, entity, render transform or
   floating origin as the place identity.
3. Calculate great-circle distance with atan2 of cross-product magnitude and
   dot product, scaled by planet radius. Project onto the local tangent plane
   for bearing. At coincident points show arrival. At an antipode with no
   unique heading show distance only. Check poles and longitude wrap.
4. Render a modest compass tick and readable distance. Hide a world marker
   behind the globe. Near the target switch to a ground cue only after valid
   placement. No through-mountain beacon. Offer a toggle for an unobstructed
   view. Focus rotates toward the site and preserves safe clearance.
5. On world replacement disable interaction while displayed and active UUIDs
   disagree. Clear the old active destination on a confirmed world switch.
   Re-resolve current height after publication. Keep the observation immutable.

**Exit** — mark with both inspection controls. Travel 4.2 km out and back,
cross a rebase, change layer, cycle Max and return. Direction and original
date remain stable. A second world generated with the same seed inherits no pin.

### 17 • Make the whole walk reliable

1. Extend pilot coverage beside `world-descent`. Drive descent, braking,
   walking, a deliberate blocked step, retreat, ascent and return through
   normal input. Retain the original smoke test. A sequence of forced poses
   cannot pass the walking gate.
2. Trace `support`, the landing patch and the next step together. Preserve the
   38 m approach reserve until eligible ground is resident. Prioritize the
   destination patch inside the existing cut budget if starvation is observed.
   Keep enough rear coverage for an immediate turn.
3. For a rejected diagonal step, evaluate a short tangent slide against the
   same wetness, slope, trunk and shelter tests. Bound travel per substep under
   slow frames. Reject the whole move if no valid path exists. Test a tight
   corner, a narrow stream and a trunk near a tile seam.
4. Separate visual easing from safety. Correct an unsafe eye position
   immediately. Ease harmless downward corrections only if they are visible.
   Preserve the horizon and allow immediate ascent during a hold.
5. When the world advances under a walker, reacquire support before accepting
   another step. If terrain is unavailable or submerged, enter a safe hover
   and explain why. Never move the destination to convenient dry land.

**Exit** — complete the surveyed 200 m walk out and back, with zero steps into
water, below ground or through blockers. Repeat at normal and artificially
long frame intervals in tests. Target no unexplained stationary input over
0.5 s and no uncommanded vertical jump over 0.15 m on a fixed flat control.
Record landing wait separately. Repeat once with no vegetation and once at Max
followed by pause. Max must keep its safe coarse behavior.

## F. Make millions of years visible

### 18 • Give the player control over time

1. Keep the current speeds and add explicit, cancellable targets for next
   season, next geological step, +1 Myr and +10 Myr. Preview target date,
   expected fidelity and what will be suspended. Use existing time arithmetic,
   clamp the last advance to the target and acknowledge the final publication.
   At frequency 35 a geological step is 390,625 years. One million years
   cannot be represented by an integer number of those steps.
2. In `worker.rs`, preserve the single owner of simulation time. Bound work
   between opportunities to pause. Handle a full command channel visibly.
   Cancel pending targets on new world or load, even when UUID matches.
   Reconcile requested, achieved and displayed dates in the atlas.
3. Pin the camera to a geographic direction for a time-lapse. Offer an
   optional stable sun so shadows cannot masquerade as changing relief.
   Retain free steering during playback. Preserve altitude safely when uplift,
   ice or inundation changes the ground. At Max withdraw detail and local audio
   once. On pause wait for the correct generation before restoring them.
4. Begin with discrete, correctly dated frames. Never morph incompatible
   drainage, interpolate through a plate reassignment or present an intermediate
   surface as simulated. Allow scrubbing captured observations. Going back in
   simulation time requires a real saved state and explicit load.

**Exit** — test exact target, interrupted advance, rapid speed changes, reload,
generation replacement and a target inside one step. Compare physical fields
against a headless run with the same fidelity and advance schedule. No stale
date, duplicate advance or forced loss of camera control.

### 19 • Show cause and effect at a place

- At the same planet-fixed direction capture before/after samples of physical
  bed, datum, ice thickness, solid height, water kind, annual rainfall, runoff
  and vegetation. Include date, units, sampling scale and provenance. A point
  fixed to the planet can pass across a moving plate. Do not label that
  comparison as the history of one parcel of rock.
- Add a lightweight split or blink comparison with synchronized camera, sun
  and scale. Begin with a stored image and compact readings. Avoid retaining
  entire landscapes per observation. Offer elevation change, rainfall change
  and coastline change separately, with zero-centred legends.
- Find one uplift belt, retreating or advancing ice margin, evolving watershed
  and quiet interior. Show a time sequence at 0, 1, 5, 10, 25, 45 and 75 Myr,
  then sample around apparent events at native step boundaries. Record missing
  events honestly. Inspect a second seed before inferring a trend.
- Let a player move from “this is underwater now” to measured changes in
  bed and sea datum. Only attribute a cause to tectonics, erosion or climate
  if the model exposes evidence. Distinguish rearranged drainage from a
  seasonal change in discharge. An ID match alone is insufficient.
- Optional later persistence for notes would use a separate versioned
  app-owned record with explicit save semantics. Before implementing, decide
  how checkpoint branches, renamed files, invalid records and a reused UUID
  behave. Test interrupted writes and read-only storage. Keep v1 untouched.

**Exit** — a player can identify a real change and a stable control without
reading a log. Verify that toggling the comparison leaves the physical state,
revision keys and checkpoint bytes for a fixed world untouched.

### 20 • Improve the physical model where the evidence leads

Treat each row as a separate research proposal after reviewing the time series.
Physical changes can alter seeded worlds. Obtain explicit compatibility approval
before adopting any changed simulation output. Preserve the existing reference
path and legacy data throughout evaluation.

| Symptom to verify | First experiment | Required controls |
| --- | --- | --- |
| Abrupt basin switches or uniform valleys | Compare existing lagged runoff and erosion intervals to finer diagnostic sampling around a spill event | Receiver acyclicity, outlet continuity, removed and deposited material, shoreline area |
| Mountain belts barely age or flatten too quickly | Trace uplift, crust columns, erosion and sediment through a collision and quiet interior | Plate assignment, crust accounting, relief distributions and fixed-step repeatability |
| Similar climates on opposite coasts | Measure current sill-limited ocean heat exchange before a conservative transport experiment | Global energy residual, heat flux balance, wet/dry gradients, convergence and CPU time |
| Ice or vegetation jumps between epochs | Compare seasonal stores, grounded ice response, local temperature and physical cover with reconstructed appearance | Water budget, bounded fractions, flooded ice removal and no atmosphere-only bed invalidation |
| Foreground detail reshuffles on minor updates | Compare same-coordinate samples across adjacent ages, field-only updates and reload | Stable spatial phase, no reseeding, no physical feedback from derived detail |

**Exit** — one recorded decision per experiment. Reject changes that merely
improve one picture, lose conservation or break reproducibility. A new
persistent state variable needs an approved format strategy first. No implicit
checkpoint migration, seed edits, regenerated goldens or hidden physics fork.

## G. Release gates

### 21 • Establish a frame and memory budget

These are proposed targets, not measured capabilities. Name the actual
reference device in 01. Record OS, GPU, driver, power state, refresh rate,
resolution, scale factor, quality, build profile, world, seed, age and route.
Use release builds. Keep CPU recording, GPU execution and displayed frame
intervals separate. Mark GPU metrics unavailable when unsupported.

| Scenario | Initial target on reference hardware | If missed |
| --- | --- | --- |
| Balanced at 1920×1080, ordinary flight and walk | Display p95 ≤16.7 ms, p99 ≤33.3 ms, no unexplained hitch above 100 ms | Identify the worst frames before changing quality |
| Low at 1280×800 | Display p95 ≤33.3 ms with continuous movement and audible world | Lower distant foliage, shadow and cloud cost. Protect support and input. |
| Balanced clouds | Aim for ≤4 ms GPU p95 incremental cost where independently measurable | Compare paired passes and scale resolution first |
| Landing | No ordinary warm-route hold, p95 cold hold under 1 s on surveyed approaches | Log time to select, build, queue, upload and commit the support patch |
| Streaming | Zero missing required ground hits, no unbounded queue or growth across ten round trips | Separate prepared cache, live meshes, staging, weather history and plant allocations |
| Max | Six roots and median years/s within 5% of matched baseline | Verify no fine jobs, cloud work, local audio queries or vegetation rebuild |
| Audio | No clipping or dropouts, bounded voices and no main-thread stall on source changes | Inspect mixer load, asset decoding, voice churn and callback timing |

Use at least three interleaved baseline/candidate pairs per performance route.
Report median and range across runs, counts and per-run p50/p95/p99. Use at
least 1,000 timed frames for tail claims. Separate cold start, warm motion,
settling and photo readback. A difference between two display intervals
is not a GPU pass duration. If variance exceeds the proposed gain, gather
more samples and leave the conclusion open.

Investigate the 128 MiB prepared cache and 4 MiB / 32-tile staging limits with
a long out-and-back and a sudden reversal. Count useful reuse, cancellation,
duplicate rebuilds and peak resident bytes before changing any limit. Never
trade a seam, uncovered floor or stale publication for average FPS.

### 22 • Release a journey that works beyond the demo

1. Invite five first-time players to start the normal app without coaching.
   Ask them to fly to a self-chosen coast, land, walk, locate water by ear or
   an accessible cue, inspect it, lift off, advance time and return. Record
   first failed action, recovery, time and words used to describe the landscape.
2. Aim for four of five to land unassisted in three minutes on a prepared
   world and complete the route in ten. Ask which transitions looked artificial
   and which sounds repeated. Retest fixes with fresh players. Treat a small
   group as qualitative evidence.
3. Repeat the visual and listening review on the held-out world. Include
   cloud-free conditions, dense cover, sun below the horizon and a barren
   surface. Review uninterrupted footage at normal speed before pausing.
4. Verify macOS Metal first. Record Windows and Linux runtime checks,
   keyboard focus, resizing, fullscreen, high DPI, muted audio and a missing
   audio device separately. A compile check cannot establish runtime quality.
5. Publish a short known-limit list with reproduction cases, tested hardware
   and the default quality choice. Keep development controls out of the first
   view. Update the owning handbook pages for behavior that actually shipped.

**Release decision** — grade each scene from 1 (broken) to 5 (convincing)
for silhouette, light, depth, material scale, temporal stability, sound and
control. Target at least 4 on the primary journey and 3 on every held-out
category. Record individual ratings and comments. A clipping camera, broken
save, wrong visible year, silent required audio path or interrupted normal
descent blocks release regardless of the mean score.

## Reproduction guide

Run from the repository root. These are future implementation checks. Use a
fresh output directory per revision and trial. Launch every test maximized at
native scale. Use fixed offscreen sizes only for matched reference images.
Record actual window and capture dimensions separately. Keep artifacts under ignored
`build/`. Inspect `fixture.toml` before comparing images. Lab poses and moving
routes serve different purposes. For a real control test use a pilot route or
a normal interactive launch.

### First baseline

```sh
cargo build --locked --release -p terra-app -p terra-cli
mkdir -p build
out=$(mktemp -d build/planet-baseline.XXXXXX)
target/release/terra-app --check-gpu --lab "$out/orbit" --fixture orbit --clouds
target/release/terra-app --lab "$out/clear" --fixture orbit --no-clouds
target/release/terra-app --lab "$out/descent" --fixture world-descent --clouds
target/release/terra-app --lab "$out/descent-clear" --fixture world-descent --no-clouds
for pose in mountains valley-low valley-shore forest-ground sparse-ground glacier
do
  target/release/terra-app --lab "$out/$pose" --fixture "$pose" --clouds
done
target/release/terra-app --start-at valley-orbit --clouds
```

### Coast, ecology and streaming

```sh
target/release/terra-app --lab "$out/coast" --fixture orbit-zoom --viewport 800x800 \
  --lab-clearance 1880000 --probe '210,250;250,200;300,150;360,100;150,280;500,60;680,120;700,300'
target/release/terra-app --lab "$out/coast-large" --fixture orbit-zoom --viewport 1600x1580 --lab-clearance 1880000
for pose in coast-route orbit-polar valley-aircraft valley-flythrough valley-mouth valley-walk forest-orbit forest-10km forest-1km forest-100m forest-edge forest-roundtrip
do
  target/release/terra-app --lab "$out/$pose" --fixture "$pose" --clouds
done
target/release/terra-app --lab "$out/bare" --fixture forest-ground --no-vegetation
target/release/terra-app --lab "$out/rebase" --fixture forest-ground --lab-rebase
target/release/terra-app --lab "$out/season" --fixture valley-ground --season-update
target/release/terra-app --lab "$out/low-sun" --fixture mountains --clouds --lab-low-sun
target/release/terra-app --lab "$out/max" --fixture orbit --clouds --lab-max-cycle
target/release/terra-app --lab "$out/timed" --fixture forest-edge --lab-no-motion-photos
target/release/terra-app --flight-replay "$out/replay"
target/release/terra-app --benchmark-window flight
target/release/terra-app --stress-publication
```

### Evolution and checkpoint controls

```sh
for age in 0 1000000 5000000 10000000 25000000 45000000 75000000
do
  target/release/terra-app --lab "$out/age-$age" --fixture orbit --seed 31742 --age "$age" --no-clouds
done
target/release/terra-cli terrain "$out/survey" 31742 45000000 --regional-fields
target/release/terra-cli simulate --seed 31742 --frequency 35 --years 1000000 --save "$out/one.checkpoint"
target/release/terra-cli simulate --load "$out/one.checkpoint" --years 4000000 --save "$out/five.checkpoint"
target/release/terra-cli simulate --seed 31742 --frequency 35 --years 5000000
target/release/terra-app --lab "$out/held-out" --fixture orbit --seed 91007 --age 73000000 --clouds
```

The globe series is a starting overview. Repeat at the selected directions with
`--lab-nadir x,y,z` and fixed clearance on a stationary fixture. Compare physical
arrays in tests, since CLI summaries cannot establish full equality and fresh
worlds have distinct UUIDs. Record the actual fidelity and step schedule.

## Handoff and future scope

- The baseline identified a long landing hold, so the first 02b experiment
  addresses it before the 02a guidance changes. Keep the remaining 01 manual
  flight checks open. Use the two session results linked above for evidence.
- Follow [AGENTS.md](AGENTS.md) and the [decision records](docs/decisions/README.md).
  Get approval before dependencies, tools, module moves or splits, public API,
  CI, checkpoint, revision-key or seed changes. Do not change physical outputs
  to improve a screenshot. Keep core headless and app presentation disposable.
- For each session record base and dirty state, hypothesis, affected paths,
  commands, environment, before/after evidence, failed cases, decision and
  next action. Label verified, reviewed and not run. Keep an experiment only
  when its improvement survives controls. Leave unrelated work intact.
- **Medieval civilizations come later.** Reopen that discussion once stable
  placement, fresh water, slopes, seasons, traversal and long-term identity
  survive reload and time changes. First resolve how centuries of human life
  coexist with geological steps and what happens when a settlement floods.
  A future first test could be one riverside hamlet with a path to water.
  Do not implement it or reserve simulation fields during this plan.

## Session result • Roadmap • 16 December 2026

Base `9a32374` with existing uncommitted app, landscape and documentation
work and three removed plan files. Wrote a new `PLAN.md` and corrected plan
references in `AGENTS.md`, `docs/README.md`, `docs/05-rendering-app.md`,
`docs/08-development.md`, `docs/09-history-and-results.md` and
`docs/decisions/README.md`. Left the deletions of `PLAN-7.md` and
`PLAN-RESULTS.md` intact. No runtime changes.

| Verified command | Exit | Result |
| --- | --- | --- |
| `cargo fmt --all --check` | 0 | Clean |
| `cargo check --locked --workspace` | 0 | Workspace checked |
| `cargo test --locked --workspace` | 0 | 96 unit/integration and 3 doc tests passed, 0 failed |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | 0 | Clean |
| `cargo test --doc --locked --workspace` | 0 | 3 passed, counted above |
| `cargo doc --locked --workspace --no-deps` | 0 | Four crates documented |
| `cargo tree --locked -p terra-app -i bevy_audio` | 0 | No active inverse dependency on this target |
| `python3 scripts/test_check_docs.py` | 0 | 13 passed |
| `python3 scripts/check_docs.py` | 0 | No errors or warnings |
| `git diff --check` | 0 | Clean |

The counts match the handbook index. Compared with the older development
table, landscape has 38 unit tests instead of 37. This plan added no tests.

**Reviewed** — current camera support and pilot logic, UI inspection, lab
poses and gates, weather shader and visibility rules, worker generations,
checkpoint identity, handbook and historical P5 evidence. Visually inspected
existing `build/unified-navigation/verified/` crops for world-descent landing,
forest-ground and mid-orbit. The latter uses 31742 at year zero. The old
`orbit-zoom` case uses 60821 at 45 Myr. They are distinct controls.

**Not run** — new GPU captures, performance trials, audio recordings,
physical calibration and player studies. This session scoped the work. All
numerical targets and visual or listening gates remain to be demonstrated.
