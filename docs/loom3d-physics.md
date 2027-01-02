# Loom3D physics

How 3D rigid bodies work: the solver of `rust/physics`, its step, narrowphase, threading and determinism, memory, trust budgets, and how a scene drives it from `.body3d` and `.joint3d`.
Read it when you use the solver directly, tune a 3D world, or need to know what a `.body3d` scene guarantees. The document syntax (`.body3d`, `.joint3d`, `g3d.*` physics actions, `on collide3d`) is in the [scene3d](../Sources/LoomCompiler/Docs/scene3d.md) topic (`loomc docs scene3d`).

Related pages: [Physics in Loom](physics.md) (deformables, joint kinds, fields, events, characters and vehicles), [Loom3D](loom3d.md) (scenes and terrain), [Game core](game-core.md) (fixed-step loop, layers, custom physics in Loom), [Loom2D](loom2d.md) (the 2D solver this one mirrors).

Units are metres, kilograms and seconds. Y is up, and gravity defaults to (0, -9.81, 0).

## Example

A document scene (the pattern of `Tests/Fixtures/demos/games/pebblemill.loom`):

```swift
import g3d
state knocked = 0
on collide3d(a, b, speed) { if b == "ground" && speed > 1 { knocked += 1 } }

Scene3D(camera: .perspective(fov: 46, position: [0, 7.5, 12], target: [0, 1.6, -2])) {
    Light(.ambient, intensity: 0.5)
    Light(.directional, intensity: 0.85, direction: [-0.45, -1, -0.3])
    Mesh(.plane).size([30, 1, 30]).color("#d8bf8f").body3d(.static, friction: 0.9).id("ground")
    for i in range(9) key i {
        Mesh(.box).size(0.8).position([(i % 3) * 0.82 - 0.82, 0.4 + floor(i / 3) * 0.81, -6]).body3d(.dynamic, density: 0.5).id("c\(i)")
    }
    Group {
        Mesh(.box).size([3.6, 0.28, 0.24])
        Mesh(.box).size([0.28, 3.6, 0.24])
    }.position([4.5, 3.2, -2.6]).body3d(.dynamic, density: 1.5).joint3d(kind: .hinge, axis: [0, 0, 1], motor: 50, force: 800).id("mill")
}.frame(height: 420)
Button("Reset") { g3d.reset() }
```

The same world from Rust:

```rust
let mut world = World::new(WorldDef::default());
let ground = world.create_body(BodyDef::new(BodyType::Static, V3::ZERO, Quat::IDENTITY));
let floor = Geometry::Heightfield { heights, rows: 33, columns: 33, cell_size: V3::new(1.25, 1.0, 1.25) };
world.add_shape(ground, &floor, ShapeDef::default());
let crate_body = world.create_body(BodyDef::new(BodyType::Dynamic, V3::new(0.0, 4.0, 0.0), Quat::IDENTITY));
world.add_shape(crate_body, &Geometry::Box { half_extents: V3::splat(0.5) }, ShapeDef::default());
let mut hinge = JointDef::new(JointType::Hinge, ground, crate_body);
hinge.world_anchor = Some(V3::new(0.0, 4.5, 0.0));
hinge.world_axis = Some(V3::new(0.0, 0.0, 1.0));
world.create_joint(hinge);
world.step(1.0 / 60.0, 4);
let pose = world.interpolated_transform(crate_body, 0.5);
```

## World API

`rust/physics` (`loom-physics`) is a crate without `unsafe` that uses no other part of Loom. Run its tests with `cargo test --manifest-path rust/Cargo.toml -p loom-physics`.

- **Shapes** (`Geometry`): `Sphere`, `Box`, `Capsule` (along local Y), `Hull` (convex hull of up to `limits.max_hull_points` points, built once at creation; the hull has 3…64 vertices and at most 128 faces), `Mesh` and `Heightfield` (static bodies only; exactly `rows × columns` samples, at most 2²¹, where a height that is not finite or exceeds 10¹² in magnitude becomes 0). A body can have several shapes, each with a local position and rotation. `add_shapes` adds several in one call and works out the mass once, with the same result as one `add_shape` after another. Mass, centre of mass and the full inertia tensor come from the shapes (hulls are integrated over tetrahedra).
- **Joints** (`JointDef`): `Ball`; `Hinge` with limit, motor and spring; `Fixed`; `Slider` with limit, motor and spring; `Distance`, which is rigid, a spring or a rope with min and max; `Wheel` and `Gear`. Anchors and axes can be given in world space (`world_anchor`, `world_anchor_b`, `world_axis`) or in body space. Read-back: `hinge_angle`, `slider_translation`, `set_motor_speed`.
- **Queries**: `ray_cast_closest` (exact for every shape), `shape_cast` (sphere, box or capsule swept along a translation, by conservative advancement on GJK distance) and `overlap`.
- **Events**: `begin_contact_events` / `end_contact_events` (shapes with `enable_events`; point, normal and approach speed) and `sensor_begin_events` / `sensor_end_events` (`is_sensor` shapes), each a slice of `ContactEvent` for the last step. All four are capped at `limits.max_events_per_step`.
- **Bodies**: velocities, impulses, forces, torques, `set_transform`, `wake`, `sleep`, `destroy_body`. Static, kinematic and dynamic bodies; `bullet` bodies are also swept against other dynamic bodies.
- **Diagnostics**: `memory_report` gives a per-buffer memory breakdown.

Each world tracks the most recently prepared box hull and reuses it for matching local half-extents. The shared hull describes geometry. Each shape owns its transform, material and body reference.

A convex hull of more than 12 points is first walked face by face (`hull_wrap.rs`), four points at a time. Only points close to one of those faces, or almost on one line, are then tried as the three points of a side, in the order in which every triple would be tried, so the hull is the same to the last bit. If the walk doesn't close, as with nearly flat points, every triple is tried.

Every hull is closed: each edge belongs to exactly two sides. Nearly flat corners can make the search above lose a side, because each triple of points decides for itself which corners lie on its side. Such a hull is built again (`hull_shell.rs`) by adding one corner after the other to a closed shell. Its points lie on a grid of 2²⁰ steps, so integers decide without rounding which sides a corner sees. Neighbouring sides are then joined where all their corners lie within a ten-thousandth of the hull's size of one plane. A hull that is flat on this grid gets one step of thickness, so no hull is refused that the search accepted. Points in one plane are refused as before: `addShape` returns -1, and a body in Loom3D without any other shape gets a box of 10 cm.

## Step

`step(dt, substeps:)` (substeps default 4, clamped to 1…16; a `dt` outside 10⁻⁷…1 s only clears the event lists) runs these stages, in this order:

1. **Pairs.** Only moved proxies query the trees. New pairs go into an open-addressing pair map. Above 256 moved proxies the queries run in parallel, and contacts are created serially in proxy order.
2. **Collide.** Every contact gets a new manifold of up to 4 points, in parallel above 256 contacts with one scratch arena per worker, while one worker rebuilds the enlarged part of the dynamic tree. A tight AABB test (inflated by the speculative distance) runs before the narrowphase. Begin and end touching, events and destroyed pairs are then applied serially in a fixed order.
3. **Solve** (soft step). See [Solver](#solver).
4. **Finalize.** Positions and rotations are written back from the solver's deltas. Sleep timers are updated. A body whose tight box, enlarged by the 2 cm speculative distance, no longer fits in its fat box enlarges its tree leaf, so anything near enough for a contact has its pair in the next step. A body that moved too far in the step is marked fast for continuous collision instead.
5. **Continuous.** Fast bodies are swept against static shapes (and bullets against dynamic ones too) by conservative advancement on GJK distance. A shape that already touches the obstacle at the start is swept again at 0.7 of its size around its middle, then at 0.7 of that and so on down to a fiftieth, so that a body held at one corner can't swing through a thin wall. A sphere around the centre of mass can't swing and is left out. A hit moves the body back to the time of impact, and its fat box is tested in the same way, so that the next step has a contact at the surface.
6. **Sleep.** Union-find islands over touching contacts and joints. An island sleeps when every body in it has been slower than 0.05 m/s for 0.5 s. A running motor keeps its island awake, and so does a moving kinematic body that touches it or is joined to it. A kinematic body that starts to move, or any body that `set_transform` moves, wakes the bodies that touch it or are joined to it.

A step with nothing awake returns after the pair update.

The contact pass reads each shape's current tight world bounds. The physics step refreshes them after integration and continuous collision. Shape insertion, changes to a compound body's centre of mass, teleports, and heightfield edits also refresh them before the next step. Fat bounds still control broad-phase tree updates and candidate order.

## Narrowphase

- **Sphere and capsule** pairs are analytic: closest points between points and segments, with 2 points for parallel capsules.
- **Sphere against a polytope** (box, hull or triangle) uses GJK distance; only when the centre is inside the core does it fall back to the face of least penetration.
- **Capsule against a polytope** uses GJK distance between the segment and the polytope. When the capsule lies along a face whose normal is within about 11° of the contact normal, the segment is clipped against that face's side planes, giving 2 points. Deep cases use SAT over the face normals and the segment × edge axes.
- **Polytope against polytope** (box, hull, triangle) uses SAT over the face axes of both shapes and edge pairs pruned by the Gauss map (flat triangles test their edge axes in both directions). The axis of two nearly parallel edges is mostly rounding, so an edge pair, new or kept, only separates two hulls by the gap that all their corners leave along it. Parallel edges share one axis, so against a triangle the contact lies between the edges that reach farthest along it, not between the pair that produced it. The reference face is clipped against the incident face (Sutherland–Hodgman), the face that points most against the reference face. The deepest corner can lie on another face. If the clipped points are more than 5 mm shallower than the deepest corner, or there are none, the most opposite of the faces around that corner is clipped instead, and if it leaves no point either, the corner itself is the contact. The result is reduced to 4 points: the deepest point, then the farthest from it, the largest triangle, and the point farthest outside that triangle.
- **Four lanes** (`hull_lanes.rs`). The vertices of a hull are measured along an axis four at a time, an edge of one hull is held against four edges of the other, and an edge of a hull against the three edges of a triangle. The scratch buffers belong to each collision worker. Edge pairs still visit the same features in order, preserving which contact feature wins a tie. Against a triangle of a mesh or a heightfield, no edge is tested when the contact lies inside the triangle, and a hull edge that can't beat the faces ends early.
- **SAT feature cache.** Each contact keeps the last separating or reference axis. That axis is tested first, before the rest of the hull is moved; if it still separates by more than the speculative distance the pair stops there. If the relative pose changed by less than about 1° and 2 cm, the manifold is rebuilt from the cached axis without the full SAT, unless a kept edge pair no longer meets along it or, for two hulls, it has left the arc between the face normals of either edge.
- **Triangle meshes** store a static shape, three vertices, two planes and one tree leaf per triangle. Destroying a mesh releases its triangle storage for reuse.
- **Heightfields** use one native shape and static-tree leaf per tile of up to 32×32 cells, sharing the terrain's row-major `Float` samples and caching local min/max bounds. A convex shape visits at most 1,024 cells of a tile within its box. Manifolds have at most four points, and the feature id contains the tile-local cell and triangle, so persistent points keep their warm-start impulses. Rays walk the grid in crossing order; shape casts and continuous collision visit the swept footprint row by row. The same surface serves rigid bodies, overlap queries, character ground casts and vehicle wheel rays. Installing or refitting a tile wakes overlapping dynamic bodies; editing keeps tile shape ids.
- **Contact persistence.** A new point takes the warm-start impulse of the old point with the same feature id, or failing that, of the nearest old anchor within 5 cm. Patch friction and twist impulses carry over as world vectors projected onto the new tangent plane.
- **Speculative contacts.** Points up to 4 × linear slop (2 cm) apart are kept, so resting and approaching bodies don't need continuous collision.
- **GJK** (`distance.rs`) works on point, segment and vertex-cloud proxies with a radius, uses Ericson's closest-point regions on the simplex and handles flat tetrahedra, so a box parallel to a triangle is not misreported as overlapping.

## Solver

The solver is Box2D v3's soft step, in 3D.

- **Bodies** are split into a hot `BodyState` (64 bytes: velocity plus flags, angular velocity, position delta, and rotation delta as a quaternion; all the contact solver reads) and a cold `BodySim` (pose, mass, local and world inverse inertia, damping, the sleep timer, shape and joint lists).
- **Sub-steps.** Each sub-step runs integrate velocities (gravity, force, torque and damping, with linear and angular speed clamps) → warm start → solve with bias → integrate positions → relax. A restitution pass follows, with a 1 m/s threshold.
- **Softness.** Contact hertz is 30, capped at a quarter of the sub-step rate, with damping ratio 10. Contacts against static bodies are twice as stiff. Push-out is capped at 3 m/s.
- **Friction** is patch friction at the manifold centroid: two tangent rows clamped to a disc of μ·ΣλN, plus a twist row clamped by μ·ΣλN·(mean point radius). The first tangent follows the last friction impulse, so warm starting keeps its direction.
- **Graph colouring** is greedy: dynamic-vs-dynamic contacts take colours 0–19, contacts with a static or kinematic body take colours 1–23 and don't claim the other body, and contacts that find no colour go to an overflow list solved serially. Within a colour no dynamic body appears twice.
- **Wide contact solver.** Each colour is split by point count (1–4) and packed into bundles of 4 contacts in struct-of-arrays form (`SIMD4<Float>` per field), so a sphere contact never pays for 4 points. A kernel loads the velocity rows of 8 bodies, transposes them with lane shuffles, solves 4 contacts with fused multiply-adds, and writes back only the rows of dynamic bodies.
- **Joints** are solved inside the colour stages, before the overflow contacts, as Gauss–Seidel rows in bundles of 4 joints of the same type and options (`joint_solver.rs`). A joint goes one level above the earlier joints that share a dynamic body with it, and levels run in order, so no dynamic body is in two lanes and the result is the same as solving the joints one by one. The rows are placed at the start of a step and again each time the bodies have moved: point rows on the world axes, angular rows (the hinge axis as two perpendicular rows; fixed and slider as three world axes), limits as speculative one-sided rows, motors clamped to `maxMotorForce · h`, springs soft at their own hertz and damping. Accumulated impulses are kept as world vectors and warm-start the next step.

## Threads and determinism

The pool of threads (`rust/physics/src/workers.rs`) splits a stage into numbered parts: any thread claims a free part, and the calling thread waits only for claimed parts, so a late thread does not hold up the step.

| Stage | Runs threaded from |
|---|---|
| Solve | `parallel_solve_bundles` bundles (default 512) |
| Collide | 256 contacts |
| Pairs | 512 moved proxies |
| Finalize | 4096 awake bodies |
| Continuous collision | 512 fast bodies |

Barrier cost grows with machine load, so small worlds stay on one thread. Parallel stages write only to their own slots, and side effects (contact creation and destruction, events, tree moves) are applied serially in a fixed order. Results are bit-identical for any thread count (`same_result_for_any_thread_count` in `rust/physics/tests/world_tests.rs`).

## Memory

- Buffers are `Vec`s that keep their capacity from step to step, and each worker has its own narrowphase scratch, made once with the world.
- A world that reaches 512 contacts keeps a list of the contacts of every body (`ContactEnds`) until it has fewer than 256. Removing a body, `visit_touching` and a joint between two bodies then go through that list instead of all contacts, in the same order. A body that has more than 1/16 of all contacts, and every smaller world, still scans them all.
- Steps make no allocations once the world has reached its peak contact count (`no_allocations_once_warm` in `rust/physics/tests/world_tests.rs`).

## Trust budgets and watchdog

`WorldDef.limits` is a `Limits`:

| Trust | Bodies | Joints | Triangles | Hull points | Step budget | Events per step |
|---|---|---|---|---|---|---|
| `Limits::UNTRUSTED` | 200 | 100 | 2000 | 32 | 2 ms | 16 |
| `Limits::USER` | 1000 | 1000 | 20 000 | 64 | 4 ms | 64 |
| `Limits::APP` (default) | 16 000 | 8000 | 200 000 | 64 | 8 ms | 256 |

- Input is checked: a body definition, shape offset or material value, hull or mesh vertex, or joint anchor or axis that is not finite or exceeds 10¹² in magnitude is refused, as is a non-finite or non-positive radius or half extent, and a refused `create_body`, `add_shape` or `create_joint` returns -1 and sets `last_admission_error`; velocities, forces, impulses and transforms set later with such values are ignored; extents are clamped to `max_extent`; density is clamped to 0.001…1000, friction to 0…10 and restitution to 0…`max_restitution`; joint limits and motor values are clamped.
- Independent of trust, a world holds at most 2²² shapes, creates no contact past 2²², and keeps each polytope geometry buffer under 2²⁴ rows. `WorldDef` is validated whenever it is set: a world number that is not finite or exceeds 10¹² in magnitude falls back to its default and the others are clamped, `workers` to 1…64, and the body, joint, triangle, hull-point, extent, restitution and event limits to at most their `Limits::APP` values.
- `Watchdog` measures every step. After `watchdog_steps` (60) consecutive steps over the budget it pauses the world: `step` returns at once until `watchdog.resume()`. Tests pass their own clock to `step_with_clock`.

## Loom3D integration

`rust/scene-3d/src/tree/rigid.rs` holds the world of a scene, created only when a node has `.body3d`.

- **Data.** `.body3d` and `.joint3d` compile into the node's `node3d` record as `body` (a record) and `joints` (a list), and `Scene3D(gravity:)` into the `scene3d` record, so physics needs no extra property keys. A node is re-synced only when those fields change.
- **Sync.** After a render that changed the scene, bodies are created for new nodes (from the node's world position and rotation; the world scale goes into the shape sizes), recreated when their `body` record or mesh changed, and destroyed when their nodes are gone or hidden (joints of bodies tied to them wait to be rebuilt). Static bodies follow their node; pending joints are built once their `to:` ids resolve. A `Group` body gets one shape per mesh below it, each with its transform relative to the group.
- **Clock.** Each frame advances the world in fixed 60 Hz steps, at most 4 per frame (time beyond that is dropped; a scene `timeScale` above 1 raises the cap to 4 times the scale rounded up, at most 16), then writes the interpolated transform of every awake driven body (dynamic, or kinematic with its own velocity) into its node, so `g3d.position`, `g3d.hit`, `on tap3d` and the follow camera see it. Bodies that just fell asleep get their final transform once. Kinematic followers get the velocity that reaches their node's document pose in one step. The display link runs while the world is awake (or was just kicked by an action, a new body or a gravity change) and stops when everything sleeps.
- **Events.** Begin-contact events (for shapes with `events`, on by default when the document has `on collide3d`) and sensor-begin events are collected per step, capped at 16 per frame, resolved to ids before any handler runs, then dispatched; `on settle3d` runs when the world goes from awake to asleep.
- **Trust.** `Limits::UNTRUSTED`, `USER` or `APP` by the view's trust. The world of a scene runs on 1 thread at every trust level (`WorldDef.workers` is 4 by default).

## Bench and tests

```sh
cargo run --release --manifest-path rust/Cargo.toml -p loom-physics --example bench_3d -- [--threads N] [--only <name>] [--phases] [--memory] [--trace N] [--steps N] [--solve-min N] [--quick] [--portable]
```

| Scene | Contents |
|---|---|
| mixed 1000 | 1000 boxes, spheres, capsules and 12-point hulls dropped in a walled pit; most stay awake for the whole run |
| mixed 1000 on heightfield | the same over one 32×32-cell heightfield tile |
| tower 20 | 20 stacked 1 m boxes |
| pyramid 20 rows | a planar pyramid of 210 boxes |
| square pyramid 10 levels | 385 boxes |
| joint chains 20x20 | 20 chains of 20 capsule links, alternating ball and hinge joints |

The table reports avg, median, p95 and max ms, awake bodies and touching contacts at the end, bytes per body, and for stacks the top height and the largest xz drift. Compare builds in turns on a quiet machine.

`cargo test --manifest-path rust/Cargo.toml -p loom-physics` covers:

- **stacking:** a falling sphere comes to rest; a tower of 20 boxes and a 20-row pyramid stand and sleep;
- **determinism:** two runs are identical, and 1, 2 and 4 threads give the same result;
- **energy:** it never grows in a pile, and a bouncing ball's peaks never rise;
- **shapes:** every shape settles on a box, on a mesh and on a heightfield, including across tile seams and outer edges;
- **joints:** each joint kind, including the hinge limit and motor and the distance spring;
- **queries:** raycasts against every shape, shape casts and overlap;
- **continuous collision:** no tunnelling through a 10 cm wall or a single triangle at 250–300 m/s;
- **events and sleep:** contact and sensor events; islands sleep and wake, including when a heightfield tile changes;
- **allocations:** none once warm;
- **robustness:** limits and the watchdog; random world operations with extreme values stay in bounds and every refused create reports a reason (`world_fuzz.rs`); destroying a body keeps contacts consistent; the hull builder's mass matches a box, and its hulls match the ones found by trying every triple (`geometry.rs`, `world_tests.rs`).

`cargo test --manifest-path rust/render/Cargo.toml --test scene_games` covers the document side: fall and settle with events and a stopped clock, actions and queries, element removal, layers, hinge motors and joints waiting for their target, vehicles, navigation, determinism and leaks. `rust/compiler/tests/scene_3d.rs` covers what the compiler stores and refuses.

## Rules and pitfalls

- Small bodies rotate, but the contact tolerances are fixed lengths (5 mm slop, 2 cm speculative distance) and do not scale with the body. In a stack of eight cubes, edges of 70 mm and more stood and edges of 60 mm and less fell over; a single cube under about 20 mm can fall asleep still tilted. These were measured with default gravity at 60 Hz and 4 sub-steps. Keep stacked cubes at 70 mm or more.
- A dynamic body owns its position after creation: `.position` changes are ignored. Use `g3d.place`, `g3d.setVelocity` or `g3d.reset()`. Static bodies follow their node, `.animation` tweens included; kinematic bodies follow their node's position, `.animation` tweens and `.move`/`.spin` unless they have their own `velocity:`/`spin:`.
- Bodies are stepped at a fixed 60 Hz with at most 4 steps per frame (more under a `timeScale` above 1); a slow frame loses time instead of catching up. Game logic that must match the physics belongs in `on fixedTick` ([Game core](game-core.md)).
- Heightfields and triangle meshes are for static bodies only; terrains with another body type get static collision and a compiler warning.
- Joints between bodies need both ids to exist; a joint with an unresolved `to:` waits silently, and dies with either body.
- Trust caps are silent: a body, joint, mesh or hull past its limit is not created (`create_body`, `add_shape` and `create_joint` return -1 and set `last_admission_error`), parameters are clamped, and a world over its step budget for 60 consecutive steps pauses.
- Events are capped (16 per frame in documents, `max_events_per_step` in a `World` of your own); count with state rather than assuming every contact is reported.
- Rely on determinism only for the same inputs in the same order: any change to body creation order, step size or substeps changes the result.
