# Terra — Climate and the evolving Earth system

## Intent

Reconsider Terra's entire climate/environmental simulation from first principles. Nothing in the existing atmospheric, hydrological, vegetation or discrete terrain/biome classification formulation needs to be retained simply because it exists. Preserve useful code and architecture where they genuinely help, but feel free to replace, consolidate or delete entire systems.

The ambition is a beautiful, causally coherent planet that can be observed both in realtime and across millions or billions of years. Its geography should determine circulation, temperature, rainfall, rivers, ice and ecosystems; those processes should in turn influence geology and future climate. This combines Direction E (the climate model itself) with the relevant parts of Direction B (oceans, glaciation and geological climate feedback).

**This is a research handoff, not an implementation contract.** The receiving agent is expected to inspect the current repository, think critically, decide which model is actually best, and depart from the proposed equations, architecture and priorities as appropriate. The purpose of this document is to give it useful research and concrete candidate mechanisms, not to constrain its intelligence. Prefer the simplest model that produces the desired phenomena. Do not build every subsystem merely because it is listed here.

A foundational design proposal is to stop treating a terrain tile as a single type of terrain. A tile is a numerical control volume on the sphere, not a forest, mountain, desert or ocean object. Represent geology, water, ice, vegetation and climate as coupled physical properties, and derive the visible landscape and any descriptive classifications from those properties. This should shape the climate architecture from the first implementation, not be a later rendering cleanup. The proposal is open to challenge, but retaining mutually exclusive terrain types as physical state has little apparent benefit.

The essential challenge is not reproducing Earth's contemporary climate map. It is creating a model that works for arbitrary, continuously evolving continents, ocean gateways, mountains, orbital conditions and climate regimes, at Terra's interactive speeds. An Earth-like planet is a useful calibration case, not a prescribed answer.

## 1. Repository findings and constraints

I inspected `jensbrunner/terra` at commit [`f1406d15c4a119cb57b560300703e8cc90de189c`](https://github.com/jensbrunner/terra/tree/f1406d15c4a119cb57b560300703e8cc90de189c), pushed 2026-12-01 15:04 UTC. Reinspect HEAD before acting: the geology is evolving quickly and other work may supersede these observations.

| Component | Findings relevant to redesign |
|---|---|
| `world/IcosphereSurface.kt` | Triangular spherical cells, three edge neighbors, actual spherical area fractions, edge vertices, center positions, distances and interpolation. Default frequency 35 = 24,500 cells. Use the physical mesh, not equirectangular display pixels. |
| `world/Tectonics.kt` | Persistent rotating crust, autonomous plate motion and reorganization, erosion and sediments. Latest revision already solves a global sea level from conserved ocean water volume; `heights()` returns elevations relative to that sea level. All basins below the level are currently treated alike. The stored ocean water volume is immutable. |
| `world/PhysicalGeography.kt`, `World.kt` | Immutable geographic fields are replaced at geological updates, with a revision counter. Ocean mask derives from negative elevation. Tree and grass fractions already exist, but `terrainLabel()` and `classifyCover()` collapse distinct physical properties into mutually exclusive terrain labels, including a fixed mountain threshold. Reuse the underlying properties, not necessarily the classifications. |
| `climate/Atmosphere.kt` | Fixed latitude-based temperature, lapse rate, zonal wind formula, east/west moisture traces, prescribed tropical/storm-track rainfall belts and regional noise. Rainfall is not the sink of a conserved atmospheric water inventory. Four representative seasons. Weather is a deterministic moving noise pattern with ~6-day episodes, not fluid dynamics. |
| `climate/PlanetarySunlight.kt` | Existing daily solar geometry, obliquity and day/night calculation. Useful starting point for actual solar forcing. `dailyMeanInputFactor` currently accepts a display row; compute directly from mesh latitude for physics. |
| `climate/ClimateSimulation.kt` | Runs 60 weather intervals per year in ordinary mode; in deep time, `settle()` replaces `LandscapeWater`, applies four seasons once and evolves vegetation toward equilibrium. `representativeRunoff()` uses an independent rain-minus-PET heuristic rather than measured actual land runoff. |
| `hydrology/LandscapeWater.kt`, `SoilWaterBalance.kt`, `SurfaceWater.kt`, `HydrologyTopology.kt` | Soil buckets, degree-day seasonal snow, infiltration, actual evaporation, runoff, river routing and lakes. Many reusable ideas. The atmosphere does not currently receive land evaporation as an atmospheric moisture source. Snow is a temporary hydrological store, not a continental ice sheet. |
| `world/World.kt` vegetation | Forest/grass fractions evolve toward temperature/moisture/rock-dependent targets; tundra distinguished from desert. A useful starting point for continuous cover, but elevation-based rock limitation and annual temperature alone are weak predictors of treeline and growing season. `GrowthLimitation`, `Terrain` classifications and associated area statistics should be reconsidered as derived diagnostics. |
| `simulation/WorldSimulation.kt` | The worker advances tectonics, periodically erodes using previous geography's representative runoff, replaces geography, then refreshes climate. Climate snapshots, drainage and world are published together. |
| `simulation/PlanetTime.kt`, `SimulationSpeed.kt`, `SimulationWorker.kt` | Billion-year clock, ordinary mode up to 10 yr/s, paced speeds up to 5 Myr/s and unrestricted Max. Preserve the ability to jump across geological intervals directly. |
| `climate/EnvironmentSnapshot.kt`, `world/WorldSnapshot.kt`, rendering and inspector | Current interfaces expose terrain labels, cover, temperature, precipitation, pressure, winds, humidity, clouds, snow, soil water and climate normals. Rebuild these around shared physical quantities; distinguish actual state, derived diagnostics and decorative presentation. Inspect `Cell`, `Terrain`, `TerrainGenerationSettings`, palettes, map layers, terrain art and serialization consumers before removing the categorical surface model. |
| `simulation/WorldCheckpoint.kt`, JVM `WorldSaveFile.kt` | Actual tectonic and environmental state is serialized. Persist the new model's genuinely prognostic states; deterministic derived fields can be rebuilt. |

Three important issues follow directly from the current code:

- Surface identity, mountain thresholds and biome labels are presentation concepts mixed into the physical world API. A redesign can eliminate this coupling, especially when albedo, evaporation and roughness become climate inputs.
- Climate-to-erosion coupling is not based on the actual closed land water budget. Prefer a single authoritative annual runoff estimate produced by the new climate/hydrology model.
- Equilibrating four seasons once after resetting soil, lake and snow stores is not necessarily a periodic steady state. In perennial cold regions it also cannot represent long-lived ice accumulation. Do not mistake a one-year spin-up for equilibrium.

Do not redesign the tectonic material system for this task. Coordinate with its current sea-level and erosion interfaces. Climate needs a cleaner distinction between solid topography, water surface, land ice and effective atmospheric surface elevation. Keep the tectonic material representation authoritative for solid geography, not the new environmental surface representation.

## 2. Foundational model: continuous surface properties, not terrain types

### What a simulation cell means

The triangular mesh is a useful spatial discretization. Its cells may have any combination of relief, vegetation, water and snow appropriate to their physical state. A forested mountain, grassy plateau, bare high desert, glaciated volcanic island or seasonally flooded plain should not require a special terrain type. `OCEAN` is likewise a hydrological condition, not a geological material. Ocean connectivity is genuinely categorical for routing, but that is different from a biome enum; discrete masks or labels are perfectly reasonable when they are derived from physical conditions or serve an algorithmic purpose.

**Leading proposal: remove `Terrain` as authoritative state.** Avoid replacing it with a larger set of climate-dependent terrain classes. Existing tree/grass fractions are a useful example of what can survive the redesign. Let the same surface description supply climate boundary conditions, water availability, vegetation, erosion inputs and visual appearance. Do not build a generic tile-component or land-surface framework merely to accomplish this.

### Minimal state and ownership

A candidate inventory, separating persistent quantities from derived ones (choose fewer fields if sufficient):

| Domain | Authoritative / persistent when necessary | Derived from that state |
|---|---|---|
| Solid planet | Existing crust, sediment and solid elevations | Slope, relief/roughness at physical scales, substrate/erodibility proxy |
| Surface water | Shared mobile water budget; lake/river stores where needed | Sea level, connected ocean mask, wet fraction, bathymetry, drainage graph |
| Cryosphere | Seasonal snow water equivalent; grounded ice thickness; sea-ice enthalpy or thickness if prognostic | Snow/ice coverage, ice surface elevation, melt, ice masking |
| Land surface | Root-zone water storage; tree/herbaceous fractions if succession matters | Exposed substrate fraction, soil moisture ratio, water stress, rooting capacity |
| Fast climate | Seasonal temperature, water vapor and possibly SST/enthalpy as warm-start or transient state | Radiation, winds if diagnostic, rain/snow fluxes, ET, runoff, growing-season statistics |
| Slow climate | Climate-active carbon, other explicit reservoirs/forcings if implemented | Atmospheric CO₂, greenhouse forcing, weathering and degassing rates |
| Presentation | No authoritative terrain class | Surface colors, textures, descriptive biome/terrain names, statistics |

Do not persist fields that are inexpensive, unambiguous functions of other state. Keep a common geographic revision and a clear source for each quantity. The new model should be easy to express with compact arrays and a handful of operators; it does not require a new world object graph. A one-column climate may not need separate land and air temperatures; vegetation equilibrium can be diagnostic at high speeds; surface fractions can initially be zero or one for ocean/land if subcell coastlines are too costly.

### Surface composition and physical coupling

Distinguish geometric footprints from overlays. For example, let `ocean + inlandWater + groundedIce + exposedLand = 1` be mutually exclusive horizontal area fractions (river channels may be subgrid). On exposed land, `tree + herbaceous + bare = 1` as conditional fractions; bare can be derived. Seasonal snow masks any underlying land cover without deleting it; floating sea ice masks part of ocean, not a new independent area. Grounded ice thickness is defined on its footprint, with a consistent conversion to whole-cell mass. If using full-cell binary masks, the same logic applies without fractional shoreline complexity. Do not confuse snow/ice fraction with water-equivalent mass, or combine conditional and whole-cell fractions in budgets.

Use these physical fields to derive, rather than independently assign, a small set of climate-facing surface properties:

| Property | Example closure / source |
|---|---|
| Effective albedo | Area-weighted water, substrate, vegetation and snow/ice reflectivity; account for overlays and canopy masking; calibrate as effective TOA albedo if using a column EBM |
| Effective heat capacity / inertia | Land and water fractions, mixed-layer depth; ice/snow enthalpy where modeled; not a function of a biome label |
| Drag / aerodynamic exchange | Water versus exposed ground and vegetation roughness, with unresolved terrain drag if useful |
| Evaporation capacity | Open water/ice cover, soil storage, vegetation and available energy; feed actual evaporation back to vapor |
| Atmospheric surface elevation | Bedrock on dry land, water surface over water, grounded ice surface over ice; slope/relief for orography separate from sea depth |
| Erosion and weathering exposure | Actual runoff, accessible soil/rock, sediment and persistent ice; no automatic weathering or fluvial erosion based on biome name |

For a mixed cell, compute fluxes for the relevant fractions when practical and sum area-weighted fluxes. Averaging a nonlinear coefficient or temperature before evaluating fluxes is not always equivalent. Separate subcolumns only when this makes a meaningful difference; a single effective column is a valid first model. Avoid duplicate inventories or hidden conversions between elevation, vegetation, water and ice. This small physical surface vocabulary is the common interface for the mechanisms below, not an additional subsystem that needs its own class hierarchy.

## 3. Research: which family of models fits Terra?

The most relevant scientific category is **Earth system models of intermediate complexity (EMICs)**. Their objective is similar in spirit to Terra: retain important feedbacks while discarding the most expensive dynamics. Even these models are much too expensive to execute normally at millions of years per second. Adapt their physical closures and state variables, not their full time integration.

### Particularly useful references

- [North, Cahalan & Coakley (1981), Energy balance climate models](https://doi.org/10.1029/RG019i001p00091), and [North & Coakley (1979), seasonal versus annual energy balance](https://journals.ametsoc.org/view/journals/atsc/36/7/1520-0469_1979_036_1189_dbsama_2_0_co_2.xml): radiative forcing, temperature-dependent outgoing radiation, horizontal heat diffusion, seasonal thermal inertia, ice–albedo feedback. These are foundations for a minimal temperature model.
- [climlab energy balance implementations](https://climlab.readthedocs.io/en/latest/models.html): readable reference for seasonal insolation, heat capacity, diffusive transport and albedo. Use for conceptual prototyping, not as a dependency.
- [cGENIE/C-GOLDSTEIN paleogeography application](https://cp.copernicus.org/articles/21/239/2025/): a 2D energy–moisture balance atmosphere coupled to a frictional-geostrophic ocean and sea ice. Temperature and specific humidity are transported in one effective atmospheric layer, precipitation uses humidity thresholds. This is an especially relevant proof of the usefulness of simple atmospheric closures for deep-time geography. Its prescribed winds and simplified land hydrology are limitations for Terra.
- [CLIMBER-X v1.0, climate model description](https://gmd.copernicus.org/articles/15/5905/2022/): statistical-dynamical atmosphere, ocean, land surface and sea ice, with additional slow carbon/ice feedbacks. Study its atmospheric circulation and flux parameterizations selectively. Its reported throughput (~10,000 simulated years/day on 16 CPUs) illustrates why even an EMIC must be drastically accelerated or simplified for Terra.
- [Matsuno–Gill model on the sphere](https://www.cambridge.org/core/journals/journal-of-fluid-mechanics/article/matsunogill-model-on-the-sphere/85E46044B3A018223D0055144D2B36AE): forced, damped, linear rotating shallow-water dynamics; a promising diagnostic model of heating-driven atmospheric circulation, particularly Hadley/Walker/monsoon-like responses. It is not a complete global surface-wind model; midlatitude eddy transport needs a closure.
- [Idealized moist GCM, NOAA GFDL](https://www.gfdl.noaa.gov/idealized-moist-spectral-atmospheric-model-quickstart/): simplified water cycle and saturation adjustment without explicit cloud microphysics. Useful for deciding how few variables atmospheric moisture really needs, and as an upper-complexity reference. Full primitive equations remain excessive here.
- [WAM2layers v3](https://gmd.copernicus.org/articles/18/4335/2025/): atmospheric moisture accounting and transport, recycling, evaporation sources and precipitation sinks. WAM diagnoses transport using external meteorological forcing; it is not itself a prognostic climate generator.
- [Smith–Barstad orographic precipitation theory, evaluation](https://journals.ametsoc.org/view/journals/hydr/6/1/jhm-404_1.xml): terrain-forced uplift, cloud conversion and fallout times, downstream advection. Relevant to avoiding exaggerated rainout at the first coastal mountain cell.
- [Wind-driven basin circulation and Stommel/Munk boundary closures](https://journals.ametsoc.org/view/journals/phoc/33/11/1520-0485_2003_033_2320_biasbt_2.0.co_2.xml): wind-stress curl, planetary vorticity and friction create gyres and western boundary intensification. Start with the diagnostic steady approximation rather than integrate ocean waves.
- [Seasonal EBM for ice-sheet coupling](https://www.cambridge.org/core/journals/annals-of-glaciology/article/seasonal-energybalance-climate-model-for-coupling-to-icesheet-models/6AF98D44303B192DB62FB5DEEFCB31C9), [PISM surface mass balance](https://www.pism.io/docs/climate_forcing/surface.html) and [shallow ice approximation](https://www.pism.io/docs/manual/modeling-choices/dynamics/sia.html): useful for simple persistent ice and temperature/precipitation coupling.
- [Walker, Hays & Kasting (1981)](https://doi.org/10.1029/JC086iC10P09776): long-term silicate weathering–CO₂–temperature feedback. [SCION](https://github.com/bjwmills/SCION) uses spatially varying runoff, geography and temperature to drive deep-time geochemistry; Terra can calculate these fields itself rather than use a climate lookup table for Earth's known continents.

These are research leads, not code that must be ported. Compare actual implementation complexity, assumptions and visible results before choosing.

For the continuous surface approach, the particularly relevant pattern in EMICs is that atmosphere, ocean, sea ice and land surface exchange fluxes using the physical properties of each surface. Terra need not reproduce their detailed land-surface schemes or plant functional types: a handful of cover fractions and storage fields can provide the same architectural separation. Study the land-surface and sea-ice sections of CLIMBER-X alongside its atmospheric closures.

### Candidate architectures

| Model | Strength | Weakness |
|---|---|---|
| Empirical seasonal climate maps | Extremely cheap, deterministic | Patterns imposed rather than produced; feedbacks become inconsistent |
| 2D energy–moisture balance with prescribed broad winds | Small, physically interpretable, feasible equilibrium solve | Regional circulation only partly emergent |
| Energy–moisture balance with diagnostic circulation | Can respond to arbitrary heating, coasts, mountains and seasonal gradients | Needs carefully designed wind/vertical-motion closure |
| Forced rotating shallow water with moist tracers | Animated fronts and circulation, potentially elegant | Wave/CFL cost; one layer cannot reproduce all vertical atmospheric processes |
| 2–3 layer statistical/dynamical atmosphere | Separates surface flow, upper return flow, moisture and eddy effects | More parameters and state; only worthwhile if the simpler model fails |
| Multi-layer primitive-equation GCM | Most physically complete | Poor match for Terra's simplicity and geological speed |

**Leading proposal:** a seasonal, spatially resolved energy–moisture balance climate with diagnostic winds and an optional diagnostic wind-driven ocean; persistent ice and carbon state advance separately on slow timescales. Use a small number of meaningful state fields, the continuous surface composition from §2 and shared conservative transport operators. This is not a mandate: if a different compact model produces better results at the required speed, choose it.

## 4. Physical mesh, units and transport

A shared conservative transport primitive on the icosphere may be the most valuable piece of code in the redesign. Use physical edge neighbors (not vertex-neighbor edges that do not share area), spherical areas `Ai = 4*pi*R²*areaFraction(i)`, edge lengths and tangent vectors. Precompute geometry once.

For an areal inventory `X` (kg/m², J/m², etc.), the finite-volume form is:

```
Ai * dXi/dt = Ai * sources_i - sum(outgoing_edge_fluxes)
```

Compute each face flux once and give the opposite sign to the neighboring cell. For simple upwind transport, a normal velocity in m/s times edge length in m gives an area flux (m²/s); multiplying by the upwind areal inventory gives an extensive flux per second. More precisely, `F = (u·n) * Ledge * Xupwind`. Use symmetric conductances for diffusion, e.g. `Fdiff = K * Ledge / d * (Xi - Xj)` for diffusivity K in m²/s. Actual velocity, mass transport and tracer concentration may require separate representations for different media.

Conserve moisture, heat and water where the chosen approximation makes conservation meaningful. Use positivity-preserving transfers; don't fix negative moisture by creating mass through a clamp. For scalar diffusion an implicit symmetric graph operator is cheap and robust. A steady advection–reaction system with positive sinks can be solved by sweeps, iterative methods or a bounded pseudo-time relaxation. Use simple solvers first; explicit advection is limited by outgoing flux sums, and implicit stability does not imply accuracy or positivity for arbitrary discretizations.

Prefer the same spherical mesh if affordable. Climate may use a much coarser icosphere (e.g. frequency 10–20 = 2,000–8,000 cells), with area-weighted transfer to the tectonic mesh. Preserve area-weighted surface fractions, water/ice inventories, coastlines, topographic barriers and ocean gateways in that case. Transfer extensive quantities conservatively and derive local cover/thermal properties after aggregation; do not downsample biome labels or treat a majority-land coarse cell as necessarily an impermeable ocean barrier. A gateway that vanishes during coarsening can qualitatively change ocean circulation. Coarse global heat/wind plus fine-mesh precipitation/topographic corrections is another promising compromise. Do not add multiresolution complexity prematurely; profile first.

At frequency 35 the mean equivalent cell width is ~144 km. At 10 m/s, atmospheric motion travels one such width in four hours; explicit stable transport can require considerably shorter steps. There is no credible way to integrate this for every simulated day at Myr/s speeds. Separate climate equilibration from geological time from the outset.

## 5. Temperature: solve energy balance, not latitude bands

### Solar forcing and energy balance

Use physically meaningful daily mean insolation on the sphere. With latitude `phi`, declination `delta`, and sunset hour angle `H0`:

```
H0 = acos(clamp(-tan(phi)*tan(delta), -1, 1))
Q = S0/pi * (H0*sin(phi)*sin(delta) + cos(phi)*cos(delta)*sin(H0))
```

Handle polar day/night robustly; use existing sunlight geometry if convenient. Earth-like `S0 ~ 1361 W/m²`, obliquity 23.44°, initially circular orbit. This yields a global annual mean of about S0/4. Use actual seasonal samples (perhaps 8–12 rather than 4 if cheap). Do not prescribe a migrating thermal latitude shift separately if the same effect emerges from solar forcing and heat capacity.

A useful one-temperature EBM candidate:

```
C_i dT_i/dt = (1-alpha_i)*Q_i - OLR(T_i, CO2) + heatTransport_i
OLR = A + B*T_C - F_CO2
F_CO2 ≈ 5.35 * ln(pCO2 / pCO2_ref)  [W/m²]
```

The linear OLR closure is local to an Earth-like calibration range. Illustrative `A ~ 200–215 W/m²`, `B ~ 1.5–2.5 W/m²/K`, not universal constants; calibrate with the chosen effective planetary albedo and transport. Avoid extrapolating the CO₂ logarithm into arbitrary extreme atmospheres. If using an explicit greenhouse radiation model instead, do not add the same effect again through OLR. A net TOA budget already represents atmospheric/surface exchanges implicitly: don't subtract latent heat from that same combined column and forget to return condensation heating.

Derive `alpha_i` from the current surface composition (§2). Use representative effective top-of-atmosphere values, not unmodified laboratory reflectances; water, trees, bare soil, snow and ice contribute according to their actual exposed fractions. A cell can darken as vegetation establishes or brighten as snow accumulates without ever changing a terrain type. Include cloud radiative effects only if the energy closure needs them, and avoid counting them twice.

Thermal inertia should differ strongly between land and water. A 30–75 m ocean mixed layer has heat capacity ~1.2–3.1e8 J/m²/K (`rho_w cp_w depth`); an effective land/air column may be of order 1e7 J/m²/K, tune to seasonal amplitude/lag. Treat the values as effective model parameters, not literal soil depth. Compute effective capacity from actual wet and dry surface area, or solve coupled subcolumns if needed; a forest and a desert should differ through their physical moisture/cover properties, not through prescribed climate temperatures. Seasonal heat storage should produce colder continental winters, hotter summers and maritime moderation without an arbitrary ocean-distance temperature law.

Use horizontal atmospheric heat transport across both land and water, not diffusion of ocean temperature through land barriers. A one-column model may transport a sea-level reference temperature or potential temperature and apply a lapse correction (e.g. 5–7 K/km) to derive local surface air temperature. Use effective atmospheric surface elevation, including grounded ice and the water surface, not the ocean floor. Do not both bake altitude into the reference field and subtract it again. A more defensible alternative is two effective temperatures: near-surface air plus land/ocean surface temperature, coupled by sensible/latent fluxes; let air transport heat and the ocean carry its own heat. Choose this only if it adds meaningful seasonal/coastal behavior for modest code.

Start with diffusion for unresolved poleward atmospheric heat transport. Optionally use the diagnostic winds for conservative advection and retain diffusion for transient eddies. A single low-level wind field is not the entire atmosphere's meridional heat transport: Hadley circulation and eddies have vertical structure. Tune broad meridional transport against realistic equator-to-pole differences rather than force it all into a surface advection field. If doing a moist energy budget, use latent heating consistently (or treat it as part of the effective transport closure).

### Efficient seasonal solution

Seek a periodic annual climate for frozen geography and slow state, not one arbitrary timestep from cold initial values. Warm-start from the previous geographical revision. Candidate implementation: backward-Euler/Crank–Nicolson seasonal energy balance solves with sparse graph diffusion; iterate one annual cycle until temperatures and fast water stores approximately return to their starting values. Iterate the surface feedbacks with the fast climate where meaningful: soil water, seasonal snow/ice, albedo and vegetation should describe the same representative year. Avoid treating surface fractions as fixed when snow melts within the modeled year. Another possibility is an annual mean solve plus analytical sinusoidal response (`C`, damping, phase), followed by a few seasonal nonlinear iterations for ice and moisture. Linearization/factorization reuse may make this much cheaper. For strongly nonlinear ice transitions preserve hysteresis and don't randomly switch solution branches on each geography revision.

## 6. Atmosphere: diagnostic winds and physical moisture

### Circulation model options

Start with a physically inspired broad circulation (trade winds, midlatitude westerlies, polar easterlies and a seasonal meridional convergence pattern). This is not a failure of emergence if it is merely a closure for unresolved vertical/eddy dynamics. The global belts should respond to rotation and heating rather than require arbitrary per-continent painting.

Add geographical response through pressure gradients or a forced-damped shallow-water approximation. A possible cheap local diagnostic wind perturbation solves

```
r*u + f*(k × u) = -grad(Phi)
f = 2*Omega*sin(latitude)
```

where `r` is positive drag and `Phi` an effective geopotential/heating-response field (m²/s²). The closed-form inverse has denominator `r² + f²`, finite at the equator. The choice of Phi and sign is crucial; surface heating does not translate directly into a unique surface pressure. Consider a smoothed heating anomaly and a damped continuity/height equation (Matsuno–Gill style) rather than assuming wind is always proportional to `-grad(T)`. Retain a return-flow/vertical-motion closure where needed. Derive drag from the exposed surface composition and physical roughness, and blocking/steering from effective relief. Avoid assigning a mountain or forest wind multiplier based on a discrete map label. Land/ocean drag differences and broad orographic blocking/steering are plausible enhancements. Do not use unbounded `1/f` geostrophy near the equator.

A single-layer atmosphere carrying column water and energy cannot sustain unaccounted mass convergence. Either diagnose vertical exchange with the unresolved atmosphere while interpreting velocities as effective tracer fluxes, use a mass-conserving layer flow plus explicit convective/precipitation closure, or introduce a lightweight second layer. Document the choice. Pressure and wind in the inspector should not pretend to be a full dynamical solution if they are diagnostics.

Important desired consequences: inland summer monsoons, tropical convergence shifting with seasons, maritime westerlies, orographic rain shadows, large continental interiors, and responses to ocean temperature patterns. Do not simulate realistic-looking arrows that have no connection to the moisture or heat transport fields.

### Water vapor as a transported inventory

Represent column water `W` in kg/m² (numerically equal to mm of water). Source from exposed ocean and lake area, soil evaporation, transpiration and sublimation; sink from precipitation. Calculate those fluxes using the shared surface fractions and reservoirs, so neither a categorical desert nor a forest label determines the vapor source. Solve the steady or seasonal transient balance:

```
dW/dt + div(u W) = E - P + div(Kq grad(W))
```

Use a temperature-dependent saturation column `Wsat(T,p)`. It may be a calibrated effective column proportional to saturation specific humidity times an effective dry-air mass. For reference, near terrestrial temperatures saturation vapor pressure rises by roughly 6–7% per K; use a proper Clausius–Clapeyron/Tetens approximation over the relevant temperature range. A typical terrestrial precipitable-water column is on the order of tens of kg/m², varying greatly with latitude and season. Do not use surface saturation humidity directly as the entire column inventory.

A minimal precipitation closure:

```
P_cond = max(0, W - RHcrit*Wsat) / tau_cond
```

with a finite, calibrated conversion time. A convective closure may depend on temperature, moisture, convergence and instability proxies; broad storm-track activity may be parameterized rather than resolved. Ensure total rain is bounded by available vapor plus simultaneous flux/source. Separate cloud water is optional: use a diagnostic cloud fraction or add one condensate tracer only if delayed fallout, clouds or rain visualization justify it.

Orographic precipitation should depend on moist upslope flow, e.g. `w = max(0, u·grad(z))`, with a finite lifting depth and conversion/fallout times. Orographic condensation can act as an additional sink `W*(1-exp(-w*dt/Hq))` or a saturation reduction along ascent, not both for the same water. A finite advective fallout length prevents all condensation and rain from occurring on the ocean or first land pixel. Do not use coastline itself as a precipitation trigger. Compute lift from effective surface elevation, not the `MOUNTAINS` classification or bathymetric slope. Spread unresolved terrain uplift over a physically motivated distance, preserve downwind depletion and allow air to cross mountains.

The previous Terra climate discussions identified particularly unattractive results: severe coastal rainout over ocean, equatorial precipitation mostly over ocean, and moisture rarely reaching inland. Make these explicit visual failure modes. A conservative transport model with evapotranspiration recycling, finite condensation, convective transport and appropriate seasonal wind response is a better route than increasing arbitrary inland rainfall multipliers. Moisture penetration depends on wind speed, rainfall residence time and recycling; e.g. an effective 5–10 day residence time at 5–10 m/s gives an advective scale of thousands of km, not a universal mandated decay length.

### Evaporation and land water coupling

For oceans/lakes a bulk aerodynamic evaporation proxy is defensible: `E = rho_air * CE * |u| * max(0, qsat(Tsurface)-qair)` (kg/m²/s), with an effective near-surface humidity derived consistently from column moisture. Use a minimal wind floor only to represent unresolved turbulence, and consider energy availability. `CE ~ 1e-3` is a starting scale, not a universal fit. Apply this flux to exposed water area; ice cover suppresses liquid evaporation and may contribute a smaller sublimation flux. Inland lakes and open ocean can share exchange laws without sharing their circulation or water inventory.

Land potential evapotranspiration can be estimated from available radiation and vapor-pressure deficit (Priestley–Taylor or a stripped-down Penman-like closure) rather than temperature alone. Actual evapotranspiration is constrained by soil/root-zone water and vegetation. A minimal partition is bare-soil evaporation plus transpiration weighted by exposed soil and plant fractions, both drawing on the same available water and energy; use one aggregate land ET closure if it is sufficient. Rooting capacity and canopy shelter can vary smoothly with vegetation and substrate. Avoid giving forests an unlimited moisture source or deserts zero evaporation regardless of recent rainfall. Feed that actual evaporation back into atmospheric water. A reference land bucket:

```
dS/dt = P_rain + snowmelt - ETactual - drainage - overflow
```

Use the existing analytic soil balance or replace it with something smaller. Reconcile land/lake ET and atmospheric sources in the same coupled solve. Do not use annual rain to diagnose humidity while independently adding unlimited evaporation. At stationary annual equilibrium the area-weighted global evaporation equals precipitation, and over land the annual `P-ET` approximately equals runoff plus net ice/storage growth.

Use river routing and lake evaporation from the existing hydrology if it remains elegant. Routing depends on solid/effective topography, connectivity and actual surface-water input, not the nominal terrain type. Snowfall enters snow or ice storage rather than immediately becoming liquid runoff; melt returns water to the same budget. Derive annual runoff and discharge from the same budgets; avoid a second rain-minus-PET estimate for erosion. Ensure closed basins can shrink or overflow, rather than making every below-datum depression an infinite ocean. On the climate mesh, subgrid lakes can contribute evaporation by area fraction. A detailed groundwater solver is not necessary.

## 7. Ocean circulation and heat transport (Direction B)

Tectonics now rearranges oceans and closes gateways. The climate should respond to this, not merely change distance to the nearest coast.

### Minimal useful progression

1. Separate ocean mixed-layer temperature from land/air temperature, or use a coupled effective slab temperature with heat capacity and physically masked horizontal ocean heat exchange. Even this is better than a prescribed continentality coefficient.
2. Add a diagnostic wind-driven circulation responding to basin geometry and surface wind stress. Transport heat using conservative ocean-only fluxes.
3. Add an approximate deep overturning or second ocean layer only if its impact on heat transport and climate is worthwhile. Do not claim to simulate AMOC merely because an ocean surface gyre exists.

A simple bulk stress is `tau = rho_air*CD*|u_air|*u_air`. A diagnostic drag–Coriolis balance with pressure adjustment is a plausible initial model:

```
r_o*u_o + f*k×u_o = tau/(rho_w*H) - grad(Phi_o)
div(H*u_o) = 0
```

Use a pressure/transport projection that enforces no-normal-flow at coastlines and continuity within each connected basin. Fluxes are defined on shared wet edges, with wet connectivity or effective cross-section derived from actual bathymetry. A lake, sea-ice-covered ocean and open ocean can look similar in a categorical renderer but require different transport treatment. Sea ice suppresses direct air–water fluxes and may modify stress without automatically closing the entire underlying ocean. A simple projection of wind-driven velocities may give coherent recirculation but need not reproduce western intensification. For improved gyres, investigate a Stommel/Sverdrup streamfunction closure (beta-plane schematic: `r*laplacian(psi) + beta*dpsi/dx = curl(tau)/rho_w` with sign convention chosen consistently), generalized on the sphere. Proper island/basin boundary conditions matter: setting every boundary to an identical streamfunction constant can incorrectly eliminate throughflows around islands or open channels. Avoid singular equatorial Ekman formulas and any imposed currents that cross continents.

Use `rho_w ~1025 kg/m³`, `cp_w ~4000 J/kg/K`, effective mixed layer depth 30–75 m. Ocean heat flux across an edge is proportional to volume transport times `rho_w*cp_w*T_upwind`; exchange sensible/latent heat with atmosphere and preserve energy bookkeeping. A slab plus diagnostic gyres is not a model of three-dimensional thermohaline circulation. If useful, approximate high-latitude sinking and return transport with a second reservoir/layer, and perhaps salinity/freshwater effects later. Avoid a scripted global conveyor routed across disconnected basins.

Desired visible phenomena: west/east basin temperature asymmetry, warm boundary currents, colder upwelling regions, seasonal sea-surface temperature lag, changes in poleward heat transport when seaways open/close, and an uninterrupted circumpolar route only when geography permits. If a simple ocean heat-transport closure achieves most of this, prefer it. Currents need not be solved every real frame or every simulated year; they can be recomputed after meaningful changes in geography/winds.

## 8. Cryosphere, sea level and slow climate state

### Sea ice and land ice are different

Seasonal snow is not a continental glacier. Introduce distinct concepts: seasonal snow water equivalent, floating sea ice fraction/thickness, and persistent grounded land ice (meters of ice or kg/m²). The surface description (§2) should expose fractional seasonal snow, floating ice and grounded ice coverage separately from their masses and substrate. A minimal thermodynamic sea-ice model can use a mixed-layer enthalpy relative to freezing (~-1.8°C for typical seawater): excess heat melts ice; a deficit grows it through latent heat of fusion. If that is too complex initially, a seasonal diagnostic fraction with hysteresis/relaxation can suffice for albedo. Floating sea ice does not directly lower sea level by its water-equivalent volume.

Grounded ice accumulation depends on snowfall minus melt, sublimation and calving. A positive-degree-day scheme is a practical starting point: typical melt factors are a few mm water equivalent per positive degree-day for snow, larger for bare ice. Integrate seasonal temperature and sub-seasonal variability if useful; annual mean below zero does not guarantee ice growth. Cold dry polar deserts should not receive arbitrarily large snowfall.

Ice flow can use a deliberately reduced shallow-ice approximation: `q_ice = -D(H, slope)*grad(bed + H)`, with diffusivity increasing strongly with thickness and slope (SIA has flux proportional to H^(n+2)*|grad(surface)|^(n-1)*grad(surface), with n often 3). Use a conservative flux, simple caps for deformation speed, and semi-implicit or stable substeps; cap flux rather than erase ice. At 144 km resolution, continental ice sheets are meaningful, valley glaciers largely subgrid. Calve/discharge ice reaching the ocean. Marine grounding-line/shelf physics is optional. Snow masking does not kill the vegetation beneath it; persistent grounded ice can displace vegetation and soil access over its footprint. Preserve ice through climate solves; do not reset ice thickness to zero whenever geography changes. If plates move under ice, define a simple mass-conservative remap or justified melt/reformation approximation on geological steps.

Albedo and elevation feedback are valuable: fresh snow reflects much more sunlight than open ocean, while ice-covered land and bare ice are intermediate. Use **effective TOA albedo** in the EBM if clouds/atmosphere aren't explicit; raw surface albedos alone are not necessarily appropriate. Blend fractions and avoid double-counting cloud effects. Ice thickness raises the surface seen by atmosphere. Optional simple local or flexural isostatic depression and delayed rebound; don't permanently add ice to crust thickness.

### Shared water budget with existing tectonics

The latest repository already solves `V_ocean = sum(A*max(0,s-zsolid))` by iteration and stores a constant ocean inventory. Extend that design rather than adding a second incompatible sea-level solver. A natural owner is a shared planetary water budget:

```
liquid ocean mass = total mobile water mass - grounded ice - other explicitly counted reservoirs
```

Convert mass/volume using densities, subtract grounded ice water equivalent, and solve sea level against absolute bedrock elevations (with loading corrections if modeled). Return sea-level-relative bedrock and effective surface elevation separately. Derive wet/dry/grounded-ice geometry and update the surface fractions before recalculating thermal capacity, albedo, evaporation and drainage. A coastline change is a transfer between reservoirs/footprints, not a terrain-type conversion; account for drowned soil, snow and ice inventories, and initialize newly exposed ground explicitly. Distinguish wet connected ocean from isolated lakes where possible; this affects evaporation and circulation, not just presentation. Be explicit about which smaller reservoirs are neglected in the global sea-level approximation. Avoid double-subtracting snow stored on top of ice or counting floating ice as grounded. For calibration, the modern ocean equivalent of a glacial sea-level drop is roughly 120 m at the Last Glacial Maximum; do not hard-code that amplitude for arbitrary planets.

Ice–albedo feedback should permit expanding/retreating ice and perhaps hysteresis, but it is easy to inadvertently create a planet that always runs away to Snowball or never recovers. Warm-start the climate on its previous state, integrate ice slowly, and let forcings change. Full glacial-cycle resolution is a separate timescale decision (see below). Glacial erosion and sea-level-dependent coastal erosion can be added to the geology when they provide visible value.

## 9. Carbon cycle, orbital forcing and geological climate transitions

A good long-term climate model should permit genuinely different climate regimes. Merely moving a continent into a fixed temperature band is insufficient. Once energy balance and water transport work, a small climate-active carbon reservoir is one of the best additions.

Suggested conceptual model:

```
dC_active/dt = volcanic_degassing - silicate_weathering_burial + other_explicit_fluxes
W = sum(A_land * Wref * reactive_rock * runoff_factor * temperature_factor * CO2_factor)
```

Illustrative weathering closure: `(pCO2/pCO2_ref)^beta * exp((T-Tref)/Tw) * (runoff/Rref)^gamma`, optionally capped by rock supply/erosion. Weight weathering by physically exposed, reactive land area, runoff and substrate supply; suppress it beneath permanent ice and in dry land without looking up a biome class. Vegetation may influence soil chemistry or exposure if justified; volcanic fresh rock may weather rapidly. Count silicate weathering plus carbonate burial as the net long-term CO₂ sink, not all dissolution or mechanical erosion. Volcanic emissions can be tied to spreading, subduction or volcanic flux estimates already implied by geology; use a baseline and bounded modifiers if physical fluxes aren't available. Derive a reference balance in an Earth-like state rather than set arbitrary secular drifts.

Use actual moles or mass in a few reservoirs (active atmosphere–ocean carbon, buried/rock carbon and mantle carbon if warranted). If using only atmospheric pCO₂ as an effective state, acknowledge ocean buffering is lumped and calibrate response time accordingly. An air–sea partition or effective buffer may be valuable. Use explicit transfers so rock carbon and atmosphere are not silently created indefinitely. Evolve nonnegative carbon inventories with stable/implicit updates over geological timesteps; weathering adjustment can occur on sub-Myr timescales, so one large geological Euler step may overshoot badly. Consider solving a quasi-equilibrium weathering/degassing balance when physical response is much faster than the tectonic step, but retain transient state for major volcanic events and ice-albedo hysteresis.

Orbital obliquity, eccentricity and precession can vary on ~20–100 kyr scales for Earth-like forcing. Model these as optional deterministic astronomical parameters, not as a scripted ice-age temperature curve. Over billions of years exact periodic phases are not realistic predictions; at geological speeds use representative orbital forcing or averaged response, not billions of individual annual cycles. If simulating stellar evolution, choose an explicit age offset and solar luminosity law; a 4.5 Gyr forward run from a modern Earth-like planet is not the same as Earth's past. Keeping stellar forcing fixed is a valid initial simplification.

Carbon feedback and ice are especially interesting together: weathering weakens when continents freeze, continued degassing may eventually warm the planet and deglaciate it. Do not guarantee Snowball escape from an uncalibrated linear radiation/CO₂ model, or assume such events are required. The point is a responsive self-contained system rather than scripted eras.

## 10. One world, multiple timescales

Do not make the new model require a separate full atmospheric year after every geological timestep unless that is demonstrably cheap enough. The important distinction is between **fast diagnostic climate**, **seasonally periodic state**, **weather**, and **slow prognostic state**.

| Process | Natural treatment at fast-forward |
|---|---|
| Insolation/day–night | Analytical clock, seasonal quadrature |
| Air temperature/winds/moisture | Seasonal or quasi-steady solution conditional on slow state |
| Mixed-layer SST | Periodic thermal balance; carry anomalies if useful |
| Soil, seasonal snow, rivers/lakes | Periodic or annual balance; retain important long-lived closed-basin stores |
| Sea ice | Seasonal enthalpy/fraction, with perennial memory where needed |
| Grounded ice | Integrate mass balance and flow on physical centennial–millennial or adaptive steps; approximate unresolved fast adjustment where appropriate |
| Vegetation / exposed ground | Analytic succession toward climate-dependent continuous cover; derive bare fraction and surface coefficients from cover |
| Carbon | Persistent reservoir integration or physically motivated quasi-equilibrium |
| Tectonics and erosion | Existing geological time integration, driven by representative runoff/ice |

Possible execution pattern:

1. Given solid geography, water level, CO₂, ice, vegetation and orbit, derive the shared surface geometry and properties; solve a representative seasonal climate, iterating coupled fast surface fluxes as needed. Reuse previous converged fields and invariant geometry.
2. Compute consistent annual/seasonal water and energy fluxes, mass balance, runoff, vegetation demand and weathering from these same fields. Use growing-season water/energy availability to update continuous cover, then feed its albedo/drag/ET effects back into the climate closure.
3. Advance slow variables for the next bounded physical interval; update ice/sea level and carbon, refreshing climate when feedback changes substantially.
4. Advance geology and erosion according to their own existing step schedule. Remap or reconcile stores and cover on changed geography, and derive the new effective surface rather than regenerate terrain categories. Rebuild geometry-dependent operators only on meaningful changes; solve again on new geography.
5. Publish a coherent snapshot of surface composition, climate, geology and hydrology with the actual committed world time. Optional biome labels and rendering colors are computed from that snapshot, not separate evolving state. Maintain responsiveness and use worker budgets rather than inflate physical integration steps indiscriminately.

Geological steps are far too large to resolve orbital glacial cycles directly. Decide between an explicitly slower kyr-scale mode, approximate substep/averaged response, and true geological mode that models only long-term ice regimes. Do not create aliased 100-kyr forcing sampled at a fixed 500-kyr step and call it an ice-age simulation. A user slowing the simulation should see the evolved climate/ice/carbon state, not a different world whose state depends arbitrarily on playback speed. Fast modes may legitimately omit transient weather and short cycles. They should not freeze annual snowfall or repeatedly reset water inventories without accounting for changes.

At realtime/ordinary speeds there are two valid approaches: (a) run the same transport model with stable physical timesteps and bounded stochastic forcing; (b) use seasonal normals plus coherent lightweight weather anomalies. The latter is probably better for simplicity if it yields convincing moving fronts, clouds and rain. Weather could use advected correlated perturbations, moving pressure systems or a few prognostic tracers; avoid separate arbitrary wind/rain/cloud layers with no shared cause. Preserve the representative precipitation and evaporation totals statistically, and route actual event water if ordinary-mode hydrology is enabled. Do not conflate a six-day rainfall episode with realtime rainfall duration. If true weather becomes expensive, it can be a refinement that relaxes toward the same climate rather than a competing authoritative climate system.

## 11. Surface ecology and appearance: the visible consequence of climate

The surface model in §2 is already part of the radiation, atmospheric drag, hydrology, ice and weathering proposals above. This section develops its ecological and presentation consequences. It is not a separate terrain-classification subsystem.

### Minimal ecology

A small number of continuous cover fractions (trees and herbaceous plants initially) may be sufficient. Determine carrying capacity from seasonal conditions rather than annual mean temperature and a mountain threshold. Growing-degree days, coldest-season temperature, frost exposure, growing-season actual/potential ET, drought duration and substrate accessibility are candidate predictors. Favor smooth response curves and shared space/water limitations over a large lookup table. For example, a warm but dry site may support sparse herbaceous cover; a cold, wet site may support little tree cover yet retain wet soils and snow. A warm mountain can sustain forest if water and growing-season conditions allow it. Bare ground and exposed rock are not synonymous with aridity.

If plant succession matters at ordinary speed, relax cover toward climate-dependent targets using separate establishment and mortality timescales, e.g. `xNew = target + (xOld-target)*exp(-dt/tau)`, maintaining the fraction constraints. At geological speed use the same carrying-capacity functions, with near-equilibrium cover when the response time is small relative to the interval. New ice-free or newly emerged ground need not instantly acquire mature forest at ordinary speeds. Seasonal snow cover should mask the surface, not erase the underlying ecology. Use substrate information from geology if available; do not manufacture a second independent rock map. The choice to add leaf area, biomass, plant functional types or more detailed ecology should be driven by visible effects, not scientific completeness.

Vegetation feeds back into albedo, roughness and actual ET as described earlier. Solve these coupled responses approximately to a consistent seasonal state; avoid repeatedly jumping between vegetation extremes because a discrete threshold has been crossed. A continuous approach does not guarantee stability, so use realistic response times and bounded feedbacks. This also provides an obvious basis for a future evolving biosphere without prematurely introducing species or population mechanics.

### Rendering and diagnostics

The physical and ecological fields should make the world visually legible without assigning one dominant terrain ID per cell. Compose substrate and vegetation color, terrain-normal shading, snow/ice overlays and water depth/coverage. A snow-covered forested mountain should visually communicate all three facts. Dry plains should fade naturally into sparse grassland and exposed ground; treelines and snowlines should respond to climate and relief rather than predetermined elevation bands.

Interpolate continuous quantities across the icosphere where appropriate. Preserve physically meaningful coastline and ice-margin geometry, and do not bilinearly blend categorical IDs. Ensure the rendered shoreline and river outlets agree with the actual hydrological state, particularly after sea-level changes. Use coherent texture and optional small-scale relief detail; rock texture should move consistently with geological material when relevant, while cloud patterns and seasonal snow evolve according to the environment. Keep an exact-cell diagnostic view if useful. Do not increase the simulation mesh resolution just to obtain smoother visual terrain.

Descriptive classifications (forest, tundra, savanna, desert, Köppen climate groups, etc.) are optional derived diagnostics. They may be useful to communicate the climate or provide a recognizable map layer, but should not decide albedo, permeability, mountain uplift or evaporation. A cell may have several descriptive labels (e.g. alpine, forested, seasonally snowy); it need not have a unique type. Report area-weighted tree/herbaceous/bare, water and ice coverage with clearly defined denominators; a terrain histogram may still exist as a purely presentation-level summary if useful.

### Migration and simplification

Audit `Terrain`, `Cell`, `World.classifyCover()`, `PhysicalGeography.terrainLabel()`, the mountain threshold and the existing biome statistics, snapshot, texture and save-file consumers. Remove the categorical dependencies when introducing the shared surface state; do not maintain two competing models through indefinite compatibility wrappers. A small presentation enum or rendering palette is harmless if it is derived and genuinely simplifies the UI. The same applies to derived ocean/land masks used by routing, so long as they are not stored as independent competing truth. Replace unnecessary terrain-specific assets or rules with a continuous palette and meaningful overlays, retaining existing art only where it improves appearance. Keep state persistence limited to the actual physical variables; optional diagnostics and visuals can be reconstructed on load.

## 12. Implementation strategy and quality criteria

The most promising approach is to make one small coherent end-to-end climate core before adding every feedback. A reasonable progression (not a required checklist):

1. Establish the minimal shared physical surface state (§2) and derived surface properties. Replace authoritative terrain classes and conflicting thresholds as part of the first end-to-end climate core, rather than designing around them and removing them afterward. Keep initial ice, vegetation or ocean complexity minimal if that helps. Replace prescribed temperature/rainfall with seasonal energy balance, diagnostic winds and conservative moisture transport. Expose physical fields in the globe and inspector immediately; remove obsolete climate parameters and duplicate computations.
2. Close the water budget through rivers, lakes, soil and vegetation; couple continuous cover to albedo, roughness and actual ET, and refine the physically derived surface renderer. Fix extreme coast/inland artifacts and ensure plausible seasonal variation. Introduce the actual periodic-equilibrium solve and efficient geological execution early.
3. Add ocean mixed-layer heat transport and, if useful, diagnostic wind-driven gyres. Inspect sensitivity to ocean gateways. Improve atmosphere–ocean coupling without introducing full ocean dynamics.
4. Introduce persistent ice, ice–albedo feedback, and the shared sea-level water budget using the surface geometry and flux interfaces already in use. Add slow carbon forcing and geological weathering/degassing once the baseline climate is stable. These may be done independently or in another order if the implementation agent sees a better path.
5. Polish map layers and realtime weather; profile the climate cost inside existing geological playback, not just standalone. Remove unnecessary complexity as it becomes apparent.

A useful lightweight evaluation is to look at a few deliberately chosen worlds, not build extensive testing infrastructure:

- Aquaplanet: symmetric annual thermal gradients, seasonal hemispheric reversal, meaningful ocean/atmospheric heat transport, closed water budget.
- One broad continent: strong seasonal interior temperature variation, inland moisture penetration with plausible rain shadows and interior deserts, monsoon-like asymmetry.
- Mountain barrier: wet windward land and dry lee, not total condensation in offshore cells; rivers follow actual runoff and slope.
- Open/closed ocean gateway: changed circulation and heat transport, without water or heat crossing land barriers.
- Mixed surface / mountain transect: a forested mountain can retain both vegetation and relief; snow masks underlying cover seasonally; bare ground, wetness and vegetation evolve continuously without artificial class jumps. Changes in cover alter physical fluxes consistently, while visual-only labels change nothing.
- Cold/warm perturbation: seasonal ice versus persistent ice, sensible albedo and water-volume feedback; possible hysteresis without numerical oscillation.
- Multiple long tectonic runs: no fixed artificial climate noise drifting across moving continents, no disappearing water or carbon due to reset, stable statistics, geographically meaningful climate changes.

Reference datasets can help calibrate broad orders of magnitude if convenient: ERA5 climatology, GPCP precipitation, WorldClim land climatology, NOAA World Ocean Atlas. Do not train a system to reproduce Earth's exact maps or embed Earth-specific geographic coordinates. Useful terrestrial checks: global mean surface temperature around 14–15°C, area-weighted global rainfall roughly 1 m/year, wetter tropical convergence and storm tracks, subtropical dry zones, seasonally cold continental interiors, polar deserts. These are reference values for a comparable Earth-like configuration, not hard constraints for an arbitrary planet.

Keep diagnostics compact: area-weighted TOA net radiation, global water balance residual, land `P-ET-runoff-storage`, min/max temperature, annual precipitation, ice mass/area and sea level, CO₂ and weathering/outgassing, achieved geological speed. Check solver convergence with meaningful residuals, avoid huge test suites or rigid gates. When evaluating visuals, distinguish legitimate climatic extremes from numerical artifacts. Useful map layers: physical surface composition (tree/herbaceous/bare fractions, water depth, snow/ice and elevation), effective albedo, temperature and seasonal range, annual/seasonal precipitation, PET/actual ET, aridity, winds and convergence, SST and currents, snow/ice thickness, runoff and vegetation. Visual particle animation should follow actual diagnostic flow where possible.

## 13. Guiding decisions for the implementation agent

- **A cell is geometry, not a terrain type.** Keep a minimal shared physical surface model; derive climate coefficients, ecological constraints, appearance and optional labels from it. Retain discrete masks only where they express actual physical topology or a useful diagnostic.
- **One physically connected climate, not a collection of independently painted maps.** Every unit of rain should have a plausible evaporation source and transport history. Heat, water and slow feedbacks should use consistent quantities.
- **Do not confuse scientific detail with quality.** One effective layer, diagnostic winds, diffusive eddy transport and bulk microphysics may be entirely sufficient. A full GCM, ocean general circulation model, detailed atmospheric chemistry, cloud microphysics or individual glacier mechanics is probably unnecessary.
- **Choose the time integration as part of the model.** Terra's defining capability is interactive geological time. A model that only works by replaying millions of weather days is not a successful design, however attractive its equations.
- **Use actual repository state, not historical plans.** Geology and sea level have already changed since the earlier directions were proposed. Preserve the coherent worker/snapshot and checkpoint principles if useful; change internal climate interfaces freely.
- **Favor concise code and emergent behavior.** A few well-coupled balances are better than many arbitrary climate multipliers. Delete dead code and avoid parallel competing climate systems. Only introduce additional prognostic fields if they explain an important phenomenon or preserve important physical memory.

The key unresolved choices are the minimal continuous surface state and fraction conventions, the atmospheric circulation closure, one versus two thermal fields, mesh resolution, a cheap and positive moisture equilibrium solve, and the coupling strategy for slow ice/carbon feedbacks. These deserve more thought than file layout or extensive infrastructure. The suggested equations and numerical values are starting hypotheses, not a calibrated model. Feel free to discard them entirely for a simpler model with better behavior.

## Research limits

The repository findings come from the specific commit above, inspected directly via GitHub. I did not run the game, compile it, benchmark any climate solver, or execute the referenced research models. The external sources are papers and documentation, not an exhaustive audit of their implementation. The proposed closures and runtime strategies are untested engineering candidates. This plan assumes an Earth-like rocky world and prioritizes qualitative realism, visual quality and efficient deep-time evolution over quantitative paleoclimate prediction.
