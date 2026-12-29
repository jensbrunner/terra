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
| 3 | Ground worth walking on: forests, grass, rocks, close-up materials | next |
| 4 | A living world: on-screen interface, change seed and age live, watch deep time, sound | |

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
4K. Tile generation became 2.5 times faster. 4K flight: median 6.6 ms, p99 9.9 ms.

Still weak: ground level is bare without plants and stones; rivers run too straight in
plains; no lakes yet; the largest summits sometimes end in a flat top; forests seen from
the air are only a texture; clouds drift but weather does not develop.
