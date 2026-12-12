# What makes macOS feel fluid

A short note for #123–#125. Values are what Apple documents or what has been measured from its
behaviour; we take them as starting points, not gospel.

## Springs, and interrupting them

- Apple describes a spring by **response** (roughly its period, in seconds) and **damping
  fraction** (1 = no overshoot). SwiftUI's default since macOS 14 is response 0.55, damping 1.0;
  the bouncier presets sit around damping 0.7–0.85. Stiffness is `(2π / response)²` and damping
  is `4π · fraction / response` (unit mass).
- The point of a spring over a timed curve is that it keeps **velocity**. Retargeting mid-flight
  starts from where the value is and how fast it moves, so a reversed gesture or a second key
  press never jumps or restarts. ("Designing Fluid Interfaces", WWDC 2018; "Animate with
  springs", WWDC 2023.)
- Animate only while something moves; at rest nothing ticks.

Ours (`spring.rs`): the default is response ≈ 0.43 s, damping ≈ 0.83 (stiffness 210, damping
24), a soft 2–5 % overshoot that settles in ~300 ms. `Spring::with(response, damping)` makes
others: overview flight 0.42/0.86, page slides 0.38/0.9, scroll spring-back 0.4/1.0 (no
overshoot past the edge).

## Mission Control and Exposé

- Desktops sit as small thumbnails along the top, each the shape of the display, and show the
  windows at their real places scaled down (not a uniform grid of screenshots).
- Opening, every window flies from where it is on screen to its place in the overview while the
  backdrop darkens; closing reverses the same path into the chosen desktop. Because it is a
  spring, pressing the key again mid-flight turns it around.
- Dragging a window onto a thumbnail moves it there; the `+` at the end makes a new desktop.

## Spaces: swiping and the edge dwell

- Desktops slide horizontally, the whole screen at once, following the fingers 1:1 and then
  springing to the nearer desktop.
- Holding a dragged window against the left or right screen edge switches desktop after a dwell
  (the `workspaces-edge-delay` default, about 0.75 s); the window comes along and the drag carries
  on. We use 0.5 s, and a new desktop is made past the last one.

## Rubber-band scrolling

UIScrollView's over-scroll, as measured (Grant Paul's formula):

    offset = (1 − 1 / (x · c / d + 1)) · d,   c = 0.55

where `x` is how far past the edge the input went and `d` the viewport size. The content follows
less and less the further it goes, never passes `d`, and springs back (critically damped) when
input stops.

## Spacing and type

- Layout snaps to an **8-pt grid** (4 pt for fine steps): padding 8/16/24/32, gaps 8/16/24.
- SF tightens tracking as type grows and loosens it as type shrinks: small labels (≤ 11 pt) get
  positive tracking, large titles slightly negative. Line height ≈ 1.2–1.3× for body text.
- Consistent insets matter more than any single value: the same panel padding everywhere.

## Sources

- [SwiftUI `Animation.default`](https://developer.apple.com/documentation/swiftui/animation/default),
  [`Spring`](https://developer.apple.com/documentation/swiftui/spring)
- [WWDC23 "Animate with springs"](https://developer.apple.com/wwdc23/10158)
- [Fluid Interfaces sample (WWDC18)](https://github.com/fradser/fluidinterfacesswiftui)
- [Rubber-band formula gist](https://gist.github.com/originell/6961057),
  [oleb.net on rubber-banding](https://oleb.net/blog/2014/05/scrollview-inertia-bouncing-rubberbanding/)
- [OSXDaily: Spaces edge delay](https://osxdaily.com/2010/02/10/change-the-delay-when-dragging-windows-within-spaces/)
