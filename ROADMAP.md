# Roadmap

## Visual direction

A photograph from a place that happens not to exist. Clear air with real depth, so
distance reads as blue haze over layered ridges. Strong, low sun. Restrained colour:
dark forest, tawny grass, wet rock, one bright beach. Structure at every scale, because
water and plates put it there: from orbit you can point at the range that casts the
rain shadow, then stand in the valley its river cut.

Not: saturated greens, uniform noise, floating detail, fog that hides missing content.

## Milestones

| | What | State |
| --- | --- | --- |
| 0 | New renderer: orbit to eye height, shadows, sky, sea, headless captures | done |
| 1 | Land worth flying over: real mountains, visible rivers and lakes, believable materials | done |
| 2 | Weather and light: volumetric clouds with shadows, better light | done |
| 3 | Ground worth walking on: forests, grass, rocks, close-up materials | done |
| 4 | A living world: on-screen interface, change seed and age live, watch deep time, sound | next |

## Log

**1 · Land (29 December 2026).** Noise plus a gully filter was tried twice and always gave
mounds or walls. Replaced by an eroded massif: one 49 km landscape grown with real
drainage, laid over the planet in turned copies. Rivers are smooth curves cut into the
same surface. Seven painted materials are chosen by slope, climate and drainage.
4K flight: median 6.6 ms, p99 8.1 ms, one worst frame of 11.0 ms.

**2 · Weather and light (29 December 2026).** A weather map follows simulated rainfall and
winds storms around their centres; a half-size ray march turns it into cumulus, fronts and
ice cloud that shade themselves and the land. Haze is thinned from space, exposure favours
the ground. Bloom was dropped: the sky already glows without it. Clouds cost about 1 ms at
4K. Tile generation became 2.5 times faster. 4K flight: median 6.6 ms, p99 7.7 ms.

**3 · Ground worth walking on (29 December 2026).** Spruce, three broad-leaved trees, bushes,
stones and grass, all grown in code and planted and culled by the GPU with the same rules
that colour the ground. Shade under trees, light through leaves, wind. Flat summits are
gone: they were facets of a constant angle of rest. Flights now save to `build/look/flight`;
they used to land among the shots, and stale pictures were mistaken for a bug.
Standing in dense forest costs 7.6 ms of GPU time at 4K. 4K flight, three runs:
median 7.02 ms · p95 7.85 · p99 8.15 · worst 10.46;
median 7.04 ms · p95 7.98 · p99 8.64 · worst 11.47;
median 7.00 ms · p95 7.83 · p99 8.29 · worst 10.52.

Still weak: you can walk through trees; tree shapes repeat, only four; no ferns, flowers or
fallen wood; tree cards change to canopy texture visibly at 2 to 3 km; rivers run too
straight in plains; no lakes yet; weather does not develop; a few stray beige stream ends.
